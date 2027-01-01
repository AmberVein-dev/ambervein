//! OS-isolated cache storage (`runtime_cache_dir()`), lightweight zero-ledger metadata mirror,
//! cross-process MCP seed stamp (`<512B`, TTL 120s), and single-track sliding refractory `seen`
//! protocol with Pre-Store short-circuiting.
//!
//! Strict physical isolation invariant:
//! - NEVER writes to `<store_dir>`, `<repo>/data/`, or `.ambervein/`.
//! - Immutable `hist-<common_fp12>-<head_oid>.json`: 0 locks, 0 `current.ptr`, atomic rename,
//!   keeps 3 most recent `head_oid`s per repository.
//! - Short-lock `wt-<wt_fp12>.json`: lock-free scan + `.tmp` write (no `fsync`), `20ms`
//!   exclusive lock for rename, `5ms` shared lock on read with fail-open timeout.

use super::{
    HIST_CACHE_KEEP_RECENT, MAX_READ_SLICES_PER_SESSION, MCP_SEED_STAMP_TTL_SECS,
    NEURAL_CACHE_FORMAT_VERSION, NeuralHistCache, NeuralWtCache, REFRACTORY_DEFAULT_DELTA_SEQ,
    REFRACTORY_DEFAULT_TTL_SECS, REFRACTORY_DELTA_SEQ, REFRACTORY_TTL_SECS, SliceToolMode,
};
use crate::git_ops::{probe_git_dirs, read_git_head_fast};
use crate::guardrails_compiler::stable_fingerprint_hex;
use crate::models::{ArchGuardrail, CausalVein, NodeLink, Project};
use crate::runtime_paths::{runtime_cache_dir, runtime_state_dir};
use crate::scanner::strip_windows_verbatim_prefix;
use crate::storage_lock::{companion_lock_path, FileLockGuard};
use crate::store::StoreError;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime};

const WT_WRITE_LOCK_TIMEOUT: Duration = Duration::from_millis(20);
const WT_READ_LOCK_TIMEOUT: Duration = Duration::from_millis(5);
const SLIM_READ_LOCK_TIMEOUT: Duration = Duration::from_millis(5);
const SLIM_WRITE_LOCK_TIMEOUT: Duration = Duration::from_millis(20);
const SEEN_LOCK_TIMEOUT: Duration = Duration::from_millis(15);
const REBUILD_STAMP_LOCK_TIMEOUT: Duration = Duration::from_millis(5);
const MAX_MCP_SEED_STAMP_BYTES: usize = 512;
/// Rolling window for `r:emit:` cap on unnamed `"default"` sessions so Read Hook never locks forever.
const DEFAULT_READ_CAP_WINDOW_SECS: u64 = 1_800;
/// Default cross-surface cooldown between background neural cache rebuilds (prevents rebuild storms).
pub const NEURAL_REBUILD_COOLDOWN_SECS: u64 = 20;
/// Desktop / server watcher debounce interval after Git HEAD or worktree changes.
pub const NEURAL_WATCHER_DEBOUNCE_SECS: u64 = 5;

static TMP_SEQ_COUNTER: AtomicU64 = AtomicU64::new(1);
static IN_FLIGHT_NEURAL_REBUILDS: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();

fn canonical_fp12(path: &Path) -> String {
    let canon = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let cleaned = strip_windows_verbatim_prefix(&canon.to_string_lossy());
    #[cfg(any(windows, target_os = "macos"))]
    let normalized = cleaned.replace('\\', "/").to_lowercase();
    #[cfg(not(any(windows, target_os = "macos")))]
    let normalized = cleaned.replace('\\', "/");
    stable_fingerprint_hex(&normalized)[..12].to_string()
}

pub fn project_fp12(project_id_or_root: &str) -> String {
    stable_fingerprint_hex(project_id_or_root)[..12].to_string()
}

fn store_fp12(store_path: &Path) -> String {
    let abs = crate::mcp_runtime::absolutize_store_path(store_path);
    canonical_fp12(&abs)
}

fn neural_cache_dir() -> PathBuf {
    runtime_cache_dir().join("neural")
}

/// Immutable Git-history cache path: `<cache_dir>/neural/hist-<common_fp12>-<head_oid>.json`.
/// Supports both 40-hex SHA-1 and 64-hex SHA-256 Git OIDs.
pub fn hist_cache_path(common_dir: &Path, head_oid: &str) -> PathBuf {
    let fp = canonical_fp12(common_dir);
    let safe_oid: String = head_oid
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .take(64)
        .collect::<String>()
        .to_ascii_lowercase();
    neural_cache_dir().join(format!("hist-{}-{}.json", fp, safe_oid))
}

/// Worktree-local static cache path: `<cache_dir>/neural/wt-<wt_fp12>.json`.
pub fn wt_cache_path(root: &Path) -> PathBuf {
    let fp = canonical_fp12(root);
    neural_cache_dir().join(format!("wt-{}.json", fp))
}

fn unique_tmp_path(target: &Path) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = TMP_SEQ_COUNTER.fetch_add(1, Ordering::Relaxed);
    let file_name = target
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("cache");
    target.with_file_name(format!(
        ".{}.tmp.{}.{}.{}",
        file_name,
        std::process::id(),
        nanos,
        seq
    ))
}

/// Non-destructive atomic replace under an exclusive lock: retries transient Windows sharing
/// contention briefly (`1ms/2ms/4ms`) and NEVER deletes an intact `target` before rename succeeds.
fn atomic_replace_under_lock(tmp_path: &Path, target: &Path) -> std::io::Result<()> {
    const BACKOFF_MS: [u64; 3] = [1, 2, 4];
    let mut last_err = None;
    for (idx, &delay_ms) in BACKOFF_MS.iter().enumerate() {
        match fs::rename(tmp_path, target) {
            Ok(()) => return Ok(()),
            Err(e) => {
                last_err = Some(e);
                if idx + 1 < BACKOFF_MS.len() {
                    std::thread::sleep(Duration::from_millis(delay_ms));
                }
            }
        }
    }
    let _ = fs::remove_file(tmp_path);
    Err(last_err.unwrap_or_else(|| std::io::Error::other("rename failed")))
}

// ── 1. Immutable Git-history layer (`hist-<common_fp12>-<head_oid>.json`, 0 locks) ──

/// Result of reading the immutable Git-history cache with SWR fallback.
#[derive(Debug, Clone)]
pub struct HistCacheRead {
    pub cache: NeuralHistCache,
    /// `false` on exact current HEAD match; `true` when fell back to the latest valid cached snapshot (SWR).
    pub stale_head: bool,
}

fn read_valid_hist_file(path: &Path) -> Option<NeuralHistCache> {
    let bytes = fs::read(path).ok()?;
    let cache: NeuralHistCache = serde_json::from_slice(&bytes).ok()?;
    if cache.version != NEURAL_CACHE_FORMAT_VERSION {
        return None;
    }
    Some(cache)
}

/// Read immutable Git-history cache with zero-lock, zero-Git-subprocess SWR fallback (`<0.3ms`):
/// 1. Fast path: exact `hist-<common_fp12>-<head_oid>.json` -> `stale_head = false`;
/// 2. SWR fallback: scan same-repo `hist-<common_fp12>-*.json` (bounded to ~3 files by
///    `HIST_CACHE_KEEP_RECENT`), pick newest `mtime` with valid `NEURAL_CACHE_FORMAT_VERSION`
///    -> `stale_head = true`.
pub fn read_hist_cache_with_swr_for_root(root: &Path) -> Option<HistCacheRead> {
    let head = read_git_head_fast(root)?;
    if let Some(ref oid) = head.head_oid {
        let exact_path = hist_cache_path(&head.common_dir, oid);
        if let Some(cache) = read_valid_hist_file(&exact_path) {
            return Some(HistCacheRead {
                cache,
                stale_head: false,
            });
        }
    }

    let dir = neural_cache_dir();
    let prefix = format!("hist-{}-", canonical_fp12(&head.common_dir));
    let entries = fs::read_dir(&dir).ok()?;
    let mut candidates: Vec<(PathBuf, SystemTime)> = entries
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let name = p.file_name()?.to_str()?;
            if !name.starts_with(&prefix) || !name.ends_with(".json") {
                return None;
            }
            let mtime = e
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .unwrap_or(SystemTime::UNIX_EPOCH);
            Some((p, mtime))
        })
        .collect();
    if candidates.is_empty() {
        return None;
    }
    candidates.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    for (path, _) in candidates {
        if let Some(cache) = read_valid_hist_file(&path) {
            return Some(HistCacheRead {
                cache,
                stale_head: true,
            });
        }
    }
    None
}

/// Read immutable Git-history cache for the repository (with SWR fallback, zero locks, zero git subprocess).
pub fn read_hist_cache_for_root(root: &Path) -> Option<NeuralHistCache> {
    read_hist_cache_with_swr_for_root(root).map(|r| r.cache)
}

/// Write immutable Git-history cache atomically via `.tmp` + rename (0 locks, no `fsync`),
/// pruning older snapshots beyond the 3 most recent `head_oid`s for the same repo.
/// Returns `Ok` on concurrent race ONLY when `target` actually exists on disk; propagates real I/O errors.
pub fn write_hist_cache(common_dir: &Path, cache: &NeuralHistCache) -> Result<PathBuf, StoreError> {
    let target = hist_cache_path(common_dir, &cache.head_oid);
    if target.is_file() {
        return Ok(target);
    }
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|e| {
            StoreError::RuleViolation(format!("Failed to create neural cache dir: {}", e))
        })?;
    }
    let payload = serde_json::to_vec(cache).map_err(|e| {
        StoreError::RuleViolation(format!("Failed to serialize neural hist cache: {}", e))
    })?;
    let tmp = unique_tmp_path(&target);
    fs::write(&tmp, &payload).map_err(|e| {
        StoreError::RuleViolation(format!("Failed to write neural hist tmp cache: {}", e))
    })?;
    if let Err(err) = fs::rename(&tmp, &target) {
        let _ = fs::remove_file(&tmp);
        if !target.is_file() {
            return Err(StoreError::RuleViolation(format!(
                "Failed to finalize neural hist cache {}: {}",
                target.display(),
                err
            )));
        }
    }
    prune_old_hist_caches(common_dir, &target);
    Ok(target)
}

fn prune_old_hist_caches(common_dir: &Path, keep_target: &Path) {
    let dir = neural_cache_dir();
    let prefix = format!("hist-{}-", canonical_fp12(common_dir));
    let Ok(entries) = fs::read_dir(&dir) else {
        return;
    };
    let mut matching: Vec<(PathBuf, SystemTime)> = entries
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let name = p.file_name()?.to_str()?;
            if !name.starts_with(&prefix) || !name.ends_with(".json") {
                return None;
            }
            let mtime = e
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .unwrap_or(SystemTime::UNIX_EPOCH);
            Some((p, mtime))
        })
        .collect();
    if matching.len() <= HIST_CACHE_KEEP_RECENT {
        return;
    }
    matching.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    for (idx, (path, _)) in matching.into_iter().enumerate() {
        if idx >= HIST_CACHE_KEEP_RECENT && path != keep_target {
            let _ = fs::remove_file(path);
        }
    }
}

// ── 2. Short-lock Worktree static layer (`wt-<wt_fp12>.json`, 20ms write / 5ms read) ──

/// Read worktree static cache under a `5ms` shared short lock (fail-open returns `None` on timeout).
/// Hook hot path NEVER triggers a rescan.
pub fn read_wt_cache_for_root(root: &Path) -> Option<NeuralWtCache> {
    let path = wt_cache_path(root);
    if !path.is_file() {
        return None;
    }
    let lock_path = companion_lock_path(&path);
    let _guard = FileLockGuard::lock_shared_with_timeout(&lock_path, WT_READ_LOCK_TIMEOUT).ok()?;
    let bytes = fs::read(&path).ok()?;
    let cache: NeuralWtCache = serde_json::from_slice(&bytes).ok()?;
    if cache.version != NEURAL_CACHE_FORMAT_VERSION {
        return None;
    }
    Some(cache)
}

/// Write worktree static cache: serializes & writes `.tmp` OUTSIDE any lock (no `fsync`),
/// then holds a `20ms` exclusive lock solely for the atomic rename.
pub fn write_wt_cache(root: &Path, cache: &NeuralWtCache) -> Result<PathBuf, StoreError> {
    let target = wt_cache_path(root);
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|e| {
            StoreError::RuleViolation(format!("Failed to create neural cache dir: {}", e))
        })?;
    }
    let payload = serde_json::to_vec(cache).map_err(|e| {
        StoreError::RuleViolation(format!("Failed to serialize neural wt cache: {}", e))
    })?;
    let tmp = unique_tmp_path(&target);
    fs::write(&tmp, &payload).map_err(|e| {
        StoreError::RuleViolation(format!("Failed to write neural wt tmp cache: {}", e))
    })?;

    let lock_path = companion_lock_path(&target);
    match FileLockGuard::lock_exclusive_with_timeout(&lock_path, WT_WRITE_LOCK_TIMEOUT) {
        Ok(_guard) => {
            if let Err(e) = atomic_replace_under_lock(&tmp, &target) {
                return Err(StoreError::RuleViolation(format!(
                    "Failed to replace neural wt cache: {}",
                    e
                )));
            }
            Ok(target)
        }
        Err(_) => {
            let _ = fs::remove_file(&tmp);
            Err(StoreError::RuleViolation(
                "Timed out acquiring 20ms exclusive lock for neural wt cache".to_string(),
            ))
        }
    }
}

// ── 3. Zero-ledger Hook fast metadata mirror (`slim_meta.json` + `project_roots.idx`) ──

/// Minimal surface truth needed by `<15ms` Hook projection without deserializing `ambervein_store.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SlimProjectMeta {
    pub project_id: String,
    pub project_name: String,
    pub root_path: String,
    #[serde(default)]
    pub arch_guardrails: Vec<ArchGuardrail>,
    #[serde(default)]
    pub causal_veins: Vec<CausalVein>,
    #[serde(default)]
    pub node_links: Vec<NodeLink>,
}

impl SlimProjectMeta {
    pub fn from_project(p: &Project) -> Self {
        Self {
            project_id: p.id.clone(),
            project_name: p.name.clone(),
            root_path: p.root_path.clone(),
            arch_guardrails: p.arch_guardrails.clone(),
            causal_veins: p.causal_veins.clone(),
            node_links: p.node_links.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct ProjectRootsIndex {
    /// Maps `<store_fp12>::<lowercase id|name>` -> `(project_id, project_name, root_path, git_sync_enabled)`.
    #[serde(default)]
    entries: BTreeMap<String, ProjectRootIndexEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ProjectRootIndexEntry {
    project_id: String,
    project_name: String,
    root_path: String,
    git_sync_enabled: bool,
}

fn project_roots_idx_path() -> PathBuf {
    runtime_state_dir().join("project_roots.idx")
}

/// Strictly store-scoped `slim_meta.json` path so two stores sharing a `project_id` never clobber each other.
fn slim_meta_path(store_path: &Path, project_id: &str) -> PathBuf {
    runtime_cache_dir()
        .join("hooks")
        .join(format!(
            "{}-{}",
            store_fp12(store_path),
            project_fp12(project_id)
        ))
        .join("slim_meta.json")
}

fn roots_idx_key(store_path: &Path, project_id_or_name: &str) -> String {
    format!(
        "{}::{}",
        store_fp12(store_path),
        project_id_or_name.trim().to_ascii_lowercase()
    )
}

fn read_project_roots_idx_locked() -> Option<(ProjectRootsIndex, Option<SystemTime>)> {
    let idx_path = project_roots_idx_path();
    if !idx_path.is_file() {
        return None;
    }
    let lock_path = companion_lock_path(&idx_path);
    let _guard =
        FileLockGuard::lock_shared_with_timeout(&lock_path, SLIM_READ_LOCK_TIMEOUT).ok()?;
    let mtime = fs::metadata(&idx_path).ok().and_then(|m| m.modified().ok());
    let bytes = fs::read(&idx_path).ok()?;
    let idx: ProjectRootsIndex = serde_json::from_slice(&bytes).ok()?;
    Some((idx, mtime))
}

fn is_mirror_stale_against_store(mirror_mtime: Option<SystemTime>, store_path: &Path) -> bool {
    let Ok(store_meta) = fs::metadata(store_path) else {
        return false;
    };
    let Ok(store_mtime) = store_meta.modified() else {
        return false;
    };
    match mirror_mtime {
        Some(m) => store_mtime > m,
        None => true,
    }
}

/// Update lightweight OS-isolated `project_roots.idx` (`<1KB`, scoped by `store_path`) and
/// `slim_meta.json` (`<30KB`, scoped by `store_path + project_id`) so future Hook invocations
/// skip deserializing `ambervein_store.json` while always staying fresh.
pub fn refresh_hook_fast_mirrors(store_path: &Path, project: &Project) {
    // 1. Update `runtime_state_dir()/project_roots.idx`
    let idx_path = project_roots_idx_path();
    if let Some(parent) = idx_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let idx_lock = companion_lock_path(&idx_path);
    if let Ok(_guard) = FileLockGuard::lock_exclusive_with_timeout(&idx_lock, SLIM_WRITE_LOCK_TIMEOUT)
    {
        let mut idx: ProjectRootsIndex = fs::read(&idx_path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let entry = ProjectRootIndexEntry {
            project_id: project.id.clone(),
            project_name: project.name.clone(),
            root_path: project.root_path.clone(),
            git_sync_enabled: project.git_sync_enabled,
        };
        idx.entries
            .insert(roots_idx_key(store_path, &project.id), entry.clone());
        idx.entries
            .insert(roots_idx_key(store_path, &project.name), entry);
        if let Ok(bytes) = serde_json::to_vec(&idx) {
            let tmp = unique_tmp_path(&idx_path);
            if fs::write(&tmp, &bytes).is_ok() {
                let _ = atomic_replace_under_lock(&tmp, &idx_path);
            }
        }
    }

    // 2. Write store-scoped `slim_meta.json` mirror (essential for non-git-sync repos)
    let slim_path = slim_meta_path(store_path, &project.id);
    if let Some(parent) = slim_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let slim = SlimProjectMeta::from_project(project);
    if let Ok(bytes) = serde_json::to_vec(&slim) {
        let tmp = unique_tmp_path(&slim_path);
        if fs::write(&tmp, &bytes).is_ok() {
            let lock_path = companion_lock_path(&slim_path);
            if let Ok(_guard) =
                FileLockGuard::lock_exclusive_with_timeout(&lock_path, SLIM_WRITE_LOCK_TIMEOUT)
            {
                let _ = atomic_replace_under_lock(&tmp, &slim_path);
            } else {
                let _ = fs::remove_file(&tmp);
            }
        }
    }
}

/// Fast lock-free direct loader of `.ambervein/{project,guardrails,veins,canvas}.json`
/// (~26-35 KB total, 0 locks, never touches `ambervein_store.json`).
pub fn load_slim_meta_from_ambervein_dir(root: &Path) -> Option<SlimProjectMeta> {
    let dir = root.join(".ambervein");
    let proj_file = dir.join("project.json");
    if !proj_file.is_file() {
        return None;
    }
    #[derive(Deserialize)]
    struct MinProj {
        id: String,
        name: String,
    }
    #[derive(Deserialize, Default)]
    struct MinGuardrailsBundle {
        #[serde(default)]
        guardrails: Vec<ArchGuardrail>,
    }
    #[derive(Deserialize, Default)]
    struct MinCanvas {
        #[serde(default)]
        node_links: Vec<NodeLink>,
    }

    let proj_bytes = fs::read(&proj_file).ok()?;
    let min_proj: MinProj = serde_json::from_slice(&proj_bytes).ok()?;

    let arch_guardrails = fs::read(dir.join("guardrails.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<MinGuardrailsBundle>(&b).ok())
        .map(|g| g.guardrails)
        .unwrap_or_default();

    let causal_veins = fs::read(dir.join("veins.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<Vec<CausalVein>>(&b).ok())
        .unwrap_or_default();

    let canvas = fs::read(dir.join("canvas.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<MinCanvas>(&b).ok())
        .unwrap_or_default();

    Some(SlimProjectMeta {
        project_id: min_proj.id,
        project_name: min_proj.name,
        root_path: root.to_string_lossy().to_string(),
        arch_guardrails,
        causal_veins,
        node_links: canvas.node_links,
    })
}

/// Probe upwards from `target_path` (when absolute) for an ancestor containing `.ambervein/project.json`
/// whose project id or name matches `expected_project` (when provided).
fn probe_ambervein_root_from_target(
    target_path: &str,
    expected_project: Option<&str>,
) -> Option<PathBuf> {
    #[derive(Deserialize)]
    struct MinProjId {
        id: String,
        name: String,
    }
    let p = Path::new(target_path);
    if !p.is_absolute() {
        return None;
    }
    let start = if p.is_dir() { p } else { p.parent()? };
    for anc in start.ancestors().take(12) {
        let proj_file = anc.join(".ambervein").join("project.json");
        if proj_file.is_file() {
            if let Some(needle) = expected_project {
                let bytes = fs::read(&proj_file).ok()?;
                let meta: MinProjId = serde_json::from_slice(&bytes).ok()?;
                if meta.id.eq_ignore_ascii_case(needle) || meta.name.eq_ignore_ascii_case(needle) {
                    return Some(anc.to_path_buf());
                }
                continue;
            }
            return Some(anc.to_path_buf());
        }
    }
    None
}

/// Ultra-fast `<0.05ms` Pre-Store root path lookup from `project_roots.idx` (scoped by `store_path`,
/// read under `5ms` shared lock) or project-matched upward `.ambervein/` probe — never opens `ambervein_store.json`.
pub fn fast_resolve_root_for_hook(
    store_path: &Path,
    project_id_or_name: &str,
    target_path: &str,
) -> Option<PathBuf> {
    let needle = project_id_or_name.trim();
    if let Some((idx, _)) = read_project_roots_idx_locked() {
        let key = roots_idx_key(store_path, needle);
        if let Some(entry) = idx.entries.get(&key) {
            return Some(PathBuf::from(&entry.root_path));
        }
    }
    probe_ambervein_root_from_target(target_path, Some(needle))
}

/// Normalize a raw target path (absolute or relative) against `root` without spawning git
/// or calling `fs::canonicalize` when simple prefix stripping succeeds (sub-microsecond).
pub fn normalize_target_path_fast(root: &Path, raw_path: &str) -> String {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let p = Path::new(trimmed);
    if !p.is_absolute() {
        return crate::scanner::normalize_rel(trimmed);
    }
    if let Ok(rel) = p.strip_prefix(root) {
        return crate::scanner::normalize_rel(&rel.to_string_lossy());
    }
    #[cfg(any(windows, target_os = "macos"))]
    {
        let norm_p = strip_windows_verbatim_prefix(trimmed).replace('\\', "/");
        let norm_root = strip_windows_verbatim_prefix(&root.to_string_lossy())
            .replace('\\', "/")
            .trim_end_matches('/')
            .to_string();
        let prefix = format!("{}/", norm_root);
        if norm_p.len() > prefix.len()
            && norm_p
                .get(..prefix.len())
                .is_some_and(|h| h.eq_ignore_ascii_case(&prefix))
        {
            return crate::scanner::normalize_rel(&norm_p[prefix.len()..]);
        }
    }
    if let (Ok(cp), Ok(cr)) = (fs::canonicalize(p), fs::canonicalize(root)) {
        if let Ok(rel) = cp.strip_prefix(&cr) {
            return crate::scanner::normalize_rel(&rel.to_string_lossy());
        }
    }
    String::new()
}

/// Ultra-fast `<1ms` Hook metadata resolver:
/// 1. Project-matched upward `.ambervein/` probe from absolute `target_path`;
/// 2. Lookup `runtime_state_dir()/project_roots.idx` (5ms shared lock) -> `.ambervein/` or
///    `mtime`-verified store-scoped `slim_meta.json`;
/// 3. Fallback to lock-free `ProjectStore::open_readonly_for_project` (and refreshes fast mirrors).
pub fn resolve_slim_project_meta_for_hook(
    store_path: &Path,
    project_id_or_name: &str,
    target_path: &str,
) -> Option<SlimProjectMeta> {
    let needle = project_id_or_name.trim();

    // Fast path 1: upward `.ambervein/` probe from absolute `target_path`
    if let Some(root) = probe_ambervein_root_from_target(target_path, Some(needle)) {
        if let Some(slim) = load_slim_meta_from_ambervein_dir(&root) {
            return Some(slim);
        }
    }

    // Fast path 2: `project_roots.idx` (scoped by `store_path`, 5ms shared lock) -> `.ambervein/` or `slim_meta.json`
    if let Some((idx, idx_mtime)) = read_project_roots_idx_locked() {
        let scoped_key = roots_idx_key(store_path, needle);
        if let Some(entry) = idx.entries.get(&scoped_key) {
            let root = Path::new(&entry.root_path);
            // Always prefer live `.ambervein/` when present on disk (even if `git_sync_enabled` was toggled on recently)
            if entry.git_sync_enabled || root.join(".ambervein").join("project.json").is_file() {
                if let Some(slim) = load_slim_meta_from_ambervein_dir(root) {
                    return Some(slim);
                }
            }
            if !is_mirror_stale_against_store(idx_mtime, store_path) {
                let slim_p = slim_meta_path(store_path, &entry.project_id);
                if slim_p.is_file() {
                    let lock_p = companion_lock_path(&slim_p);
                    if let Ok(_g) =
                        FileLockGuard::lock_shared_with_timeout(&lock_p, SLIM_READ_LOCK_TIMEOUT)
                    {
                        let slim_mtime =
                            fs::metadata(&slim_p).ok().and_then(|m| m.modified().ok());
                        if !is_mirror_stale_against_store(slim_mtime, store_path) {
                            if let Ok(sb) = fs::read(&slim_p) {
                                if let Ok(slim) = serde_json::from_slice::<SlimProjectMeta>(&sb) {
                                    return Some(slim);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // Fallback: lock-free read of store, then refresh fast mirrors for subsequent hooks
    let proj = crate::store::ProjectStore::open_readonly_for_project(store_path, project_id_or_name)
        .ok()?;
    refresh_hook_fast_mirrors(store_path, &proj);
    Some(SlimProjectMeta::from_project(&proj))
}

// ── 4. Cross-process MCP seed stamp (`mcp-seed-<proj_fp>-<branch_fp>.json`, <512B, TTL 120s) ──

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpSeedStamp {
    #[serde(rename = "t")]
    pub ts_unix: i64,
    #[serde(rename = "p", default)]
    pub todo_paths: Vec<String>,
    #[serde(rename = "v", default)]
    pub vein_ids: Vec<String>,
}

fn branch_fp12_for_root(root: &Path, branch_override: Option<&str>) -> String {
    let branch_key = branch_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .or_else(|| read_git_head_fast(root).and_then(|h| h.branch))
        .unwrap_or_else(|| format!("nogit:{}", canonical_fp12(root)));
    stable_fingerprint_hex(&branch_key)[..12].to_string()
}

pub fn mcp_seed_stamp_path(
    root: &Path,
    project_id: &str,
    branch_override: Option<&str>,
) -> PathBuf {
    let proj_fp = project_fp12(project_id);
    let br_fp = branch_fp12_for_root(root, branch_override);
    runtime_cache_dir()
        .join("seeds")
        .join(format!("mcp-seed-{}-{}.json", proj_fp, br_fp))
}

/// Atomically write `<512B` cross-process MCP seed stamp (`get_todo`/`claim`) to suppress
/// duplicate `VEIN` + `SYNAPSE` injection on immediate Hook invocations (always lets `LAW`/`PAIN` pass).
pub fn write_mcp_seed_stamp(
    root: &Path,
    project_id: &str,
    branch_override: Option<&str>,
    todo_paths: Vec<String>,
    vein_ids: Vec<String>,
) -> Option<PathBuf> {
    let target = mcp_seed_stamp_path(root, project_id, branch_override);
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).ok()?;
    }
    let mut stamp = McpSeedStamp {
        ts_unix: Utc::now().timestamp(),
        todo_paths,
        vein_ids,
    };
    let mut bytes = serde_json::to_vec(&stamp).ok()?;
    while bytes.len() >= MAX_MCP_SEED_STAMP_BYTES {
        if stamp.todo_paths.len() > 1 {
            stamp.todo_paths.pop();
        } else if !stamp.vein_ids.is_empty() {
            stamp.vein_ids.pop();
        } else {
            break;
        }
        bytes = serde_json::to_vec(&stamp).ok()?;
    }
    if bytes.len() >= MAX_MCP_SEED_STAMP_BYTES {
        return None;
    }
    let tmp = unique_tmp_path(&target);
    fs::write(&tmp, &bytes).ok()?;
    let lock_path = companion_lock_path(&target);
    if let Ok(_g) = FileLockGuard::lock_exclusive_with_timeout(&lock_path, SLIM_WRITE_LOCK_TIMEOUT)
    {
        atomic_replace_under_lock(&tmp, &target).ok()?;
        Some(target)
    } else {
        let _ = fs::remove_file(&tmp);
        None
    }
}

/// Read an active (TTL <= 120s) MCP seed stamp for the current branch (`<0.1ms`, 0 git subprocesses,
/// guarded by `5ms` shared lock with fail-open timeout).
pub fn read_valid_mcp_seed_stamp(
    root: &Path,
    project_id: &str,
    now_unix: i64,
) -> Option<McpSeedStamp> {
    let path = mcp_seed_stamp_path(root, project_id, None);
    if !path.is_file() {
        return None;
    }
    let lock_path = companion_lock_path(&path);
    let _guard = FileLockGuard::lock_shared_with_timeout(&lock_path, SLIM_READ_LOCK_TIMEOUT).ok()?;
    let bytes = fs::read(&path).ok()?;
    if bytes.len() > MAX_MCP_SEED_STAMP_BYTES {
        return None;
    }
    let stamp: McpSeedStamp = serde_json::from_slice(&bytes).ok()?;
    if stamp.ts_unix > now_unix + 5 {
        return None;
    }
    let age = now_unix.saturating_sub(stamp.ts_unix).max(0) as u64;
    if age > MCP_SEED_STAMP_TTL_SECS {
        return None;
    }
    Some(stamp)
}

// ── 5. Single-track sliding refractory & Pre-Store namespaced `seen` protocol ───────

#[derive(Debug, Clone, Default)]
pub struct SeenState {
    pub total_seq: u32,
    pub read_emit_count: u8,
    pub last_read_by_path: HashMap<String, (i64, u32)>,
    /// Maps `path_key -> (ts_unix, seq, had_direct_law)` for Edit-mode records.
    pub last_write_by_path: HashMap<String, (i64, u32, bool)>,
    /// Active vein IDs emitted within the refractory window (or legacy un-timestamped entries).
    pub active_veins: HashSet<String>,
    pub needs_leading_newline: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreStoreDecision {
    /// Proceed with full neural slice projection.
    Proceed,
    /// Short-circuit immediately before opening any store or cache (`0 B / 0 tok`).
    ShortCircuit,
    /// Edit-mode direct-anchor `LAW` penetration: allow only the trailing 1-line `[LAW|MUST]`.
    EditDirectLawOnly,
}

pub fn refractory_params(session_id: &str) -> (u64, u32) {
    if session_id == "default" {
        (REFRACTORY_DEFAULT_TTL_SECS, REFRACTORY_DEFAULT_DELTA_SEQ)
    } else {
        (REFRACTORY_TTL_SECS, REFRACTORY_DELTA_SEQ)
    }
}

fn within_refractory(
    ts: i64,
    seq: u32,
    now_unix: i64,
    total_seq: u32,
    ttl_secs: u64,
    delta_seq: u32,
) -> bool {
    if ts == 0 {
        // Legacy un-timestamped entry stays active for session backwards compatibility
        return true;
    }
    let elapsed = now_unix.saturating_sub(ts).max(0) as u64;
    let seq_diff = total_seq.saturating_sub(seq);
    elapsed < ttl_secs && seq_diff < delta_seq
}

/// Parse an append-only namespaced `.seen` file (`@<ts> <record>` + legacy bare lines).
pub fn load_seen_state(seen_path: &Path, session_id: &str, now_unix: i64) -> SeenState {
    let mut state = SeenState::default();
    let Ok(raw) = fs::read_to_string(seen_path) else {
        return state;
    };
    state.needs_leading_newline = !raw.is_empty() && !raw.ends_with('\n');
    let (ttl_secs, delta_seq) = refractory_params(session_id);
    let is_default_sid = session_id == "default";

    let mut parsed_lines: Vec<(i64, u32, &str)> = Vec::new();
    let mut seq_counter: u32 = 0;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let (ts, rec) = if let Some(rest) = trimmed.strip_prefix('@') {
            if let Some((ts_s, body)) = rest.split_once(' ') {
                (ts_s.parse::<i64>().unwrap_or(0), body.trim())
            } else {
                (0, trimmed)
            }
        } else {
            (0, trimmed)
        };
        if rec.starts_with("f:") || rec.starts_with("vein:") || !rec.contains(':') {
            seq_counter = seq_counter.saturating_add(1);
        }
        parsed_lines.push((ts, seq_counter, rec));
    }
    state.total_seq = seq_counter;

    for (ts, seq, rec) in parsed_lines {
        if let Some(rest) = rec.strip_prefix("f:r:") {
            state
                .last_read_by_path
                .insert(rest.to_string(), (ts, seq));
        } else if let Some(rest) = rec.strip_prefix("f:w:law:") {
            state
                .last_write_by_path
                .insert(rest.to_string(), (ts, seq, true));
        } else if let Some(rest) = rec.strip_prefix("f:w:") {
            state
                .last_write_by_path
                .insert(rest.to_string(), (ts, seq, false));
        } else if rec.starts_with("r:emit:") {
            // For unnamed `default` sessions, expire `r:emit:` beyond rolling window so Read Hook never deadlocks across days.
            let count_it = if is_default_sid && ts > 0 {
                let elapsed = now_unix.saturating_sub(ts).max(0) as u64;
                elapsed < DEFAULT_READ_CAP_WINDOW_SECS
            } else {
                true
            };
            if count_it {
                state.read_emit_count = state.read_emit_count.saturating_add(1);
            }
        } else if let Some(vid) = rec.strip_prefix("v:").or_else(|| rec.strip_prefix("vein:")) {
            if within_refractory(ts, seq, now_unix, state.total_seq, ttl_secs, delta_seq) {
                state.active_veins.insert(vid.to_string());
            }
        } else if rec.starts_with("s:") || rec.starts_with("pulse:") {
            continue;
        } else {
            state.active_veins.insert(rec.to_string());
        }
    }

    state
}

/// Evaluate Pre-Store short-circuiting purely from the session `.seen` log (`<0.2ms`).
/// `Read` never writes `f:w:`, so a subsequent `Edit` on the same file always proceeds.
pub fn evaluate_pre_store_short_circuit(
    state: &SeenState,
    path_key: &str,
    tool_mode: SliceToolMode,
    session_id: &str,
    now_unix: i64,
) -> PreStoreDecision {
    let (ttl_secs, delta_seq) = refractory_params(session_id);
    match tool_mode {
        SliceToolMode::Read => {
            if state.read_emit_count >= MAX_READ_SLICES_PER_SESSION {
                return PreStoreDecision::ShortCircuit;
            }
            if let Some(&(ts, seq)) = state.last_read_by_path.get(path_key) {
                if within_refractory(ts, seq, now_unix, state.total_seq, ttl_secs, delta_seq) {
                    return PreStoreDecision::ShortCircuit;
                }
            }
            if let Some(&(ts, seq, _)) = state.last_write_by_path.get(path_key) {
                if within_refractory(ts, seq, now_unix, state.total_seq, ttl_secs, delta_seq) {
                    return PreStoreDecision::ShortCircuit;
                }
            }
            PreStoreDecision::Proceed
        }
        SliceToolMode::Edit => {
            if let Some(&(ts, seq, had_direct_law)) = state.last_write_by_path.get(path_key) {
                if within_refractory(ts, seq, now_unix, state.total_seq, ttl_secs, delta_seq) {
                    return if had_direct_law {
                        PreStoreDecision::EditDirectLawOnly
                    } else {
                        PreStoreDecision::ShortCircuit
                    };
                }
            }
            PreStoreDecision::Proceed
        }
        SliceToolMode::Auto => {
            if let Some(&(ts, seq, had_direct_law)) = state.last_write_by_path.get(path_key) {
                if within_refractory(ts, seq, now_unix, state.total_seq, ttl_secs, delta_seq) {
                    return if had_direct_law {
                        PreStoreDecision::EditDirectLawOnly
                    } else {
                        PreStoreDecision::ShortCircuit
                    };
                }
            }
            if let Some(&(ts, seq)) = state.last_read_by_path.get(path_key) {
                if within_refractory(ts, seq, now_unix, state.total_seq, ttl_secs, delta_seq) {
                    return PreStoreDecision::ShortCircuit;
                }
            }
            PreStoreDecision::Proceed
        }
    }
}

/// Append emitted hook records under a short `15ms` exclusive lock (fail-open).
/// Performs stale `.seen` directory pruning only on the write path (never on Pre-Store short-circuit reads).
pub fn append_seen_records(
    seen_path: &Path,
    needs_leading_newline: bool,
    now_unix: i64,
    records: &[String],
) {
    if records.is_empty() {
        return;
    }
    if let Some(parent) = seen_path.parent() {
        if !parent.as_os_str().is_empty() {
            let _ = fs::create_dir_all(parent);
            prune_stale_seen_dir(parent);
        }
    }
    let lock_path = companion_lock_path(seen_path);
    let _guard = FileLockGuard::lock_exclusive_with_timeout(&lock_path, SEEN_LOCK_TIMEOUT).ok();
    if let Ok(mut file) = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(seen_path)
    {
        if needs_leading_newline {
            let _ = writeln!(file);
        }
        for rec in records {
            let _ = writeln!(file, "@{} {}", now_unix, rec);
        }
    }
}

/// Build the default OS-isolated hook `.seen` path under `runtime_cache_dir()/seen/`
/// keyed by canonicalized `(store_fp12, lowercase project, wt_fp12, sanitized_sid)` without disk I/O.
pub fn build_neural_seen_path(
    store_path: &Path,
    project: &str,
    worktree_hint: Option<&Path>,
    sanitized_sid: &str,
) -> PathBuf {
    let scope_key = roots_idx_key(store_path, project);
    let proj_fp = &stable_fingerprint_hex(&scope_key)[..12];
    let wt_fp = worktree_hint
        .map(canonical_fp12)
        .unwrap_or_else(|| "defaultwt000".to_string());
    runtime_cache_dir()
        .join("seen")
        .join(format!("v-{}-{}-{}.seen", proj_fp, wt_fp, sanitized_sid))
}

fn prune_stale_seen_dir(seen_dir: &Path) {
    const PRUNE_THRESHOLD_ENTRIES: usize = 128;
    const STALE_AGE_SECS: u64 = 7 * 24 * 3600;
    let Ok(entries) = fs::read_dir(seen_dir) else {
        return;
    };
    let files: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|n| {
                    n.starts_with("v-") && (n.ends_with(".seen") || n.ends_with(".seen.lock"))
                })
        })
        .collect();
    if files.len() <= PRUNE_THRESHOLD_ENTRIES {
        return;
    }
    let now = SystemTime::now();
    for path in files {
        if let Ok(meta) = fs::metadata(&path) {
            if let Ok(modified) = meta.modified() {
                if now
                    .duration_since(modified)
                    .is_ok_and(|age| age.as_secs() > STALE_AGE_SECS)
                {
                    let _ = fs::remove_file(&path);
                }
            }
        }
    }
}

/// Cross-process debounce stamp path under `runtime_cache_dir()/neural/rebuild-<wt_fp12>.stamp`.
/// Strictly isolated from `.ambervein/` and `<store_dir>`.
pub fn neural_rebuild_stamp_path(root: &Path) -> PathBuf {
    neural_cache_dir().join(format!("rebuild-{}.stamp", canonical_fp12(root)))
}

/// Determine whether a repository's neural caches need an asynchronous background rebuild
/// (0 locks, 0 git subprocesses; avoids triggering unnecessary rebuilds on non-Git / unborn repos).
pub fn neural_cache_needs_rebuild(
    root: &Path,
    has_wt: bool,
    hist_read: Option<&HistCacheRead>,
) -> bool {
    if !has_wt {
        return true;
    }
    match hist_read {
        Some(r) => r.stale_head,
        None => read_git_head_fast(root).and_then(|h| h.head_oid).is_some(),
    }
}

/// Atomically check & record a per-repo cross-process debounce stamp under a `5ms` kernel file lock.
/// Returns `true` when the caller wins the rebuild slot; `false` within `cooldown_secs` or on lock contention.
/// Crash-safe: the OS immediately releases the short lock on process exit, and the stamp expires
/// naturally after `cooldown_secs` (never leaves a permanent deadlock).
pub fn try_acquire_neural_rebuild_slot(root: &Path, cooldown_secs: u64) -> bool {
    let now_unix = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    try_acquire_neural_rebuild_slot_at(root, cooldown_secs, now_unix)
}

pub(crate) fn try_acquire_neural_rebuild_slot_at(
    root: &Path,
    cooldown_secs: u64,
    now_unix: u64,
) -> bool {
    let stamp_path = neural_rebuild_stamp_path(root);
    if let Some(parent) = stamp_path.parent() {
        if fs::create_dir_all(parent).is_err() {
            return false;
        }
    }
    let lock_path = companion_lock_path(&stamp_path);
    let Ok(_guard) = FileLockGuard::lock_exclusive_with_timeout(&lock_path, REBUILD_STAMP_LOCK_TIMEOUT)
    else {
        return false;
    };

    if cooldown_secs > 0 {
        if let Ok(raw) = fs::read_to_string(&stamp_path) {
            if let Ok(last_ts) = raw.trim().parse::<u64>() {
                // Guard against backward clock skew (>5s in future treated as expired)
                if last_ts <= now_unix.saturating_add(5)
                    && now_unix.saturating_sub(last_ts) < cooldown_secs
                {
                    return false;
                }
            }
        }
    }

    let _ = fs::write(&stamp_path, now_unix.to_string());
    true
}

struct InFlightRebuildGuard {
    key: String,
}

impl Drop for InFlightRebuildGuard {
    fn drop(&mut self) {
        if let Some(lock) = IN_FLIGHT_NEURAL_REBUILDS.get() {
            if let Ok(mut set) = lock.lock() {
                set.remove(&self.key);
            }
        }
    }
}

/// Spawn a non-blocking single-slot debounced background worker thread to rebuild `wt-*` + `hist-*`
/// caches under `runtime_cache_dir()` without ever touching `ProjectStore` locks.
/// Returns `true` if a rebuild thread was spawned, `false` if already in-flight or within cooldown.
pub fn spawn_debounced_neural_rebuild_thread(
    root: PathBuf,
    ignore_patterns: Vec<String>,
    cooldown_secs: u64,
) -> bool {
    if !root.is_dir() {
        return false;
    }
    let key = canonical_fp12(&root);
    let lock = IN_FLIGHT_NEURAL_REBUILDS.get_or_init(|| Mutex::new(HashSet::new()));
    {
        let Ok(mut set) = lock.lock() else {
            return false;
        };
        if !set.insert(key.clone()) {
            return false;
        }
    }

    if !try_acquire_neural_rebuild_slot(&root, cooldown_secs) {
        if let Ok(mut set) = lock.lock() {
            set.remove(&key);
        }
        return false;
    }

    let guard = InFlightRebuildGuard { key };
    std::thread::Builder::new()
        .name("av-neural-rebuild".to_string())
        .spawn(move || {
            let _guard = guard;
            let _ = build_and_store_neural_caches(&root, &ignore_patterns);
        })
        .is_ok()
}

/// Helper to build both `hist` and `wt` caches for a repository root (used by `neural build` and `--explain`).
pub fn build_and_store_neural_caches(
    root: &Path,
    ignore_patterns: &[String],
) -> Result<(NeuralWtCache, Option<NeuralHistCache>, PathBuf, Option<PathBuf>), StoreError> {
    let wt_cache = super::index::build_repo_file_index(root, ignore_patterns)?;
    let wt_path = write_wt_cache(root, &wt_cache)?;

    let (hist_cache, hist_path) = match super::index::build_git_history_index(root)? {
        Some(hist) => {
            let hp = if let Some(probe) = probe_git_dirs(root) {
                Some(write_hist_cache(&probe.common_dir, &hist)?)
            } else {
                None
            };
            (Some(hist), hp)
        }
        None => (None, None),
    };

    Ok((wt_cache, hist_cache, wt_path, hist_path))
}
