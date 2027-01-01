use crate::models::IdeSyncConfig;
use crate::scanner::validate_rel_path;
use std::collections::BTreeSet;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;
use uuid::Uuid;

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

pub(super) fn is_symlink_or_reparse(meta: &fs::Metadata) -> bool {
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
pub(super) fn safe_target_path(project_root: &Path, rel: &str) -> Result<PathBuf, String> {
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

pub(super) fn is_non_symlink_regular_file(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|m| !is_symlink_or_reparse(&m) && m.is_file())
        .unwrap_or(false)
}

pub(super) fn is_non_symlink_dir(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|m| !is_symlink_or_reparse(&m) && m.is_dir())
        .unwrap_or(false)
}

pub(super) fn is_path_symlink_if_exists(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|m| is_symlink_or_reparse(&m))
        .unwrap_or(false)
}

/// Verify that `dir` looks like a genuine Git repository metadata directory (`HEAD` file + `objects/` dir).
pub(super) fn is_genuine_git_common_dir(dir: &Path) -> bool {
    is_non_symlink_regular_file(&dir.join("HEAD")) && is_non_symlink_dir(&dir.join("objects"))
}

/// Verify whether a `.git` file's `gitdir` target is legitimately linked to `canonical_root`:
/// either inside `canonical_root`, a genuine linked worktree with a matching back-pointer in
/// `<git_dir>/gitdir`, or a genuine submodule residing under an ancestor's `.git/modules/`.
pub(super) fn is_authorized_git_dir(canonical_root: &Path, canonical_git_dir: &Path) -> bool {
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
pub(super) fn resolve_git_info_exclude(project_root: &Path) -> Option<PathBuf> {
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

pub(super) fn ide_sync_lock_path(canonical_root: &Path) -> PathBuf {
    let key = stable_fingerprint_hex(&canonical_root.to_string_lossy());
    std::env::temp_dir()
        .join("ambervein-ide-sync-locks")
        .join(format!("{}.lock", key))
}

pub(super) fn write_file_atomic(target: &Path, content: &str) -> Result<(), String> {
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

