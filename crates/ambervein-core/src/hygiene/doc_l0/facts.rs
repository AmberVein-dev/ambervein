//! Full and delta L0 deterministic Markdown fact collection for `doctor` and `audit`.

use super::refs::{
    collect_candidate_docs, collect_root_top_dirs, contains_path_bounded,
    extract_backtick_strong_paths, extract_link_path_token, extract_markdown_links,
    extract_todo_ids, has_conflicting_active_todo, is_optional_generated_path,
    line_looks_completed, path_alive_on_disk, resolve_relative_link_target, strip_path_suffix,
};
use super::sections::{
    collect_normative_vein_docs, compute_skipped_lines, is_ignored_drift_change_path,
    parse_markdown_sections, read_safe_markdown, ParsedSection,
};
use crate::git_ops::{GitAuditFileChange, GitFileKind};
use crate::models::{DocL0Fact, DocL0FactKind, DocTruthTier, Project, TodoItem, TodoStatus};
use crate::scanner::{normalize_rel, rel_eq_normalized as rel_eq_ci};
use crate::veins::path_key;
use std::collections::{HashMap, HashSet};

const MAX_L0_FACTS_FULL: usize = 50;
const MAX_L0_FACTS_DELTA: usize = 30;

fn scan_all_done_todo_refs_in_doc(
    project: &Project,
    sections: &[ParsedSection],
    lines: &[&str],
    skip_lines: &[bool],
    todo_by_id: &HashMap<String, &TodoItem>,
    active_todos: &[&TodoItem],
    out: &mut Vec<DocL0Fact>,
) {
    for sec in sections {
        if sec.coord.truth_tier == DocTruthTier::ArchiveOrHistorical {
            continue;
        }
        for idx in sec.start_idx..sec.end_idx {
            if skip_lines[idx] {
                continue;
            }
            let line = lines[idx];
            let trimmed = line.trim_start();
            let is_unchecked = trimmed.starts_with("- [ ] ") || trimmed.starts_with("* [ ] ");
            if !is_unchecked && sec.coord.truth_tier != DocTruthTier::Progress {
                continue;
            }
            if line_looks_completed(line) {
                continue;
            }
            let ids = extract_todo_ids(line);
            if ids.is_empty() {
                continue;
            }
            let known: Vec<&TodoItem> = ids
                .iter()
                .filter_map(|id| todo_by_id.get(id).copied())
                .collect();
            if known.is_empty()
                || !known.iter().all(|t| t.status == TodoStatus::Done)
                || known
                    .iter()
                    .any(|t| has_conflicting_active_todo(project, t, active_todos))
            {
                continue;
            }
            let target = known
                .iter()
                .map(|t| t.id.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            out.push(DocL0Fact {
                kind: DocL0FactKind::AllDoneTodoRef,
                section: sec.coord.clone(),
                line: idx + 1,
                target: target.clone(),
                detail: format!(
                    "All referenced todo(s) ({}) are already marked done in project ledger",
                    target
                ),
            });
        }
    }
}

fn sort_and_cap_facts(out: &mut Vec<DocL0Fact>, max_len: usize) {
    out.sort_by(|a, b| {
        a.section
            .doc_path
            .cmp(&b.section.doc_path)
            .then_with(|| a.line.cmp(&b.line))
            .then_with(|| a.kind.cmp(&b.kind))
            .then_with(|| a.target.cmp(&b.target))
    });
    out.truncate(max_len);
}

/// Full-audit L0 deterministic doc facts for `project(action="doctor")`:
/// broken relative links/paths & all-done `todo-*` references in non-archive sections.
pub fn collect_doc_l0_facts_full(project: &Project) -> Vec<DocL0Fact> {
    let docs = collect_candidate_docs(project);
    if docs.is_empty() {
        return Vec::new();
    }
    let normative_vein_docs = collect_normative_vein_docs(project);
    let root_top_dirs = collect_root_top_dirs(project);
    let todo_by_id: HashMap<String, &TodoItem> = project
        .todos
        .iter()
        .map(|t| (t.id.to_ascii_lowercase(), t))
        .collect();
    let active_todos: Vec<&TodoItem> = project
        .todos
        .iter()
        .filter(|t| t.status != TodoStatus::Done)
        .collect();

    let mut out: Vec<DocL0Fact> = Vec::new();

    for doc_path in &docs {
        let Some(content) = read_safe_markdown(project, doc_path) else {
            continue;
        };
        let lines: Vec<&str> = content.lines().collect();
        let skip_lines = compute_skipped_lines(&lines);
        let sections = parse_markdown_sections(doc_path, &lines, &skip_lines, &normative_vein_docs);

        for sec in &sections {
            if sec.coord.truth_tier == DocTruthTier::ArchiveOrHistorical {
                continue;
            }
            for idx in sec.start_idx..sec.end_idx {
                if skip_lines[idx] {
                    continue;
                }
                let line = lines[idx];
                let line_no = idx + 1;
                let mut seen_line_targets: HashSet<String> = HashSet::new();

                for raw_link in extract_markdown_links(line) {
                    let Some(resolved_rel) = resolve_relative_link_target(doc_path, &raw_link)
                    else {
                        continue;
                    };
                    if is_optional_generated_path(&resolved_rel) {
                        continue;
                    }
                    let root_fallback =
                        normalize_rel(strip_path_suffix(extract_link_path_token(&raw_link)));
                    let alive = path_alive_on_disk(project, &resolved_rel)
                        || (!root_fallback.is_empty()
                            && !root_fallback.starts_with('.')
                            && path_alive_on_disk(project, &root_fallback));
                    if !alive && seen_line_targets.insert(path_key(&resolved_rel)) {
                        out.push(DocL0Fact {
                            kind: DocL0FactKind::BrokenPathRef,
                            section: sec.coord.clone(),
                            line: line_no,
                            target: resolved_rel.clone(),
                            detail: format!(
                                "Markdown link target `{}` does not exist on disk",
                                resolved_rel
                            ),
                        });
                    }
                }

                for strong_path in extract_backtick_strong_paths(line, &root_top_dirs) {
                    if is_optional_generated_path(&strong_path) {
                        continue;
                    }
                    if !path_alive_on_disk(project, &strong_path)
                        && seen_line_targets.insert(path_key(&strong_path))
                    {
                        out.push(DocL0Fact {
                            kind: DocL0FactKind::BrokenPathRef,
                            section: sec.coord.clone(),
                            line: line_no,
                            target: strong_path.clone(),
                            detail: format!(
                                "Referenced path `{}` does not exist on disk",
                                strong_path
                            ),
                        });
                    }
                }
            }
        }

        scan_all_done_todo_refs_in_doc(
            project,
            &sections,
            &lines,
            &skip_lines,
            &todo_by_id,
            &active_todos,
            &mut out,
        );
    }

    sort_and_cap_facts(&mut out, MAX_L0_FACTS_FULL);
    out
}

/// Delta L0 deterministic doc facts for `guardrail(action="audit")`:
/// only reports broken references to files deleted/renamed in `changes` plus all-done `todo-*` refs
/// in tracked docs (zero historical noise).
pub fn collect_doc_l0_facts_delta(
    project: &Project,
    changes: &[GitAuditFileChange],
) -> Vec<DocL0Fact> {
    let effective_changes: Vec<&GitAuditFileChange> = changes
        .iter()
        .filter(|c| !is_ignored_drift_change_path(&c.path))
        .collect();
    if effective_changes.is_empty() {
        return Vec::new();
    }

    let mut deleted_or_renamed: Vec<(String, Option<String>)> = Vec::new();
    for c in &effective_changes {
        match c.kind {
            GitFileKind::Deleted => {
                let norm = normalize_rel(&c.path);
                if !norm.is_empty() {
                    deleted_or_renamed.push((norm, None));
                }
            }
            GitFileKind::Renamed => {
                if let Some(ref old) = c.old_path {
                    let old_norm = normalize_rel(old);
                    let new_norm = normalize_rel(&c.path);
                    if !old_norm.is_empty() && !rel_eq_ci(&old_norm, &new_norm) {
                        deleted_or_renamed.push((old_norm, Some(new_norm)));
                    }
                }
            }
            _ => {}
        }
    }

    let has_done_todos = project.todos.iter().any(|t| t.status == TodoStatus::Done);
    if deleted_or_renamed.is_empty() && !has_done_todos {
        return Vec::new();
    }

    let docs = collect_candidate_docs(project);
    if docs.is_empty() {
        return Vec::new();
    }

    let normative_vein_docs = collect_normative_vein_docs(project);
    let todo_by_id: HashMap<String, &TodoItem> = project
        .todos
        .iter()
        .map(|t| (t.id.to_ascii_lowercase(), t))
        .collect();
    let active_todos: Vec<&TodoItem> = project
        .todos
        .iter()
        .filter(|t| t.status != TodoStatus::Done)
        .collect();

    let mut out: Vec<DocL0Fact> = Vec::new();

    for doc_path in &docs {
        let Some(content) = read_safe_markdown(project, doc_path) else {
            continue;
        };
        let lines: Vec<&str> = content.lines().collect();
        let skip_lines = compute_skipped_lines(&lines);
        let sections = parse_markdown_sections(doc_path, &lines, &skip_lines, &normative_vein_docs);

        if !deleted_or_renamed.is_empty() {
            for sec in &sections {
                if sec.coord.truth_tier == DocTruthTier::ArchiveOrHistorical {
                    continue;
                }
                for idx in sec.start_idx..sec.end_idx {
                    if skip_lines[idx] {
                        continue;
                    }
                    let line = lines[idx];
                    let line_no = idx + 1;
                    let mut seen_line_targets: HashSet<String> = HashSet::new();

                    // Check resolved Markdown relative links (e.g. `../src/old_engine.rs`)
                    let resolved_links: Vec<String> = extract_markdown_links(line)
                        .into_iter()
                        .flat_map(|raw| {
                            let mut cands = Vec::new();
                            if let Some(rel) = resolve_relative_link_target(doc_path, &raw) {
                                cands.push(rel);
                            }
                            let fb =
                                normalize_rel(strip_path_suffix(extract_link_path_token(&raw)));
                            if !fb.is_empty() && !fb.starts_with('.') {
                                cands.push(fb);
                            }
                            cands
                        })
                        .collect();

                    for (old_path, renamed_to) in &deleted_or_renamed {
                        let matched_link = resolved_links.iter().any(|r| rel_eq_ci(r, old_path));
                        let matched_text = contains_path_bounded(line, old_path);
                        if (matched_link || matched_text)
                            && seen_line_targets.insert(path_key(old_path))
                        {
                            let detail = match renamed_to {
                                Some(new_p) => format!(
                                    "Referenced path `{}` was renamed to `{}` in this diff",
                                    old_path, new_p
                                ),
                                None => format!(
                                    "Referenced path `{}` was deleted in this diff",
                                    old_path
                                ),
                            };
                            out.push(DocL0Fact {
                                kind: DocL0FactKind::BrokenPathRef,
                                section: sec.coord.clone(),
                                line: line_no,
                                target: old_path.clone(),
                                detail,
                            });
                        }
                    }
                }
            }
        }

        if has_done_todos {
            scan_all_done_todo_refs_in_doc(
                project,
                &sections,
                &lines,
                &skip_lines,
                &todo_by_id,
                &active_todos,
                &mut out,
            );
        }
    }

    sort_and_cap_facts(&mut out, MAX_L0_FACTS_DELTA);
    out
}
