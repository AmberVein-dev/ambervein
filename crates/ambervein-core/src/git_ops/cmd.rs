use super::make_git_readonly_cmd;
use crate::scanner::validate_rel_path;
use crate::store::StoreError;
use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub(super) const GIT_CMD_TIMEOUT: Duration = Duration::from_secs(10);
const PIPE_DRAIN_TIMEOUT_ON_ABORT: Duration = Duration::from_millis(250);
const MAX_GIT_STDOUT_BYTES: usize = 4 * 1024 * 1024;
const MAX_GIT_STDERR_BYTES: usize = 128 * 1024;

/// Unified filesystem-only Git directory probe shared across watchers, IDE sync, and caches.
#[derive(Debug, Clone)]
pub struct GitDirProbe {
    pub dot_git: PathBuf,
    pub git_dir: PathBuf,
    pub common_dir: PathBuf,
    pub is_linked_worktree: bool,
    pub is_shallow: bool,
}

/// Zero-subprocess fast HEAD snapshot resolved purely from `.git/HEAD` and ref files.
#[derive(Debug, Clone)]
pub struct GitHeadFast {
    pub git_dir: PathBuf,
    pub common_dir: PathBuf,
    pub head_oid: Option<String>,
    pub branch: Option<String>,
    pub is_linked_worktree: bool,
    pub is_shallow: bool,
}

pub(super) struct GitCmdOutput {
    pub(super) status: ExitStatus,
    pub(super) stdout: Vec<u8>,
    pub(super) stderr: Vec<u8>,
    pub(super) stdout_truncated: bool,
}

#[derive(Debug, Clone)]
pub struct GitRepoContext {
    /// Absolute path to the Git repository work-tree top-level directory.
    pub(crate) top_level: PathBuf,
    /// Relative prefix of `project.root_path` inside the Git repo (empty at repo root, e.g. `"subproj/"` inside a monorepo).
    pub(crate) prefix: String,
}

pub(super) type NumstatMap = HashMap<String, (Option<usize>, Option<usize>)>;

fn read_pipe_bounded<R: Read>(mut reader: R, max_bytes: usize) -> (Vec<u8>, bool) {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    let mut truncated = false;
    loop {
        match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                if buf.len() < max_bytes {
                    let take = n.min(max_bytes - buf.len());
                    buf.extend_from_slice(&chunk[..take]);
                    if take < n {
                        truncated = true;
                    }
                } else {
                    truncated = true;
                }
            }
            Err(_) => break,
        }
    }
    (buf, truncated)
}

fn run_git_bounded_impl(
    mut cmd: Command,
    stdin_bytes: Option<&[u8]>,
    timeout: Duration,
) -> Result<GitCmdOutput, String> {
    if stdin_bytes.is_some() {
        cmd.stdin(Stdio::piped());
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to spawn git subprocess: {}", e))?;

    let stdin_rx = stdin_bytes.map(|bytes| {
        let stdin_pipe = child.stdin.take();
        let payload = bytes.to_vec();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            if let Some(mut w) = stdin_pipe {
                let _ = w.write_all(&payload);
                let _ = w.flush();
            }
            let _ = tx.send(());
        });
        rx
    });

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();

    let (stdout_tx, stdout_rx) = mpsc::channel();
    std::thread::spawn(move || {
        let res = match stdout_pipe {
            Some(r) => read_pipe_bounded(r, MAX_GIT_STDOUT_BYTES),
            None => (Vec::new(), false),
        };
        let _ = stdout_tx.send(res);
    });
    let (stderr_tx, stderr_rx) = mpsc::channel();
    std::thread::spawn(move || {
        let res = match stderr_pipe {
            Some(r) => read_pipe_bounded(r, MAX_GIT_STDERR_BYTES).0,
            None => Vec::new(),
        };
        let _ = stderr_tx.send(res);
    });

    let drain_on_abort = |stdin_rx: &Option<mpsc::Receiver<()>>| {
        if let Some(rx) = stdin_rx {
            let _ = rx.recv_timeout(PIPE_DRAIN_TIMEOUT_ON_ABORT);
        }
        let _ = stdout_rx.recv_timeout(PIPE_DRAIN_TIMEOUT_ON_ABORT);
        let _ = stderr_rx.recv_timeout(PIPE_DRAIN_TIMEOUT_ON_ABORT);
    };

    let started = Instant::now();
    let mut poll_ms = 5u64;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if started.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    drain_on_abort(&stdin_rx);
                    return Err(format!(
                        "Git command timed out after {}s",
                        timeout.as_secs()
                    ));
                }
                std::thread::sleep(Duration::from_millis(poll_ms));
                poll_ms = (poll_ms * 2).min(40);
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                drain_on_abort(&stdin_rx);
                return Err(format!("Failed while waiting for git: {}", e));
            }
        }
    };

    if let Some(rx) = stdin_rx {
        let _ = rx.recv_timeout(Duration::from_secs(2));
    }
    let drain_timeout = timeout.min(Duration::from_secs(5));
    let (stdout, stdout_truncated) = stdout_rx
        .recv_timeout(drain_timeout)
        .map_err(|_| "Timed out draining git stdout pipe after process exit".to_string())?;
    let stderr = stderr_rx
        .recv_timeout(drain_timeout)
        .unwrap_or_default();

    Ok(GitCmdOutput {
        status,
        stdout,
        stderr,
        stdout_truncated,
    })
}

pub(super) fn run_git_bounded(cmd: Command, timeout: Duration) -> Result<GitCmdOutput, String> {
    run_git_bounded_impl(cmd, None, timeout)
}

pub(super) fn run_git_bounded_with_stdin(
    cmd: Command,
    stdin_bytes: &[u8],
    timeout: Duration,
) -> Result<GitCmdOutput, String> {
    run_git_bounded_impl(cmd, Some(stdin_bytes), timeout)
}

/// Normalize a relative path to POSIX forward slashes and reject traversal / absolute paths.
pub(super) fn normalize_rel_path(rel_path: &str) -> Result<String, StoreError> {
    validate_rel_path(rel_path).map_err(StoreError::RuleViolation)
}

/// Fast filesystem-only check for `.git` at `root` or within 6 ancestor directories.
/// Avoids spawning `git` on non-Git projects during lightweight summary scans.
pub(super) fn find_ancestor_dot_git(root: &Path) -> Option<PathBuf> {
    if !root.is_dir() {
        return None;
    }
    for ancestor in root.ancestors().take(7) {
        let dot_git = ancestor.join(".git");
        if dot_git.exists() {
            return Some(dot_git);
        }
    }
    None
}

pub(super) fn git_repo_context(root: &Path) -> Option<GitRepoContext> {
    find_ancestor_dot_git(root)?;
    let mut cmd = make_git_readonly_cmd(root);
    cmd.args([
        "-c",
        "core.quotepath=false",
        "rev-parse",
        "--is-inside-work-tree",
        "--show-toplevel",
        "--show-prefix",
    ]);
    let out = run_git_bounded(cmd, GIT_CMD_TIMEOUT).ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut lines = text.lines();
    let inside = lines.next()?.trim();
    if inside != "true" {
        return None;
    }
    let raw_top = lines.next().unwrap_or("").trim();
    let top_level = if raw_top.is_empty() {
        root.to_path_buf()
    } else {
        PathBuf::from(raw_top)
    };
    let raw_prefix = lines.next().unwrap_or("").trim().replace('\\', "/");
    let prefix = if raw_prefix.is_empty() {
        String::new()
    } else if raw_prefix.ends_with('/') {
        raw_prefix
    } else {
        format!("{}/", raw_prefix)
    };
    Some(GitRepoContext { top_level, prefix })
}

pub(super) fn strip_repo_prefix(repo_rel_path: &str, prefix: &str) -> Option<String> {
    let normalized = repo_rel_path.replace('\\', "/");
    let trimmed = normalized.trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    if prefix.is_empty() {
        return Some(trimmed.to_string());
    }
    if let Some(rest) = trimmed.strip_prefix(prefix) {
        let clean = rest.trim_end_matches('/');
        return if clean.is_empty() {
            None
        } else {
            Some(clean.to_string())
        };
    }
    #[cfg(any(windows, target_os = "macos"))]
    {
        if trimmed.len() > prefix.len()
            && trimmed
                .get(..prefix.len())
                .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
        {
            let clean = trimmed[prefix.len()..].trim_end_matches('/');
            return if clean.is_empty() {
                None
            } else {
                Some(clean.to_string())
            };
        }
    }
    None
}

pub(super) fn to_repo_path(local_rel: &str, prefix: &str) -> String {
    if prefix.is_empty() {
        local_rel.to_string()
    } else {
        format!("{}{}", prefix, local_rel)
    }
}

pub(super) fn resolve_git_dirs(dot_git: &Path) -> Option<(PathBuf, PathBuf)> {
    let git_dir: PathBuf = if dot_git.is_dir() {
        dot_git.to_path_buf()
    } else if let Ok(content) = fs::read_to_string(dot_git) {
        let first_line = content.lines().next()?.trim();
        let rest = first_line.strip_prefix("gitdir:")?.trim();
        if rest.is_empty() {
            return None;
        }
        let p = Path::new(rest);
        if p.is_absolute() {
            p.to_path_buf()
        } else {
            dot_git.parent()?.join(p)
        }
    } else {
        return None;
    };

    let common_dir = if let Ok(cd) = fs::read_to_string(git_dir.join("commondir")) {
        let trimmed = cd.lines().next().unwrap_or("").trim();
        if trimmed.is_empty() {
            git_dir.clone()
        } else {
            let p = Path::new(trimmed);
            if p.is_absolute() {
                p.to_path_buf()
            } else {
                git_dir.join(p)
            }
        }
    } else {
        git_dir.clone()
    };

    Some((git_dir, common_dir))
}

fn is_symlink_or_reparse(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        meta.file_type().is_symlink()
            || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

fn is_non_symlink_file(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|m| !is_symlink_or_reparse(&m) && m.is_file())
        .unwrap_or(false)
}

fn is_non_symlink_dir(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|m| !is_symlink_or_reparse(&m) && m.is_dir())
        .unwrap_or(false)
}

fn is_authorized_git_dir_for_dot_git(dot_git: &Path, canonical_git_dir: &Path) -> bool {
    let Some(repo_root) = dot_git.parent() else {
        return false;
    };
    let Ok(canonical_root) = fs::canonicalize(repo_root) else {
        return false;
    };
    if canonical_git_dir.starts_with(&canonical_root) {
        return true;
    }
    // 1. Linked worktree back-pointer: `<git_dir>/gitdir` must point back to `<root>/.git`
    let back_ptr_file = canonical_git_dir.join("gitdir");
    if is_non_symlink_file(&back_ptr_file) {
        if let Ok(raw_back) = fs::read_to_string(&back_ptr_file) {
            let trimmed = raw_back.lines().next().unwrap_or("").trim();
            if !trimmed.is_empty() {
                let back_path = if Path::new(trimmed).is_absolute() {
                    PathBuf::from(trimmed)
                } else {
                    canonical_git_dir.join(trimmed)
                };
                if let (Ok(canon_back), Ok(canon_dot_git)) =
                    (fs::canonicalize(&back_path), fs::canonicalize(dot_git))
                {
                    if canon_back == canon_dot_git {
                        return true;
                    }
                }
            }
        }
    }
    // 2. Submodule inside an ancestor's `.git/modules/` directory
    if is_non_symlink_file(&canonical_git_dir.join("HEAD")) {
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

/// Probe `.git` / `git_dir` / `common_dir` safely without spawning `git`.
/// Rejects symlinks & Windows NTFS reparse points, verifies linked worktree back-pointers
/// (or submodule `.git/modules/` containment), verifies genuine `HEAD` + `objects/`,
/// and canonicalizes both directories before computing `is_linked_worktree`.
pub fn probe_git_dirs(root: &Path) -> Option<GitDirProbe> {
    let dot_git = find_ancestor_dot_git(root)?;
    let dot_meta = fs::symlink_metadata(&dot_git).ok()?;
    if is_symlink_or_reparse(&dot_meta) {
        return None;
    }
    let (raw_git_dir, raw_common_dir) = resolve_git_dirs(&dot_git)?;
    if dot_meta.is_file() {
        let commondir_file = raw_git_dir.join("commondir");
        if commondir_file.exists() && !is_non_symlink_file(&commondir_file) {
            return None;
        }
    }
    let git_dir = fs::canonicalize(&raw_git_dir).ok()?;
    let common_dir = fs::canonicalize(&raw_common_dir).ok()?;
    if !git_dir.is_dir() || !is_authorized_git_dir_for_dot_git(&dot_git, &git_dir) {
        return None;
    }
    if !is_non_symlink_file(&common_dir.join("HEAD"))
        || !is_non_symlink_dir(&common_dir.join("objects"))
    {
        return None;
    }
    if common_dir != git_dir && !git_dir.starts_with(&common_dir) {
        return None;
    }
    let is_linked_worktree = dot_meta.is_file() && git_dir != common_dir;
    let is_shallow = is_non_symlink_file(&common_dir.join("shallow"));
    Some(GitDirProbe {
        dot_git,
        git_dir,
        common_dir,
        is_linked_worktree,
        is_shallow,
    })
}

fn is_hex_oid(s: &str) -> bool {
    (s.len() == 40 || s.len() == 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

const MAX_REF_FILE_BYTES: u64 = 256;
const MAX_PACKED_REFS_BYTES: u64 = 16 * 1024 * 1024;

fn read_bounded_non_symlink_under(base: &Path, candidate: &Path, max_bytes: u64) -> Option<String> {
    if !is_non_symlink_file(candidate) {
        return None;
    }
    let canon_base = fs::canonicalize(base).ok()?;
    let canon_cand = fs::canonicalize(candidate).ok()?;
    if !canon_cand.starts_with(&canon_base) {
        return None;
    }
    let file = fs::File::open(&canon_cand).ok()?;
    let mut buf = Vec::new();
    file.take(max_bytes).read_to_end(&mut buf).ok()?;
    String::from_utf8(buf).ok()
}

fn resolve_ref_oid_fast(git_dir: &Path, common_dir: &Path, ref_name: &str) -> Option<String> {
    // Strictly validate relative ref path (rejects Windows drive prefixes `C:/`, `..`, backslashes, control chars)
    let norm = validate_rel_path(ref_name).ok()?;
    if !norm.starts_with("refs/") {
        return None;
    }
    for base in [git_dir, common_dir] {
        let candidate = base.join(&norm);
        if let Some(raw) = read_bounded_non_symlink_under(base, &candidate, MAX_REF_FILE_BYTES) {
            let line = raw.lines().next().unwrap_or("").trim();
            if is_hex_oid(line) {
                return Some(line.to_ascii_lowercase());
            }
        }
    }
    // Fallback to `<common_dir>/packed-refs` (bounded read + canonical containment)
    let packed = common_dir.join("packed-refs");
    if let Some(raw) = read_bounded_non_symlink_under(common_dir, &packed, MAX_PACKED_REFS_BYTES) {
        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('^') {
                continue;
            }
            if let Some((oid, rname)) = trimmed.split_once(' ') {
                if rname.trim() == norm && is_hex_oid(oid.trim()) {
                    return Some(oid.trim().to_ascii_lowercase());
                }
            }
        }
    }
    None
}

/// Zero-subprocess fast HEAD + branch resolver (`<0.1ms`), backed by `probe_git_dirs`.
/// Safely rejects symlinks/reparse points, Windows drive ref injection, and falls back cleanly on unborn HEAD.
pub fn read_git_head_fast(root: &Path) -> Option<GitHeadFast> {
    let probe = probe_git_dirs(root)?;
    let head_file = probe.git_dir.join("HEAD");
    let raw_head = read_bounded_non_symlink_under(&probe.git_dir, &head_file, MAX_REF_FILE_BYTES);
    let mut head_oid = None;
    let mut branch = None;
    if let Some(raw) = raw_head {
        let first = raw.lines().next().unwrap_or("").trim();
        if let Some(ref_name) = first.strip_prefix("ref:").map(str::trim) {
            if let Ok(norm_ref) = validate_rel_path(ref_name) {
                if norm_ref.starts_with("refs/") {
                    if let Some(b) = norm_ref.strip_prefix("refs/heads/") {
                        if !b.is_empty() {
                            branch = Some(b.to_string());
                        }
                    } else {
                        branch = Some(norm_ref.clone());
                    }
                    head_oid = resolve_ref_oid_fast(&probe.git_dir, &probe.common_dir, &norm_ref);
                }
            }
        } else if is_hex_oid(first) {
            let lower = first.to_ascii_lowercase();
            branch = Some(format!("detached:{}", &lower[..7]));
            head_oid = Some(lower);
        }
    }
    Some(GitHeadFast {
        git_dir: probe.git_dir,
        common_dir: probe.common_dir,
        head_oid,
        branch,
        is_linked_worktree: probe.is_linked_worktree,
        is_shallow: probe.is_shallow,
    })
}

pub(super) fn git_head_object_type(root: &Path, repo_path: &str) -> Option<String> {
    let mut cmd = make_git_readonly_cmd(root);
    cmd.args(["cat-file", "-t", &format!("HEAD:{}", repo_path)]);
    let out = run_git_bounded(cmd, GIT_CMD_TIMEOUT).ok()?;
    if !out.status.success() {
        return None;
    }
    let ty = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if ty.is_empty() {
        None
    } else {
        Some(ty)
    }
}

pub(super) fn has_valid_head(root: &Path) -> bool {
    let mut cmd = make_git_readonly_cmd(root);
    cmd.args(["rev-parse", "--verify", "--quiet", "HEAD"]);
    run_git_bounded(cmd, GIT_CMD_TIMEOUT)
        .map(|o| o.status.success())
        .unwrap_or(false)
}

pub(super) fn is_path_in_index(root: &Path, local_norm: &str) -> bool {
    let mut cmd = make_git_readonly_cmd(root);
    cmd.args(["ls-files", "--error-unmatch", "--", local_norm]);
    run_git_bounded(cmd, GIT_CMD_TIMEOUT)
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Validate a Git commit hash string (4..=40 ASCII hex characters) to prevent flag injection.
pub fn validate_commit_hash(raw: &str) -> Result<String, StoreError> {
    let trimmed = raw.trim();
    if trimmed.len() < 4 || trimmed.len() > 40 || !trimmed.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(StoreError::RuleViolation(format!(
            "无效的 Git commit hash：「{}」（需为 4~40 位十六进制字符）",
            trimmed
        )));
    }
    Ok(trimmed.to_ascii_lowercase())
}

/// Read the full 40-char HEAD commit hash if `root` is inside a Git repository with a valid HEAD.
pub fn read_head_commit_hash(root: &Path) -> Option<String> {
    let mut cmd = make_git_readonly_cmd(root);
    cmd.args(["rev-parse", "--verify", "--quiet", "HEAD"]);
    let out = run_git_bounded(cmd, GIT_CMD_TIMEOUT).ok()?;
    if !out.status.success() {
        return None;
    }
    let hash = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if hash.len() >= 7 && hash.chars().all(|c| c.is_ascii_hexdigit()) {
        Some(hash.to_ascii_lowercase())
    } else {
        None
    }
}

pub fn read_current_branch_name(root: &Path) -> Option<String> {
    find_ancestor_dot_git(root)?;
    let mut cmd = make_git_readonly_cmd(root);
    cmd.args(["symbolic-ref", "--short", "-q", "HEAD"]);
    if let Ok(out) = run_git_bounded(cmd, GIT_CMD_TIMEOUT) {
        if out.status.success() {
            let b = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !b.is_empty() {
                return Some(b);
            }
        }
    }
    // Detached HEAD fallback
    let mut det = make_git_readonly_cmd(root);
    det.args(["rev-parse", "--short", "HEAD"]);
    if let Ok(out) = run_git_bounded(det, GIT_CMD_TIMEOUT) {
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !s.is_empty() {
                return Some(format!("(detached @ {})", s));
            }
        }
    }
    None
}

pub(super) fn verify_git_identity(root: &Path) -> Result<(), StoreError> {
    for var_name in ["GIT_AUTHOR_IDENT", "GIT_COMMITTER_IDENT"] {
        let mut cmd = make_git_readonly_cmd(root);
        cmd.args(["var", var_name]);
        let out = run_git_bounded(cmd, GIT_CMD_TIMEOUT).map_err(StoreError::RuleViolation)?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            if is_git_identity_error(&stderr) || stderr.is_empty() {
                return Err(git_identity_error());
            }
            return Err(StoreError::RuleViolation(format!(
                "Failed to verify Git identity ({}): {}",
                var_name, stderr
            )));
        }
    }
    Ok(())
}

pub(super) fn git_ref_exists(root: &Path, full_ref: &str) -> bool {
    let mut cmd = make_git_readonly_cmd(root);
    cmd.args(["rev-parse", "--verify", "--quiet", full_ref]);
    run_git_bounded(cmd, GIT_CMD_TIMEOUT)
        .map(|o| o.status.success())
        .unwrap_or(false)
}

pub(super) fn is_git_identity_error(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    lower.contains("author identity unknown")
        || lower.contains("committer identity unknown")
        || lower.contains("please tell me who you are")
        || lower.contains("unable to auto-detect email")
        || lower.contains("empty ident name")
        || (lower.contains("user.name") && lower.contains("user.email"))
}

pub(super) fn git_identity_error() -> StoreError {
    StoreError::RuleViolation(
        "Git user identity is not configured. Please run `git config user.name \"Your Name\"` and `git config user.email \"you@example.com\"` before creating a checkpoint.".to_string(),
    )
}

pub(super) fn check_no_in_progress_git_op(root: &Path) -> Result<(), StoreError> {
    let Some(dot_git) = find_ancestor_dot_git(root) else {
        return Ok(());
    };
    let Some((git_dir, _)) = resolve_git_dirs(&dot_git) else {
        return Ok(());
    };
    for marker in [
        "MERGE_HEAD",
        "REBASE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "rebase-merge",
        "rebase-apply",
    ] {
        if git_dir.join(marker).exists() {
            return Err(StoreError::RuleViolation(format!(
                "Cannot perform checkpoint operation while a Git merge/rebase/cherry-pick is in progress ({} detected).",
                marker
            )));
        }
    }
    Ok(())
}

pub(super) fn resolve_tree_oid(root: &Path, rev_spec: &str) -> Option<String> {
    let mut cmd = make_git_readonly_cmd(root);
    cmd.args(["rev-parse", "--verify", "--quiet", rev_spec]);
    let out = run_git_bounded(cmd, GIT_CMD_TIMEOUT).ok()?;
    if !out.status.success() {
        return None;
    }
    let oid = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if oid.is_empty() {
        None
    } else {
        Some(oid)
    }
}

#[cfg(test)]
pub(crate) fn test_run_git_helper(dir: &Path, args: &[&str]) {
    let mut cmd = super::make_git_cmd(dir);
    cmd.args(args);
    cmd.env("GIT_AUTHOR_NAME", "Tester");
    cmd.env("GIT_AUTHOR_EMAIL", "tester@example.com");
    cmd.env("GIT_COMMITTER_NAME", "Tester");
    cmd.env("GIT_COMMITTER_EMAIL", "tester@example.com");
    let out = run_git_bounded(cmd, GIT_CMD_TIMEOUT).expect("git helper failed");
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
}
