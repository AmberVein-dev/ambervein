use super::cmd::{
    check_no_in_progress_git_op, git_identity_error, git_ref_exists, git_repo_context,
    has_valid_head, is_git_identity_error, is_path_in_index, normalize_rel_path,
    read_head_commit_hash, resolve_tree_oid, run_git_bounded, run_git_bounded_with_stdin,
    strip_repo_prefix, to_repo_path, verify_git_identity, GIT_CMD_TIMEOUT,
};
use super::hunks::inspect_single_file_git_status;
use super::make_git_cmd;
use super::workspace::{parse_porcelain_v2_z, GitFileKind};
use crate::guardrails_compiler::stable_fingerprint_hex;
use crate::models::Project;
use crate::scanner::{
    rel_eq as rel_eq_paths, rel_is_within as rel_is_within_path, resolve_node_path,
};
use crate::store::StoreError;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

pub const DEFAULT_LARGE_FILE_THRESHOLD_BYTES: u64 = 10 * 1024 * 1024;
const CHECKPOINT_TAG_PREFIX: &str = "ambervein/cp/";
const CHECKPOINT_META_START: &str = "---AMBERVEIN-CHECKPOINT-META-START---";
const CHECKPOINT_META_END: &str = "---AMBERVEIN-CHECKPOINT-META-END---";
const MAX_CHECKPOINT_LABEL_CHARS: usize = 120;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CheckpointSource {
    Manual,
    VersionFinal,
    AutoBackup,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CheckpointRestoreMode {
    Workspace,
    File,
}

fn default_checkpoint_restore_mode() -> CheckpointRestoreMode {
    CheckpointRestoreMode::Workspace
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitLargeFileWarning {
    pub path: String,
    pub size_bytes: u64,
    pub is_untracked: bool,
    pub is_lfs_tracked: bool,
    pub suggested_gitignore_rule: String,
    pub suggested_lfs_pattern: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitLargeFileReport {
    pub is_git_repo: bool,
    pub threshold_bytes: u64,
    pub scanned_count: usize,
    pub warnings: Vec<GitLargeFileWarning>,
    pub blocking_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitCheckpoint {
    pub tag_name: String,
    pub label: String,
    pub note: String,
    pub commit_hash: String,
    pub short_hash: String,
    pub created_at: String,
    pub source: CheckpointSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relative_path: Option<String>,
    pub is_head: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitCheckpointList {
    pub is_git_repo: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_short: Option<String>,
    pub has_uncommitted_changes: bool,
    pub dirty_file_count: usize,
    pub checkpoints: Vec<GitCheckpoint>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateCheckpointReq {
    pub label: String,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub include_uncommitted: bool,
    #[serde(default)]
    pub paths: Option<Vec<String>>,
    #[serde(default)]
    pub source: Option<CheckpointSource>,
    #[serde(default)]
    pub group_key: Option<String>,
    #[serde(default)]
    pub relative_path: Option<String>,
    #[serde(default)]
    pub allow_large_files: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitCheckpointResult {
    pub created: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkpoint: Option<GitCheckpoint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub committed_hash: Option<String>,
    pub blocked_by_large_files: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub large_file_report: Option<GitLargeFileReport>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RestoreCheckpointReq {
    pub tag_name: String,
    #[serde(default = "default_checkpoint_restore_mode")]
    pub mode: CheckpointRestoreMode,
    #[serde(default)]
    pub relative_path: Option<String>,
    #[serde(default)]
    pub backup_dirty_first: bool,
    #[serde(default)]
    pub allow_large_files_in_backup: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitRestoreCheckpointResult {
    pub restored: bool,
    pub requires_clean_or_backup: bool,
    pub dirty_file_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup_checkpoint: Option<GitCheckpoint>,
    pub blocked_by_large_files: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub large_file_report: Option<GitLargeFileReport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restored_commit_hash: Option<String>,
    pub already_at_checkpoint: bool,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CheckpointTagMeta {
    version: u8,
    label: String,
    note: String,
    source: CheckpointSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    group_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    relative_path: Option<String>,
    created_at: String,
}

pub(super) fn suggest_large_file_rules(rel_path: &str) -> (String, String) {
    let ext = Path::new(rel_path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric()));

    let use_ext_for_gitignore = ext.as_deref().is_some_and(|e| {
        matches!(
            e,
            "psd"
                | "psb"
                | "ai"
                | "aep"
                | "prproj"
                | "blend"
                | "fbx"
                | "obj"
                | "glb"
                | "gltf"
                | "uasset"
                | "unitypackage"
                | "mp4"
                | "mov"
                | "avi"
                | "mkv"
                | "webm"
                | "wav"
                | "flac"
                | "aiff"
                | "zip"
                | "7z"
                | "rar"
                | "tar"
                | "gz"
                | "iso"
                | "dmg"
                | "bin"
                | "pak"
                | "exe"
                | "dll"
                | "so"
                | "dylib"
                | "exr"
                | "hdr"
                | "tif"
                | "tiff"
                | "raw"
        )
    });

    let suggested_gitignore_rule = if use_ext_for_gitignore {
        format!("*.{}", ext.as_deref().unwrap_or(""))
    } else {
        rel_path.to_string()
    };

    let suggested_lfs_pattern = match ext {
        Some(e) => format!("git lfs track \"*.{}\"", e),
        None => format!("git lfs track \"{}\"", rel_path),
    };

    (suggested_gitignore_rule, suggested_lfs_pattern)
}

pub(super) fn batch_check_lfs_tracked(top_level: &Path, repo_paths: &[String]) -> HashSet<String> {
    let mut tracked = HashSet::new();
    if repo_paths.is_empty() {
        return tracked;
    }

    // Batch in chunks to stay well under Windows command-line length limits.
    for chunk in repo_paths.chunks(64) {
        let mut cmd = make_git_cmd(top_level);
        cmd.args(["check-attr", "-z", "filter", "--"]);
        for rp in chunk {
            cmd.arg(rp);
        }
        let Ok(out) = run_git_bounded(cmd, GIT_CMD_TIMEOUT) else {
            continue;
        };
        if !out.status.success() {
            continue;
        }
        let text = String::from_utf8_lossy(&out.stdout);
        let tokens: Vec<&str> = text.split('\0').collect();
        let mut i = 0usize;
        while i + 2 < tokens.len() {
            let p = tokens[i];
            let attr = tokens[i + 1];
            let val = tokens[i + 2];
            i += 3;
            if attr == "filter" && val == "lfs" {
                tracked.insert(p.replace('\\', "/"));
            }
        }
    }
    tracked
}

struct TempGitIndexFile {
    path: PathBuf,
}

impl TempGitIndexFile {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "ambervein-git-index-{}.idx",
            uuid::Uuid::new_v4()
        ));
        let _ = fs::remove_file(&path);
        Self { path }
    }
}

impl Drop for TempGitIndexFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// Check that no path newly introduced by `HEAD..target_commit` collides with an existing
/// untracked/ignored file, symlink, or conflicting directory on disk inside the project scope.
fn check_restore_disk_collisions(
    root: &Path,
    repo_prefix: &str,
    target_commit: &str,
) -> Result<(), StoreError> {
    let mut diff_cmd = make_git_cmd(root);
    diff_cmd.args([
        "diff",
        "--name-only",
        "--diff-filter=A",
        "-z",
        "HEAD",
        target_commit,
        "--",
        ".",
    ]);
    let diff_out = run_git_bounded(diff_cmd, GIT_CMD_TIMEOUT).map_err(StoreError::RuleViolation)?;
    if !diff_out.status.success() {
        let stderr = String::from_utf8_lossy(&diff_out.stderr).trim().to_string();
        return Err(StoreError::RuleViolation(format!(
            "Failed to preflight restore collisions: {}",
            stderr
        )));
    }
    let stdout = String::from_utf8_lossy(&diff_out.stdout);
    for raw_repo_path in stdout.split('\0') {
        if raw_repo_path.is_empty() {
            continue;
        }
        let Some(local_rel) = strip_repo_prefix(raw_repo_path, repo_prefix) else {
            continue;
        };
        let abs = root.join(&local_rel);
        if fs::symlink_metadata(&abs).is_ok() {
            return Err(StoreError::RuleViolation(format!(
                "Cannot restore checkpoint: local untracked or git-ignored path '{}' already exists on disk and would be overwritten. Move or remove it manually first.",
                local_rel
            )));
        }
        // Also guard against an ancestor component on disk being a regular file or symlink
        let mut cur = local_rel.as_str();
        while let Some(idx) = cur.rfind('/') {
            cur = &cur[..idx];
            if cur.is_empty() {
                break;
            }
            if let Ok(anc_meta) = fs::symlink_metadata(root.join(cur)) {
                if !anc_meta.is_dir() {
                    return Err(StoreError::RuleViolation(format!(
                        "Cannot restore checkpoint: local path '{}' blocks restoring '{}'. Move or remove it manually first.",
                        cur, local_rel
                    )));
                }
            }
        }
    }
    Ok(())
}

/// Read-only scan for large files (>= threshold, default 10 MB) in the project's Git workspace
/// or within an explicit path list. Never modifies `.gitignore` or `.gitattributes`.
pub fn scan_git_large_files(
    project: &Project,
    paths: Option<&[String]>,
    threshold_bytes: Option<u64>,
) -> Result<GitLargeFileReport, StoreError> {
    let threshold = threshold_bytes.unwrap_or(DEFAULT_LARGE_FILE_THRESHOLD_BYTES);
    let root = Path::new(&project.root_path);
    let Some(ctx) = git_repo_context(root) else {
        return Ok(GitLargeFileReport {
            is_git_repo: false,
            threshold_bytes: threshold,
            scanned_count: 0,
            warnings: Vec::new(),
            blocking_count: 0,
        });
    };

    // Inspect workspace status once to discover dirty files and untracked status
    let mut status_cmd = make_git_cmd(root);
    status_cmd.args(["status", "--porcelain=v2", "--branch", "-z", "-uall", "--", "."]);
    let status_out =
        run_git_bounded(status_cmd, GIT_CMD_TIMEOUT).map_err(StoreError::RuleViolation)?;
    if !status_out.status.success() {
        let stderr = String::from_utf8_lossy(&status_out.stderr).trim().to_string();
        return Err(StoreError::RuleViolation(format!(
            "Failed to inspect Git workspace status: {}",
            stderr
        )));
    }
    let parsed_status = parse_porcelain_v2_z(
        &String::from_utf8_lossy(&status_out.stdout),
        &ctx.prefix,
        &HashMap::new(),
        &[],
    );
    let untracked_set: HashSet<String> = parsed_status
        .files
        .iter()
        .filter(|f| f.kind == GitFileKind::Untracked)
        .map(|f| f.path.clone())
        .collect();

    let mut candidate_set: BTreeSet<String> = BTreeSet::new();
    if let Some(explicit_paths) = paths {
        for raw_p in explicit_paths {
            let norm = normalize_rel_path(raw_p)?;
            let abs = root.join(&norm);
            let Ok(sym_meta) = fs::symlink_metadata(&abs) else {
                continue;
            };
            if sym_meta.file_type().is_symlink() {
                // Reject symlinks escaping project root; never measure symlink target's byte size
                resolve_node_path(project, &norm).map_err(|_| {
                    StoreError::RuleViolation(format!(
                        "Refusing to scan symlink pointing outside project root: {}",
                        norm
                    ))
                })?;
                continue;
            }
            resolve_node_path(project, &norm).map_err(|_| {
                StoreError::RuleViolation(format!("Path escapes project root: {}", norm))
            })?;
            if sym_meta.is_dir() {
                // Use Git itself to enumerate tracked & non-ignored untracked files under the directory
                let mut ls_cmd = make_git_cmd(root);
                ls_cmd.args([
                    "ls-files",
                    "--cached",
                    "--others",
                    "--exclude-standard",
                    "-z",
                    "--",
                    &norm,
                ]);
                let ls_out =
                    run_git_bounded(ls_cmd, GIT_CMD_TIMEOUT).map_err(StoreError::RuleViolation)?;
                if ls_out.status.success() {
                    let stdout = String::from_utf8_lossy(&ls_out.stdout);
                    for tok in stdout.split('\0') {
                        if !tok.is_empty() {
                            if let Ok(local_rel) = normalize_rel_path(tok) {
                                candidate_set.insert(local_rel);
                            }
                        }
                    }
                }
            } else if sym_meta.is_file() {
                candidate_set.insert(norm);
            }
        }
    } else {
        for f in &parsed_status.files {
            if f.kind != GitFileKind::Deleted {
                candidate_set.insert(f.path.clone());
            }
        }
    }

    let mut scanned_count = 0usize;
    let mut large_entries: Vec<(String, String, u64, bool)> = Vec::new();
    for rel in candidate_set {
        let abs = root.join(&rel);
        let Ok(sym_meta) = fs::symlink_metadata(&abs) else {
            continue;
        };
        if sym_meta.file_type().is_symlink() || !sym_meta.is_file() {
            continue;
        }
        if resolve_node_path(project, &rel).is_err() {
            continue;
        }
        scanned_count += 1;
        let size_bytes = sym_meta.len();
        if size_bytes >= threshold {
            let repo_path = to_repo_path(&rel, &ctx.prefix);
            let is_untracked = untracked_set.contains(&rel);
            large_entries.push((rel, repo_path, size_bytes, is_untracked));
        }
    }

    let repo_paths: Vec<String> = large_entries.iter().map(|(_, rp, _, _)| rp.clone()).collect();
    let lfs_set = batch_check_lfs_tracked(&ctx.top_level, &repo_paths);

    let mut warnings: Vec<GitLargeFileWarning> = large_entries
        .into_iter()
        .map(|(rel, repo_path, size_bytes, is_untracked)| {
            let is_lfs_tracked = lfs_set.contains(&repo_path);
            let (suggested_gitignore_rule, suggested_lfs_pattern) = suggest_large_file_rules(&rel);
            GitLargeFileWarning {
                path: rel,
                size_bytes,
                is_untracked,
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

fn format_checkpoint_tag_message(meta: &CheckpointTagMeta) -> Result<String, StoreError> {
    let source_str = match meta.source {
        CheckpointSource::Manual => "manual",
        CheckpointSource::VersionFinal => "version_final",
        CheckpointSource::AutoBackup => "auto_backup",
    };
    let json = serde_json::to_string(meta)
        .map_err(|e| StoreError::RuleViolation(format!("Failed to serialize checkpoint metadata: {}", e)))?;

    let mut msg = format!(
        "AmberVein Checkpoint: {}\nSource: {}\nCreated: {}\n",
        meta.label, source_str, meta.created_at
    );
    if let Some(ref rel) = meta.relative_path {
        msg.push_str(&format!("File: {}\n", rel));
    }
    if let Some(ref gk) = meta.group_key {
        msg.push_str(&format!("Group: {}\n", gk));
    }
    if !meta.note.is_empty() {
        msg.push('\n');
        msg.push_str(&meta.note);
        msg.push('\n');
    }
    msg.push('\n');
    msg.push_str(CHECKPOINT_META_START);
    msg.push('\n');
    msg.push_str(&json);
    msg.push('\n');
    msg.push_str(CHECKPOINT_META_END);
    msg.push('\n');
    Ok(msg)
}

fn parse_checkpoint_tag_message(
    tag_name: &str,
    contents: &str,
    fallback_created_at: &str,
) -> CheckpointTagMeta {
    let raw_lines: Vec<&str> = contents.lines().collect();
    if let Some(end_line_idx) = raw_lines
        .iter()
        .rposition(|l| l.trim() == CHECKPOINT_META_END)
    {
        if let Some(start_line_idx) = raw_lines[..end_line_idx]
            .iter()
            .rposition(|l| l.trim() == CHECKPOINT_META_START)
        {
            let json_block = raw_lines[start_line_idx + 1..end_line_idx].join("\n");
            if let Ok(meta) = serde_json::from_str::<CheckpointTagMeta>(json_block.trim()) {
                return meta;
            }
        }
    }

    // Fallback for manually created or legacy tags under `ambervein/cp/`
    let mut lines = contents.lines().map(str::trim);
    let first = lines.find(|l| !l.is_empty()).unwrap_or("");
    let label = first
        .strip_prefix("AmberVein Checkpoint:")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            if !first.is_empty() {
                first
            } else {
                tag_name.strip_prefix(CHECKPOINT_TAG_PREFIX).unwrap_or(tag_name)
            }
        })
        .to_string();
    let note = lines.collect::<Vec<_>>().join("\n").trim().to_string();

    CheckpointTagMeta {
        version: 1,
        label,
        note,
        source: CheckpointSource::Manual,
        group_key: None,
        relative_path: None,
        created_at: fallback_created_at.trim().to_string(),
    }
}

fn slugify_checkpoint_label(label: &str) -> String {
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in label.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !slug.is_empty() && !prev_dash {
            slug.push('-');
            prev_dash = true;
        }
        if slug.len() >= 32 {
            break;
        }
    }
    let trimmed = slug.trim_matches('-').to_string();
    if trimmed.is_empty() {
        let fp = stable_fingerprint_hex(label);
        format!("cp-{}", &fp[..fp.len().min(8)])
    } else {
        trimmed
    }
}

fn build_unique_checkpoint_tag_name(root: &Path, label: &str, now: chrono::DateTime<Utc>) -> String {
    let ts = now.format("%Y%m%d-%H%M%S");
    let slug = slugify_checkpoint_label(label);
    let base = format!("{}{}-{}", CHECKPOINT_TAG_PREFIX, ts, slug);
    if !git_ref_exists(root, &format!("refs/tags/{}", base)) {
        return base;
    }
    for suffix in 2..=999usize {
        let candidate = format!("{}-{}", base, suffix);
        if !git_ref_exists(root, &format!("refs/tags/{}", candidate)) {
            return candidate;
        }
    }
    let fp = stable_fingerprint_hex(&format!("{}:{}", base, now.timestamp_nanos_opt().unwrap_or(0)));
    format!("{}-{}", base, &fp[..fp.len().min(8)])
}

fn validate_checkpoint_tag_name(root: &Path, raw_tag: &str) -> Result<String, StoreError> {
    let tag = raw_tag.trim();
    if tag.is_empty() || !tag.starts_with(CHECKPOINT_TAG_PREFIX) {
        return Err(StoreError::RuleViolation(format!(
            "Invalid checkpoint tag '{}': must start with '{}'.",
            tag, CHECKPOINT_TAG_PREFIX
        )));
    }
    let suffix = &tag[CHECKPOINT_TAG_PREFIX.len()..];
    if suffix.is_empty()
        || tag.starts_with('-')
        || tag.contains("..")
        || tag.contains("@{")
        || tag.contains('\\')
        || tag.ends_with('/')
        || tag.ends_with('.')
        || tag.chars().any(|c| {
            c.is_control()
                || c.is_whitespace()
                || matches!(c, '*' | '?' | '[' | '~' | '^' | ':')
        })
    {
        return Err(StoreError::RuleViolation(format!(
            "Invalid checkpoint tag name '{}': contains unsafe characters.",
            tag
        )));
    }

    let full_ref = format!("refs/tags/{}", tag);
    let mut fmt_cmd = make_git_cmd(root);
    fmt_cmd.args(["check-ref-format", &full_ref]);
    let fmt_out = run_git_bounded(fmt_cmd, GIT_CMD_TIMEOUT).map_err(StoreError::RuleViolation)?;
    if !fmt_out.status.success() {
        return Err(StoreError::RuleViolation(format!(
            "Invalid Git ref format for checkpoint tag '{}'.",
            tag
        )));
    }

    let mut ver_cmd = make_git_cmd(root);
    ver_cmd.args(["rev-parse", "--verify", "--quiet", &format!("{}^{{commit}}", full_ref)]);
    let ver_out = run_git_bounded(ver_cmd, GIT_CMD_TIMEOUT).map_err(StoreError::RuleViolation)?;
    if !ver_out.status.success() {
        return Err(StoreError::RuleViolation(format!(
            "Checkpoint tag '{}' does not exist in this repository.",
            tag
        )));
    }

    Ok(tag.to_string())
}

pub(super) fn parse_checkpoints_from_for_each_ref(
    stdout: &str,
    head_hash: Option<&str>,
) -> Vec<GitCheckpoint> {
    let tokens: Vec<&str> = stdout.split('\0').collect();
    let mut checkpoints = Vec::new();
    let mut i = 0usize;
    while i + 4 < tokens.len() {
        let tag_name = tokens[i].trim_start_matches(['\r', '\n']).trim();
        let deref_oid = tokens[i + 1].trim().to_ascii_lowercase();
        let obj_oid = tokens[i + 2].trim().to_ascii_lowercase();
        let creator_date = tokens[i + 3].trim();
        let contents = tokens[i + 4];
        i += 5;

        if tag_name.is_empty() || !tag_name.starts_with(CHECKPOINT_TAG_PREFIX) {
            continue;
        }
        let commit_hash = if !deref_oid.is_empty() {
            deref_oid
        } else {
            obj_oid
        };
        if commit_hash.is_empty() {
            continue;
        }
        let short_hash: String = commit_hash.chars().take(7).collect();
        let meta = parse_checkpoint_tag_message(tag_name, contents, creator_date);
        let is_head = head_hash.is_some_and(|h| h.eq_ignore_ascii_case(&commit_hash));

        checkpoints.push(GitCheckpoint {
            tag_name: tag_name.to_string(),
            label: meta.label,
            note: meta.note,
            commit_hash,
            short_hash,
            created_at: if meta.created_at.is_empty() {
                creator_date.to_string()
            } else {
                meta.created_at
            },
            source: meta.source,
            group_key: meta.group_key,
            relative_path: meta.relative_path,
            is_head,
        });
    }

    // Sort newest first deterministically (RFC3339 timestamps sort lexicographically)
    checkpoints.sort_by(|a, b| {
        b.created_at
            .cmp(&a.created_at)
            .then_with(|| b.tag_name.cmp(&a.tag_name))
    });
    checkpoints
}

fn read_single_checkpoint(
    root: &Path,
    tag_name: &str,
    head_hash: Option<&str>,
) -> Result<GitCheckpoint, StoreError> {
    let mut cmd = make_git_cmd(root);
    cmd.args([
        "for-each-ref",
        "--format=%(refname:short)%00%(*objectname)%00%(objectname)%00%(creatordate:iso-strict)%00%(contents)%00",
        &format!("refs/tags/{}", tag_name),
    ]);
    let out = run_git_bounded(cmd, GIT_CMD_TIMEOUT).map_err(StoreError::RuleViolation)?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(StoreError::RuleViolation(format!(
            "Failed to read checkpoint tag '{}': {}",
            tag_name, stderr
        )));
    }
    let list = parse_checkpoints_from_for_each_ref(&String::from_utf8_lossy(&out.stdout), head_hash);
    list.into_iter().next().ok_or_else(|| {
        StoreError::RuleViolation(format!("Checkpoint tag '{}' could not be parsed.", tag_name))
    })
}

/// List all AmberVein version checkpoints (`refs/tags/ambervein/cp/*`), sorted newest first.
pub fn list_git_checkpoints(
    project: &Project,
    limit: Option<usize>,
) -> Result<GitCheckpointList, StoreError> {
    let root = Path::new(&project.root_path);
    let Some(ctx) = git_repo_context(root) else {
        return Ok(GitCheckpointList {
            is_git_repo: false,
            branch: None,
            head_hash: None,
            head_short: None,
            has_uncommitted_changes: false,
            dirty_file_count: 0,
            checkpoints: Vec::new(),
        });
    };

    let mut status_cmd = make_git_cmd(root);
    status_cmd.args(["status", "--porcelain=v2", "--branch", "-z", "-uall", "--", "."]);
    let status_stdout = run_git_bounded(status_cmd, GIT_CMD_TIMEOUT)
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default();
    let parsed_status = parse_porcelain_v2_z(&status_stdout, &ctx.prefix, &HashMap::new(), &[]);

    let head_hash = read_head_commit_hash(root);
    let head_short = head_hash
        .as_ref()
        .map(|h| h.chars().take(7).collect::<String>());
    let dirty_file_count = parsed_status.files.len();

    let mut ref_cmd = make_git_cmd(root);
    ref_cmd.args([
        "for-each-ref",
        "--sort=-creatordate",
        "--format=%(refname:short)%00%(*objectname)%00%(objectname)%00%(creatordate:iso-strict)%00%(contents)%00",
        "refs/tags/ambervein/cp/*",
    ]);
    let ref_out = run_git_bounded(ref_cmd, GIT_CMD_TIMEOUT).map_err(StoreError::RuleViolation)?;
    if !ref_out.status.success() {
        let stderr = String::from_utf8_lossy(&ref_out.stderr).trim().to_string();
        return Err(StoreError::RuleViolation(format!(
            "Failed to list checkpoints: {}",
            stderr
        )));
    }

    let mut checkpoints =
        parse_checkpoints_from_for_each_ref(&String::from_utf8_lossy(&ref_out.stdout), head_hash.as_deref());
    let capped = limit.unwrap_or(100).clamp(1, 500);
    if checkpoints.len() > capped {
        checkpoints.truncate(capped);
    }

    Ok(GitCheckpointList {
        is_git_repo: true,
        branch: parsed_status.branch,
        head_hash,
        head_short,
        has_uncommitted_changes: dirty_file_count > 0,
        dirty_file_count,
        checkpoints,
    })
}

fn has_staged_changes(
    root: &Path,
    has_head: bool,
    scoped_paths: Option<&[String]>,
) -> Result<bool, StoreError> {
    if has_head {
        let mut cmd = make_git_cmd(root);
        cmd.args(["diff", "--cached", "--quiet", "--"]);
        if let Some(paths) = scoped_paths {
            for p in paths {
                cmd.arg(p);
            }
        } else {
            cmd.arg(".");
        }
        let out = run_git_bounded(cmd, GIT_CMD_TIMEOUT).map_err(StoreError::RuleViolation)?;
        match out.status.code() {
            Some(0) => Ok(false),
            Some(1) => Ok(true),
            _ => {
                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                Err(StoreError::RuleViolation(format!(
                    "Failed to inspect staged changes: {}",
                    stderr
                )))
            }
        }
    } else {
        let mut cmd = make_git_cmd(root);
        cmd.args(["ls-files", "--cached", "--"]);
        if let Some(paths) = scoped_paths {
            for p in paths {
                cmd.arg(p);
            }
        } else {
            cmd.arg(".");
        }
        let out = run_git_bounded(cmd, GIT_CMD_TIMEOUT).map_err(StoreError::RuleViolation)?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(StoreError::RuleViolation(format!(
                "Failed to inspect staged files on unborn HEAD: {}",
                stderr
            )));
        }
        Ok(!out.stdout.is_empty())
    }
}

/// Create an annotated Git checkpoint tag under `ambervein/cp/*`, optionally staging and committing
/// uncommitted changes in project scope after running a read-only large-file safety check.
pub fn create_git_checkpoint(
    project: &Project,
    req: CreateCheckpointReq,
) -> Result<GitCheckpointResult, StoreError> {
    let label = req.label.trim().to_string();
    if label.is_empty() {
        return Err(StoreError::RuleViolation(
            "Checkpoint label cannot be empty.".to_string(),
        ));
    }
    if label.chars().count() > MAX_CHECKPOINT_LABEL_CHARS {
        return Err(StoreError::RuleViolation(format!(
            "Checkpoint label must be {} characters or fewer.",
            MAX_CHECKPOINT_LABEL_CHARS
        )));
    }
    let note = req.note.unwrap_or_default().trim().to_string();
    let source = req.source.unwrap_or(CheckpointSource::Manual);
    let group_key = req
        .group_key
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let relative_path = match req.relative_path {
        Some(ref p) if !p.trim().is_empty() => Some(normalize_rel_path(p)?),
        _ => None,
    };

    let root = Path::new(&project.root_path);
    let Some(ctx) = git_repo_context(root) else {
        return Err(StoreError::RuleViolation(
            "Current project is not a Git repository.".to_string(),
        ));
    };

    let scoped_paths: Option<Vec<String>> = match req.paths {
        Some(list) if !list.is_empty() => {
            let mut normalized = Vec::with_capacity(list.len());
            for p in list {
                normalized.push(normalize_rel_path(&p)?);
            }
            Some(normalized)
        }
        _ => None,
    };

    let mut committed_hash: Option<String> = None;
    let mut large_file_report: Option<GitLargeFileReport> = None;

    // Verify Git author/committer identity upfront so missing identity NEVER leaves the index mutated
    verify_git_identity(root)?;

    if !req.include_uncommitted {
        if !has_valid_head(root) {
            return Err(StoreError::RuleViolation(
                "Repository has no commits yet (unborn HEAD). Enable 'include_uncommitted' to commit current files before creating a checkpoint.".to_string(),
            ));
        }
    } else {
        check_no_in_progress_git_op(root)?;

        // Check for unresolved conflicts in project scope
        let mut status_cmd = make_git_cmd(root);
        status_cmd.args(["status", "--porcelain=v2", "--branch", "-z", "-uall", "--", "."]);
        let status_out =
            run_git_bounded(status_cmd, GIT_CMD_TIMEOUT).map_err(StoreError::RuleViolation)?;
        if !status_out.status.success() {
            let stderr = String::from_utf8_lossy(&status_out.stderr).trim().to_string();
            return Err(StoreError::RuleViolation(format!(
                "Failed to inspect workspace status: {}",
                stderr
            )));
        }
        let parsed = parse_porcelain_v2_z(
            &String::from_utf8_lossy(&status_out.stdout),
            &ctx.prefix,
            &HashMap::new(),
            &[],
        );
        if parsed.files.iter().any(|f| f.kind == GitFileKind::Conflicted) {
            return Err(StoreError::RuleViolation(
                "Cannot create checkpoint while unresolved merge conflicts exist.".to_string(),
            ));
        }

        // Large-file guard before touching Git index
        let report = scan_git_large_files(project, scoped_paths.as_deref(), None)?;
        if report.blocking_count > 0 && !req.allow_large_files {
            let blocking = report.blocking_count;
            return Ok(GitCheckpointResult {
                created: false,
                checkpoint: None,
                committed_hash: None,
                blocked_by_large_files: true,
                large_file_report: Some(report),
                message: format!(
                    "Checkpoint paused: detected {} large file(s) (>= 10 MB) not tracked by Git LFS.",
                    blocking
                ),
            });
        }
        large_file_report = Some(report);

        let had_head = has_valid_head(root);
        // On unborn HEAD, refuse before staging if unrelated entries outside project/scoped paths
        // are already staged in the index, so sibling/unrelated files are never silently committed.
        if !had_head && (!ctx.prefix.is_empty() || scoped_paths.is_some()) {
            let mut ls_cmd = make_git_cmd(&ctx.top_level);
            ls_cmd.args(["ls-files", "--cached", "-z"]);
            let ls_out =
                run_git_bounded(ls_cmd, GIT_CMD_TIMEOUT).map_err(StoreError::RuleViolation)?;
            if ls_out.status.success() {
                let staged_text = String::from_utf8_lossy(&ls_out.stdout);
                for repo_p in staged_text.split('\0').filter(|s| !s.is_empty()) {
                    let in_scope = match strip_repo_prefix(repo_p, &ctx.prefix) {
                        None => false,
                        Some(local_rel) => match &scoped_paths {
                            None => true,
                            Some(paths) => paths
                                .iter()
                                .any(|sp| rel_is_within_path(&local_rel, sp)),
                        },
                    };
                    if !in_scope {
                        return Err(StoreError::RuleViolation(format!(
                            "Cannot create scoped checkpoint on unborn HEAD: unrelated file '{}' is already staged in the Git index. Commit or unstage it first.",
                            repo_p
                        )));
                    }
                }
            }
        }

        let scope_dirty = if let Some(ref paths) = scoped_paths {
            parsed.files.iter().any(|f| {
                paths
                    .iter()
                    .any(|sp| rel_is_within_path(&f.path, sp))
            })
        } else {
            !parsed.files.is_empty()
        };

        if scope_dirty {
            let mut add_cmd = make_git_cmd(root);
            add_cmd.args(["add", "-A", "--"]);
            if let Some(ref paths) = scoped_paths {
                for p in paths {
                    add_cmd.arg(p);
                }
            } else {
                add_cmd.arg(".");
            }
            let add_out =
                run_git_bounded(add_cmd, GIT_CMD_TIMEOUT).map_err(StoreError::RuleViolation)?;
            if !add_out.status.success() {
                let stderr = String::from_utf8_lossy(&add_out.stderr).trim().to_string();
                return Err(StoreError::RuleViolation(format!(
                    "Failed to stage files for checkpoint: {}",
                    stderr
                )));
            }
        }

        if has_staged_changes(root, had_head, scoped_paths.as_deref())? {
            let mut commit_msg = format!("checkpoint: {}\n", label);
            if !note.is_empty() {
                commit_msg.push('\n');
                commit_msg.push_str(&note);
                commit_msg.push('\n');
            }
            let mut commit_cmd = make_git_cmd(root);
            commit_cmd.args(["commit", "--cleanup=verbatim", "-F", "-"]);
            if had_head {
                if let Some(ref paths) = scoped_paths {
                    commit_cmd.arg("--");
                    for p in paths {
                        commit_cmd.arg(p);
                    }
                } else if !ctx.prefix.is_empty() {
                    commit_cmd.args(["--", "."]);
                }
            }
            let commit_out =
                run_git_bounded_with_stdin(commit_cmd, commit_msg.as_bytes(), GIT_CMD_TIMEOUT)
                    .map_err(StoreError::RuleViolation)?;
            if !commit_out.status.success() {
                let stderr = String::from_utf8_lossy(&commit_out.stderr).trim().to_string();
                if is_git_identity_error(&stderr) {
                    return Err(git_identity_error());
                }
                return Err(StoreError::RuleViolation(format!(
                    "Failed to commit checkpoint changes: {}",
                    stderr
                )));
            }
            committed_hash = read_head_commit_hash(root);
        } else if !had_head {
            return Err(StoreError::RuleViolation(
                "Repository has no files to commit and no existing commits (unborn HEAD). Add at least one file before creating a checkpoint.".to_string(),
            ));
        }
    }

    let head_hash = read_head_commit_hash(root).ok_or_else(|| {
        StoreError::RuleViolation("Unable to resolve HEAD commit for checkpoint tag.".to_string())
    })?;
    let now = Utc::now();
    let created_at = now.to_rfc3339();
    let tag_name = build_unique_checkpoint_tag_name(root, &label, now);
    let meta = CheckpointTagMeta {
        version: 1,
        label: label.clone(),
        note: note.clone(),
        source,
        group_key: group_key.clone(),
        relative_path: relative_path.clone(),
        created_at: created_at.clone(),
    };
    let tag_message = format_checkpoint_tag_message(&meta)?;

    let mut tag_cmd = make_git_cmd(root);
    tag_cmd.args(["tag", "-a", "--cleanup=verbatim", &tag_name, "-F", "-", "HEAD"]);
    let tag_out = run_git_bounded_with_stdin(tag_cmd, tag_message.as_bytes(), GIT_CMD_TIMEOUT)
        .map_err(StoreError::RuleViolation)?;
    if !tag_out.status.success() {
        let stderr = String::from_utf8_lossy(&tag_out.stderr).trim().to_string();
        if is_git_identity_error(&stderr) {
            return Err(git_identity_error());
        }
        return Err(StoreError::RuleViolation(format!(
            "Failed to create checkpoint tag '{}': {}",
            tag_name, stderr
        )));
    }

    let short_hash: String = head_hash.chars().take(7).collect();
    let cp = GitCheckpoint {
        tag_name,
        label: label.clone(),
        note,
        commit_hash: head_hash,
        short_hash,
        created_at,
        source,
        group_key,
        relative_path,
        is_head: true,
    };

    let message = if committed_hash.is_some() {
        format!("Saved current changes and created checkpoint '{}'.", label)
    } else {
        format!("Created checkpoint '{}' at current HEAD.", label)
    };

    Ok(GitCheckpointResult {
        created: true,
        checkpoint: Some(cp),
        committed_hash,
        blocked_by_large_files: false,
        large_file_report,
        message,
    })
}

/// Restore a checkpoint either across the project workspace (non-detached forward commit)
/// or for a single file into the working tree without auto-committing.
pub fn restore_git_checkpoint(
    project: &Project,
    req: RestoreCheckpointReq,
) -> Result<GitRestoreCheckpointResult, StoreError> {
    let root = Path::new(&project.root_path);
    let Some(ctx) = git_repo_context(root) else {
        return Err(StoreError::RuleViolation(
            "Current project is not a Git repository.".to_string(),
        ));
    };

    check_no_in_progress_git_op(root)?;
    let tag_name = validate_checkpoint_tag_name(root, &req.tag_name)?;
    let head_hash_before = read_head_commit_hash(root);
    let cp = read_single_checkpoint(root, &tag_name, head_hash_before.as_deref())?;

    match req.mode {
        CheckpointRestoreMode::Workspace => {
            // Reject unborn or detached HEAD
            let mut sym_cmd = make_git_cmd(root);
            sym_cmd.args(["symbolic-ref", "--short", "-q", "HEAD"]);
            let sym_out =
                run_git_bounded(sym_cmd, GIT_CMD_TIMEOUT).map_err(StoreError::RuleViolation)?;
            if !sym_out.status.success() || !has_valid_head(root) {
                return Err(StoreError::RuleViolation(
                    "Cannot restore workspace while HEAD is detached or unborn. Switch to a branch first.".to_string(),
                ));
            }

            let mut status_cmd = make_git_cmd(root);
            status_cmd.args(["status", "--porcelain=v2", "--branch", "-z", "-uall", "--", "."]);
            let status_out =
                run_git_bounded(status_cmd, GIT_CMD_TIMEOUT).map_err(StoreError::RuleViolation)?;
            if !status_out.status.success() {
                let stderr = String::from_utf8_lossy(&status_out.stderr).trim().to_string();
                return Err(StoreError::RuleViolation(format!(
                    "Failed to inspect workspace status before restore: {}",
                    stderr
                )));
            }
            let parsed = parse_porcelain_v2_z(
                &String::from_utf8_lossy(&status_out.stdout),
                &ctx.prefix,
                &HashMap::new(),
                &[],
            );
            if parsed.files.iter().any(|f| f.kind == GitFileKind::Conflicted) {
                return Err(StoreError::RuleViolation(
                    "Cannot restore checkpoint while unresolved merge conflicts exist.".to_string(),
                ));
            }

            let dirty_file_count = parsed.files.len();
            if dirty_file_count > 0 && !req.backup_dirty_first {
                return Ok(GitRestoreCheckpointResult {
                    restored: false,
                    requires_clean_or_backup: true,
                    dirty_file_count,
                    backup_checkpoint: None,
                    blocked_by_large_files: false,
                    large_file_report: None,
                    restored_commit_hash: None,
                    already_at_checkpoint: false,
                    message: format!(
                        "Workspace has {} uncommitted change(s). Enable auto-backup or clean changes before restoring.",
                        dirty_file_count
                    ),
                });
            }

            let mut backup_checkpoint: Option<GitCheckpoint> = None;
            if dirty_file_count > 0 && req.backup_dirty_first {
                let backup_label = {
                    let prefix = "Auto-backup before restoring ";
                    let max_label_len = MAX_CHECKPOINT_LABEL_CHARS.saturating_sub(prefix.chars().count());
                    let short_cp: String = cp.label.chars().take(max_label_len).collect();
                    format!("{}{}", prefix, short_cp)
                };
                let backup_res = create_git_checkpoint(
                    project,
                    CreateCheckpointReq {
                        label: backup_label,
                        note: Some(format!(
                            "Automatic safety backup before restoring checkpoint '{}' ({})",
                            cp.label, cp.tag_name
                        )),
                        include_uncommitted: true,
                        paths: None,
                        source: Some(CheckpointSource::AutoBackup),
                        group_key: None,
                        relative_path: None,
                        allow_large_files: req.allow_large_files_in_backup,
                    },
                )?;
                if backup_res.blocked_by_large_files {
                    return Ok(GitRestoreCheckpointResult {
                        restored: false,
                        requires_clean_or_backup: false,
                        dirty_file_count,
                        backup_checkpoint: None,
                        blocked_by_large_files: true,
                        large_file_report: backup_res.large_file_report,
                        restored_commit_hash: None,
                        already_at_checkpoint: false,
                        message: backup_res.message,
                    });
                }
                backup_checkpoint = backup_res.checkpoint;
            }

            let full_tag_ref = format!("refs/tags/{}", tag_name);
            let commit_msg = format!(
                "Restore checkpoint: {}\n\nRestored workspace state from tag {}",
                cp.label, cp.tag_name
            );

            if ctx.prefix.is_empty() {
                let tag_tree = resolve_tree_oid(root, &format!("{}^{{tree}}", full_tag_ref))
                    .ok_or_else(|| {
                        StoreError::RuleViolation(format!(
                            "Failed to resolve tree for checkpoint '{}'.",
                            tag_name
                        ))
                    })?;
                let head_tree = resolve_tree_oid(root, "HEAD^{tree}").ok_or_else(|| {
                    StoreError::RuleViolation("Failed to resolve HEAD tree.".to_string())
                })?;

                if tag_tree == head_tree {
                    return Ok(GitRestoreCheckpointResult {
                        restored: true,
                        requires_clean_or_backup: false,
                        dirty_file_count: 0,
                        backup_checkpoint,
                        blocked_by_large_files: false,
                        large_file_report: None,
                        restored_commit_hash: read_head_commit_hash(root),
                        already_at_checkpoint: true,
                        message: format!(
                            "Workspace is already identical to checkpoint '{}'.",
                            cp.label
                        ),
                    });
                }

                verify_git_identity(root)?;

                let current_head = read_head_commit_hash(root).ok_or_else(|| {
                    StoreError::RuleViolation("Unable to resolve current HEAD.".to_string())
                })?;
                let mut ct_cmd = make_git_cmd(&ctx.top_level);
                ct_cmd.args(["commit-tree", &tag_tree, "-p", &current_head]);
                let ct_out = run_git_bounded_with_stdin(
                    ct_cmd,
                    commit_msg.as_bytes(),
                    GIT_CMD_TIMEOUT,
                )
                .map_err(StoreError::RuleViolation)?;
                if !ct_out.status.success() {
                    let stderr = String::from_utf8_lossy(&ct_out.stderr).trim().to_string();
                    if is_git_identity_error(&stderr) {
                        return Err(git_identity_error());
                    }
                    return Err(StoreError::RuleViolation(format!(
                        "Failed to create forward restore commit: {}",
                        stderr
                    )));
                }
                let new_commit = String::from_utf8_lossy(&ct_out.stdout).trim().to_string();

                check_restore_disk_collisions(root, &ctx.prefix, &new_commit)?;

                let mut ff_cmd = make_git_cmd(&ctx.top_level);
                ff_cmd.args(["merge", "--ff-only", &new_commit]);
                let ff_out =
                    run_git_bounded(ff_cmd, GIT_CMD_TIMEOUT).map_err(StoreError::RuleViolation)?;
                if !ff_out.status.success() {
                    let stderr = String::from_utf8_lossy(&ff_out.stderr).trim().to_string();
                    return Err(StoreError::RuleViolation(format!(
                        "Failed to fast-forward workspace to restored checkpoint: {}",
                        stderr
                    )));
                }

                Ok(GitRestoreCheckpointResult {
                    restored: true,
                    requires_clean_or_backup: false,
                    dirty_file_count: 0,
                    backup_checkpoint,
                    blocked_by_large_files: false,
                    large_file_report: None,
                    restored_commit_hash: Some(new_commit),
                    already_at_checkpoint: false,
                    message: format!(
                        "Restored workspace to checkpoint '{}' without detaching HEAD.",
                        cp.label
                    ),
                })
            } else {
                // Atomic monorepo subdirectory restore via isolated temporary GIT_INDEX_FILE
                let prefix_no_slash = ctx.prefix.trim_end_matches('/');
                let tag_subtree = resolve_tree_oid(
                    root,
                    &format!("{}:{}", full_tag_ref, prefix_no_slash),
                )
                .ok_or_else(|| {
                    StoreError::RuleViolation(format!(
                        "Checkpoint '{}' does not contain project directory '{}'. Refusing to wipe project subtree.",
                        cp.label, prefix_no_slash
                    ))
                })?;
                let head_subtree = resolve_tree_oid(root, &format!("HEAD:{}", prefix_no_slash));
                if head_subtree.as_deref() == Some(tag_subtree.as_str()) {
                    return Ok(GitRestoreCheckpointResult {
                        restored: true,
                        requires_clean_or_backup: false,
                        dirty_file_count: 0,
                        backup_checkpoint,
                        blocked_by_large_files: false,
                        large_file_report: None,
                        restored_commit_hash: read_head_commit_hash(root),
                        already_at_checkpoint: true,
                        message: format!(
                            "Project subtree is already identical to checkpoint '{}'.",
                            cp.label
                        ),
                    });
                }

                verify_git_identity(root)?;

                let current_head = read_head_commit_hash(root).ok_or_else(|| {
                    StoreError::RuleViolation("Unable to resolve current HEAD.".to_string())
                })?;

                let new_root_tree = {
                    let temp_index = TempGitIndexFile::new();

                    // 1. Seed temp index with full HEAD tree (preserves all monorepo siblings)
                    let mut rt_head = make_git_cmd(&ctx.top_level);
                    rt_head.env("GIT_INDEX_FILE", &temp_index.path);
                    rt_head.args(["read-tree", "HEAD"]);
                    let rt_head_out = run_git_bounded(rt_head, GIT_CMD_TIMEOUT)
                        .map_err(StoreError::RuleViolation)?;
                    if !rt_head_out.status.success() {
                        let stderr =
                            String::from_utf8_lossy(&rt_head_out.stderr).trim().to_string();
                        return Err(StoreError::RuleViolation(format!(
                            "Failed to read HEAD tree into temporary index: {}",
                            stderr
                        )));
                    }

                    // 2. Remove current project subtree entries in temp index only
                    let mut rm_cached = make_git_cmd(&ctx.top_level);
                    rm_cached.env("GIT_INDEX_FILE", &temp_index.path);
                    rm_cached.args([
                        "rm",
                        "--cached",
                        "-rf",
                        "--ignore-unmatch",
                        "--",
                        prefix_no_slash,
                    ]);
                    let rm_out = run_git_bounded(rm_cached, GIT_CMD_TIMEOUT)
                        .map_err(StoreError::RuleViolation)?;
                    if !rm_out.status.success() {
                        let stderr = String::from_utf8_lossy(&rm_out.stderr).trim().to_string();
                        return Err(StoreError::RuleViolation(format!(
                            "Failed to clear project subtree in temporary index: {}",
                            stderr
                        )));
                    }

                    // 3. Graft checkpoint subtree at `<prefix_no_slash>/` in temp index only
                    let mut rt_sub = make_git_cmd(&ctx.top_level);
                    rt_sub.env("GIT_INDEX_FILE", &temp_index.path);
                    rt_sub.args([
                        "read-tree",
                        &format!("--prefix={}/", prefix_no_slash),
                        &tag_subtree,
                    ]);
                    let rt_sub_out = run_git_bounded(rt_sub, GIT_CMD_TIMEOUT)
                        .map_err(StoreError::RuleViolation)?;
                    if !rt_sub_out.status.success() {
                        let stderr =
                            String::from_utf8_lossy(&rt_sub_out.stderr).trim().to_string();
                        return Err(StoreError::RuleViolation(format!(
                            "Failed to splice checkpoint subtree into temporary index: {}",
                            stderr
                        )));
                    }

                    // 4. Write new merged root tree object
                    let mut wt_cmd = make_git_cmd(&ctx.top_level);
                    wt_cmd.env("GIT_INDEX_FILE", &temp_index.path);
                    wt_cmd.args(["write-tree"]);
                    let wt_out = run_git_bounded(wt_cmd, GIT_CMD_TIMEOUT)
                        .map_err(StoreError::RuleViolation)?;
                    if !wt_out.status.success() {
                        let stderr = String::from_utf8_lossy(&wt_out.stderr).trim().to_string();
                        return Err(StoreError::RuleViolation(format!(
                            "Failed to write restored monorepo tree: {}",
                            stderr
                        )));
                    }
                    String::from_utf8_lossy(&wt_out.stdout).trim().to_string()
                };

                // 5. Create forward restore commit on top of HEAD
                let mut ct_cmd = make_git_cmd(&ctx.top_level);
                ct_cmd.args(["commit-tree", &new_root_tree, "-p", &current_head]);
                let ct_out = run_git_bounded_with_stdin(
                    ct_cmd,
                    commit_msg.as_bytes(),
                    GIT_CMD_TIMEOUT,
                )
                .map_err(StoreError::RuleViolation)?;
                if !ct_out.status.success() {
                    let stderr = String::from_utf8_lossy(&ct_out.stderr).trim().to_string();
                    if is_git_identity_error(&stderr) {
                        return Err(git_identity_error());
                    }
                    return Err(StoreError::RuleViolation(format!(
                        "Failed to create forward monorepo restore commit: {}",
                        stderr
                    )));
                }
                let new_commit = String::from_utf8_lossy(&ct_out.stdout).trim().to_string();

                // Preflight check: refuse to overwrite colliding untracked/ignored files in project subtree
                check_restore_disk_collisions(root, &ctx.prefix, &new_commit)?;

                // 6. Atomically fast-forward working tree & index
                let mut ff_cmd = make_git_cmd(&ctx.top_level);
                ff_cmd.args(["merge", "--ff-only", &new_commit]);
                let ff_out =
                    run_git_bounded(ff_cmd, GIT_CMD_TIMEOUT).map_err(StoreError::RuleViolation)?;
                if !ff_out.status.success() {
                    let stderr = String::from_utf8_lossy(&ff_out.stderr).trim().to_string();
                    return Err(StoreError::RuleViolation(format!(
                        "Failed to fast-forward monorepo subtree to restored checkpoint: {}",
                        stderr
                    )));
                }

                Ok(GitRestoreCheckpointResult {
                    restored: true,
                    requires_clean_or_backup: false,
                    dirty_file_count: 0,
                    backup_checkpoint,
                    blocked_by_large_files: false,
                    large_file_report: None,
                    restored_commit_hash: Some(new_commit),
                    already_at_checkpoint: false,
                    message: format!(
                        "Restored project subtree to checkpoint '{}' without detaching HEAD.",
                        cp.label
                    ),
                })
            }
        }
        CheckpointRestoreMode::File => {
            let raw_target = req
                .relative_path
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or(cp.relative_path.as_deref())
                .ok_or_else(|| {
                    StoreError::RuleViolation(
                        "No target file path specified for single-file checkpoint restore."
                            .to_string(),
                    )
                })?;
            let norm = normalize_rel_path(raw_target)?;
            let repo_path = to_repo_path(&norm, &ctx.prefix);
            let full_tag_ref = format!("refs/tags/{}", tag_name);

            // Verify target path in the checkpoint tag is a regular file (100644 or 100755), rejecting symlinks/trees
            let mut ls_cmd = make_git_cmd(&ctx.top_level);
            ls_cmd.args(["ls-tree", "-z", &full_tag_ref, "--", &repo_path]);
            let ls_out =
                run_git_bounded(ls_cmd, GIT_CMD_TIMEOUT).map_err(StoreError::RuleViolation)?;
            let ls_stdout = String::from_utf8_lossy(&ls_out.stdout);
            let is_regular_blob = ls_out.status.success()
                && ls_stdout.split('\0').any(|entry| {
                    let Some((meta_part, path_part)) = entry.split_once('\t') else {
                        return false;
                    };
                    if !rel_eq_paths(&path_part.replace('\\', "/"), &repo_path) {
                        return false;
                    }
                    let mut cols = meta_part.split_whitespace();
                    let mode = cols.next().unwrap_or("");
                    let ty = cols.next().unwrap_or("");
                    ty == "blob" && (mode == "100644" || mode == "100755")
                });
            if !is_regular_blob {
                return Err(StoreError::RuleViolation(format!(
                    "File '{}' does not exist as a regular file in checkpoint '{}' (symlinks and directories cannot be restored in file mode).",
                    norm, cp.label
                )));
            }

            // Refuse if current path on disk is a directory or symlink (or blocked by non-dir ancestor)
            let abs = root.join(&norm);
            let exists_on_disk = match fs::symlink_metadata(&abs) {
                Ok(meta) => {
                    if meta.file_type().is_symlink() {
                        return Err(StoreError::RuleViolation(format!(
                            "Cannot restore '{}': a symlink currently exists at this path on disk. Remove or move it manually first.",
                            norm
                        )));
                    }
                    if meta.is_dir() {
                        return Err(StoreError::RuleViolation(format!(
                            "Cannot restore '{}': a directory currently exists at this path on disk. Remove or move it manually first.",
                            norm
                        )));
                    }
                    resolve_node_path(project, &norm).map_err(|_| {
                        StoreError::RuleViolation(format!("Path escapes project root: {}", norm))
                    })?;
                    true
                }
                Err(_) => false,
            };

            let mut cur_anc = norm.as_str();
            while let Some(idx) = cur_anc.rfind('/') {
                cur_anc = &cur_anc[..idx];
                if cur_anc.is_empty() {
                    break;
                }
                if let Ok(anc_meta) = fs::symlink_metadata(root.join(cur_anc)) {
                    if anc_meta.file_type().is_symlink() || !anc_meta.is_dir() {
                        return Err(StoreError::RuleViolation(format!(
                            "Cannot restore '{}': path component '{}' is not a regular directory.",
                            norm, cur_anc
                        )));
                    }
                }
            }

            let st = inspect_single_file_git_status(root, &ctx.prefix, &norm);
            if st.is_conflicted {
                return Err(StoreError::RuleViolation(format!(
                    "File '{}' has unresolved merge conflicts; resolve them before restoring.",
                    norm
                )));
            }

            // Guard against silently overwriting an untracked `.gitignore`-ignored local file
            if exists_on_disk {
                let mut ign_cmd = make_git_cmd(root);
                ign_cmd.args([
                    "status",
                    "--porcelain=v2",
                    "--ignored=matching",
                    "-z",
                    "-uall",
                    "--",
                    &norm,
                ]);
                let is_ignored_on_disk = run_git_bounded(ign_cmd, GIT_CMD_TIMEOUT)
                    .ok()
                    .filter(|o| o.status.success())
                    .map(|o| {
                        let out_s = String::from_utf8_lossy(&o.stdout);
                        out_s.split('\0').any(|tok| tok.starts_with("! "))
                    })
                    .unwrap_or(false);
                let untracked_hidden = !is_path_in_index(root, &norm)
                    && !st.is_untracked
                    && !st.has_staged
                    && !st.has_unstaged;
                if is_ignored_on_disk || untracked_hidden {
                    return Err(StoreError::RuleViolation(format!(
                        "Cannot restore '{}': an untracked git-ignored local file exists at this path. Move or remove it manually to avoid data loss.",
                        norm
                    )));
                }
            }
            let file_dirty = st.has_staged || st.has_unstaged || st.is_untracked || st.is_deleted;
            if file_dirty && !req.backup_dirty_first {
                return Ok(GitRestoreCheckpointResult {
                    restored: false,
                    requires_clean_or_backup: true,
                    dirty_file_count: 1,
                    backup_checkpoint: None,
                    blocked_by_large_files: false,
                    large_file_report: None,
                    restored_commit_hash: None,
                    already_at_checkpoint: false,
                    message: format!(
                        "File '{}' has uncommitted changes. Enable auto-backup before restoring it.",
                        norm
                    ),
                });
            }

            let mut backup_checkpoint: Option<GitCheckpoint> = None;
            if file_dirty && req.backup_dirty_first {
                let backup_label = {
                    let prefix = "Auto-backup file before restoring ";
                    let max_len = MAX_CHECKPOINT_LABEL_CHARS.saturating_sub(prefix.chars().count());
                    let short_cp: String = cp.label.chars().take(max_len).collect();
                    format!("{}{}", prefix, short_cp)
                };
                let backup_res = create_git_checkpoint(
                    project,
                    CreateCheckpointReq {
                        label: backup_label,
                        note: Some(format!(
                            "Automatic safety backup of '{}' before restoring from checkpoint '{}'",
                            norm, cp.tag_name
                        )),
                        include_uncommitted: true,
                        paths: Some(vec![norm.clone()]),
                        source: Some(CheckpointSource::AutoBackup),
                        group_key: None,
                        relative_path: Some(norm.clone()),
                        allow_large_files: req.allow_large_files_in_backup,
                    },
                )?;
                if backup_res.blocked_by_large_files {
                    return Ok(GitRestoreCheckpointResult {
                        restored: false,
                        requires_clean_or_backup: false,
                        dirty_file_count: 1,
                        backup_checkpoint: None,
                        blocked_by_large_files: true,
                        large_file_report: backup_res.large_file_report,
                        restored_commit_hash: None,
                        already_at_checkpoint: false,
                        message: backup_res.message,
                    });
                }
                backup_checkpoint = backup_res.checkpoint;
            }

            let mut rest_cmd = make_git_cmd(root);
            rest_cmd.args(["restore", "--source", &full_tag_ref, "--worktree", "--", &norm]);
            let rest_out =
                run_git_bounded(rest_cmd, GIT_CMD_TIMEOUT).map_err(StoreError::RuleViolation)?;
            if !rest_out.status.success() {
                let stderr = String::from_utf8_lossy(&rest_out.stderr).trim().to_string();
                return Err(StoreError::RuleViolation(format!(
                    "Failed to restore file '{}' from checkpoint '{}': {}",
                    norm, cp.label, stderr
                )));
            }

            Ok(GitRestoreCheckpointResult {
                restored: true,
                requires_clean_or_backup: false,
                dirty_file_count: 0,
                backup_checkpoint,
                blocked_by_large_files: false,
                large_file_report: None,
                restored_commit_hash: Some(cp.commit_hash),
                already_at_checkpoint: false,
                message: format!(
                    "Restored '{}' from checkpoint '{}' into the working tree (uncommitted).",
                    norm, cp.label
                ),
            })
        }
    }
}

/// Delete an AmberVein checkpoint tag. Strictly rejects any tag outside `ambervein/cp/`.
pub fn delete_git_checkpoint(project: &Project, tag_name: &str) -> Result<(), StoreError> {
    let root = Path::new(&project.root_path);
    let Some(_) = git_repo_context(root) else {
        return Err(StoreError::RuleViolation(
            "Current project is not a Git repository.".to_string(),
        ));
    };
    let valid_tag = validate_checkpoint_tag_name(root, tag_name)?;
    let mut cmd = make_git_cmd(root);
    cmd.args(["tag", "-d", "--", &valid_tag]);
    let out = run_git_bounded(cmd, GIT_CMD_TIMEOUT).map_err(StoreError::RuleViolation)?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(StoreError::RuleViolation(format!(
            "Failed to delete checkpoint tag '{}': {}",
            valid_tag, stderr
        )));
    }
    Ok(())
}
