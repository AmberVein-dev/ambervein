use crate::aliases::is_chinese_locale;
use crate::git_ops::{collect_git_audit_changes, GitAuditFileChange, GitFileKind};
use crate::guardrails::evaluate_project_guardrails;
use crate::guardrails_compiler::evaluate_project_logic_links;
use crate::models::{
    CausalVein, CausalVeinNode, DocDriftAdvisory, DocDriftSource, DocDriftTriggerKind,
    GuardrailFreshness, GuardrailOrigin, HygieneCategory, HygieneIssue, HygienePurgeResult,
    HygieneSummary, LinkKind, LinkReviewHint, LinkReviewRecommendation, NodeLink, NodeRole,
    Project, ProjectHygieneReport, ReviewLifecycle, TodoItem, TodoStatus, VeinFreshness, VeinSide,
};
use crate::scanner::{
    is_path_locked, normalize_rel, rel_eq_normalized as rel_eq_ci, resolve_node_path,
    validate_rel_path,
};
use crate::store::StoreError;
use crate::veins::{evaluate_project_causal_veins, is_vein_path_alive, path_key};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};

/// Minimum total changed lines (insertions + deletions) across a linked code subtree to trigger
/// `DiffThresholdExceeded` when no files were added/deleted and no locked guardrail anchor was touched.
pub const DOC_DRIFT_LINE_THRESHOLD: usize = 40;
const MAX_DRIFT_SAMPLE_FILES: usize = 5;
const NOISY_DIR_FILE_THRESHOLD: usize = 30;
const MAX_BOUNDED_DIR_VISITS: usize = 2000;
const PROXIMITY_DOC_WHITELIST: [&str; 4] = [
    "README.md",
    "ARCHITECTURE.md",
    "SPEC.md",
    "DESIGN.md",
];

fn is_virtual_node_path(project: &Project, norm_path: &str) -> bool {
    project
        .virtual_nodes
        .iter()
        .any(|v| rel_eq_ci(&normalize_rel(&v.id), norm_path))
}

fn is_hidden_node(project: &Project, norm_path: &str) -> bool {
    project
        .hidden_nodes
        .iter()
        .any(|h| rel_eq_ci(&normalize_rel(h), norm_path))
}

/// Zero-token path liveness check: returns true if `raw_path` is root (`""`), a registered
/// `virtual_nodes` entry, or an existing disk path strictly inside `project.root_path`.
fn is_logical_path_alive(project: &Project, raw_path: &str) -> bool {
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
fn is_link_endpoint_alive(project: &Project, raw_path: &str) -> bool {
    let norm = normalize_rel(raw_path);
    if norm.is_empty() {
        return Path::new(&project.root_path).is_dir();
    }
    if is_hidden_node(project, &norm) {
        return false;
    }
    is_logical_path_alive(project, &norm)
}

fn is_converge_role(project: &Project, norm_path: &str) -> bool {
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

fn is_converge_logic_link(project: &Project, link: &NodeLink) -> bool {
    if link.kind == Some(LinkKind::Converge) {
        return true;
    }
    let from_norm = normalize_rel(&link.from_path);
    let to_norm = normalize_rel(&link.to_path);
    is_converge_role(project, &from_norm) || is_converge_role(project, &to_norm)
}

fn is_dir_anchor_on_disk(project: &Project, norm_path: &str) -> bool {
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
fn classify_doc_code_link(project: &Project, link: &NodeLink) -> Option<(String, String)> {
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
fn noisy_doc_link_reason(project: &Project, doc_path: &str, code_anchor: &str) -> Option<String> {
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

/// Zero-token Rust hygiene evaluator: mechanically detects stale/orphan logical metadata,
/// broken architecture logic links, stale guardrails, stale active todo paths, and unpromoted
/// orphan `plan` reviews without touching disk files.
pub fn audit_project_hygiene(project: &Project) -> ProjectHygieneReport {
    let checked_at = Utc::now().to_rfc3339();
    let root_exists = Path::new(&project.root_path).is_dir();
    if !root_exists {
        return ProjectHygieneReport {
            project_id: project.id.clone(),
            project_name: project.name.clone(),
            root_exists: false,
            summary: HygieneSummary::default(),
            issues: Vec::new(),
            checked_at,
        };
    }

    let mut issues: Vec<HygieneIssue> = Vec::new();
    let mut summary = HygieneSummary::default();

    let mut push_orphan = |category: HygieneCategory, raw_path: &str, reason: &str, can_auto_clean: bool| {
        let locked = is_path_locked(raw_path, &project.human_locked_nodes);
        let auto_cleanable = can_auto_clean && !locked;
        let full_reason = if can_auto_clean && locked {
            format!("{}（命中 human_locked_nodes，自动清理将跳过）", reason)
        } else {
            reason.to_string()
        };
        summary.orphan_metadata_count += 1;
        if auto_cleanable {
            summary.auto_cleanable_count += 1;
        }
        issues.push(HygieneIssue {
            category,
            path: raw_path.to_string(),
            label: None,
            reason: full_reason,
            auto_cleanable,
            recommended_action: None,
        });
    };

    // 1. Orphan map keys across non-destructive overlay tables
    for key in project.node_notes.keys() {
        if !key.trim().is_empty() && !is_logical_path_alive(project, key) {
            push_orphan(HygieneCategory::OrphanNote, key, "节点备注指向的路径已不存在", true);
        }
    }
    for key in project.node_aliases.keys() {
        if !key.trim().is_empty() && !is_logical_path_alive(project, key) {
            push_orphan(HygieneCategory::OrphanAlias, key, "节点别名指向的路径已不存在", true);
        }
    }
    for key in project.node_colors.keys() {
        if !key.trim().is_empty() && !is_logical_path_alive(project, key) {
            push_orphan(HygieneCategory::OrphanColor, key, "节点标色指向的路径已不存在", true);
        }
    }
    for key in project.node_triage.keys() {
        if !key.trim().is_empty() && !is_logical_path_alive(project, key) {
            push_orphan(HygieneCategory::OrphanTriage, key, "素材筛选标记指向的路径已不存在", true);
        }
    }
    for key in project.node_stage_links.keys() {
        if !key.trim().is_empty() && !is_logical_path_alive(project, key) {
            push_orphan(HygieneCategory::OrphanStageLink, key, "阶段绑定指向的路径已不存在", true);
        }
    }
    for key in project.node_roles.keys() {
        if !key.trim().is_empty() && !is_logical_path_alive(project, key) {
            push_orphan(HygieneCategory::OrphanNodeRole, key, "特殊节点角色指向的路径已不存在", true);
        }
    }
    for (parent_key, children) in &project.node_orders {
        if !parent_key.trim().is_empty() && !is_logical_path_alive(project, parent_key) {
            push_orphan(HygieneCategory::OrphanOrder, parent_key, "排序配置父目录路径已不存在", true);
        } else {
            for child in children {
                if !child.trim().is_empty() && !is_logical_path_alive(project, child) {
                    push_orphan(
                        HygieneCategory::OrphanOrder,
                        child,
                        "排序列表中的子节点路径已不存在",
                        true,
                    );
                }
            }
        }
    }
    for (node_key, target_parent) in &project.node_parent_overrides {
        if !is_logical_path_alive(project, node_key)
            || (!target_parent.trim().is_empty() && !is_logical_path_alive(project, target_parent))
        {
            push_orphan(
                HygieneCategory::OrphanParentOverride,
                node_key,
                "逻辑父子重排记录指向的路径已不存在",
                true,
            );
        }
    }
    for hidden in &project.hidden_nodes {
        if !hidden.trim().is_empty() && !is_logical_path_alive(project, hidden) {
            push_orphan(
                HygieneCategory::OrphanHiddenNode,
                hidden,
                "逻辑隐藏节点记录对应的磁盘路径已不存在",
                true,
            );
        }
    }
    // Locked nodes pointing to deleted paths are reported (never auto-purged)
    for locked in &project.human_locked_nodes {
        if !locked.trim().is_empty() && !is_logical_path_alive(project, locked) {
            push_orphan(
                HygieneCategory::OrphanLockedNode,
                locked,
                "人工锁定节点指向的路径已不存在（需人工确认清理）",
                false,
            );
        }
    }

    // 2. Broken architecture logic links (reuses guardrails_compiler evaluator)
    let (_fresh_links, broken_links) = evaluate_project_logic_links(project);
    let broken_link_ids: HashSet<String> = broken_links.iter().map(|bl| bl.id.clone()).collect();
    for bl in broken_links {
        summary.broken_link_count += 1;
        issues.push(HygieneIssue {
            category: HygieneCategory::BrokenLogicLink,
            path: format!("{} -> {}", bl.from_path, bl.to_path),
            label: Some(if bl.label.trim().is_empty() {
                bl.id
            } else {
                format!("{} ({})", bl.label, bl.id)
            }),
            reason: bl.reason,
            auto_cleanable: false,
            recommended_action: None,
        });
    }

    // 3. Stale or pending-retire architectural guardrails
    let gr_eval = evaluate_project_guardrails(project, None, None);
    for item in gr_eval.items {
        if item.freshness == GuardrailFreshness::Stale || item.guardrail.retire_proposal.is_some() {
            summary.stale_guardrail_count += 1;
            let reason = if let Some(sr) = item.stale_reason {
                format!("架构护栏过期 [STALE]：{}", sr)
            } else if let Some(ref prop) = item.guardrail.retire_proposal {
                format!("架构护栏待退役审批：{}", prop.reason)
            } else {
                "架构护栏已过期".to_string()
            };
            issues.push(HygieneIssue {
                category: HygieneCategory::StaleGuardrail,
                path: item.guardrail.path,
                label: Some(format!("{} ({})", item.guardrail.title, item.guardrail.id)),
                reason,
                auto_cleanable: false,
                recommended_action: None,
            });
        }
    }

    // 4. Active (non-done) todos pointing to dead node paths
    for todo in &project.todos {
        if todo.status == TodoStatus::Done {
            continue;
        }
        if let Some(ref np) = todo.node_path {
            if !np.trim().is_empty() && !is_logical_path_alive(project, np) {
                summary.stale_todo_count += 1;
                issues.push(HygieneIssue {
                    category: HygieneCategory::StaleTodoPath,
                    path: np.clone(),
                    label: Some(format!("{} ({})", todo.title, todo.id)),
                    reason: "活跃待办绑定的 node_path 已不存在".to_string(),
                    auto_cleanable: false,
                    recommended_action: None,
                });
            }
        }
    }

    // 5. Unpromoted `plan` reviews whose bound todo is already done or missing
    let active_plan_ids: HashSet<&str> = project
        .todos
        .iter()
        .filter(|t| t.status != TodoStatus::Done)
        .filter_map(|t| t.review_id.as_deref())
        .collect();
    for rev in &project.reviews {
        if rev.lifecycle == ReviewLifecycle::Plan && !active_plan_ids.contains(rev.id.as_str()) {
            summary.orphan_plan_count += 1;
            issues.push(HygieneIssue {
                category: HygieneCategory::OrphanPlanReview,
                path: rev.node_path.clone().unwrap_or_default(),
                label: Some(format!("{} ({})", rev.title, rev.id)),
                reason: "活方案（lifecycle='plan'）未晋升为正式评审或无活跃待办绑定".to_string(),
                auto_cleanable: false,
                recommended_action: None,
            });
        }
    }

    // 6. Stale CausalVeins
    let vein_eval = evaluate_project_causal_veins(project);
    for item in vein_eval.items {
        if item.freshness == VeinFreshness::Stale {
            summary.stale_vein_count += 1;
            let (path, reason) = match (item.stale_paths.is_empty(), item.stale_symbols.is_empty())
            {
                (false, false) => {
                    let mut all = item.stale_paths.clone();
                    all.extend(item.stale_symbols.iter().cloned());
                    (
                        all.join(", "),
                        format!(
                            "CausalVein references {} missing or hidden node path(s) and {} stale symbol(s) (stale symbols: {})",
                            item.stale_paths.len(),
                            item.stale_symbols.len(),
                            item.stale_symbols.join(", ")
                        ),
                    )
                }
                (false, true) => (
                    item.stale_paths.join(", "),
                    format!(
                        "CausalVein references {} missing or hidden node path(s)",
                        item.stale_paths.len()
                    ),
                ),
                (true, false) => (
                    item.stale_symbols.join(", "),
                    format!("CausalVein has stale symbols: {}", item.stale_symbols.join(", ")),
                ),
                (true, true) => (
                    item.vein.id.clone(),
                    "CausalVein contains no live nodes".to_string(),
                ),
            };
            issues.push(HygieneIssue {
                category: HygieneCategory::StaleCausalVein,
                path,
                label: Some(format!("{} ({})", item.vein.title, item.vein.id)),
                reason,
                auto_cleanable: false,
                recommended_action: None,
            });
        }
    }

    // 7. Stale `TodoItem.related_docs` on active (non-done) todos
    for todo in &project.todos {
        if todo.status == TodoStatus::Done {
            continue;
        }
        for doc in &todo.related_docs {
            let norm = normalize_rel(doc);
            if norm.is_empty() {
                continue;
            }
            if !is_logical_path_alive(project, &norm) || is_hidden_node(project, &norm) {
                summary.stale_todo_count += 1;
                issues.push(HygieneIssue {
                    category: HygieneCategory::StaleTodoRelatedDoc,
                    path: doc.clone(),
                    label: Some(format!("{} ({})", todo.title, todo.id)),
                    reason: "Active todo related_doc path is missing on disk or hidden on canvas"
                        .to_string(),
                    auto_cleanable: false,
                    recommended_action: None,
                });
            }
        }
    }

    // 8. Noisy Doc-Drift Logic Links (all live non-converge doc<->code links with sync_watch != Some(false);
    // intentionally iterates all `project.node_links` rather than the 24-capped IDE compiled slice)
    for link in &project.node_links {
        if link.sync_watch == Some(false) || broken_link_ids.contains(&link.id) {
            continue;
        }
        let Some((doc_path, code_anchor)) = classify_doc_code_link(project, link) else {
            continue;
        };
        if let Some(reason) = noisy_doc_link_reason(project, &doc_path, &code_anchor) {
            summary.noisy_link_count += 1;
            let from_disp = if link.from_path.trim().is_empty() {
                "."
            } else {
                link.from_path.as_str()
            };
            let to_disp = if link.to_path.trim().is_empty() {
                "."
            } else {
                link.to_path.as_str()
            };
            issues.push(HygieneIssue {
                category: HygieneCategory::NoisyLogicLink,
                path: format!("{} -> {}", from_disp, to_disp),
                label: Some(if link.label.trim().is_empty() {
                    link.id.clone()
                } else {
                    format!("{} ({})", link.label, link.id)
                }),
                reason,
                auto_cleanable: false,
                recommended_action: Some(LinkReviewRecommendation::Mute),
            });
        }
    }

    issues.sort_by(|a, b| {
        a.category
            .cmp(&b.category)
            .then_with(|| a.path.cmp(&b.path))
            .then_with(|| a.label.cmp(&b.label))
    });
    summary.total_issues = issues.len();

    ProjectHygieneReport {
        project_id: project.id.clone(),
        project_name: project.name.clone(),
        root_exists: true,
        summary,
        issues,
        checked_at,
    }
}

/// Safely purge orphan logical metadata keys whose paths no longer exist on disk (and are not
/// `virtual_nodes`). Strictly preserves `human_locked_nodes`, `arch_guardrails`, `node_links`,
/// `todos`, `reviews`, and NEVER touches disk files.
pub fn purge_orphan_metadata(project: &mut Project) -> Result<HygienePurgeResult, String> {
    if !Path::new(&project.root_path).is_dir() {
        return Err(format!(
            "Project root directory does not exist (refusing to purge metadata): {}",
            project.root_path
        ));
    }

    let snapshot = project.clone();
    let locked_nodes = snapshot.human_locked_nodes.clone();
    let mut purged_by_field: BTreeMap<String, usize> = BTreeMap::new();
    let mut skipped_locked_count = 0usize;

    let mut record_purge = |field: &str, count: usize| {
        if count > 0 {
            *purged_by_field.entry(field.to_string()).or_insert(0) += count;
        }
    };

    macro_rules! prune_map {
        ($map:expr, $field:literal) => {{
            let mut removed = 0usize;
            $map.retain(|k, _| {
                if k.trim().is_empty() || is_logical_path_alive(&snapshot, k) {
                    return true;
                }
                if is_path_locked(k, &locked_nodes) {
                    skipped_locked_count += 1;
                    return true;
                }
                removed += 1;
                false
            });
            record_purge($field, removed);
        }};
    }

    prune_map!(project.node_notes, "node_notes");
    prune_map!(project.node_aliases, "node_aliases");
    prune_map!(project.node_colors, "node_colors");
    prune_map!(project.node_triage, "node_triage");
    prune_map!(project.node_stage_links, "node_stage_links");
    prune_map!(project.node_roles, "node_roles");

    // node_parent_overrides: dead node key OR dead non-empty target parent
    {
        let mut removed = 0usize;
        project.node_parent_overrides.retain(|k, parent| {
            let alive = is_logical_path_alive(&snapshot, k)
                && (parent.trim().is_empty() || is_logical_path_alive(&snapshot, parent));
            if alive {
                return true;
            }
            if is_path_locked(k, &locked_nodes) {
                skipped_locked_count += 1;
                return true;
            }
            removed += 1;
            false
        });
        record_purge("node_parent_overrides", removed);
    }

    // node_orders: dead parent keys + dead child entries
    {
        let mut removed = 0usize;
        project.node_orders.retain(|parent_key, children| {
            if !parent_key.trim().is_empty() && !is_logical_path_alive(&snapshot, parent_key) {
                if is_path_locked(parent_key, &locked_nodes) {
                    skipped_locked_count += 1;
                    return true;
                }
                removed += 1;
                return false;
            }
            let before = children.len();
            children.retain(|child| {
                if child.trim().is_empty() || is_logical_path_alive(&snapshot, child) {
                    return true;
                }
                if is_path_locked(child, &locked_nodes) {
                    skipped_locked_count += 1;
                    return true;
                }
                false
            });
            removed += before.saturating_sub(children.len());
            !children.is_empty()
        });
        record_purge("node_orders", removed);
    }

    // hidden_nodes
    {
        let before = project.hidden_nodes.len();
        project.hidden_nodes.retain(|h| {
            if h.trim().is_empty() || is_logical_path_alive(&snapshot, h) {
                return true;
            }
            if is_path_locked(h, &locked_nodes) {
                skipped_locked_count += 1;
                return true;
            }
            false
        });
        record_purge("hidden_nodes", before.saturating_sub(project.hidden_nodes.len()));
    }

    let purged_count: usize = purged_by_field.values().sum();
    let remaining_issues = audit_project_hygiene(project).summary.total_issues;

    Ok(HygienePurgeResult {
        project_id: project.id.clone(),
        purged_count,
        purged_by_field,
        skipped_locked_count,
        remaining_issues,
    })
}

fn escape_shell_double_quoted(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '$' => out.push_str("\\$"),
            '`' => out.push_str("\\`"),
            '\r' | '\n' => out.push(' '),
            other => out.push(other),
        }
    }
    out
}

fn is_windows_style_path(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    (bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/'))
        || raw.starts_with("\\\\")
}

fn normalize_hook_path(raw: &str) -> String {
    let trimmed = raw.trim();
    if cfg!(windows) || is_windows_style_path(trimmed) {
        trimmed.replace('\\', "/")
    } else {
        trimmed.to_string()
    }
}

fn is_bare_default_cli(name: &str) -> bool {
    name.is_empty()
        || name.eq_ignore_ascii_case("ambervein-cli")
        || name.eq_ignore_ascii_case("ambervein-cli.exe")
}

fn format_hook_cli_prefix(cli_binary: &str, cli_exists: bool, store_path: Option<&str>) -> String {
    let norm_bin = normalize_hook_path(cli_binary);
    let bin_part = if !cli_exists || is_bare_default_cli(&norm_bin) {
        "ambervein-cli".to_string()
    } else {
        format!("\"{}\"", escape_shell_double_quoted(&norm_bin))
    };
    let clean_store = store_path
        .map(normalize_hook_path)
        .filter(|s| !s.is_empty());
    match clean_store {
        Some(store) => format!(
            "{} --store \"{}\"",
            bin_part,
            escape_shell_double_quoted(&store)
        ),
        None => bin_part,
    }
}

/// Generate a read-only, opt-in POSIX `git pre-commit` hook template combining staged
/// Architecture Guardrail blocking (L1/L2) and Project Hygiene Doctor checks.
/// Never writes to `.git/hooks/` automatically.
pub fn render_pre_commit_hook_template(project_name: &str, cli_binary: &str) -> String {
    render_pre_commit_hook_template_with_store(project_name, cli_binary, None)
}

/// Generate a read-only `git pre-commit` hook template with optional resolved `AMBERVEIN_STORE_PATH`.
pub fn render_pre_commit_hook_template_with_store(
    project_name: &str,
    cli_binary: &str,
    store_path: Option<&str>,
) -> String {
    let norm_bin = normalize_hook_path(cli_binary);
    let bin = if is_bare_default_cli(&norm_bin) {
        "ambervein-cli"
    } else {
        norm_bin.as_str()
    };
    let escaped_project = escape_shell_double_quoted(project_name);
    let escaped_bin = escape_shell_double_quoted(bin);
    let store_block = store_path
        .map(normalize_hook_path)
        .filter(|s| !s.is_empty())
        .map(|s| {
            let escaped_store = escape_shell_double_quoted(&s);
            format!(
                "if [ -z \"${{AMBERVEIN_STORE_PATH:-}}\" ]; then\n  AMBERVEIN_STORE_PATH=\"{store}\"\nfi\nexport AMBERVEIN_STORE_PATH\n",
                store = escaped_store
            )
        })
        .unwrap_or_default();
    format!(
        r#"#!/bin/sh
# AmberVein Opt-in Pre-Commit Guardrail & Hygiene Gate
# Generated by AmberVein (read-only template; save manually to .git/hooks/pre-commit and chmod +x)

if [ -z "${{AMBERVEIN_BIN:-}}" ]; then
  AMBERVEIN_BIN="{bin}"
fi
{store_block}AMBERVEIN_PROJECT="{project}"

if ! command -v "$AMBERVEIN_BIN" >/dev/null 2>&1 && [ ! -x "$AMBERVEIN_BIN" ]; then
  echo "[AmberVein] CLI not found ($AMBERVEIN_BIN); skipping pre-commit gate."
  exit 0
fi

# 1. Hard gate: block staged L1 (broken guardrail symbols) & L2 (forbidden patterns)
"$AMBERVEIN_BIN" guardrail audit "$AMBERVEIN_PROJECT" --staged --fail-on high
AUDIT_RC=$?
if [ "$AUDIT_RC" -ne 0 ]; then
  echo "[AmberVein] Commit blocked by Architecture Guardrail violation (L1/L2)."
  echo "[AmberVein] Fix the violation or inspect via: \"$AMBERVEIN_BIN\" guardrail audit \"$AMBERVEIN_PROJECT\" --staged"
  exit "$AUDIT_RC"
fi

# 2. Hygiene check: surface orphan metadata / broken logic links / stale guardrails
# Set AMBERVEIN_STRICT_HYGIENE=1 to turn hygiene warnings into a hard commit blocker.
"$AMBERVEIN_BIN" project doctor "$AMBERVEIN_PROJECT" --fail-on-issues >/dev/null 2>&1
DOCTOR_RC=$?
if [ "$DOCTOR_RC" -ne 0 ]; then
  echo "[AmberVein] Hygiene Doctor found stale/orphan entries in project metadata:"
  "$AMBERVEIN_BIN" project doctor "$AMBERVEIN_PROJECT"
  echo "[AmberVein] Tip: run '\"$AMBERVEIN_BIN\" project purge-orphans \"$AMBERVEIN_PROJECT\"' to clean unlocked orphan keys."
  if [ "${{AMBERVEIN_STRICT_HYGIENE:-0}}" = "1" ]; then
    exit "$DOCTOR_RC"
  fi
fi

exit 0
"#,
        bin = escaped_bin,
        store_block = store_block,
        project = escaped_project
    )
}

/// Read-only opt-in hook templates for local Git `pre-commit`, universal AI Agent setup prompt,
/// and reference JSON (`PreToolUse` / `PostToolUse`). Never written to disk automatically by AmberVein.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GuardrailHookTemplates {
    pub project_name: String,
    pub pre_commit_script: String,
    pub pre_commit_path_hint: String,
    pub claude_post_tool_use_json: String,
    #[serde(default)]
    pub claude_pre_tool_use_json: String,
    pub claude_settings_path_hint: String,
    #[serde(default)]
    pub agent_hook_prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cli_binary_exists: Option<bool>,
}

/// Generate read-only opt-in hook templates for a project (Git `pre-commit` + universal Agent Hook prompt + reference JSON).
/// Strictly read-only: never modifies `.git/hooks` or IDE/agent config files.
pub fn render_guardrail_hook_templates(project: &Project) -> GuardrailHookTemplates {
    let mut tpls = render_guardrail_hook_templates_with_runtime_and_locale(
        project,
        "ambervein-cli",
        false,
        None,
        Some("en"),
    );
    tpls.cli_binary_exists = None;
    tpls
}

/// Generate read-only opt-in hook templates with resolved local `ambervein-cli` path and `AMBERVEIN_STORE_PATH`
/// (English baseline).
pub fn render_guardrail_hook_templates_with_runtime(
    project: &Project,
    cli_binary: &str,
    cli_exists: bool,
    store_path: Option<&str>,
) -> GuardrailHookTemplates {
    render_guardrail_hook_templates_with_runtime_and_locale(
        project,
        cli_binary,
        cli_exists,
        store_path,
        Some("en"),
    )
}

/// Generate locale-aware read-only opt-in hook templates with resolved local `ambervein-cli` path,
/// `AMBERVEIN_STORE_PATH`, and a universal AI Agent Hook setup prompt (`en` baseline or `zh-CN`).
/// When `cli_exists` is false, templates safely fall back to bare `ambervein-cli` on `PATH` and expose
/// `cli_binary_exists = Some(false)` so the UI can alert the user honestly.
pub fn render_guardrail_hook_templates_with_runtime_and_locale(
    project: &Project,
    cli_binary: &str,
    cli_exists: bool,
    store_path: Option<&str>,
    locale: Option<&str>,
) -> GuardrailHookTemplates {
    let zh = is_chinese_locale(locale);
    let effective_bin = if cli_exists { cli_binary } else { "ambervein-cli" };
    let pre_commit_script =
        render_pre_commit_hook_template_with_store(&project.name, effective_bin, store_path);
    let cli_prefix = format_hook_cli_prefix(effective_bin, cli_exists, store_path);
    let safe_project = escape_shell_double_quoted(&project.name);
    let post_tool_command = format!(
        "{} guardrail audit \"{}\" --fail-on high",
        cli_prefix, safe_project
    );
    let claude_json_val = serde_json::json!({
        "hooks": {
            "PostToolUse": [
                {
                    "matcher": "Edit|Write|MultiEdit",
                    "hooks": [
                        {
                            "type": "command",
                            "command": post_tool_command
                        }
                    ]
                }
            ]
        }
    });
    let claude_post_tool_use_json =
        serde_json::to_string_pretty(&claude_json_val).unwrap_or_else(|_| "{}".to_string());

    // Zero-`jq`, cross-platform native `--hook-stdin` L2 Causal Vein injector (Windows / macOS / Linux).
    let pre_tool_use_command = format!(
        "{} vein match \"{}\" --hook-stdin --max-chars 2400",
        cli_prefix, safe_project
    );
    let claude_pre_json_val = serde_json::json!({
        "hooks": {
            "PreToolUse": [
                {
                    "matcher": "Read|Edit|Write|MultiEdit",
                    "hooks": [
                        {
                            "type": "command",
                            "command": pre_tool_use_command
                        }
                    ]
                }
            ]
        }
    });
    let claude_pre_tool_use_json =
        serde_json::to_string_pretty(&claude_pre_json_val).unwrap_or_else(|_| "{}".to_string());

    let display_bin = normalize_hook_path(effective_bin);
    let display_store = store_path
        .map(normalize_hook_path)
        .filter(|s| !s.is_empty());
    let agent_hook_prompt = build_universal_agent_hook_prompt(
        &project.name,
        &display_bin,
        cli_exists,
        display_store.as_deref(),
        &pre_tool_use_command,
        &post_tool_command,
        zh,
    );

    GuardrailHookTemplates {
        project_name: project.name.clone(),
        pre_commit_script,
        pre_commit_path_hint: ".git/hooks/pre-commit".to_string(),
        claude_post_tool_use_json,
        claude_pre_tool_use_json,
        claude_settings_path_hint: ".claude/settings.local.json".to_string(),
        agent_hook_prompt,
        cli_binary_exists: Some(cli_exists),
    }
}

fn build_universal_agent_hook_prompt(
    project_name: &str,
    cli_bin: &str,
    cli_exists: bool,
    store_path: Option<&str>,
    pre_tool_cmd: &str,
    post_tool_cmd: &str,
    zh: bool,
) -> String {
    if zh {
        let cli_note = if cli_exists {
            format!("`{}`", cli_bin)
        } else {
            "`ambervein-cli`（当前未探测到绝对路径，请确认其已在系统 PATH 中）".to_string()
        };
        let store_line = store_path
            .map(|s| format!("- 数据文件路径（`AMBERVEIN_STORE_PATH`）：`{}`\n", s))
            .unwrap_or_default();
        format!(
            "请帮我为当前项目「{project}」在你的 AI Agent 环境中无损配置橙脉（AmberVein）本地 Hook 门禁。\n\
             \n\
             ### 1. 本机运行环境\n\
             - 目标项目：`{project}`\n\
             - CLI 可执行文件：{cli_note}\n\
             {store_line}\
             ### 2. 请按你当前宿主支持的 Hook 机制，无损配置以下 2 条命令\n\
             1. **读/改文件前 Hook（如 PreToolUse / BeforeTool，匹配文件读取与编辑工具）**——按目标文件自动精准投喂 L2 因果脉络（零 `jq` 依赖、单会话自动去重、异常静默放行绝不阻塞读写）：\n\
                ```sh\n\
                {pre_cmd}\n\
                ```\n\
                （注：`--hook-stdin` 会自动从 stdin JSON 提取常见宿主的文件路径与会话 ID；若你当前宿主不通过 stdin 传 JSON 而支持文件路径变量，也可改为 `... vein match \"{safe_proj}\" --path \"<target_file>\" --max-chars 2400`。）\n\
             2. **写/改文件后 Hook（如 PostToolUse / AfterTool，匹配文件编辑与写入工具）**——自动审计未提交 Diff 的 L1/L2 架构护栏红线：\n\
                ```sh\n\
                {post_cmd}\n\
                ```\n\
             \n\
             ### 3. 安全与无损要求\n\
             1. 请先确认你当前 Agent 的本地 Hook 配置文件路径与事件格式（优先写入项目级本地忽略配置，避免污染团队 Git 仓库），**完整保留我已有的其他 Hook 配置**，不要覆盖无关内容；\n\
             2. 若你当前宿主暂不支持工具级 Hook，请如实说明，并帮我改用 Git `.git/hooks/pre-commit` 作为提交前红线兜底；\n\
             3. 配置完成后请简明汇报你写入的配置文件路径与生效范围。",
            project = project_name,
            cli_note = cli_note,
            store_line = store_line,
            pre_cmd = pre_tool_cmd,
            safe_proj = escape_shell_double_quoted(project_name),
            post_cmd = post_tool_cmd,
        )
    } else {
        let cli_note = if cli_exists {
            format!("`{}`", cli_bin)
        } else {
            "`ambervein-cli` (absolute path not detected; ensure it is on system PATH)".to_string()
        };
        let store_line = store_path
            .map(|s| format!("- Data file path (`AMBERVEIN_STORE_PATH`): `{}`\n", s))
            .unwrap_or_default();
        format!(
            "Please configure local AmberVein Hook gates for project \"{project}\" inside your AI Agent environment non-destructively.\n\
             \n\
             ### 1. Local Runtime\n\
             - Target project: `{project}`\n\
             - CLI executable: {cli_note}\n\
             {store_line}\
             ### 2. Configure These 2 Commands Using Your Host's Native Hook Schema\n\
             1. **Pre-Tool / Before-Tool Hook (matching file Read/Edit/Write tools)** — injects matched L2 Causal Veins on demand (zero `jq` dependency, per-session deduplicated, never blocks reads/edits on errors):\n\
                ```sh\n\
                {pre_cmd}\n\
                ```\n\
                (Note: `--hook-stdin` natively parses common agent hook stdin JSON payloads for target file path and session ID; if your host passes a file path variable instead of stdin JSON, use `... vein match \"{safe_proj}\" --path \"<target_file>\" --max-chars 2400`.)\n\
             2. **Post-Tool / After-Tool Hook (matching file Edit/Write tools)** — audits uncommitted diffs against L1/L2 architecture guardrails:\n\
                ```sh\n\
                {post_cmd}\n\
                ```\n\
             \n\
             ### 3. Non-Destructive Requirements\n\
             1. Detect your host's native hook config path and event names (prefer a local, git-ignored project config file) and **merge non-destructively**, preserving all existing hooks;\n\
             2. If your host does not support tool-level hooks yet, tell me honestly and offer to set up a Git `.git/hooks/pre-commit` gate instead;\n\
             3. After setup, briefly summarize the exact config file updated and active triggers.",
            project = project_name,
            cli_note = cli_note,
            store_line = store_line,
            pre_cmd = pre_tool_cmd,
            safe_proj = escape_shell_double_quoted(project_name),
            post_cmd = post_tool_cmd,
        )
    }
}

fn path_matches_anchor(changed_path: &str, anchor: &str) -> bool {
    let c = normalize_rel(changed_path);
    let a = normalize_rel(anchor);
    if c.is_empty() || a.is_empty() {
        return false;
    }
    if rel_eq_ci(&c, &a) {
        return true;
    }
    let prefix = format!("{}/", a);
    #[cfg(windows)]
    {
        c.len() > prefix.len()
            && c.get(..prefix.len())
                .is_some_and(|head| head.eq_ignore_ascii_case(&prefix))
    }
    #[cfg(not(windows))]
    {
        c.starts_with(&prefix)
    }
}

fn node_display_alias(project: &Project, norm_path: &str) -> Option<String> {
    if let Some((_, alias)) = project
        .node_aliases
        .iter()
        .find(|(k, v)| !v.trim().is_empty() && rel_eq_ci(&normalize_rel(k), norm_path))
    {
        return Some(alias.trim().to_string());
    }
    project
        .virtual_nodes
        .iter()
        .find(|v| rel_eq_ci(&normalize_rel(&v.id), norm_path))
        .and_then(|v| v.display_name.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
}

/// Heuristic classification of whether a node path represents a documentation/planning/design spec.
/// Code/config extensions are strictly excluded so source files never masquerade as docs.
fn is_doc_like_node(project: &Project, raw_path: &str) -> bool {
    let norm = normalize_rel(raw_path);
    if norm.is_empty() {
        return false;
    }

    let file_name = norm.rsplit('/').next().unwrap_or(&norm);
    let ext_opt = file_name
        .rsplit_once('.')
        .filter(|(stem, _)| !stem.is_empty())
        .map(|(_, ext)| ext.to_ascii_lowercase());

    if let Some(ref ext) = ext_opt {
        if matches!(
            ext.as_str(),
            "md" | "mdx"
                | "markdown"
                | "txt"
                | "rst"
                | "adoc"
                | "org"
                | "csv"
                | "doc"
                | "docx"
                | "pdf"
                | "ppt"
                | "pptx"
                | "xls"
                | "xlsx"
                | "odt"
                | "ods"
                | "odp"
        ) {
            return true;
        }
        // Explicitly exclude code, config, markup, and binary media files from folder/alias heuristics
        if matches!(
            ext.as_str(),
            "rs" | "ts"
                | "tsx"
                | "js"
                | "jsx"
                | "mjs"
                | "cjs"
                | "py"
                | "go"
                | "java"
                | "kt"
                | "swift"
                | "c"
                | "cc"
                | "cpp"
                | "h"
                | "hpp"
                | "cs"
                | "rb"
                | "php"
                | "lua"
                | "json"
                | "toml"
                | "yaml"
                | "yml"
                | "xml"
                | "css"
                | "scss"
                | "less"
                | "html"
                | "htm"
                | "sql"
                | "sh"
                | "bash"
                | "zsh"
                | "ps1"
                | "bat"
                | "cmd"
                | "lock"
                | "png"
                | "jpg"
                | "jpeg"
                | "webp"
                | "gif"
                | "svg"
                | "mp3"
                | "wav"
                | "ogg"
                | "mp4"
                | "webm"
        ) {
            return false;
        }
    }

    // For extensionless directories or virtual planning nodes, check path segments & aliases
    let lower_path = norm.to_ascii_lowercase();
    let doc_segments = [
        "docs",
        "doc",
        "documentation",
        "specs",
        "spec",
        "rfcs",
        "rfc",
        "adr",
        "adrs",
        "design",
        "designs",
        "planning",
        "plan",
        "plans",
        "roadmap",
        "proposals",
        "proposal",
        "prd",
        "gdd",
        "wiki",
        "architecture",
    ];
    for seg in lower_path.split('/') {
        if doc_segments.contains(&seg)
            || seg.ends_with("_roadmap")
            || seg.ends_with("_docs")
            || seg.ends_with("_spec")
        {
            return true;
        }
    }

    let doc_cn_keywords = [
        "立项",
        "规划",
        "策划",
        "设计文档",
        "规格",
        "架构文档",
        "路线图",
        "需求文档",
        "白皮书",
        "说明文档",
    ];
    if doc_cn_keywords.iter().any(|kw| norm.contains(kw)) {
        return true;
    }
    if let Some(alias) = node_display_alias(project, &norm) {
        if doc_cn_keywords.iter().any(|kw| alias.contains(kw)) {
            return true;
        }
    }
    false
}

/// Resolve a `NodeLink` into `(doc_path, code_anchor, explicit_watch)` if it participates in
/// Doc-Drift Radar. Respects `sync_watch` (`Some(false)` mutes, `Some(true)` forces watch,
/// `None` auto-detects non-converge doc<->code links in either direction).
fn resolve_doc_drift_link(project: &Project, link: &NodeLink) -> Option<(String, String, bool)> {
    if link.sync_watch == Some(false) || link.kind == Some(LinkKind::Converge) {
        return None;
    }
    let from = normalize_rel(&link.from_path);
    let to = normalize_rel(&link.to_path);
    if from.is_empty() || to.is_empty() || rel_eq_ci(&from, &to) {
        return None;
    }

    let explicit = link.sync_watch == Some(true);

    let from_is_doc = is_doc_like_node(project, &from);
    let to_is_doc = is_doc_like_node(project, &to);

    let (doc_path, code_anchor) = match (from_is_doc, to_is_doc) {
        (true, false) => (from, to),
        (false, true) => (to, from),
        _ if explicit => (from, to), // Directed convention: upstream `from_path` -> downstream `to_path`
        _ => return None,
    };

    // Skip broken non-virtual doc paths (Hygiene Doctor already reports them as `BrokenLogicLink`)
    if !is_logical_path_alive(project, &doc_path) {
        return None;
    }

    Some((doc_path, code_anchor, explicit))
}

fn change_touches_locked_guardrail(project: &Project, changed_path: &str) -> bool {
    let changed_norm = normalize_rel(changed_path);
    if changed_norm.is_empty() {
        return false;
    }
    for g in &project.arch_guardrails {
        if g.origin != GuardrailOrigin::HumanLocked || g.retire_proposal.is_some() {
            continue;
        }
        let g_norm = normalize_rel(&g.path);
        if g_norm.is_empty() {
            continue;
        }
        if rel_eq_ci(&changed_norm, &g_norm) {
            return true;
        }
        let is_dir_anchor = validate_rel_path(&g_norm)
            .ok()
            .and_then(|v| resolve_node_path(project, &v).ok())
            .is_some_and(|p| p.is_dir());
        if is_dir_anchor && path_matches_anchor(&changed_norm, &g_norm) {
            return true;
        }
    }
    false
}

fn doc_is_updated(changes: &[GitAuditFileChange], doc_path: &str) -> bool {
    changes.iter().any(|c| path_matches_anchor(&c.path, doc_path))
}

fn is_doc_muted_by_node_link(project: &Project, doc_path: &str) -> bool {
    let norm_doc = normalize_rel(doc_path);
    if norm_doc.is_empty() {
        return false;
    }
    project.node_links.iter().any(|link| {
        link.sync_watch == Some(false)
            && (rel_eq_ci(&normalize_rel(&link.from_path), &norm_doc)
                || rel_eq_ci(&normalize_rel(&link.to_path), &norm_doc))
    })
}

struct DriftChangeMetrics {
    triggers: Vec<DocDriftTriggerKind>,
    changed_files: Vec<String>,
    changed_file_count: usize,
    added_file_count: usize,
    deleted_file_count: usize,
    renamed_file_count: usize,
    total_changed_lines: usize,
    touched_guardrail: bool,
}

impl DriftChangeMetrics {
    fn structural_file_ops(&self) -> usize {
        self.added_file_count
            + self.deleted_file_count
            + self.renamed_file_count
    }

    fn reason_summary_en(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if self.structural_file_ops() > 0 {
            let mut ops = Vec::new();
            if self.added_file_count > 0 {
                ops.push(format!("{} added", self.added_file_count));
            }
            if self.deleted_file_count > 0 {
                ops.push(format!("{} deleted", self.deleted_file_count));
            }
            if self.renamed_file_count > 0 {
                ops.push(format!("{} renamed", self.renamed_file_count));
            }
            parts.push(ops.join("/"));
        }
        if self.touched_guardrail {
            parts.push("locked guardrail anchor touched".to_string());
        }
        if self.total_changed_lines >= DOC_DRIFT_LINE_THRESHOLD {
            parts.push(format!("{} lines changed", self.total_changed_lines));
        }
        parts.join(", ")
    }
}

fn evaluate_matched_changes(
    project: &Project,
    matched: &[&GitAuditFileChange],
) -> Option<DriftChangeMetrics> {
    if matched.is_empty() {
        return None;
    }

    let mut added_file_count = 0usize;
    let mut deleted_file_count = 0usize;
    let mut renamed_file_count = 0usize;
    let mut total_changed_lines = 0usize;
    let mut touched_guardrail = false;

    for c in matched {
        match c.kind {
            GitFileKind::Added | GitFileKind::Untracked => added_file_count += 1,
            GitFileKind::Deleted => deleted_file_count += 1,
            GitFileKind::Renamed => renamed_file_count += 1,
            GitFileKind::Modified | GitFileKind::Conflicted => {}
        }
        total_changed_lines = total_changed_lines
            .saturating_add(c.added_lines.len())
            .saturating_add(c.deleted_line_count);
        if !touched_guardrail && change_touches_locked_guardrail(project, &c.path) {
            touched_guardrail = true;
        }
    }

    let mut triggers: Vec<DocDriftTriggerKind> = Vec::new();
    if added_file_count > 0 || deleted_file_count > 0 || renamed_file_count > 0 {
        triggers.push(DocDriftTriggerKind::StructuralFileChange);
    }
    if touched_guardrail {
        triggers.push(DocDriftTriggerKind::GuardrailAnchorTouched);
    }
    if total_changed_lines >= DOC_DRIFT_LINE_THRESHOLD {
        triggers.push(DocDriftTriggerKind::DiffThresholdExceeded);
    }

    if triggers.is_empty() {
        return None;
    }

    let mut changed_files: Vec<String> = matched.iter().map(|c| c.path.clone()).collect();
    changed_files.sort();
    changed_files.dedup();
    let changed_file_count = changed_files.len();
    changed_files.truncate(MAX_DRIFT_SAMPLE_FILES);

    Some(DriftChangeMetrics {
        triggers,
        changed_files,
        changed_file_count,
        added_file_count,
        deleted_file_count,
        renamed_file_count,
        total_changed_lines,
        touched_guardrail,
    })
}

fn push_reverse_edge(
    rev_adj: &mut HashMap<String, Vec<String>>,
    upstream_raw: &str,
    downstream_raw: &str,
) {
    let up = normalize_rel(upstream_raw);
    let down = normalize_rel(downstream_raw);
    if up.is_empty() || down.is_empty() || rel_eq_ci(&up, &down) {
        return;
    }
    let entry = rev_adj.entry(path_key(&down)).or_default();
    if !entry.iter().any(|existing| rel_eq_ci(existing, &up)) {
        entry.push(up);
    }
}

fn collect_vein_graph(
    project: &Project,
    vein: &CausalVein,
) -> (HashMap<String, Vec<String>>, Vec<String>) {
    fn walk_node(
        project: &Project,
        node: &CausalVeinNode,
        inherited_side: Option<VeinSide>,
        rev_adj: &mut HashMap<String, Vec<String>>,
        live_nodes: &mut Vec<String>,
        seen_live: &mut HashSet<String>,
    ) {
        let norm = normalize_rel(&node.path);
        if !norm.is_empty()
            && is_vein_path_alive(project, &norm)
            && seen_live.insert(path_key(&norm))
        {
            live_nodes.push(norm.clone());
        }
        for child in &node.branches {
            let effective_side = child.side.or(inherited_side);
            if effective_side == Some(VeinSide::Upstream) {
                // Bilateral upstream wing (including nested grandchildren): `child` is upstream basis of `node`
                push_reverse_edge(rev_adj, &child.path, &node.path);
            } else {
                push_reverse_edge(rev_adj, &node.path, &child.path);
            }
            walk_node(project, child, effective_side, rev_adj, live_nodes, seen_live);
        }
    }

    let mut rev_adj: HashMap<String, Vec<String>> = HashMap::new();
    let mut live_nodes: Vec<String> = Vec::new();
    let mut seen_live: HashSet<String> = HashSet::new();

    for pair in vein.spine.windows(2) {
        push_reverse_edge(&mut rev_adj, &pair[0].path, &pair[1].path);
    }
    for node in &vein.spine {
        walk_node(project, node, node.side, &mut rev_adj, &mut live_nodes, &mut seen_live);
    }
    for cl in &vein.cross_links {
        push_reverse_edge(&mut rev_adj, &cl.from_path, &cl.to_path);
        for ep in [&cl.from_path, &cl.to_path] {
            let norm = normalize_rel(ep);
            if !norm.is_empty()
                && is_vein_path_alive(project, &norm)
                && seen_live.insert(path_key(&norm))
            {
                live_nodes.push(norm);
            }
        }
    }

    (rev_adj, live_nodes)
}

fn collect_causal_vein_drift(
    project: &Project,
    changes: &[GitAuditFileChange],
    out: &mut Vec<DocDriftAdvisory>,
) {
    for vein in &project.causal_veins {
        let (rev_adj, live_nodes) = collect_vein_graph(project, vein);
        if live_nodes.is_empty() {
            continue;
        }

        for u in &live_nodes {
            if is_doc_like_node(project, u) {
                continue;
            }
            let matched: Vec<&GitAuditFileChange> = changes
                .iter()
                .filter(|c| path_matches_anchor(&c.path, u) && !is_doc_like_node(project, &c.path))
                .collect();
            let Some(metrics) = evaluate_matched_changes(project, &matched) else {
                continue;
            };

            let mut visited: HashSet<String> = HashSet::new();
            let mut queue: VecDeque<String> = VecDeque::new();
            let mut nearest_doc_keys: HashSet<String> = HashSet::new();

            let u_key = path_key(u);
            visited.insert(u_key.clone());
            if let Some(preds) = rev_adj.get(&u_key) {
                for p in preds {
                    if visited.insert(path_key(p)) {
                        queue.push_back(p.clone());
                    }
                }
            }

            while let Some(cand) = queue.pop_front() {
                if is_doc_like_node(project, &cand) {
                    // Stop-at-First-Doc circuit breaker: never walk upstream past the nearest doc
                    nearest_doc_keys.insert(path_key(&cand));
                    if is_vein_path_alive(project, &cand) && !doc_is_updated(changes, &cand) {
                        let doc_alias = node_display_alias(project, &cand);
                        let doc_display = match &doc_alias {
                            Some(alias) => format!("{} ({})", alias, cand),
                            None => cand.clone(),
                        };
                        let message = format!(
                            "Doc-drift advisory (non-blocking, CausalVein '{}'): downstream `{}` underwent structural changes ({}), while upstream doc `{}` was not updated alongside it. Please ask the human whether to sync this doc (never silently rewrite specs/docs).",
                            vein.title,
                            u,
                            metrics.reason_summary_en(),
                            doc_display
                        );
                        out.push(DocDriftAdvisory {
                            link_id: vein.id.clone(),
                            link_label: vein.title.clone(),
                            source: DocDriftSource::CausalVein,
                            source_id: Some(vein.id.clone()),
                            is_low_priority_reference: false,
                            doc_path: cand,
                            doc_alias,
                            code_anchor: u.clone(),
                            triggers: metrics.triggers.clone(),
                            changed_files: metrics.changed_files.clone(),
                            changed_file_count: metrics.changed_file_count,
                            added_file_count: metrics.added_file_count,
                            deleted_file_count: metrics.deleted_file_count,
                            total_changed_lines: metrics.total_changed_lines,
                            explicit_watch: false,
                            message,
                        });
                    }
                    continue;
                }

                if let Some(preds) = rev_adj.get(&path_key(&cand)) {
                    for p in preds {
                        if visited.insert(path_key(p)) {
                            queue.push_back(p.clone());
                        }
                    }
                }
            }

            // Change-intensity tiering: attach folded low-priority root-doc reference ONLY on high-intensity change
            let structural_ops = metrics.structural_file_ops();
            let high_intensity = metrics.touched_guardrail
                || (structural_ops > 0 && is_dir_anchor_on_disk(project, u))
                || structural_ops >= 2;
            if high_intensity {
                if let Some(first_node) = vein.spine.first() {
                    let root_doc = normalize_rel(&first_node.path);
                    let root_key = path_key(&root_doc);
                    if !root_doc.is_empty()
                        && !rel_eq_ci(&root_doc, u)
                        && !nearest_doc_keys.contains(&root_key)
                        && is_doc_like_node(project, &root_doc)
                        && is_vein_path_alive(project, &root_doc)
                        && !doc_is_updated(changes, &root_doc)
                    {
                        let doc_alias = node_display_alias(project, &root_doc);
                        let doc_display = match &doc_alias {
                            Some(alias) => format!("{} ({})", alias, root_doc),
                            None => root_doc.clone(),
                        };
                        let message = format!(
                            "Low-priority root-doc reference (non-blocking, CausalVein '{}'): high-intensity changes in `{}` ({}) may warrant reviewing top-level doc `{}` for alignment (never silently rewrite specs/docs).",
                            vein.title,
                            u,
                            metrics.reason_summary_en(),
                            doc_display
                        );
                        out.push(DocDriftAdvisory {
                            link_id: vein.id.clone(),
                            link_label: vein.title.clone(),
                            source: DocDriftSource::CausalVein,
                            source_id: Some(vein.id.clone()),
                            is_low_priority_reference: true,
                            doc_path: root_doc,
                            doc_alias,
                            code_anchor: u.clone(),
                            triggers: metrics.triggers.clone(),
                            changed_files: metrics.changed_files.clone(),
                            changed_file_count: metrics.changed_file_count,
                            added_file_count: metrics.added_file_count,
                            deleted_file_count: metrics.deleted_file_count,
                            total_changed_lines: metrics.total_changed_lines,
                            explicit_watch: false,
                            message,
                        });
                    }
                }
            }
        }
    }
}

fn collect_node_link_drift(
    project: &Project,
    changes: &[GitAuditFileChange],
    out: &mut Vec<DocDriftAdvisory>,
) {
    for link in &project.node_links {
        let Some((doc_path, code_anchor, explicit_watch)) = resolve_doc_drift_link(project, link)
        else {
            continue;
        };

        // Suppress if the documentation/planning node (or any file inside a doc directory) was updated
        if doc_is_updated(changes, &doc_path) {
            continue;
        }

        // Collect downstream changes matching `code_anchor` (excluding any overlap with `doc_path`)
        let matched: Vec<&GitAuditFileChange> = changes
            .iter()
            .filter(|c| {
                path_matches_anchor(&c.path, &code_anchor)
                    && !path_matches_anchor(&c.path, &doc_path)
            })
            .collect();

        let Some(metrics) = evaluate_matched_changes(project, &matched) else {
            continue;
        };

        let doc_alias = node_display_alias(project, &doc_path);
        let doc_display = match &doc_alias {
            Some(alias) => format!("{} ({})", alias, doc_path),
            None => doc_path.clone(),
        };

        let mut reason_parts: Vec<String> = Vec::new();
        if metrics.structural_file_ops() > 0 {
            let mut ops = Vec::new();
            if metrics.added_file_count > 0 {
                ops.push(format!("{} added", metrics.added_file_count));
            }
            if metrics.deleted_file_count > 0 {
                ops.push(format!("{} deleted", metrics.deleted_file_count));
            }
            if metrics.renamed_file_count > 0 {
                ops.push(format!("{} renamed", metrics.renamed_file_count));
            }
            reason_parts.push(ops.join("/"));
        }
        if metrics.touched_guardrail {
            reason_parts.push("locked guardrail anchor touched".to_string());
        }
        if metrics.total_changed_lines >= DOC_DRIFT_LINE_THRESHOLD {
            reason_parts.push(format!("{} lines changed", metrics.total_changed_lines));
        }

        let link_desc = if link.label.trim().is_empty() {
            "Map Link".to_string()
        } else {
            format!("Map Link '{}'", link.label.trim())
        };
        let message = format!(
            "Doc-drift advisory (non-blocking, {}): downstream `{}` underwent structural changes ({}), while linked doc `{}` was not updated alongside it. Please ask the human whether to sync this doc (never silently rewrite specs/docs).",
            link_desc,
            code_anchor,
            reason_parts.join(", "),
            doc_display
        );

        out.push(DocDriftAdvisory {
            link_id: link.id.clone(),
            link_label: link.label.clone(),
            source: DocDriftSource::NodeLink,
            source_id: Some(link.id.clone()),
            is_low_priority_reference: false,
            doc_path,
            doc_alias,
            code_anchor,
            triggers: metrics.triggers,
            changed_files: metrics.changed_files,
            changed_file_count: metrics.changed_file_count,
            added_file_count: metrics.added_file_count,
            deleted_file_count: metrics.deleted_file_count,
            total_changed_lines: metrics.total_changed_lines,
            explicit_watch,
            message,
        });
    }
}

fn collect_active_todo_drift(
    project: &Project,
    changes: &[GitAuditFileChange],
    out: &mut Vec<DocDriftAdvisory>,
) {
    for todo in &project.todos {
        if todo.status == TodoStatus::Done || todo.related_docs.is_empty() {
            continue;
        }
        let Some(raw_node_path) = todo.node_path.as_deref() else {
            continue;
        };
        let code_anchor = normalize_rel(raw_node_path);
        if code_anchor.is_empty() {
            continue;
        }

        let mut seen_docs: HashSet<String> = HashSet::new();
        for raw_doc in &todo.related_docs {
            let doc_path = normalize_rel(raw_doc);
            if doc_path.is_empty()
                || rel_eq_ci(&doc_path, &code_anchor)
                || !seen_docs.insert(path_key(&doc_path))
            {
                continue;
            }
            if !is_vein_path_alive(project, &doc_path)
                || doc_is_updated(changes, &doc_path)
                || is_doc_muted_by_node_link(project, &doc_path)
            {
                continue;
            }

            let matched: Vec<&GitAuditFileChange> = changes
                .iter()
                .filter(|c| {
                    path_matches_anchor(&c.path, &code_anchor)
                        && !path_matches_anchor(&c.path, &doc_path)
                })
                .collect();
            let Some(metrics) = evaluate_matched_changes(project, &matched) else {
                continue;
            };

            let doc_alias = node_display_alias(project, &doc_path);
            let doc_display = match &doc_alias {
                Some(alias) => format!("{} ({})", alias, doc_path),
                None => doc_path.clone(),
            };
            let message = format!(
                "Doc-drift advisory (non-blocking, ActiveTodo '{}'): `{}` underwent structural changes ({}), while todo-linked doc `{}` was not updated alongside it. Please ask the human whether to sync this doc (never silently rewrite specs/docs).",
                todo.title,
                code_anchor,
                metrics.reason_summary_en(),
                doc_display
            );

            out.push(DocDriftAdvisory {
                link_id: todo.id.clone(),
                link_label: todo.title.clone(),
                source: DocDriftSource::ActiveTodo,
                source_id: Some(todo.id.clone()),
                is_low_priority_reference: false,
                doc_path,
                doc_alias,
                code_anchor: code_anchor.clone(),
                triggers: metrics.triggers,
                changed_files: metrics.changed_files,
                changed_file_count: metrics.changed_file_count,
                added_file_count: metrics.added_file_count,
                deleted_file_count: metrics.deleted_file_count,
                total_changed_lines: metrics.total_changed_lines,
                explicit_watch: false,
                message,
            });
        }
    }
}

fn find_whitelist_docs_in_dir(project: &Project, dir_rel: &str) -> Vec<String> {
    let dir_abs = if dir_rel.is_empty() {
        resolve_node_path(project, "").ok()
    } else {
        validate_rel_path(dir_rel)
            .ok()
            .and_then(|v| resolve_node_path(project, &v).ok())
    };
    let Some(dir_abs) = dir_abs else {
        return Vec::new();
    };
    if !dir_abs.is_dir() {
        return Vec::new();
    }

    let Ok(entries) = fs::read_dir(&dir_abs) else {
        return Vec::new();
    };
    let mut matched_names: Vec<String> = Vec::new();
    for entry in entries.flatten() {
        let fname = entry.file_name().to_string_lossy().to_string();
        if PROXIMITY_DOC_WHITELIST
            .iter()
            .any(|w| w.eq_ignore_ascii_case(&fname))
        {
            matched_names.push(fname);
        }
    }
    matched_names.sort();

    let mut found: Vec<String> = Vec::new();
    for fname in matched_names {
        let cand_rel = if dir_rel.is_empty() {
            fname
        } else {
            format!("{}/{}", dir_rel, fname)
        };
        let Ok(validated) = validate_rel_path(&cand_rel) else {
            continue;
        };
        if is_hidden_node(project, &validated) {
            continue;
        }
        let Ok(resolved) = resolve_node_path(project, &validated) else {
            continue;
        };
        if resolved.is_file() {
            found.push(validated);
        }
    }
    found
}

fn collect_proximity_doc_drift(
    project: &Project,
    changes: &[GitAuditFileChange],
    out: &mut Vec<DocDriftAdvisory>,
) {
    // Map normalized doc key -> (canonical doc_path, aggregated matching code changes)
    let mut grouped: BTreeMap<String, (String, Vec<&GitAuditFileChange>)> = BTreeMap::new();

    for c in changes {
        let norm_change = normalize_rel(&c.path);
        if norm_change.is_empty() || is_doc_like_node(project, &norm_change) {
            continue;
        }

        let is_structural_op = matches!(
            c.kind,
            GitFileKind::Added
                | GitFileKind::Untracked
                | GitFileKind::Deleted
                | GitFileKind::Renamed
        );
        let touched_guardrail = change_touches_locked_guardrail(project, &norm_change);
        if !is_structural_op && !touched_guardrail {
            continue;
        }

        let mut current_dir: Option<&str> = match norm_change.rsplit_once('/') {
            Some((dir, _)) => Some(dir),
            None => Some(""),
        };

        for _step in 0..=2 {
            let Some(dir_rel) = current_dir else {
                break;
            };
            for doc_path in find_whitelist_docs_in_dir(project, dir_rel) {
                // Project Root README.md Anti-Spam Rule: only allow root README.md on locked guardrail touch
                if doc_path.eq_ignore_ascii_case("README.md") && !touched_guardrail {
                    continue;
                }
                if doc_is_updated(changes, &doc_path)
                    || is_doc_muted_by_node_link(project, &doc_path)
                {
                    continue;
                }
                let entry = grouped
                    .entry(path_key(&doc_path))
                    .or_insert_with(|| (doc_path, Vec::new()));
                if !entry
                    .1
                    .iter()
                    .any(|existing| rel_eq_ci(&normalize_rel(&existing.path), &norm_change))
                {
                    entry.1.push(c);
                }
            }

            current_dir = if dir_rel.is_empty() {
                None
            } else {
                match dir_rel.rsplit_once('/') {
                    Some((parent, _)) => Some(parent),
                    None => Some(""),
                }
            };
        }
    }

    for (_key, (doc_path, matched)) in grouped {
        let Some(metrics) = evaluate_matched_changes(project, &matched) else {
            continue;
        };

        let code_anchor = match doc_path.rsplit_once('/') {
            Some((dir, _)) if !dir.is_empty() => dir.to_string(),
            _ if metrics.changed_files.len() == 1 => metrics.changed_files[0].clone(),
            _ => ".".to_string(),
        };

        let doc_alias = node_display_alias(project, &doc_path);
        let doc_display = match &doc_alias {
            Some(alias) => format!("{} ({})", alias, doc_path),
            None => doc_path.clone(),
        };
        let message = format!(
            "Doc-drift advisory (non-blocking, ProximityDoc): structural changes under `{}` ({}) occurred near `{}` without updating it. Please ask the human whether to sync this doc (never silently rewrite specs/docs).",
            code_anchor,
            metrics.reason_summary_en(),
            doc_display
        );

        out.push(DocDriftAdvisory {
            link_id: format!("prox:{}", doc_path),
            link_label: "Proximity doc".to_string(),
            source: DocDriftSource::ProximityDoc,
            source_id: Some(doc_path.clone()),
            is_low_priority_reference: false,
            doc_path,
            doc_alias,
            code_anchor,
            triggers: metrics.triggers,
            changed_files: metrics.changed_files,
            changed_file_count: metrics.changed_file_count,
            added_file_count: metrics.added_file_count,
            deleted_file_count: metrics.deleted_file_count,
            total_changed_lines: metrics.total_changed_lines,
            explicit_watch: false,
            message,
        });
    }
}

fn drift_priority_rank(adv: &DocDriftAdvisory) -> u8 {
    match adv.source {
        DocDriftSource::CausalVein if !adv.is_low_priority_reference => 0,
        DocDriftSource::NodeLink => 1,
        DocDriftSource::ActiveTodo => 2,
        DocDriftSource::ProximityDoc => 3,
        DocDriftSource::CausalVein => 4,
    }
}

/// Zero-token multi-source reverse Doc-Drift Radar: inspects already-collected Git changes across
/// 4 prioritized sources (`CausalVein` with Stop-at-First-Doc -> `NodeLink` -> `ActiveTodo` ->
/// `ProximityDoc` whitelist fallback) and emits deduplicated non-blocking advisories ONLY when
/// downstream code undergoes structural changes while linked docs were not modified alongside it.
pub fn detect_doc_drift(
    project: &Project,
    changes: &[GitAuditFileChange],
) -> Vec<DocDriftAdvisory> {
    if changes.is_empty() {
        return Vec::new();
    }

    let mut raw: Vec<DocDriftAdvisory> = Vec::new();
    collect_causal_vein_drift(project, changes, &mut raw);
    collect_node_link_drift(project, changes, &mut raw);
    collect_active_todo_drift(project, changes, &mut raw);
    collect_proximity_doc_drift(project, changes, &mut raw);

    // Sort by (priority_rank, deterministic tie-breaker) so highest-priority source wins per doc_path
    raw.sort_by(|a, b| {
        drift_priority_rank(a)
            .cmp(&drift_priority_rank(b))
            .then_with(|| a.doc_path.cmp(&b.doc_path))
            .then_with(|| a.source.cmp(&b.source))
            .then_with(|| a.code_anchor.cmp(&b.code_anchor))
            .then_with(|| a.link_id.cmp(&b.link_id))
    });

    let mut seen_docs: HashSet<String> = HashSet::new();
    let mut advisories: Vec<DocDriftAdvisory> = Vec::new();
    for adv in raw {
        if seen_docs.insert(path_key(&adv.doc_path)) {
            advisories.push(adv);
        }
    }

    advisories.sort_by(|a, b| {
        a.doc_path
            .cmp(&b.doc_path)
            .then_with(|| a.source.cmp(&b.source))
            .then_with(|| a.code_anchor.cmp(&b.code_anchor))
            .then_with(|| a.link_id.cmp(&b.link_id))
    });
    advisories
}

/// Convenience wrapper that collects Git changes via `git_ops` and runs `detect_doc_drift`.
pub fn audit_project_doc_drift(
    project: &Project,
    staged_only: bool,
    commit_hash: Option<&str>,
) -> Result<Vec<DocDriftAdvisory>, StoreError> {
    let (is_git_repo, changes) = collect_git_audit_changes(project, staged_only, commit_hash)?;
    if !is_git_repo || changes.is_empty() {
        return Ok(Vec::new());
    }
    Ok(detect_doc_drift(project, &changes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{
        ArchGuardrail, GuardrailOrigin, IdeSyncConfig, NodeLink, ReviewDecision, ReviewRecord,
        TodoItem, TodoPriority, VirtualNode,
    };
    use std::collections::HashMap;
    use std::fs;
    use uuid::Uuid;

    fn mk_test_project(root: &Path) -> Project {
        Project {
            id: "hygiene_demo".to_string(),
            name: "HygieneDemo".to_string(),
            root_path: root.to_string_lossy().to_string(),
            template_id: "software_dev".to_string(),
            description: String::new(),
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
            ignore_patterns: vec![],
            stages: vec![],
            reviews: vec![],
            todos: vec![],
            version_finals: HashMap::new(),
            node_stage_links: HashMap::new(),
            node_notes: HashMap::new(),
            custom_fields: HashMap::new(),
            node_parent_overrides: HashMap::new(),
            node_orders: HashMap::new(),
            human_locked_nodes: vec![],
            change_notices: vec![],
            node_aliases: HashMap::new(),
            virtual_nodes: vec![],
            hidden_nodes: vec![],
            node_links: vec![],
            node_colors: HashMap::new(),
            node_triage: HashMap::new(),
            node_roles: HashMap::new(),
            sub_canvases: vec![],
            arch_guardrails: vec![],
            causal_veins: vec![],
            guardrail_changelog: vec![],
            ide_sync: IdeSyncConfig::default(),
            alias_language: None,
            git_sync_enabled: false,
        }
    }

    #[test]
    fn audits_orphans_broken_links_stale_guardrails_and_purges_respecting_locks() {
        let tmp = std::env::temp_dir().join(format!("ambervein_hygiene_{}", Uuid::new_v4()));
        fs::create_dir_all(tmp.join("src")).unwrap();
        fs::write(tmp.join("src/live.rs"), "pub fn alive() {}\n").unwrap();

        let mut p = mk_test_project(&tmp);
        // Live entries (must survive)
        p.node_notes
            .insert("src/live.rs".to_string(), "正常备注".to_string());
        p.virtual_nodes.push(VirtualNode {
            id: "virtual_plan".to_string(),
            parent_path: String::new(),
            name: "virtual_plan".to_string(),
            display_name: Some("规划虚拟节点".to_string()),
            is_dir: false,
            role: None,
            created_at: "2026-01-01T00:00:00Z".to_string(),
        });
        p.node_notes
            .insert("virtual_plan".to_string(), "虚拟节点备注应保留".to_string());

        // Dead unlocked entries (must be detected AND purged)
        p.node_notes
            .insert("crates/app-core/old.rs".to_string(), "旧改名残留".to_string());
        p.node_aliases
            .insert("crates/app-server".to_string(), "旧服务端别名".to_string());
        p.node_stage_links
            .insert("crates/app-cli".to_string(), "stage-1".to_string());
        p.node_orders.insert(
            String::new(),
            vec!["src/live.rs".to_string(), "crates/ghost.rs".to_string()],
        );

        // Dead locked entry (must be detected, NEVER auto-purged)
        p.human_locked_nodes.push("locked/deleted.rs".to_string());
        p.node_notes
            .insert("locked/deleted.rs".to_string(), "被锁定路径的备注".to_string());

        // Broken logic link
        p.node_links.push(NodeLink {
            id: "lnk-broken".to_string(),
            from_path: "src/live.rs".to_string(),
            to_path: "src/removed.rs".to_string(),
            label: "断链".to_string(),
            note: None,
            color: None,
            from_port: None,
            to_port: None,
            kind: None,
            flow_state: None,
            sync_watch: None,
            created_at: "2026-01-01T00:00:00Z".to_string(),
        });

        // Stale guardrail
        p.arch_guardrails.push(ArchGuardrail {
            id: "gr-stale".to_string(),
            title: "过期规则".to_string(),
            why_it_matters: "test".to_string(),
            path: "src/deleted_engine.rs".to_string(),
            symbols: vec!["run".to_string()],
            scope: None,
            when_to_use: "test".to_string(),
            anti_pattern: "test".to_string(),
            forbidden_patterns: vec![],
            origin: GuardrailOrigin::HumanLocked,
            supersedes: vec![],
            retire_proposal: None,
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        });

        // Active todo with stale path + Done todo with stale path (done should NOT nag)
        p.todos.push(TodoItem {
            id: "todo-active".to_string(),
            title: "进行中任务".to_string(),
            node_path: Some("src/gone.rs".to_string()),
            stage_id: None,
            status: TodoStatus::InProgress,
            priority: TodoPriority::Medium,
            assignee: "AI".to_string(),
            start_date: None,
            due_date: None,
            tags: vec![],
            context: None,
            review_id: None,
            commit_hash: None,
            dispatch_mode: None,
            claimed_by: None,
            claimed_at: None,
            worktree_branch: None,
            related_docs: vec![],
            verification_matrix: vec![],
            review_pins: vec![],
            evidences: vec![],
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        });
        p.todos.push(TodoItem {
            id: "todo-done".to_string(),
            title: "已完成历史任务".to_string(),
            node_path: Some("src/ancient.rs".to_string()),
            stage_id: None,
            status: TodoStatus::Done,
            priority: TodoPriority::Low,
            assignee: "AI".to_string(),
            start_date: None,
            due_date: None,
            tags: vec![],
            context: None,
            review_id: Some("rev-orphan-plan".to_string()),
            commit_hash: None,
            dispatch_mode: None,
            claimed_by: None,
            claimed_at: None,
            worktree_branch: None,
            related_docs: vec![],
            verification_matrix: vec![],
            review_pins: vec![],
            evidences: vec![],
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        });

        // Unpromoted plan bound to an already-done todo
        p.reviews.push(ReviewRecord {
            id: "rev-orphan-plan".to_string(),
            stage_id: None,
            node_path: Some("src/live.rs".to_string()),
            title: "忘晋升的活方案".to_string(),
            category: None,
            tags: vec![],
            participants: vec![],
            conclusion: "plan".to_string(),
            decision: ReviewDecision::Approved,
            lifecycle: ReviewLifecycle::Plan,
            commit_hash: None,
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: None,
        });

        let report = audit_project_hygiene(&p);
        assert!(report.root_exists);
        assert_eq!(report.summary.orphan_metadata_count, 6); // 4 unlocked + 1 locked note + 1 locked entry
        assert_eq!(report.summary.auto_cleanable_count, 4);
        assert_eq!(report.summary.broken_link_count, 1);
        assert_eq!(report.summary.stale_guardrail_count, 1);
        assert_eq!(report.summary.stale_todo_count, 1);
        assert_eq!(report.summary.orphan_plan_count, 1);

        let purged = purge_orphan_metadata(&mut p).unwrap();
        assert_eq!(purged.purged_count, 4);
        assert_eq!(purged.skipped_locked_count, 1);
        assert!(p.node_notes.contains_key("src/live.rs"));
        assert!(p.node_notes.contains_key("virtual_plan"));
        assert!(p.node_notes.contains_key("locked/deleted.rs"));
        assert!(!p.node_notes.contains_key("crates/app-core/old.rs"));
        assert!(!p.node_aliases.contains_key("crates/app-server"));
        assert!(!p.node_stage_links.contains_key("crates/app-cli"));
        assert_eq!(p.node_orders.get("").unwrap(), &vec!["src/live.rs".to_string()]);
        assert_eq!(purged.remaining_issues, 6); // locked note + locked entry + broken link + stale gr + stale todo + orphan plan

        let hook = render_pre_commit_hook_template("AmberVein", "ambervein-cli");
        assert!(hook.contains("guardrail audit"));
        assert!(hook.contains("project doctor"));
        assert!(hook.contains("AMBERVEIN_STRICT_HYGIENE"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn doc_drift_radar_detects_structural_changes_filters_noise_and_respects_sync_watch() {
        let tmp = std::env::temp_dir().join(format!("ambervein_docdrift_{}", Uuid::new_v4()));
        fs::create_dir_all(tmp.join("docs")).unwrap();
        fs::create_dir_all(tmp.join("crates/core/src")).unwrap();
        fs::create_dir_all(tmp.join("web/src")).unwrap();

        fs::write(tmp.join("docs/design.md"), "# Core Design\n").unwrap();
        fs::write(tmp.join("docs/ui_spec.md"), "# UI Spec\n").unwrap();
        fs::write(tmp.join("docs/muted_spec.md"), "# Muted\n").unwrap();
        fs::write(tmp.join("spec.json"), "{}\n").unwrap();
        fs::write(tmp.join("crates/core/src/engine.rs"), "pub fn run() {}\n").unwrap();
        fs::write(tmp.join("web/src/app.tsx"), "export const App = () => null;\n").unwrap();

        let mut p = mk_test_project(&tmp);
        p.node_aliases
            .insert("docs/design.md".to_string(), "核心设计文档".to_string());
        p.arch_guardrails.push(ArchGuardrail {
            id: "gr-eng".to_string(),
            title: "核心引擎契约".to_string(),
            why_it_matters: "test".to_string(),
            path: "crates/core/src/engine.rs".to_string(),
            symbols: vec!["run".to_string()],
            scope: None,
            when_to_use: "test".to_string(),
            anti_pattern: "test".to_string(),
            forbidden_patterns: vec![],
            origin: GuardrailOrigin::HumanLocked,
            supersedes: vec![],
            retire_proposal: None,
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        });

        // 1) Auto-watch forward: doc -> code dir
        p.node_links.push(NodeLink {
            id: "lnk-design".to_string(),
            from_path: "docs/design.md".to_string(),
            to_path: "crates/core".to_string(),
            label: "指导实现".to_string(),
            note: None,
            color: None,
            from_port: None,
            to_port: None,
            kind: None,
            flow_state: None,
            sync_watch: None,
            created_at: "2026-01-01T00:00:00Z".to_string(),
        });
        // 2) Auto-watch reverse: code -> doc (e.g. "依据")
        p.node_links.push(NodeLink {
            id: "lnk-ui".to_string(),
            from_path: "web/src".to_string(),
            to_path: "docs/ui_spec.md".to_string(),
            label: "依据".to_string(),
            note: None,
            color: None,
            from_port: None,
            to_port: None,
            kind: None,
            flow_state: None,
            sync_watch: None,
            created_at: "2026-01-01T00:00:00Z".to_string(),
        });
        // 3) Explicitly muted doc -> code link (`sync_watch: Some(false)`)
        p.node_links.push(NodeLink {
            id: "lnk-muted".to_string(),
            from_path: "docs/muted_spec.md".to_string(),
            to_path: "crates/core".to_string(),
            label: "参考".to_string(),
            note: None,
            color: None,
            from_port: None,
            to_port: None,
            kind: None,
            flow_state: None,
            sync_watch: Some(false),
            created_at: "2026-01-01T00:00:00Z".to_string(),
        });
        // 4) Explicitly forced non-doc link (`sync_watch: Some(true)`)
        p.node_links.push(NodeLink {
            id: "lnk-force".to_string(),
            from_path: "spec.json".to_string(),
            to_path: "crates/core".to_string(),
            label: "强监控契约".to_string(),
            note: None,
            color: None,
            from_port: None,
            to_port: None,
            kind: None,
            flow_state: None,
            sync_watch: Some(true),
            created_at: "2026-01-01T00:00:00Z".to_string(),
        });
        // 5) Code-to-code link without sync_watch (must never fire)
        p.node_links.push(NodeLink {
            id: "lnk-code2code".to_string(),
            from_path: "crates/core".to_string(),
            to_path: "web/src".to_string(),
            label: "驱动".to_string(),
            note: None,
            color: None,
            from_port: None,
            to_port: None,
            kind: None,
            flow_state: None,
            sync_watch: None,
            created_at: "2026-01-01T00:00:00Z".to_string(),
        });

        // Case A: Minor bug fix (< 40 lines, no add/delete, no locked guardrail) -> ZERO advisories
        let minor_changes = vec![GitAuditFileChange {
            path: "web/src/app.tsx".to_string(),
            kind: GitFileKind::Modified,
            added_lines: vec![(1, "fix".to_string()); 5],
            deleted_line_count: 3,
        }];
        assert!(detect_doc_drift(&p, &minor_changes).is_empty());

        // Case B: Structural changes (new file + guardrail touch + >=40 lines on web/src)
        let structural_changes = vec![
            GitAuditFileChange {
                path: "crates/core/src/engine.rs".to_string(),
                kind: GitFileKind::Modified,
                added_lines: vec![(2, "changed".to_string()); 4],
                deleted_line_count: 1,
            },
            GitAuditFileChange {
                path: "crates/core/src/new_mod.rs".to_string(),
                kind: GitFileKind::Added,
                added_lines: vec![(1, "pub fn x() {}".to_string()); 10],
                deleted_line_count: 0,
            },
            GitAuditFileChange {
                path: "web/src/app.tsx".to_string(),
                kind: GitFileKind::Modified,
                added_lines: vec![(1, "line".to_string()); 25],
                deleted_line_count: 20, // 25 + 20 = 45 >= 40
            },
        ];
        let advisories = detect_doc_drift(&p, &structural_changes);
        assert_eq!(advisories.len(), 3, "lnk-design, lnk-ui, lnk-force (muted & code2code skipped)");

        let adv_design = advisories.iter().find(|a| a.link_id == "lnk-design").unwrap();
        assert_eq!(adv_design.doc_path, "docs/design.md");
        assert_eq!(adv_design.doc_alias.as_deref(), Some("核心设计文档"));
        assert!(adv_design.triggers.contains(&DocDriftTriggerKind::StructuralFileChange));
        assert!(adv_design.triggers.contains(&DocDriftTriggerKind::GuardrailAnchorTouched));
        assert!(!adv_design.explicit_watch);
        assert!(adv_design.message.contains("never silently rewrite specs/docs"));

        let adv_ui = advisories.iter().find(|a| a.link_id == "lnk-ui").unwrap();
        assert_eq!(adv_ui.doc_path, "docs/ui_spec.md");
        assert_eq!(adv_ui.code_anchor, "web/src");
        assert_eq!(adv_ui.triggers, vec![DocDriftTriggerKind::DiffThresholdExceeded]);
        assert_eq!(adv_ui.total_changed_lines, 45);

        let adv_force = advisories.iter().find(|a| a.link_id == "lnk-force").unwrap();
        assert_eq!(adv_force.doc_path, "spec.json");
        assert!(adv_force.explicit_watch);

        // Case C: Updating `docs/design.md` in the same changeset suppresses `lnk-design` only
        let mut synced_changes = structural_changes;
        synced_changes.push(GitAuditFileChange {
            path: "docs/design.md".to_string(),
            kind: GitFileKind::Modified,
            added_lines: vec![(2, "## Updated".to_string())],
            deleted_line_count: 0,
        });
        let after_sync = detect_doc_drift(&p, &synced_changes);
        assert!(!after_sync.iter().any(|a| a.link_id == "lnk-design"));
        assert!(after_sync.iter().any(|a| a.link_id == "lnk-ui"));
        assert!(after_sync.iter().any(|a| a.link_id == "lnk-force"));

        // Verify `NodeLink.sync_watch` round-trips cleanly through `.ambervein/canvas.json`
        crate::git_store::save_project_to_git_store(&p).unwrap();
        let reloaded = crate::git_store::load_project_from_git_store(&tmp).unwrap();
        let r_design = reloaded.node_links.iter().find(|l| l.id == "lnk-design").unwrap();
        let r_muted = reloaded.node_links.iter().find(|l| l.id == "lnk-muted").unwrap();
        let r_force = reloaded.node_links.iter().find(|l| l.id == "lnk-force").unwrap();
        assert_eq!(r_design.sync_watch, None);
        assert_eq!(r_muted.sync_watch, Some(false));
        assert_eq!(r_force.sync_watch, Some(true));

        // Verify `.csv` design/balance tables are auto-detected as doc-like nodes
        assert!(is_doc_like_node(&p, "tables/weapons.csv"));
        assert!(!is_doc_like_node(&p, "crates/core/src/engine.rs"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn renders_valid_and_shell_safe_guardrail_hook_templates() {
        let tmp = std::env::temp_dir().join(format!("ambervein_hooks_{}", Uuid::new_v4()));
        let mut p = mk_test_project(&tmp);
        p.name = "My \"Quoted\" $PROJ `cmd` \\ Name\nLine2".to_string();

        let tpls = render_guardrail_hook_templates(&p);
        assert_eq!(tpls.project_name, p.name);
        assert_eq!(tpls.pre_commit_path_hint, ".git/hooks/pre-commit");
        assert_eq!(tpls.claude_settings_path_hint, ".claude/settings.local.json");
        assert!(tpls.pre_commit_script.contains("guardrail audit"));

        // Verify pre_commit_script safely escapes quotes, $, backticks, backslashes, and newlines
        let project_line = tpls
            .pre_commit_script
            .lines()
            .find(|l| l.starts_with("AMBERVEIN_PROJECT="))
            .expect("pre_commit_script must contain AMBERVEIN_PROJECT assignment");
        assert_eq!(
            project_line,
            "AMBERVEIN_PROJECT=\"My \\\"Quoted\\\" \\$PROJ \\`cmd\\` \\\\ Name Line2\""
        );
        let bin_hook = render_pre_commit_hook_template_with_store(
            "Demo",
            "/tmp/amber}bin$x`q\"w\nline2",
            Some("/tmp/s}tore$y`z\"k\nline2.json"),
        );
        // Must use POSIX conditional assignment (never `${VAR:-...}` with `\}` which breaks bash/dash)
        assert!(bin_hook.contains("if [ -z \"${AMBERVEIN_BIN:-}\" ]; then\n  AMBERVEIN_BIN=\"/tmp/amber}bin\\$x\\`q\\\"w line2\"\nfi"));
        assert!(bin_hook.contains("if [ -z \"${AMBERVEIN_STORE_PATH:-}\" ]; then\n  AMBERVEIN_STORE_PATH=\"/tmp/s}tore\\$y\\`z\\\"k line2.json\"\nfi"));
        assert!(!bin_hook.contains("\\}"));

        let parsed: serde_json::Value = serde_json::from_str(&tpls.claude_post_tool_use_json)
            .expect("claude_post_tool_use_json must be valid JSON");
        let entry = &parsed["hooks"]["PostToolUse"][0];
        assert_eq!(entry["matcher"].as_str(), Some("Edit|Write|MultiEdit"));
        let cmd = entry["hooks"][0]["command"]
            .as_str()
            .expect("hook command must be a string");
        assert!(cmd.starts_with("ambervein-cli guardrail audit \""));
        assert!(cmd.ends_with("\" --fail-on high"));
        assert!(cmd.contains("\\\"Quoted\\\""));
        assert!(cmd.contains("\\$PROJ"));
        assert!(cmd.contains("\\`cmd\\`"));
        assert!(cmd.contains("\\\\ Name Line2"));
        assert!(!cmd.contains('\n'));
    }

    #[test]
    fn renders_valid_and_shell_safe_claude_pre_tool_use_hook_template() {
        let tmp = std::env::temp_dir().join(format!("ambervein_prehook_{}", Uuid::new_v4()));
        let mut p = mk_test_project(&tmp);
        p.name = "My \"Quoted\" $PROJ `cmd` \\ Name\nLine2".to_string();

        let tpls = render_guardrail_hook_templates(&p);
        let parsed: serde_json::Value = serde_json::from_str(&tpls.claude_pre_tool_use_json)
            .expect("claude_pre_tool_use_json must be valid JSON");
        let entry = &parsed["hooks"]["PreToolUse"][0];
        assert_eq!(
            entry["matcher"].as_str(),
            Some("Read|Edit|Write|MultiEdit")
        );
        assert_eq!(entry["hooks"][0]["type"].as_str(), Some("command"));
        let cmd = entry["hooks"][0]["command"]
            .as_str()
            .expect("PreToolUse hook command must be a string");

        assert!(cmd.starts_with("ambervein-cli vein match \""));
        assert!(cmd.contains("--hook-stdin"));
        assert!(cmd.contains("--max-chars 2400"));
        assert!(!cmd.contains("jq"));
        assert!(cmd.contains("\\\"Quoted\\\""));
        assert!(cmd.contains("\\$PROJ"));
        assert!(cmd.contains("\\`cmd\\`"));
        assert!(cmd.contains("\\\\ Name Line2"));
        assert!(!cmd.contains('\n'));

        // Verify runtime-injected hook templates embed normalized CLI + store paths when cli_exists=true
        let rt = render_guardrail_hook_templates_with_runtime(
            &p,
            r"C:\Program Files\AmberVein\ambervein-cli.exe",
            true,
            Some(r"C:\AmberData\ambervein_store.json"),
        );
        assert_eq!(rt.cli_binary_exists, Some(true));
        assert!(rt.pre_commit_script.contains(
            "if [ -z \"${AMBERVEIN_BIN:-}\" ]; then\n  AMBERVEIN_BIN=\"C:/Program Files/AmberVein/ambervein-cli.exe\"\nfi"
        ));
        assert!(rt.pre_commit_script.contains(
            "if [ -z \"${AMBERVEIN_STORE_PATH:-}\" ]; then\n  AMBERVEIN_STORE_PATH=\"C:/AmberData/ambervein_store.json\"\nfi"
        ));
        assert!(rt.pre_commit_script.contains("export AMBERVEIN_STORE_PATH"));
        let rt_pre: serde_json::Value = serde_json::from_str(&rt.claude_pre_tool_use_json).unwrap();
        let rt_pre_cmd = rt_pre["hooks"]["PreToolUse"][0]["hooks"][0]["command"]
            .as_str()
            .unwrap();
        assert!(rt_pre_cmd.starts_with(
            "\"C:/Program Files/AmberVein/ambervein-cli.exe\" --store \"C:/AmberData/ambervein_store.json\" vein match \""
        ));
        assert!(rt_pre_cmd.ends_with("\" --hook-stdin --max-chars 2400"));
        let rt_post: serde_json::Value =
            serde_json::from_str(&rt.claude_post_tool_use_json).unwrap();
        let rt_post_cmd = rt_post["hooks"]["PostToolUse"][0]["hooks"][0]["command"]
            .as_str()
            .unwrap();
        assert!(rt_post_cmd.starts_with(
            "\"C:/Program Files/AmberVein/ambervein-cli.exe\" --store \"C:/AmberData/ambervein_store.json\" guardrail audit \""
        ));
        assert!(rt_post_cmd.ends_with("\" --fail-on high"));

        // Verify cli_exists=false and bare "ambervein-cli.exe" fall back cleanly to bare "ambervein-cli"
        let missing = render_guardrail_hook_templates_with_runtime(
            &p,
            "ambervein-cli.exe",
            false,
            Some(r"C:\AmberData\ambervein_store.json"),
        );
        assert_eq!(missing.cli_binary_exists, Some(false));
        assert!(missing.pre_commit_script.contains("AMBERVEIN_BIN=\"ambervein-cli\""));
        let missing_pre: serde_json::Value =
            serde_json::from_str(&missing.claude_pre_tool_use_json).unwrap();
        let missing_pre_cmd = missing_pre["hooks"]["PreToolUse"][0]["hooks"][0]["command"]
            .as_str()
            .unwrap();
        assert!(missing_pre_cmd.starts_with(
            "ambervein-cli --store \"C:/AmberData/ambervein_store.json\" vein match \""
        ));
        assert_eq!(
            format_hook_cli_prefix("ambervein-cli.exe", true, None),
            "ambervein-cli"
        );
        assert_eq!(format_hook_cli_prefix("", true, None), "ambervein-cli");

        // Verify universal bilingual agent_hook_prompt embeds both commands & localized labels
        assert!(rt.agent_hook_prompt.contains("--hook-stdin --max-chars 2400"));
        assert!(rt.agent_hook_prompt.contains("guardrail audit"));
        assert!(rt.agent_hook_prompt.contains("Data file path"));
        let rt_zh = render_guardrail_hook_templates_with_runtime_and_locale(
            &p,
            r"C:\Program Files\AmberVein\ambervein-cli.exe",
            true,
            Some(r"C:\AmberData\ambervein_store.json"),
            Some("zh-CN"),
        );
        assert!(rt_zh.agent_hook_prompt.contains("数据文件路径"));
        assert!(rt_zh.agent_hook_prompt.contains("--hook-stdin --max-chars 2400"));
        assert!(rt_zh.agent_hook_prompt.contains("guardrail audit"));
    }

    fn mk_test_vein_node(path: &str, branches: Vec<CausalVeinNode>) -> CausalVeinNode {
        CausalVeinNode {
            id: None,
            path: path.to_string(),
            symbol: None,
            label: None,
            relation: None,
            relation_alias: None,
            note: None,
            note_alias: None,
            side: None,
            branches,
        }
    }

    fn mk_test_link(
        id: &str,
        from: &str,
        to: &str,
        label: &str,
        note: Option<&str>,
        sync_watch: Option<bool>,
    ) -> NodeLink {
        NodeLink {
            id: id.to_string(),
            from_path: from.to_string(),
            to_path: to.to_string(),
            label: label.to_string(),
            note: note.map(String::from),
            color: None,
            from_port: None,
            to_port: None,
            kind: None,
            flow_state: None,
            sync_watch,
            created_at: "2026-01-01T00:00:00Z".to_string(),
        }
    }

    fn mk_test_todo(
        id: &str,
        title: &str,
        status: TodoStatus,
        node_path: Option<&str>,
        stage_id: Option<&str>,
        related_docs: Vec<&str>,
    ) -> TodoItem {
        TodoItem {
            id: id.to_string(),
            title: title.to_string(),
            node_path: node_path.map(String::from),
            stage_id: stage_id.map(String::from),
            status,
            priority: TodoPriority::Medium,
            assignee: "AI".to_string(),
            start_date: None,
            due_date: None,
            tags: vec![],
            context: None,
            review_id: None,
            commit_hash: None,
            dispatch_mode: None,
            claimed_by: None,
            claimed_at: None,
            worktree_branch: None,
            related_docs: related_docs.into_iter().map(String::from).collect(),
            verification_matrix: vec![],
            review_pins: vec![],
            evidences: vec![],
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        }
    }

    #[test]
    fn multi_source_doc_drift_stop_at_first_doc_cycles_active_todo_proximity_and_dedup() {
        use crate::models::{CausalVeinCrossLink, VeinLayout};

        let tmp = std::env::temp_dir().join(format!("ambervein_multidrift_{}", Uuid::new_v4()));
        fs::create_dir_all(tmp.join("docs")).unwrap();
        fs::create_dir_all(tmp.join("crates/core/src")).unwrap();
        fs::create_dir_all(tmp.join("crates/alpha/src")).unwrap();
        fs::create_dir_all(tmp.join("src")).unwrap();

        fs::write(tmp.join("README.md"), "# Root README\n").unwrap();
        fs::write(tmp.join("docs/vision.md"), "# Top Vision\n").unwrap();
        fs::write(tmp.join("docs/engine_spec.md"), "# Engine Spec\n").unwrap();
        fs::write(tmp.join("docs/todo_plan.md"), "# Active Todo Plan\n").unwrap();
        fs::write(tmp.join("docs/done_todo_plan.md"), "# Done Todo Plan\n").unwrap();
        fs::write(tmp.join("docs/alpha_mid.md"), "# Alpha Mid Spec\n").unwrap();
        fs::write(tmp.join("crates/core/README.md"), "# Core Subdir README\n").unwrap();
        fs::write(tmp.join("crates/core/DESIGN.md"), "# Muted Core Design\n").unwrap();
        fs::write(tmp.join("crates/core/src/engine.rs"), "pub fn run() {}\n").unwrap();
        fs::write(tmp.join("crates/core/src/worker.rs"), "pub fn work() {}\n").unwrap();
        fs::write(tmp.join("crates/alpha/README.md"), "# Alpha README\n").unwrap();
        fs::write(tmp.join("crates/alpha/src/mod_a.rs"), "pub fn a() {}\n").unwrap();
        fs::write(tmp.join("src/guarded.rs"), "pub fn guard() {}\n").unwrap();
        fs::write(tmp.join("src/new_top.rs"), "pub fn top() {}\n").unwrap();

        let mut p = mk_test_project(&tmp);

        // Mute `crates/core/DESIGN.md` via NodeLink sync_watch = Some(false)
        p.node_links.push(mk_test_link(
            "lnk-mute-design",
            "crates/core/DESIGN.md",
            "crates/core",
            "muted",
            None,
            Some(false),
        ));

        // CausalVein with Stop-at-First-Doc chain AND cycle in cross_links:
        // docs/vision.md -> docs/engine_spec.md -> crates/core/src/engine.rs
        // cross_links cycle: engine.rs <-> worker.rs
        p.causal_veins.push(CausalVein {
            id: "vein-core".to_string(),
            title: "Core Causal Chain".to_string(),
            title_alias: None,
            rationale: "Vision -> Spec -> Engine".to_string(),
            rationale_alias: None,
            layout: VeinLayout::Logic,
            perspective: None,
            spine: vec![
                mk_test_vein_node("docs/vision.md", vec![]),
                mk_test_vein_node("docs/engine_spec.md", vec![]),
                mk_test_vein_node("crates/core/src/engine.rs", vec![]),
            ],
            cross_links: vec![
                CausalVeinCrossLink {
                    from_path: "crates/core/src/engine.rs".to_string(),
                    to_path: "crates/core/src/worker.rs".to_string(),
                    label: Some("delegates".to_string()),
                    label_alias: None,
                },
                CausalVeinCrossLink {
                    from_path: "crates/core/src/worker.rs".to_string(),
                    to_path: "crates/core/src/engine.rs".to_string(),
                    label: Some("callback cycle".to_string()),
                    label_alias: None,
                },
            ],
            color: None,
            pin_to_ide_rules: true,
            human_locked: false,
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        });

        // ActiveTodo + DoneTodo (auto-exit) + muted related_doc
        p.todos.push(mk_test_todo(
            "todo-active",
            "Implement worker",
            TodoStatus::InProgress,
            Some("crates/core"),
            None,
            vec!["docs/todo_plan.md", "crates/core/DESIGN.md"],
        ));
        p.todos.push(mk_test_todo(
            "todo-done",
            "Completed task",
            TodoStatus::Done,
            Some("crates/core"),
            None,
            vec!["docs/done_todo_plan.md"],
        ));

        // 1) Normal diff >= 40 lines on `worker.rs` (modify-only, no locked guardrail):
        // - CausalVein traverses cycle safely, hits `docs/engine_spec.md` and STOPS (NO `docs/vision.md`!)
        // - ActiveTodo emits `docs/todo_plan.md`, skips Done todo & muted `crates/core/DESIGN.md`
        // - ProximityDoc does NOT fire on plain modify-only edit
        let modify_changes = vec![GitAuditFileChange {
            path: "crates/core/src/worker.rs".to_string(),
            kind: GitFileKind::Modified,
            added_lines: vec![(1, "x".to_string()); 45],
            deleted_line_count: 0,
        }];
        let advs = detect_doc_drift(&p, &modify_changes);
        assert_eq!(advs.len(), 2);
        let vein_adv = advs
            .iter()
            .find(|a| a.doc_path == "docs/engine_spec.md")
            .expect("Stop-at-First-Doc must emit nearest spec doc");
        assert_eq!(vein_adv.source, DocDriftSource::CausalVein);
        assert_eq!(vein_adv.source_id.as_deref(), Some("vein-core"));
        assert!(!vein_adv.is_low_priority_reference);
        assert!(
            !advs.iter().any(|a| a.doc_path == "docs/vision.md"),
            "Stop-at-First-Doc must NOT spam top-level vision doc on normal diff"
        );
        let todo_adv = advs
            .iter()
            .find(|a| a.doc_path == "docs/todo_plan.md")
            .expect("ActiveTodo must emit related doc");
        assert_eq!(todo_adv.source, DocDriftSource::ActiveTodo);
        assert_eq!(todo_adv.link_id, "todo-active");
        assert!(!advs.iter().any(|a| a.doc_path == "docs/done_todo_plan.md"));
        assert!(!advs.iter().any(|a| a.doc_path == "crates/core/DESIGN.md"));
        assert!(!advs.iter().any(|a| a.doc_path == "crates/core/README.md"));

        // 2) Locked guardrail touch on `crates/core/src/engine.rs`:
        // - Primary `docs/engine_spec.md` (`is_low_priority_reference == false`)
        // - Folded root-doc reference `docs/vision.md` (`is_low_priority_reference == true`)
        // - ProximityDoc `crates/core/README.md` fires on locked guardrail touch; muted DESIGN.md still suppressed
        p.arch_guardrails.push(ArchGuardrail {
            id: "gr-core".to_string(),
            title: "Core Engine Lock".to_string(),
            why_it_matters: "test".to_string(),
            path: "crates/core/src/engine.rs".to_string(),
            symbols: vec!["run".to_string()],
            scope: None,
            when_to_use: "test".to_string(),
            anti_pattern: "test".to_string(),
            forbidden_patterns: vec![],
            origin: GuardrailOrigin::HumanLocked,
            supersedes: vec![],
            retire_proposal: None,
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        });
        let guardrail_changes = vec![GitAuditFileChange {
            path: "crates/core/src/engine.rs".to_string(),
            kind: GitFileKind::Modified,
            added_lines: vec![(1, "lock".to_string()); 3],
            deleted_line_count: 1,
        }];
        let advs_gr = detect_doc_drift(&p, &guardrail_changes);
        let root_ref = advs_gr
            .iter()
            .find(|a| a.doc_path == "docs/vision.md")
            .expect("Folded root-doc reference must fire on locked guardrail touch");
        assert_eq!(root_ref.source, DocDriftSource::CausalVein);
        assert!(root_ref.is_low_priority_reference);
        let prox_sub = advs_gr
            .iter()
            .find(|a| a.doc_path == "crates/core/README.md")
            .expect("Subdir ProximityDoc must fire on locked guardrail touch");
        assert_eq!(prox_sub.source, DocDriftSource::ProximityDoc);
        assert_eq!(prox_sub.link_id, "prox:crates/core/README.md");
        assert!(!advs_gr.iter().any(|a| a.doc_path == "crates/core/DESIGN.md"));

        // 3) ProximityDoc root README anti-spam vs subdir README:
        // Adding `src/new_top.rs` (1 dir below root, NO locked guardrail) must NOT trigger root `README.md`!
        let add_top = vec![GitAuditFileChange {
            path: "src/new_top.rs".to_string(),
            kind: GitFileKind::Added,
            added_lines: vec![(1, "pub fn top() {}".to_string())],
            deleted_line_count: 0,
        }];
        let advs_top = detect_doc_drift(&p, &add_top);
        assert!(
            !advs_top.iter().any(|a| a.doc_path.eq_ignore_ascii_case("README.md")),
            "Root README.md must NOT be spammed by normal file additions without locked guardrail"
        );
        // Touching a locked guardrail within 2 levels of root DOES trigger root `README.md`
        p.arch_guardrails.push(ArchGuardrail {
            id: "gr-top".to_string(),
            title: "Top Entry Lock".to_string(),
            why_it_matters: "test".to_string(),
            path: "src/guarded.rs".to_string(),
            symbols: vec!["guard".to_string()],
            scope: None,
            when_to_use: "test".to_string(),
            anti_pattern: "test".to_string(),
            forbidden_patterns: vec![],
            origin: GuardrailOrigin::HumanLocked,
            supersedes: vec![],
            retire_proposal: None,
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        });
        let touch_top_guard = vec![GitAuditFileChange {
            path: "src/guarded.rs".to_string(),
            kind: GitFileKind::Modified,
            added_lines: vec![(1, "pub fn guard() { /* edited */ }".to_string())],
            deleted_line_count: 0,
        }];
        let advs_root_readme = detect_doc_drift(&p, &touch_top_guard);
        assert!(advs_root_readme
            .iter()
            .any(|a| a.doc_path.eq_ignore_ascii_case("README.md")
                && a.source == DocDriftSource::ProximityDoc));

        // 4) Cross-layer 4-source priority dedup on `crates/alpha/README.md`:
        // Rank 0 (CausalVein primary) > Rank 1 (NodeLink) > Rank 2 (ActiveTodo) > Rank 3 (ProximityDoc) > Rank 4 (CausalVein folded)
        let alpha_change = vec![GitAuditFileChange {
            path: "crates/alpha/src/mod_a.rs".to_string(),
            kind: GitFileKind::Added,
            added_lines: vec![(1, "pub fn a() {}".to_string())],
            deleted_line_count: 0,
        }];
        p.arch_guardrails.push(ArchGuardrail {
            id: "gr-alpha".to_string(),
            title: "Alpha Lock".to_string(),
            why_it_matters: "test".to_string(),
            path: "crates/alpha/src/mod_a.rs".to_string(),
            symbols: vec!["a".to_string()],
            scope: None,
            when_to_use: "test".to_string(),
            anti_pattern: "test".to_string(),
            forbidden_patterns: vec![],
            origin: GuardrailOrigin::HumanLocked,
            supersedes: vec![],
            retire_proposal: None,
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        });
        p.causal_veins.push(CausalVein {
            id: "vein-alpha-primary".to_string(),
            title: "Alpha Primary".to_string(),
            title_alias: None,
            rationale: String::new(),
            rationale_alias: None,
            layout: VeinLayout::Logic,
            perspective: None,
            spine: vec![
                mk_test_vein_node("crates/alpha/README.md", vec![]),
                mk_test_vein_node("crates/alpha/src/mod_a.rs", vec![]),
            ],
            cross_links: vec![],
            color: None,
            pin_to_ide_rules: true,
            human_locked: false,
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        });
        p.node_links.push(mk_test_link(
            "lnk-alpha",
            "crates/alpha/README.md",
            "crates/alpha",
            "guides",
            None,
            None,
        ));
        p.todos.push(mk_test_todo(
            "todo-alpha",
            "Alpha work",
            TodoStatus::InProgress,
            Some("crates/alpha"),
            None,
            vec!["crates/alpha/README.md"],
        ));

        // All 4 present -> CausalVein primary (rank 0) wins
        let d0 = detect_doc_drift(&p, &alpha_change);
        let alpha_hits: Vec<_> = d0
            .iter()
            .filter(|a| a.doc_path == "crates/alpha/README.md")
            .collect();
        assert_eq!(alpha_hits.len(), 1);
        assert_eq!(alpha_hits[0].source, DocDriftSource::CausalVein);
        assert!(!alpha_hits[0].is_low_priority_reference);

        // Remove primary vein -> NodeLink (rank 1) wins
        p.causal_veins.retain(|v| v.id != "vein-alpha-primary");
        let d1 = detect_doc_drift(&p, &alpha_change);
        let w1 = d1
            .iter()
            .find(|a| a.doc_path == "crates/alpha/README.md")
            .unwrap();
        assert_eq!(w1.source, DocDriftSource::NodeLink);

        // Remove NodeLink -> ActiveTodo (rank 2) wins
        p.node_links.retain(|l| l.id != "lnk-alpha");
        let d2 = detect_doc_drift(&p, &alpha_change);
        let w2 = d2
            .iter()
            .find(|a| a.doc_path == "crates/alpha/README.md")
            .unwrap();
        assert_eq!(w2.source, DocDriftSource::ActiveTodo);

        // Complete ActiveTodo + add folded low-priority vein (`crates/alpha/README.md -> docs/alpha_mid.md -> crates/alpha/src/mod_a.rs`):
        // ProximityDoc (rank 3) MUST beat folded low-priority CausalVein (rank 4)!
        p.todos
            .iter_mut()
            .find(|t| t.id == "todo-alpha")
            .unwrap()
            .status = TodoStatus::Done;
        p.causal_veins.push(CausalVein {
            id: "vein-alpha-folded".to_string(),
            title: "Alpha Folded".to_string(),
            title_alias: None,
            rationale: String::new(),
            rationale_alias: None,
            layout: VeinLayout::Logic,
            perspective: None,
            spine: vec![
                mk_test_vein_node("crates/alpha/README.md", vec![]),
                mk_test_vein_node("docs/alpha_mid.md", vec![]),
                mk_test_vein_node("crates/alpha/src/mod_a.rs", vec![]),
            ],
            cross_links: vec![],
            color: None,
            pin_to_ide_rules: true,
            human_locked: false,
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        });
        let d3 = detect_doc_drift(&p, &alpha_change);
        let w3 = d3
            .iter()
            .find(|a| a.doc_path == "crates/alpha/README.md")
            .unwrap();
        assert_eq!(w3.source, DocDriftSource::ProximityDoc);
        assert!(!w3.is_low_priority_reference);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn phase_c_link_review_hints_for_todo_done_and_stage_done() {
        let tmp = std::env::temp_dir().join(format!("ambervein_phasec_{}", Uuid::new_v4()));
        fs::create_dir_all(tmp.join("docs/proposals")).unwrap();
        fs::create_dir_all(tmp.join("crates/core/src")).unwrap();
        fs::create_dir_all(tmp.join("crates/big_mod")).unwrap();
        fs::create_dir_all(tmp.join("web/src")).unwrap();

        fs::write(tmp.join("README.md"), "# Root\n").unwrap();
        fs::write(tmp.join("docs/arch.md"), "# Architecture\n").unwrap();
        fs::write(tmp.join("docs/hidden_spec.md"), "# Hidden\n").unwrap();
        fs::write(tmp.join("docs/proposals/phase1_plan.md"), "# Phase 1 Plan\n").unwrap();
        fs::write(tmp.join("crates/core/src/engine.rs"), "pub fn run() {}\n").unwrap();
        fs::write(tmp.join("web/src/app.tsx"), "export const App = () => null;\n").unwrap();
        for i in 0..30 {
            fs::write(
                tmp.join(format!("crates/big_mod/f{}.rs", i)),
                format!("pub fn f{}() {{}}\n", i),
            )
            .unwrap();
        }

        let mut p = mk_test_project(&tmp);
        p.hidden_nodes.push("docs/hidden_spec.md".to_string());

        p.node_links.push(mk_test_link(
            "lnk-dead",
            "docs/missing.md",
            "crates/core/src/engine.rs",
            "guides",
            None,
            None,
        ));
        p.node_links.push(mk_test_link(
            "lnk-hidden",
            "docs/hidden_spec.md",
            "crates/core/src/engine.rs",
            "guides",
            None,
            None,
        ));
        p.node_links.push(mk_test_link(
            "lnk-temp",
            "docs/arch.md",
            "crates/core/src/engine.rs",
            "待迁移 / WIP",
            None,
            None,
        ));
        p.node_links.push(mk_test_link(
            "lnk-coarse-top",
            "docs/arch.md",
            "crates",
            "guides",
            None,
            None,
        ));
        p.node_links.push(mk_test_link(
            "lnk-coarse-30",
            "docs/arch.md",
            "crates/big_mod",
            "guides",
            None,
            None,
        ));
        p.node_links.push(mk_test_link(
            "lnk-root-readme",
            "README.md",
            "crates/core",
            "overview",
            None,
            None,
        ));
        p.node_links.push(mk_test_link(
            "lnk-plan-doc",
            "docs/proposals/phase1_plan.md",
            "crates/core/src/engine.rs",
            "spec",
            None,
            None,
        ));
        p.node_links.push(mk_test_link(
            "lnk-stable",
            "docs/arch.md",
            "crates/core/src/engine.rs",
            "template spec", // "template" must NOT falsely trigger "temp" Delete!
            None,
            None,
        ));
        let mut converge_link = mk_test_link(
            "lnk-converge",
            "docs/arch.md",
            "crates/core/src/engine.rs",
            "milestone",
            None,
            None,
        );
        converge_link.kind = Some(LinkKind::Converge);
        p.node_links.push(converge_link);
        p.node_links.push(mk_test_link(
            "lnk-web",
            "docs/arch.md",
            "web/src/app.tsx",
            "ui spec",
            None,
            None,
        ));

        let links_before = p.node_links.len();
        let todo = mk_test_todo(
            "todo-core",
            "Finish core engine",
            TodoStatus::Done,
            Some("crates/core/src/engine.rs"),
            Some("stage-1"),
            vec![],
        );
        let todo_hints = evaluate_todo_done_link_hints(&p, &todo);
        assert_eq!(p.node_links.len(), links_before, "Must never mutate links");

        let find_rec = |hints: &[LinkReviewHint], id: &str| {
            hints
                .iter()
                .find(|h| h.link_id == id)
                .map(|h| h.recommended_action)
        };
        assert_eq!(find_rec(&todo_hints, "lnk-dead"), Some(LinkReviewRecommendation::Delete));
        assert_eq!(find_rec(&todo_hints, "lnk-hidden"), Some(LinkReviewRecommendation::Delete));
        assert_eq!(find_rec(&todo_hints, "lnk-temp"), Some(LinkReviewRecommendation::Delete));
        assert_eq!(find_rec(&todo_hints, "lnk-coarse-top"), Some(LinkReviewRecommendation::Mute));
        assert_eq!(find_rec(&todo_hints, "lnk-root-readme"), Some(LinkReviewRecommendation::Mute));
        assert_eq!(find_rec(&todo_hints, "lnk-plan-doc"), Some(LinkReviewRecommendation::Mute));
        assert_eq!(find_rec(&todo_hints, "lnk-stable"), Some(LinkReviewRecommendation::KeepAuto));
        assert_eq!(find_rec(&todo_hints, "lnk-converge"), None);
        assert_eq!(find_rec(&todo_hints, "lnk-web"), None);

        // Stage done check: binds `crates/big_mod` via `node_stage_links` and `web/src/app.tsx` via stage todo
        p.node_stage_links
            .insert("crates/big_mod".to_string(), "stage-2".to_string());
        p.todos.push(mk_test_todo(
            "todo-web",
            "Finish web UI",
            TodoStatus::Done,
            Some("web/src/app.tsx"),
            Some("stage-2"),
            vec![],
        ));
        let stage_hints = evaluate_stage_done_link_hints(&p, "stage-2");
        assert_eq!(find_rec(&stage_hints, "lnk-coarse-30"), Some(LinkReviewRecommendation::Mute));
        assert_eq!(find_rec(&stage_hints, "lnk-web"), Some(LinkReviewRecommendation::KeepAuto));
        assert_eq!(find_rec(&stage_hints, "lnk-stable"), None);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn audit_project_hygiene_detects_stale_veins_stale_related_docs_and_noisy_links() {
        use crate::models::VeinLayout;

        let tmp = std::env::temp_dir().join(format!("ambervein_hygiene_p2_{}", Uuid::new_v4()));
        fs::create_dir_all(tmp.join("docs")).unwrap();
        fs::create_dir_all(tmp.join("crates/small")).unwrap();
        fs::create_dir_all(tmp.join("crates/big_mod")).unwrap();

        fs::write(tmp.join("README.md"), "# Root\n").unwrap();
        fs::write(tmp.join("docs/arch.md"), "# Arch\n").unwrap();
        fs::write(tmp.join("crates/small/mod.rs"), "pub fn ok() {}\n").unwrap();
        for i in 0..30 {
            fs::write(
                tmp.join(format!("crates/big_mod/f{}.rs", i)),
                format!("pub fn f{}() {{}}\n", i),
            )
            .unwrap();
        }

        let mut p = mk_test_project(&tmp);

        // Live vein (clean) + stale vein (missing doc)
        p.causal_veins.push(CausalVein {
            id: "vein-live".to_string(),
            title: "Live Vein".to_string(),
            title_alias: None,
            rationale: String::new(),
            rationale_alias: None,
            layout: VeinLayout::Logic,
            perspective: None,
            spine: vec![
                mk_test_vein_node("docs/arch.md", vec![]),
                mk_test_vein_node("crates/small/mod.rs", vec![]),
            ],
            cross_links: vec![],
            color: None,
            pin_to_ide_rules: true,
            human_locked: false,
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        });
        p.causal_veins.push(CausalVein {
            id: "vein-stale".to_string(),
            title: "Stale Vein".to_string(),
            title_alias: None,
            rationale: String::new(),
            rationale_alias: None,
            layout: VeinLayout::Logic,
            perspective: None,
            spine: vec![
                mk_test_vein_node("docs/deleted_spec.md", vec![]),
                mk_test_vein_node("crates/small/mod.rs", vec![]),
            ],
            cross_links: vec![],
            color: None,
            pin_to_ide_rules: true,
            human_locked: false,
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        });

        // Active todo with 1 live + 1 dead related_doc; Done todo with dead related_doc (ignored)
        p.todos.push(mk_test_todo(
            "todo-act",
            "Active",
            TodoStatus::InProgress,
            Some("crates/small/mod.rs"),
            None,
            vec!["docs/arch.md", "docs/missing_related.md"],
        ));
        p.todos.push(mk_test_todo(
            "todo-fin",
            "Finished",
            TodoStatus::Done,
            Some("crates/small/mod.rs"),
            None,
            vec!["docs/old_missing.md"],
        ));

        // 4 noisy links + 4 clean/exempt links
        p.node_links.push(mk_test_link("lnk-noisy-root", "docs/arch.md", "", "root", None, None));
        p.node_links.push(mk_test_link("lnk-noisy-top", "docs/arch.md", "crates", "top", None, None));
        p.node_links.push(mk_test_link("lnk-noisy-30", "docs/arch.md", "crates/big_mod", "big", None, None));
        p.node_links.push(mk_test_link("lnk-noisy-readme", "README.md", "crates/small", "rm", None, None));
        // Exempt: already muted, specific file, small nested dir, converge
        p.node_links.push(mk_test_link("lnk-muted-top", "docs/arch.md", "crates", "muted", None, Some(false)));
        p.node_links.push(mk_test_link("lnk-clean-file", "docs/arch.md", "crates/small/mod.rs", "file", None, None));
        p.node_links.push(mk_test_link("lnk-clean-dir", "docs/arch.md", "crates/small", "small", None, None));
        let mut conv = mk_test_link("lnk-conv-top", "docs/arch.md", "crates", "conv", None, None);
        conv.kind = Some(LinkKind::Converge);
        p.node_links.push(conv);

        let report = audit_project_hygiene(&p);
        assert_eq!(report.summary.stale_vein_count, 1);
        assert_eq!(report.summary.stale_todo_count, 1);
        assert_eq!(report.summary.noisy_link_count, 4);
        assert_eq!(report.summary.total_issues, 6);

        let stale_vein = report
            .issues
            .iter()
            .find(|i| i.category == HygieneCategory::StaleCausalVein)
            .expect("Must report StaleCausalVein");
        assert_eq!(stale_vein.path, "docs/deleted_spec.md");
        assert_eq!(stale_vein.label.as_deref(), Some("Stale Vein (vein-stale)"));
        assert!(!stale_vein.auto_cleanable);

        let stale_doc = report
            .issues
            .iter()
            .find(|i| i.category == HygieneCategory::StaleTodoRelatedDoc)
            .expect("Must report StaleTodoRelatedDoc");
        assert_eq!(stale_doc.path, "docs/missing_related.md");
        assert!(!stale_doc.auto_cleanable);

        let noisy_issues: Vec<_> = report
            .issues
            .iter()
            .filter(|i| i.category == HygieneCategory::NoisyLogicLink)
            .collect();
        assert_eq!(noisy_issues.len(), 4);
        assert!(noisy_issues
            .iter()
            .all(|i| !i.auto_cleanable && i.recommended_action == Some(LinkReviewRecommendation::Mute)));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn bilateral_upstream_wing_propagates_to_nested_branches_and_doctor_scans_beyond_24_links() {
        use crate::models::VeinLayout;

        let tmp = std::env::temp_dir().join(format!("ambervein_bilateral_24_{}", Uuid::new_v4()));
        fs::create_dir_all(tmp.join("docs")).unwrap();
        fs::create_dir_all(tmp.join("crates/core")).unwrap();
        fs::write(tmp.join("docs/schema_spec.md"), "# Schema Spec\n").unwrap();
        fs::write(tmp.join("crates/core/schema.rs"), "pub struct S;\n").unwrap();
        fs::write(tmp.join("crates/core/models.rs"), "pub struct M;\n").unwrap();
        fs::write(tmp.join("crates/core/server.rs"), "pub fn serve() {}\n").unwrap();

        let mut p = mk_test_project(&tmp);
        // Bilateral vein: center `models.rs` with upstream wing `schema.rs` (side=Upstream) -> grandchild `docs/schema_spec.md` (side=None, inherits Upstream!)
        // and downstream wing `server.rs` (side=Downstream)
        p.causal_veins.push(CausalVein {
            id: "vein-bilat".to_string(),
            title: "Bilateral Hub".to_string(),
            title_alias: None,
            rationale: String::new(),
            rationale_alias: None,
            layout: VeinLayout::Bilateral,
            perspective: None,
            spine: vec![CausalVeinNode {
                id: None,
                path: "crates/core/models.rs".to_string(),
                symbol: None,
                label: None,
                relation: None,
                relation_alias: None,
                note: None,
                note_alias: None,
                side: None,
                branches: vec![
                    CausalVeinNode {
                        id: None,
                        path: "crates/core/schema.rs".to_string(),
                        symbol: None,
                        label: None,
                        relation: Some("persists".to_string()),
                        relation_alias: None,
                        note: None,
                        note_alias: None,
                        side: Some(VeinSide::Upstream),
                        branches: vec![mk_test_vein_node("docs/schema_spec.md", vec![])],
                    },
                    CausalVeinNode {
                        id: None,
                        path: "crates/core/server.rs".to_string(),
                        symbol: None,
                        label: None,
                        relation: Some("serves".to_string()),
                        relation_alias: None,
                        note: None,
                        note_alias: None,
                        side: Some(VeinSide::Downstream),
                        branches: vec![],
                    },
                ],
            }],
            cross_links: vec![],
            color: None,
            pin_to_ide_rules: true,
            human_locked: false,
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        });

        let changes = vec![GitAuditFileChange {
            path: "crates/core/server.rs".to_string(),
            kind: GitFileKind::Modified,
            added_lines: vec![(1, "pub fn serve() {}".to_string()); 45],
            deleted_line_count: 0,
        }];
        let advs = detect_doc_drift(&p, &changes);
        assert!(advs
            .iter()
            .any(|a| a.doc_path == "docs/schema_spec.md" && a.source == DocDriftSource::CausalVein));

        // Verify doctor catches NoisyLogicLink even when placed AFTER 25 clean links (> MAX_COMPILED_LOGIC_LINKS = 24)
        for i in 0..26 {
            p.node_links.push(mk_test_link(
                &format!("lnk-clean-{:02}", i),
                "crates/core/models.rs",
                "crates/core/server.rs",
                "code",
                None,
                None,
            ));
        }
        p.node_links.push(mk_test_link(
            "lnk-zzz-noisy-27",
            "docs/schema_spec.md",
            "crates",
            "coarse",
            None,
            None,
        ));
        let report = audit_project_hygiene(&p);
        assert_eq!(report.summary.noisy_link_count, 1);
        assert!(report
            .issues
            .iter()
            .any(|i| i.category == HygieneCategory::NoisyLogicLink
                && i.label.as_deref().unwrap_or("").contains("lnk-zzz-noisy-27")));

        let _ = fs::remove_dir_all(&tmp);
    }
}
