use super::checkpoints::{parse_checkpoints_from_for_each_ref, CheckpointSource};
use super::cmd::{
    git_repo_context, has_valid_head, read_current_branch_name, run_git_bounded,
    run_git_bounded_with_stdin, strip_repo_prefix, validate_commit_hash, GIT_CMD_TIMEOUT,
};
use super::make_git_cmd;
use crate::git_store::{
    parse_project_from_git_store_blobs, TRACKED_FILES as GIT_STORE_TRACKED_FILES,
};
use crate::models::{IdeSyncConfig, Project, ProjectScanResult, StageStatus, TodoStatus};
use crate::scanner::{build_virtual_scan_from_entries_with_locale, VirtualGitTreeEntry};
use crate::store::StoreError;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

const MAX_TIME_MACHINE_TREE_ENTRIES: usize = 12_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitTimeMachineCheckpointBadge {
    pub tag_name: String,
    pub label: String,
    pub source: CheckpointSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relative_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitTimeMachineFrameMeta {
    pub hash: String,
    pub short_hash: String,
    pub subject: String,
    pub author: String,
    pub authored_at: String,
    pub file_count: usize,
    pub has_ambervein_snapshot: bool,
    pub ambervein_changed: bool,
    #[serde(default)]
    pub checkpoints: Vec<GitTimeMachineCheckpointBadge>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitTimeMachineIndex {
    pub is_git_repo: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    pub total_loaded: usize,
    pub has_more: bool,
    pub ambervein_frame_count: usize,
    pub checkpoint_frame_count: usize,
    pub frames: Vec<GitTimeMachineFrameMeta>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimeMachineStageBrief {
    pub id: String,
    pub name: String,
    pub status: StageStatus,
    pub progress: u8,
    pub color: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimeMachineFrameSummary {
    pub total_files: usize,
    pub total_dirs: usize,
    pub aliased_node_count: usize,
    pub final_version_count: usize,
    pub stage_count: usize,
    pub completed_stage_count: usize,
    pub avg_stage_progress: u8,
    pub stages: Vec<TimeMachineStageBrief>,
    pub todo_done_count: usize,
    pub todo_total_count: usize,
    pub review_count: usize,
    pub has_ambervein_snapshot: bool,
    pub tree_truncated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot_warning: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitTimeMachineSnapshot {
    pub hash: String,
    pub short_hash: String,
    pub subject: String,
    pub author: String,
    pub authored_at: String,
    #[serde(default)]
    pub checkpoints: Vec<GitTimeMachineCheckpointBadge>,
    pub summary: TimeMachineFrameSummary,
    pub scan: ProjectScanResult,
}

fn is_ambervein_local_path(local_rel: &str) -> bool {
    const PREFIX: &str = ".ambervein/";
    local_rel.eq_ignore_ascii_case(".ambervein")
        || local_rel
            .get(..PREFIX.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(PREFIX))
}

fn build_fallback_historical_project(base_project: &Project) -> Project {
    Project {
        id: base_project.id.clone(),
        name: base_project.name.clone(),
        root_path: base_project.root_path.clone(),
        template_id: base_project.template_id.clone(),
        description: base_project.description.clone(),
        created_at: base_project.created_at.clone(),
        updated_at: base_project.updated_at.clone(),
        ignore_patterns: base_project.ignore_patterns.clone(),
        stages: Vec::new(),
        reviews: Vec::new(),
        todos: Vec::new(),
        version_finals: HashMap::new(),
        node_stage_links: HashMap::new(),
        node_notes: HashMap::new(),
        custom_fields: HashMap::new(),
        node_parent_overrides: HashMap::new(),
        node_orders: HashMap::new(),
        human_locked_nodes: Vec::new(),
        change_notices: Vec::new(),
        node_aliases: HashMap::new(),
        virtual_nodes: Vec::new(),
        hidden_nodes: Vec::new(),
        node_links: Vec::new(),
        node_colors: HashMap::new(),
        node_triage: HashMap::new(),
        node_roles: HashMap::new(),
        sub_canvases: Vec::new(),
        arch_guardrails: Vec::new(),
        causal_veins: Vec::new(),
        guardrail_changelog: Vec::new(),
        ide_sync: IdeSyncConfig::default(),
        alias_language: base_project.alias_language.clone(),
        git_sync_enabled: base_project.git_sync_enabled,
    }
}

fn collect_checkpoint_badges_by_commit(
    root: &Path,
) -> HashMap<String, Vec<GitTimeMachineCheckpointBadge>> {
    let mut map: HashMap<String, Vec<GitTimeMachineCheckpointBadge>> = HashMap::new();
    let mut ref_cmd = make_git_cmd(root);
    ref_cmd.args([
        "for-each-ref",
        "--sort=-creatordate",
        "--format=%(refname:short)%00%(*objectname)%00%(objectname)%00%(creatordate:iso-strict)%00%(contents)%00",
        "refs/tags/ambervein/cp/*",
    ]);
    let Ok(ref_out) = run_git_bounded(ref_cmd, GIT_CMD_TIMEOUT) else {
        return map;
    };
    if !ref_out.status.success() {
        return map;
    }
    let checkpoints =
        parse_checkpoints_from_for_each_ref(&String::from_utf8_lossy(&ref_out.stdout), None);
    for cp in checkpoints {
        let key = cp.commit_hash.to_ascii_lowercase();
        map.entry(key)
            .or_default()
            .push(GitTimeMachineCheckpointBadge {
                tag_name: cp.tag_name,
                label: cp.label,
                source: cp.source,
                relative_path: cp.relative_path,
            });
    }
    map
}

fn parse_cat_file_batch_blobs(
    stdout: &[u8],
    requested_names: &[&str],
) -> BTreeMap<String, Vec<u8>> {
    let mut blobs = BTreeMap::new();
    let mut pos = 0usize;

    for &fname in requested_names {
        if pos >= stdout.len() {
            break;
        }
        let Some(nl_rel) = stdout[pos..].iter().position(|&b| b == b'\n') else {
            break;
        };
        let header_bytes = &stdout[pos..pos + nl_rel];
        pos += nl_rel + 1;

        let header = String::from_utf8_lossy(header_bytes)
            .trim_end_matches('\r')
            .to_string();
        if header.ends_with(" missing") || header.ends_with(" ambiguous") {
            continue;
        }
        let parts: Vec<&str> = header.split_whitespace().collect();
        if parts.len() < 3 {
            break;
        }
        let obj_type = parts[1];
        let Ok(size) = parts[2].parse::<usize>() else {
            break;
        };
        if pos.saturating_add(size) > stdout.len() {
            break;
        }
        if obj_type == "blob" {
            blobs.insert(fname.to_string(), stdout[pos..pos + size].to_vec());
        }
        pos += size;
        if pos < stdout.len() && stdout[pos] == b'\n' {
            pos += 1;
        }
    }

    blobs
}

/// Pure read-only Canvas Time Machine index: lists commits scoped to `project.root_path`
/// in chronological oldest -> newest order, batch-checks `.ambervein/project.json` presence
/// in a single `git cat-file --batch-check` call, and attaches Step 5 checkpoint badges.
/// Never touches the working tree or Git index.
pub fn list_git_time_machine_frames(
    project: &Project,
    limit: Option<usize>,
) -> Result<GitTimeMachineIndex, StoreError> {
    let root = Path::new(&project.root_path);
    let Some(ctx) = git_repo_context(root) else {
        return Ok(GitTimeMachineIndex {
            is_git_repo: false,
            branch: None,
            total_loaded: 0,
            has_more: false,
            ambervein_frame_count: 0,
            checkpoint_frame_count: 0,
            frames: Vec::new(),
        });
    };

    let branch = read_current_branch_name(root);
    if !has_valid_head(root) {
        return Ok(GitTimeMachineIndex {
            is_git_repo: true,
            branch,
            total_loaded: 0,
            has_more: false,
            ambervein_frame_count: 0,
            checkpoint_frame_count: 0,
            frames: Vec::new(),
        });
    }

    let capped_limit = limit.unwrap_or(60).clamp(1, 200);
    let fetch_count = capped_limit + 1;

    let mut log_cmd = make_git_cmd(root);
    log_cmd.args([
        "-c",
        "core.quotepath=false",
        "log",
        "-n",
        &fetch_count.to_string(),
        "--name-only",
        "--format=%x1e%H%x1f%h%x1f%s%x1f%an%x1f%aI%x1f",
        "--",
        ".",
    ]);

    let out = run_git_bounded(log_cmd, GIT_CMD_TIMEOUT).map_err(StoreError::RuleViolation)?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(StoreError::RuleViolation(format!(
            "Failed to read Git commit history for Time Machine: {}",
            stderr
        )));
    }

    let raw = String::from_utf8_lossy(&out.stdout);
    let mut raw_records: Vec<&str> = raw
        .split('\x1e')
        .map(|rec| rec.trim_start_matches(['\r', '\n']))
        .filter(|rec| !rec.is_empty())
        .collect();
    // If stdout hit the byte cap, drop the potentially partial trailing commit record
    if out.stdout_truncated && !raw_records.is_empty() {
        raw_records.pop();
    }

    let mut frames: Vec<GitTimeMachineFrameMeta> = Vec::new();
    for trimmed_rec in raw_records {
        let mut parts = trimmed_rec.splitn(6, '\x1f');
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
        let author = parts.next().unwrap_or("").trim().to_string();
        let authored_at = parts.next().unwrap_or("").trim().to_string();
        let files_tail = parts.next().unwrap_or("");

        let mut file_count = 0usize;
        let mut ambervein_changed = false;
        for line in files_tail.lines() {
            let f = line.trim();
            if f.is_empty() {
                continue;
            }
            let Some(local) = strip_repo_prefix(f, &ctx.prefix) else {
                continue;
            };
            file_count += 1;
            if is_ambervein_local_path(&local) {
                ambervein_changed = true;
            }
        }

        frames.push(GitTimeMachineFrameMeta {
            hash,
            short_hash,
            subject,
            author,
            authored_at,
            file_count,
            has_ambervein_snapshot: false,
            ambervein_changed,
            checkpoints: Vec::new(),
        });
    }

    let has_more = frames.len() > capped_limit || out.stdout_truncated;
    if frames.len() > capped_limit {
        frames.truncate(capped_limit);
    }

    // Reverse into chronological oldest -> newest order for natural growth playback
    frames.reverse();

    // Batch-check `<hash>:<prefix>.ambervein/project.json` in a SINGLE `git cat-file` call
    if !frames.is_empty() {
        let mut stdin_buf = String::with_capacity(frames.len() * 72);
        for frame in &frames {
            stdin_buf.push_str(&frame.hash);
            stdin_buf.push(':');
            stdin_buf.push_str(&ctx.prefix);
            stdin_buf.push_str(".ambervein/project.json\n");
        }
        let mut check_cmd = make_git_cmd(&ctx.top_level);
        check_cmd.args(["cat-file", "--batch-check=%(objecttype)"]);
        if let Ok(check_out) =
            run_git_bounded_with_stdin(check_cmd, stdin_buf.as_bytes(), GIT_CMD_TIMEOUT)
        {
            if check_out.status.success() {
                let text = String::from_utf8_lossy(&check_out.stdout);
                for (frame, line) in frames.iter_mut().zip(text.lines()) {
                    frame.has_ambervein_snapshot = line.trim() == "blob";
                }
            }
        }
    }

    // Attach Step 5 checkpoint badges directly from refs without running `git status`
    let mut cp_map = collect_checkpoint_badges_by_commit(&ctx.top_level);
    for frame in &mut frames {
        if let Some(badges) = cp_map.remove(&frame.hash) {
            frame.checkpoints = badges;
        }
    }

    let total_loaded = frames.len();
    let ambervein_frame_count = frames.iter().filter(|f| f.has_ambervein_snapshot).count();
    let checkpoint_frame_count = frames.iter().filter(|f| !f.checkpoints.is_empty()).count();

    Ok(GitTimeMachineIndex {
        is_git_repo: true,
        branch,
        total_loaded,
        has_more,
        ambervein_frame_count,
        checkpoint_frame_count,
        frames,
    })
}

/// Pure read-only Canvas Time Machine snapshot reader: reconstructs the historical file tree
/// and `.ambervein/` semantic overlay purely in memory from Git's object database via
/// `git ls-tree` and `git cat-file --batch`. Never modifies disk or Git state.
pub fn read_git_time_machine_snapshot(
    project: &Project,
    commit_hash: &str,
    max_depth: Option<usize>,
) -> Result<GitTimeMachineSnapshot, StoreError> {
    read_git_time_machine_snapshot_with_locale(project, commit_hash, max_depth, None)
}

/// Locale-aware read-only Canvas Time Machine snapshot reader.
pub fn read_git_time_machine_snapshot_with_locale(
    project: &Project,
    commit_hash: &str,
    max_depth: Option<usize>,
    locale: Option<&str>,
) -> Result<GitTimeMachineSnapshot, StoreError> {
    let clean_hash = validate_commit_hash(commit_hash)?;
    let root = Path::new(&project.root_path);
    let Some(ctx) = git_repo_context(root) else {
        return Err(StoreError::RuleViolation(
            "Current project is not a Git repository".to_string(),
        ));
    };

    // 1. Verify target resolves to an actual commit and obtain canonical 40-char hash
    let mut rev_cmd = make_git_cmd(&ctx.top_level);
    rev_cmd.args([
        "rev-parse",
        "--verify",
        "--quiet",
        &format!("{}^{{commit}}", clean_hash),
    ]);
    let rev_out = run_git_bounded(rev_cmd, GIT_CMD_TIMEOUT).map_err(StoreError::RuleViolation)?;
    if !rev_out.status.success() {
        return Err(StoreError::RuleViolation(format!(
            "Commit '{}' does not exist in this Git repository",
            clean_hash
        )));
    }
    let canonical_hash = String::from_utf8_lossy(&rev_out.stdout)
        .trim()
        .to_ascii_lowercase();
    if canonical_hash.len() < 7 || !canonical_hash.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(StoreError::RuleViolation(format!(
            "Failed to resolve canonical commit hash for '{}'",
            clean_hash
        )));
    }

    // 2. Fetch commit metadata
    let mut meta_cmd = make_git_cmd(&ctx.top_level);
    meta_cmd.args([
        "-c",
        "core.quotepath=false",
        "show",
        "-s",
        "--format=%h%x1f%s%x1f%an%x1f%aI",
        &canonical_hash,
    ]);
    let meta_out =
        run_git_bounded(meta_cmd, GIT_CMD_TIMEOUT).map_err(StoreError::RuleViolation)?;
    if !meta_out.status.success() {
        let stderr = String::from_utf8_lossy(&meta_out.stderr).trim().to_string();
        return Err(StoreError::RuleViolation(format!(
            "Failed to read commit metadata for '{}': {}",
            canonical_hash, stderr
        )));
    }
    let meta_raw = String::from_utf8_lossy(&meta_out.stdout);
    let mut meta_parts = meta_raw.trim_end_matches(['\r', '\n']).splitn(4, '\x1f');
    let short_hash = meta_parts
        .next()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| canonical_hash.chars().take(7).collect());
    let subject = meta_parts.next().unwrap_or("").trim().to_string();
    let author = meta_parts.next().unwrap_or("").trim().to_string();
    let authored_at = meta_parts.next().unwrap_or("").trim().to_string();

    // 3. Enumerate historical tree entries purely from Git object DB (`git ls-tree -r -l -z`)
    let mut ls_cmd = make_git_cmd(&ctx.top_level);
    ls_cmd.args([
        "-c",
        "core.quotepath=false",
        "ls-tree",
        "-r",
        "-l",
        "-z",
        &canonical_hash,
    ]);
    if !ctx.prefix.is_empty() {
        let prefix_no_slash = ctx.prefix.trim_end_matches('/');
        if !prefix_no_slash.is_empty() {
            ls_cmd.args(["--", prefix_no_slash]);
        }
    }
    let ls_out = run_git_bounded(ls_cmd, GIT_CMD_TIMEOUT).map_err(StoreError::RuleViolation)?;
    if !ls_out.status.success() {
        let stderr = String::from_utf8_lossy(&ls_out.stderr).trim().to_string();
        return Err(StoreError::RuleViolation(format!(
            "Failed to read Git tree for commit '{}': {}",
            canonical_hash, stderr
        )));
    }

    let ls_slice: &[u8] = if ls_out.stdout_truncated {
        match ls_out.stdout.iter().rposition(|&b| b == 0) {
            Some(pos) => &ls_out.stdout[..pos],
            None => &[],
        }
    } else {
        &ls_out.stdout[..]
    };

    let mut entries: Vec<VirtualGitTreeEntry> = Vec::new();
    let mut tree_truncated = ls_out.stdout_truncated;
    for rec_bytes in ls_slice.split(|&b| b == 0) {
        if rec_bytes.is_empty() {
            continue;
        }
        let rec = String::from_utf8_lossy(rec_bytes);
        let Some((header, raw_repo_path)) = rec.split_once('\t') else {
            continue;
        };
        let mut parts = header.split_whitespace();
        let Some(_mode) = parts.next() else { continue };
        let Some(obj_type) = parts.next() else { continue };
        let Some(_oid) = parts.next() else { continue };
        let Some(size_str) = parts.next() else { continue };
        if obj_type != "blob" {
            continue;
        }
        let Some(local_rel) = strip_repo_prefix(raw_repo_path, &ctx.prefix) else {
            continue;
        };
        if is_ambervein_local_path(&local_rel)
            || local_rel.eq_ignore_ascii_case(".git")
            || local_rel
                .get(..5)
                .is_some_and(|h| h.eq_ignore_ascii_case(".git/"))
        {
            continue;
        }
        if entries.len() >= MAX_TIME_MACHINE_TREE_ENTRIES {
            tree_truncated = true;
            break;
        }
        let size = size_str.parse::<u64>().unwrap_or(0);
        entries.push(VirtualGitTreeEntry {
            relative_path: local_rel,
            size,
        });
    }

    // 4. Read historical `.ambervein/` JSON blobs in ONE batched `git cat-file --batch` call
    let mut batch_stdin = String::new();
    for fname in GIT_STORE_TRACKED_FILES {
        batch_stdin.push_str(&canonical_hash);
        batch_stdin.push(':');
        batch_stdin.push_str(&ctx.prefix);
        batch_stdin.push_str(".ambervein/");
        batch_stdin.push_str(fname);
        batch_stdin.push('\n');
    }
    let mut cat_cmd = make_git_cmd(&ctx.top_level);
    cat_cmd.args(["cat-file", "--batch"]);
    let cat_out = run_git_bounded_with_stdin(cat_cmd, batch_stdin.as_bytes(), GIT_CMD_TIMEOUT)
        .map_err(StoreError::RuleViolation)?;
    let blobs = if cat_out.status.success() {
        parse_cat_file_batch_blobs(&cat_out.stdout, &GIT_STORE_TRACKED_FILES)
    } else {
        BTreeMap::new()
    };

    let (historical_project, has_ambervein_snapshot, mut snapshot_warning) =
        match parse_project_from_git_store_blobs(project, &blobs) {
            Ok(Some(hist)) => (hist, true, None),
            Ok(None) => (build_fallback_historical_project(project), false, None),
            Err(err) => (
                build_fallback_historical_project(project),
                false,
                Some(format!(
                    "Historical .ambervein/ snapshot could not be parsed cleanly; showing raw file tree instead ({})",
                    err
                )),
            ),
        };

    if cat_out.stdout_truncated && snapshot_warning.is_none() {
        snapshot_warning = Some(
            "Historical .ambervein/ snapshot payload exceeded buffer limit and was partially truncated."
                .to_string(),
        );
    }

    // 5. Build purely in-memory virtual ProjectScanResult
    let depth = max_depth.unwrap_or(6).clamp(1, 10);
    let scan = build_virtual_scan_from_entries_with_locale(&historical_project, &entries, depth, locale);

    // 6. Compute frame growth summary
    let mut sorted_stages = historical_project.stages.clone();
    sorted_stages.sort_by(|a, b| a.order.cmp(&b.order).then_with(|| a.id.cmp(&b.id)));
    let stage_count = sorted_stages.len();
    let completed_stage_count = sorted_stages
        .iter()
        .filter(|s| s.status == StageStatus::Done || s.progress >= 100)
        .count();
    let avg_stage_progress = if stage_count == 0 {
        0
    } else {
        let sum: u64 = sorted_stages.iter().map(|s| s.progress as u64).sum();
        ((sum as f64) / (stage_count as f64)).round().clamp(0.0, 100.0) as u8
    };
    let stages: Vec<TimeMachineStageBrief> = sorted_stages
        .into_iter()
        .map(|s| TimeMachineStageBrief {
            id: s.id,
            name: s.name,
            status: s.status,
            progress: s.progress,
            color: s.color,
        })
        .collect();

    let todo_total_count = historical_project.todos.len();
    let todo_done_count = historical_project
        .todos
        .iter()
        .filter(|t| t.status == TodoStatus::Done)
        .count();
    let final_version_count = scan
        .version_groups
        .iter()
        .filter(|g| g.final_path.is_some())
        .count();

    let summary = TimeMachineFrameSummary {
        total_files: scan.stats.total_files,
        total_dirs: scan.stats.total_dirs,
        aliased_node_count: historical_project.node_aliases.len(),
        final_version_count,
        stage_count,
        completed_stage_count,
        avg_stage_progress,
        stages,
        todo_done_count,
        todo_total_count,
        review_count: historical_project.reviews.len(),
        has_ambervein_snapshot,
        tree_truncated,
        snapshot_warning,
    };

    let mut cp_map = collect_checkpoint_badges_by_commit(&ctx.top_level);
    let checkpoints = cp_map.remove(&canonical_hash).unwrap_or_default();

    Ok(GitTimeMachineSnapshot {
        hash: canonical_hash,
        short_hash,
        subject,
        author,
        authored_at,
        checkpoints,
        summary,
        scan,
    })
}
