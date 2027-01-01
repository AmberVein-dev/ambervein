use super::doc_drift::{is_doc_like_node, node_display_alias, path_matches_anchor};
use super::{MAX_BOUNDED_DIR_VISITS, NOISY_DIR_FILE_THRESHOLD};
use crate::models::{
    LinkKind, LinkReviewHint, LinkReviewRecommendation, NodeLink, NodeRole, Project, TodoItem,
};
use crate::scanner::{
    normalize_rel, rel_eq_normalized as rel_eq_ci, resolve_node_path, validate_rel_path,
};
use std::fs;
use std::path::{Path, PathBuf};

pub(super) fn is_virtual_node_path(project: &Project, norm_path: &str) -> bool {
    project
        .virtual_nodes
        .iter()
        .any(|v| rel_eq_ci(&normalize_rel(&v.id), norm_path))
}

pub(super) fn is_hidden_node(project: &Project, norm_path: &str) -> bool {
    project
        .hidden_nodes
        .iter()
        .any(|h| rel_eq_ci(&normalize_rel(h), norm_path))
}

/// Zero-token path liveness check: returns true if `raw_path` is root (`""`), a registered
/// `virtual_nodes` entry, or an existing disk path strictly inside `project.root_path`.
pub(super) fn is_logical_path_alive(project: &Project, raw_path: &str) -> bool {
    let norm = normalize_rel(raw_path);
    if norm.is_empty() {
        return true;
    }
    if is_virtual_node_path(project, &norm) {
        return true;
    }
    let Ok(validated) = validate_rel_path(&norm) else {
        return false;
    };
    resolve_node_path(project, &validated).is_ok()
}

/// Endpoint liveness check for logic links: root exists when `project.root_path` is a directory,
/// hidden nodes are treated as dead, virtual nodes are alive, and disk paths must resolve inside root.
pub(super) fn is_link_endpoint_alive(project: &Project, raw_path: &str) -> bool {
    let norm = normalize_rel(raw_path);
    if norm.is_empty() {
        return Path::new(&project.root_path).is_dir();
    }
    if is_hidden_node(project, &norm) {
        return false;
    }
    is_logical_path_alive(project, &norm)
}

pub(super) fn is_converge_role(project: &Project, norm_path: &str) -> bool {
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

pub(super) fn is_converge_logic_link(project: &Project, link: &NodeLink) -> bool {
    if link.kind == Some(LinkKind::Converge) {
        return true;
    }
    let from_norm = normalize_rel(&link.from_path);
    let to_norm = normalize_rel(&link.to_path);
    is_converge_role(project, &from_norm) || is_converge_role(project, &to_norm)
}

pub(super) fn is_dir_anchor_on_disk(project: &Project, norm_path: &str) -> bool {
    if norm_path.is_empty() {
        return Path::new(&project.root_path).is_dir();
    }
    validate_rel_path(norm_path)
        .ok()
        .and_then(|v| resolve_node_path(project, &v).ok())
        .is_some_and(|p| p.is_dir())
}

fn rel_paths_overlap(a: &str, b: &str) -> bool {
    path_matches_anchor(a, b) || path_matches_anchor(b, a)
}

fn is_ignored_dir_name(name: &str, ignore_patterns: &[String]) -> bool {
    const BUILTIN_IGNORED: [&str; 8] = [
        ".git",
        ".ambervein",
        "node_modules",
        "target",
        ".next",
        "__pycache__",
        ".venv",
        ".vs",
    ];
    BUILTIN_IGNORED
        .iter()
        .any(|p| p.eq_ignore_ascii_case(name))
        || ignore_patterns
            .iter()
            .any(|p| p.eq_ignore_ascii_case(name))
}

/// Fast bounded recursive file counter capped at `limit`, skipping symlinks and ignored folders.
fn count_files_bounded(project: &Project, dir_abs: &Path, limit: usize) -> usize {
    if limit == 0 {
        return 0;
    }
    let mut stack: Vec<PathBuf> = vec![dir_abs.to_path_buf()];
    let mut count = 0usize;
    let mut visited_dirs = 0usize;

    while let Some(cur) = stack.pop() {
        visited_dirs += 1;
        if visited_dirs > MAX_BOUNDED_DIR_VISITS {
            break;
        }
        let Ok(entries) = fs::read_dir(&cur) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_symlink() {
                continue;
            }
            if ft.is_file() {
                count += 1;
                if count >= limit {
                    return count;
                }
            } else if ft.is_dir() {
                let name = entry.file_name().to_string_lossy().to_string();
                if !is_ignored_dir_name(&name, &project.ignore_patterns) {
                    stack.push(entry.path());
                }
            }
        }
    }
    count
}

/// Classify a non-converge `NodeLink` into `(doc_path, code_anchor)` for Phase C review & noise checks.
/// Unlike `resolve_doc_drift_link`, this allows empty root `""` as `code_anchor` and preserves dead
/// endpoints so review hints can recommend `Delete` or `Mute`.
pub(super) fn classify_doc_code_link(project: &Project, link: &NodeLink) -> Option<(String, String)> {
    if is_converge_logic_link(project, link) {
        return None;
    }
    let from = normalize_rel(&link.from_path);
    let to = normalize_rel(&link.to_path);
    if from.is_empty() && to.is_empty() {
        return None;
    }
    if rel_eq_ci(&from, &to) {
        return None;
    }
    let from_is_doc = is_doc_like_node(project, &from);
    let to_is_doc = is_doc_like_node(project, &to);
    match (from_is_doc, to_is_doc) {
        (true, false) => Some((from, to)),
        (false, true) => Some((to, from)),
        _ if link.sync_watch == Some(true) => Some((from, to)),
        _ => None,
    }
}

/// Shared coarseness check used by both `audit_project_hygiene` (`NoisyLogicLink`) and Phase C hints.
pub(super) fn noisy_doc_link_reason(project: &Project, doc_path: &str, code_anchor: &str) -> Option<String> {
    let norm_code = normalize_rel(code_anchor);
    let norm_doc = normalize_rel(doc_path);

    if norm_code.is_empty() {
        return Some(
            "Code anchor targets the project root, which is overly coarse for doc-drift alerts; mute or narrow the anchor."
                .to_string(),
        );
    }

    let resolved = validate_rel_path(&norm_code)
        .ok()
        .and_then(|v| resolve_node_path(project, &v).ok())?;

    if !resolved.is_dir() {
        return None;
    }

    if norm_doc.eq_ignore_ascii_case("README.md") {
        return Some(format!(
            "Root README.md linked to directory `{}` causes frequent doc-drift noise; mute sync_watch.",
            norm_code
        ));
    }

    if !norm_code.contains('/') {
        return Some(format!(
            "Code anchor `{}` is a top-level directory and too coarse for doc-drift alerts; mute or narrow to a specific module.",
            norm_code
        ));
    }

    let file_count = count_files_bounded(project, &resolved, NOISY_DIR_FILE_THRESHOLD);
    if file_count >= NOISY_DIR_FILE_THRESHOLD {
        return Some(format!(
            "Code anchor `{}` is a broad directory (>= {} files) that triggers noisy doc-drift alerts; mute or narrow the anchor.",
            norm_code, NOISY_DIR_FILE_THRESHOLD
        ));
    }

    None
}

fn contains_temporary_link_wording(link: &NodeLink) -> bool {
    let combined = format!(
        "{} {}",
        link.label.trim(),
        link.note.as_deref().unwrap_or("").trim()
    );
    if combined.trim().is_empty() {
        return false;
    }

    const CN_KEYWORDS: [&str; 7] = [
        "临时",
        "待迁移",
        "拆分",
        "待重构",
        "一次性",
        "草稿",
        "过渡",
    ];
    if CN_KEYWORDS.iter().any(|kw| combined.contains(kw)) {
        return true;
    }

    const EN_TOKENS: [&str; 12] = [
        "todo",
        "wip",
        "temp",
        "temporary",
        "migrate",
        "migration",
        "migrating",
        "refactor",
        "refactoring",
        "campaign",
        "ephemeral",
        "draft",
    ];
    let lower = combined.to_ascii_lowercase();
    lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|tok| !tok.is_empty() && EN_TOKENS.contains(&tok))
}

fn is_temporary_planning_doc(project: &Project, doc_path: &str) -> bool {
    let norm = normalize_rel(doc_path);
    if norm.is_empty() {
        return false;
    }
    let alias = node_display_alias(project, &norm).unwrap_or_default();
    let combined = format!("{} {}", norm, alias);

    const CN_PLAN_KEYWORDS: [&str; 11] = [
        "提案",
        "方案",
        "战役",
        "计划",
        "规划",
        "待办",
        "排期",
        "迭代",
        "草稿",
        "里程碑",
        "冲刺",
    ];
    if CN_PLAN_KEYWORDS.iter().any(|kw| combined.contains(kw)) {
        return true;
    }

    const EN_PLAN_TOKENS: [&str; 22] = [
        "proposal",
        "proposals",
        "campaign",
        "campaigns",
        "plan",
        "plans",
        "planning",
        "todo",
        "todos",
        "sprint",
        "sprints",
        "milestone",
        "milestones",
        "phase",
        "roadmap",
        "draft",
        "drafts",
        "rfc",
        "rfcs",
        "backlog",
        "checklist",
        "wave",
    ];
    let lower = combined.to_ascii_lowercase();
    lower
        .split(|c: char| !c.is_ascii_alphabetic())
        .any(|tok| !tok.is_empty() && EN_PLAN_TOKENS.contains(&tok))
}

fn link_review_priority(action: LinkReviewRecommendation) -> u8 {
    match action {
        LinkReviewRecommendation::Delete => 0,
        LinkReviewRecommendation::Mute => 1,
        LinkReviewRecommendation::KeepAuto => 2,
    }
}

fn build_link_review_hint(
    project: &Project,
    link: &NodeLink,
    doc_path: String,
    code_anchor: String,
) -> LinkReviewHint {
    let (recommended_action, reason) = if !is_link_endpoint_alive(project, &link.from_path)
        || !is_link_endpoint_alive(project, &link.to_path)
    {
        (
            LinkReviewRecommendation::Delete,
            "One or both link endpoints are missing on disk or hidden on canvas; delete this stale link."
                .to_string(),
        )
    } else if contains_temporary_link_wording(link) {
        (
            LinkReviewRecommendation::Delete,
            "Link label or note indicates a temporary task, migration, or refactor link; delete after completion."
                .to_string(),
        )
    } else if let Some(noisy_reason) = noisy_doc_link_reason(project, &doc_path, &code_anchor) {
        (LinkReviewRecommendation::Mute, noisy_reason)
    } else if is_temporary_planning_doc(project, &doc_path) {
        (
            LinkReviewRecommendation::Mute,
            format!(
                "Completed task/stage references scoped planning/proposal doc `{}`; mute sync_watch to avoid post-completion drift noise.",
                doc_path
            ),
        )
    } else {
        (
            LinkReviewRecommendation::KeepAuto,
            format!(
                "Long-lived architecture/spec doc `{}` linked to specific target `{}`; keep automatic doc-drift watching.",
                doc_path, code_anchor
            ),
        )
    };

    LinkReviewHint {
        link_id: link.id.clone(),
        from_path: link.from_path.clone(),
        to_path: link.to_path.clone(),
        label: link.label.clone(),
        doc_path,
        code_anchor,
        current_sync_watch: link.sync_watch,
        recommended_action,
        reason,
    }
}

/// Zero-token Phase C check invoked when a todo transitions to `Done`:
/// surfaces non-destructive review hints (`KeepAuto` / `Mute` / `Delete`) for relevant
/// non-converge `doc<->code` `node_links` without ever mutating or deleting any link.
pub fn evaluate_todo_done_link_hints(project: &Project, todo: &TodoItem) -> Vec<LinkReviewHint> {
    let mut anchors: Vec<String> = Vec::new();
    if let Some(ref np) = todo.node_path {
        let norm = normalize_rel(np);
        if !norm.is_empty() {
            anchors.push(norm);
        }
    }
    for doc in &todo.related_docs {
        let norm = normalize_rel(doc);
        if !norm.is_empty() && !anchors.iter().any(|a| rel_eq_ci(a, &norm)) {
            anchors.push(norm);
        }
    }
    if anchors.is_empty() {
        return Vec::new();
    }

    let mut hints: Vec<LinkReviewHint> = Vec::new();
    for link in &project.node_links {
        let Some((doc_path, code_anchor)) = classify_doc_code_link(project, link) else {
            continue;
        };
        let from_norm = normalize_rel(&link.from_path);
        let to_norm = normalize_rel(&link.to_path);
        let relevant = anchors
            .iter()
            .any(|a| rel_paths_overlap(a, &from_norm) || rel_paths_overlap(a, &to_norm));
        if relevant {
            hints.push(build_link_review_hint(project, link, doc_path, code_anchor));
        }
    }

    hints.sort_by(|a, b| {
        link_review_priority(a.recommended_action)
            .cmp(&link_review_priority(b.recommended_action))
            .then_with(|| a.link_id.cmp(&b.link_id))
    });
    hints
}

/// Zero-token Phase C check invoked when a business stage transitions to `Done`:
/// surfaces non-destructive review hints (`KeepAuto` / `Mute` / `Delete`) for non-converge
/// `doc<->code` `node_links` bound to `stage_id` or overlapping any todo in `stage_id`.
pub fn evaluate_stage_done_link_hints(project: &Project, stage_id: &str) -> Vec<LinkReviewHint> {
    let stage_id = stage_id.trim();
    if stage_id.is_empty() {
        return Vec::new();
    }

    let stage_bound_paths: Vec<String> = project
        .node_stage_links
        .iter()
        .filter(|(_, sid)| sid.as_str() == stage_id)
        .map(|(k, _)| normalize_rel(k))
        .collect();

    let mut todo_anchors: Vec<String> = Vec::new();
    for todo in &project.todos {
        if todo.stage_id.as_deref() != Some(stage_id) {
            continue;
        }
        if let Some(ref np) = todo.node_path {
            let norm = normalize_rel(np);
            if !norm.is_empty() && !todo_anchors.iter().any(|a| rel_eq_ci(a, &norm)) {
                todo_anchors.push(norm);
            }
        }
        for doc in &todo.related_docs {
            let norm = normalize_rel(doc);
            if !norm.is_empty() && !todo_anchors.iter().any(|a| rel_eq_ci(a, &norm)) {
                todo_anchors.push(norm);
            }
        }
    }

    if stage_bound_paths.is_empty() && todo_anchors.is_empty() {
        return Vec::new();
    }

    let mut hints: Vec<LinkReviewHint> = Vec::new();
    for link in &project.node_links {
        let Some((doc_path, code_anchor)) = classify_doc_code_link(project, link) else {
            continue;
        };
        let from_norm = normalize_rel(&link.from_path);
        let to_norm = normalize_rel(&link.to_path);

        let bound_to_stage = stage_bound_paths
            .iter()
            .any(|p| rel_eq_ci(p, &from_norm) || rel_eq_ci(p, &to_norm));
        let overlaps_stage_todo = todo_anchors
            .iter()
            .any(|a| rel_paths_overlap(a, &from_norm) || rel_paths_overlap(a, &to_norm));

        if bound_to_stage || overlaps_stage_todo {
            hints.push(build_link_review_hint(project, link, doc_path, code_anchor));
        }
    }

    hints.sort_by(|a, b| {
        link_review_priority(a.recommended_action)
            .cmp(&link_review_priority(b.recommended_action))
            .then_with(|| a.link_id.cmp(&b.link_id))
    });
    hints
}
