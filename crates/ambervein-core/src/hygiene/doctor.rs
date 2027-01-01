use super::doc_l0::collect_doc_l0_facts_full;
use super::doctor_lite::evaluate_doctor_lite;
use super::link_hints::{
    classify_doc_code_link, is_hidden_node, is_logical_path_alive, noisy_doc_link_reason,
};
use crate::guardrails::evaluate_project_guardrails;
use crate::guardrails_compiler::evaluate_project_logic_links;
use crate::models::{
    GuardrailFreshness, HygieneCategory, HygieneIssue, HygienePurgeResult, HygieneSeverity,
    HygieneSummary, LinkReviewRecommendation, Project, ProjectHygieneReport, ReviewLifecycle,
    TodoStatus, VeinFreshness,
};
use crate::scanner::normalize_rel;
use crate::veins::evaluate_project_causal_veins;
use chrono::Utc;
use std::collections::{BTreeMap, HashSet};
use std::path::Path;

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
            advisories: Vec::new(),
            doctor_facts: Vec::new(),
            token_budget: None,
            doc_l0_facts: Vec::new(),
            checked_at,
        };
    }

    let mut issues: Vec<HygieneIssue> = Vec::new();
    let mut summary = HygieneSummary::default();

    let mut push_orphan = |category: HygieneCategory, raw_path: &str, reason: &str, can_auto_clean: bool| {
        summary.orphan_metadata_count += 1;
        if can_auto_clean {
            summary.auto_cleanable_count += 1;
        }
        issues.push(HygieneIssue {
            category,
            severity: HygieneSeverity::Issue,
            path: raw_path.to_string(),
            label: None,
            reason: reason.to_string(),
            auto_cleanable: can_auto_clean,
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

    // 2. Broken architecture logic links (reuses guardrails_compiler evaluator)
    let (fresh_links, broken_links) = evaluate_project_logic_links(project);
    let broken_link_ids: HashSet<String> = broken_links.iter().map(|bl| bl.id.clone()).collect();
    for bl in broken_links {
        summary.broken_link_count += 1;
        issues.push(HygieneIssue {
            category: HygieneCategory::BrokenLogicLink,
            severity: HygieneSeverity::Issue,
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

    // 3. Stale architectural guardrails
    let gr_eval = evaluate_project_guardrails(project, None, None);
    for item in &gr_eval.items {
        if item.freshness == GuardrailFreshness::Stale {
            summary.stale_guardrail_count += 1;
            let reason = if let Some(ref sr) = item.stale_reason {
                format!("架构护栏过期 [STALE]：{}", sr)
            } else {
                "架构护栏已过期".to_string()
            };
            issues.push(HygieneIssue {
                category: HygieneCategory::StaleGuardrail,
                severity: HygieneSeverity::Issue,
                path: item.guardrail.path.clone(),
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
                    severity: HygieneSeverity::Issue,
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
                severity: HygieneSeverity::Issue,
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
    for item in &vein_eval.items {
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
                severity: HygieneSeverity::Issue,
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
                    severity: HygieneSeverity::Issue,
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
                severity: HygieneSeverity::Issue,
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
    let doctor_lite = evaluate_doctor_lite(project, &gr_eval, &vein_eval, &fresh_links);
    summary.total_issues = issues
        .iter()
        .filter(|i| i.severity == HygieneSeverity::Issue)
        .count();
    summary.total_advisories = doctor_lite.advisories.len();

    let doc_l0_facts = collect_doc_l0_facts_full(project);

    ProjectHygieneReport {
        project_id: project.id.clone(),
        project_name: project.name.clone(),
        root_exists: true,
        summary,
        issues,
        advisories: doctor_lite.advisories,
        doctor_facts: doctor_lite.doctor_facts,
        token_budget: Some(doctor_lite.token_budget),
        doc_l0_facts,
        checked_at,
    }
}

/// Safely purge orphan logical metadata keys whose paths no longer exist on disk (and are not
/// `virtual_nodes`). Strictly preserves `arch_guardrails`, `node_links`,
/// `todos`, `reviews`, and NEVER touches disk files.
pub fn purge_orphan_metadata(project: &mut Project) -> Result<HygienePurgeResult, String> {
    if !Path::new(&project.root_path).is_dir() {
        return Err(format!(
            "Project root directory does not exist (refusing to purge metadata): {}",
            project.root_path
        ));
    }

    let snapshot = project.clone();
    let mut purged_by_field: BTreeMap<String, usize> = BTreeMap::new();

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
                removed += 1;
                return false;
            }
            let before = children.len();
            children.retain(|child| {
                child.trim().is_empty() || is_logical_path_alive(&snapshot, child)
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
            h.trim().is_empty() || is_logical_path_alive(&snapshot, h)
        });
        record_purge("hidden_nodes", before.saturating_sub(project.hidden_nodes.len()));
    }

    let purged_count: usize = purged_by_field.values().sum();
    let remaining_issues = audit_project_hygiene(project).summary.total_issues;

    Ok(HygienePurgeResult {
        project_id: project.id.clone(),
        purged_count,
        purged_by_field,
        remaining_issues,
    })
}

