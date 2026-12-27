use crate::guardrails::evaluate_project_guardrails;
use crate::models::{
    BrokenLogicLinkItem, CausalVein, CausalVeinStatusView, GuardrailFreshness, GuardrailOrigin,
    GuardrailStatusView, IdeGitMode, IdeSyncConfig, IdeSyncFileAction, IdeSyncFilePlan,
    IdeSyncPreview, IdeSyncResult, IdeSyncSkippedItem, IdeSyncTarget, IdeUninstallResult, LinkKind,
    NodeLink, NodeRole, Project, VeinFreshness,
};
use crate::scanner::{
    normalize_rel, rel_eq_normalized as rel_eq_ci, resolve_node_path, validate_rel_path, ScanError,
};
use crate::storage_lock::FileLockGuard;
use crate::veins::{
    collect_vein_covered_pairs, collect_vein_cursor_globs, evaluate_project_causal_veins,
    format_vein_detail_card, path_key,
};
use chrono::Utc;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;
use uuid::Uuid;

pub const MANAGED_BLOCK_START_PREFIX: &str = "<!-- ambervein:guardrails:start";
pub const MANAGED_BLOCK_END: &str = "<!-- ambervein:guardrails:end -->";

const EXCLUDE_BLOCK_START: &str = "# ambervein:guardrails:start";
const EXCLUDE_BLOCK_END: &str = "# ambervein:guardrails:end";

const CURSOR_RULES_DIR: &str = ".cursor/rules";
const CURSOR_FILE_PREFIX: &str = "ambervein-guardrails-";
const CURSOR_VEIN_FILE_PREFIX: &str = "ambervein-vein-";
const CURSOR_FILE_EXT: &str = ".mdc";
const AGENTS_RULES_PATH: &str = ".agents/rules/ambervein-guardrails.md";

const MAX_COMPILED_LOGIC_LINKS: usize = 24;
const MAX_LOGIC_NOTE_CHARS: usize = 140;
const MAX_LOGIC_ALIAS_CHARS: usize = 28;

/// Internal compiled file operation ready for preview or atomic execution.
struct PlannedFileOp {
    relative_path: String,
    target_label: String,
    action: IdeSyncFileAction,
    managed_block_only: bool,
    guardrail_count: usize,
    existing_content: Option<String>,
    next_content: Option<String>,
    is_git_exclude: bool,
}

/// Canonicalize and normalize an `IdeSyncConfig` (deduplicate & deterministically sort targets).
pub fn normalize_ide_sync_config(mut config: IdeSyncConfig) -> IdeSyncConfig {
    let mut seen = BTreeSet::new();
    let mut normalized = Vec::new();
    for t in config.targets {
        if seen.insert(t) {
            normalized.push(t);
        }
    }
    normalized.sort();
    config.targets = normalized;
    config
}

/// Deterministic FNV-1a 64-bit hex fingerprint (stable across platforms & Rust versions).
pub fn stable_fingerprint_hex(input: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in input.as_bytes() {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{:016x}", hash)
}

/// Slugify a guardrail scope into a deterministic filename-safe suffix for Cursor `.mdc`.
pub fn scope_to_cursor_slug(scope: Option<&str>) -> String {
    let Some(raw) = scope.map(str::trim).filter(|s| !s.is_empty()) else {
        return "global".to_string();
    };
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
    }
    let trimmed = slug.trim_matches('-').to_string();
    if trimmed.is_empty() {
        format!("scope-{}", &stable_fingerprint_hex(raw)[..8])
    } else if trimmed.len() > 40 {
        format!("{}-{}", trimmed[..31].trim_end_matches('-'), &stable_fingerprint_hex(raw)[..8])
    } else {
        trimmed
    }
}

/// Slugify a `CausalVein` ID into a deterministic filename-safe suffix for `.cursor/rules/ambervein-vein-<slug>.mdc`.
pub fn vein_id_to_cursor_slug(vein_id: &str) -> String {
    let trimmed = vein_id.trim();
    let stripped = if trimmed
        .get(..5)
        .is_some_and(|head| head.eq_ignore_ascii_case("vein-"))
    {
        trimmed[5..].trim()
    } else {
        trimmed
    };
    if stripped.is_empty() {
        format!("id-{}", &stable_fingerprint_hex(trimmed)[..8])
    } else {
        scope_to_cursor_slug(Some(stripped))
    }
}

fn is_symlink_or_reparse(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        meta.file_type().is_symlink()
            || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

/// Resolve a safe path strictly inside `project_root` (blocking symlinks, dangling symlinks,
/// and Windows NTFS junctions along every segment).
fn safe_target_path(project_root: &Path, rel: &str) -> Result<PathBuf, String> {
    let norm = validate_rel_path(rel).map_err(|e| format!("Invalid target path '{}': {}", rel, e))?;
    let canonical_root = fs::canonicalize(project_root)
        .map_err(|e| format!("Project root unavailable ({}): {}", project_root.display(), e))?;

    let mut cursor = canonical_root.clone();
    for seg in norm.split('/') {
        cursor.push(seg);
        match fs::symlink_metadata(&cursor) {
            Ok(meta) => {
                if is_symlink_or_reparse(&meta) {
                    return Err(format!(
                        "Target path '{}' traverses or ends at a symlink (refused)",
                        norm
                    ));
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(format!(
                    "Cannot inspect target path '{}': {}",
                    cursor.display(),
                    e
                ));
            }
        }
    }

    if !cursor.starts_with(&canonical_root) {
        return Err(format!(
            "Target path '{}' escapes project root",
            norm
        ));
    }
    Ok(cursor)
}

fn is_non_symlink_regular_file(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|m| !is_symlink_or_reparse(&m) && m.is_file())
        .unwrap_or(false)
}

fn is_non_symlink_dir(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|m| !is_symlink_or_reparse(&m) && m.is_dir())
        .unwrap_or(false)
}

fn is_path_symlink_if_exists(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|m| is_symlink_or_reparse(&m))
        .unwrap_or(false)
}

/// Verify that `dir` looks like a genuine Git repository metadata directory (`HEAD` file + `objects/` dir).
fn is_genuine_git_common_dir(dir: &Path) -> bool {
    is_non_symlink_regular_file(&dir.join("HEAD")) && is_non_symlink_dir(&dir.join("objects"))
}

/// Verify whether a `.git` file's `gitdir` target is legitimately linked to `canonical_root`:
/// either inside `canonical_root`, a genuine linked worktree with a matching back-pointer in
/// `<git_dir>/gitdir`, or a genuine submodule residing under an ancestor's `.git/modules/`.
fn is_authorized_git_dir(canonical_root: &Path, canonical_git_dir: &Path) -> bool {
    if canonical_git_dir.starts_with(canonical_root) {
        return true;
    }
    // 1. Linked worktree back-pointer: `<git_dir>/gitdir` must point back to `<root>/.git`
    let back_ptr_file = canonical_git_dir.join("gitdir");
    if is_non_symlink_regular_file(&back_ptr_file) {
        if let Ok(raw_back) = fs::read_to_string(&back_ptr_file) {
            let trimmed = raw_back.trim();
            if !trimmed.is_empty() {
                let back_path = if Path::new(trimmed).is_absolute() {
                    PathBuf::from(trimmed)
                } else {
                    canonical_git_dir.join(trimmed)
                };
                if let (Ok(canon_back), Ok(canon_dot_git)) = (
                    fs::canonicalize(&back_path),
                    fs::canonicalize(canonical_root.join(".git")),
                ) {
                    if canon_back == canon_dot_git {
                        return true;
                    }
                }
            }
        }
    }
    // 2. Submodule inside an ancestor's `.git/modules/` directory
    if is_non_symlink_regular_file(&canonical_git_dir.join("HEAD")) {
        for ancestor in canonical_root.ancestors().skip(1) {
            let modules_root = ancestor.join(".git").join("modules");
            if let Ok(canon_modules) = fs::canonicalize(&modules_root) {
                if canonical_git_dir.starts_with(&canon_modules) {
                    return true;
                }
            }
        }
    }
    false
}

/// Locate `.git/info/exclude` for a standard repo or genuine linked worktree (without spawning `git`),
/// strictly rejecting symlink escapes and arbitrary unverified `gitdir:`/`commondir` targets.
fn resolve_git_info_exclude(project_root: &Path) -> Option<PathBuf> {
    let canonical_root = fs::canonicalize(project_root).ok()?;
    let dot_git = canonical_root.join(".git");
    let dot_git_meta = fs::symlink_metadata(&dot_git).ok()?;
    if is_symlink_or_reparse(&dot_git_meta) {
        return None;
    }

    let base_git_dir = if dot_git_meta.is_dir() {
        dot_git
    } else if dot_git_meta.is_file() {
        let raw = fs::read_to_string(&dot_git).ok()?;
        let line = raw.lines().next()?.trim();
        let rest = line.strip_prefix("gitdir:")?.trim();
        if rest.is_empty() {
            return None;
        }
        let git_dir_raw = if Path::new(rest).is_absolute() {
            PathBuf::from(rest)
        } else {
            canonical_root.join(rest)
        };
        let canonical_git_dir = fs::canonicalize(&git_dir_raw).ok()?;
        if !canonical_git_dir.is_dir()
            || !is_authorized_git_dir(&canonical_root, &canonical_git_dir)
        {
            return None;
        }

        // Linked worktrees share commondir's `info/exclude` if `commondir` file exists
        let commondir_file = canonical_git_dir.join("commondir");
        if commondir_file.exists() {
            if !is_non_symlink_regular_file(&commondir_file) {
                return None;
            }
            let rel_common = fs::read_to_string(&commondir_file).ok()?;
            let trimmed = rel_common.trim();
            if trimmed.is_empty() {
                return None;
            }
            let common_raw = if Path::new(trimmed).is_absolute() {
                PathBuf::from(trimmed)
            } else {
                canonical_git_dir.join(trimmed)
            };
            let canonical_common = fs::canonicalize(&common_raw).ok()?;
            if !is_genuine_git_common_dir(&canonical_common)
                || (!canonical_common.starts_with(&canonical_root)
                    && !canonical_git_dir.starts_with(&canonical_common))
            {
                return None;
            }
            canonical_common
        } else {
            if !canonical_git_dir.starts_with(&canonical_root)
                && !is_genuine_git_common_dir(&canonical_git_dir)
            {
                return None;
            }
            canonical_git_dir
        }
    } else {
        return None;
    };

    let info_dir = base_git_dir.join("info");
    if is_path_symlink_if_exists(&info_dir) {
        return None;
    }
    let exclude_path = info_dir.join("exclude");
    if is_path_symlink_if_exists(&exclude_path) {
        return None;
    }
    Some(exclude_path)
}

fn ide_sync_lock_path(canonical_root: &Path) -> PathBuf {
    let key = stable_fingerprint_hex(&canonical_root.to_string_lossy());
    std::env::temp_dir()
        .join("ambervein-ide-sync-locks")
        .join(format!("{}.lock", key))
}

fn write_file_atomic(target: &Path, content: &str) -> Result<(), String> {
    if is_path_symlink_if_exists(target) {
        return Err(format!(
            "Refusing to write through symlink '{}'",
            target.display()
        ));
    }
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create dir '{}': {}", parent.display(), e))?;
    }
    let tmp_name = format!(
        ".{}.{}.{}.tmp",
        target
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("ambervein"),
        std::process::id(),
        &Uuid::new_v4().to_string()[..6]
    );
    let tmp = target.with_file_name(tmp_name);
    {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .map_err(|e| format!("Failed to create temp file '{}': {}", tmp.display(), e))?;
        f.write_all(content.as_bytes())
            .and_then(|()| f.sync_all())
            .map_err(|e| {
                let _ = fs::remove_file(&tmp);
                format!("Failed to write temp file '{}': {}", tmp.display(), e)
            })?;
    }

    let mut last_err = None;
    for attempt in 0..8 {
        match fs::rename(&tmp, target) {
            Ok(()) => {
                last_err = None;
                break;
            }
            Err(e) => {
                last_err = Some(e);
                if attempt < 7 {
                    std::thread::sleep(Duration::from_millis(15 * (attempt as u64 + 1)));
                }
            }
        }
    }
    if let Some(err) = last_err {
        let _ = fs::remove_file(&tmp);
        return Err(format!("Failed to replace '{}': {}", target.display(), err));
    }
    Ok(())
}

/// Extract the `hash=<hex>` value from an existing managed block start marker if present.
fn extract_managed_block_hash(content: &str) -> Option<String> {
    let start = content.find(MANAGED_BLOCK_START_PREFIX)?;
    let tail = &content[start..];
    let end_tag = tail.find("-->")?;
    let header = &tail[..end_tag];
    let hash_pos = header.find("hash=")?;
    let after = &header[hash_pos + 5..];
    let token: String = after
        .chars()
        .take_while(|c| c.is_ascii_hexdigit())
        .collect();
    if token.is_empty() {
        None
    } else {
        Some(token)
    }
}

/// Replace or append an idempotent managed block inside a Markdown document, preserving all user prose.
pub fn upsert_managed_markdown_block(existing: Option<&str>, block: &str) -> String {
    let Some(raw) = existing else {
        return format!("{}\n", block.trim_end());
    };

    if let Some(start_idx) = raw.find(MANAGED_BLOCK_START_PREFIX) {
        if let Some(end_rel) = raw[start_idx..].find(MANAGED_BLOCK_END) {
            let end_idx = start_idx + end_rel + MANAGED_BLOCK_END.len();
            let mut out = String::with_capacity(raw.len() + block.len());
            out.push_str(&raw[..start_idx]);
            out.push_str(block.trim_end());
            out.push_str(&raw[end_idx..]);
            if !out.ends_with('\n') {
                out.push('\n');
            }
            return out;
        }
    }

    // No existing block: append cleanly with a blank line separator
    let trimmed = raw.trim_end_matches(['\r', '\n']);
    if trimmed.is_empty() {
        format!("{}\n", block.trim_end())
    } else {
        format!("{}\n\n{}\n", trimmed, block.trim_end())
    }
}

/// Remove an AmberVein managed block from a Markdown document.
/// Returns `Ok(None)` if no managed block existed, `Ok(Some(None))` if removing the block leaves an
/// empty file (caller may delete the file), or `Ok(Some(Some(remaining)))` if user prose remains.
pub fn strip_managed_markdown_block(raw: &str) -> Option<Option<String>> {
    let start_idx = raw.find(MANAGED_BLOCK_START_PREFIX)?;
    let end_rel = raw[start_idx..].find(MANAGED_BLOCK_END)?;
    let end_idx = start_idx + end_rel + MANAGED_BLOCK_END.len();

    let before = raw[..start_idx].trim_end_matches(['\r', '\n']);
    let after = raw[end_idx..].trim_start_matches(['\r', '\n']);

    let combined = match (before.is_empty(), after.is_empty()) {
        (true, true) => return Some(None),
        (true, false) => format!("{}\n", after.trim_end_matches(['\r', '\n'])),
        (false, true) => format!("{}\n", before),
        (false, false) => format!("{}\n\n{}\n", before, after.trim_end_matches(['\r', '\n'])),
    };
    Some(Some(combined))
}

fn upsert_exclude_block(existing: Option<&str>, patterns: &[String]) -> String {
    let block = if patterns.is_empty() {
        String::new()
    } else {
        let mut lines = Vec::with_capacity(patterns.len() + 2);
        lines.push(EXCLUDE_BLOCK_START.to_string());
        for p in patterns {
            lines.push(p.clone());
        }
        lines.push(EXCLUDE_BLOCK_END.to_string());
        lines.join("\n")
    };

    let Some(raw) = existing else {
        return if block.is_empty() {
            String::new()
        } else {
            format!("{}\n", block)
        };
    };

    if let Some(start_idx) = raw.find(EXCLUDE_BLOCK_START) {
        if let Some(end_rel) = raw[start_idx..].find(EXCLUDE_BLOCK_END) {
            let end_idx = start_idx + end_rel + EXCLUDE_BLOCK_END.len();
            if block.is_empty() {
                let before = raw[..start_idx].trim_end_matches(['\r', '\n']);
                let after = raw[end_idx..].trim_start_matches(['\r', '\n']);
                return match (before.is_empty(), after.is_empty()) {
                    (true, true) => String::new(),
                    (true, false) => format!("{}\n", after.trim_end_matches(['\r', '\n'])),
                    (false, true) => format!("{}\n", before),
                    (false, false) => format!("{}\n\n{}\n", before, after.trim_end_matches(['\r', '\n'])),
                };
            }
            let mut out = String::with_capacity(raw.len() + block.len());
            out.push_str(&raw[..start_idx]);
            out.push_str(&block);
            out.push_str(&raw[end_idx..]);
            if !out.ends_with('\n') {
                out.push('\n');
            }
            return out;
        }
    }

    if block.is_empty() {
        return raw.to_string();
    }

    let trimmed = raw.trim_end_matches(['\r', '\n']);
    if trimmed.is_empty() {
        format!("{}\n", block)
    } else {
        format!("{}\n\n{}\n", trimmed, block)
    }
}

fn is_converge_role(project: &Project, norm_path: &str) -> bool {
    if project
        .node_roles
        .iter()
        .any(|(k, r)| *r == NodeRole::Converge && rel_eq_ci(&normalize_rel(k), norm_path))
    {
        return true;
    }
    project.virtual_nodes.iter().any(|v| {
        v.role == Some(NodeRole::Converge) && rel_eq_ci(&normalize_rel(&v.id), norm_path)
    })
}

fn is_converge_logic_link(project: &Project, link: &NodeLink) -> bool {
    if link.kind == Some(LinkKind::Converge) {
        return true;
    }
    let from_norm = normalize_rel(&link.from_path);
    let to_norm = normalize_rel(&link.to_path);
    is_converge_role(project, &to_norm) || is_converge_role(project, &from_norm)
}

fn check_logic_endpoint_alive(project: &Project, raw_path: &str) -> Result<String, String> {
    let norm = normalize_rel(raw_path);
    if norm.is_empty() {
        return Ok(String::new());
    }
    if project
        .hidden_nodes
        .iter()
        .any(|h| rel_eq_ci(&normalize_rel(h), &norm))
    {
        return Err("node is logically hidden on the map".to_string());
    }
    if project
        .virtual_nodes
        .iter()
        .any(|v| rel_eq_ci(&normalize_rel(&v.id), &norm))
    {
        return Ok(norm);
    }
    let validated = validate_rel_path(&norm).map_err(|_| "invalid or out-of-root path".to_string())?;
    match resolve_node_path(project, &validated) {
        Ok(_) => Ok(validated),
        Err(ScanError::OutsideRoot) => {
            Err("path escapes project root or symlink boundary".to_string())
        }
        Err(_) => Err("path does not exist on disk".to_string()),
    }
}

/// Zero-token Rust freshness evaluator for architecture/causal `node_links`.
/// Excludes project-management `Converge` milestone lines; checks both endpoints via
/// `hidden_nodes`, `virtual_nodes`, and `validate_rel_path` + `resolve_node_path`.
/// Returns `(fresh_links, broken_links)` in deterministic sorted order.
pub fn evaluate_project_logic_links(
    project: &Project,
) -> (Vec<NodeLink>, Vec<BrokenLogicLinkItem>) {
    let mut fresh: Vec<NodeLink> = Vec::new();
    let mut broken: Vec<BrokenLogicLinkItem> = Vec::new();

    for lnk in &project.node_links {
        if is_converge_logic_link(project, lnk) {
            continue;
        }
        let from_res = check_logic_endpoint_alive(project, &lnk.from_path);
        let to_res = check_logic_endpoint_alive(project, &lnk.to_path);

        match (from_res, to_res) {
            (Ok(from_norm), Ok(to_norm)) => {
                let mut clean = lnk.clone();
                clean.from_path = from_norm;
                clean.to_path = to_norm;
                fresh.push(clean);
            }
            (from_r, to_r) => {
                let mut reasons = Vec::new();
                if let Err(err) = from_r {
                    reasons.push(format!("Source '{}': {}", lnk.from_path, err));
                }
                if let Err(err) = to_r {
                    reasons.push(format!("Target '{}': {}", lnk.to_path, err));
                }
                broken.push(BrokenLogicLinkItem {
                    id: lnk.id.clone(),
                    from_path: lnk.from_path.clone(),
                    to_path: lnk.to_path.clone(),
                    label: lnk.label.clone(),
                    reason: reasons.join("; "),
                });
            }
        }
    }

    fresh.sort_by(|a, b| {
        a.from_path
            .cmp(&b.from_path)
            .then_with(|| a.to_path.cmp(&b.to_path))
            .then_with(|| a.label.cmp(&b.label))
            .then_with(|| a.id.cmp(&b.id))
    });
    fresh.truncate(MAX_COMPILED_LOGIC_LINKS);

    broken.sort_by(|a, b| {
        a.from_path
            .cmp(&b.from_path)
            .then_with(|| a.to_path.cmp(&b.to_path))
            .then_with(|| a.id.cmp(&b.id))
    });

    (fresh, broken)
}

fn truncate_single_line(raw: &str, max_chars: usize) -> String {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= max_chars {
        collapsed
    } else {
        let taken: String = collapsed.chars().take(max_chars).collect();
        format!("{}…", taken.trim_end())
    }
}

fn lookup_node_alias<'a>(project: &'a Project, norm_path: &str) -> Option<&'a str> {
    if let Some(exact) = project.node_aliases.get(norm_path) {
        let trimmed = exact.trim();
        if !trimmed.is_empty() {
            return Some(trimmed);
        }
    }
    project
        .node_aliases
        .iter()
        .find(|(k, v)| !v.trim().is_empty() && rel_eq_ci(&normalize_rel(k), norm_path))
        .map(|(_, v)| v.trim())
}

fn format_endpoint_with_alias(project: &Project, norm_path: &str) -> String {
    if norm_path.is_empty() {
        return "`<root>`".to_string();
    }
    if let Some(alias) = lookup_node_alias(project, norm_path) {
        let short = truncate_single_line(alias, MAX_LOGIC_ALIAS_CHARS);
        format!("`{}` ({})", norm_path, short)
    } else {
        format!("`{}`", norm_path)
    }
}

fn format_compiled_logic_line(project: &Project, link: &NodeLink) -> String {
    let from_s = format_endpoint_with_alias(project, &link.from_path);
    let to_s = format_endpoint_with_alias(project, &link.to_path);
    let label = if link.label.trim().is_empty() {
        "related"
    } else {
        link.label.trim()
    };
    let clean_note = link
        .note
        .as_deref()
        .map(|n| truncate_single_line(n, MAX_LOGIC_NOTE_CHARS))
        .filter(|n| !n.is_empty());
    match clean_note {
        Some(note) => format!("- {} --[{}]--> {}：{}", from_s, label, to_s, note),
        None => format!("- {} --[{}]--> {}", from_s, label, to_s),
    }
}

fn push_logic_map_section(
    lines: &mut Vec<String>,
    project: &Project,
    vein_l1_lines: &[String],
    logic_links: &[NodeLink],
) {
    if vein_l1_lines.is_empty() {
        // Case A (Legacy project: 0 compiled L1 veins)
        if logic_links.is_empty() {
            return;
        }
        lines.push(String::new());
        lines.push("### Core Logic Map (Cross-Layer Causal Chains · Rust Verified)".to_string());
        lines.push(
            "> Follow these verified cross-layer chains before broad grep/ls exploration; broken paths are filtered out automatically."
                .to_string(),
        );
        for lnk in logic_links {
            lines.push(format_compiled_logic_line(project, lnk));
        }
        return;
    }

    // Case B (Project has >= 1 compiled L1 veins)
    lines.push(String::new());
    lines.push("### Core Causal Veins (L1 Hot Index · Rust Verified)".to_string());
    let proj_lit = serde_json::to_string(&project.name)
        .unwrap_or_else(|_| format!("\"{}\"", project.name));
    lines.push(format!(
        "> Single-line causal skeletons (visual layout & deep branches folded into L2). Call MCP `manage_vein(project={proj}, action=\"match\", path=\"<file>\")` (or CLI `ambervein-cli vein match {proj} --path <file>`) or `get_todo` for full L2 branch details.",
        proj = proj_lit
    ));
    for line in vein_l1_lines {
        lines.push(line.clone());
    }

    if !logic_links.is_empty() {
        lines.push(String::new());
        lines.push("### Additional Logic Links (Rust Verified)".to_string());
        for lnk in logic_links {
            lines.push(format_compiled_logic_line(project, lnk));
        }
    }
}

/// Format one compiled guardrail bullet line (ultra-compact density matching `guardrails_card`).
fn format_compiled_line(view: &GuardrailStatusView) -> String {
    let g = &view.guardrail;
    let sym_suffix = if g.symbols.is_empty() {
        String::new()
    } else {
        format!("#{}", g.symbols.join(","))
    };
    let clean_anti = g
        .anti_pattern
        .trim()
        .trim_start_matches('⛔')
        .trim_start_matches([':', '：', ' ']);
    let origin_tag = if g.origin == GuardrailOrigin::AiDiscovered {
        "[Pending Review] "
    } else {
        ""
    };
    format!(
        "- {}{}{sym}：{} — ⛔{}",
        origin_tag,
        g.path,
        g.title.trim(),
        clean_anti,
        sym = sym_suffix
    )
}

/// Build the deterministic rule body (hash-covered, free of volatile timestamps).
fn build_markdown_body(
    project: &Project,
    views: &[&GuardrailStatusView],
    vein_l1_lines: &[String],
    logic_links: &[NodeLink],
) -> String {
    let mut lines = Vec::new();
    let has_logic_map = !vein_l1_lines.is_empty() || !logic_links.is_empty();
    let heading = if !has_logic_map {
        format!("## AmberVein Architecture Guardrails ({})", project.name)
    } else {
        format!("## AmberVein Architecture Map & Guardrails ({})", project.name)
    };
    lines.push(heading);
    lines.push(
        "> Auto-compiled read-only rules from AmberVein (SSOT · Rust freshness verified). Guardrails prevent bypass/downgrade, not contract-preserving incremental extensions — edit/approve in AmberVein Guardrails Desk."
            .to_string(),
    );

    push_logic_map_section(&mut lines, project, vein_l1_lines, logic_links);

    if views.is_empty() {
        if !has_logic_map {
            lines.push("- (No active verified guardrails for this project)".to_string());
        }
        return lines.join("\n");
    }

    // Group cleanly: Global first, then each scope alphabetically
    let mut grouped: BTreeMap<Option<String>, Vec<&GuardrailStatusView>> = BTreeMap::new();
    for v in views {
        grouped.entry(v.guardrail.scope.clone()).or_default().push(*v);
    }

    for (scope, items) in grouped {
        let heading = match scope {
            None => "### Global".to_string(),
            Some(sc) => format!("### Scope: `{}`", sc),
        };
        lines.push(String::new());
        lines.push(heading);
        for item in items {
            lines.push(format_compiled_line(item));
        }
    }

    lines.join("\n")
}

/// Build the deterministic rule body for a single Cursor `.mdc` file (global or one scope).
fn build_cursor_body(
    project: &Project,
    scope: Option<&str>,
    views: &[&GuardrailStatusView],
    vein_l1_lines: &[String],
    logic_links: &[NodeLink],
) -> String {
    let scope_label = scope.unwrap_or("Global");
    let has_logic_map = !vein_l1_lines.is_empty() || !logic_links.is_empty();
    let mut lines = Vec::with_capacity(views.len() + vein_l1_lines.len() + logic_links.len() + 8);
    lines.push(format!(
        "# AmberVein Architecture Guardrails — {} ({})",
        project.name, scope_label
    ));
    lines.push(
        "> Auto-compiled read-only rules from AmberVein (SSOT · Rust freshness verified). Guardrails prevent bypass/downgrade, not contract-preserving incremental extensions — do not hand-edit; approve or update in AmberVein."
            .to_string(),
    );
    if scope.is_none() {
        push_logic_map_section(&mut lines, project, vein_l1_lines, logic_links);
    }
    if !views.is_empty() {
        lines.push(String::new());
        if scope.is_none() && has_logic_map {
            lines.push("### Global Guardrails".to_string());
        }
        for v in views {
            lines.push(format_compiled_line(v));
        }
    }
    lines.join("\n")
}

fn wrap_managed_block(body: &str, hash: &str, synced_date: &str) -> String {
    format!(
        "{} hash={} synced={} -->\n{}\n{}",
        MANAGED_BLOCK_START_PREFIX,
        hash,
        synced_date,
        body.trim_end(),
        MANAGED_BLOCK_END
    )
}

fn sanitize_frontmatter_inline(raw: &str) -> String {
    raw.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace("---", "—")
}

fn wrap_cursor_mdc(
    project_name: &str,
    scope: Option<&str>,
    body: &str,
    hash: &str,
    synced_date: &str,
) -> String {
    let frontmatter = match scope {
        None => format!(
            "---\ndescription: AmberVein Architecture Guardrails for {} (Global)\nalwaysApply: true\n---",
            project_name
        ),
        Some(sc) => format!(
            "---\ndescription: AmberVein Architecture Guardrails for {} (scope: {})\nglobs:\n  - \"{}/**\"\nalwaysApply: false\n---",
            project_name, sc, sc
        ),
    };
    format!(
        "{}\n\n{}\n",
        frontmatter,
        wrap_managed_block(body, hash, synced_date)
    )
}

fn wrap_cursor_vein_mdc(
    vein: &CausalVein,
    globs: &[String],
    body: &str,
    hash: &str,
    synced_date: &str,
) -> String {
    let safe_id = sanitize_frontmatter_inline(&vein.id);
    let safe_title = sanitize_frontmatter_inline(&vein.title);
    let mut frontmatter_lines = Vec::with_capacity(globs.len() + 5);
    frontmatter_lines.push("---".to_string());
    frontmatter_lines.push(format!(
        "description: AmberVein Causal Vein [{}] — {} ({})",
        safe_id,
        safe_title,
        vein.layout.as_str()
    ));
    frontmatter_lines.push("globs:".to_string());
    for g in globs {
        let escaped = g.replace('\\', "/").replace('"', "\\\"");
        frontmatter_lines.push(format!("  - \"{}\"", escaped));
    }
    frontmatter_lines.push("alwaysApply: false".to_string());
    frontmatter_lines.push("---".to_string());

    format!(
        "{}\n\n{}\n",
        frontmatter_lines.join("\n"),
        wrap_managed_block(body, hash, synced_date)
    )
}

/// Generate a compact, human-readable unified diff preview for UI inspection.
fn build_compact_diff(
    rel_path: &str,
    existing: Option<&str>,
    next: Option<&str>,
) -> String {
    match (existing, next) {
        (None, Some(new_text)) => {
            let mut lines = vec![
                "--- /dev/null".to_string(),
                format!("+++ {}", rel_path),
            ];
            for l in new_text.lines().take(60) {
                lines.push(format!("+{}", l));
            }
            if new_text.lines().count() > 60 {
                lines.push("... (truncated)".to_string());
            }
            lines.join("\n")
        }
        (Some(old_text), None) => {
            let mut lines = vec![
                format!("--- {}", rel_path),
                "+++ /dev/null".to_string(),
            ];
            for l in old_text.lines().take(40) {
                lines.push(format!("-{}", l));
            }
            if old_text.lines().count() > 40 {
                lines.push("... (truncated)".to_string());
            }
            lines.join("\n")
        }
        (Some(old_text), Some(new_text)) if old_text == new_text => {
            format!("(unchanged) {}", rel_path)
        }
        (Some(old_text), Some(new_text)) => {
            let old_lines: Vec<&str> = old_text.lines().collect();
            let new_lines: Vec<&str> = new_text.lines().collect();
            let mut prefix = 0;
            while prefix < old_lines.len()
                && prefix < new_lines.len()
                && old_lines[prefix] == new_lines[prefix]
            {
                prefix += 1;
            }
            let mut suffix = 0;
            while suffix < (old_lines.len() - prefix)
                && suffix < (new_lines.len() - prefix)
                && old_lines[old_lines.len() - 1 - suffix]
                    == new_lines[new_lines.len() - 1 - suffix]
            {
                suffix += 1;
            }
            let old_mid_end = old_lines.len() - suffix;
            let new_mid_end = new_lines.len() - suffix;
            let mut out = vec![
                format!("--- a/{}", rel_path),
                format!("+++ b/{}", rel_path),
                format!(
                    "@@ -{},{} +{},{} @@",
                    prefix + 1,
                    old_mid_end - prefix,
                    prefix + 1,
                    new_mid_end - prefix
                ),
            ];
            for l in &old_lines[prefix..old_mid_end].iter().take(40).collect::<Vec<_>>() {
                out.push(format!("-{}", l));
            }
            for l in &new_lines[prefix..new_mid_end].iter().take(40).collect::<Vec<_>>() {
                out.push(format!("+{}", l));
            }
            out.join("\n")
        }
        (None, None) => String::new(),
    }
}

/// Collect all existing AmberVein-managed Cursor `.mdc` files under `.cursor/rules/`.
fn list_existing_managed_cursor_files(project_root: &Path) -> Vec<String> {
    let Ok(dir) = safe_target_path(project_root, CURSOR_RULES_DIR) else {
        return Vec::new();
    };
    let Ok(entries) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let is_managed_prefix =
            name.starts_with(CURSOR_FILE_PREFIX) || name.starts_with(CURSOR_VEIN_FILE_PREFIX);
        if !is_managed_prefix || !name.ends_with(CURSOR_FILE_EXT) {
            continue;
        }
        if let Ok(raw) = fs::read_to_string(&path) {
            if raw.contains(MANAGED_BLOCK_START_PREFIX) {
                found.push(format!("{}/{}", CURSOR_RULES_DIR, name));
            }
        }
    }
    found.sort();
    found
}

/// Core planner shared by both read-only preview and atomic apply.
fn build_sync_plan_internal(
    project: &Project,
    raw_config: &IdeSyncConfig,
) -> Result<(IdeSyncPreview, Vec<PlannedFileOp>), String> {
    let config = normalize_ide_sync_config(raw_config.clone());
    let root = Path::new(&project.root_path);
    if !root.is_dir() {
        return Err(format!(
            "Project root directory does not exist: {}",
            project.root_path
        ));
    }

    let eval = evaluate_project_guardrails(project, None, None);
    let synced_date = Utc::now().format("%Y-%m-%d").to_string();

    let mut active: Vec<&GuardrailStatusView> = Vec::new();
    let mut skipped_pending_count = 0usize;
    let mut skipped_stale_locked: Vec<IdeSyncSkippedItem> = Vec::new();

    for item in &eval.items {
        let is_locked = item.guardrail.origin == GuardrailOrigin::HumanLocked;
        let is_stale = item.freshness == GuardrailFreshness::Stale;
        let has_retire = item.guardrail.retire_proposal.is_some();

        if is_stale || has_retire {
            if is_locked {
                let reason = if is_stale {
                    item.stale_reason
                        .clone()
                        .unwrap_or_else(|| "Physical anchor stale".to_string())
                } else {
                    item.guardrail
                        .retire_proposal
                        .as_ref()
                        .map(|p| format!("Pending semantic retirement: {}", p.reason))
                        .unwrap_or_else(|| "Pending retirement".to_string())
                };
                skipped_stale_locked.push(IdeSyncSkippedItem {
                    id: item.guardrail.id.clone(),
                    title: item.guardrail.title.clone(),
                    path: item.guardrail.path.clone(),
                    reason,
                });
            }
            continue;
        }

        if !is_locked && !config.include_pending {
            skipped_pending_count += 1;
            continue;
        }

        active.push(item);
    }

    let (mut active_logic_links, broken_logic_links) = if config.include_logic_map {
        evaluate_project_logic_links(project)
    } else {
        (Vec::new(), Vec::new())
    };

    let mut compiled_vein_l1_lines: Vec<String> = Vec::new();
    let mut compiled_vein_count = 0usize;
    let mut skipped_stale_veins: Vec<IdeSyncSkippedItem> = Vec::new();
    let mut vein_covered_pairs: HashSet<(String, String)> = HashSet::new();
    let evaluated_vein_items: Vec<CausalVeinStatusView> = if config.include_logic_map {
        let vein_eval = evaluate_project_causal_veins(project);
        for item in &vein_eval.items {
            if !item.vein.pin_to_ide_rules {
                continue;
            }
            if item.freshness == VeinFreshness::Stale {
                let stale_joined = item.stale_paths.join(", ");
                let sym_joined = item.stale_symbols.join(", ");
                let reason = match (stale_joined.is_empty(), sym_joined.is_empty()) {
                    (false, false) => format!(
                        "Stale vein paths omitted: {}; stale symbols: {}",
                        stale_joined, sym_joined
                    ),
                    (false, true) => {
                        if item.l1_line.is_none() {
                            format!("All vein paths are stale: {}", stale_joined)
                        } else {
                            format!("Stale vein paths omitted: {}", stale_joined)
                        }
                    }
                    (true, false) => format!("Stale vein symbols: {}", sym_joined),
                    (true, true) => "Causal vein has no valid nodes".to_string(),
                };
                skipped_stale_veins.push(IdeSyncSkippedItem {
                    id: item.vein.id.clone(),
                    title: item.vein.title.clone(),
                    path: item
                        .stale_paths
                        .first()
                        .or_else(|| item.stale_symbols.first())
                        .cloned()
                        .or_else(|| item.vein.spine.first().map(|n| n.path.clone()))
                        .unwrap_or_default(),
                    reason,
                });
            }
            if let Some(line) = &item.l1_line {
                compiled_vein_l1_lines.push(line.clone());
                compiled_vein_count += 1;
                vein_covered_pairs.extend(collect_vein_covered_pairs(&item.vein));
            }
        }
        vein_eval.items
    } else {
        Vec::new()
    };

    if !compiled_vein_l1_lines.is_empty() && !vein_covered_pairs.is_empty() {
        active_logic_links.retain(|lnk| {
            !vein_covered_pairs.contains(&(path_key(&lnk.from_path), path_key(&lnk.to_path)))
        });
    }

    let global_body = build_markdown_body(
        project,
        &active,
        &compiled_vein_l1_lines,
        &active_logic_links,
    );

    let mut ops: Vec<PlannedFileOp> = Vec::new();
    let mut exclude_patterns: BTreeSet<String> = BTreeSet::new();
    let mut vein_mdc_digest_parts: Vec<String> = Vec::new();

    // 1. Cursor target: one `.cursor/rules/ambervein-guardrails-<slug>.mdc` per scope (+ global)
    //    plus L2 `.cursor/rules/ambervein-vein-<slug>.mdc` per `CausalVein` with live disk globs
    let cursor_enabled = config.targets.contains(&IdeSyncTarget::Cursor);
    let existing_cursor_files = list_existing_managed_cursor_files(root);
    let mut planned_cursor_paths: BTreeSet<String> = BTreeSet::new();

    if cursor_enabled {
        let mut by_scope: BTreeMap<Option<String>, Vec<&GuardrailStatusView>> = BTreeMap::new();
        for v in &active {
            by_scope.entry(v.guardrail.scope.clone()).or_default().push(*v);
        }
        if !compiled_vein_l1_lines.is_empty() || !active_logic_links.is_empty() {
            by_scope.entry(None).or_default();
        }
        if !by_scope.is_empty() {
            exclude_patterns.insert(format!("{}/{}*{}", CURSOR_RULES_DIR, CURSOR_FILE_PREFIX, CURSOR_FILE_EXT));
        }
        for (scope, scoped_views) in by_scope {
            let slug = scope_to_cursor_slug(scope.as_deref());
            let rel_path = format!("{}/{}{}{}", CURSOR_RULES_DIR, CURSOR_FILE_PREFIX, slug, CURSOR_FILE_EXT);
            planned_cursor_paths.insert(rel_path.clone());

            let body = build_cursor_body(
                project,
                scope.as_deref(),
                &scoped_views,
                &compiled_vein_l1_lines,
                &active_logic_links,
            );
            let hash = stable_fingerprint_hex(&body);
            let full_path = safe_target_path(root, &rel_path)?;
            let existing = fs::read_to_string(&full_path).ok();

            let (action, next_content) = match existing.as_deref() {
                // Never overwrite a non-empty hand-authored `.mdc` file lacking AmberVein's marker
                Some(raw)
                    if !raw.trim().is_empty() && !raw.contains(MANAGED_BLOCK_START_PREFIX) =>
                {
                    (IdeSyncFileAction::Unchanged, Some(raw.to_string()))
                }
                Some(raw) if extract_managed_block_hash(raw).as_deref() == Some(hash.as_str()) => {
                    (IdeSyncFileAction::Unchanged, Some(raw.to_string()))
                }
                Some(_) => (
                    IdeSyncFileAction::Update,
                    Some(wrap_cursor_mdc(&project.name, scope.as_deref(), &body, &hash, &synced_date)),
                ),
                None => (
                    IdeSyncFileAction::Create,
                    Some(wrap_cursor_mdc(&project.name, scope.as_deref(), &body, &hash, &synced_date)),
                ),
            };

            ops.push(PlannedFileOp {
                relative_path: rel_path,
                target_label: "Cursor (.mdc)".to_string(),
                action,
                managed_block_only: false,
                guardrail_count: scoped_views.len(),
                existing_content: existing,
                next_content,
                is_git_exclude: false,
            });
        }

        if config.include_logic_map && !evaluated_vein_items.is_empty() {
            let mut l2_veins: Vec<&CausalVeinStatusView> = evaluated_vein_items.iter().collect();
            l2_veins.sort_by(|a, b| a.vein.id.cmp(&b.vein.id));

            let mut any_vein_mdc = false;
            for item in l2_veins {
                let globs = collect_vein_cursor_globs(project, &item.vein);
                if globs.is_empty() {
                    continue;
                }
                any_vein_mdc = true;
                let slug = vein_id_to_cursor_slug(&item.vein.id);
                let rel_path = format!(
                    "{}/{}{}{}",
                    CURSOR_RULES_DIR, CURSOR_VEIN_FILE_PREFIX, slug, CURSOR_FILE_EXT
                );
                planned_cursor_paths.insert(rel_path.clone());

                let body = format_vein_detail_card(project, &item.vein);
                let hash = stable_fingerprint_hex(&format!("{}|globs={}", body, globs.join("\n")));
                vein_mdc_digest_parts.push(format!("{}={}", rel_path, hash));

                let full_path = safe_target_path(root, &rel_path)?;
                let existing = fs::read_to_string(&full_path).ok();

                let (action, next_content) = match existing.as_deref() {
                    Some(raw)
                        if !raw.trim().is_empty() && !raw.contains(MANAGED_BLOCK_START_PREFIX) =>
                    {
                        (IdeSyncFileAction::Unchanged, Some(raw.to_string()))
                    }
                    Some(raw)
                        if extract_managed_block_hash(raw).as_deref() == Some(hash.as_str()) =>
                    {
                        (IdeSyncFileAction::Unchanged, Some(raw.to_string()))
                    }
                    Some(_) => (
                        IdeSyncFileAction::Update,
                        Some(wrap_cursor_vein_mdc(
                            &item.vein,
                            &globs,
                            &body,
                            &hash,
                            &synced_date,
                        )),
                    ),
                    None => (
                        IdeSyncFileAction::Create,
                        Some(wrap_cursor_vein_mdc(
                            &item.vein,
                            &globs,
                            &body,
                            &hash,
                            &synced_date,
                        )),
                    ),
                };

                ops.push(PlannedFileOp {
                    relative_path: rel_path,
                    target_label: "Cursor Vein (.mdc)".to_string(),
                    action,
                    managed_block_only: false,
                    guardrail_count: 0,
                    existing_content: existing,
                    next_content,
                    is_git_exclude: false,
                });
            }

            if any_vein_mdc {
                exclude_patterns.insert(format!(
                    "{}/{}*{}",
                    CURSOR_RULES_DIR, CURSOR_VEIN_FILE_PREFIX, CURSOR_FILE_EXT
                ));
            }
        }
    }

    let overall_fingerprint = if vein_mdc_digest_parts.is_empty() {
        stable_fingerprint_hex(&format!(
            "{}|targets={:?}|include_pending={}|include_logic_map={}|git_mode={:?}",
            global_body,
            config.targets,
            config.include_pending,
            config.include_logic_map,
            config.git_mode
        ))
    } else {
        let vein_mdc_digest = stable_fingerprint_hex(&vein_mdc_digest_parts.join("\n"));
        stable_fingerprint_hex(&format!(
            "{}|veins_l2={}|targets={:?}|include_pending={}|include_logic_map={}|git_mode={:?}",
            global_body,
            vein_mdc_digest,
            config.targets,
            config.include_pending,
            config.include_logic_map,
            config.git_mode
        ))
    };

    // Clean up any orphan managed Cursor `.mdc` files (e.g. scope/vein removed or all stale)
    let cursor_vein_prefix = format!("{}/{}", CURSOR_RULES_DIR, CURSOR_VEIN_FILE_PREFIX);
    for orphan in existing_cursor_files {
        if !planned_cursor_paths.contains(&orphan) {
            let full_path = safe_target_path(root, &orphan)?;
            let existing = fs::read_to_string(&full_path).ok();
            let target_label = if orphan.starts_with(&cursor_vein_prefix) {
                "Cursor Vein (.mdc)"
            } else {
                "Cursor (.mdc)"
            };
            ops.push(PlannedFileOp {
                relative_path: orphan,
                target_label: target_label.to_string(),
                action: IdeSyncFileAction::Delete,
                managed_block_only: false,
                guardrail_count: 0,
                existing_content: existing,
                next_content: None,
                is_git_exclude: false,
            });
        }
    }

    // 2. Markdown host targets
    let md_targets: &[(IdeSyncTarget, &str, &str, bool)] = &[
        (IdeSyncTarget::ClaudeMd, "CLAUDE.md", "Claude Code (CLAUDE.md)", true),
        (IdeSyncTarget::AgentsMd, "AGENTS.md", "Codex / AGENTS.md", true),
        (IdeSyncTarget::GeminiMd, "GEMINI.md", "Gemini (GEMINI.md)", true),
        (
            IdeSyncTarget::AgentsRules,
            AGENTS_RULES_PATH,
            "Antigravity (.agents/rules)",
            true,
        ),
    ];

    let md_hash = stable_fingerprint_hex(&global_body);
    let md_block = wrap_managed_block(&global_body, &md_hash, &synced_date);

    for &(target_kind, rel_path, label, managed_block_only) in md_targets {
        if !config.targets.contains(&target_kind) {
            continue;
        }
        exclude_patterns.insert(rel_path.to_string());
        let full_path = safe_target_path(root, rel_path)?;
        let existing = fs::read_to_string(&full_path).ok();

        let (action, next_content) = match existing.as_deref() {
            Some(raw) if extract_managed_block_hash(raw).as_deref() == Some(md_hash.as_str()) => {
                (IdeSyncFileAction::Unchanged, Some(raw.to_string()))
            }
            Some(raw) => {
                let updated = if managed_block_only {
                    upsert_managed_markdown_block(Some(raw), &md_block)
                } else {
                    format!("{}\n", md_block)
                };
                if updated == raw {
                    (IdeSyncFileAction::Unchanged, Some(raw.to_string()))
                } else {
                    (IdeSyncFileAction::Update, Some(updated))
                }
            }
            None => (IdeSyncFileAction::Create, Some(format!("{}\n", md_block))),
        };

        ops.push(PlannedFileOp {
            relative_path: rel_path.to_string(),
            target_label: label.to_string(),
            action,
            managed_block_only,
            guardrail_count: active.len(),
            existing_content: existing,
            next_content,
            is_git_exclude: false,
        });
    }

    // 3. Git exclude governance (`.git/info/exclude`)
    if let Some(exclude_path) = resolve_git_info_exclude(root) {
        let existing = fs::read_to_string(&exclude_path).ok();
        let desired_patterns: Vec<String> = if config.git_mode == IdeGitMode::LocalExclude {
            exclude_patterns.into_iter().collect()
        } else {
            Vec::new()
        };
        let next = upsert_exclude_block(existing.as_deref(), &desired_patterns);
        let existing_str = existing.as_deref().unwrap_or("");
        let needs_change = next != existing_str;

        if needs_change || (config.git_mode == IdeGitMode::LocalExclude && !desired_patterns.is_empty()) {
            let action = if !needs_change {
                IdeSyncFileAction::Unchanged
            } else if existing.is_none() {
                IdeSyncFileAction::Create
            } else {
                IdeSyncFileAction::Update
            };
            ops.push(PlannedFileOp {
                relative_path: ".git/info/exclude".to_string(),
                target_label: "Git 本地忽略 (.git/info/exclude)".to_string(),
                action,
                managed_block_only: true,
                guardrail_count: 0,
                existing_content: existing,
                next_content: Some(next),
                is_git_exclude: true,
            });
        }
    }

    let has_changes = ops.iter().any(|op| op.action != IdeSyncFileAction::Unchanged);
    let files: Vec<IdeSyncFilePlan> = ops
        .iter()
        .map(|op| IdeSyncFilePlan {
            relative_path: op.relative_path.clone(),
            target_label: op.target_label.clone(),
            action: op.action,
            managed_block_only: op.managed_block_only,
            guardrail_count: op.guardrail_count,
            diff_preview: build_compact_diff(
                &op.relative_path,
                op.existing_content.as_deref(),
                op.next_content.as_deref(),
            ),
            content_preview: op.next_content.clone(),
        })
        .collect();

    let preview = IdeSyncPreview {
        project_id: project.id.clone(),
        project_name: project.name.clone(),
        config,
        compiled_guardrail_count: active.len(),
        compiled_logic_link_count: active_logic_links.len(),
        compiled_vein_count,
        skipped_pending_count,
        skipped_stale_locked,
        skipped_stale_veins,
        broken_logic_links,
        fingerprint: overall_fingerprint,
        has_changes,
        files,
    };

    Ok((preview, ops))
}

/// Compact summary returned when a host's auto-loaded global IDE rules file already carries
/// an up-to-date, verified copy of all matched guardrails for the current task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuardrailDedupSummary {
    pub target: IdeSyncTarget,
    pub target_path: &'static str,
    pub matched_count: usize,
    pub total_count: usize,
    pub compact_line: String,
}

/// Strictly map an MCP `clientInfo.name` to a host whose compiled AmberVein global rules file
/// is auto-loaded at session start. Uses exact allowlist matching only (never substring matching)
/// so proxies/hubs/per-glob hosts (Cursor `.mdc`, Orca, Claude Desktop, VS Code/Copilot, etc.)
/// safely fall back to full `guardrails_card` injection.
pub fn map_mcp_client_to_global_sync_target(
    client_name: Option<&str>,
) -> Option<(IdeSyncTarget, &'static str)> {
    let normalized = client_name?.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "claude-code" | "claude code" | "claudecode" => {
            Some((IdeSyncTarget::ClaudeMd, "CLAUDE.md"))
        }
        "codex" | "codex-cli" | "openai-codex" | "codex-mcp-client" => {
            Some((IdeSyncTarget::AgentsMd, "AGENTS.md"))
        }
        "antigravity" | "antigravity-client" | "google-antigravity" => {
            Some((IdeSyncTarget::AgentsRules, AGENTS_RULES_PATH))
        }
        "gemini-cli" => Some((IdeSyncTarget::GeminiMd, "GEMINI.md")),
        _ => None,
    }
}

/// Verify that a Markdown file's managed block still contains both start/end markers and
/// that its body hashes cleanly to the recorded `hash=<hex>` (catching silent body tampering
/// or truncation while tolerating CRLF line endings and user prose outside the managed block).
fn managed_block_body_intact(raw: &str) -> bool {
    let Some(expected_hash) = extract_managed_block_hash(raw) else {
        return false;
    };
    let Some(start_idx) = raw.find(MANAGED_BLOCK_START_PREFIX) else {
        return false;
    };
    let after_start = &raw[start_idx..];
    let Some(tag_end_rel) = after_start.find("-->") else {
        return false;
    };
    let after_tag = &after_start[tag_end_rel + 3..];
    let body_start = after_tag
        .strip_prefix("\r\n")
        .or_else(|| after_tag.strip_prefix('\n'))
        .unwrap_or(after_tag);
    let Some(end_rel) = body_start.find(MANAGED_BLOCK_END) else {
        return false;
    };
    let inner = &body_start[..end_rel];
    let inner = inner
        .strip_suffix("\r\n")
        .or_else(|| inner.strip_suffix('\n'))
        .unwrap_or(inner);
    let normalized = inner.replace("\r\n", "\n");
    stable_fingerprint_hex(normalized.trim_end()) == expected_hash
}

/// Pure read-only, zero-error 4-condition guardrail deduplication check for MCP handoffs
/// (`get_todo` and `manage_todo(action="claim")`). Returns `Some(GuardrailDedupSummary)` ONLY
/// when all 4 strict safety gates hold (IDE sync enabled + host allowlisted & configured +
/// all matched guardrails fresh, non-retiring, and compiled + preview fingerprint & on-disk
/// target rule file intact/unchanged). Any missing root, drift, tamper, or I/O failure returns `None`.
pub fn resolve_synced_guardrail_dedup(
    project: &Project,
    client_name: Option<&str>,
    node_path: Option<&str>,
) -> Option<GuardrailDedupSummary> {
    // 1. IDE sync must be enabled with a non-empty last_fingerprint
    if !project.ide_sync.enabled {
        return None;
    }
    let last_fp = project
        .ide_sync
        .last_fingerprint
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())?;

    // 2. Host must be on the exact global-rule allowlist AND enabled in project.ide_sync.targets
    let (target, target_rel_path) = map_mcp_client_to_global_sync_target(client_name)?;
    if !project.ide_sync.targets.contains(&target) {
        return None;
    }

    // 3. All matched guardrails must be non-empty, Fresh, non-retiring, and compiled into IDE rules
    let gr_eval = evaluate_project_guardrails(project, node_path, None);
    if gr_eval.matched_count == 0 {
        return None;
    }
    let all_covered_and_fresh = gr_eval.items.iter().all(|item| {
        item.freshness == GuardrailFreshness::Fresh
            && item.guardrail.retire_proposal.is_none()
            && (item.guardrail.origin == GuardrailOrigin::HumanLocked
                || project.ide_sync.include_pending)
    });
    if !all_covered_and_fresh {
        return None;
    }

    // 4. Read-only preview fingerprint matches last_fingerprint AND target file on disk is Unchanged & intact
    let Ok(preview) = preview_ide_sync(project, None) else {
        return None;
    };
    if preview.fingerprint != last_fp {
        return None;
    }
    let target_file_intact = preview.files.iter().any(|f| {
        f.relative_path == target_rel_path
            && f.action == IdeSyncFileAction::Unchanged
            && f.content_preview
                .as_deref()
                .is_some_and(managed_block_body_intact)
    });
    if !target_file_intact {
        return None;
    }

    let compact_line = format!(
        "guardrails: {}/{} matched, all fresh (synced in {}; call manage_guardrails(action=\"list\") if full text needed)",
        gr_eval.matched_count, gr_eval.total_count, target_rel_path
    );
    Some(GuardrailDedupSummary {
        target,
        target_path: target_rel_path,
        matched_count: gr_eval.matched_count,
        total_count: gr_eval.total_count,
        compact_line,
    })
}

/// Pure read-only preview: computes exact target paths, status, skipped `[STALE]` warnings, and diffs
/// without touching any file on disk.
pub fn preview_ide_sync(
    project: &Project,
    config_override: Option<&IdeSyncConfig>,
) -> Result<IdeSyncPreview, String> {
    let cfg = config_override.unwrap_or(&project.ide_sync);
    let (preview, _ops) = build_sync_plan_internal(project, cfg)?;
    Ok(preview)
}

/// Execute idempotent Compile-to-IDE sync to disk (ONLY call after explicit user opt-in).
pub fn apply_ide_sync(
    project: &Project,
    config: &IdeSyncConfig,
) -> Result<IdeSyncResult, String> {
    if !config.enabled {
        return Err(
            "Compile-to-IDE sync is disabled (config.enabled = false); refusing to write files to disk."
                .to_string(),
        );
    }
    let root = Path::new(&project.root_path);
    let canonical_root = fs::canonicalize(root)
        .map_err(|e| format!("Project root unavailable ({}): {}", root.display(), e))?;
    let _ide_lock = FileLockGuard::lock_exclusive(&ide_sync_lock_path(&canonical_root))
        .map_err(|e| format!("Failed to acquire IDE sync lock: {}", e))?;

    let (preview, ops) = build_sync_plan_internal(project, config)?;

    let mut written_count = 0usize;
    let mut unchanged_count = 0usize;
    let mut deleted_count = 0usize;
    let mut touched_files = Vec::new();

    for op in ops {
        match op.action {
            IdeSyncFileAction::Unchanged => {
                unchanged_count += 1;
            }
            IdeSyncFileAction::Delete => {
                let target = safe_target_path(root, &op.relative_path)?;
                if is_non_symlink_regular_file(&target) {
                    fs::remove_file(&target)
                        .map_err(|e| format!("Failed to remove '{}': {}", op.relative_path, e))?;
                    deleted_count += 1;
                    touched_files.push(op.relative_path);
                }
            }
            IdeSyncFileAction::Create | IdeSyncFileAction::Update => {
                let target = if op.is_git_exclude {
                    resolve_git_info_exclude(root).ok_or_else(|| {
                        "Unable to resolve .git/info/exclude inside project".to_string()
                    })?
                } else {
                    safe_target_path(root, &op.relative_path)?
                };
                let content = op.next_content.unwrap_or_default();
                write_file_atomic(&target, &content)
                    .map_err(|e| format!("Failed to write '{}': {}", op.relative_path, e))?;
                written_count += 1;
                touched_files.push(op.relative_path);
            }
        }
    }

    let mut updated_config = preview.config;
    updated_config.last_synced_at = Some(Utc::now().to_rfc3339());
    updated_config.last_fingerprint = Some(preview.fingerprint.clone());

    Ok(IdeSyncResult {
        project_id: project.id.clone(),
        config: updated_config,
        fingerprint: preview.fingerprint,
        compiled_guardrail_count: preview.compiled_guardrail_count,
        compiled_logic_link_count: preview.compiled_logic_link_count,
        compiled_vein_count: preview.compiled_vein_count,
        written_count,
        unchanged_count,
        deleted_count,
        skipped_stale_locked: preview.skipped_stale_locked,
        skipped_stale_veins: preview.skipped_stale_veins,
        broken_logic_links: preview.broken_logic_links,
        touched_files,
    })
}

/// Zero-residue uninstall: removes all AmberVein-managed IDE rule files/blocks and cleans `.git/info/exclude`,
/// while strictly preserving user-authored rules outside AmberVein markers.
pub fn uninstall_ide_sync(project: &Project) -> Result<IdeUninstallResult, String> {
    let root = Path::new(&project.root_path);
    if !root.is_dir() {
        return Err(format!(
            "Project root directory does not exist: {}",
            project.root_path
        ));
    }
    let canonical_root = fs::canonicalize(root)
        .map_err(|e| format!("Project root unavailable ({}): {}", root.display(), e))?;
    let _ide_lock = FileLockGuard::lock_exclusive(&ide_sync_lock_path(&canonical_root))
        .map_err(|e| format!("Failed to acquire IDE sync lock: {}", e))?;

    let mut removed_files = Vec::new();
    let mut cleaned_files = Vec::new();

    // 1. Remove all managed Cursor `.mdc` files
    for rel in list_existing_managed_cursor_files(root) {
        let target = safe_target_path(root, &rel)?;
        if is_non_symlink_regular_file(&target) {
            fs::remove_file(&target)
                .map_err(|e| format!("Failed to remove '{}': {}", rel, e))?;
            removed_files.push(rel);
        }
    }

    // 2. Strip managed blocks from shared Markdown host files (including `.agents/rules/ambervein-guardrails.md`),
    //    deleting a file ONLY if removing the managed block leaves nothing else.
    for rel in [AGENTS_RULES_PATH, "CLAUDE.md", "AGENTS.md", "GEMINI.md"] {
        let Ok(target) = safe_target_path(root, rel) else {
            continue;
        };
        if !is_non_symlink_regular_file(&target) {
            continue;
        }
        let Ok(raw) = fs::read_to_string(&target) else {
            continue;
        };
        match strip_managed_markdown_block(&raw) {
            None => {}
            Some(None) => {
                fs::remove_file(&target)
                    .map_err(|e| format!("Failed to remove '{}': {}", rel, e))?;
                removed_files.push(rel.to_string());
            }
            Some(Some(remaining)) => {
                write_file_atomic(&target, &remaining)
                    .map_err(|e| format!("Failed to clean '{}': {}", rel, e))?;
                cleaned_files.push(rel.to_string());
            }
        }
    }

    // 3. Clean managed block in `.git/info/exclude` if present
    let mut git_exclude_cleaned = false;
    if let Some(exclude_path) = resolve_git_info_exclude(root) {
        if is_non_symlink_regular_file(&exclude_path) {
            if let Ok(raw) = fs::read_to_string(&exclude_path) {
                if raw.contains(EXCLUDE_BLOCK_START) {
                    let cleaned = upsert_exclude_block(Some(&raw), &[]);
                    if cleaned != raw {
                        write_file_atomic(&exclude_path, &cleaned)
                            .map_err(|e| format!("Failed to clean .git/info/exclude: {}", e))?;
                        git_exclude_cleaned = true;
                    }
                }
            }
        }
    }

    Ok(IdeUninstallResult {
        project_id: project.id.clone(),
        removed_files,
        cleaned_files,
        git_exclude_cleaned,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{ArchGuardrail, GuardrailOrigin};
    use std::collections::HashMap;
    use uuid::Uuid;

    fn mk_project(root: &Path, guardrails: Vec<ArchGuardrail>) -> Project {
        Project {
            id: "demo".to_string(),
            name: "DemoProj".to_string(),
            root_path: root.to_string_lossy().to_string(),
            template_id: "software_dev".to_string(),
            description: String::new(),
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
            ignore_patterns: vec![],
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
            arch_guardrails: guardrails,
            causal_veins: vec![],
            guardrail_changelog: vec![],
            ide_sync: IdeSyncConfig::default(),
            alias_language: None,
            git_sync_enabled: false,
        }
    }

    fn mk_gr(
        id: &str,
        path: &str,
        symbols: Vec<&str>,
        scope: Option<&str>,
        origin: GuardrailOrigin,
    ) -> ArchGuardrail {
        ArchGuardrail {
            id: id.to_string(),
            title: format!("规则 {}", id),
            why_it_matters: "防止绕过核心引擎".to_string(),
            path: path.to_string(),
            symbols: symbols.into_iter().map(String::from).collect(),
            scope: scope.map(String::from),
            when_to_use: "开发改动".to_string(),
            anti_pattern: "禁直接绕过核心封装".to_string(),
            forbidden_patterns: vec![],
            origin,
            supersedes: vec![],
            retire_proposal: None,
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        }
    }

    #[test]
    fn compiles_cursor_mdc_and_markdown_idempotently_with_freshness_gate_and_clean_uninstall() {
        let tmp = std::env::temp_dir().join(format!("ambervein_ide_sync_{}", Uuid::new_v4()));
        fs::create_dir_all(tmp.join("crates/core")).unwrap();
        fs::create_dir_all(tmp.join("web/src")).unwrap();
        fs::create_dir_all(tmp.join(".git/info")).unwrap();
        fs::write(tmp.join("crates/core/store.rs"), "pub struct ProjectStore;\n").unwrap();
        fs::write(tmp.join("web/src/api.ts"), "export const api = {};\n").unwrap();
        fs::write(
            tmp.join("CLAUDE.md"),
            "# Team Hand-Written Rules\n\nAlways write tests.\n",
        )
        .unwrap();

        let g_global = mk_gr(
            "gr-1",
            "crates/core/store.rs",
            vec!["ProjectStore"],
            None,
            GuardrailOrigin::HumanLocked,
        );
        let g_scoped = mk_gr(
            "gr-2",
            "web/src/api.ts",
            vec!["api"],
            Some("web"),
            GuardrailOrigin::HumanLocked,
        );
        let g_pending = mk_gr(
            "gr-3",
            "web/src/api.ts",
            vec!["api"],
            Some("web"),
            GuardrailOrigin::AiDiscovered,
        );
        let g_stale_locked = mk_gr(
            "gr-4",
            "crates/core/deleted.rs",
            vec!["missingFn"],
            None,
            GuardrailOrigin::HumanLocked,
        );

        let proj = mk_project(&tmp, vec![g_global, g_scoped, g_pending, g_stale_locked]);
        let cfg = IdeSyncConfig {
            enabled: true,
            targets: vec![
                IdeSyncTarget::Cursor,
                IdeSyncTarget::ClaudeMd,
                IdeSyncTarget::AgentsRules,
            ],
            include_pending: false,
            include_logic_map: true,
            git_mode: IdeGitMode::LocalExclude,
            last_synced_at: None,
            last_fingerprint: None,
        };

        // 1. Preview does NOT write to disk and accurately gates pending & stale locked rules
        let preview = preview_ide_sync(&proj, Some(&cfg)).unwrap();
        assert_eq!(preview.compiled_guardrail_count, 2);
        assert_eq!(preview.skipped_pending_count, 1);
        assert_eq!(preview.skipped_stale_locked.len(), 1);
        assert_eq!(preview.skipped_stale_locked[0].id, "gr-4");
        assert!(preview.has_changes);
        assert!(!tmp.join(".cursor/rules/ambervein-guardrails-global.mdc").exists());

        // 2. Apply writes Cursor global + web .mdc, updates CLAUDE.md preserving prose, writes .agents/rules, updates .git/info/exclude
        let res = apply_ide_sync(&proj, &cfg).unwrap();
        assert_eq!(res.compiled_guardrail_count, 2);
        assert_eq!(res.written_count, 5);
        assert_eq!(res.deleted_count, 0);

        let cursor_global =
            fs::read_to_string(tmp.join(".cursor/rules/ambervein-guardrails-global.mdc")).unwrap();
        assert!(cursor_global.contains("alwaysApply: true"));
        assert!(cursor_global.contains("ProjectStore"));
        assert!(!cursor_global.contains("missingFn"));

        let cursor_web =
            fs::read_to_string(tmp.join(".cursor/rules/ambervein-guardrails-web.mdc")).unwrap();
        assert!(cursor_web.contains("\"web/**\""));
        assert!(cursor_web.contains("web/src/api.ts#api"));

        let claude_md = fs::read_to_string(tmp.join("CLAUDE.md")).unwrap();
        assert!(claude_md.contains("# Team Hand-Written Rules"));
        assert!(claude_md.contains("Always write tests."));
        assert!(claude_md.contains(MANAGED_BLOCK_START_PREFIX));

        let exclude = fs::read_to_string(tmp.join(".git/info/exclude")).unwrap();
        assert!(exclude.contains(EXCLUDE_BLOCK_START));
        assert!(exclude.contains("CLAUDE.md"));
        assert!(exclude.contains(".cursor/rules/ambervein-guardrails-*.mdc"));

        // 3. Re-running apply with unchanged guardrails is 100% idempotent (0 writes, 5 unchanged)
        let res2 = apply_ide_sync(&proj, &cfg).unwrap();
        assert_eq!(res2.written_count, 0);
        assert_eq!(res2.unchanged_count, 5);

        // 4. Uninstall cleanly removes managed files & strips CLAUDE.md block without touching user prose
        let uninst = uninstall_ide_sync(&proj).unwrap();
        assert_eq!(uninst.removed_files.len(), 3); // 2 cursor .mdc + .agents/rules/ambervein-guardrails.md
        assert_eq!(uninst.cleaned_files, vec!["CLAUDE.md"]);
        assert!(uninst.git_exclude_cleaned);
        assert!(!tmp.join(".cursor/rules/ambervein-guardrails-global.mdc").exists());
        assert!(!tmp.join(AGENTS_RULES_PATH).exists());

        let claude_after = fs::read_to_string(tmp.join("CLAUDE.md")).unwrap();
        assert_eq!(
            claude_after.trim(),
            "# Team Hand-Written Rules\n\nAlways write tests."
        );
        let exclude_after = fs::read_to_string(tmp.join(".git/info/exclude")).unwrap();
        assert!(!exclude_after.contains(EXCLUDE_BLOCK_START));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn compiles_verified_logic_map_filters_broken_and_converge_links_and_respects_toggle() {
        use crate::models::{LinkKind, NodeLink, NodeRole, VirtualNode};

        let tmp = std::env::temp_dir().join(format!("ambervein_logic_map_{}", Uuid::new_v4()));
        fs::create_dir_all(tmp.join("crates/core")).unwrap();
        fs::create_dir_all(tmp.join("web/src")).unwrap();
        fs::write(tmp.join("crates/core/store.rs"), "pub struct ProjectStore;\n").unwrap();
        fs::write(tmp.join("web/src/api.ts"), "export const api = {};\n").unwrap();
        fs::write(tmp.join("web/src/hidden.ts"), "export const hidden = 1;\n").unwrap();

        let mut proj = mk_project(
            &tmp,
            vec![mk_gr(
                "gr-scoped",
                "web/src/api.ts",
                vec!["api"],
                Some("web"),
                GuardrailOrigin::HumanLocked,
            )],
        );
        proj.node_aliases
            .insert("web/src/api.ts".to_string(), "前端唯一通道".to_string());
        proj.node_aliases
            .insert("crates/core/store.rs".to_string(), "核心存储".to_string());
        proj.hidden_nodes.push("web/src/hidden.ts".to_string());
        proj.virtual_nodes.push(VirtualNode {
            id: "milestone_v1".to_string(),
            parent_path: String::new(),
            name: "milestone_v1".to_string(),
            display_name: Some("v1 发版".to_string()),
            is_dir: false,
            role: Some(NodeRole::Converge),
            created_at: "2026-01-01T00:00:00Z".to_string(),
        });
        proj.virtual_nodes.push(VirtualNode {
            id: "virtual_spec".to_string(),
            parent_path: String::new(),
            name: "virtual_spec".to_string(),
            display_name: Some("虚拟架构规格".to_string()),
            is_dir: false,
            role: None,
            created_at: "2026-01-01T00:00:00Z".to_string(),
        });
        proj.node_links = vec![
            // 1. Fresh disk-to-disk logic link with alias + multiline note
            NodeLink {
                id: "lnk-fresh".to_string(),
                from_path: "web/src/api.ts".to_string(),
                to_path: "crates/core/store.rs".to_string(),
                label: "双端桥接".to_string(),
                note: Some("桌面端走 IPC\n网页端走 HTTP".to_string()),
                color: None,
                from_port: None,
                to_port: None,
                kind: None,
                flow_state: None,
                sync_watch: None,
                created_at: "2026-01-01T00:00:00Z".to_string(),
            },
            // 2. Fresh virtual-to-disk logic link (non-converge virtual node is valid)
            NodeLink {
                id: "lnk-virtual".to_string(),
                from_path: "virtual_spec".to_string(),
                to_path: "web/src/api.ts".to_string(),
                label: "指导实现".to_string(),
                note: None,
                color: None,
                from_port: None,
                to_port: None,
                kind: Some(LinkKind::Logic),
                flow_state: None,
                sync_watch: None,
                created_at: "2026-01-01T00:00:00Z".to_string(),
            },
            // 3. Broken: missing disk path
            NodeLink {
                id: "lnk-missing".to_string(),
                from_path: "crates/app-server/main.rs".to_string(),
                to_path: "crates/core/store.rs".to_string(),
                label: "已删除路径".to_string(),
                note: None,
                color: None,
                from_port: None,
                to_port: None,
                kind: None,
                flow_state: None,
                sync_watch: None,
                created_at: "2026-01-01T00:00:00Z".to_string(),
            },
            // 4. Broken: hidden node
            NodeLink {
                id: "lnk-hidden".to_string(),
                from_path: "web/src/hidden.ts".to_string(),
                to_path: "web/src/api.ts".to_string(),
                label: "已隐藏节点".to_string(),
                note: None,
                color: None,
                from_port: None,
                to_port: None,
                kind: None,
                flow_state: None,
                sync_watch: None,
                created_at: "2026-01-01T00:00:00Z".to_string(),
            },
            // 5. Converge milestone link -> MUST be excluded from Logic Map and NOT flagged broken
            NodeLink {
                id: "lnk-converge".to_string(),
                from_path: "web/src/api.ts".to_string(),
                to_path: "milestone_v1".to_string(),
                label: "收束交付".to_string(),
                note: None,
                color: None,
                from_port: None,
                to_port: None,
                kind: Some(LinkKind::Converge),
                flow_state: None,
                sync_watch: None,
                created_at: "2026-01-01T00:00:00Z".to_string(),
            },
        ];

        // Evaluate freshness directly
        let (fresh, broken) = evaluate_project_logic_links(&proj);
        assert_eq!(fresh.len(), 2);
        assert_eq!(broken.len(), 2);
        assert!(broken
            .iter()
            .any(|b| b.id == "lnk-missing" && b.reason.contains("Source '") && b.reason.contains("does not exist on disk")));
        assert!(broken
            .iter()
            .any(|b| b.id == "lnk-hidden" && b.reason.contains("Source '") && b.reason.contains("logically hidden")));

        // Verify empty link label falls back to English "related" and pending guardrail uses "[Pending Review] "
        let mut unlabeled = proj.clone();
        unlabeled.node_links.push(NodeLink {
            id: "lnk-unlabeled".to_string(),
            from_path: "crates/core/store.rs".to_string(),
            to_path: "web/src/api.ts".to_string(),
            label: "   ".to_string(),
            note: None,
            color: None,
            from_port: None,
            to_port: None,
            kind: None,
            flow_state: None,
            sync_watch: None,
            created_at: "2026-01-01T00:00:00Z".to_string(),
        });
        unlabeled.arch_guardrails.push(mk_gr(
            "gr-pending",
            "crates/core/store.rs",
            vec![],
            None,
            GuardrailOrigin::AiDiscovered,
        ));
        let preview_pending = preview_ide_sync(
            &unlabeled,
            Some(&IdeSyncConfig {
                enabled: true,
                targets: vec![IdeSyncTarget::AgentsRules],
                include_pending: true,
                include_logic_map: true,
                git_mode: IdeGitMode::LocalExclude,
                last_synced_at: None,
                last_fingerprint: None,
            }),
        )
        .unwrap();
        let rules_preview = preview_pending
            .files
            .iter()
            .find(|f| f.relative_path == AGENTS_RULES_PATH)
            .expect("agents rules preview must exist");
        let preview_text = rules_preview.content_preview.as_deref().unwrap_or("");
        assert!(preview_text.contains("--[related]-->"));
        assert!(preview_text.contains("[Pending Review] "));
        assert!(!preview_text.contains("[AI待确认]"));

        // Apply with Cursor (note: only scoped guardrail exists, yet global .mdc MUST be generated for Logic Map!)
        let cfg = IdeSyncConfig {
            enabled: true,
            targets: vec![IdeSyncTarget::Cursor, IdeSyncTarget::AgentsRules],
            include_pending: false,
            include_logic_map: true,
            git_mode: IdeGitMode::LocalExclude,
            last_synced_at: None,
            last_fingerprint: None,
        };
        let res = apply_ide_sync(&proj, &cfg).unwrap();
        assert_eq!(res.compiled_guardrail_count, 1);
        assert_eq!(res.compiled_logic_link_count, 2);
        assert_eq!(res.broken_logic_links.len(), 2);

        let rules_md = fs::read_to_string(tmp.join(AGENTS_RULES_PATH)).unwrap();
        assert!(rules_md.contains("### Core Logic Map"));
        assert!(rules_md.contains("`web/src/api.ts` (前端唯一通道) --[双端桥接]--> `crates/core/store.rs` (核心存储)：桌面端走 IPC 网页端走 HTTP"));
        assert!(rules_md.contains("`virtual_spec` --[指导实现]--> `web/src/api.ts` (前端唯一通道)"));
        assert!(!rules_md.contains("app-server"));
        assert!(!rules_md.contains("hidden.ts"));
        assert!(!rules_md.contains("milestone_v1"));

        let cursor_global =
            fs::read_to_string(tmp.join(".cursor/rules/ambervein-guardrails-global.mdc")).unwrap();
        assert!(cursor_global.contains("alwaysApply: true"));
        assert!(cursor_global.contains("### Core Logic Map"));

        // Toggling include_logic_map=false omits Logic Map and cleans orphan global .mdc
        let cfg_off = IdeSyncConfig {
            include_logic_map: false,
            ..cfg
        };
        let res_off = apply_ide_sync(&proj, &cfg_off).unwrap();
        assert_eq!(res_off.compiled_logic_link_count, 0);
        assert!(res_off.broken_logic_links.is_empty());
        assert!(!tmp.join(".cursor/rules/ambervein-guardrails-global.mdc").exists());
        let rules_off = fs::read_to_string(tmp.join(AGENTS_RULES_PATH)).unwrap();
        assert!(!rules_off.contains("### Core Logic Map"));

        // Legacy IdeSyncConfig JSON without `include_logic_map` defaults to true & is_default() matches
        let legacy: IdeSyncConfig = serde_json::from_str(r#"{"enabled":false}"#).unwrap();
        assert!(legacy.include_logic_map);
        assert!(legacy.is_default());

        // Defense-in-depth: apply_ide_sync MUST refuse disk writes when config.enabled == false
        let disabled_cfg = IdeSyncConfig {
            enabled: false,
            ..cfg_off
        };
        assert!(apply_ide_sync(&proj, &disabled_cfg).is_err());

        let _ = fs::remove_dir_all(&tmp);
    }

    fn mk_vein_node(
        path: &str,
        relation: Option<&str>,
        note: Option<&str>,
        branches: Vec<crate::models::CausalVeinNode>,
    ) -> crate::models::CausalVeinNode {
        crate::models::CausalVeinNode {
            id: None,
            path: path.to_string(),
            symbol: None,
            label: None,
            relation: relation.map(String::from),
            relation_alias: None,
            note: note.map(String::from),
            note_alias: None,
            side: None,
            branches,
        }
    }

    #[test]
    fn agents_rules_non_destructive_updates_and_safe_uninstall() {
        let tmp = std::env::temp_dir().join(format!("ambervein_agents_rules_{}", Uuid::new_v4()));
        fs::create_dir_all(tmp.join("crates/core")).unwrap();
        fs::create_dir_all(tmp.join(".agents/rules")).unwrap();
        fs::write(tmp.join("crates/core/store.rs"), "pub struct ProjectStore;\n").unwrap();
        fs::write(tmp.join("crates/core/extra.rs"), "pub fn extra_fn() {}\n").unwrap();

        let rules_path = tmp.join(AGENTS_RULES_PATH);

        // Case A: User prose ABOVE and BELOW an existing managed block survives repeated updates with changed hashes
        let initial_content = format!(
            "# My Top Custom Rules\n\nNever drop user prose above.\n\n{} hash=deadbeef00000000 synced=2025-01-01 -->\nold generated content\n{}\n\n## Bottom Team Notes\n\nNever drop user prose below.\n",
            MANAGED_BLOCK_START_PREFIX, MANAGED_BLOCK_END
        );
        fs::write(&rules_path, &initial_content).unwrap();

        let mut proj = mk_project(
            &tmp,
            vec![mk_gr(
                "gr-1",
                "crates/core/store.rs",
                vec!["ProjectStore"],
                None,
                GuardrailOrigin::HumanLocked,
            )],
        );
        let cfg = IdeSyncConfig {
            enabled: true,
            targets: vec![IdeSyncTarget::AgentsRules],
            include_pending: false,
            include_logic_map: true,
            git_mode: IdeGitMode::LocalExclude,
            last_synced_at: None,
            last_fingerprint: None,
        };

        let preview = preview_ide_sync(&proj, Some(&cfg)).unwrap();
        let plan = preview
            .files
            .iter()
            .find(|f| f.relative_path == AGENTS_RULES_PATH)
            .unwrap();
        assert!(plan.managed_block_only);
        assert_eq!(plan.action, IdeSyncFileAction::Update);

        // First sync replaces ONLY the managed block
        let res1 = apply_ide_sync(&proj, &cfg).unwrap();
        assert_eq!(res1.written_count, 1);
        let after1 = fs::read_to_string(&rules_path).unwrap();
        assert!(after1.contains("# My Top Custom Rules\n\nNever drop user prose above."));
        assert!(after1.contains("## Bottom Team Notes\n\nNever drop user prose below."));
        assert!(after1.contains("ProjectStore"));
        assert!(!after1.contains("old generated content"));

        // Second sync with a NEW guardrail (hash changes) STILL preserves top and bottom user prose
        proj.arch_guardrails.push(mk_gr(
            "gr-2",
            "crates/core/extra.rs",
            vec!["extra_fn"],
            None,
            GuardrailOrigin::HumanLocked,
        ));
        let res2 = apply_ide_sync(&proj, &cfg).unwrap();
        assert_eq!(res2.written_count, 1);
        assert_ne!(res2.fingerprint, res1.fingerprint);
        let after2 = fs::read_to_string(&rules_path).unwrap();
        assert!(after2.contains("# My Top Custom Rules\n\nNever drop user prose above."));
        assert!(after2.contains("## Bottom Team Notes\n\nNever drop user prose below."));
        assert!(after2.contains("ProjectStore"));
        assert!(after2.contains("extra_fn"));

        // Third sync unchanged is idempotent (0 writes)
        let res3 = apply_ide_sync(&proj, &cfg).unwrap();
        assert_eq!(res3.written_count, 0);
        assert_eq!(res3.unchanged_count, 1);

        // Uninstall strips ONLY managed block -> cleaned_files contains AGENTS_RULES_PATH, prose preserved
        let uninst1 = uninstall_ide_sync(&proj).unwrap();
        assert!(uninst1.cleaned_files.contains(&AGENTS_RULES_PATH.to_string()));
        assert!(!uninst1.removed_files.contains(&AGENTS_RULES_PATH.to_string()));
        assert!(rules_path.is_file());
        let cleaned = fs::read_to_string(&rules_path).unwrap();
        assert!(!cleaned.contains(MANAGED_BLOCK_START_PREFIX));
        assert!(!cleaned.contains(MANAGED_BLOCK_END));
        assert!(cleaned.contains("# My Top Custom Rules\n\nNever drop user prose above."));
        assert!(cleaned.contains("## Bottom Team Notes\n\nNever drop user prose below."));

        // Case B: Unmarked AGENTS_RULES_PATH (no AmberVein marker) is NEVER modified or deleted on uninstall
        let unmarked = "# Pure Hand-Authored Antigravity Rules\n\nDo not touch me.\n";
        fs::write(&rules_path, unmarked).unwrap();
        let uninst2 = uninstall_ide_sync(&proj).unwrap();
        assert!(uninst2.removed_files.is_empty());
        assert!(uninst2.cleaned_files.is_empty());
        assert_eq!(fs::read_to_string(&rules_path).unwrap(), unmarked);

        // Case C: File created purely by AmberVein (no user prose) IS deleted on uninstall
        fs::remove_file(&rules_path).unwrap();
        let res_fresh = apply_ide_sync(&proj, &cfg).unwrap();
        assert_eq!(res_fresh.written_count, 1);
        let uninst3 = uninstall_ide_sync(&proj).unwrap();
        assert_eq!(uninst3.removed_files, vec![AGENTS_RULES_PATH]);
        assert!(uninst3.cleaned_files.is_empty());
        assert!(!rules_path.exists());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn compiles_causal_veins_l1_hot_index_hybrid_dedup_and_unpinned_l2() {
        use crate::models::{CausalVein, NodeLink, VeinLayout};

        let tmp = std::env::temp_dir().join(format!("ambervein_vein_l1_{}", Uuid::new_v4()));
        fs::create_dir_all(tmp.join("docs")).unwrap();
        fs::create_dir_all(tmp.join("crates/core")).unwrap();
        fs::create_dir_all(tmp.join("web/src")).unwrap();
        fs::write(tmp.join("docs/spec.md"), "# Spec\n").unwrap();
        fs::write(tmp.join("crates/core/engine.rs"), "pub fn run() {}\n").unwrap();
        fs::write(tmp.join("crates/core/helper.rs"), "pub fn help() {}\n").unwrap();
        fs::write(tmp.join("web/src/ui.tsx"), "export const Ui = () => null;\n").unwrap();
        fs::write(tmp.join("web/src/extra.tsx"), "export const Extra = () => null;\n").unwrap();

        // Note: intentionally 0 global guardrails (only a scoped guardrail) to prove Cursor global .mdc
        // is still generated whenever compiled L1 veins are non-empty.
        let mut proj = mk_project(
            &tmp,
            vec![mk_gr(
                "gr-web",
                "web/src/ui.tsx",
                vec!["Ui"],
                Some("web"),
                GuardrailOrigin::HumanLocked,
            )],
        );

        proj.causal_veins = vec![
            // 1. Pinned fresh vein
            CausalVein {
                id: "vein-pinned01".to_string(),
                title: "Spec To UI Flow".to_string(),
                title_alias: None,
                rationale: "Core pipeline from spec to UI.".to_string(),
                rationale_alias: None,
                layout: VeinLayout::Logic,
                perspective: None,
                spine: vec![
                    mk_vein_node("docs/spec.md", None, None, vec![]),
                    mk_vein_node(
                        "crates/core/engine.rs",
                        Some("implements"),
                        None,
                        vec![mk_vein_node("crates/core/helper.rs", Some("uses"), None, vec![])],
                    ),
                    mk_vein_node("web/src/ui.tsx", Some("renders"), None, vec![]),
                ],
                cross_links: vec![],
                color: None,
                pin_to_ide_rules: true,
                human_locked: false,
                created_at: "2026-01-01T00:00:00Z".to_string(),
                updated_at: "2026-01-01T00:00:00Z".to_string(),
            },
            // 2. Pinned partially stale vein -> reported in skipped_stale_veins, live nodes still compiled into L1
            CausalVein {
                id: "vein-partial2".to_string(),
                title: "Partial Stale Flow".to_string(),
                title_alias: None,
                rationale: "One node deleted.".to_string(),
                rationale_alias: None,
                layout: VeinLayout::HorizontalAxis,
                perspective: None,
                spine: vec![
                    mk_vein_node("crates/core/engine.rs", None, None, vec![]),
                    mk_vein_node("crates/core/deleted_node.rs", Some("missing"), None, vec![]),
                    mk_vein_node("web/src/ui.tsx", Some("feeds"), None, vec![]),
                ],
                cross_links: vec![],
                color: None,
                pin_to_ide_rules: true,
                human_locked: false,
                created_at: "2026-01-02T00:00:00Z".to_string(),
                updated_at: "2026-01-02T00:00:00Z".to_string(),
            },
            // 3. Pinned completely stale vein -> reported in skipped_stale_veins, omitted from L1 & L2
            CausalVein {
                id: "vein-dead0003".to_string(),
                title: "All Stale Vein".to_string(),
                title_alias: None,
                rationale: "Completely gone.".to_string(),
                rationale_alias: None,
                layout: VeinLayout::Fishbone,
                perspective: None,
                spine: vec![mk_vein_node("crates/core/gone.rs", None, None, vec![])],
                cross_links: vec![],
                color: None,
                pin_to_ide_rules: true,
                human_locked: false,
                created_at: "2026-01-03T00:00:00Z".to_string(),
                updated_at: "2026-01-03T00:00:00Z".to_string(),
            },
            // 4. Unpinned vein (pin_to_ide_rules = false) -> excluded from L1, STILL gets L2 Cursor .mdc!
            CausalVein {
                id: "vein-unpin004".to_string(),
                title: "Unpinned Auxiliary Flow".to_string(),
                title_alias: None,
                rationale: "Loaded on demand in Cursor.".to_string(),
                rationale_alias: None,
                layout: VeinLayout::Bilateral,
                perspective: None,
                spine: vec![
                    mk_vein_node("crates/core/helper.rs", None, None, vec![]),
                    mk_vein_node("web/src/extra.tsx", Some("feeds"), None, vec![]),
                ],
                cross_links: vec![],
                color: None,
                pin_to_ide_rules: false,
                human_locked: false,
                created_at: "2026-01-04T00:00:00Z".to_string(),
                updated_at: "2026-01-04T00:00:00Z".to_string(),
            },
        ];

        proj.node_links = vec![
            // Covered by pinned `vein-pinned01` (`docs/spec.md` <-> `crates/core/engine.rs`) -> MUST be deduplicated
            NodeLink {
                id: "lnk-covered".to_string(),
                from_path: "docs/spec.md".to_string(),
                to_path: "crates/core/engine.rs".to_string(),
                label: "已被脉络覆盖".to_string(),
                note: None,
                color: None,
                from_port: None,
                to_port: None,
                kind: None,
                flow_state: None,
                sync_watch: None,
                created_at: "2026-01-01T00:00:00Z".to_string(),
            },
            // NOT covered by any compiled pinned vein (only in unpinned vein) -> MUST remain under Additional Logic Links
            NodeLink {
                id: "lnk-extra".to_string(),
                from_path: "crates/core/helper.rs".to_string(),
                to_path: "web/src/extra.tsx".to_string(),
                label: "补充连线".to_string(),
                note: Some("保留补充关系".to_string()),
                color: None,
                from_port: None,
                to_port: None,
                kind: None,
                flow_state: None,
                sync_watch: None,
                created_at: "2026-01-01T00:00:00Z".to_string(),
            },
        ];

        let cfg = IdeSyncConfig {
            enabled: true,
            targets: vec![
                IdeSyncTarget::Cursor,
                IdeSyncTarget::ClaudeMd,
                IdeSyncTarget::AgentsRules,
            ],
            include_pending: false,
            include_logic_map: true,
            git_mode: IdeGitMode::LocalExclude,
            last_synced_at: None,
            last_fingerprint: None,
        };

        let preview = preview_ide_sync(&proj, Some(&cfg)).unwrap();
        assert_eq!(preview.compiled_vein_count, 2);
        assert_eq!(preview.compiled_logic_link_count, 1);
        assert_eq!(preview.skipped_stale_veins.len(), 2);
        assert!(preview
            .skipped_stale_veins
            .iter()
            .any(|s| s.id == "vein-partial2" && s.reason.contains("crates/core/deleted_node.rs")));
        assert!(preview
            .skipped_stale_veins
            .iter()
            .any(|s| s.id == "vein-dead0003" && s.reason.contains("crates/core/gone.rs")));

        let res = apply_ide_sync(&proj, &cfg).unwrap();
        assert_eq!(res.compiled_vein_count, 2);
        assert_eq!(res.compiled_logic_link_count, 1);
        assert_eq!(res.skipped_stale_veins.len(), 2);

        // Verify CLAUDE.md, AGENTS_RULES_PATH, and Cursor global .mdc all carry L1 Hot Index + deduped Additional Logic Links
        for rel in [
            "CLAUDE.md",
            AGENTS_RULES_PATH,
            ".cursor/rules/ambervein-guardrails-global.mdc",
        ] {
            let content = fs::read_to_string(tmp.join(rel)).unwrap();
            assert!(
                content.contains("### Core Causal Veins (L1 Hot Index · Rust Verified)"),
                "missing L1 heading in {}",
                rel
            );
            assert!(
                content.contains(&format!(
                    "manage_vein(project=\"{}\", action=\"match\", path=\"<file>\")",
                    proj.name
                )),
                "missing MCP L2 hint in {}",
                rel
            );
            assert!(
                content.contains(&format!(
                    "ambervein-cli vein match \"{}\" --path <file>",
                    proj.name
                )),
                "missing CLI L2 hint in {}",
                rel
            );
            assert!(content.contains("- [vein-pinned01] (logic) Spec To UI Flow:"));
            assert!(content.contains("- [vein-partial2] (horizontal_axis) Partial Stale Flow:"));
            assert!(!content.contains("deleted_node.rs"));
            assert!(!content.contains("vein-dead0003"));
            assert!(!content.contains("vein-unpin004"));
            assert!(content.contains("### Additional Logic Links (Rust Verified)"));
            assert!(content.contains("补充连线"));
            assert!(!content.contains("已被脉络覆盖"));
            assert!(!content.contains("### Core Logic Map (Cross-Layer Causal Chains · Rust Verified)"));
        }

        // Unpinned vein STILL gets its L2 Cursor globs `.mdc`!
        let unpinned_mdc = tmp.join(".cursor/rules/ambervein-vein-unpin004.mdc");
        assert!(unpinned_mdc.is_file());
        let unpinned_raw = fs::read_to_string(&unpinned_mdc).unwrap();
        assert!(unpinned_raw.contains("alwaysApply: false"));
        assert!(unpinned_raw.contains("\"crates/core/helper.rs\""));
        assert!(unpinned_raw.contains("\"web/src/extra.tsx\""));
        assert!(unpinned_raw.contains("Loaded on demand in Cursor."));

        // All-stale vein with 0 live disk globs gets NO `.mdc` file
        assert!(!tmp.join(".cursor/rules/ambervein-vein-dead0003.mdc").exists());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn compiles_cursor_vein_l2_mdc_idempotently_with_orphans_exclude_fingerprint_and_unmarked_safety() {
        use crate::models::{CausalVein, VeinLayout};

        let tmp = std::env::temp_dir().join(format!("ambervein_vein_l2_{}", Uuid::new_v4()));
        fs::create_dir_all(tmp.join("docs")).unwrap();
        fs::create_dir_all(tmp.join("crates/core/src")).unwrap();
        fs::create_dir_all(tmp.join("web/src")).unwrap();
        fs::create_dir_all(tmp.join(".git/info")).unwrap();
        fs::create_dir_all(tmp.join(".cursor/rules")).unwrap();
        fs::write(tmp.join("docs/spec.md"), "# Spec\n").unwrap();
        fs::write(tmp.join("crates/core/src/engine.rs"), "pub fn run() {}\n").unwrap();
        fs::write(tmp.join("web/src/panel.tsx"), "export const P = () => null;\n").unwrap();

        // User-authored unmarked file starting with `ambervein-vein-` WITHOUT `MANAGED_BLOCK_START_PREFIX`
        let custom_unmarked_path = tmp.join(".cursor/rules/ambervein-vein-custom.mdc");
        let custom_unmarked_content =
            "---\ndescription: Hand-written custom rule\nalwaysApply: false\n---\n\nKeep this untouched forever.\n";
        fs::write(&custom_unmarked_path, custom_unmarked_content).unwrap();

        let mut proj = mk_project(&tmp, vec![]);
        proj.causal_veins = vec![CausalVein {
            id: "vein-11223344".to_string(),
            title: "Core Flow --- Multi\nLine Title".to_string(),
            title_alias: None,
            rationale: "Initial L2 rationale.".to_string(),
            rationale_alias: None,
            layout: VeinLayout::Logic,
            perspective: None,
            spine: vec![
                mk_vein_node("docs/spec.md", None, Some("Spec entry"), vec![]),
                mk_vein_node(
                    "crates/core/src/engine.rs",
                    Some("implements"),
                    Some("Core engine"),
                    vec![mk_vein_node(
                        "web/src",
                        Some("renders"),
                        Some("Deep branch detail v1"),
                        vec![],
                    )],
                ),
            ],
            cross_links: vec![],
            color: None,
            pin_to_ide_rules: true,
            human_locked: false,
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        }];

        // 1. Defense-in-depth: ide_sync.enabled == false refuses disk writes even with veins present
        let disabled_cfg = IdeSyncConfig {
            enabled: false,
            targets: vec![IdeSyncTarget::Cursor, IdeSyncTarget::ClaudeMd],
            include_pending: false,
            include_logic_map: true,
            git_mode: IdeGitMode::LocalExclude,
            last_synced_at: None,
            last_fingerprint: None,
        };
        assert!(apply_ide_sync(&proj, &disabled_cfg).is_err());
        assert!(!tmp.join(".cursor/rules/ambervein-vein-11223344.mdc").exists());
        assert!(!tmp.join("CLAUDE.md").exists());

        // 2. Apply with Cursor enabled generates L2 vein `.mdc` + global `.mdc` + `.git/info/exclude`
        let cfg = IdeSyncConfig {
            enabled: true,
            targets: vec![IdeSyncTarget::Cursor],
            include_pending: false,
            include_logic_map: true,
            git_mode: IdeGitMode::LocalExclude,
            last_synced_at: None,
            last_fingerprint: None,
        };
        let res1 = apply_ide_sync(&proj, &cfg).unwrap();
        assert_eq!(res1.compiled_vein_count, 1);
        assert_eq!(res1.written_count, 3); // global .mdc + vein .mdc + .git/info/exclude
        assert_eq!(res1.deleted_count, 0);

        let vein_mdc_path = tmp.join(".cursor/rules/ambervein-vein-11223344.mdc");
        let vein_mdc = fs::read_to_string(&vein_mdc_path).unwrap();
        let desc_line = vein_mdc
            .lines()
            .find(|l| l.starts_with("description:"))
            .unwrap();
        assert_eq!(
            desc_line,
            "description: AmberVein Causal Vein [vein-11223344] — Core Flow — Multi Line Title (logic)"
        );
        assert!(!desc_line.contains("---"));
        assert!(vein_mdc.contains("globs:\n"));
        assert!(vein_mdc.contains("  - \"crates/core/src/engine.rs\""));
        assert!(vein_mdc.contains("  - \"docs/spec.md\""));
        assert!(vein_mdc.contains("  - \"web/src/**\""));
        assert!(vein_mdc.contains("alwaysApply: false"));
        assert!(vein_mdc.contains(MANAGED_BLOCK_START_PREFIX));
        assert!(vein_mdc.contains("Initial L2 rationale."));
        assert!(vein_mdc.contains("Deep branch detail v1"));

        let exclude = fs::read_to_string(tmp.join(".git/info/exclude")).unwrap();
        assert!(exclude.contains(".cursor/rules/ambervein-vein-*.mdc"));
        assert!(exclude.contains(".cursor/rules/ambervein-guardrails-*.mdc"));

        // Unmarked custom file untouched!
        assert_eq!(
            fs::read_to_string(&custom_unmarked_path).unwrap(),
            custom_unmarked_content
        );

        // 3. Idempotent 2nd apply: 0 writes, 0 deletes
        let res2 = apply_ide_sync(&proj, &cfg).unwrap();
        assert_eq!(res2.written_count, 0);
        assert_eq!(res2.deleted_count, 0);
        assert_eq!(res2.unchanged_count, 3);
        assert_eq!(res2.fingerprint, res1.fingerprint);

        // 4. L2-only change (rationale + branch note) updates overall fingerprint & rewrites vein `.mdc`
        proj.causal_veins[0].rationale = "Updated L2 rationale.".to_string();
        proj.causal_veins[0].spine[1].branches[0].note = Some("Deep branch detail v2".to_string());
        let prev_l2_edit = preview_ide_sync(&proj, Some(&cfg)).unwrap();
        assert_ne!(prev_l2_edit.fingerprint, res1.fingerprint);
        let res3 = apply_ide_sync(&proj, &cfg).unwrap();
        assert_eq!(res3.fingerprint, prev_l2_edit.fingerprint);
        assert_eq!(res3.written_count, 1); // ONLY vein `.mdc` updated!
        let vein_mdc_v2 = fs::read_to_string(&vein_mdc_path).unwrap();
        assert!(vein_mdc_v2.contains("Updated L2 rationale."));
        assert!(vein_mdc_v2.contains("Deep branch detail v2"));

        // 5. Removing vein deletes orphan `.cursor/rules/ambervein-vein-11223344.mdc`, cleans exclude,
        //    and NEVER touches unmarked `.cursor/rules/ambervein-vein-custom.mdc`
        let saved_vein = proj.causal_veins.pop().unwrap();
        let res_orphan = apply_ide_sync(&proj, &cfg).unwrap();
        assert_eq!(res_orphan.compiled_vein_count, 0);
        assert_eq!(res_orphan.deleted_count, 2); // orphan global .mdc + orphan vein .mdc
        assert!(!vein_mdc_path.exists());
        assert!(!tmp.join(".cursor/rules/ambervein-guardrails-global.mdc").exists());
        let exclude_after_orphan = fs::read_to_string(tmp.join(".git/info/exclude")).unwrap();
        assert!(!exclude_after_orphan.contains(".cursor/rules/ambervein-vein-*.mdc"));
        assert_eq!(
            fs::read_to_string(&custom_unmarked_path).unwrap(),
            custom_unmarked_content
        );

        // 6. Re-add vein, apply, then zero-residue uninstall -> removes managed vein `.mdc`,
        //    cleans `.git/info/exclude`, and STILL leaves unmarked `.cursor/rules/ambervein-vein-custom.mdc` untouched!
        proj.causal_veins.push(saved_vein);
        apply_ide_sync(&proj, &cfg).unwrap();
        assert!(vein_mdc_path.is_file());

        let uninst = uninstall_ide_sync(&proj).unwrap();
        assert!(uninst
            .removed_files
            .contains(&".cursor/rules/ambervein-vein-11223344.mdc".to_string()));
        assert!(uninst
            .removed_files
            .contains(&".cursor/rules/ambervein-guardrails-global.mdc".to_string()));
        assert!(!uninst
            .removed_files
            .contains(&".cursor/rules/ambervein-vein-custom.mdc".to_string()));
        assert!(uninst.git_exclude_cleaned);
        assert!(!vein_mdc_path.exists());
        assert_eq!(
            fs::read_to_string(&custom_unmarked_path).unwrap(),
            custom_unmarked_content
        );
        let exclude_final = fs::read_to_string(tmp.join(".git/info/exclude")).unwrap();
        assert!(!exclude_final.contains(EXCLUDE_BLOCK_START));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn refuses_to_overwrite_or_delete_unmarked_cursor_guardrails_mdc() {
        let tmp = std::env::temp_dir().join(format!("ambervein_unmarked_gr_mdc_{}", Uuid::new_v4()));
        fs::create_dir_all(tmp.join("crates/core")).unwrap();
        fs::create_dir_all(tmp.join(".cursor/rules")).unwrap();
        fs::write(tmp.join("crates/core/store.rs"), "pub struct ProjectStore;\n").unwrap();

        let unmarked_path = tmp.join(".cursor/rules/ambervein-guardrails-global.mdc");
        let hand_written = "---\ndescription: User Custom Global Rule\nalwaysApply: true\n---\n\n# Do NOT overwrite me\n";
        fs::write(&unmarked_path, hand_written).unwrap();

        let proj = mk_project(
            &tmp,
            vec![mk_gr(
                "gr-1",
                "crates/core/store.rs",
                vec!["ProjectStore"],
                None,
                GuardrailOrigin::HumanLocked,
            )],
        );
        let cfg = IdeSyncConfig {
            enabled: true,
            targets: vec![IdeSyncTarget::Cursor],
            include_pending: false,
            include_logic_map: true,
            git_mode: IdeGitMode::LocalExclude,
            last_synced_at: None,
            last_fingerprint: None,
        };

        let preview = preview_ide_sync(&proj, Some(&cfg)).unwrap();
        let plan = preview
            .files
            .iter()
            .find(|f| f.relative_path == ".cursor/rules/ambervein-guardrails-global.mdc")
            .unwrap();
        assert_eq!(plan.action, IdeSyncFileAction::Unchanged);

        let applied = apply_ide_sync(&proj, &cfg).unwrap();
        assert_eq!(applied.written_count, 0);
        assert_eq!(fs::read_to_string(&unmarked_path).unwrap(), hand_written);

        let uninst = uninstall_ide_sync(&proj).unwrap();
        assert!(uninst.removed_files.is_empty());
        assert_eq!(fs::read_to_string(&unmarked_path).unwrap(), hand_written);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn map_mcp_client_strictly_matches_exact_global_host_allowlist() {
        // Allowed hosts (case + whitespace insensitive)
        for name in ["claude-code", "Claude Code", "  ClaudeCode  ", "CLAUDE-CODE"] {
            assert_eq!(
                map_mcp_client_to_global_sync_target(Some(name)),
                Some((IdeSyncTarget::ClaudeMd, "CLAUDE.md"))
            );
        }
        for name in ["codex", "codex-cli", "openai-codex", "Codex-MCP-Client"] {
            assert_eq!(
                map_mcp_client_to_global_sync_target(Some(name)),
                Some((IdeSyncTarget::AgentsMd, "AGENTS.md"))
            );
        }
        for name in ["antigravity", "antigravity-client", "Google-Antigravity"] {
            assert_eq!(
                map_mcp_client_to_global_sync_target(Some(name)),
                Some((IdeSyncTarget::AgentsRules, AGENTS_RULES_PATH))
            );
        }
        assert_eq!(
            map_mcp_client_to_global_sync_target(Some("  Gemini-CLI ")),
            Some((IdeSyncTarget::GeminiMd, "GEMINI.md"))
        );

        // Strictly rejected hosts (no substring matching, no per-glob/proxy/desktop hosts)
        for rejected in [
            None,
            Some(""),
            Some("   "),
            Some("cursor"),
            Some("Cursor"),
            Some("orca"),
            Some("orca-hub"),
            Some("mcp-proxy"),
            Some("claude-desktop"),
            Some("claude"),
            Some("my-claude-code-proxy"),
            Some("vscode"),
            Some("github-copilot"),
            Some("gemini"),
            Some("unknown-agent"),
        ] {
            assert_eq!(
                map_mcp_client_to_global_sync_target(rejected),
                None,
                "client {:?} must NOT match global dedup allowlist",
                rejected
            );
        }
    }

    #[test]
    fn resolve_synced_guardrail_dedup_enforces_all_four_gates_read_only() {
        use crate::models::{GuardrailRetireKind, GuardrailRetireProposal};

        let tmp = std::env::temp_dir().join(format!("ambervein_dedup_test_{}", Uuid::new_v4()));
        fs::create_dir_all(tmp.join("crates/core")).unwrap();
        fs::create_dir_all(tmp.join("web/src")).unwrap();
        fs::write(tmp.join("crates/core/store.rs"), "pub struct ProjectStore;\n").unwrap();
        fs::write(tmp.join("web/src/api.ts"), "export const api = {};\n").unwrap();

        let g_global = mk_gr(
            "gr-1",
            "crates/core/store.rs",
            vec!["ProjectStore"],
            None,
            GuardrailOrigin::HumanLocked,
        );
        let g_web = mk_gr(
            "gr-2",
            "web/src/api.ts",
            vec!["api"],
            Some("web"),
            GuardrailOrigin::HumanLocked,
        );

        let mut proj = mk_project(&tmp, vec![g_global.clone(), g_web.clone()]);

        // Gate 1: disabled ide_sync -> None
        assert!(resolve_synced_guardrail_dedup(&proj, Some("claude-code"), None).is_none());

        // Enable all 4 global targets + Cursor and run apply_ide_sync
        let cfg = IdeSyncConfig {
            enabled: true,
            targets: vec![
                IdeSyncTarget::ClaudeMd,
                IdeSyncTarget::AgentsMd,
                IdeSyncTarget::AgentsRules,
                IdeSyncTarget::GeminiMd,
                IdeSyncTarget::Cursor,
            ],
            include_pending: false,
            include_logic_map: true,
            git_mode: IdeGitMode::LocalExclude,
            last_synced_at: None,
            last_fingerprint: None,
        };
        let sync_res = apply_ide_sync(&proj, &cfg).unwrap();
        proj.ide_sync = sync_res.config.clone();

        // Happy paths across all 4 allowed hosts (scoped & global)
        let d_claude =
            resolve_synced_guardrail_dedup(&proj, Some("  Claude Code "), Some("crates/core/store.rs"))
                .expect("claude-code should dedup");
        assert_eq!(d_claude.target, IdeSyncTarget::ClaudeMd);
        assert_eq!(d_claude.target_path, "CLAUDE.md");
        assert_eq!(d_claude.matched_count, 1);
        assert_eq!(d_claude.total_count, 2);
        assert_eq!(
            d_claude.compact_line,
            "guardrails: 1/2 matched, all fresh (synced in CLAUDE.md; call manage_guardrails(action=\"list\") if full text needed)"
        );

        let d_codex = resolve_synced_guardrail_dedup(&proj, Some("codex-cli"), Some("web/src/api.ts"))
            .expect("codex-cli should dedup");
        assert_eq!(d_codex.target, IdeSyncTarget::AgentsMd);
        assert_eq!(d_codex.target_path, "AGENTS.md");
        assert_eq!(d_codex.matched_count, 2);
        assert_eq!(d_codex.total_count, 2);

        let d_agy = resolve_synced_guardrail_dedup(&proj, Some("Antigravity"), None)
            .expect("antigravity should dedup");
        assert_eq!(d_agy.target, IdeSyncTarget::AgentsRules);
        assert_eq!(d_agy.target_path, AGENTS_RULES_PATH);

        let d_gem = resolve_synced_guardrail_dedup(&proj, Some("gemini-cli"), None)
            .expect("gemini-cli should dedup");
        assert_eq!(d_gem.target, IdeSyncTarget::GeminiMd);
        assert_eq!(d_gem.target_path, "GEMINI.md");

        // Rejected hosts even when Cursor is synced
        for rejected in [Some("cursor"), Some("orca"), Some("claude-desktop"), Some(""), None] {
            assert!(
                resolve_synced_guardrail_dedup(&proj, rejected, None).is_none(),
                "host {:?} must fall back to full card",
                rejected
            );
        }

        // Target mismatch (ClaudeMd removed from targets) -> None
        let mut mismatch_proj = proj.clone();
        mismatch_proj.ide_sync.targets = vec![IdeSyncTarget::AgentsMd];
        assert!(resolve_synced_guardrail_dedup(&mismatch_proj, Some("claude-code"), None).is_none());

        // Fingerprint drift -> None
        let mut drifted = proj.clone();
        drifted.ide_sync.last_fingerprint = Some("0000000000000000".to_string());
        assert!(resolve_synced_guardrail_dedup(&drifted, Some("claude-code"), None).is_none());

        // Missing last_fingerprint -> None
        let mut no_fp = proj.clone();
        no_fp.ide_sync.last_fingerprint = Some("   ".to_string());
        assert!(resolve_synced_guardrail_dedup(&no_fp, Some("claude-code"), None).is_none());

        // Uncompiled ai_discovered guardrail: include_pending=false -> None; include_pending=true + synced -> Some
        let mut pending_proj = proj.clone();
        pending_proj.arch_guardrails.push(mk_gr(
            "gr-pending",
            "crates/core/store.rs",
            vec!["ProjectStore"],
            None,
            GuardrailOrigin::AiDiscovered,
        ));
        let res_pending_off = apply_ide_sync(&pending_proj, &pending_proj.ide_sync).unwrap();
        pending_proj.ide_sync = res_pending_off.config;
        assert!(
            resolve_synced_guardrail_dedup(&pending_proj, Some("claude-code"), None).is_none(),
            "uncompiled ai_discovered guardrail must prevent dedup when include_pending=false"
        );
        let mut cfg_pending_on = pending_proj.ide_sync.clone();
        cfg_pending_on.include_pending = true;
        let res_pending_on = apply_ide_sync(&pending_proj, &cfg_pending_on).unwrap();
        pending_proj.ide_sync = res_pending_on.config;
        assert!(
            resolve_synced_guardrail_dedup(&pending_proj, Some("claude-code"), None).is_some(),
            "compiled ai_discovered guardrail should allow dedup when include_pending=true"
        );

        // Re-apply baseline proj so disk matches proj.ide_sync again
        let res_restore = apply_ide_sync(&proj, &cfg).unwrap();
        proj.ide_sync = res_restore.config;
        assert!(resolve_synced_guardrail_dedup(&proj, Some("claude-code"), None).is_some());

        // Pending retire_proposal on matched guardrail -> None
        let mut retiring = proj.clone();
        retiring.arch_guardrails[0].retire_proposal = Some(GuardrailRetireProposal {
            kind: GuardrailRetireKind::Removed,
            target_path: None,
            replaced_by: None,
            reason: "Deprecated".to_string(),
            proposed_at: "2026-01-02T00:00:00Z".to_string(),
        });
        assert!(resolve_synced_guardrail_dedup(&retiring, Some("claude-code"), None).is_none());

        // Stale guardrail on matched scope -> None
        let mut stale_proj = proj.clone();
        stale_proj.arch_guardrails[0].symbols = vec!["NonExistentSymbol".to_string()];
        assert!(resolve_synced_guardrail_dedup(&stale_proj, Some("claude-code"), None).is_none());

        // Tampered rule file on disk (silent body edit keeping hash header intact!) -> None
        let claude_path = tmp.join("CLAUDE.md");
        let original_claude = fs::read_to_string(&claude_path).unwrap();

        // CRLF (`\r\n`) managed block surrounded by user prose BEFORE and AFTER still passes dedup
        let crlf_with_prose = format!(
            "# Top Team Notes\r\n\r\n{}\r\n\r\n## Bottom Team Notes\r\n",
            original_claude.trim().replace('\n', "\r\n")
        );
        fs::write(&claude_path, &crlf_with_prose).unwrap();
        assert!(
            resolve_synced_guardrail_dedup(&proj, Some("claude-code"), None).is_some(),
            "CRLF managed block surrounded by user prose must still pass dedup"
        );

        // Stripped end marker (`<!-- ambervein:guardrails:end -->`) fails closed -> None
        let stripped_end = original_claude.replace(MANAGED_BLOCK_END, "");
        fs::write(&claude_path, &stripped_end).unwrap();
        assert!(
            resolve_synced_guardrail_dedup(&proj, Some("claude-code"), None).is_none(),
            "stripped managed block end marker must fail closed"
        );

        let tampered_body = original_claude.replace("ProjectStore", "TamperedStore");
        fs::write(&claude_path, &tampered_body).unwrap();
        assert!(
            resolve_synced_guardrail_dedup(&proj, Some("claude-code"), None).is_none(),
            "body tamper inside managed block must prevent dedup"
        );
        // Tampered rule file on disk (header replaced) -> None
        fs::write(&claude_path, "# Hand-replaced content without guardrails\n").unwrap();
        assert!(resolve_synced_guardrail_dedup(&proj, Some("claude-code"), None).is_none());

        // Deleted rule file on disk -> None (and read-only: must NOT recreate the file!)
        fs::remove_file(&claude_path).unwrap();
        assert!(resolve_synced_guardrail_dedup(&proj, Some("claude-code"), None).is_none());
        assert!(!claude_path.exists(), "dedup check must never write to disk");

        // Missing root_path -> None without error/panic
        let mut missing_root = proj.clone();
        missing_root.root_path = tmp
            .join("definitely_missing_root_dir")
            .to_string_lossy()
            .to_string();
        assert!(resolve_synced_guardrail_dedup(&missing_root, Some("codex"), None).is_none());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn resolve_git_info_exclude_rejects_arbitrary_gitdir_and_commondir() {
        let base = std::env::temp_dir().join(format!("ambervein_gitdir_sec_{}", Uuid::new_v4()));
        let outside = base.join("outside_victim");
        let malicious_repo = base.join("malicious_repo");
        fs::create_dir_all(&outside).unwrap();
        fs::create_dir_all(&malicious_repo).unwrap();

        // 1. Malicious `.git` file pointing `gitdir:` to an arbitrary outside directory
        fs::write(
            malicious_repo.join(".git"),
            format!("gitdir: {}\n", outside.display()),
        )
        .unwrap();
        assert!(
            resolve_git_info_exclude(&malicious_repo).is_none(),
            "arbitrary gitdir outside project must be rejected"
        );

        // 2. Fake worktree dir with malicious `commondir` escaping to non-git directory
        let fake_wt = base.join("fake_wt");
        let fake_gitdir = base.join("fake_gitdir");
        fs::create_dir_all(&fake_wt).unwrap();
        fs::create_dir_all(&fake_gitdir).unwrap();
        fs::write(fake_wt.join(".git"), format!("gitdir: {}\n", fake_gitdir.display())).unwrap();
        fs::write(fake_gitdir.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        fs::write(
            fake_gitdir.join("gitdir"),
            format!("{}\n", fake_wt.join(".git").display()),
        )
        .unwrap();
        fs::write(fake_gitdir.join("commondir"), "../outside_victim\n").unwrap();
        assert!(
            resolve_git_info_exclude(&fake_wt).is_none(),
            "commondir pointing to non-git directory must be rejected"
        );

        // 3. Genuine linked worktree (with back-pointer + HEAD + objects/ in commondir) is accepted
        let main_git = base.join("main_repo/.git");
        let real_wt_gitdir = main_git.join("worktrees/wt1");
        let real_wt = base.join("real_wt");
        fs::create_dir_all(main_git.join("objects")).unwrap();
        fs::create_dir_all(main_git.join("info")).unwrap();
        fs::create_dir_all(&real_wt_gitdir).unwrap();
        fs::create_dir_all(&real_wt).unwrap();
        fs::write(main_git.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        fs::write(real_wt_gitdir.join("HEAD"), "ref: refs/heads/feat\n").unwrap();
        fs::write(
            real_wt_gitdir.join("gitdir"),
            format!("{}\n", real_wt.join(".git").display()),
        )
        .unwrap();
        fs::write(real_wt_gitdir.join("commondir"), "../..\n").unwrap();
        fs::write(
            real_wt.join(".git"),
            format!("gitdir: {}\n", real_wt_gitdir.display()),
        )
        .unwrap();
        let resolved = resolve_git_info_exclude(&real_wt)
            .expect("genuine linked worktree must resolve to commondir info/exclude");
        assert_eq!(
            resolved,
            fs::canonicalize(&main_git).unwrap().join("info").join("exclude")
        );

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn safe_target_path_rejects_dangling_symlink_escape() {
        let base = std::env::temp_dir().join(format!("ambervein_symlink_sec_{}", Uuid::new_v4()));
        let repo = base.join("repo");
        fs::create_dir_all(&repo).unwrap();
        let outside_missing = base.join("should_not_be_created.txt");
        let link_path = repo.join("CLAUDE.md");

        #[cfg(unix)]
        let symlink_res = std::os::unix::fs::symlink(&outside_missing, &link_path);
        #[cfg(windows)]
        let symlink_res = std::os::windows::fs::symlink_file(&outside_missing, &link_path);

        if symlink_res.is_ok() {
            let err = safe_target_path(&repo, "CLAUDE.md")
                .expect_err("dangling symlink target must be rejected");
            assert!(
                err.contains("symlink"),
                "expected symlink rejection message, got: {}",
                err
            );
            assert!(!outside_missing.exists());
        }

        // On Windows, also verify NTFS directory junction escape (works without admin privilege)
        #[cfg(windows)]
        {
            let outside_dir = base.join("outside_junction_target");
            fs::create_dir_all(&outside_dir).unwrap();
            let junction_dir = repo.join(".cursor");
            let status = std::process::Command::new("cmd")
                .args([
                    "/C",
                    "mklink",
                    "/J",
                    &junction_dir.to_string_lossy(),
                    &outside_dir.to_string_lossy(),
                ])
                .status();
            if status.is_ok_and(|s| s.success()) {
                // Remove target so junction becomes dangling too!
                let _ = fs::remove_dir(&outside_dir);
                let err = safe_target_path(&repo, ".cursor/rules/ambervein.mdc")
                    .expect_err("dangling NTFS junction parent must be rejected");
                assert!(err.contains("symlink"), "got: {}", err);
                let _ = fs::remove_dir(&junction_dir);
            }
        }

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn resolve_git_info_exclude_rejects_commondir_escape_to_external_repo() {
        let base = std::env::temp_dir().join(format!("ambervein_commondir_sec_{}", Uuid::new_v4()));
        let victim = base.join("victim_repo");
        let victim_git = victim.join(".git");
        fs::create_dir_all(victim_git.join("objects")).unwrap();
        fs::create_dir_all(victim_git.join("info")).unwrap();
        fs::write(victim_git.join("HEAD"), "ref: refs/heads/main\n").unwrap();

        let attacker = base.join("attacker_repo");
        let fake_gitdir = attacker.join("fake_gitdir");
        fs::create_dir_all(&fake_gitdir).unwrap();
        // Attacker points `.git` to an in-repo directory, then uses `commondir` to point at victim's real `.git`
        fs::write(attacker.join(".git"), "gitdir: ./fake_gitdir\n").unwrap();
        fs::write(
            fake_gitdir.join("commondir"),
            format!("{}\n", victim_git.to_string_lossy()),
        )
        .unwrap();

        assert!(
            resolve_git_info_exclude(&attacker).is_none(),
            "in-repo fake gitdir must not escape to an unrelated external repo via commondir"
        );

        // Genuine linked worktree layout: `<victim_git>/worktrees/wt1` has `gitdir` back-pointer
        // and `commondir` pointing to `../..` (`victim_git`, an ancestor of `worktrees/wt1`)
        let wt_root = base.join("linked_wt");
        fs::create_dir_all(&wt_root).unwrap();
        let wt_gitdir = victim_git.join("worktrees").join("wt1");
        fs::create_dir_all(&wt_gitdir).unwrap();
        fs::write(
            wt_root.join(".git"),
            format!("gitdir: {}\n", wt_gitdir.to_string_lossy()),
        )
        .unwrap();
        fs::write(
            wt_gitdir.join("gitdir"),
            format!("{}\n", wt_root.join(".git").to_string_lossy()),
        )
        .unwrap();
        fs::write(wt_gitdir.join("commondir"), "../..\n").unwrap();

        let resolved = resolve_git_info_exclude(&wt_root)
            .expect("genuine linked worktree commondir must still resolve");
        assert_eq!(
            resolved,
            fs::canonicalize(&victim_git).unwrap().join("info").join("exclude")
        );

        let _ = fs::remove_dir_all(&base);
    }
}
