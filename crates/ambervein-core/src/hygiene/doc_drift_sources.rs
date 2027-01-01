use super::doc_drift::{
    change_touches_locked_guardrail, doc_is_updated, evaluate_matched_changes, is_doc_like_node,
    is_doc_muted_by_node_link, node_display_alias, path_matches_anchor, resolve_doc_drift_link,
};
use super::doc_drift_vein::collect_causal_vein_drift;
use super::doc_l0::{is_ignored_drift_change_path, resolve_doc_section_coords};
use super::link_hints::is_hidden_node;
use super::{DOC_DRIFT_LINE_THRESHOLD, PROXIMITY_DOC_WHITELIST};
use crate::git_ops::{
    collect_git_audit_changes, collect_git_audit_changes_with_snapshot, GitAuditFileChange,
    GitFileKind, GitRepoContext, GitWorkspaceSnapshot,
};
use crate::models::{DocDriftAdvisory, DocDriftSource, Project, TodoStatus};
use crate::scanner::{
    normalize_rel, rel_eq_normalized as rel_eq_ci, resolve_node_path, validate_rel_path,
};
use crate::store::StoreError;
use crate::veins::{is_vein_path_alive, path_key};
use std::collections::{BTreeMap, HashSet};
use std::fs;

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
            section_coords: Vec::new(),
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
                section_coords: Vec::new(),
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

        for step in 0..=2 {
            let Some(dir_rel) = current_dir else {
                break;
            };
            for doc_path in find_whitelist_docs_in_dir(project, dir_rel) {
                // Project Root README.md Anti-Spam Rule: never fire root README.md via 1-2 hop subdir edits
                if doc_path.eq_ignore_ascii_case("README.md") && (step > 0 || !touched_guardrail) {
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
            section_coords: Vec::new(),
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
    let filtered: Vec<GitAuditFileChange> = changes
        .iter()
        .filter(|c| !is_ignored_drift_change_path(&c.path))
        .cloned()
        .collect();
    if filtered.is_empty() {
        return Vec::new();
    }

    let mut raw: Vec<DocDriftAdvisory> = Vec::new();
    collect_causal_vein_drift(project, &filtered, &mut raw);
    collect_node_link_drift(project, &filtered, &mut raw);
    collect_active_todo_drift(project, &filtered, &mut raw);
    collect_proximity_doc_drift(project, &filtered, &mut raw);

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
    for mut adv in raw {
        if seen_docs.insert(path_key(&adv.doc_path)) {
            let mut hints = adv.changed_files.clone();
            if !adv.code_anchor.is_empty() && adv.code_anchor != "." {
                hints.push(adv.code_anchor.clone());
            }
            adv.section_coords = resolve_doc_section_coords(project, &adv.doc_path, &hints, 3);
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

/// Workspace doc-drift audit reusing an already-captured `GitWorkspaceSnapshot` and optional
/// `GitRepoContext` (`8->4 git` optimization when `project.arch_guardrails` is empty).
pub fn audit_project_doc_drift_with_snapshot(
    project: &Project,
    snap: &GitWorkspaceSnapshot,
    ctx: Option<&GitRepoContext>,
) -> Result<Vec<DocDriftAdvisory>, StoreError> {
    let collection = collect_git_audit_changes_with_snapshot(project, snap, ctx)?;
    if !collection.is_git_repo || collection.changes.is_empty() {
        return Ok(Vec::new());
    }
    Ok(detect_doc_drift(project, &collection.changes))
}

