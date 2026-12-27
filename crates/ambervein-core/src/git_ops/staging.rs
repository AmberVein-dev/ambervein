use super::checkpoints::{
    batch_check_lfs_tracked, scan_git_large_files, suggest_large_file_rules, GitLargeFileReport,
    GitLargeFileWarning, DEFAULT_LARGE_FILE_THRESHOLD_BYTES,
};
use super::cmd::{
    check_no_in_progress_git_op, git_head_object_type, git_identity_error, git_repo_context,
    has_valid_head, is_git_identity_error, is_path_in_index, normalize_rel_path,
    read_head_commit_hash, run_git_bounded, run_git_bounded_with_stdin, strip_repo_prefix,
    to_repo_path, verify_git_identity, GitRepoContext, GIT_CMD_TIMEOUT,
};
use super::make_git_cmd;
use super::workspace::{inspect_git_workspace, GitFileKind, GitWorkspaceSnapshot};
use crate::models::Project;
use crate::scanner::{is_path_locked, rel_is_within as rel_is_within_path, resolve_node_path};
use crate::store::StoreError;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StageGitPathsReq {
    pub paths: Vec<String>,
    #[serde(default)]
    pub allow_large_files: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitStageResult {
    pub staged: bool,
    pub blocked_by_large_files: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub large_file_report: Option<GitLargeFileReport>,
    #[serde(default)]
    pub locked_violations: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<GitWorkspaceSnapshot>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommitGitReq {
    pub message: String,
    #[serde(default)]
    pub allow_large_files: bool,
    #[serde(default)]
    pub bind_todo_ids: Option<Vec<String>>,
    #[serde(default)]
    pub bind_review_ids: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitCommitResult {
    pub committed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub short_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    #[serde(default)]
    pub committed_files: Vec<String>,
    pub blocked_by_large_files: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub large_file_report: Option<GitLargeFileReport>,
    #[serde(default)]
    pub bound_todo_ids: Vec<String>,
    #[serde(default)]
    pub bound_review_ids: Vec<String>,
    pub message: String,
}

fn collect_locked_violations_for_paths(
    project: &Project,
    requested_paths: &[String],
    workspace: &GitWorkspaceSnapshot,
) -> Vec<String> {
    let mut set: BTreeSet<String> = BTreeSet::new();
    for f in &workspace.files {
        if requested_paths
            .iter()
            .any(|rp| rel_is_within_path(&f.path, rp))
            && is_path_locked(&f.path, &project.human_locked_nodes)
        {
            set.insert(f.path.clone());
        }
    }
    for rp in requested_paths {
        if is_path_locked(rp, &project.human_locked_nodes) {
            set.insert(rp.clone());
        }
    }
    set.into_iter().collect()
}

fn list_repo_staged_partition(
    ctx: &GitRepoContext,
    has_head: bool,
) -> Result<(Vec<String>, Vec<String>), StoreError> {
    let mut cmd = make_git_cmd(&ctx.top_level);
    if has_head {
        cmd.args(["diff", "--cached", "--name-only", "-z"]);
    } else {
        cmd.args(["ls-files", "--cached", "-z"]);
    }
    let out = run_git_bounded(cmd, GIT_CMD_TIMEOUT).map_err(StoreError::RuleViolation)?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(StoreError::RuleViolation(format!(
            "Failed to inspect staged files in Git index: {}",
            stderr
        )));
    }

    let mut in_scope: BTreeSet<String> = BTreeSet::new();
    let mut outside_scope: BTreeSet<String> = BTreeSet::new();
    let stdout = String::from_utf8_lossy(&out.stdout);
    for raw_repo_path in stdout.split('\0').filter(|s| !s.is_empty()) {
        if let Some(local_rel) = strip_repo_prefix(raw_repo_path, &ctx.prefix) {
            in_scope.insert(local_rel);
        } else {
            outside_scope.insert(raw_repo_path.replace('\\', "/"));
        }
    }

    Ok((
        in_scope.into_iter().collect(),
        outside_scope.into_iter().collect(),
    ))
}

fn scan_git_staged_large_files(
    project: &Project,
    ctx: &GitRepoContext,
    has_head: bool,
    threshold_bytes: Option<u64>,
) -> Result<GitLargeFileReport, StoreError> {
    let threshold = threshold_bytes.unwrap_or(DEFAULT_LARGE_FILE_THRESHOLD_BYTES);
    let root = Path::new(&project.root_path);

    // Collect (local_rel, repo_path, blob_oid) for all non-deleted regular files (100644/100755)
    // currently staged inside project scope.
    let mut staged_blobs: Vec<(String, String, String)> = Vec::new();
    let mut seen_local: HashSet<String> = HashSet::new();

    if has_head {
        let mut diff_cmd = make_git_cmd(root);
        diff_cmd.args(["diff", "--cached", "--raw", "--no-renames", "-z", "--", "."]);
        let diff_out =
            run_git_bounded(diff_cmd, GIT_CMD_TIMEOUT).map_err(StoreError::RuleViolation)?;
        if !diff_out.status.success() {
            let stderr = String::from_utf8_lossy(&diff_out.stderr).trim().to_string();
            return Err(StoreError::RuleViolation(format!(
                "Failed to inspect staged Git index entries: {}",
                stderr
            )));
        }
        let stdout = String::from_utf8_lossy(&diff_out.stdout);
        let tokens: Vec<&str> = stdout.split('\0').collect();
        let mut i = 0usize;
        while i + 1 < tokens.len() {
            let meta = tokens[i];
            let raw_repo_path = tokens[i + 1];
            i += 2;
            if meta.is_empty() || raw_repo_path.is_empty() {
                continue;
            }
            let Some(rest) = meta.strip_prefix(':') else {
                continue;
            };
            let parts: Vec<&str> = rest.split_whitespace().collect();
            if parts.len() < 5 {
                continue;
            }
            let new_mode = parts[1];
            let new_oid = parts[3];
            let status = parts[4];
            if status.starts_with('D') || (new_mode != "100644" && new_mode != "100755") {
                continue;
            }
            if new_oid.chars().all(|c| c == '0') {
                continue;
            }
            let Some(local_rel) = strip_repo_prefix(raw_repo_path, &ctx.prefix) else {
                continue;
            };
            if seen_local.insert(local_rel.clone()) {
                let repo_path = to_repo_path(&local_rel, &ctx.prefix);
                staged_blobs.push((local_rel, repo_path, new_oid.to_string()));
            }
        }
    } else {
        let mut ls_cmd = make_git_cmd(&ctx.top_level);
        ls_cmd.args(["ls-files", "-s", "-z"]);
        let ls_out =
            run_git_bounded(ls_cmd, GIT_CMD_TIMEOUT).map_err(StoreError::RuleViolation)?;
        if !ls_out.status.success() {
            let stderr = String::from_utf8_lossy(&ls_out.stderr).trim().to_string();
            return Err(StoreError::RuleViolation(format!(
                "Failed to inspect staged index entries on unborn HEAD: {}",
                stderr
            )));
        }
        let stdout = String::from_utf8_lossy(&ls_out.stdout);
        for rec in stdout.split('\0').filter(|s| !s.is_empty()) {
            let Some((meta, raw_repo_path)) = rec.split_once('\t') else {
                continue;
            };
            let parts: Vec<&str> = meta.split_whitespace().collect();
            if parts.len() < 3 {
                continue;
            }
            let mode = parts[0];
            let oid = parts[1];
            let stage = parts[2];
            if stage != "0" || (mode != "100644" && mode != "100755") {
                continue;
            }
            let Some(local_rel) = strip_repo_prefix(raw_repo_path, &ctx.prefix) else {
                continue;
            };
            if seen_local.insert(local_rel.clone()) {
                let repo_path = to_repo_path(&local_rel, &ctx.prefix);
                staged_blobs.push((local_rel, repo_path, oid.to_string()));
            }
        }
    }

    let scanned_count = staged_blobs.len();
    if staged_blobs.is_empty() {
        return Ok(GitLargeFileReport {
            is_git_repo: true,
            threshold_bytes: threshold,
            scanned_count: 0,
            warnings: Vec::new(),
            blocking_count: 0,
        });
    }

    let mut stdin_oids = String::with_capacity(staged_blobs.len() * 42);
    for (_, _, oid) in &staged_blobs {
        stdin_oids.push_str(oid);
        stdin_oids.push('\n');
    }

    let mut cat_cmd = make_git_cmd(&ctx.top_level);
    cat_cmd.args(["cat-file", "--batch-check=%(objectsize)"]);
    let cat_out =
        run_git_bounded_with_stdin(cat_cmd, stdin_oids.as_bytes(), GIT_CMD_TIMEOUT)
            .map_err(StoreError::RuleViolation)?;
    if !cat_out.status.success() {
        let stderr = String::from_utf8_lossy(&cat_out.stderr).trim().to_string();
        return Err(StoreError::RuleViolation(format!(
            "Failed to inspect staged blob sizes: {}",
            stderr
        )));
    }

    let size_stdout = String::from_utf8_lossy(&cat_out.stdout);
    let size_lines: Vec<&str> = size_stdout.lines().collect();

    let mut large_entries: Vec<(String, String, u64)> = Vec::new();
    for ((local_rel, repo_path, _), size_line) in staged_blobs.into_iter().zip(size_lines) {
        if let Ok(size_bytes) = size_line.trim().parse::<u64>() {
            if size_bytes >= threshold {
                large_entries.push((local_rel, repo_path, size_bytes));
            }
        }
    }

    let large_repo_paths: Vec<String> = large_entries
        .iter()
        .map(|(_, rp, _)| rp.clone())
        .collect();
    let lfs_set = batch_check_lfs_tracked(&ctx.top_level, &large_repo_paths);

    let mut warnings: Vec<GitLargeFileWarning> = large_entries
        .into_iter()
        .map(|(rel, repo_path, size_bytes)| {
            let is_lfs_tracked = lfs_set.contains(&repo_path);
            let (suggested_gitignore_rule, suggested_lfs_pattern) = suggest_large_file_rules(&rel);
            GitLargeFileWarning {
                path: rel,
                size_bytes,
                is_untracked: false,
                is_lfs_tracked,
                suggested_gitignore_rule,
                suggested_lfs_pattern,
            }
        })
        .collect();

    warnings.sort_by(|a, b| {
        a.is_lfs_tracked
            .cmp(&b.is_lfs_tracked)
            .then_with(|| b.size_bytes.cmp(&a.size_bytes))
            .then_with(|| a.path.cmp(&b.path))
    });

    let blocking_count = warnings.iter().filter(|w| !w.is_lfs_tracked).count();

    Ok(GitLargeFileReport {
        is_git_repo: true,
        threshold_bytes: threshold,
        scanned_count,
        warnings,
        blocking_count,
    })
}

/// Stage validated relative file or directory paths within project scope, reusing Step 5
/// read-only large-file scanning BEFORE mutating the Git index.
pub fn stage_git_paths(
    project: &Project,
    req: StageGitPathsReq,
) -> Result<GitStageResult, StoreError> {
    if req.paths.is_empty() {
        return Err(StoreError::RuleViolation(
            "At least one relative path is required to stage.".to_string(),
        ));
    }

    let root = Path::new(&project.root_path);
    let Some(ctx) = git_repo_context(root) else {
        return Err(StoreError::RuleViolation(
            "Current project is not a Git repository.".to_string(),
        ));
    };

    let workspace_before = inspect_git_workspace(project);
    let has_head = has_valid_head(root);

    let mut normalized_paths: Vec<String> = Vec::with_capacity(req.paths.len());
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for raw in &req.paths {
        let norm = normalize_rel_path(raw)?;
        if !seen.insert(norm.clone()) {
            continue;
        }
        let abs = root.join(&norm);
        if fs::symlink_metadata(&abs).is_ok() {
            resolve_node_path(project, &norm).map_err(|_| {
                StoreError::RuleViolation(format!("Path escapes project root: {}", norm))
            })?;
        } else {
            let repo_path = to_repo_path(&norm, &ctx.prefix);
            let tracked_in_index = is_path_in_index(root, &norm);
            let tracked_in_head =
                has_head && git_head_object_type(root, &repo_path).is_some();
            let matches_dirty = workspace_before
                .files
                .iter()
                .any(|f| rel_is_within_path(&f.path, &norm));
            if !tracked_in_index && !tracked_in_head && !matches_dirty {
                return Err(StoreError::RuleViolation(format!(
                    "Path '{}' does not exist on disk or in Git history/index.",
                    norm
                )));
            }
        }
        normalized_paths.push(norm);
    }

    if let Some(conflicted) = workspace_before.files.iter().find(|f| {
        f.kind == GitFileKind::Conflicted
            && normalized_paths
                .iter()
                .any(|rp| rel_is_within_path(&f.path, rp))
    }) {
        return Err(StoreError::RuleViolation(format!(
            "Cannot stage '{}' while unresolved merge conflicts exist.",
            conflicted.path
        )));
    }

    let locked_violations =
        collect_locked_violations_for_paths(project, &normalized_paths, &workspace_before);

    // Step 5 large-file safety check BEFORE mutating the Git index (never modifies .gitignore).
    // Filter strictly to unstaged non-deleted dirty files under the requested paths so clean,
    // already-committed large files in a directory do not falsely block staging small edits.
    let dirty_candidates_to_scan: Vec<String> = workspace_before
        .files
        .iter()
        .filter(|f| {
            f.unstaged
                && f.kind != GitFileKind::Deleted
                && normalized_paths
                    .iter()
                    .any(|rp| rel_is_within_path(&f.path, rp))
        })
        .map(|f| f.path.clone())
        .collect();

    let report = if dirty_candidates_to_scan.is_empty() {
        GitLargeFileReport {
            is_git_repo: true,
            threshold_bytes: DEFAULT_LARGE_FILE_THRESHOLD_BYTES,
            scanned_count: 0,
            warnings: Vec::new(),
            blocking_count: 0,
        }
    } else {
        scan_git_large_files(project, Some(&dirty_candidates_to_scan), None)?
    };
    if report.blocking_count > 0 && !req.allow_large_files {
        let blocking = report.blocking_count;
        return Ok(GitStageResult {
            staged: false,
            blocked_by_large_files: true,
            large_file_report: Some(report),
            locked_violations,
            workspace: None,
            message: format!(
                "Staging paused: detected {} large file(s) (>= 10 MB) not tracked by Git LFS.",
                blocking
            ),
        });
    }

    let mut add_cmd = make_git_cmd(root);
    add_cmd.args(["add", "-A", "--"]);
    for norm in &normalized_paths {
        add_cmd.arg(norm);
    }
    let add_out = run_git_bounded(add_cmd, GIT_CMD_TIMEOUT).map_err(StoreError::RuleViolation)?;
    if !add_out.status.success() {
        let stderr = String::from_utf8_lossy(&add_out.stderr).trim().to_string();
        return Err(StoreError::RuleViolation(format!(
            "Failed to stage path(s): {}",
            stderr
        )));
    }

    let workspace_after = inspect_git_workspace(project);
    let final_locked =
        collect_locked_violations_for_paths(project, &normalized_paths, &workspace_after);

    Ok(GitStageResult {
        staged: true,
        blocked_by_large_files: false,
        large_file_report: Some(report),
        locked_violations: final_locked,
        workspace: Some(workspace_after),
        message: format!("Staged {} path(s).", normalized_paths.len()),
    })
}

/// Unstage validated relative file or directory paths within project scope, safely supporting
/// both normal HEAD (`git reset -q HEAD --`, including both sides of staged renames)
/// and unborn HEAD (`git rm --cached -r --ignore-unmatch`).
pub fn unstage_git_paths(
    project: &Project,
    paths: &[String],
) -> Result<GitStageResult, StoreError> {
    if paths.is_empty() {
        return Err(StoreError::RuleViolation(
            "At least one relative path is required to unstage.".to_string(),
        ));
    }

    let root = Path::new(&project.root_path);
    let Some(ctx) = git_repo_context(root) else {
        return Err(StoreError::RuleViolation(
            "Current project is not a Git repository.".to_string(),
        ));
    };

    let mut normalized_paths: Vec<String> = Vec::with_capacity(paths.len());
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for raw in paths {
        let norm = normalize_rel_path(raw)?;
        if seen.insert(norm.clone()) {
            normalized_paths.push(norm);
        }
    }

    let has_head = has_valid_head(root);
    let mut reset_paths = normalized_paths.clone();

    // When HEAD exists, expand staged renames (`R<score>\0<orig>\0<dest>\0`) so unstaging
    // the renamed destination also unstages the original deletion side inside project scope.
    if has_head {
        let mut ren_cmd = make_git_cmd(&ctx.top_level);
        ren_cmd.args([
            "-c",
            "core.quotepath=false",
            "diff",
            "--cached",
            "--name-status",
            "-M",
            "-z",
        ]);
        if let Ok(ren_out) = run_git_bounded(ren_cmd, GIT_CMD_TIMEOUT) {
            if ren_out.status.success() {
                let stdout = String::from_utf8_lossy(&ren_out.stdout);
                let tokens: Vec<&str> = stdout.split('\0').collect();
                let mut i = 0usize;
                while i < tokens.len() {
                    let status = tokens[i].trim();
                    i += 1;
                    if status.is_empty() {
                        continue;
                    }
                    let code = status.chars().next().unwrap_or('M');
                    if code == 'R' || code == 'C' {
                        if i + 1 >= tokens.len() {
                            break;
                        }
                        let orig_repo = tokens[i];
                        let dest_repo = tokens[i + 1];
                        i += 2;
                        if code == 'R' {
                            if let (Some(orig_local), Some(dest_local)) = (
                                strip_repo_prefix(orig_repo, &ctx.prefix),
                                strip_repo_prefix(dest_repo, &ctx.prefix),
                            ) {
                                let matches_dest = normalized_paths
                                    .iter()
                                    .any(|rp| rel_is_within_path(&dest_local, rp));
                                let matches_orig = normalized_paths
                                    .iter()
                                    .any(|rp| rel_is_within_path(&orig_local, rp));
                                if matches_dest && seen.insert(orig_local.clone()) {
                                    reset_paths.push(orig_local);
                                }
                                if matches_orig && seen.insert(dest_local.clone()) {
                                    reset_paths.push(dest_local);
                                }
                            }
                        }
                    } else {
                        i += 1;
                    }
                }
            }
        }
    }

    let mut cmd = make_git_cmd(root);
    if has_head {
        cmd.args(["reset", "-q", "HEAD", "--"]);
    } else {
        cmd.args(["rm", "--cached", "-r", "--ignore-unmatch", "-q", "--"]);
    }
    for norm in &reset_paths {
        cmd.arg(norm);
    }

    let out = run_git_bounded(cmd, GIT_CMD_TIMEOUT).map_err(StoreError::RuleViolation)?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(StoreError::RuleViolation(format!(
            "Failed to unstage path(s): {}",
            stderr
        )));
    }

    let workspace_after = inspect_git_workspace(project);
    let locked_violations =
        collect_locked_violations_for_paths(project, &reset_paths, &workspace_after);

    Ok(GitStageResult {
        staged: false,
        blocked_by_large_files: false,
        large_file_report: None,
        locked_violations,
        workspace: Some(workspace_after),
        message: format!("Unstaged {} path(s).", normalized_paths.len()),
    })
}

/// Commit currently staged changes in project scope using verbatim stdin message delivery,
/// enforcing pre-checks (in-progress ops, conflicts, Git identity, monorepo isolation, and
/// index-aware Step 5 large-file protection) before executing `git commit`.
pub fn commit_git_staged(
    project: &Project,
    req: CommitGitReq,
) -> Result<GitCommitResult, StoreError> {
    let normalized_msg = req.message.replace("\r\n", "\n").replace('\r', "\n");
    let trimmed_msg = normalized_msg.trim();
    if trimmed_msg.is_empty() {
        return Err(StoreError::RuleViolation(
            "Commit message cannot be empty.".to_string(),
        ));
    }
    let subject = trimmed_msg
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim()
        .to_string();
    let final_commit_payload = format!("{}\n", trimmed_msg);

    let root = Path::new(&project.root_path);
    let Some(ctx) = git_repo_context(root) else {
        return Err(StoreError::RuleViolation(
            "Current project is not a Git repository.".to_string(),
        ));
    };

    // 1. Check no merge/rebase/cherry-pick in progress & no conflicted files
    check_no_in_progress_git_op(root)?;
    let workspace = inspect_git_workspace(project);
    if workspace.files.iter().any(|f| f.kind == GitFileKind::Conflicted) {
        return Err(StoreError::RuleViolation(
            "Cannot commit while unresolved merge conflicts exist.".to_string(),
        ));
    }

    // 2. Verify Git author & committer identity upfront
    verify_git_identity(root)?;

    // 3. Inspect currently staged files in project scope (and detect unrelated sibling staged files)
    let has_head = has_valid_head(root);
    let (staged_in_scope, staged_outside_scope) = list_repo_staged_partition(&ctx, has_head)?;
    if staged_in_scope.is_empty() {
        return Err(StoreError::RuleViolation(
            "No staged changes to commit.".to_string(),
        ));
    }

    // 4. Monorepo sibling isolation safety (enforced on BOTH normal HEAD and unborn HEAD).
    // Never use `git commit -- .` because it implies `--only` and silently commits unstaged worktree edits.
    if !ctx.prefix.is_empty() && !staged_outside_scope.is_empty() {
        return Err(StoreError::RuleViolation(format!(
            "Cannot commit while {} unrelated file(s) outside project scope (e.g. '{}') are staged in the Git index. Commit or unstage sibling files outside this project directory first.",
            staged_outside_scope.len(),
            staged_outside_scope[0]
        )));
    }

    // 5. Index-aware Step 5 large-file safety check on staged Git blobs BEFORE committing
    let report = scan_git_staged_large_files(project, &ctx, has_head, None)?;
    if report.blocking_count > 0 && !req.allow_large_files {
        let blocking = report.blocking_count;
        return Ok(GitCommitResult {
            committed: false,
            commit_hash: None,
            short_hash: None,
            subject: None,
            committed_files: Vec::new(),
            blocked_by_large_files: true,
            large_file_report: Some(report),
            bound_todo_ids: Vec::new(),
            bound_review_ids: Vec::new(),
            message: format!(
                "Commit paused: detected {} staged large file(s) (>= 10 MB) not tracked by Git LFS.",
                blocking
            ),
        });
    }

    let mut commit_cmd = make_git_cmd(root);
    commit_cmd.args(["commit", "--cleanup=verbatim", "-F", "-"]);

    let commit_out = run_git_bounded_with_stdin(
        commit_cmd,
        final_commit_payload.as_bytes(),
        GIT_CMD_TIMEOUT,
    )
    .map_err(StoreError::RuleViolation)?;
    if !commit_out.status.success() {
        let stderr = String::from_utf8_lossy(&commit_out.stderr).trim().to_string();
        if is_git_identity_error(&stderr) {
            return Err(git_identity_error());
        }
        return Err(StoreError::RuleViolation(format!(
            "Failed to commit staged changes: {}",
            stderr
        )));
    }

    let commit_hash = read_head_commit_hash(root).ok_or_else(|| {
        StoreError::RuleViolation(
            "Commit succeeded but failed to resolve new HEAD commit hash.".to_string(),
        )
    })?;
    let short_hash: String = commit_hash.chars().take(7).collect();

    Ok(GitCommitResult {
        committed: true,
        commit_hash: Some(commit_hash),
        short_hash: Some(short_hash.clone()),
        subject: Some(subject.clone()),
        committed_files: staged_in_scope.clone(),
        blocked_by_large_files: false,
        large_file_report: Some(report),
        bound_todo_ids: Vec::new(),
        bound_review_ids: Vec::new(),
        message: format!(
            "Committed {} file(s) as {} ({}).",
            staged_in_scope.len(),
            short_hash,
            subject
        ),
    })
}
