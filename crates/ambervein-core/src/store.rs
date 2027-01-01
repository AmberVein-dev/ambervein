mod canvas;
mod guardrail_inbox;
mod guardrails;
mod projects;
mod reviews;
mod stages;
mod todos;
mod veins;

#[cfg(test)]
mod tests;

pub use guardrail_inbox::guardrail_inbox_path;

pub use todos::{
    evaluate_todo_done_action_required, paths_overlap, validate_and_normalize_pin_target,
    TodoReviewExtensions, MAX_TODO_EVIDENCES, MAX_TODO_REVIEW_PINS, MAX_TODO_VERIFICATION_ITEMS,
};

use crate::git_store::{
    git_store_signature, load_project_from_git_store, load_project_from_git_store_lockfree,
    save_project_to_git_store_checked,
};
use crate::migrations::{migrate_store_if_needed, migrate_store_in_memory};
use crate::models::{ChangeActor, Project, StoreData, CURRENT_SCHEMA_VERSION};
use crate::runtime_paths::AnalysisCache;
use crate::storage_lock::{companion_lock_path, FileLockGuard};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::hash::{Hash, Hasher};
use std::io::{Read, Write};
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};
use std::time::Duration;
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("Project not found: {0}")]
    ProjectNotFound(String),
    #[error("Item not found: {0}")]
    ItemNotFound(String),
    #[error("Operation rejected: {0}")]
    RuleViolation(String),
    #[error("ALREADY_CLAIMED(todo_id={todo_id}, by={claimed_by}): Todo is already claimed")]
    AlreadyClaimed {
        todo_id: String,
        claimed_by: String,
        claimed_at: Option<String>,
    },
    #[error("{code}: {message}")]
    ClaimRejected {
        code: &'static str,
        message: String,
    },
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Serialization error: {0}")]
    Json(#[from] serde_json::Error),
}

impl StoreError {
    pub fn error_code(&self) -> Option<&'static str> {
        match self {
            Self::AlreadyClaimed { .. } => Some("ALREADY_CLAIMED"),
            Self::ClaimRejected { code, .. } => Some(*code),
            _ => None,
        }
    }
}

struct StoreState {
    data: StoreData,
    last_sig: Option<u64>,
    git_sigs: HashMap<String, u64>,
    conflicted_git_stores: HashSet<String>,
}

impl Deref for StoreState {
    type Target = StoreData;
    fn deref(&self) -> &Self::Target {
        &self.data
    }
}

impl DerefMut for StoreState {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.data
    }
}

/// Combined in-process mutex guard + OS-level cross-process file lock guard.
/// Field declaration order is intentional to preserve strict LIFO drop order:
/// locks are acquired as `Mutex -> FileLock`, so Rust drops `_file_lock` FIRST
/// and `state` (`MutexGuard`) SECOND. Releasing the OS file lock before releasing
/// the in-process mutex prevents another thread from acquiring `Mutex` while the
/// outgoing thread still holds the OS file lock.
struct LockedStoreGuard<'a> {
    _file_lock: Option<FileLockGuard>,
    state: MutexGuard<'a, StoreState>,
}

impl<'a> Deref for LockedStoreGuard<'a> {
    type Target = StoreState;
    fn deref(&self) -> &Self::Target {
        &self.state
    }
}

impl<'a> DerefMut for LockedStoreGuard<'a> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.state
    }
}

/// Lightweight compile-time seal certifying that a human-only sovereignty action
/// (locking/unlocking guardrails, resolving collisions, or approving guardrail proposals)
/// originated from a human surface rather than an autonomous AI agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HumanApprovalSeal(());

impl HumanApprovalSeal {
    /// Mint a seal only for `ChangeActor::Human`; rejects `ChangeActor::Agent`.
    pub fn from_actor(actor: ChangeActor, action_desc: &str) -> Result<Self, StoreError> {
        match actor {
            ChangeActor::Human => Ok(Self(())),
            ChangeActor::Agent => Err(StoreError::RuleViolation(format!(
                "{} is human-only (via Desktop UI or CLI); AI agents cannot perform this action.",
                action_desc
            ))),
        }
    }
}

pub struct ProjectStore {
    path: PathBuf,
    lock_path: PathBuf,
    state: Mutex<StoreState>,
    analysis_cache: Arc<RwLock<AnalysisCache>>,
}

impl ProjectStore {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        let path = path.as_ref().to_path_buf();
        let lock_path = companion_lock_path(&path);

        // Hold a single exclusive cross-process lock across load -> migrate -> git-store sync -> persist
        // so concurrent cold starts never race on schema migration or duplicate backup writes.
        let _flock = FileLockGuard::lock_exclusive(&lock_path)?;
        let (mut data, last_sig, needs_persist) = if path.exists() {
            let (mut loaded, sig) = read_store_from_disk(&path)?;
            let outcome = migrate_store_if_needed(&mut loaded, &path)?;
            (loaded, sig, outcome.migrated)
        } else {
            (StoreData::default(), None, false)
        };

        let mut git_sigs = HashMap::new();
        let mut conflicted_git_stores = HashSet::new();
        sync_git_stores_into_memory(&mut data, &mut git_sigs, &mut conflicted_git_stores);

        let mut state = StoreState {
            data,
            last_sig,
            git_sigs,
            conflicted_git_stores,
        };

        let store = Self {
            path,
            lock_path,
            state: Mutex::new(StoreState {
                data: StoreData::default(),
                last_sig: None,
                git_sigs: HashMap::new(),
                conflicted_git_stores: HashSet::new(),
            }),
            analysis_cache: Arc::new(RwLock::new(AnalysisCache::default())),
        };

        if needs_persist {
            store.persist(&mut state)?;
        }

        // Move initialized state into store before dropping `_flock`
        *store.state.lock().unwrap_or_else(|e| e.into_inner()) = state;
        drop(_flock);

        Ok(store)
    }

    /// Lock-free, write-free single-project read path for latency-critical hooks (`--hook-stdin`).
    /// Never acquires an exclusive OS lock, never creates `.lock`, and never writes migration backups.
    pub fn open_readonly_for_project(
        path: impl AsRef<Path>,
        id_or_name: &str,
    ) -> Result<Project, StoreError> {
        let path = path.as_ref();
        if !path.exists() {
            return Err(StoreError::ProjectNotFound(id_or_name.to_string()));
        }
        let (mut data, _) = read_store_from_disk(path)?;
        let _ = migrate_store_in_memory(&mut data)?;
        let mut project = data
            .projects
            .into_iter()
            .find(|p| {
                p.id.eq_ignore_ascii_case(id_or_name) || p.name.eq_ignore_ascii_case(id_or_name)
            })
            .ok_or_else(|| StoreError::ProjectNotFound(id_or_name.to_string()))?;
        if project.git_sync_enabled {
            let root = Path::new(&project.root_path);
            if let Ok(mut loaded) = load_project_from_git_store_lockfree(root) {
                loaded.id = project.id.clone();
                loaded.root_path = project.root_path.clone();
                loaded.git_sync_enabled = true;
                loaded.ide_sync.enabled = project.ide_sync.enabled;
                if project.ide_sync.enabled {
                    loaded.ide_sync.last_synced_at = project.ide_sync.last_synced_at.clone();
                    loaded.ide_sync.last_fingerprint = project.ide_sync.last_fingerprint.clone();
                }
                project = loaded;
            }
        }
        Ok(project)
    }

    pub fn analysis_cache(&self) -> Arc<RwLock<AnalysisCache>> {
        Arc::clone(&self.analysis_cache)
    }

    pub fn store_path(&self) -> &Path {
        &self.path
    }

    fn lock_state_recover(&self) -> MutexGuard<'_, StoreState> {
        match self.state.lock() {
            Ok(guard) => guard,
            Err(poisoned) => {
                // Recover from a poisoned mutex instead of cascading panics across threads;
                // clear cached signature so the next reload refreshes clean state from disk.
                let mut guard = poisoned.into_inner();
                guard.last_sig = None;
                guard.git_sigs.clear();
                if !self.path.exists() {
                    guard.data = StoreData::default();
                }
                guard
            }
        }
    }

    /// Acquire in-process mutex + OS-level exclusive cross-process file lock,
    /// then hot-reload from disk (both `ambervein_store.json` and any `.ambervein/` git-native stores)
    /// if another process modified them since our last read or write.
    fn lock_and_reload(&self) -> Result<LockedStoreGuard<'_>, StoreError> {
        let state = self.lock_state_recover();
        let file_lock = FileLockGuard::lock_exclusive(&self.lock_path)?;
        let mut guard = LockedStoreGuard {
            _file_lock: Some(file_lock),
            state,
        };
        self.reload_if_stale(&mut guard, true)?;
        Ok(guard)
    }

    /// Acquire in-process mutex + OS-level shared cross-process read lock and hot-reload if stale.
    fn lock_for_read(&self) -> Result<LockedStoreGuard<'_>, StoreError> {
        let state = self.lock_state_recover();
        let file_lock = FileLockGuard::lock_shared(&self.lock_path)?;
        let mut guard = LockedStoreGuard {
            _file_lock: Some(file_lock),
            state,
        };
        self.reload_if_stale(&mut guard, false)?;
        Ok(guard)
    }

    fn lock_and_reload_best_effort(&self) -> LockedStoreGuard<'_> {
        let state = self.lock_state_recover();
        let file_lock = FileLockGuard::lock_shared(&self.lock_path).ok();
        let has_lock = file_lock.is_some();
        let mut guard = LockedStoreGuard {
            _file_lock: file_lock,
            state,
        };
        // Only read from disk when we actually hold the shared OS lock so we never cause
        // Windows ERROR_SHARING_VIOLATION against a concurrent writer's atomic rename.
        if has_lock {
            let _ = self.reload_if_stale(&mut guard, false);
        }
        guard
    }

    fn reload_if_stale(
        &self,
        state: &mut StoreState,
        allow_migration_backup: bool,
    ) -> Result<(), StoreError> {
        if self.path.exists() {
            let disk_sig = disk_signature(&self.path);
            if disk_sig.is_some() && disk_sig != state.last_sig {
                let (mut data, sig) = read_store_from_disk(&self.path)?;
                if allow_migration_backup {
                    let _ = migrate_store_if_needed(&mut data, &self.path)?;
                } else {
                    let _ = migrate_store_in_memory(&mut data)?;
                }
                state.data = data;
                state.last_sig = sig;
                state.git_sigs.clear();
            }
        }
        sync_git_stores_into_memory(
            &mut state.data,
            &mut state.git_sigs,
            &mut state.conflicted_git_stores,
        );
        Ok(())
    }

    /// Lightweight combined signature of `ambervein_store.json` and all enabled `.ambervein/` stores.
    /// Used by the desktop file watcher thread to push near-real-time UI refreshes.
    /// Snapshots git-sync project roots under the mutex and performs all disk stat calls outside the lock.
    pub fn watch_signature(&self) -> u64 {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        if let Some(sig) = disk_watch_signature(&self.path) {
            sig.hash(&mut hasher);
        }
        let git_sync_targets: Vec<(String, String)> = {
            let guard = self.lock_state_recover();
            guard
                .data
                .projects
                .iter()
                .filter(|p| p.git_sync_enabled)
                .map(|p| (p.id.clone(), p.root_path.clone()))
                .collect()
        };
        for (id, root_path) in git_sync_targets {
            id.hash(&mut hasher);
            crate::git_store::git_store_watch_signature(Path::new(&root_path)).hash(&mut hasher);
        }
        hasher.finish()
    }

    pub fn default_store_path() -> PathBuf {
        if let Ok(env_path) = std::env::var("AMBERVEIN_STORE_PATH") {
            let trimmed = env_path.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed);
            }
        }
        let local = PathBuf::from("data").join("ambervein_store.json");
        if local.exists() {
            return local;
        }
        // When launched as a standalone desktop exe from target/debug or target/release,
        // locate workspace data/ambervein_store.json if present so CLI, MCP, and Desktop share one store.
        if let Ok(exe) = std::env::current_exe() {
            for ancestor in exe.ancestors().skip(1).take(4) {
                let candidate = ancestor.join("data").join("ambervein_store.json");
                if candidate.exists() || ancestor.join("Cargo.toml").exists() {
                    return candidate;
                }
            }
        }
        #[cfg(target_os = "windows")]
        if let Ok(app_data) = std::env::var("LOCALAPPDATA") {
            if !app_data.trim().is_empty() {
                return PathBuf::from(app_data)
                    .join("AmberVein")
                    .join("ambervein_store.json");
            }
        }
        #[cfg(target_os = "macos")]
        if let Ok(home) = std::env::var("HOME") {
            if !home.trim().is_empty() {
                return PathBuf::from(home)
                    .join("Library")
                    .join("Application Support")
                    .join("AmberVein")
                    .join("ambervein_store.json");
            }
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            if let Ok(xdg_data) = std::env::var("XDG_DATA_HOME") {
                if !xdg_data.trim().is_empty() {
                    return PathBuf::from(xdg_data)
                        .join("AmberVein")
                        .join("ambervein_store.json");
                }
            }
            if let Ok(home) = std::env::var("HOME") {
                if !home.trim().is_empty() {
                    return PathBuf::from(home)
                        .join(".local")
                        .join("share")
                        .join("AmberVein")
                        .join("ambervein_store.json");
                }
            }
        }
        local
    }

    fn persist(&self, state: &mut StoreState) -> Result<(), StoreError> {
        self.persist_with_target(state, None)
    }

    /// Persist changes scoped strictly by exact `project.id` (never loose `name` matching),
    /// preventing cross-worktree writes when two registered workspaces share a display name.
    fn persist_for_project_by_id(
        &self,
        state: &mut StoreState,
        target_project_id: &str,
    ) -> Result<(), StoreError> {
        self.persist_with_target(state, Some(target_project_id))
    }

    fn persist_with_target(
        &self,
        state: &mut StoreState,
        target_project_id: Option<&str>,
    ) -> Result<(), StoreError> {
        let res = self.try_persist_with_target(state, target_project_id);
        if res.is_err() {
            // Roll back in-memory mutations so rejected writes never leak to reads or later writes
            // (keep `conflicted_git_stores` intact so conflict protection remains active).
            if self.path.exists() {
                if let Ok((disk_data, _)) = read_store_from_disk(&self.path) {
                    state.data = disk_data;
                }
            } else {
                // First-ever write failed before store.json existed on disk: clear dirty in-memory state.
                state.data = StoreData::default();
            }
            state.last_sig = None;
        }
        res
    }

    fn try_persist_with_target(
        &self,
        state: &mut StoreState,
        target_project_id: Option<&str>,
    ) -> Result<(), StoreError> {
        state.data.schema_version = CURRENT_SCHEMA_VERSION;

        // Fail loud if a targeted persist passes an unresolved name or nonexistent ID
        // instead of silently skipping `.ambervein/` disk sync.
        if let Some(tid) = target_project_id {
            if !state
                .data
                .projects
                .iter()
                .any(|p| p.id.eq_ignore_ascii_case(tid))
            {
                return Err(StoreError::ProjectNotFound(tid.to_string()));
            }
        }

        // Mirror git-sync-enabled projects into their `<root_path>/.ambervein/` directory.
        // Guard against clobbering merge-conflicted `.ambervein/` files, and isolate failures
        // on unrelated projects (e.g. disconnected external drives) so they never block saving others.
        for project in &state.data.projects {
            if !project.git_sync_enabled {
                continue;
            }
            let is_target = target_project_id
                .map(|tid| project.id.eq_ignore_ascii_case(tid))
                .unwrap_or(true);
            if !is_target {
                continue;
            }

            let root = Path::new(&project.root_path);
            if state.conflicted_git_stores.contains(&project.id) {
                if target_project_id.is_some() {
                    return Err(StoreError::RuleViolation(format!(
                        "检测到「{}」的 .ambervein/ 元数据存在 Git 合并冲突或 JSON 损坏，已暂停写回以防覆盖队友提交，请先解决冲突",
                        project.name
                    )));
                }
                continue;
            }

            let expected_sig = state.git_sigs.get(&project.id).copied();
            match save_project_to_git_store_checked(project, expected_sig, false) {
                Ok(()) => {
                    state.conflicted_git_stores.remove(&project.id);
                    if let Some(sig) = git_store_signature(root) {
                        state.git_sigs.insert(project.id.clone(), sig);
                    }
                }
                Err(e) => {
                    if matches!(&e, StoreError::RuleViolation(msg) if msg.contains(".ambervein/")) {
                        state.conflicted_git_stores.insert(project.id.clone());
                    }
                    if target_project_id.is_some() {
                        return Err(e);
                    }
                }
            }
        }

        if let Some(parent) = self.path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let tmp_name = format!(
            "{}.{}.{}.tmp",
            self.path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("ambervein_store.json"),
            std::process::id(),
            &Uuid::new_v4().to_string()[..6]
        );
        let tmp = self.path.with_file_name(tmp_name);
        let serialized = serde_json::to_string_pretty(&state.data)?;
        let content_sig = fnv1a_bytes(serialized.as_bytes());
        let write_res = (|| -> std::io::Result<()> {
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

        const RENAME_BACKOFF_MS: [u64; 10] = [10, 20, 40, 80, 120, 160, 200, 250, 300, 350];
        let mut last_err = None;
        for (attempt, &delay_ms) in RENAME_BACKOFF_MS.iter().enumerate() {
            match fs::rename(&tmp, &self.path) {
                Ok(()) => {
                    last_err = None;
                    break;
                }
                Err(e) => {
                    last_err = Some(e);
                    if attempt + 1 < RENAME_BACKOFF_MS.len() {
                        std::thread::sleep(Duration::from_millis(delay_ms));
                    }
                }
            }
        }
        if let Some(err) = last_err {
            let _ = fs::remove_file(&tmp);
            return Err(StoreError::Io(err));
        }

        state.last_sig = Some(content_sig);
        // Keep OS-isolated Hook fast mirrors (`project_roots.idx` + `slim_meta.json`) fresh
        // whenever projects are persisted (fixes stale truth for non-git-sync projects).
        for project in &state.data.projects {
            let is_target = target_project_id
                .map(|tid| project.id.eq_ignore_ascii_case(tid))
                .unwrap_or(true);
            if is_target {
                crate::neural::refresh_hook_fast_mirrors(&self.path, project);
            }
        }
        Ok(())
    }
}

fn sync_git_stores_into_memory(
    data: &mut StoreData,
    git_sigs: &mut HashMap<String, u64>,
    conflicted_git_stores: &mut HashSet<String>,
) {
    for project in &mut data.projects {
        if !project.git_sync_enabled {
            conflicted_git_stores.remove(&project.id);
            continue;
        }
        let root = Path::new(&project.root_path);
        let Some(disk_sig) = git_store_signature(root) else {
            continue;
        };
        if !conflicted_git_stores.contains(&project.id)
            && git_sigs.get(&project.id).copied() == Some(disk_sig)
        {
            continue;
        }
        match load_project_from_git_store(root) {
            Ok(mut loaded) => {
                // Keep local registry ID stable so sidebar & references don't break
                loaded.id = project.id.clone();
                loaded.root_path = project.root_path.clone();
                loaded.git_sync_enabled = true;
                // Preserve local-machine human opt-in for IDE disk sync (gr-07656f3b):
                // git pull / external `.ambervein/guardrails.json` changes can NEVER silently flip `enabled` to true.
                loaded.ide_sync.enabled = project.ide_sync.enabled;
                if project.ide_sync.enabled {
                    loaded.ide_sync.last_synced_at = project.ide_sync.last_synced_at.clone();
                    loaded.ide_sync.last_fingerprint = project.ide_sync.last_fingerprint.clone();
                }
                *project = loaded;
                git_sigs.insert(project.id.clone(), disk_sig);
                conflicted_git_stores.remove(&project.id);
            }
            Err(_) => {
                // Mark as conflicted/corrupt so subsequent writes refuse to overwrite teammate changes!
                conflicted_git_stores.insert(project.id.clone());
            }
        }
    }
}

const FNV1A_OFFSET_BASIS: u64 = 0xcbf29ce484222325;
const FNV1A_PRIME: u64 = 0x00000100000001b3;

fn fnv1a_bytes(bytes: &[u8]) -> u64 {
    let mut hash = FNV1A_OFFSET_BASIS;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(FNV1A_PRIME);
    }
    hash
}

fn disk_watch_signature(path: &Path) -> Option<u64> {
    let meta = fs::metadata(path).ok()?;
    let mtime_nanos = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mut hash = FNV1A_OFFSET_BASIS;
    for b in meta.len().to_le_bytes() {
        hash ^= b as u64;
        hash = hash.wrapping_mul(FNV1A_PRIME);
    }
    for b in mtime_nanos.to_le_bytes() {
        hash ^= b as u64;
        hash = hash.wrapping_mul(FNV1A_PRIME);
    }
    Some(hash)
}

fn disk_signature(path: &Path) -> Option<u64> {
    let mut file = File::open(path).ok()?;
    let mut hash = FNV1A_OFFSET_BASIS;
    let mut buf = [0u8; 8192];
    loop {
        match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                for &b in &buf[..n] {
                    hash ^= b as u64;
                    hash = hash.wrapping_mul(FNV1A_PRIME);
                }
            }
            Err(_) => return None,
        }
    }
    Some(hash)
}

fn read_store_from_disk(path: &Path) -> Result<(StoreData, Option<u64>), StoreError> {
    const READ_BACKOFF_MS: [u64; 8] = [10, 20, 40, 60, 80, 100, 120, 150];
    let mut last_err: Option<StoreError> = None;
    for (attempt, &delay_ms) in READ_BACKOFF_MS.iter().enumerate() {
        match fs::read_to_string(path) {
            Ok(raw) => match serde_json::from_str::<StoreData>(&raw) {
                Ok(data) => return Ok((data, Some(fnv1a_bytes(raw.as_bytes())))),
                Err(e) => {
                    last_err = Some(StoreError::Json(e));
                }
            },
            Err(e) => {
                last_err = Some(StoreError::Io(e));
            }
        }
        if attempt + 1 < READ_BACKOFF_MS.len() {
            std::thread::sleep(Duration::from_millis(delay_ms));
        }
    }
    Err(last_err.unwrap_or_else(|| StoreError::Io(std::io::Error::other("failed to read store"))))
}

fn find_mut<'a>(projects: &'a mut [Project], id_or_name: &str) -> Result<&'a mut Project, StoreError> {
    projects
        .iter_mut()
        .find(|p| p.id.eq_ignore_ascii_case(id_or_name) || p.name.eq_ignore_ascii_case(id_or_name))
        .ok_or_else(|| StoreError::ProjectNotFound(id_or_name.to_string()))
}
