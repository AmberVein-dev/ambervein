use super::cmd::{
    git_head_object_type, git_repo_context, has_valid_head, is_path_in_index, normalize_rel_path,
    run_git_bounded, run_git_bounded_with_stdin, to_repo_path, GIT_CMD_TIMEOUT,
};
use super::make_git_cmd;
use super::workspace::{
    is_git_binary_diff, parse_porcelain_v2_z, truncate_diff_text, truncate_utf8_prefix,
    GitFileKind, MAX_DIFF_LINES, MAX_DIFF_TEXT_BYTES, MAX_UNTRACKED_DIFF_BYTES,
    MAX_UNTRACKED_LINES,
};
use crate::guardrails::{evaluate_guardrail, symbol_exists_in_text};
use crate::guardrails_audit::CompiledFileL2Matcher;
use crate::guardrails_compiler::stable_fingerprint_hex;
use crate::models::{
    ArchGuardrail, GuardrailFreshness, GuardrailOrigin, LinkKind, NodeRole, Project,
};
use crate::scanner::{
    is_path_locked, normalize_rel, rel_eq as rel_eq_paths, rel_is_within as rel_is_within_path,
    resolve_node_path,
};
use crate::store::StoreError;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DiffLineKind {
    Context,
    Add,
    Del,
    Meta,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GitDiffLine {
    pub kind: DiffLineKind,
    pub old_line: Option<usize>,
    pub new_line: Option<usize>,
    pub content: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum DiffHunkRiskLevel {
    Low,
    Warning,
    High,
    Critical,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DiffHunkRiskReason {
    pub kind: String,
    pub severity: DiffHunkRiskLevel,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guardrail_id: Option<String>,
    pub title: String,
    pub detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_number: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DiffFileAdvisory {
    pub kind: String,
    pub title: String,
    pub detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guardrail_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitDiffHunk {
    pub hunk_id: String,
    pub header: String,
    pub old_start: usize,
    pub old_count: usize,
    pub new_start: usize,
    pub new_count: usize,
    pub additions: usize,
    pub deletions: usize,
    pub line_counts_verified: bool,
    pub lines: Vec<GitDiffLine>,
    pub risk_level: DiffHunkRiskLevel,
    #[serde(default)]
    pub risk_reasons: Vec<DiffHunkRiskReason>,
    pub can_revert: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revert_disabled_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitFileHunkDiff {
    pub path: String,
    pub is_binary: bool,
    pub is_untracked: bool,
    pub is_truncated: bool,
    pub is_locked_violation: bool,
    pub has_staged_changes: bool,
    pub has_unstaged_changes: bool,
    pub can_revert_file: bool,
    pub total_hunks: usize,
    pub high_risk_hunk_count: usize,
    pub warning_hunk_count: usize,
    #[serde(default)]
    pub file_advisories: Vec<DiffFileAdvisory>,
    #[serde(default)]
    pub hunks: Vec<GitDiffHunk>,
    pub raw_diff_text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitHunkRevertResult {
    pub path: String,
    pub hunk_id: String,
    pub reverted: bool,
    pub message: String,
}

pub(super) struct SingleFileGitStatus {
    pub(super) has_staged: bool,
    pub(super) has_unstaged: bool,
    pub(super) is_untracked: bool,
    pub(super) is_conflicted: bool,
    pub(super) is_deleted: bool,
}

pub(super) fn inspect_single_file_git_status(
    root: &Path,
    repo_prefix: &str,
    local_norm: &str,
) -> SingleFileGitStatus {
    let mut cmd = make_git_cmd(root);
    cmd.args(["status", "--porcelain=v2", "-z", "-uall", "--", local_norm]);
    let Ok(out) = run_git_bounded(cmd, GIT_CMD_TIMEOUT) else {
        return SingleFileGitStatus {
            has_staged: false,
            has_unstaged: false,
            is_untracked: false,
            is_conflicted: false,
            is_deleted: false,
        };
    };
    if !out.status.success() {
        return SingleFileGitStatus {
            has_staged: false,
            has_unstaged: false,
            is_untracked: false,
            is_conflicted: false,
            is_deleted: false,
        };
    }

    let stdout = String::from_utf8_lossy(&out.stdout);
    let parsed = parse_porcelain_v2_z(&stdout, repo_prefix, &HashMap::new(), &[]);
    let mut status = SingleFileGitStatus {
        has_staged: false,
        has_unstaged: false,
        is_untracked: false,
        is_conflicted: false,
        is_deleted: false,
    };
    for entry in parsed
        .files
        .into_iter()
        .filter(|f| rel_eq_paths(&f.path, local_norm))
    {
        status.has_staged |= entry.staged;
        status.has_unstaged |= entry.unstaged;
        status.is_untracked |= entry.kind == GitFileKind::Untracked;
        status.is_conflicted |= entry.kind == GitFileKind::Conflicted;
        status.is_deleted |= entry.kind == GitFileKind::Deleted;
    }
    status
}

fn split_lines_preserving_cr(text: &str) -> Vec<&str> {
    if text.is_empty() {
        return Vec::new();
    }
    let trimmed = text.strip_suffix('\n').unwrap_or(text);
    trimmed.split('\n').collect()
}

fn parse_hunk_range_token(tok: &str) -> Option<(usize, usize)> {
    if let Some((start_s, count_s)) = tok.split_once(',') {
        let start = start_s.parse::<usize>().ok()?;
        let count = count_s.parse::<usize>().ok()?;
        Some((start, count))
    } else {
        let start = tok.parse::<usize>().ok()?;
        Some((start, 1))
    }
}

fn parse_hunk_header(line: &str) -> Option<(usize, usize, usize, usize)> {
    let clean = line.strip_suffix('\r').unwrap_or(line);
    let rest = clean.strip_prefix("@@ -")?;
    let end_idx = rest.find(" @@")?;
    let range_part = &rest[..end_idx];
    let mut parts = range_part.split_whitespace();
    let old_tok = parts.next()?;
    let new_tok = parts.next()?.strip_prefix('+')?;
    let (old_start, old_count) = parse_hunk_range_token(old_tok)?;
    let (new_start, new_count) = parse_hunk_range_token(new_tok)?;
    Some((old_start, old_count, new_start, new_count))
}

fn compute_hunk_id(
    old_start: usize,
    old_count: usize,
    new_start: usize,
    new_count: usize,
    raw_body_lines: &[String],
) -> String {
    let mut seed = format!("{},{},{},{}\n", old_start, old_count, new_start, new_count);
    for line in raw_body_lines {
        seed.push_str(line);
        seed.push('\n');
    }
    stable_fingerprint_hex(&seed)
}

pub(super) struct ParsedRawHunk {
    pub(super) hunk_id: String,
    pub(super) header: String,
    pub(super) old_start: usize,
    pub(super) old_count: usize,
    pub(super) new_start: usize,
    pub(super) new_count: usize,
    pub(super) additions: usize,
    pub(super) deletions: usize,
    pub(super) line_counts_verified: bool,
    pub(super) lines: Vec<GitDiffLine>,
    pub(super) raw_body_lines: Vec<String>,
}

pub(super) struct ParsedFileHunks {
    pub(super) deleted_file_mode: Option<String>,
    pub(super) header_old_line: Option<String>,
    pub(super) header_new_line: Option<String>,
    pub(super) hunks: Vec<ParsedRawHunk>,
}

fn format_git_patch_path(prefix: &str, repo_path: &str) -> String {
    let full = format!("{}{}", prefix, repo_path);
    let needs_quote = full
        .chars()
        .any(|c| matches!(c, '\t' | '"' | '\\' | '\r' | '\n'));
    if !needs_quote {
        return full;
    }
    let mut quoted = String::with_capacity(full.len() + 4);
    quoted.push('"');
    for c in full.chars() {
        match c {
            '\\' => quoted.push_str("\\\\"),
            '"' => quoted.push_str("\\\""),
            '\t' => quoted.push_str("\\t"),
            '\r' => quoted.push_str("\\r"),
            '\n' => quoted.push_str("\\n"),
            other => quoted.push(other),
        }
    }
    quoted.push('"');
    quoted
}

pub(super) fn parse_unified_diff_hunks(diff_text: &str) -> ParsedFileHunks {
    let raw_lines = split_lines_preserving_cr(diff_text);
    let mut deleted_file_mode: Option<String> = None;
    let mut header_old_line: Option<String> = None;
    let mut header_new_line: Option<String> = None;
    let mut hunks: Vec<ParsedRawHunk> = Vec::new();

    struct ActiveHunk {
        header: String,
        old_start: usize,
        old_count: usize,
        new_start: usize,
        new_count: usize,
        cur_old: usize,
        cur_new: usize,
        seen_old: usize,
        seen_new: usize,
        additions: usize,
        deletions: usize,
        lines: Vec<GitDiffLine>,
        raw_body_lines: Vec<String>,
    }

    let finalize = |active: ActiveHunk| -> ParsedRawHunk {
        let line_counts_verified =
            active.seen_old == active.old_count && active.seen_new == active.new_count;
        let hunk_id = compute_hunk_id(
            active.old_start,
            active.old_count,
            active.new_start,
            active.new_count,
            &active.raw_body_lines,
        );
        ParsedRawHunk {
            hunk_id,
            header: active.header,
            old_start: active.old_start,
            old_count: active.old_count,
            new_start: active.new_start,
            new_count: active.new_count,
            additions: active.additions,
            deletions: active.deletions,
            line_counts_verified,
            lines: active.lines,
            raw_body_lines: active.raw_body_lines,
        }
    };

    let mut current: Option<ActiveHunk> = None;

    for raw_line in raw_lines {
        let display_line = raw_line.strip_suffix('\r').unwrap_or(raw_line);

        if display_line.starts_with("diff --git ") {
            if let Some(h) = current.take() {
                hunks.push(finalize(h));
            }
            continue;
        }

        if current.is_none() {
            if let Some(mode) = display_line.strip_prefix("deleted file mode ") {
                deleted_file_mode = Some(mode.trim().to_string());
                continue;
            }
            if display_line.starts_with("--- ") {
                header_old_line = Some(display_line.to_string());
                continue;
            }
            if display_line.starts_with("+++ ") {
                header_new_line = Some(display_line.to_string());
                continue;
            }
        }

        if display_line.starts_with("@@ -") {
            if let Some((old_start, old_count, new_start, new_count)) =
                parse_hunk_header(display_line)
            {
                if let Some(h) = current.take() {
                    hunks.push(finalize(h));
                }
                current = Some(ActiveHunk {
                    header: display_line.to_string(),
                    old_start,
                    old_count,
                    new_start,
                    new_count,
                    cur_old: old_start,
                    cur_new: new_start,
                    seen_old: 0,
                    seen_new: 0,
                    additions: 0,
                    deletions: 0,
                    lines: Vec::new(),
                    raw_body_lines: Vec::new(),
                });
                continue;
            }
        }

        let Some(h) = current.as_mut() else {
            continue;
        };

        if let Some(rest) = display_line.strip_prefix(' ') {
            h.lines.push(GitDiffLine {
                kind: DiffLineKind::Context,
                old_line: Some(h.cur_old),
                new_line: Some(h.cur_new),
                content: rest.to_string(),
            });
            h.raw_body_lines.push(raw_line.to_string());
            h.cur_old = h.cur_old.saturating_add(1);
            h.cur_new = h.cur_new.saturating_add(1);
            h.seen_old += 1;
            h.seen_new += 1;
        } else if let Some(rest) = display_line.strip_prefix('+') {
            h.lines.push(GitDiffLine {
                kind: DiffLineKind::Add,
                old_line: None,
                new_line: Some(h.cur_new),
                content: rest.to_string(),
            });
            h.raw_body_lines.push(raw_line.to_string());
            h.cur_new = h.cur_new.saturating_add(1);
            h.seen_new += 1;
            h.additions += 1;
        } else if let Some(rest) = display_line.strip_prefix('-') {
            h.lines.push(GitDiffLine {
                kind: DiffLineKind::Del,
                old_line: Some(h.cur_old),
                new_line: None,
                content: rest.to_string(),
            });
            h.raw_body_lines.push(raw_line.to_string());
            h.cur_old = h.cur_old.saturating_add(1);
            h.seen_old += 1;
            h.deletions += 1;
        } else if display_line.starts_with('\\') {
            // e.g. `\ No newline at end of file` — MUST NOT increment line numbers or counts
            h.lines.push(GitDiffLine {
                kind: DiffLineKind::Meta,
                old_line: None,
                new_line: None,
                content: display_line.to_string(),
            });
            h.raw_body_lines.push(raw_line.to_string());
        } else {
            // Unexpected non-hunk line ends the current hunk cleanly
            if let Some(finished) = current.take() {
                hunks.push(finalize(finished));
            }
        }
    }

    if let Some(h) = current.take() {
        hunks.push(finalize(h));
    }

    ParsedFileHunks {
        deleted_file_mode,
        header_old_line,
        header_new_line,
        hunks,
    }
}

fn is_path_hidden_on_canvas(project: &Project, raw_path: &str) -> bool {
    let norm = normalize_rel(raw_path);
    if norm.is_empty() {
        return false;
    }
    project
        .hidden_nodes
        .iter()
        .any(|h| rel_eq_paths(&normalize_rel(h), &norm))
}

fn is_path_converge_role(project: &Project, raw_path: &str) -> bool {
    let norm = normalize_rel(raw_path);
    if norm.is_empty() {
        return false;
    }
    if project
        .node_roles
        .iter()
        .any(|(k, r)| *r == NodeRole::Converge && rel_eq_paths(&normalize_rel(k), &norm))
    {
        return true;
    }
    project.virtual_nodes.iter().any(|v| {
        if v.role != Some(NodeRole::Converge) {
            return false;
        }
        if rel_eq_paths(&normalize_rel(&v.id), &norm) {
            return true;
        }
        let v_rel = if v.parent_path.trim().is_empty() {
            normalize_rel(&v.name)
        } else {
            normalize_rel(&format!("{}/{}", v.parent_path, v.name))
        };
        rel_eq_paths(&v_rel, &norm)
    })
}

fn build_file_advisories(
    project: &Project,
    norm_path: &str,
    locked_anchor_guardrails: &[&ArchGuardrail],
) -> Vec<DiffFileAdvisory> {
    let mut advisories = Vec::new();

    for g in locked_anchor_guardrails {
        advisories.push(DiffFileAdvisory {
            kind: "l3_core_anchor".to_string(),
            title: format!("Core guardrail anchor: {}", g.title),
            detail: format!(
                "Non-blocking L3 review notice: '{}' is a human_locked guardrail anchor. Incremental compliant edits are normal; verify contract '{}' is preserved.",
                norm_path, g.title
            ),
            guardrail_id: Some(g.id.clone()),
            link_id: None,
        });
    }

    for link in &project.node_links {
        if link.kind == Some(LinkKind::Converge) {
            continue;
        }
        if is_path_hidden_on_canvas(project, &link.from_path)
            || is_path_hidden_on_canvas(project, &link.to_path)
            || is_path_converge_role(project, &link.from_path)
            || is_path_converge_role(project, &link.to_path)
        {
            continue;
        }
        let matches_endpoint = rel_is_within_path(norm_path, &link.from_path)
            || rel_is_within_path(norm_path, &link.to_path);
        if !matches_endpoint {
            continue;
        }
        let label = link.label.trim();
        let title = if label.is_empty() {
            "Logic link hub".to_string()
        } else {
            format!("Logic link: {}", label)
        };
        let detail = if label.is_empty() {
            format!(
                "Connected via active architecture link: {} -> {}.",
                link.from_path, link.to_path
            )
        } else {
            format!(
                "Connected via active architecture link: {} -> {} ({}).",
                link.from_path, link.to_path, label
            )
        };
        advisories.push(DiffFileAdvisory {
            kind: "logic_link_hub".to_string(),
            title,
            detail,
            guardrail_id: None,
            link_id: Some(link.id.clone()),
        });
    }

    advisories
}

fn tag_hunks_with_risks(
    project: &Project,
    norm_path: &str,
    is_deleted: bool,
    is_locked_violation: bool,
    locked_anchor_guardrails: &[&ArchGuardrail],
    hunks: &mut [GitDiffHunk],
) {
    const MAX_L2_REASONS_PER_RULE_PER_HUNK: usize = 5;

    // 1. L1 (Critical): Evaluate locked guardrails anchored to this file
    let mut l1_covered: HashSet<(usize, String)> = HashSet::new();
    for g in locked_anchor_guardrails {
        if is_deleted {
            let mut tagged_any = false;
            for (idx, h) in hunks.iter_mut().enumerate() {
                if h.deletions > 0 {
                    h.risk_reasons.push(DiffHunkRiskReason {
                        kind: "l1_symbol_broken".to_string(),
                        severity: DiffHunkRiskLevel::Critical,
                        guardrail_id: Some(g.id.clone()),
                        title: format!("Locked guardrail anchor deleted: {}", g.title),
                        detail: format!(
                            "Anchor file '{}' for human_locked guardrail '{}' was deleted.",
                            norm_path, g.title
                        ),
                        line_number: h.lines.iter().find_map(|l| l.old_line),
                    });
                    l1_covered.insert((idx, g.id.clone()));
                    tagged_any = true;
                }
            }
            if !tagged_any {
                if let Some(h) = hunks.first_mut() {
                    h.risk_reasons.push(DiffHunkRiskReason {
                        kind: "l1_symbol_broken".to_string(),
                        severity: DiffHunkRiskLevel::Critical,
                        guardrail_id: Some(g.id.clone()),
                        title: format!("Locked guardrail anchor deleted: {}", g.title),
                        detail: format!(
                            "Anchor file '{}' for human_locked guardrail '{}' was deleted.",
                            norm_path, g.title
                        ),
                        line_number: None,
                    });
                    l1_covered.insert((0, g.id.clone()));
                }
            }
            continue;
        }

        let eval = evaluate_guardrail(project, g);
        if eval.freshness == GuardrailFreshness::Stale {
            if !eval.missing_symbols.is_empty() {
                let mut tagged_any = false;
                for (idx, h) in hunks.iter_mut().enumerate() {
                    let mut matched_syms: Vec<String> = Vec::new();
                    let mut first_line: Option<usize> = None;
                    for line in &h.lines {
                        if !matches!(line.kind, DiffLineKind::Del | DiffLineKind::Add) {
                            continue;
                        }
                        for sym in &eval.missing_symbols {
                            if sym.trim().is_empty() {
                                continue;
                            }
                            if symbol_exists_in_text(&line.content, sym) {
                                if !matched_syms.iter().any(|s| s == sym) {
                                    matched_syms.push(sym.clone());
                                }
                                if first_line.is_none() {
                                    first_line = line.old_line.or(line.new_line);
                                }
                            }
                        }
                    }
                    if !matched_syms.is_empty() {
                        h.risk_reasons.push(DiffHunkRiskReason {
                            kind: "l1_symbol_broken".to_string(),
                            severity: DiffHunkRiskLevel::Critical,
                            guardrail_id: Some(g.id.clone()),
                            title: format!("Missing bound symbol(s): {}", matched_syms.join(", ")),
                            detail: format!(
                                "Locked guardrail '{}' ({}) is STALE because bound symbol(s) [{}] were removed or renamed.",
                                g.title,
                                g.id,
                                matched_syms.join(", ")
                            ),
                            line_number: first_line,
                        });
                        l1_covered.insert((idx, g.id.clone()));
                        tagged_any = true;
                    }
                }
                if !tagged_any {
                    let fallback_idx = hunks
                        .iter()
                        .position(|h| h.deletions > 0)
                        .unwrap_or(0);
                    if let Some(h) = hunks.get_mut(fallback_idx) {
                        h.risk_reasons.push(DiffHunkRiskReason {
                            kind: "l1_symbol_broken".to_string(),
                            severity: DiffHunkRiskLevel::Critical,
                            guardrail_id: Some(g.id.clone()),
                            title: format!(
                                "Missing bound symbol(s): {}",
                                eval.missing_symbols.join(", ")
                            ),
                            detail: format!(
                                "Locked guardrail '{}' ({}) is STALE: missing bound symbol(s) [{}].",
                                g.title,
                                g.id,
                                eval.missing_symbols.join(", ")
                            ),
                            line_number: h.lines.iter().find_map(|l| l.old_line.or(l.new_line)),
                        });
                        l1_covered.insert((fallback_idx, g.id.clone()));
                    }
                }
            } else if let Some(h) = hunks.first_mut() {
                h.risk_reasons.push(DiffHunkRiskReason {
                    kind: "l1_symbol_broken".to_string(),
                    severity: DiffHunkRiskLevel::Critical,
                    guardrail_id: Some(g.id.clone()),
                    title: format!("Locked guardrail anchor stale: {}", g.title),
                    detail: format!(
                        "Locked guardrail '{}' ({}) is STALE ({}).",
                        g.title,
                        g.id,
                        eval.stale_reason
                            .unwrap_or_else(|| "anchor verification failed".to_string())
                    ),
                    line_number: None,
                });
                l1_covered.insert((0, g.id.clone()));
            }
        }
    }

    // 2. L2 (High): Reuse guardrails_audit.rs pattern matching on Add lines
    let l2_matcher = CompiledFileL2Matcher::for_file(project, norm_path);
    for h in hunks.iter_mut() {
        let mut counts_by_gr: HashMap<&str, usize> = HashMap::new();
        for line in &h.lines {
            if line.kind != DiffLineKind::Add {
                continue;
            }
            for (g, matched_pat) in l2_matcher.match_added_line(&line.content) {
                let entry = counts_by_gr.entry(g.id.as_str()).or_insert(0);
                if *entry >= MAX_L2_REASONS_PER_RULE_PER_HUNK {
                    continue;
                }
                *entry += 1;
                h.risk_reasons.push(DiffHunkRiskReason {
                    kind: "l2_forbidden_pattern".to_string(),
                    severity: DiffHunkRiskLevel::High,
                    guardrail_id: Some(g.id.clone()),
                    title: format!("Forbidden pattern `{}` ({})", matched_pat, g.title),
                    detail: format!(
                        "Added line matches forbidden pattern `{}` from guardrail `{}` ({}).",
                        matched_pat, g.id, g.title
                    ),
                    line_number: line.new_line,
                });
            }
        }
    }

    // 3. Locked node violation (High)
    if is_locked_violation {
        for h in hunks.iter_mut() {
            h.risk_reasons.push(DiffHunkRiskReason {
                kind: "locked_node_violation".to_string(),
                severity: DiffHunkRiskLevel::High,
                guardrail_id: None,
                title: "Human-locked node modified".to_string(),
                detail: format!(
                    "Path '{}' is protected by human_locked_nodes.",
                    norm_path
                ),
                line_number: None,
            });
        }
    }

    // 4. Precision Symbol Touch (Warning — ONLY hunks touching bound symbols of locked anchor guardrails)
    for g in locked_anchor_guardrails {
        if g.symbols.is_empty() {
            continue;
        }
        for (idx, h) in hunks.iter_mut().enumerate() {
            if l1_covered.contains(&(idx, g.id.clone())) {
                continue;
            }
            let mut touched_syms: Vec<String> = Vec::new();
            let mut first_line: Option<usize> = None;
            for line in &h.lines {
                if !matches!(line.kind, DiffLineKind::Add | DiffLineKind::Del) {
                    continue;
                }
                for sym in &g.symbols {
                    if sym.trim().is_empty() {
                        continue;
                    }
                    if symbol_exists_in_text(&line.content, sym) {
                        if !touched_syms.iter().any(|s| s == sym) {
                            touched_syms.push(sym.clone());
                        }
                        if first_line.is_none() {
                            first_line = line.new_line.or(line.old_line);
                        }
                    }
                }
            }
            if !touched_syms.is_empty() {
                h.risk_reasons.push(DiffHunkRiskReason {
                    kind: "guardrail_symbol_touched".to_string(),
                    severity: DiffHunkRiskLevel::Warning,
                    guardrail_id: Some(g.id.clone()),
                    title: format!("Guardrail symbol touched: {}", touched_syms.join(", ")),
                    detail: format!(
                        "Hunk modifies bound symbol(s) [{}] of human_locked guardrail '{}' ({}).",
                        touched_syms.join(", "),
                        g.title,
                        g.id
                    ),
                    line_number: first_line,
                });
            }
        }
    }

    // Finalize per-hunk risk_level and deterministic reason ordering
    for h in hunks.iter_mut() {
        h.risk_reasons.sort_by(|a, b| {
            b.severity
                .cmp(&a.severity)
                .then_with(|| a.line_number.cmp(&b.line_number))
                .then_with(|| a.kind.cmp(&b.kind))
        });
        h.risk_level = h
            .risk_reasons
            .iter()
            .map(|r| r.severity)
            .max()
            .unwrap_or(DiffHunkRiskLevel::Low);
    }
}

/// Read structured per-hunk unified diff with precision risk radar tagging and revert eligibility.
pub fn read_git_file_hunks(
    project: &Project,
    rel_path: &str,
) -> Result<GitFileHunkDiff, StoreError> {
    let root = Path::new(&project.root_path);
    let Some(ctx) = git_repo_context(root) else {
        return Err(StoreError::RuleViolation(
            "Current project is not a Git repository".to_string(),
        ));
    };
    let norm = normalize_rel_path(rel_path)?;
    let repo_path = to_repo_path(&norm, &ctx.prefix);

    let file_status = inspect_single_file_git_status(root, &ctx.prefix, &norm);
    let has_head = has_valid_head(root);
    let in_head_blob = has_head && git_head_object_type(root, &repo_path).as_deref() == Some("blob");
    let in_index = is_path_in_index(root, &norm);
    let is_pure_untracked =
        !file_status.has_staged && (file_status.is_untracked || (!in_head_blob && !in_index));
    let has_unstaged_effective = file_status.has_unstaged || file_status.is_untracked;
    let is_locked_violation = is_path_locked(&norm, &project.human_locked_nodes);
    let can_revert_file = has_head && in_head_blob && !is_pure_untracked;

    let locked_anchor_guardrails: Vec<&ArchGuardrail> = project
        .arch_guardrails
        .iter()
        .filter(|g| {
            g.retire_proposal.is_none()
                && g.origin == GuardrailOrigin::HumanLocked
                && rel_eq_paths(&g.path, &norm)
        })
        .collect();
    let file_advisories = build_file_advisories(project, &norm, &locked_anchor_guardrails);

    if is_pure_untracked {
        let abs = root.join(&norm);
        let Ok(sym_meta) = fs::symlink_metadata(&abs) else {
            return Ok(GitFileHunkDiff {
                path: norm,
                is_binary: false,
                is_untracked: true,
                is_truncated: false,
                is_locked_violation,
                has_staged_changes: false,
                has_unstaged_changes: false,
                can_revert_file: false,
                total_hunks: 0,
                high_risk_hunk_count: 0,
                warning_hunk_count: 0,
                file_advisories,
                hunks: Vec::new(),
                raw_diff_text: String::new(),
            });
        };
        if sym_meta.file_type().is_symlink() {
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
            return Ok(GitFileHunkDiff {
                path: norm,
                is_binary: false,
                is_untracked: true,
                is_truncated: false,
                is_locked_violation,
                has_staged_changes: false,
                has_unstaged_changes: true,
                can_revert_file: false,
                total_hunks: 0,
                high_risk_hunk_count: 0,
                warning_hunk_count: 0,
                file_advisories,
                hunks: Vec::new(),
                raw_diff_text: String::new(),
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
            return Ok(GitFileHunkDiff {
                path: norm,
                is_binary: true,
                is_untracked: true,
                is_truncated: false,
                is_locked_violation,
                has_staged_changes: false,
                has_unstaged_changes: true,
                can_revert_file: false,
                total_hunks: 0,
                high_risk_hunk_count: 0,
                warning_hunk_count: 0,
                file_advisories,
                hunks: Vec::new(),
                raw_diff_text: format!("Binary file ({} bytes, untracked)", file_size),
            });
        }

        let (utf8_slice, _) = truncate_utf8_prefix(&bytes, MAX_UNTRACKED_DIFF_BYTES);
        let text = String::from_utf8_lossy(utf8_slice);
        let all_lines = split_lines_preserving_cr(&text);
        let total_lines = all_lines.len();
        let is_truncated = byte_truncated || total_lines > MAX_UNTRACKED_LINES;
        let shown = total_lines.min(MAX_UNTRACKED_LINES);

        let mut raw_diff_text = format!(
            "--- /dev/null\n+++ b/{}\n@@ -0,0 +1,{} @@\n",
            norm, total_lines
        );
        let mut diff_lines = Vec::with_capacity(shown);
        let mut raw_body = Vec::with_capacity(shown);
        for (i, line) in all_lines.iter().take(shown).enumerate() {
            let clean = line.strip_suffix('\r').unwrap_or(line);
            raw_diff_text.push('+');
            raw_diff_text.push_str(clean);
            raw_diff_text.push('\n');
            raw_body.push(format!("+{}", line));
            diff_lines.push(GitDiffLine {
                kind: DiffLineKind::Add,
                old_line: None,
                new_line: Some(i + 1),
                content: clean.to_string(),
            });
        }
        if is_truncated {
            raw_diff_text.push_str(&format!(
                "\n... (Untracked file truncated for safety; full size {} bytes)\n",
                file_size
            ));
        }

        let mut hunks = if shown > 0 {
            let hunk_id = compute_hunk_id(0, 0, 1, shown, &raw_body);
            vec![GitDiffHunk {
                hunk_id,
                header: format!("@@ -0,0 +1,{} @@", total_lines),
                old_start: 0,
                old_count: 0,
                new_start: 1,
                new_count: total_lines,
                additions: shown,
                deletions: 0,
                line_counts_verified: !is_truncated && shown == total_lines,
                lines: diff_lines,
                risk_level: DiffHunkRiskLevel::Low,
                risk_reasons: Vec::new(),
                can_revert: false,
                revert_disabled_reason: Some(
                    "Untracked new file cannot be reverted per-hunk; delete or edit it manually."
                        .to_string(),
                ),
            }]
        } else {
            Vec::new()
        };

        tag_hunks_with_risks(
            project,
            &norm,
            false,
            is_locked_violation,
            &locked_anchor_guardrails,
            &mut hunks,
        );

        let high_risk_hunk_count = hunks
            .iter()
            .filter(|h| matches!(h.risk_level, DiffHunkRiskLevel::Critical | DiffHunkRiskLevel::High))
            .count();
        let warning_hunk_count = hunks
            .iter()
            .filter(|h| h.risk_level == DiffHunkRiskLevel::Warning)
            .count();

        return Ok(GitFileHunkDiff {
            path: norm,
            is_binary: false,
            is_untracked: true,
            is_truncated,
            is_locked_violation,
            has_staged_changes: false,
            has_unstaged_changes: true,
            can_revert_file: false,
            total_hunks: hunks.len(),
            high_risk_hunk_count,
            warning_hunk_count,
            file_advisories,
            hunks,
            raw_diff_text,
        });
    }

    // Tracked file: select exact diff source
    let mut cmd = make_git_cmd(root);
    cmd.args([
        "-c",
        "core.quotepath=false",
        "diff",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--src-prefix=a/",
        "--dst-prefix=b/",
    ]);
    if (file_status.has_staged && !has_unstaged_effective)
        || (file_status.has_staged && file_status.is_untracked)
    {
        cmd.arg("--cached");
    } else if !file_status.has_staged && has_unstaged_effective {
        // working tree vs index
    } else if has_head {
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

    let is_valid_utf8 = std::str::from_utf8(&output.stdout).is_ok();
    let raw_diff = String::from_utf8_lossy(&output.stdout).to_string();
    let is_binary = is_git_binary_diff(&raw_diff);
    let raw_line_count = raw_diff.lines().count();
    let is_truncated = output.stdout_truncated
        || raw_diff.len() > MAX_DIFF_TEXT_BYTES
        || raw_line_count > MAX_DIFF_LINES;
    let display_raw_diff = truncate_diff_text(raw_diff.clone(), output.stdout_truncated);

    if is_binary {
        return Ok(GitFileHunkDiff {
            path: norm,
            is_binary: true,
            is_untracked: false,
            is_truncated: false,
            is_locked_violation,
            has_staged_changes: file_status.has_staged,
            has_unstaged_changes: has_unstaged_effective,
            can_revert_file,
            total_hunks: 0,
            high_risk_hunk_count: 0,
            warning_hunk_count: 0,
            file_advisories,
            hunks: Vec::new(),
            raw_diff_text: display_raw_diff,
        });
    }

    let parse_source = if is_truncated {
        &display_raw_diff
    } else {
        &raw_diff
    };
    let parsed = parse_unified_diff_hunks(parse_source);
    let is_mixed_staged_unstaged = file_status.has_staged && has_unstaged_effective;

    let mut hunks: Vec<GitDiffHunk> = parsed
        .hunks
        .into_iter()
        .map(|ph| {
            let revert_disabled_reason = if !has_head {
                Some(
                    "Repository has no commits (HEAD does not exist); single-hunk revert requires a valid HEAD."
                        .to_string(),
                )
            } else if !in_head_blob {
                Some(
                    "File does not exist as a tracked blob in HEAD; single-hunk revert is unavailable."
                        .to_string(),
                )
            } else if !is_valid_utf8 {
                Some(
                    "Non-UTF-8 file encoding detected; single-hunk revert is disabled to prevent silent data corruption (use whole-file revert instead)."
                        .to_string(),
                )
            } else if file_status.is_conflicted {
                Some(
                    "File has unresolved merge conflicts; resolve conflicts before reverting hunks."
                        .to_string(),
                )
            } else if is_mixed_staged_unstaged {
                Some(
                    "File has both staged and unstaged changes; stage or unstage changes before reverting a single hunk to protect the Git index."
                        .to_string(),
                )
            } else if is_truncated {
                Some(
                    "Diff output was truncated due to file size; single-hunk revert is disabled for safety."
                        .to_string(),
                )
            } else if !ph.line_counts_verified {
                Some(
                    "Hunk line counts could not be verified; single-hunk revert is disabled for safety."
                        .to_string(),
                )
            } else {
                None
            };
            let can_revert = revert_disabled_reason.is_none();

            GitDiffHunk {
                hunk_id: ph.hunk_id,
                header: ph.header,
                old_start: ph.old_start,
                old_count: ph.old_count,
                new_start: ph.new_start,
                new_count: ph.new_count,
                additions: ph.additions,
                deletions: ph.deletions,
                line_counts_verified: ph.line_counts_verified,
                lines: ph.lines,
                risk_level: DiffHunkRiskLevel::Low,
                risk_reasons: Vec::new(),
                can_revert,
                revert_disabled_reason,
            }
        })
        .collect();

    tag_hunks_with_risks(
        project,
        &norm,
        file_status.is_deleted,
        is_locked_violation,
        &locked_anchor_guardrails,
        &mut hunks,
    );

    let high_risk_hunk_count = hunks
        .iter()
        .filter(|h| matches!(h.risk_level, DiffHunkRiskLevel::Critical | DiffHunkRiskLevel::High))
        .count();
    let warning_hunk_count = hunks
        .iter()
        .filter(|h| h.risk_level == DiffHunkRiskLevel::Warning)
        .count();

    Ok(GitFileHunkDiff {
        path: norm,
        is_binary: false,
        is_untracked: false,
        is_truncated,
        is_locked_violation,
        has_staged_changes: file_status.has_staged,
        has_unstaged_changes: has_unstaged_effective,
        can_revert_file,
        total_hunks: hunks.len(),
        high_risk_hunk_count,
        warning_hunk_count,
        file_advisories,
        hunks,
        raw_diff_text: display_raw_diff,
    })
}

/// Safely revert a single verified hunk in a tracked file via two-phase `git apply --reverse --check` + `--reverse`.
pub fn revert_git_file_hunk(
    project: &Project,
    rel_path: &str,
    hunk_id: &str,
) -> Result<GitHunkRevertResult, StoreError> {
    let target_hunk_id = hunk_id.trim();
    if target_hunk_id.is_empty() {
        return Err(StoreError::RuleViolation(
            "hunk_id cannot be empty".to_string(),
        ));
    }

    let root = Path::new(&project.root_path);
    let Some(ctx) = git_repo_context(root) else {
        return Err(StoreError::RuleViolation(
            "Current project is not a Git repository".to_string(),
        ));
    };
    let norm = normalize_rel_path(rel_path)?;
    let repo_path = to_repo_path(&norm, &ctx.prefix);

    if !has_valid_head(root) {
        return Err(StoreError::RuleViolation(
            "Repository has no commits (HEAD does not exist); cannot revert hunk".to_string(),
        ));
    }

    match git_head_object_type(root, &repo_path).as_deref() {
        Some("blob") => {}
        Some("tree") => {
            return Err(StoreError::RuleViolation(format!(
                "Path '{}' is a directory; single-hunk revert only supports individual files",
                norm
            )));
        }
        Some(other) => {
            return Err(StoreError::RuleViolation(format!(
                "Path '{}' has HEAD object type '{}' and cannot be reverted per-hunk",
                norm, other
            )));
        }
        None => {
            return Err(StoreError::RuleViolation(format!(
                "Path '{}' does not exist in HEAD; single-hunk revert is unavailable",
                norm
            )));
        }
    }

    let status = inspect_single_file_git_status(root, &ctx.prefix, &norm);
    if status.is_conflicted {
        return Err(StoreError::RuleViolation(format!(
            "File '{}' has unresolved merge conflicts; resolve conflicts before reverting hunks",
            norm
        )));
    }
    let has_unstaged_effective = status.has_unstaged || status.is_untracked;
    if status.has_staged && has_unstaged_effective {
        return Err(StoreError::RuleViolation(format!(
            "File '{}' has both staged and unstaged changes; stage or unstage changes before reverting a single hunk to protect the Git index",
            norm
        )));
    }
    if status.is_untracked {
        return Err(StoreError::RuleViolation(format!(
            "File '{}' is untracked and cannot be reverted per-hunk",
            norm
        )));
    }
    if !status.has_staged && !has_unstaged_effective {
        return Err(StoreError::RuleViolation(format!(
            "File '{}' has no pending changes to revert",
            norm
        )));
    }

    let staged_only = status.has_staged && !has_unstaged_effective;

    // Re-read the exact untruncated unified diff
    let mut diff_cmd = make_git_cmd(root);
    diff_cmd.args([
        "-c",
        "core.quotepath=false",
        "diff",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--src-prefix=a/",
        "--dst-prefix=b/",
    ]);
    if staged_only {
        diff_cmd.arg("--cached");
    }
    diff_cmd.args(["--", &norm]);

    let diff_out = run_git_bounded(diff_cmd, GIT_CMD_TIMEOUT).map_err(StoreError::RuleViolation)?;
    if !diff_out.status.success() {
        let stderr = String::from_utf8_lossy(&diff_out.stderr).trim().to_string();
        return Err(StoreError::RuleViolation(format!(
            "Failed to read file diff before hunk revert: {}",
            stderr
        )));
    }
    if diff_out.stdout_truncated {
        return Err(StoreError::RuleViolation(
            "File diff exceeded size limit and was truncated; single-hunk revert is disabled for safety"
                .to_string(),
        ));
    }

    let raw_diff = std::str::from_utf8(&diff_out.stdout).map_err(|_| {
        StoreError::RuleViolation(
            "Single-hunk revert only supports UTF-8 text files; use whole-file revert for non-UTF-8 encodings."
                .to_string(),
        )
    })?;
    if is_git_binary_diff(raw_diff) {
        return Err(StoreError::RuleViolation(format!(
            "Binary file '{}' cannot be reverted per-hunk",
            norm
        )));
    }
    if raw_diff.len() > MAX_DIFF_TEXT_BYTES || raw_diff.lines().count() > MAX_DIFF_LINES {
        return Err(StoreError::RuleViolation(
            "File diff is truncated due to size; single-hunk revert is disabled for safety"
                .to_string(),
        ));
    }

    let parsed = parse_unified_diff_hunks(raw_diff);
    let matching: Vec<&ParsedRawHunk> = parsed
        .hunks
        .iter()
        .filter(|h| h.hunk_id == target_hunk_id)
        .collect();
    if matching.is_empty() {
        return Err(StoreError::RuleViolation(format!(
            "Target hunk '{}' was not found in '{}' (file may have changed externally; refresh diff and try again)",
            target_hunk_id, norm
        )));
    }
    if matching.len() > 1 {
        return Err(StoreError::RuleViolation(format!(
            "Ambiguous hunk_id '{}' matched {} identical hunks in '{}'; aborting for safety",
            target_hunk_id,
            matching.len(),
            norm
        )));
    }

    let target = matching[0];
    if !target.line_counts_verified {
        return Err(StoreError::RuleViolation(format!(
            "Hunk '{}' failed line-count verification; refusing to apply reverse patch",
            target_hunk_id
        )));
    }

    // Build minimal valid unified patch relative to repo top-level (preferring verbatim headers from git diff)
    let mut patch = String::new();
    let old_path_hdr = format_git_patch_path("a/", &repo_path);
    let new_path_hdr = format_git_patch_path("b/", &repo_path);
    if let Some(mode) = &parsed.deleted_file_mode {
        patch.push_str(&format!("diff --git {} {}\n", old_path_hdr, new_path_hdr));
        patch.push_str(&format!("deleted file mode {}\n", mode));
        patch.push_str(
            parsed
                .header_old_line
                .as_deref()
                .unwrap_or(&format!("--- {}", old_path_hdr)),
        );
        patch.push('\n');
        patch.push_str(parsed.header_new_line.as_deref().unwrap_or("+++ /dev/null"));
        patch.push('\n');
    } else {
        patch.push_str(
            parsed
                .header_old_line
                .as_deref()
                .unwrap_or(&format!("--- {}", old_path_hdr)),
        );
        patch.push('\n');
        patch.push_str(
            parsed
                .header_new_line
                .as_deref()
                .unwrap_or(&format!("+++ {}", new_path_hdr)),
        );
        patch.push('\n');
    }
    patch.push_str(&target.header);
    patch.push('\n');
    for body_line in &target.raw_body_lines {
        patch.push_str(body_line);
        patch.push('\n');
    }

    // Phase 1: Dry-run check (`git apply --reverse --check --whitespace=nowarn [--index]`)
    let mut check_cmd = make_git_cmd(&ctx.top_level);
    check_cmd.args(["apply", "--reverse", "--check", "--whitespace=nowarn"]);
    if staged_only {
        check_cmd.arg("--index");
    }
    let check_out = run_git_bounded_with_stdin(check_cmd, patch.as_bytes(), GIT_CMD_TIMEOUT)
        .map_err(StoreError::RuleViolation)?;
    if !check_out.status.success() {
        let stderr = String::from_utf8_lossy(&check_out.stderr).trim().to_string();
        return Err(StoreError::RuleViolation(format!(
            "Reverse patch verification failed for hunk '{}': {}",
            target_hunk_id, stderr
        )));
    }

    // Phase 2: Actual reverse apply (`git apply --reverse --whitespace=nowarn [--index]`)
    let mut apply_cmd = make_git_cmd(&ctx.top_level);
    apply_cmd.args(["apply", "--reverse", "--whitespace=nowarn"]);
    if staged_only {
        apply_cmd.arg("--index");
    }
    let apply_out = run_git_bounded_with_stdin(apply_cmd, patch.as_bytes(), GIT_CMD_TIMEOUT)
        .map_err(StoreError::RuleViolation)?;
    if !apply_out.status.success() {
        let stderr = String::from_utf8_lossy(&apply_out.stderr).trim().to_string();
        return Err(StoreError::RuleViolation(format!(
            "Failed to revert hunk '{}': {}",
            target_hunk_id, stderr
        )));
    }

    Ok(GitHunkRevertResult {
        path: norm.clone(),
        hunk_id: target_hunk_id.to_string(),
        reverted: true,
        message: format!(
            "Reverted hunk {} in {}{}",
            &target_hunk_id[..target_hunk_id.len().min(8)],
            norm,
            if staged_only { " (index + working tree)" } else { "" }
        ),
    })
}
