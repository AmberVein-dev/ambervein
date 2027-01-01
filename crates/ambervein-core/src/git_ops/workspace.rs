use super::cmd::{
    find_ancestor_dot_git, git_head_object_type, git_repo_context, has_valid_head,
    is_path_in_index, normalize_rel_path, read_current_branch_name, resolve_git_dirs,
    run_git_bounded, strip_repo_prefix, to_repo_path, validate_commit_hash, GitRepoContext,
    NumstatMap, GIT_CMD_TIMEOUT,
};
use super::{make_git_cmd, make_git_readonly_cmd};
use crate::models::Project;
use crate::scanner::resolve_node_path;
use crate::store::StoreError;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::{self, File};
use std::hash::{Hash, Hasher};
use std::io::Read;
use std::path::{Path, PathBuf};

pub(super) const MAX_UNTRACKED_DIFF_BYTES: usize = 512 * 1024;
const MAX_TOTAL_UNTRACKED_AUDIT_BYTES: usize = 16 * 1024 * 1024;
const MAX_UNTRACKED_AUDIT_FILES: usize = 256;
pub(super) const MAX_DIFF_TEXT_BYTES: usize = 512 * 1024;
pub(super) const MAX_DIFF_LINES: usize = 3000;
pub(super) const MAX_UNTRACKED_LINES: usize = 400;
const MAX_WATCH_ENTRIES: usize = 256;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum GitFileKind {
    Modified,
    Added,
    Deleted,
    Renamed,
    Untracked,
    Conflicted,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitFileStatus {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_path: Option<String>,
    pub kind: GitFileKind,
    pub staged: bool,
    pub unstaged: bool,
    pub can_revert: bool,
    pub insertions: Option<usize>,
    pub deletions: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitWorkspaceSnapshot {
    pub is_git_repo: bool,
    pub branch: Option<String>,
    pub head_short: Option<String>,
    pub ahead: usize,
    pub behind: usize,
    pub files: Vec<GitFileStatus>,
    pub dir_counts: HashMap<String, usize>,
    pub captured_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitFileDiff {
    pub path: String,
    pub diff_text: String,
    pub is_binary: bool,
    pub is_untracked: bool,
    pub insertions: Option<usize>,
    pub deletions: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitRevertResult {
    pub path: String,
    pub reverted: bool,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitCommitEntry {
    pub hash: String,
    pub short_hash: String,
    pub subject: String,
    pub body: String,
    pub author: String,
    pub authored_at: String,
    pub files: Vec<String>,
    pub file_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitLogSnapshot {
    pub is_git_repo: bool,
    pub branch: Option<String>,
    pub commits: Vec<GitCommitEntry>,
    pub has_more: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitCommitFileStat {
    pub path: String,
    pub insertions: Option<usize>,
    pub deletions: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitCommitDiff {
    pub hash: String,
    pub short_hash: String,
    pub subject: String,
    pub body: String,
    pub author: String,
    pub authored_at: String,
    pub files: Vec<GitCommitFileStat>,
    pub diff_text: String,
    pub truncated: bool,
}

pub(super) struct ParsedStatusV2 {
    pub(super) branch: Option<String>,
    pub(super) head_short: Option<String>,
    pub(super) ahead: usize,
    pub(super) behind: usize,
    pub(super) files: Vec<GitFileStatus>,
    pub(super) dir_counts: HashMap<String, usize>,
}

fn hash_file_meta(path: &Path, label: &str, hasher: &mut impl Hasher) -> bool {
    if let Ok(meta) = fs::metadata(path) {
        label.hash(hasher);
        meta.len().hash(hasher);
        if let Ok(modified) = meta.modified() {
            if let Ok(dur) = modified.duration_since(std::time::UNIX_EPOCH) {
                dur.as_secs().hash(hasher);
                dur.subsec_nanos().hash(hasher);
            }
        }
        return true;
    }
    false
}

fn hash_worktree_shallow(
    dir: &Path,
    depth: usize,
    budget: &mut usize,
    hasher: &mut impl Hasher,
) {
    if depth > 2 || *budget == 0 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut items: Vec<(String, PathBuf, bool)> = Vec::new();
    for entry in entries.flatten() {
        if *budget == 0 {
            break;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if matches!(
            name.as_str(),
            ".git" | ".ambervein" | "target" | "node_modules" | "dist" | ".next" | ".venv"
        ) {
            continue;
        }
        // Precisely skip AmberVein's dev-mode `data/` directory ONLY when it hosts
        // `ambervein_store.json` at depth 0, preventing 1.5s self-trigger refresh loops
        // without blindly ignoring unrelated user `data/` directories.
        if depth == 0 && name == "data" && entry.path().join("ambervein_store.json").is_file() {
            continue;
        }
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        *budget -= 1;
        items.push((name, entry.path(), ft.is_dir()));
    }
    items.sort_by(|a, b| a.0.cmp(&b.0));
    for (name, path, is_dir) in items {
        let _ = hash_file_meta(&path, &name, hasher);
        if is_dir && depth < 2 && *budget > 0 {
            hash_worktree_shallow(&path, depth + 1, budget, hasher);
        }
    }
}

/// Lightweight summary for project list cards (branch name + dirty file count).
/// Uses one `git status --porcelain=v2 --branch -z -uall -- .` invocation so counts match
/// `inspect_git_workspace` and empty (unborn HEAD) repos & monorepo subdirectories work accurately.
pub fn detect_git_summary(root: &Path) -> (Option<String>, usize) {
    let Some(ctx) = git_repo_context(root) else {
        return (None, 0);
    };
    let mut cmd = make_git_readonly_cmd(root);
    cmd.args(["status", "--porcelain=v2", "--branch", "-z", "-uall", "--", "."]);
    let Ok(out) = run_git_bounded(cmd, GIT_CMD_TIMEOUT) else {
        return (None, 0);
    };
    if !out.status.success() {
        return (None, 0);
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let parsed = parse_porcelain_v2_z(&stdout, &ctx.prefix, &HashMap::new());
    (parsed.branch, parsed.files.len())
}

/// Compute a lightweight filesystem signature over `.git/` metadata (HEAD, index, merge/rebase state,
/// active ref, packed-refs, worktree commondir) plus a shallow worktree metadata scan so the desktop
/// watcher can emit `ambervein-git-changed` on both Git ops and normal file edits without spawning `git`.
pub fn git_watch_signature(root: &Path) -> Option<u64> {
    let dot_git = find_ancestor_dot_git(root)?;
    let (git_dir, common_dir) = resolve_git_dirs(&dot_git)?;

    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    let mut found = false;

    for rel in ["HEAD", "index", "MERGE_HEAD", "REBASE_HEAD", "CHERRY_PICK_HEAD"] {
        if hash_file_meta(&git_dir.join(rel), rel, &mut hasher) {
            found = true;
        }
    }
    if hash_file_meta(&common_dir.join("packed-refs"), "packed-refs", &mut hasher) {
        found = true;
    }
    let _ = hash_file_meta(
        &common_dir.join("refs").join("tags").join("ambervein").join("cp"),
        "cp-tags",
        &mut hasher,
    );

    if let Ok(head_text) = fs::read_to_string(git_dir.join("HEAD")) {
        head_text.hash(&mut hasher);
        if let Some(ref_path) = head_text.trim().strip_prefix("ref:").map(str::trim) {
            let mut ref_found = hash_file_meta(&git_dir.join(ref_path), ref_path, &mut hasher);
            if !ref_found && common_dir != git_dir {
                ref_found = hash_file_meta(&common_dir.join(ref_path), ref_path, &mut hasher);
            }
            if ref_found {
                found = true;
            }
        }
    }

    // Shallow working-tree signature catches direct file edits/creations before `git add`
    let mut budget = MAX_WATCH_ENTRIES;
    let _ = hash_file_meta(root, "__root__", &mut hasher);
    hash_worktree_shallow(root, 0, &mut budget, &mut hasher);

    if found {
        Some(hasher.finish())
    } else {
        None
    }
}

pub(super) fn parse_porcelain_v2_z(
    stdout: &str,
    repo_prefix: &str,
    numstats: &NumstatMap,
) -> ParsedStatusV2 {
    let mut branch: Option<String> = None;
    let mut head_short: Option<String> = None;
    let mut ahead = 0usize;
    let mut behind = 0usize;
    let mut files = Vec::new();
    let mut dir_counts: HashMap<String, usize> = HashMap::new();

    let tokens: Vec<&str> = stdout.split('\0').collect();
    let mut i = 0usize;

    while i < tokens.len() {
        let rec = tokens[i];
        i += 1;
        if rec.is_empty() {
            continue;
        }

        if let Some(rest) = rec.strip_prefix("# ") {
            if let Some(oid) = rest.strip_prefix("branch.oid ") {
                let oid = oid.trim();
                if !oid.is_empty() && oid != "(initial)" {
                    head_short = Some(oid.chars().take(7).collect());
                }
            } else if let Some(head) = rest.strip_prefix("branch.head ") {
                let head = head.trim();
                if head == "(detached)" {
                    branch = Some("HEAD (detached)".to_string());
                } else if !head.is_empty() {
                    branch = Some(head.to_string());
                }
            } else if let Some(ab) = rest.strip_prefix("branch.ab ") {
                for tok in ab.split_whitespace() {
                    if let Some(n) = tok.strip_prefix('+').and_then(|s| s.parse::<usize>().ok()) {
                        ahead = n;
                    } else if let Some(n) =
                        tok.strip_prefix('-').and_then(|s| s.parse::<usize>().ok())
                    {
                        behind = n;
                    }
                }
            }
            continue;
        }

        let has_head = head_short.is_some();

        let (repo_path, orig_repo_path, kind, staged, unstaged, can_revert) = if rec.starts_with("1 ") {
            let parts: Vec<&str> = rec.splitn(9, ' ').collect();
            if parts.len() < 9 {
                continue;
            }
            let xy = parts[1].as_bytes();
            if xy.len() < 2 {
                continue;
            }
            let x = xy[0] as char;
            let y = xy[1] as char;
            let m_head = parts[3];
            let kind = if x == 'A' || y == 'A' {
                GitFileKind::Added
            } else if x == 'D' || y == 'D' {
                GitFileKind::Deleted
            } else if x == 'R' || y == 'R' {
                GitFileKind::Renamed
            } else {
                GitFileKind::Modified
            };
            let staged = x != '.';
            let unstaged = y != '.';
            let can_revert = has_head && m_head != "000000" && m_head != "160000";
            (parts[8], None, kind, staged, unstaged, can_revert)
        } else if rec.starts_with("2 ") {
            let parts: Vec<&str> = rec.splitn(10, ' ').collect();
            let orig_repo_path = if i < tokens.len() {
                let orig = tokens[i];
                i += 1; // consume origPath
                Some(orig)
            } else {
                None
            };
            if parts.len() < 10 {
                continue;
            }
            let xy = parts[1].as_bytes();
            if xy.len() < 2 {
                continue;
            }
            let x = xy[0] as char;
            let y = xy[1] as char;
            let kind = if x == 'R' || y == 'R' {
                GitFileKind::Renamed
            } else if x == 'C' || y == 'C' {
                GitFileKind::Added
            } else {
                GitFileKind::Modified
            };
            let staged = x != '.';
            let unstaged = y != '.';
            let orig_for_rename = if kind == GitFileKind::Renamed {
                orig_repo_path
            } else {
                None
            };
            (parts[9], orig_for_rename, kind, staged, unstaged, false)
        } else if rec.starts_with("u ") {
            let parts: Vec<&str> = rec.splitn(11, ' ').collect();
            if parts.len() < 11 {
                continue;
            }
            let m_ours = parts[4];
            let can_revert = has_head && m_ours != "000000" && m_ours != "160000";
            (parts[10], None, GitFileKind::Conflicted, true, true, can_revert)
        } else if let Some(untracked_path) = rec.strip_prefix("? ") {
            (untracked_path, None, GitFileKind::Untracked, false, true, false)
        } else {
            continue;
        };

        let old_path = orig_repo_path.and_then(|op| strip_repo_prefix(op, repo_prefix));
        let (path, old_path, kind) = match strip_repo_prefix(repo_path, repo_prefix) {
            Some(new_local) => (new_local, old_path, kind),
            None => match old_path {
                // File renamed/moved out of this sub-project prefix: treat as deletion of old_path.
                Some(old_local) => (old_local, None, GitFileKind::Deleted),
                None => continue,
            },
        };

        let (insertions, deletions) = numstats.get(&path).copied().unwrap_or((None, None));

        let mut cur = path.as_str();
        while let Some(idx) = cur.rfind('/') {
            let parent = &cur[..idx];
            if parent.is_empty() {
                break;
            }
            *dir_counts.entry(parent.to_string()).or_insert(0) += 1;
            cur = parent;
        }

        files.push(GitFileStatus {
            path,
            old_path,
            kind,
            staged,
            unstaged,
            can_revert,
            insertions,
            deletions,
        });
    }

    ParsedStatusV2 {
        branch,
        head_short,
        ahead,
        behind,
        files,
        dir_counts,
    }
}

fn parse_numstat_z(stdout: &str, repo_prefix: &str) -> NumstatMap {
    let mut map = HashMap::new();
    let tokens: Vec<&str> = stdout.split('\0').collect();
    let mut i = 0usize;
    while i < tokens.len() {
        let rec = tokens[i];
        i += 1;
        if rec.is_empty() {
            continue;
        }
        let mut parts = rec.splitn(3, '\t');
        let Some(add_s) = parts.next() else { continue };
        let Some(del_s) = parts.next() else { continue };
        let Some(path_s) = parts.next() else { continue };

        let raw_path = if path_s.is_empty() {
            // Rename/copy entry under `-z`: next two NUL-terminated tokens are `<old>` and `<new>`.
            if i + 1 < tokens.len() {
                let dst = tokens[i + 1];
                i += 2;
                dst
            } else {
                break;
            }
        } else {
            path_s
        };

        let add = add_s.trim().parse::<usize>().ok();
        let del = del_s.trim().parse::<usize>().ok();
        if let Some(local_path) = strip_repo_prefix(raw_path, repo_prefix) {
            map.insert(local_path, (add, del));
        }
    }
    map
}

pub(super) fn is_git_binary_diff(diff_text: &str) -> bool {
    let mut in_hunk = false;
    for line in diff_text.lines() {
        if line.starts_with("diff --git ") {
            in_hunk = false;
            continue;
        }
        if line.starts_with("@@ ") {
            in_hunk = true;
            continue;
        }
        if !in_hunk
            && ((line.starts_with("Binary files ") && line.ends_with(" differ"))
                || line == "GIT binary patch")
        {
            return true;
        }
    }
    false
}

pub(super) fn truncate_utf8_prefix(bytes: &[u8], max_bytes: usize) -> (&[u8], bool) {
    if bytes.len() <= max_bytes {
        return (bytes, false);
    }
    let mut end = max_bytes;
    while end > 0 && (bytes[end] & 0b1100_0000) == 0b1000_0000 {
        end -= 1;
    }
    (&bytes[..end], true)
}

pub(super) fn truncate_diff_text(raw: String, stdout_truncated: bool) -> String {
    let (slice, byte_cut) = truncate_utf8_prefix(raw.as_bytes(), MAX_DIFF_TEXT_BYTES);
    let text = String::from_utf8_lossy(slice);
    let mut lines: Vec<&str> = text.lines().collect();
    let line_cut = lines.len() > MAX_DIFF_LINES;
    if line_cut {
        lines.truncate(MAX_DIFF_LINES);
    }
    let mut out = lines.join("\n");
    if !out.is_empty() {
        out.push('\n');
    }
    if stdout_truncated || byte_cut || line_cut {
        out.push_str("\n... (Diff 内容过大，已安全截断；请在本地终端或 Git 工具查看完整差异)\n");
    }
    out
}

/// Inspect full working-tree Git status for a project, including numstat, and also return the
/// resolved `GitRepoContext` so downstream workspace audits (`8->4 git`) can reuse both without
/// spawning duplicate `rev-parse` / `status` / `numstat` subprocesses.
pub fn inspect_git_workspace_with_context(
    project: &Project,
) -> (GitWorkspaceSnapshot, Option<GitRepoContext>) {
    let root = Path::new(&project.root_path);
    let captured_at = Utc::now().to_rfc3339();

    let Some(ctx) = git_repo_context(root) else {
        return (
            GitWorkspaceSnapshot {
                is_git_repo: false,
                branch: None,
                head_short: None,
                ahead: 0,
                behind: 0,
                files: Vec::new(),
                dir_counts: HashMap::new(),
                captured_at,
            },
            None,
        );
    };

    let mut status_cmd = make_git_readonly_cmd(root);
    status_cmd.args(["status", "--porcelain=v2", "--branch", "-z", "-uall", "--", "."]);
    let status_stdout = run_git_bounded(status_cmd, GIT_CMD_TIMEOUT)
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default();

    // Detect whether HEAD exists directly from porcelain v2 header without an extra `git` call
    let has_head = status_stdout
        .split('\0')
        .take(8)
        .any(|line| line.starts_with("# branch.oid ") && !line.ends_with("(initial)"));

    let mut numstat_cmd = make_git_readonly_cmd(root);
    if has_head {
        numstat_cmd.args(["diff", "--no-ext-diff", "--numstat", "-z", "HEAD", "--", "."]);
    } else {
        numstat_cmd.args(["diff", "--no-ext-diff", "--numstat", "-z", "--cached", "--", "."]);
    }
    let numstats = run_git_bounded(numstat_cmd, GIT_CMD_TIMEOUT)
        .ok()
        .filter(|o| o.status.success())
        .map(|o| parse_numstat_z(&String::from_utf8_lossy(&o.stdout), &ctx.prefix))
        .unwrap_or_default();

    let parsed = parse_porcelain_v2_z(&status_stdout, &ctx.prefix, &numstats);

    (
        GitWorkspaceSnapshot {
            is_git_repo: true,
            branch: parsed.branch,
            head_short: parsed.head_short,
            ahead: parsed.ahead,
            behind: parsed.behind,
            files: parsed.files,
            dir_counts: parsed.dir_counts,
            captured_at,
        },
        Some(ctx),
    )
}

/// Inspect full working-tree Git status for a project, including numstat.
pub fn inspect_git_workspace(project: &Project) -> GitWorkspaceSnapshot {
    inspect_git_workspace_with_context(project).0
}

/// Read unified diff for a single relative file path against HEAD (or synthesize diff for untracked text files).
pub fn read_git_file_diff(project: &Project, rel_path: &str) -> Result<GitFileDiff, StoreError> {
    let root = Path::new(&project.root_path);
    let Some(ctx) = git_repo_context(root) else {
        return Err(StoreError::RuleViolation(
            "Current project is not a Git repository".to_string(),
        ));
    };
    let norm = normalize_rel_path(rel_path)?;
    let repo_path = to_repo_path(&norm, &ctx.prefix);

    let has_head = has_valid_head(root);
    let in_head = has_head && git_head_object_type(root, &repo_path).as_deref() == Some("blob");
    let in_index = is_path_in_index(root, &norm);

    if !in_head && !in_index {
        let abs = root.join(&norm);
        let sym_meta = match fs::symlink_metadata(&abs) {
            Ok(m) => m,
            Err(_) => {
                return Ok(GitFileDiff {
                    path: norm,
                    diff_text: String::new(),
                    is_binary: false,
                    is_untracked: true,
                    insertions: None,
                    deletions: None,
                });
            }
        };
        if sym_meta.file_type().is_symlink() {
            // Verify symlink does not escape project root
            resolve_node_path(project, &norm).map_err(|_| {
                StoreError::RuleViolation(format!(
                    "Refusing to read symlink pointing outside project root: {}",
                    norm
                ))
            })?;
        }
        let canonical = resolve_node_path(project, &norm).map_err(|_| {
            StoreError::RuleViolation(format!("Path escapes project root: {}", norm))
        })?;
        let meta = fs::metadata(&canonical)?;
        if !meta.is_file() {
            return Ok(GitFileDiff {
                path: norm,
                diff_text: String::new(),
                is_binary: false,
                is_untracked: true,
                insertions: None,
                deletions: None,
            });
        }

        let file_size = meta.len();
        let file = File::open(&canonical)?;
        let mut bytes = Vec::new();
        file.take((MAX_UNTRACKED_DIFF_BYTES + 1) as u64)
            .read_to_end(&mut bytes)?;
        let byte_truncated = bytes.len() > MAX_UNTRACKED_DIFF_BYTES;

        let is_binary = bytes.iter().take(8192).any(|&b| b == 0);
        if is_binary {
            return Ok(GitFileDiff {
                path: norm,
                diff_text: format!("Binary file ({} bytes, untracked)", file_size),
                is_binary: true,
                is_untracked: true,
                insertions: None,
                deletions: None,
            });
        }

        let (utf8_slice, _) = truncate_utf8_prefix(&bytes, MAX_UNTRACKED_DIFF_BYTES);
        let text = String::from_utf8_lossy(utf8_slice);
        let lines: Vec<&str> = text.lines().collect();
        let line_count = lines.len();
        let mut diff_text = format!(
            "--- /dev/null\n+++ b/{}\n@@ -0,0 +1,{} @@\n",
            norm, line_count
        );
        for line in lines.iter().take(MAX_UNTRACKED_LINES) {
            diff_text.push('+');
            diff_text.push_str(line);
            diff_text.push('\n');
        }
        if byte_truncated || line_count > MAX_UNTRACKED_LINES {
            diff_text.push_str(&format!(
                "\n... (未跟踪文件过大，已安全截断；完整大小 {} bytes)\n",
                file_size
            ));
        }
        return Ok(GitFileDiff {
            path: norm,
            diff_text,
            is_binary: false,
            is_untracked: true,
            insertions: Some(line_count),
            deletions: Some(0),
        });
    }

    let mut cmd = make_git_readonly_cmd(root);
    cmd.args(["-c", "core.quotepath=false", "diff", "--no-ext-diff"]);
    if has_head {
        cmd.arg("HEAD");
    } else {
        cmd.arg("--cached");
    }
    cmd.args(["--", &norm]);

    let output = run_git_bounded(cmd, GIT_CMD_TIMEOUT).map_err(StoreError::RuleViolation)?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(StoreError::RuleViolation(format!(
            "git diff failed: {}",
            stderr
        )));
    }
    let mut raw_diff = String::from_utf8_lossy(&output.stdout).to_string();
    let mut truncated = output.stdout_truncated;

    // On an unborn-HEAD repo, also append unstaged changes on top of staged file if any exist
    if !has_head {
        let mut wt_cmd = make_git_readonly_cmd(root);
        wt_cmd.args(["-c", "core.quotepath=false", "diff", "--no-ext-diff", "--", &norm]);
        if let Ok(wt_out) = run_git_bounded(wt_cmd, GIT_CMD_TIMEOUT) {
            if wt_out.status.success() && !wt_out.stdout.is_empty() {
                if !raw_diff.is_empty() && !raw_diff.ends_with('\n') {
                    raw_diff.push('\n');
                }
                raw_diff.push_str("# --- Working Tree Unstaged Diff ---\n");
                raw_diff.push_str(&String::from_utf8_lossy(&wt_out.stdout));
                truncated |= wt_out.stdout_truncated;
            }
        }
    }

    let is_binary = is_git_binary_diff(&raw_diff);
    let mut insertions = 0usize;
    let mut deletions = 0usize;
    if !is_binary {
        for line in raw_diff.lines() {
            if line.starts_with('+') && !line.starts_with("+++") {
                insertions += 1;
            } else if line.starts_with('-') && !line.starts_with("---") {
                deletions += 1;
            }
        }
    }

    let diff_text = truncate_diff_text(raw_diff, truncated);

    Ok(GitFileDiff {
        path: norm,
        diff_text,
        is_binary,
        is_untracked: false,
        insertions: if is_binary { None } else { Some(insertions) },
        deletions: if is_binary { None } else { Some(deletions) },
    })
}

/// Read unified diff for a single relative file path, optionally diffing from a historical
/// `since_commit` (e.g. a BACE-Lite `anchor_commit`) and/or capping output lines via `max_lines`.
/// Reuses `make_git_readonly_cmd` + `validate_commit_hash` with zero new MCP parameters.
pub fn read_git_file_diff_with_options(
    project: &Project,
    rel_path: &str,
    since_commit: Option<&str>,
    max_lines: Option<usize>,
) -> Result<GitFileDiff, StoreError> {
    let mut diff = if let Some(raw_commit) = since_commit.map(str::trim).filter(|s| !s.is_empty()) {
        let valid_hash = validate_commit_hash(raw_commit)?;
        let root = Path::new(&project.root_path);
        if git_repo_context(root).is_none() {
            return Err(StoreError::RuleViolation(
                "Current project is not a Git repository".to_string(),
            ));
        }
        let norm = normalize_rel_path(rel_path)?;
        let mut cmd = make_git_readonly_cmd(root);
        cmd.args([
            "-c",
            "core.quotepath=false",
            "diff",
            "--no-ext-diff",
            &valid_hash,
            "--",
            &norm,
        ]);
        let output = run_git_bounded(cmd, GIT_CMD_TIMEOUT).map_err(StoreError::RuleViolation)?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            return Err(StoreError::RuleViolation(format!(
                "git diff against '{}' failed: {}",
                valid_hash, stderr
            )));
        }
        let raw_diff = String::from_utf8_lossy(&output.stdout).to_string();
        let is_binary = is_git_binary_diff(&raw_diff);
        let mut insertions = 0usize;
        let mut deletions = 0usize;
        if !is_binary {
            for line in raw_diff.lines() {
                if line.starts_with('+') && !line.starts_with("+++") {
                    insertions += 1;
                } else if line.starts_with('-') && !line.starts_with("---") {
                    deletions += 1;
                }
            }
        }
        GitFileDiff {
            path: norm,
            diff_text: truncate_diff_text(raw_diff, output.stdout_truncated),
            is_binary,
            is_untracked: false,
            insertions: if is_binary { None } else { Some(insertions) },
            deletions: if is_binary { None } else { Some(deletions) },
        }
    } else {
        read_git_file_diff(project, rel_path)?
    };

    if let Some(raw_limit) = max_lines {
        let cap = raw_limit.clamp(1, 2000);
        let lines: Vec<&str> = diff.diff_text.lines().collect();
        if lines.len() > cap {
            let mut clipped = lines[..cap].join("\n");
            clipped.push_str(&format!(
                "\n... (diff truncated to {} of {} lines; pass a larger limit to inspect more)\n",
                cap,
                lines.len()
            ));
            diff.diff_text = clipped;
        }
    }
    Ok(diff)
}

/// Safely revert a single tracked file that exists as a blob in `HEAD` (`git checkout HEAD -- <path>`).
/// Directories, globs/pathspec magic, untracked files, and newly staged files not in `HEAD` are rejected.
pub fn revert_git_tracked_file(
    project: &Project,
    rel_path: &str,
) -> Result<GitRevertResult, StoreError> {
    let root = Path::new(&project.root_path);
    let Some(ctx) = git_repo_context(root) else {
        return Err(StoreError::RuleViolation(
            "当前项目不是 Git 仓库，无法执行回滚".to_string(),
        ));
    };
    let norm = normalize_rel_path(rel_path)?;
    let repo_path = to_repo_path(&norm, &ctx.prefix);

    if !has_valid_head(root) {
        return Err(StoreError::RuleViolation(
            "仓库尚无任何提交（HEAD 不存在），无法回滚到历史版本".to_string(),
        ));
    }

    match git_head_object_type(root, &repo_path).as_deref() {
        Some("blob") => {}
        Some("tree") => {
            return Err(StoreError::RuleViolation(format!(
                "「{}」是一个目录，为防止批量覆盖，仅允许回滚单个文件",
                norm
            )));
        }
        Some(other) => {
            return Err(StoreError::RuleViolation(format!(
                "「{}」在 HEAD 中的对象类型为 {}，不支持直接回滚",
                norm, other
            )));
        }
        None => {
            return Err(StoreError::RuleViolation(format!(
                "「{}」在 HEAD 中不存在（未跟踪或尚未提交的新增文件），为防止误删请手动处理",
                norm
            )));
        }
    }

    let mut cmd = make_git_cmd(root);
    cmd.args(["checkout", "HEAD", "--", &norm]);
    let output = run_git_bounded(cmd, GIT_CMD_TIMEOUT).map_err(StoreError::RuleViolation)?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(StoreError::RuleViolation(format!("回滚失败：{}", stderr)));
    }

    Ok(GitRevertResult {
        path: norm.clone(),
        reverted: true,
        message: format!("已将 {} 恢复至 HEAD 版本", norm),
    })
}

fn parse_git_log_output(raw: &str, repo_prefix: &str, capped_limit: usize) -> (Vec<GitCommitEntry>, bool) {
    let mut commits: Vec<GitCommitEntry> = Vec::new();
    const MAX_FILES_PER_COMMIT: usize = 60;

    for record in raw.split('\x1e') {
        let trimmed_rec = record.trim_start_matches(['\r', '\n']);
        if trimmed_rec.is_empty() {
            continue;
        }
        let mut parts = trimmed_rec.splitn(7, '\x1f');
        let Some(hash) = parts.next().map(|s| s.trim().to_ascii_lowercase()) else {
            continue;
        };
        if hash.is_empty() {
            continue;
        }
        let short_hash = parts
            .next()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| hash.chars().take(7).collect());
        let subject = parts.next().unwrap_or("").trim().to_string();
        let body = parts.next().unwrap_or("").trim().to_string();
        let author = parts.next().unwrap_or("").trim().to_string();
        let authored_at = parts.next().unwrap_or("").trim().to_string();
        let files_tail = parts.next().unwrap_or("");

        let mut files: Vec<String> = Vec::new();
        let mut file_count = 0usize;
        for line in files_tail.lines() {
            let f = line.trim();
            if f.is_empty() {
                continue;
            }
            let Some(local) = strip_repo_prefix(f, repo_prefix) else {
                continue;
            };
            file_count += 1;
            if files.len() < MAX_FILES_PER_COMMIT {
                files.push(local);
            }
        }

        commits.push(GitCommitEntry {
            hash,
            short_hash,
            subject,
            body,
            author,
            authored_at,
            files,
            file_count,
        });
    }

    let has_more = commits.len() > capped_limit;
    if has_more {
        commits.truncate(capped_limit);
    }
    (commits, has_more)
}

/// Read read-only Git commit history scoped to `project.root_path`, including changed file lists.
pub fn read_git_log(project: &Project, limit: Option<usize>) -> GitLogSnapshot {
    let root = Path::new(&project.root_path);
    let Some(ctx) = git_repo_context(root) else {
        return GitLogSnapshot {
            is_git_repo: false,
            branch: None,
            commits: Vec::new(),
            has_more: false,
        };
    };

    let branch = read_current_branch_name(root);
    if !has_valid_head(root) {
        return GitLogSnapshot {
            is_git_repo: true,
            branch,
            commits: Vec::new(),
            has_more: false,
        };
    }

    let capped_limit = limit.unwrap_or(40).clamp(1, 200);
    let fetch_count = capped_limit + 1;

    let mut cmd = make_git_readonly_cmd(root);
    cmd.args([
        "-c",
        "core.quotepath=false",
        "log",
        "-n",
        &fetch_count.to_string(),
        "--name-only",
        "--format=%x1e%H%x1f%h%x1f%s%x1f%b%x1f%an%x1f%aI%x1f",
        "--",
        ".",
    ]);

    let Ok(out) = run_git_bounded(cmd, GIT_CMD_TIMEOUT) else {
        return GitLogSnapshot {
            is_git_repo: true,
            branch,
            commits: Vec::new(),
            has_more: false,
        };
    };
    if !out.status.success() {
        return GitLogSnapshot {
            is_git_repo: true,
            branch,
            commits: Vec::new(),
            has_more: false,
        };
    }

    let raw = String::from_utf8_lossy(&out.stdout);
    let (commits, has_more) = parse_git_log_output(&raw, &ctx.prefix, capped_limit);

    GitLogSnapshot {
        is_git_repo: true,
        branch,
        commits,
        has_more,
    }
}

/// Read path-scoped Git commit history for a relative file/directory path (empty string = project root).
pub fn read_git_node_log(
    project: &Project,
    rel_path: &str,
    limit: Option<usize>,
) -> Result<GitLogSnapshot, StoreError> {
    let trimmed = rel_path.trim();
    if trimmed.is_empty() || trimmed == "." {
        return Ok(read_git_log(project, limit));
    }

    let norm = normalize_rel_path(trimmed)?;
    let root = Path::new(&project.root_path);
    let Some(ctx) = git_repo_context(root) else {
        return Ok(GitLogSnapshot {
            is_git_repo: false,
            branch: None,
            commits: Vec::new(),
            has_more: false,
        });
    };

    let branch = read_current_branch_name(root);
    if !has_valid_head(root) {
        return Ok(GitLogSnapshot {
            is_git_repo: true,
            branch,
            commits: Vec::new(),
            has_more: false,
        });
    }

    let capped_limit = limit.unwrap_or(40).clamp(1, 200);
    let fetch_count = capped_limit + 1;

    let mut cmd = make_git_readonly_cmd(root);
    cmd.args([
        "-c",
        "core.quotepath=false",
        "log",
        "-n",
        &fetch_count.to_string(),
        "--name-only",
        "--format=%x1e%H%x1f%h%x1f%s%x1f%b%x1f%an%x1f%aI%x1f",
        "--",
        &norm,
    ]);

    let out = run_git_bounded(cmd, GIT_CMD_TIMEOUT).map_err(StoreError::RuleViolation)?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(StoreError::RuleViolation(format!(
            "Failed to read Git log for '{}': {}",
            norm, stderr
        )));
    }

    let raw = String::from_utf8_lossy(&out.stdout);
    let (commits, has_more) = parse_git_log_output(&raw, &ctx.prefix, capped_limit);

    Ok(GitLogSnapshot {
        is_git_repo: true,
        branch,
        commits,
        has_more,
    })
}

/// Read metadata, changed file stats, and bounded unified diff for a specific commit.
pub fn read_git_commit_diff(
    project: &Project,
    commit_hash: &str,
) -> Result<GitCommitDiff, StoreError> {
    let clean_hash = validate_commit_hash(commit_hash)?;
    let root = Path::new(&project.root_path);
    let Some(ctx) = git_repo_context(root) else {
        return Err(StoreError::RuleViolation(
            "当前项目不是 Git 仓库，无法查看提交差异".to_string(),
        ));
    };

    // 1. Fetch commit metadata + per-file numstat (handles root commits cleanly)
    let mut meta_cmd = make_git_readonly_cmd(root);
    meta_cmd.args([
        "-c",
        "core.quotepath=false",
        "show",
        "--numstat",
        "--format=%H%x1f%h%x1f%s%x1f%b%x1f%an%x1f%aI%x1f",
        &clean_hash,
        "--",
        ".",
    ]);
    let meta_out = run_git_bounded(meta_cmd, GIT_CMD_TIMEOUT).map_err(StoreError::RuleViolation)?;
    if !meta_out.status.success() {
        let stderr = String::from_utf8_lossy(&meta_out.stderr).trim().to_string();
        return Err(StoreError::RuleViolation(format!(
            "无法读取提交 {}：{}",
            clean_hash, stderr
        )));
    }

    let meta_raw = String::from_utf8_lossy(&meta_out.stdout);
    let mut parts = meta_raw.splitn(7, '\x1f');
    let hash = parts
        .next()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| StoreError::RuleViolation(format!("未找到提交 {}", clean_hash)))?;
    let short_hash = parts
        .next()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| hash.chars().take(7).collect());
    let subject = parts.next().unwrap_or("").trim().to_string();
    let body = parts.next().unwrap_or("").trim().to_string();
    let author = parts.next().unwrap_or("").trim().to_string();
    let authored_at = parts.next().unwrap_or("").trim().to_string();
    let numstat_tail = parts.next().unwrap_or("");

    let mut files: Vec<GitCommitFileStat> = Vec::new();
    for line in numstat_tail.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut cols = trimmed.splitn(3, '\t');
        let Some(ins_s) = cols.next() else { continue };
        let Some(del_s) = cols.next() else { continue };
        let Some(path_raw) = cols.next() else { continue };
        let Some(local) = strip_repo_prefix(path_raw.trim(), &ctx.prefix) else {
            continue;
        };
        files.push(GitCommitFileStat {
            path: local,
            insertions: ins_s.trim().parse::<usize>().ok(),
            deletions: del_s.trim().parse::<usize>().ok(),
        });
    }

    // 2. Fetch bounded unified patch
    let mut patch_cmd = make_git_readonly_cmd(root);
    patch_cmd.args([
        "-c",
        "core.quotepath=false",
        "show",
        "--format=",
        "--patch",
        "--no-ext-diff",
        "--no-color",
        &clean_hash,
        "--",
        ".",
    ]);
    let patch_out =
        run_git_bounded(patch_cmd, GIT_CMD_TIMEOUT).map_err(StoreError::RuleViolation)?;
    if !patch_out.status.success() {
        let stderr = String::from_utf8_lossy(&patch_out.stderr).trim().to_string();
        return Err(StoreError::RuleViolation(format!(
            "读取提交差异失败：{}",
            stderr
        )));
    }
    let raw_patch = String::from_utf8_lossy(&patch_out.stdout).to_string();
    let raw_len = raw_patch.len();
    let raw_lines = raw_patch.lines().count();
    let truncated =
        patch_out.stdout_truncated || raw_len > MAX_DIFF_TEXT_BYTES || raw_lines > MAX_DIFF_LINES;
    let diff_text = truncate_diff_text(raw_patch, patch_out.stdout_truncated);

    Ok(GitCommitDiff {
        hash,
        short_hash,
        subject,
        body,
        author,
        authored_at,
        files,
        diff_text,
        truncated,
    })
}

#[derive(Debug, Clone)]
pub struct GitAuditFileChange {
    pub path: String,
    pub old_path: Option<String>,
    pub kind: GitFileKind,
    pub added_lines: Vec<(usize, String)>,
    pub deleted_line_count: usize,
}

/// Parse `git ... --name-status -z` output into `(local_rel_path, GitFileKind, Option<old_local_path>)` triples.
/// Preserves rename source `old_path` so L1 guardrail auditing never misses `git mv` on locked anchors.
pub(super) fn parse_name_status_z(
    stdout: &str,
    repo_prefix: &str,
) -> Vec<(String, GitFileKind, Option<String>)> {
    let tokens: Vec<&str> = stdout.split('\0').collect();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < tokens.len() {
        let status = tokens[i].trim();
        i += 1;
        if status.is_empty() {
            continue;
        }
        let code = status.chars().next().unwrap_or('M');
        if code == 'R' || code == 'C' {
            // Rename / copy has two NUL-terminated paths: old, then new
            if i + 1 >= tokens.len() {
                break;
            }
            let raw_old = tokens[i];
            let raw_new = tokens[i + 1];
            i += 2;
            let local_new = strip_repo_prefix(raw_new, repo_prefix);
            let local_old = strip_repo_prefix(raw_old, repo_prefix);
            if code == 'R' {
                match (local_new, local_old) {
                    (Some(new_p), Some(old_p)) => {
                        out.push((new_p, GitFileKind::Renamed, Some(old_p)));
                    }
                    (Some(new_p), None) => {
                        out.push((new_p, GitFileKind::Added, None));
                    }
                    (None, Some(old_p)) => {
                        // Renamed out of this sub-project root: equivalent to deleting old_p.
                        out.push((old_p, GitFileKind::Deleted, None));
                    }
                    (None, None) => {}
                }
            } else if let Some(new_p) = local_new {
                out.push((new_p, GitFileKind::Added, None));
            }
            continue;
        }

        let raw_path = if i < tokens.len() {
            let p = tokens[i];
            i += 1;
            p
        } else {
            break;
        };

        let Some(local) = strip_repo_prefix(raw_path, repo_prefix) else {
            continue;
        };
        let kind = match code {
            'A' => GitFileKind::Added,
            'D' => GitFileKind::Deleted,
            'U' => GitFileKind::Conflicted,
            _ => GitFileKind::Modified,
        };
        out.push((local, kind, None));
    }
    out
}

/// Parse unified diff (`--unified=0` or standard) into a map of
/// `local_rel_path -> (Vec<(1-based added line, content)>, deleted_line_count)`.
fn parse_unified_diff_changes(
    diff_text: &str,
    repo_prefix: &str,
) -> HashMap<String, (Vec<(usize, String)>, usize)> {
    let mut map: HashMap<String, (Vec<(usize, String)>, usize)> = HashMap::new();
    let mut old_path: Option<String> = None;
    let mut current_path: Option<String> = None;
    let mut in_hunk = false;
    let mut is_binary = false;
    let mut new_line: usize = 0;

    for raw_line in diff_text.lines() {
        let line = raw_line.trim_end_matches('\r');
        if line.starts_with("diff --git ") {
            old_path = None;
            current_path = None;
            in_hunk = false;
            is_binary = false;
            new_line = 0;
            continue;
        }
        if !in_hunk {
            if (line.starts_with("Binary files ") && line.ends_with(" differ"))
                || line == "GIT binary patch"
            {
                is_binary = true;
                continue;
            }
            if let Some(rest) = line.strip_prefix("--- ") {
                let path_part = rest.trim();
                if path_part == "/dev/null" {
                    old_path = None;
                } else {
                    let unquoted = path_part.trim_matches('"');
                    let stripped = unquoted.strip_prefix("a/").unwrap_or(unquoted);
                    old_path = strip_repo_prefix(stripped, repo_prefix);
                }
                continue;
            }
            if let Some(rest) = line.strip_prefix("+++ ") {
                let path_part = rest.trim();
                if path_part == "/dev/null" {
                    current_path = None;
                } else {
                    let unquoted = path_part.trim_matches('"');
                    let stripped = unquoted.strip_prefix("b/").unwrap_or(unquoted);
                    current_path = strip_repo_prefix(stripped, repo_prefix);
                }
                continue;
            }
        }
        if line.starts_with("@@ ") {
            if let Some(plus_idx) = line.find('+') {
                let after_plus = &line[plus_idx + 1..];
                let num_str: String = after_plus
                    .chars()
                    .take_while(|c| c.is_ascii_digit())
                    .collect();
                if let Ok(start) = num_str.parse::<usize>() {
                    new_line = start;
                    in_hunk = true;
                    continue;
                }
            }
        }
        if !in_hunk || is_binary {
            continue;
        }
        if let Some(added) = line.strip_prefix('+') {
            if let Some(path) = &current_path {
                map.entry(path.clone())
                    .or_default()
                    .0
                    .push((new_line, added.to_string()));
            }
            new_line = new_line.saturating_add(1);
        } else if line.starts_with('-') {
            if let Some(path) = current_path.as_ref().or(old_path.as_ref()) {
                map.entry(path.clone()).or_default().1 += 1;
            }
        } else if line.starts_with(' ') {
            new_line = new_line.saturating_add(1);
        }
    }

    map
}

fn read_untracked_added_lines(
    project: &Project,
    rel_path: &str,
    max_bytes: usize,
) -> (Vec<(usize, String)>, usize, bool) {
    if max_bytes == 0 {
        return (Vec::new(), 0, true);
    }
    let Ok(norm) = normalize_rel_path(rel_path) else {
        return (Vec::new(), 0, false);
    };
    let Ok(canonical) = resolve_node_path(project, &norm) else {
        return (Vec::new(), 0, false);
    };
    let Ok(meta) = fs::metadata(&canonical) else {
        return (Vec::new(), 0, false);
    };
    if !meta.is_file() {
        return (Vec::new(), 0, false);
    }
    let Ok(file) = File::open(&canonical) else {
        return (Vec::new(), 0, false);
    };
    let limit = MAX_UNTRACKED_DIFF_BYTES.min(max_bytes);
    let mut bytes = Vec::new();
    if file
        .take((limit + 1) as u64)
        .read_to_end(&mut bytes)
        .is_err()
    {
        return (Vec::new(), 0, false);
    }
    let truncated = bytes.len() > limit;
    if truncated {
        bytes.truncate(limit);
    }
    let read_len = bytes.len();
    if bytes.iter().take(8192).any(|&b| b == 0) {
        return (Vec::new(), read_len, false);
    }
    let text = String::from_utf8_lossy(&bytes);
    let lines = text
        .lines()
        .enumerate()
        .map(|(idx, line)| (idx + 1, line.to_string()))
        .collect();
    (lines, read_len, truncated)
}

#[derive(Debug, Clone)]
pub(crate) struct GitAuditCollection {
    pub is_git_repo: bool,
    pub changes: Vec<GitAuditFileChange>,
    pub diff_truncated: bool,
}

/// Read the staged index blob (`commit_hash = None` -> `:<path>`) or commit blob
/// (`commit_hash = Some(hash)` -> `<hash>:<path>`) for zero-token L1 symbol verification.
pub(crate) fn read_git_blob_text_for_symbol_check(
    project: &Project,
    rel_path: &str,
    commit_hash: Option<&str>,
) -> Option<Result<String, &'static str>> {
    let norm = normalize_rel_path(rel_path).ok()?;
    let root = Path::new(&project.root_path);
    let ctx = git_repo_context(root)?;
    let repo_path = to_repo_path(&norm, &ctx.prefix);
    let spec = match commit_hash {
        Some(raw_hash) => {
            let clean_hash = validate_commit_hash(raw_hash).ok()?;
            format!("{}:{}", clean_hash, repo_path)
        }
        None => format!(":{}", repo_path),
    };
    let mut cmd = make_git_readonly_cmd(root);
    cmd.args(["show", &spec]);
    let out = run_git_bounded(cmd, GIT_CMD_TIMEOUT).ok()?;
    if !out.status.success() {
        return Some(Err("blob unavailable in target git revision"));
    }
    if out.stdout_truncated {
        // Blob exceeded stdout cap; avoid false-positive L1 missing-symbol reports near EOF.
        return None;
    }
    let probe = out.stdout.len().min(8192);
    if out.stdout[..probe].contains(&0) {
        return Some(Err("binary file"));
    }
    Some(Ok(String::from_utf8_lossy(&out.stdout).into_owned()))
}

/// Collect changed file paths, kinds, and exact added `+` lines (with 1-based line numbers)
/// for Architecture Guardrail auditing. Strictly routes all Git invocations through `git_ops.rs`.
pub fn collect_git_audit_changes(
    project: &Project,
    staged_only: bool,
    commit_hash: Option<&str>,
) -> Result<(bool, Vec<GitAuditFileChange>), StoreError> {
    let detailed = collect_git_audit_changes_detailed(project, staged_only, commit_hash)?;
    Ok((detailed.is_git_repo, detailed.changes))
}

pub(crate) fn collect_git_audit_changes_detailed(
    project: &Project,
    staged_only: bool,
    commit_hash: Option<&str>,
) -> Result<GitAuditCollection, StoreError> {
    if commit_hash.is_none() && !staged_only {
        // Full working tree (staged + unstaged + untracked): reuse single workspace snapshot + context
        // directly without running a duplicate `git rev-parse`.
        let (snap, ctx_opt) = inspect_git_workspace_with_context(project);
        return collect_git_audit_changes_with_snapshot(project, &snap, ctx_opt.as_ref());
    }

    let root = Path::new(&project.root_path);
    let Some(ctx) = git_repo_context(root) else {
        return Ok(GitAuditCollection {
            is_git_repo: false,
            changes: Vec::new(),
            diff_truncated: false,
        });
    };

    if let Some(raw_hash) = commit_hash {
        let clean_hash = validate_commit_hash(raw_hash)?;
        let mut ns_cmd = make_git_readonly_cmd(root);
        ns_cmd.args([
            "-c",
            "core.quotepath=false",
            "show",
            "--format=",
            "--name-status",
            "-z",
            &clean_hash,
            "--",
            ".",
        ]);
        let ns_out = run_git_bounded(ns_cmd, GIT_CMD_TIMEOUT).map_err(StoreError::RuleViolation)?;
        if !ns_out.status.success() {
            let stderr = String::from_utf8_lossy(&ns_out.stderr).trim().to_string();
            return Err(StoreError::RuleViolation(format!(
                "无法读取提交 {} 变更列表：{}",
                clean_hash, stderr
            )));
        }
        let file_kinds =
            parse_name_status_z(&String::from_utf8_lossy(&ns_out.stdout), &ctx.prefix);

        let mut diff_cmd = make_git_readonly_cmd(root);
        diff_cmd.args([
            "-c",
            "core.quotepath=false",
            "show",
            "--format=",
            "--unified=0",
            "--no-ext-diff",
            "--no-color",
            &clean_hash,
            "--",
            ".",
        ]);
        let diff_out =
            run_git_bounded(diff_cmd, GIT_CMD_TIMEOUT).map_err(StoreError::RuleViolation)?;
        let diff_truncated = ns_out.stdout_truncated || diff_out.stdout_truncated;
        let mut diff_map = if diff_out.status.success() {
            parse_unified_diff_changes(
                &String::from_utf8_lossy(&diff_out.stdout),
                &ctx.prefix,
            )
        } else {
            HashMap::new()
        };

        let changes = file_kinds
            .into_iter()
            .map(|(path, kind, old_path)| {
                let (added_lines, deleted_line_count) =
                    diff_map.remove(&path).unwrap_or_default();
                GitAuditFileChange {
                    path,
                    old_path,
                    kind,
                    added_lines,
                    deleted_line_count,
                }
            })
            .collect();
        return Ok(GitAuditCollection {
            is_git_repo: true,
            changes,
            diff_truncated,
        });
    }

    if staged_only {
        let mut ns_cmd = make_git_readonly_cmd(root);
        ns_cmd.args([
            "-c",
            "core.quotepath=false",
            "diff",
            "--cached",
            "--name-status",
            "-z",
            "--",
            ".",
        ]);
        let ns_out = run_git_bounded(ns_cmd, GIT_CMD_TIMEOUT).map_err(StoreError::RuleViolation)?;
        let file_kinds = if ns_out.status.success() {
            parse_name_status_z(&String::from_utf8_lossy(&ns_out.stdout), &ctx.prefix)
        } else {
            Vec::new()
        };

        let mut diff_cmd = make_git_readonly_cmd(root);
        diff_cmd.args([
            "-c",
            "core.quotepath=false",
            "diff",
            "--cached",
            "--unified=0",
            "--no-ext-diff",
            "--no-color",
            "--",
            ".",
        ]);
        let diff_out =
            run_git_bounded(diff_cmd, GIT_CMD_TIMEOUT).map_err(StoreError::RuleViolation)?;
        let diff_truncated = ns_out.stdout_truncated || diff_out.stdout_truncated;
        let mut diff_map = if diff_out.status.success() {
            parse_unified_diff_changes(
                &String::from_utf8_lossy(&diff_out.stdout),
                &ctx.prefix,
            )
        } else {
            HashMap::new()
        };

        let changes = file_kinds
            .into_iter()
            .map(|(path, kind, old_path)| {
                let (added_lines, deleted_line_count) =
                    diff_map.remove(&path).unwrap_or_default();
                GitAuditFileChange {
                    path,
                    old_path,
                    kind,
                    added_lines,
                    deleted_line_count,
                }
            })
            .collect();
        return Ok(GitAuditCollection {
            is_git_repo: true,
            changes,
            diff_truncated,
        });
    }

    unreachable!("full workspace branch handled before git_repo_context")
}

/// Collect workspace Git audit changes by reusing an already-captured `GitWorkspaceSnapshot` and
/// optional `GitRepoContext`, running at most **1** `git diff --unified=0` subprocess (0 when clean
/// or when all dirty entries are untracked). Cuts `git(status)` from 8 -> 4 git invocations.
pub(crate) fn collect_git_audit_changes_with_snapshot(
    project: &Project,
    snap: &GitWorkspaceSnapshot,
    ctx: Option<&GitRepoContext>,
) -> Result<GitAuditCollection, StoreError> {
    if !snap.is_git_repo || snap.files.is_empty() {
        return Ok(GitAuditCollection {
            is_git_repo: snap.is_git_repo,
            changes: Vec::new(),
            diff_truncated: false,
        });
    }

    let root = Path::new(&project.root_path);
    let owned_ctx;
    let ctx = match ctx {
        Some(c) => c,
        None => match git_repo_context(root) {
            Some(c) => {
                owned_ctx = c;
                &owned_ctx
            }
            None => {
                return Ok(GitAuditCollection {
                    is_git_repo: false,
                    changes: Vec::new(),
                    diff_truncated: false,
                });
            }
        },
    };

    let has_tracked_changes = snap.files.iter().any(|f| f.kind != GitFileKind::Untracked);
    let mut diff_truncated = false;
    let mut diff_map = if has_tracked_changes {
        let has_head = snap.head_short.is_some();
        let mut diff_cmd = make_git_readonly_cmd(root);
        diff_cmd.args([
            "-c",
            "core.quotepath=false",
            "diff",
            "--unified=0",
            "--no-ext-diff",
            "--no-color",
        ]);
        if has_head {
            diff_cmd.arg("HEAD");
        } else {
            diff_cmd.arg("--cached");
        }
        diff_cmd.args(["--", "."]);
        let diff_out =
            run_git_bounded(diff_cmd, GIT_CMD_TIMEOUT).map_err(StoreError::RuleViolation)?;
        diff_truncated = diff_out.stdout_truncated;
        if diff_out.status.success() {
            parse_unified_diff_changes(&String::from_utf8_lossy(&diff_out.stdout), &ctx.prefix)
        } else {
            HashMap::new()
        }
    } else {
        HashMap::new()
    };

    let mut remaining_untracked_bytes = MAX_TOTAL_UNTRACKED_AUDIT_BYTES;
    let mut untracked_files_read = 0usize;

    let changes = snap
        .files
        .iter()
        .map(|f| {
            let (added_lines, deleted_line_count) = if f.kind == GitFileKind::Untracked {
                if untracked_files_read >= MAX_UNTRACKED_AUDIT_FILES
                    || remaining_untracked_bytes == 0
                {
                    diff_truncated = true;
                    (Vec::new(), 0)
                } else {
                    untracked_files_read += 1;
                    let (lines, read_len, file_trunc) =
                        read_untracked_added_lines(project, &f.path, remaining_untracked_bytes);
                    remaining_untracked_bytes = remaining_untracked_bytes.saturating_sub(read_len);
                    if file_trunc {
                        diff_truncated = true;
                    }
                    (lines, 0)
                }
            } else {
                diff_map.remove(&f.path).unwrap_or_default()
            };
            GitAuditFileChange {
                path: f.path.clone(),
                old_path: f.old_path.clone(),
                kind: f.kind.clone(),
                added_lines,
                deleted_line_count,
            }
        })
        .collect();

    Ok(GitAuditCollection {
        is_git_repo: true,
        changes,
        diff_truncated,
    })
}

/// Compact commit record collected by a single read-only `git log` pass for the AI Context Graph.
#[derive(Debug, Clone)]
pub struct NeuralGitCommit {
    pub hash: String,
    pub timestamp: i64,
    pub subject: String,
    pub files: Vec<String>,
}

/// Collect up to `max_commits` recent non-merge commits with timestamps, subjects, and changed
/// file lists in a **single** controlled `git log --no-merges --name-only -z` invocation.
/// Strictly routes through `make_git_readonly_cmd` + `run_git_bounded` (zero shell, UTF-8 safe).
/// Returns `(is_git_repo, commits)` where non-Git repos or unborn HEAD degrade cleanly.
pub fn collect_neural_git_history(
    root: &Path,
    max_commits: usize,
) -> (bool, Vec<NeuralGitCommit>) {
    let Some(ctx) = git_repo_context(root) else {
        return (false, Vec::new());
    };
    let capped = max_commits.clamp(1, 500);
    let mut cmd = make_git_readonly_cmd(root);
    let max_arg = format!("-n{}", capped);
    cmd.args([
        "-c",
        "core.quotepath=false",
        "log",
        &max_arg,
        "--no-merges",
        "--name-only",
        "-z",
        "--format=%x1e%H%x1f%ct%x1f%s%x1f",
        "--",
        ".",
    ]);
    let Ok(out) = run_git_bounded(cmd, GIT_CMD_TIMEOUT) else {
        return (true, Vec::new());
    };
    if !out.status.success() {
        return (true, Vec::new());
    }
    let raw = String::from_utf8_lossy(&out.stdout);
    let mut commits = parse_neural_git_log_z(&raw, &ctx.prefix);
    // Drop the trailing partially-written commit when stdout hit the 4 MiB safety cap so a
    // truncated mega-commit can never masquerade as a 1..=12 focused commit.
    if out.stdout_truncated && !commits.is_empty() {
        commits.pop();
    }
    (true, commits)
}

pub(crate) fn parse_neural_git_log_z(raw: &str, repo_prefix: &str) -> Vec<NeuralGitCommit> {
    let mut commits = Vec::new();
    for rec in raw.split('\x1e') {
        if rec.is_empty() {
            continue;
        }
        let mut parts = rec.splitn(4, '\x1f');
        let Some(hash_raw) = parts.next() else {
            continue;
        };
        let hash = hash_raw.trim().to_ascii_lowercase();
        if hash.len() < 7 {
            continue;
        }
        let Some(ts_raw) = parts.next() else {
            continue;
        };
        let timestamp = ts_raw.trim().parse::<i64>().unwrap_or(0);
        let subject = parts.next().unwrap_or("").trim().to_string();
        let files_tail = parts.next().unwrap_or("");

        let mut files = Vec::new();
        for tok in files_tail.split('\0') {
            let trimmed = tok.trim_matches(|c| c == '\r' || c == '\n');
            if trimmed.is_empty() {
                continue;
            }
            if let Some(local) = strip_repo_prefix(trimmed, repo_prefix) {
                if !files.contains(&local) {
                    files.push(local);
                }
            }
        }
        commits.push(NeuralGitCommit {
            hash,
            timestamp,
            subject,
            files,
        });
    }
    commits
}

/// Collect bounded Git commit churn frequency (number of recent non-merge commits touching each file)
/// scoped to `project_root`. Strictly routes through `make_git_cmd` + `run_git_bounded` (`-z`, no shell).
/// Returns `(is_git_repo, file_rel_path -> commit_count)`. Non-Git repos or unborn HEAD degrade cleanly.
pub fn collect_git_file_churn(root: &Path, max_commits: usize) -> (bool, HashMap<String, usize>) {
    let Some(ctx) = git_repo_context(root) else {
        return (false, HashMap::new());
    };
    let capped = max_commits.clamp(1, 500);
    if !has_valid_head(root) {
        return (true, HashMap::new());
    }
    let mut cmd = make_git_readonly_cmd(root);
    let max_arg = format!("-n{}", capped);
    cmd.args([
        "-c",
        "core.quotepath=false",
        "log",
        &max_arg,
        "--no-merges",
        "--name-only",
        "--pretty=format:",
        "-z",
        "--",
        ".",
    ]);
    let Ok(out) = run_git_bounded(cmd, GIT_CMD_TIMEOUT) else {
        return (true, HashMap::new());
    };
    if !out.status.success() {
        return (true, HashMap::new());
    }

    let text = String::from_utf8_lossy(&out.stdout);
    let mut counts: HashMap<String, usize> = HashMap::new();
    for raw_token in text.split('\0') {
        let trimmed = raw_token.trim_matches(|c| c == '\r' || c == '\n');
        if trimmed.is_empty() {
            continue;
        }
        for part in trimmed.split(['\r', '\n']) {
            let p = part.trim();
            if p.is_empty() {
                continue;
            }
            if let Some(local) = strip_repo_prefix(p, &ctx.prefix) {
                *counts.entry(local).or_insert(0) += 1;
            }
        }
    }
    (true, counts)
}
