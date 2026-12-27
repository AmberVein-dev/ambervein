use crate::models::{
    ArchGuardrail, BusinessStage, CausalVein, ChangeNotice, GuardrailChangeEntry, IdeSyncConfig,
    NodeLink, NodeRole, Project, ReviewRecord, SubCanvas, TodoItem, VirtualNode,
    CURRENT_SCHEMA_VERSION, GUARDRAIL_CHANGELOG_LIMIT,
};
use crate::storage_lock::FileLockGuard;
use crate::store::StoreError;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;
use uuid::Uuid;

pub const GIT_STORE_DIR: &str = ".ambervein";
pub const GIT_STORE_FORMAT: &str = "ambervein-git-v1";

const FILE_SCHEMA: &str = "schema.json";
const FILE_PROJECT: &str = "project.json";
const FILE_STAGES: &str = "stages.json";
const FILE_TODOS: &str = "todos.json";
const FILE_REVIEWS: &str = "reviews.json";
const FILE_CANVAS: &str = "canvas.json";
const FILE_GUARDRAILS: &str = "guardrails.json";
const FILE_VEINS: &str = "veins.json";
const FILE_GITIGNORE: &str = ".gitignore";
const FILE_LOCK: &str = ".lock";

pub const TRACKED_FILES: [&str; 8] = [
    FILE_SCHEMA,
    FILE_PROJECT,
    FILE_STAGES,
    FILE_TODOS,
    FILE_REVIEWS,
    FILE_CANVAS,
    FILE_GUARDRAILS,
    FILE_VEINS,
];

#[derive(Debug, Clone, Serialize, Deserialize)]
struct GitSchemaMeta {
    schema_version: u32,
    format: String,
}

/// Portable project metadata stored in `<root>/.ambervein/project.json`.
/// Note: `root_path` is intentionally omitted so teammates / other machines bind their own local checkout path.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct GitProjectMeta {
    id: String,
    name: String,
    template_id: String,
    description: String,
    created_at: String,
    updated_at: String,
    #[serde(default)]
    ignore_patterns: Vec<String>,
    #[serde(default)]
    custom_fields: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    alias_language: Option<String>,
}

/// Deterministic canvas & semantic overlay payload stored in `<root>/.ambervein/canvas.json`.
/// All maps use `BTreeMap` so JSON keys serialize in sorted order for clean Git diffs.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct GitCanvasData {
    #[serde(default)]
    version_finals: BTreeMap<String, String>,
    #[serde(default)]
    node_stage_links: BTreeMap<String, String>,
    #[serde(default)]
    node_notes: BTreeMap<String, String>,
    #[serde(default)]
    node_parent_overrides: BTreeMap<String, String>,
    #[serde(default)]
    node_orders: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    human_locked_nodes: Vec<String>,
    #[serde(default)]
    change_notices: Vec<ChangeNotice>,
    #[serde(default)]
    node_aliases: BTreeMap<String, String>,
    #[serde(default)]
    virtual_nodes: Vec<VirtualNode>,
    #[serde(default)]
    hidden_nodes: Vec<String>,
    #[serde(default)]
    node_links: Vec<NodeLink>,
    #[serde(default)]
    node_colors: BTreeMap<String, String>,
    #[serde(default)]
    node_triage: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    node_roles: BTreeMap<String, NodeRole>,
    #[serde(default)]
    sub_canvases: Vec<SubCanvas>,
}

/// Deterministic guardrails, changelog & IDE sync payload stored in `<root>/.ambervein/guardrails.json`.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct GitGuardrailsBundle {
    #[serde(default)]
    guardrails: Vec<ArchGuardrail>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    changelog: Vec<GuardrailChangeEntry>,
    #[serde(default, skip_serializing_if = "IdeSyncConfig::is_default")]
    ide_sync: IdeSyncConfig,
}

/// Backward-compatible reader supporting both legacy bare JSON arrays (`Vec<ArchGuardrail>`)
/// and the bundled `{ guardrails, changelog, ide_sync }` format.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
enum GitGuardrailsFile {
    Bundle(GitGuardrailsBundle),
    LegacyList(Vec<ArchGuardrail>),
}

impl Default for GitGuardrailsFile {
    fn default() -> Self {
        Self::Bundle(GitGuardrailsBundle::default())
    }
}

impl GitGuardrailsFile {
    fn into_parts(self) -> (Vec<ArchGuardrail>, Vec<GuardrailChangeEntry>, IdeSyncConfig) {
        match self {
            Self::Bundle(b) => (b.guardrails, b.changelog, b.ide_sync),
            Self::LegacyList(list) => (list, Vec::new(), IdeSyncConfig::default()),
        }
    }
}

pub fn git_store_dir(root_path: &Path) -> PathBuf {
    root_path.join(GIT_STORE_DIR)
}

/// Returns true if `<root_path>/.ambervein/project.json` exists.
pub fn has_git_store(root_path: &Path) -> bool {
    git_store_dir(root_path).join(FILE_PROJECT).is_file()
}

const FNV1A_OFFSET_BASIS: u64 = 0xcbf29ce484222325;
const FNV1A_PRIME: u64 = 0x00000100000001b3;

fn fnv1a_update(mut hash: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(FNV1A_PRIME);
    }
    hash
}

/// Compute a deterministic content-based change signature over all tracked JSON files in `<root_path>/.ambervein/`.
/// Hashing file contents (FNV-1a 64-bit) eliminates same-timestamp equal-length Lost Update collisions.
pub fn git_store_signature(root_path: &Path) -> Option<u64> {
    let dir = git_store_dir(root_path);
    if !dir.is_dir() {
        return None;
    }
    let mut hash = FNV1A_OFFSET_BASIS;
    let mut found_any = false;
    let mut buf = [0u8; 8192];
    for name in TRACKED_FILES {
        let p = dir.join(name);
        if let Ok(mut file) = File::open(&p) {
            found_any = true;
            hash = fnv1a_update(hash, name.as_bytes());
            hash = fnv1a_update(hash, &[0]);
            loop {
                match file.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => hash = fnv1a_update(hash, &buf[..n]),
                    Err(_) => return None,
                }
            }
            hash = fnv1a_update(hash, &[0xff]);
        }
    }
    if found_any {
        Some(hash)
    } else {
        None
    }
}

/// Lightweight metadata-only change signature for the 500ms desktop watcher loop.
/// Avoids opening file data handles without OS locks (preventing Windows rename sharing contention
/// and continuous full-file reads on large projects).
pub(crate) fn git_store_watch_signature(root_path: &Path) -> Option<u64> {
    let dir = git_store_dir(root_path);
    if !dir.is_dir() {
        return None;
    }
    let mut hash = FNV1A_OFFSET_BASIS;
    let mut found_any = false;
    for name in TRACKED_FILES {
        let p = dir.join(name);
        if let Ok(meta) = fs::metadata(&p) {
            found_any = true;
            hash = fnv1a_update(hash, name.as_bytes());
            hash = fnv1a_update(hash, &meta.len().to_le_bytes());
            let mtime_nanos = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            hash = fnv1a_update(hash, &mtime_nanos.to_le_bytes());
        }
    }
    if found_any {
        Some(hash)
    } else {
        None
    }
}

/// Load a full `Project` from `<root_path>/.ambervein/`, binding the local `root_path`.
pub fn load_project_from_git_store(root_path: &Path) -> Result<Project, StoreError> {
    let dir = git_store_dir(root_path);
    if !dir.join(FILE_PROJECT).is_file() {
        return Err(StoreError::RuleViolation(format!(
            "Git-native store not found at {}",
            dir.display()
        )));
    }

    let _lock = FileLockGuard::lock_shared(&dir.join(FILE_LOCK))?;

    if dir.join(FILE_SCHEMA).is_file() {
        let schema: GitSchemaMeta = read_json_file(&dir.join(FILE_SCHEMA))?;
        if schema.schema_version > CURRENT_SCHEMA_VERSION {
            return Err(StoreError::RuleViolation(format!(
                ".ambervein schema version {} is newer than supported version {}",
                schema.schema_version, CURRENT_SCHEMA_VERSION
            )));
        }
    }

    let meta: GitProjectMeta = read_json_file(&dir.join(FILE_PROJECT))?;
    let stages: Vec<BusinessStage> = read_json_or_default(&dir.join(FILE_STAGES))?;
    let todos: Vec<TodoItem> = read_json_or_default(&dir.join(FILE_TODOS))?;
    let reviews: Vec<ReviewRecord> = read_json_or_default(&dir.join(FILE_REVIEWS))?;
    let canvas: GitCanvasData = read_json_or_default(&dir.join(FILE_CANVAS))?;
    let guardrails_file: GitGuardrailsFile = read_json_or_default(&dir.join(FILE_GUARDRAILS))?;
    let (arch_guardrails, guardrail_changelog, mut ide_sync) = guardrails_file.into_parts();
    // Security invariant (gr-07656f3b): `ide_sync.enabled` is a machine-local human authorization.
    // Never inherit `enabled = true` or local sync timestamps from Git-shared `.ambervein/guardrails.json`.
    ide_sync.enabled = false;
    ide_sync.last_synced_at = None;
    ide_sync.last_fingerprint = None;
    let causal_veins: Vec<CausalVein> = read_json_or_default(&dir.join(FILE_VEINS))?;

    let mut ignore_patterns = meta.ignore_patterns;
    if !ignore_patterns.iter().any(|p| p == GIT_STORE_DIR) {
        ignore_patterns.push(GIT_STORE_DIR.to_string());
    }

    Ok(Project {
        id: meta.id,
        name: meta.name,
        root_path: root_path.to_string_lossy().to_string(),
        template_id: meta.template_id,
        description: meta.description,
        created_at: meta.created_at,
        updated_at: meta.updated_at,
        ignore_patterns,
        stages,
        reviews,
        todos,
        version_finals: btree_to_hash(canvas.version_finals),
        node_stage_links: btree_to_hash(canvas.node_stage_links),
        node_notes: btree_to_hash(canvas.node_notes),
        custom_fields: btree_to_hash(meta.custom_fields),
        node_parent_overrides: btree_to_hash(canvas.node_parent_overrides),
        node_orders: canvas.node_orders.into_iter().collect(),
        human_locked_nodes: canvas.human_locked_nodes,
        change_notices: canvas.change_notices,
        node_aliases: btree_to_hash(canvas.node_aliases),
        virtual_nodes: canvas.virtual_nodes,
        hidden_nodes: canvas.hidden_nodes,
        node_links: canvas.node_links,
        node_colors: btree_to_hash(canvas.node_colors),
        node_triage: btree_to_hash(canvas.node_triage),
        node_roles: canvas.node_roles.into_iter().collect(),
        sub_canvases: canvas.sub_canvases,
        arch_guardrails,
        causal_veins,
        guardrail_changelog,
        ide_sync,
        alias_language: meta.alias_language,
        git_sync_enabled: true,
    })
}

/// Parse a historical `Project` purely from in-memory `.ambervein/` JSON blobs without reading disk.
///
/// Expected keys in `blobs` are the tracked file basenames (`schema.json`, `project.json`,
/// `stages.json`, `todos.json`, `reviews.json`, `canvas.json`, `guardrails.json`).
/// - Returns `Ok(None)` when `"project.json"` is absent.
/// - Returns `Err(StoreError::RuleViolation(...))` when `"schema.json"` declares a `schema_version`
///   newer than `CURRENT_SCHEMA_VERSION`.
/// - Missing secondary files default to empty cleanly.
/// - Keeps `root_path: base_project.root_path.clone()` strictly in memory.
pub fn parse_project_from_git_store_blobs(
    base_project: &Project,
    blobs: &BTreeMap<String, Vec<u8>>,
) -> Result<Option<Project>, StoreError> {
    let Some(project_bytes) = blobs.get(FILE_PROJECT) else {
        return Ok(None);
    };

    if let Some(schema_bytes) = blobs.get(FILE_SCHEMA) {
        if !schema_bytes.is_empty() {
            let schema: GitSchemaMeta = serde_json::from_slice(schema_bytes)?;
            if schema.schema_version > CURRENT_SCHEMA_VERSION {
                return Err(StoreError::RuleViolation(format!(
                    ".ambervein schema version {} is newer than supported version {}",
                    schema.schema_version, CURRENT_SCHEMA_VERSION
                )));
            }
        }
    }

    let meta: GitProjectMeta = serde_json::from_slice(project_bytes)?;
    let stages: Vec<BusinessStage> = parse_blob_or_default(blobs, FILE_STAGES)?;
    let todos: Vec<TodoItem> = parse_blob_or_default(blobs, FILE_TODOS)?;
    let reviews: Vec<ReviewRecord> = parse_blob_or_default(blobs, FILE_REVIEWS)?;
    let canvas: GitCanvasData = parse_blob_or_default(blobs, FILE_CANVAS)?;
    let guardrails_file: GitGuardrailsFile = parse_blob_or_default(blobs, FILE_GUARDRAILS)?;
    let (arch_guardrails, guardrail_changelog, mut ide_sync) = guardrails_file.into_parts();
    ide_sync.enabled = false;
    ide_sync.last_synced_at = None;
    ide_sync.last_fingerprint = None;
    let causal_veins: Vec<CausalVein> = parse_blob_or_default(blobs, FILE_VEINS)?;

    let mut ignore_patterns = meta.ignore_patterns;
    if !ignore_patterns.iter().any(|p| p == GIT_STORE_DIR) {
        ignore_patterns.push(GIT_STORE_DIR.to_string());
    }

    Ok(Some(Project {
        id: meta.id,
        name: meta.name,
        root_path: base_project.root_path.clone(),
        template_id: meta.template_id,
        description: meta.description,
        created_at: meta.created_at,
        updated_at: meta.updated_at,
        ignore_patterns,
        stages,
        reviews,
        todos,
        version_finals: btree_to_hash(canvas.version_finals),
        node_stage_links: btree_to_hash(canvas.node_stage_links),
        node_notes: btree_to_hash(canvas.node_notes),
        custom_fields: btree_to_hash(meta.custom_fields),
        node_parent_overrides: btree_to_hash(canvas.node_parent_overrides),
        node_orders: canvas.node_orders.into_iter().collect(),
        human_locked_nodes: canvas.human_locked_nodes,
        change_notices: canvas.change_notices,
        node_aliases: btree_to_hash(canvas.node_aliases),
        virtual_nodes: canvas.virtual_nodes,
        hidden_nodes: canvas.hidden_nodes,
        node_links: canvas.node_links,
        node_colors: btree_to_hash(canvas.node_colors),
        node_triage: btree_to_hash(canvas.node_triage),
        node_roles: canvas.node_roles.into_iter().collect(),
        sub_canvases: canvas.sub_canvases,
        arch_guardrails,
        causal_veins,
        guardrail_changelog,
        ide_sync,
        alias_language: meta.alias_language,
        git_sync_enabled: true,
    }))
}

fn parse_blob_or_default<T: for<'de> Deserialize<'de> + Default>(
    blobs: &BTreeMap<String, Vec<u8>>,
    key: &str,
) -> Result<T, StoreError> {
    match blobs.get(key) {
        Some(bytes) if !bytes.is_empty() => Ok(serde_json::from_slice(bytes)?),
        _ => Ok(T::default()),
    }
}

/// Validate that all existing JSON files in `<root>/.ambervein/` parse cleanly and satisfy
/// the schema version ceiling. Caller MUST already hold `.ambervein/.lock`.
fn validate_git_store_dir_unlocked(dir: &Path) -> Result<(), StoreError> {
    if dir.join(FILE_SCHEMA).is_file() {
        let schema: GitSchemaMeta = read_json_file(&dir.join(FILE_SCHEMA))?;
        if schema.schema_version > CURRENT_SCHEMA_VERSION {
            return Err(StoreError::RuleViolation(format!(
                ".ambervein schema version {} is newer than supported version {}",
                schema.schema_version, CURRENT_SCHEMA_VERSION
            )));
        }
    }
    let _: GitProjectMeta = read_json_file(&dir.join(FILE_PROJECT))?;
    let _: Vec<BusinessStage> = read_json_or_default(&dir.join(FILE_STAGES))?;
    let _: Vec<TodoItem> = read_json_or_default(&dir.join(FILE_TODOS))?;
    let _: Vec<ReviewRecord> = read_json_or_default(&dir.join(FILE_REVIEWS))?;
    let _: GitCanvasData = read_json_or_default(&dir.join(FILE_CANVAS))?;
    let _: GitGuardrailsFile = read_json_or_default(&dir.join(FILE_GUARDRAILS))?;
    let _: Vec<CausalVein> = read_json_or_default(&dir.join(FILE_VEINS))?;
    Ok(())
}

/// Persist a `Project` deterministically into `<project.root_path>/.ambervein/`.
pub fn save_project_to_git_store(project: &Project) -> Result<(), StoreError> {
    save_project_to_git_store_inner(project, None, false, false)
}

/// Persist a `Project` into `<project.root_path>/.ambervein/` while checking for Git merge
/// conflicts / corrupt JSON under the SAME exclusive `.ambervein/.lock` (eliminates TOCTOU
/// window and skips redundant deserialization when the on-disk signature matches `expected_sig`).
pub(crate) fn save_project_to_git_store_checked(
    project: &Project,
    expected_sig: Option<u64>,
    force_verify: bool,
) -> Result<(), StoreError> {
    save_project_to_git_store_inner(project, expected_sig, true, force_verify)
}

fn save_project_to_git_store_inner(
    project: &Project,
    expected_sig: Option<u64>,
    verify_integrity: bool,
    force_verify: bool,
) -> Result<(), StoreError> {
    let root = Path::new(&project.root_path);
    if !root.is_dir() {
        return Err(StoreError::RuleViolation(format!(
            "Project root directory does not exist: {}",
            project.root_path
        )));
    }

    let dir = git_store_dir(root);
    fs::create_dir_all(&dir)?;

    let _lock = FileLockGuard::lock_exclusive(&dir.join(FILE_LOCK))?;

    if verify_integrity && dir.join(FILE_PROJECT).is_file() {
        let current_sig = git_store_signature(root);
        let sig_changed = expected_sig.is_none() || current_sig != expected_sig;
        if (force_verify || sig_changed) && validate_git_store_dir_unlocked(&dir).is_err() {
            return Err(StoreError::RuleViolation(format!(
                "检测到「{}」的 .ambervein/ 元数据存在 Git 合并冲突或 JSON 损坏，已暂停写回以防覆盖队友提交，请先解决冲突",
                project.name
            )));
        }
    }

    // Ensure `.ambervein/.gitignore` ignores transient lock & temp files
    let gitignore_path = dir.join(FILE_GITIGNORE);
    if !gitignore_path.exists() {
        let _ = fs::write(&gitignore_path, ".lock\n*.tmp\n");
    }

    let schema = GitSchemaMeta {
        schema_version: CURRENT_SCHEMA_VERSION,
        format: GIT_STORE_FORMAT.to_string(),
    };

    let mut ignore_patterns = project.ignore_patterns.clone();
    if !ignore_patterns.iter().any(|p| p == GIT_STORE_DIR) {
        ignore_patterns.push(GIT_STORE_DIR.to_string());
    }

    let meta = GitProjectMeta {
        id: project.id.clone(),
        name: project.name.clone(),
        template_id: project.template_id.clone(),
        description: project.description.clone(),
        created_at: project.created_at.clone(),
        updated_at: project.updated_at.clone(),
        ignore_patterns,
        custom_fields: hash_to_btree(&project.custom_fields),
        alias_language: project.alias_language.clone(),
    };

    let mut stages = project.stages.clone();
    stages.sort_by(|a, b| a.order.cmp(&b.order).then_with(|| a.id.cmp(&b.id)));

    let mut todos = project.todos.clone();
    todos.sort_by(|a, b| a.created_at.cmp(&b.created_at).then_with(|| a.id.cmp(&b.id)));

    let mut reviews = project.reviews.clone();
    reviews.sort_by(|a, b| b.created_at.cmp(&a.created_at).then_with(|| a.id.cmp(&b.id)));

    let mut human_locked_nodes = project.human_locked_nodes.clone();
    human_locked_nodes.sort();
    human_locked_nodes.dedup();

    let mut hidden_nodes = project.hidden_nodes.clone();
    hidden_nodes.sort();
    hidden_nodes.dedup();

    let mut virtual_nodes = project.virtual_nodes.clone();
    virtual_nodes.sort_by(|a, b| a.id.cmp(&b.id));

    let mut node_links = project.node_links.clone();
    node_links.sort_by(|a, b| a.id.cmp(&b.id));

    let mut sub_canvases = project.sub_canvases.clone();
    sub_canvases.sort_by(|a, b| a.created_at.cmp(&b.created_at).then_with(|| a.id.cmp(&b.id)));

    let mut arch_guardrails = project.arch_guardrails.clone();
    arch_guardrails.sort_by(|a, b| {
        a.scope
            .cmp(&b.scope)
            .then_with(|| a.path.cmp(&b.path))
            .then_with(|| a.id.cmp(&b.id))
    });

    let mut causal_veins = project.causal_veins.clone();
    causal_veins.sort_by(|a, b| a.created_at.cmp(&b.created_at).then_with(|| a.id.cmp(&b.id)));

    let mut guardrail_changelog = project.guardrail_changelog.clone();
    guardrail_changelog.sort_by(|a, b| {
        b.archived_at
            .cmp(&a.archived_at)
            .then_with(|| a.id.cmp(&b.id))
    });
    guardrail_changelog.truncate(GUARDRAIL_CHANGELOG_LIMIT);

    let mut ide_sync = project.ide_sync.clone();
    // Keep machine-local opt-in & timestamps out of Git-shared `.ambervein/guardrails.json`
    // while preserving team-shared target & git_mode preferences.
    ide_sync.enabled = false;
    ide_sync.last_synced_at = None;
    ide_sync.last_fingerprint = None;
    ide_sync.targets.sort();
    ide_sync.targets.dedup();

    let guardrails_bundle = GitGuardrailsBundle {
        guardrails: arch_guardrails,
        changelog: guardrail_changelog,
        ide_sync,
    };

    let mut change_notices = project.change_notices.clone();
    change_notices.sort_by(|a, b| a.created_at.cmp(&b.created_at).then_with(|| a.id.cmp(&b.id)));

    let canvas = GitCanvasData {
        version_finals: hash_to_btree(&project.version_finals),
        node_stage_links: hash_to_btree(&project.node_stage_links),
        node_notes: hash_to_btree(&project.node_notes),
        node_parent_overrides: hash_to_btree(&project.node_parent_overrides),
        node_orders: project
            .node_orders
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
        human_locked_nodes,
        change_notices,
        node_aliases: hash_to_btree(&project.node_aliases),
        virtual_nodes,
        hidden_nodes,
        node_links,
        node_colors: hash_to_btree(&project.node_colors),
        node_triage: hash_to_btree(&project.node_triage),
        node_roles: project
            .node_roles
            .iter()
            .filter(|(_, role)| role.is_special())
            .map(|(k, v)| (k.clone(), *v))
            .collect(),
        sub_canvases,
    };

    // Two-phase batch staging: serialize & fsync all changed `.tmp` files first so any I/O failure
    // aborts cleanly before renaming any target, then tightly rename all staged files to minimize
    // the cross-file tearing window across the 8 `.ambervein/` JSON files.
    let payloads: Vec<(PathBuf, String)> = vec![
        (dir.join(FILE_SCHEMA), serde_json::to_string_pretty(&schema)?),
        (dir.join(FILE_PROJECT), serde_json::to_string_pretty(&meta)?),
        (dir.join(FILE_STAGES), serde_json::to_string_pretty(&stages)?),
        (dir.join(FILE_TODOS), serde_json::to_string_pretty(&todos)?),
        (dir.join(FILE_REVIEWS), serde_json::to_string_pretty(&reviews)?),
        (dir.join(FILE_CANVAS), serde_json::to_string_pretty(&canvas)?),
        (
            dir.join(FILE_GUARDRAILS),
            serde_json::to_string_pretty(&guardrails_bundle)?,
        ),
        (dir.join(FILE_VEINS), serde_json::to_string_pretty(&causal_veins)?),
    ];

    let mut staged: Vec<(PathBuf, PathBuf)> = Vec::new();
    for (target, serialized) in payloads {
        // Skip disk write if exact byte content is already identical (keeps mtime & git status clean)
        if let Ok(existing) = fs::read_to_string(&target) {
            if existing == serialized {
                continue;
            }
        }
        match write_temp_synced(&target, &serialized) {
            Ok(tmp) => staged.push((tmp, target)),
            Err(e) => {
                for (prev_tmp, _) in staged {
                    let _ = fs::remove_file(prev_tmp);
                }
                return Err(e);
            }
        }
    }

    for (idx, (tmp, target)) in staged.iter().enumerate() {
        if let Err(err) = rename_with_retry(tmp, target) {
            for (rem_tmp, _) in &staged[idx..] {
                let _ = fs::remove_file(rem_tmp);
            }
            return Err(StoreError::Io(err));
        }
    }

    Ok(())
}

fn hash_to_btree(map: &HashMap<String, String>) -> BTreeMap<String, String> {
    map.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
}

fn btree_to_hash(map: BTreeMap<String, String>) -> HashMap<String, String> {
    map.into_iter().collect()
}

fn read_json_file<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T, StoreError> {
    let raw = fs::read_to_string(path)?;
    Ok(serde_json::from_str(&raw)?)
}

fn read_json_or_default<T: for<'de> Deserialize<'de> + Default>(path: &Path) -> Result<T, StoreError> {
    if !path.is_file() {
        return Ok(T::default());
    }
    read_json_file(path)
}

fn write_temp_synced(target: &Path, serialized: &str) -> Result<PathBuf, StoreError> {
    let tmp_name = format!(
        "{}.{}.{}.tmp",
        target
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("data.json"),
        std::process::id(),
        &Uuid::new_v4().to_string()[..6]
    );
    let tmp = target.with_file_name(tmp_name);
    let write_res = (|| -> io::Result<()> {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        f.write_all(serialized.as_bytes())?;
        f.sync_all()?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(StoreError::Io(e));
    }
    Ok(tmp)
}

fn rename_with_retry(tmp: &Path, target: &Path) -> io::Result<()> {
    const BACKOFF_MS: [u64; 10] = [10, 20, 40, 80, 120, 160, 200, 250, 300, 350];
    let mut last_err = None;
    for (attempt, &delay_ms) in BACKOFF_MS.iter().enumerate() {
        match fs::rename(tmp, target) {
            Ok(()) => return Ok(()),
            Err(e) => {
                last_err = Some(e);
                if attempt + 1 < BACKOFF_MS.len() {
                    std::thread::sleep(Duration::from_millis(delay_ms));
                }
            }
        }
    }
    Err(last_err.unwrap_or_else(|| io::Error::other("rename failed")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{
        TodoEvidenceItem, TodoEvidenceKind, TodoPriority, TodoReviewPin, TodoStatus,
        TodoVerificationItem, VerificationStatus,
    };

    fn sample_git_project(root: &Path) -> Project {
        Project {
            id: "proj-git-f2".to_string(),
            name: "GitStoreF2".to_string(),
            root_path: root.to_string_lossy().to_string(),
            template_id: "software_dev".to_string(),
            description: "F2 git store test".to_string(),
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
            ignore_patterns: vec![".git".to_string()],
            stages: vec![],
            reviews: vec![],
            todos: vec![],
            version_finals: HashMap::new(),
            node_stage_links: HashMap::new(),
            node_notes: HashMap::new(),
            custom_fields: HashMap::new(),
            node_parent_overrides: HashMap::new(),
            node_orders: HashMap::new(),
            human_locked_nodes: vec![],
            change_notices: vec![],
            node_aliases: HashMap::new(),
            virtual_nodes: vec![],
            hidden_nodes: vec![],
            node_links: vec![],
            node_colors: HashMap::new(),
            node_triage: HashMap::new(),
            node_roles: HashMap::new(),
            sub_canvases: vec![],
            arch_guardrails: vec![],
            causal_veins: vec![],
            guardrail_changelog: vec![],
            ide_sync: IdeSyncConfig::default(),
            alias_language: None,
            git_sync_enabled: true,
        }
    }

    #[test]
    fn git_store_roundtrips_todo_review_workbench_fields_disk_and_blobs() {
        let tmp = std::env::temp_dir().join(format!("ambervein_git_f2_rt_{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();

        let mut project = sample_git_project(&tmp);
        project.todos.push(TodoItem {
            id: "todo-f2-rich".to_string(),
            title: "Rich Review Todo".to_string(),
            node_path: Some("src/main.rs".to_string()),
            stage_id: None,
            status: TodoStatus::Review,
            priority: TodoPriority::High,
            assignee: "AI".to_string(),
            start_date: None,
            due_date: None,
            tags: vec!["f2".to_string()],
            context: Some("共识：测试持久化".to_string()),
            review_id: None,
            commit_hash: None,
            dispatch_mode: None,
            claimed_by: None,
            claimed_at: None,
            worktree_branch: None,
            related_docs: vec!["docs/spec.md".to_string()],
            verification_matrix: vec![TodoVerificationItem {
                id: "ver-00000001".to_string(),
                scenario: "Build & test".to_string(),
                expected: "All pass".to_string(),
                command: Some("cargo test".to_string()),
                status: VerificationStatus::Pass,
                note: Some("Verified locally".to_string()),
            }],
            review_pins: vec![
                TodoReviewPin {
                    id: "pin-00000001".to_string(),
                    target: "src/main.rs:L10-L20".to_string(),
                    comment: "Handle edge case".to_string(),
                    vein_id: Some("vein-1".to_string()),
                    guardrail_id: Some("gr-1".to_string()),
                    resolved: false,
                    created_at: "2026-01-01T00:00:00Z".to_string(),
                    resolved_at: None,
                },
                TodoReviewPin {
                    id: "pin-00000002".to_string(),
                    target: "src/lib.rs#init".to_string(),
                    comment: "Fixed".to_string(),
                    vein_id: None,
                    guardrail_id: None,
                    resolved: true,
                    created_at: "2026-01-01T00:00:00Z".to_string(),
                    resolved_at: Some("2026-01-02T00:00:00Z".to_string()),
                },
            ],
            evidences: vec![TodoEvidenceItem {
                id: "ev-00000001".to_string(),
                path: "artifacts/demo.png".to_string(),
                kind: TodoEvidenceKind::Image,
                label: Some("Screenshot".to_string()),
                created_at: "2026-01-01T00:00:00Z".to_string(),
            }],
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-02T00:00:00Z".to_string(),
        });

        // 1. Save & reload from disk
        save_project_to_git_store(&project).unwrap();
        let todos_json_bytes_1 = fs::read(git_store_dir(&tmp).join(FILE_TODOS)).unwrap();
        let schema_json: GitSchemaMeta =
            read_json_file(&git_store_dir(&tmp).join(FILE_SCHEMA)).unwrap();
        assert_eq!(schema_json.schema_version, 2);

        let loaded = load_project_from_git_store(&tmp).unwrap();
        assert_eq!(loaded.todos.len(), 1);
        let t = &loaded.todos[0];
        assert_eq!(t.verification_matrix, project.todos[0].verification_matrix);
        assert_eq!(t.review_pins, project.todos[0].review_pins);
        assert_eq!(t.evidences, project.todos[0].evidences);

        // Deterministic re-save produces byte-identical todos.json
        save_project_to_git_store(&loaded).unwrap();
        let todos_json_bytes_2 = fs::read(git_store_dir(&tmp).join(FILE_TODOS)).unwrap();
        assert_eq!(todos_json_bytes_1, todos_json_bytes_2);

        // 2. Round-trip via in-memory blobs
        let mut blobs = BTreeMap::new();
        for name in TRACKED_FILES {
            let p = git_store_dir(&tmp).join(name);
            if p.is_file() {
                blobs.insert(name.to_string(), fs::read(p).unwrap());
            }
        }
        let from_blobs = parse_project_from_git_store_blobs(&project, &blobs)
            .unwrap()
            .expect("should parse project from blobs");
        assert_eq!(from_blobs.todos.len(), 1);
        assert_eq!(
            from_blobs.todos[0].verification_matrix,
            project.todos[0].verification_matrix
        );
        assert_eq!(from_blobs.todos[0].review_pins, project.todos[0].review_pins);
        assert_eq!(from_blobs.todos[0].evidences, project.todos[0].evidences);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn git_store_reads_legacy_todos_json_without_review_workbench_fields() {
        let tmp = std::env::temp_dir().join(format!("ambervein_git_f2_legacy_{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();

        let project = sample_git_project(&tmp);
        save_project_to_git_store(&project).unwrap();

        // Overwrite todos.json with a legacy v2 todo lacking verification_matrix / review_pins / evidences
        let legacy_todos = r#"[
  {
    "id": "todo-legacy",
    "title": "Legacy Task",
    "node_path": "src/old.rs",
    "stage_id": null,
    "status": "in_progress",
    "priority": "medium",
    "assignee": "Human",
    "start_date": null,
    "due_date": null,
    "tags": [],
    "created_at": "2025-12-01T00:00:00Z",
    "updated_at": "2025-12-01T00:00:00Z"
  }
]"#;
        fs::write(git_store_dir(&tmp).join(FILE_TODOS), legacy_todos).unwrap();

        let loaded = load_project_from_git_store(&tmp).unwrap();
        assert_eq!(loaded.todos.len(), 1);
        let lt = &loaded.todos[0];
        assert_eq!(lt.id, "todo-legacy");
        assert!(lt.verification_matrix.is_empty());
        assert!(lt.review_pins.is_empty());
        assert!(lt.evidences.is_empty());

        // Also check parse_project_from_git_store_blobs with legacy todos.json
        let mut blobs = BTreeMap::new();
        blobs.insert(
            FILE_PROJECT.to_string(),
            fs::read(git_store_dir(&tmp).join(FILE_PROJECT)).unwrap(),
        );
        blobs.insert(FILE_TODOS.to_string(), legacy_todos.as_bytes().to_vec());
        let parsed = parse_project_from_git_store_blobs(&project, &blobs)
            .unwrap()
            .unwrap();
        assert_eq!(parsed.todos.len(), 1);
        assert!(parsed.todos[0].verification_matrix.is_empty());
        assert!(parsed.todos[0].review_pins.is_empty());
        assert!(parsed.todos[0].evidences.is_empty());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn git_store_roundtrips_alias_language_and_vein_aliases() {
        use crate::models::{CausalVeinCrossLink, CausalVeinNode, VeinLayout, VeinPerspective};

        let tmp = std::env::temp_dir().join(format!("ambervein_git_i18n_{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();

        let mut project = sample_git_project(&tmp);
        project.alias_language = Some("zh-CN".to_string());
        project.causal_veins.push(CausalVein {
            id: "vein-i18n-1".to_string(),
            title: "Persistence Flow".to_string(),
            title_alias: Some("持久化主链路".to_string()),
            rationale: "Atomic store writes keep `.ambervein/` deterministic.".to_string(),
            rationale_alias: Some("原子落盘保证 .ambervein/ 确定性。".to_string()),
            layout: VeinLayout::Logic,
            perspective: Some(VeinPerspective::Flow),
            spine: vec![CausalVeinNode {
                id: Some("n1".to_string()),
                path: "src/store.rs".to_string(),
                symbol: None,
                label: None,
                relation: Some("writes".to_string()),
                relation_alias: Some("写入".to_string()),
                note: Some("Entrypoint for store writes".to_string()),
                note_alias: Some("存储写入入口".to_string()),
                side: None,
                branches: vec![CausalVeinNode {
                    id: Some("n2".to_string()),
                    path: "src/git_store.rs".to_string(),
                    symbol: None,
                    label: None,
                    relation: Some("persists".to_string()),
                    relation_alias: Some("持久化".to_string()),
                    note: None,
                    note_alias: None,
                    side: None,
                    branches: vec![],
                }],
            }],
            cross_links: vec![CausalVeinCrossLink {
                from_path: "src/git_store.rs".to_string(),
                to_path: "src/store.rs".to_string(),
                label: Some("reloads".to_string()),
                label_alias: Some("回读校验".to_string()),
            }],
            color: Some("#f59e0b".to_string()),
            pin_to_ide_rules: true,
            human_locked: false,
            created_at: "2026-06-01T00:00:00Z".to_string(),
            updated_at: "2026-06-01T00:00:00Z".to_string(),
        });

        save_project_to_git_store(&project).unwrap();
        let loaded = load_project_from_git_store(&tmp).unwrap();
        assert_eq!(loaded.alias_language.as_deref(), Some("zh-CN"));
        assert_eq!(loaded.causal_veins.len(), 1);
        let v = &loaded.causal_veins[0];
        assert_eq!(v.title_alias.as_deref(), Some("持久化主链路"));
        assert_eq!(
            v.rationale_alias.as_deref(),
            Some("原子落盘保证 .ambervein/ 确定性。")
        );
        assert_eq!(v.spine[0].relation_alias.as_deref(), Some("写入"));
        assert_eq!(v.spine[0].note_alias.as_deref(), Some("存储写入入口"));
        assert_eq!(
            v.spine[0].branches[0].relation_alias.as_deref(),
            Some("持久化")
        );
        assert_eq!(v.cross_links[0].label_alias.as_deref(), Some("回读校验"));

        let mut blobs = BTreeMap::new();
        for name in TRACKED_FILES {
            let p = git_store_dir(&tmp).join(name);
            if p.is_file() {
                blobs.insert(name.to_string(), fs::read(p).unwrap());
            }
        }
        let from_blobs = parse_project_from_git_store_blobs(&project, &blobs)
            .unwrap()
            .unwrap();
        assert_eq!(from_blobs.alias_language.as_deref(), Some("zh-CN"));
        assert_eq!(
            from_blobs.causal_veins[0].title_alias.as_deref(),
            Some("持久化主链路")
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn save_project_to_git_store_checked_rejects_corrupt_store_under_exclusive_lock() {
        let tmp = std::env::temp_dir().join(format!("ambervein_git_checked_{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();

        let mut project = sample_git_project(&tmp);
        save_project_to_git_store(&project).unwrap();
        let initial_sig = git_store_signature(&tmp);

        // Corrupt todos.json externally (simulating merge conflict arriving after lock_and_reload)
        let todos_path = git_store_dir(&tmp).join(FILE_TODOS);
        let conflict_body = "<<<<<<< HEAD\n[]\n=======\n[]\n>>>>>>> main\n";
        fs::write(&todos_path, conflict_body).unwrap();

        project.description = "Attempted overwrite".to_string();
        let err = save_project_to_git_store_checked(&project, initial_sig, false)
            .expect_err("corrupt .ambervein/ must block checked save");
        assert!(matches!(err, StoreError::RuleViolation(_)));
        // Verify conflict markers were NOT clobbered
        assert_eq!(fs::read_to_string(&todos_path).unwrap(), conflict_body);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn has_git_store_and_signature_handle_missing_empty_and_mutated_dirs() {
        let tmp = std::env::temp_dir().join(format!("ambervein_git_sig_{}", Uuid::new_v4()));
        assert!(!has_git_store(&tmp));
        assert!(git_store_signature(&tmp).is_none());

        // Empty `.ambervein` dir and untracked `.lock` file do not constitute a git store
        let store_dir = git_store_dir(&tmp);
        fs::create_dir_all(&store_dir).unwrap();
        assert!(!has_git_store(&tmp));
        assert!(git_store_signature(&tmp).is_none());
        fs::write(store_dir.join(FILE_LOCK), "").unwrap();
        assert!(!has_git_store(&tmp));
        assert!(git_store_signature(&tmp).is_none());

        let mut project = sample_git_project(&tmp);
        save_project_to_git_store(&project).unwrap();
        assert!(has_git_store(&tmp));
        let sig1 = git_store_signature(&tmp).expect("signature present after save");

        // Mutating tracked file changes signature
        project.description = "Updated description with different length".to_string();
        save_project_to_git_store(&project).unwrap();
        let sig2 = git_store_signature(&tmp).expect("signature present after mutation");
        assert_ne!(sig1, sig2);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn load_and_save_reject_missing_root_missing_store_and_future_schema() {
        let missing_root = std::env::temp_dir().join(format!("ambervein_git_no_root_{}", Uuid::new_v4()));
        let project = sample_git_project(&missing_root);
        assert!(matches!(
            save_project_to_git_store(&project),
            Err(StoreError::RuleViolation(_))
        ));
        assert!(matches!(
            load_project_from_git_store(&missing_root),
            Err(StoreError::RuleViolation(_))
        ));

        // Future schema version rejected on both disk load and blob parse
        let tmp = std::env::temp_dir().join(format!("ambervein_git_future_{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();
        let project2 = sample_git_project(&tmp);
        save_project_to_git_store(&project2).unwrap();

        let future_schema = serde_json::json!({
            "schema_version": CURRENT_SCHEMA_VERSION + 10,
            "format": GIT_STORE_FORMAT
        });
        let future_bytes = serde_json::to_vec_pretty(&future_schema).unwrap();
        fs::write(git_store_dir(&tmp).join(FILE_SCHEMA), &future_bytes).unwrap();

        let err_disk = load_project_from_git_store(&tmp).unwrap_err();
        assert!(matches!(err_disk, StoreError::RuleViolation(_)));
        assert!(err_disk.to_string().contains("newer than supported"));

        let mut blobs = BTreeMap::new();
        blobs.insert(
            FILE_PROJECT.to_string(),
            fs::read(git_store_dir(&tmp).join(FILE_PROJECT)).unwrap(),
        );
        blobs.insert(FILE_SCHEMA.to_string(), future_bytes);
        let err_blob = parse_project_from_git_store_blobs(&project2, &blobs).unwrap_err();
        assert!(matches!(err_blob, StoreError::RuleViolation(_)));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn load_rejects_corrupted_truncated_and_conflict_marked_json_across_all_tracked_files() {
        let tmp = std::env::temp_dir().join(format!("ambervein_git_corrupt_{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();
        let project = sample_git_project(&tmp);
        save_project_to_git_store(&project).unwrap();

        let dir = git_store_dir(&tmp);
        for file_name in TRACKED_FILES {
            let p = dir.join(file_name);
            let backup = fs::read(&p).unwrap();

            for bad_payload in [
                "",
                "{",
                "{\"id\": \"truncated",
                "<<<<<<< HEAD\n[]\n=======\n{}\n>>>>>>> main\n",
                "12345",
            ] {
                fs::write(&p, bad_payload).unwrap();
                let res = load_project_from_git_store(&tmp);
                assert!(
                    matches!(res, Err(StoreError::Json(_))),
                    "file '{}' with payload {:?} should fail with StoreError::Json, got {:?}",
                    file_name,
                    bad_payload,
                    res.err()
                );
            }

            fs::write(&p, backup).unwrap();
        }

        // Blob parser: missing project.json -> Ok(None); empty secondary blobs -> defaults; corrupt blob -> Err(Json)
        let empty_blobs = BTreeMap::new();
        assert!(parse_project_from_git_store_blobs(&project, &empty_blobs)
            .unwrap()
            .is_none());

        let mut partial_blobs = BTreeMap::new();
        partial_blobs.insert(FILE_PROJECT.to_string(), fs::read(dir.join(FILE_PROJECT)).unwrap());
        partial_blobs.insert(FILE_SCHEMA.to_string(), Vec::new());
        partial_blobs.insert(FILE_TODOS.to_string(), Vec::new());
        let parsed = parse_project_from_git_store_blobs(&project, &partial_blobs)
            .unwrap()
            .unwrap();
        assert!(parsed.todos.is_empty());
        assert_eq!(parsed.root_path, project.root_path);

        partial_blobs.insert(FILE_TODOS.to_string(), b"[{truncated".to_vec());
        assert!(matches!(
            parse_project_from_git_store_blobs(&project, &partial_blobs),
            Err(StoreError::Json(_))
        ));

        // ProjectStore::open on truncated/corrupt ambervein_store.json returns StoreError::Json without clobbering
        let corrupt_store_path = tmp.join("corrupt_store.json");
        fs::write(&corrupt_store_path, "{\"schema_version\": 2, \"projects\": [").unwrap();
        let open_err = crate::store::ProjectStore::open(&corrupt_store_path)
            .err()
            .expect("corrupt store.json must fail to open");
        assert!(matches!(open_err, StoreError::Json(_)));
        assert_eq!(
            fs::read_to_string(&corrupt_store_path).unwrap(),
            "{\"schema_version\": 2, \"projects\": ["
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn load_defaults_missing_secondary_files_and_supports_legacy_bare_guardrails_array() {
        use crate::models::GuardrailOrigin;

        let tmp = std::env::temp_dir().join(format!("ambervein_git_minimal_{}", Uuid::new_v4()));
        let dir = git_store_dir(&tmp);
        fs::create_dir_all(&dir).unwrap();

        // Only project.json present (no schema.json, stages.json, todos.json, etc.)
        let minimal_project = serde_json::json!({
            "id": "min-1",
            "name": "MinimalRepo",
            "template_id": "software_dev",
            "description": "",
            "created_at": "2026-01-01T00:00:00Z",
            "updated_at": "2026-01-01T00:00:00Z",
            "ignore_patterns": [".git"]
        });
        fs::write(
            dir.join(FILE_PROJECT),
            serde_json::to_string_pretty(&minimal_project).unwrap(),
        )
        .unwrap();

        let loaded = load_project_from_git_store(&tmp).unwrap();
        assert_eq!(loaded.id, "min-1");
        assert!(loaded.git_sync_enabled);
        assert!(loaded.ignore_patterns.iter().any(|p| p == GIT_STORE_DIR));
        assert!(loaded.stages.is_empty());
        assert!(loaded.todos.is_empty());
        assert!(loaded.arch_guardrails.is_empty());
        assert!(loaded.causal_veins.is_empty());

        // Legacy bare-array guardrails.json compatibility (disk & blobs)
        let legacy_guardrails = vec![ArchGuardrail {
            id: "gr-legacy".to_string(),
            title: "Legacy Guardrail".to_string(),
            why_it_matters: "Keep compat".to_string(),
            path: "src/lib.rs".to_string(),
            symbols: vec!["init".to_string()],
            scope: None,
            when_to_use: "Always".to_string(),
            anti_pattern: "None".to_string(),
            forbidden_patterns: vec![],
            origin: GuardrailOrigin::HumanLocked,
            supersedes: vec![],
            retire_proposal: None,
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        }];
        let legacy_bytes = serde_json::to_vec_pretty(&legacy_guardrails).unwrap();
        fs::write(dir.join(FILE_GUARDRAILS), &legacy_bytes).unwrap();

        let loaded2 = load_project_from_git_store(&tmp).unwrap();
        assert_eq!(loaded2.arch_guardrails.len(), 1);
        assert_eq!(loaded2.arch_guardrails[0].id, "gr-legacy");
        assert!(loaded2.guardrail_changelog.is_empty());

        let mut blobs = BTreeMap::new();
        blobs.insert(FILE_PROJECT.to_string(), fs::read(dir.join(FILE_PROJECT)).unwrap());
        blobs.insert(FILE_GUARDRAILS.to_string(), legacy_bytes);
        let from_blobs = parse_project_from_git_store_blobs(&loaded2, &blobs)
            .unwrap()
            .unwrap();
        assert_eq!(from_blobs.arch_guardrails.len(), 1);
        assert_eq!(from_blobs.arch_guardrails[0].id, "gr-legacy");

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn save_sorts_dedups_truncates_changelog_filters_normal_roles_and_preserves_custom_gitignore() {
        use crate::models::{GuardrailRetireKind, IdeSyncTarget, StageStatus};

        let tmp = std::env::temp_dir().join(format!("ambervein_git_det_{}", Uuid::new_v4()));
        let dir = git_store_dir(&tmp);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(FILE_GITIGNORE), "# user custom\n.lock\n*.tmp\n").unwrap();

        let mut project = sample_git_project(&tmp);
        project.human_locked_nodes = vec!["z.rs".into(), "a.rs".into(), "a.rs".into()];
        project.hidden_nodes = vec!["b.rs".into(), "a.rs".into(), "b.rs".into()];
        project.node_roles.insert("normal.rs".into(), NodeRole::Normal);
        project.node_roles.insert("conv.rs".into(), NodeRole::Converge);
        project.ide_sync.targets = vec![
            IdeSyncTarget::Cursor,
            IdeSyncTarget::ClaudeMd,
            IdeSyncTarget::Cursor,
        ];
        project.stages = vec![
            BusinessStage {
                id: "st-2".into(),
                name: "Second".into(),
                order: 2,
                status: StageStatus::NotStarted,
                progress: 0,
                owner: String::new(),
                start_date: None,
                due_date: None,
                color: "#000".into(),
                deliverables: vec![],
            },
            BusinessStage {
                id: "st-1".into(),
                name: "First".into(),
                order: 1,
                status: StageStatus::InProgress,
                progress: 50,
                owner: String::new(),
                start_date: None,
                due_date: None,
                color: "#fff".into(),
                deliverables: vec![],
            },
        ];
        for i in 0..(GUARDRAIL_CHANGELOG_LIMIT + 5) {
            project.guardrail_changelog.push(GuardrailChangeEntry {
                id: format!("gr-{:02}", i),
                title: format!("Rule {}", i),
                old_path: "src/a.rs".into(),
                action: GuardrailRetireKind::Removed,
                target_path: None,
                replaced_by: None,
                reason: "done".into(),
                archived_at: format!("2026-01-{:02}T00:00:00Z", (i % 28) + 1),
            });
        }

        save_project_to_git_store(&project).unwrap();

        // Custom .gitignore preserved verbatim
        assert_eq!(
            fs::read_to_string(dir.join(FILE_GITIGNORE)).unwrap(),
            "# user custom\n.lock\n*.tmp\n"
        );

        let loaded = load_project_from_git_store(&tmp).unwrap();
        assert_eq!(loaded.human_locked_nodes, vec!["a.rs", "z.rs"]);
        assert_eq!(loaded.hidden_nodes, vec!["a.rs", "b.rs"]);
        assert!(!loaded.node_roles.contains_key("normal.rs"));
        assert_eq!(loaded.node_roles.get("conv.rs"), Some(&NodeRole::Converge));
        assert_eq!(loaded.stages[0].id, "st-1");
        assert_eq!(loaded.stages[1].id, "st-2");
        assert_eq!(loaded.guardrail_changelog.len(), GUARDRAIL_CHANGELOG_LIMIT);
        assert_eq!(loaded.ide_sync.targets.len(), 2);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn concurrent_git_store_save_and_load_stress_never_corrupts_or_leaks_tmp_files() {
        let tmp = std::env::temp_dir().join(format!("ambervein_git_stress_{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();
        let seed = sample_git_project(&tmp);
        save_project_to_git_store(&seed).unwrap();

        let mut handles = Vec::new();
        for w in 0..4 {
            let root = tmp.clone();
            handles.push(std::thread::spawn(move || {
                for iter in 0..15 {
                    let mut p = sample_git_project(&root);
                    p.description = format!("writer-{}-iter-{}", w, iter);
                    save_project_to_git_store(&p).expect("concurrent save");
                }
            }));
        }
        for _ in 0..4 {
            let root = tmp.clone();
            handles.push(std::thread::spawn(move || {
                for _ in 0..15 {
                    let loaded = load_project_from_git_store(&root).expect("concurrent load");
                    assert_eq!(loaded.id, "proj-git-f2");
                }
            }));
        }
        for h in handles {
            h.join().expect("worker thread panicked");
        }

        // Verify zero leftover .tmp files in `.ambervein/`
        for entry in fs::read_dir(git_store_dir(&tmp)).unwrap().flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            assert!(!name.ends_with(".tmp"), "unexpected leftover tmp file: {}", name);
        }

        let _ = fs::remove_dir_all(&tmp);
    }
}
