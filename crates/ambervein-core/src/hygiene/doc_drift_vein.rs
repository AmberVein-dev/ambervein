use super::doc_drift::{
    doc_is_updated, evaluate_matched_changes, is_doc_like_node, is_doc_muted_by_node_link,
    node_display_alias, path_matches_anchor,
};
use super::link_hints::is_dir_anchor_on_disk;
use crate::git_ops::GitAuditFileChange;
use crate::models::{
    CausalVein, CausalVeinNode, DocDriftAdvisory, DocDriftSource, Project, VeinLayout, VeinSide,
};
use crate::scanner::{normalize_rel, rel_eq_normalized as rel_eq_ci};
use crate::veins::{is_vein_path_alive, path_key};
use std::collections::{HashMap, HashSet, VecDeque};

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

struct VeinDriftGraph {
    rev_adj: HashMap<String, Vec<String>>,
    live_nodes: Vec<String>,
    upstream_keys: HashSet<String>,
    center_keys: HashSet<String>,
}

fn collect_vein_graph(project: &Project, vein: &CausalVein) -> VeinDriftGraph {
    fn walk_node(
        project: &Project,
        is_bilateral: bool,
        node: &CausalVeinNode,
        inherited_side: Option<VeinSide>,
        graph: &mut VeinDriftGraph,
        seen_live: &mut HashSet<String>,
    ) {
        let norm = normalize_rel(&node.path);
        if !norm.is_empty() {
            if inherited_side == Some(VeinSide::Upstream) {
                graph.upstream_keys.insert(path_key(&norm));
            }
            if is_vein_path_alive(project, &norm) && seen_live.insert(path_key(&norm)) {
                graph.live_nodes.push(norm.clone());
            }
        }
        let mut up_docs: Vec<String> = Vec::new();
        let mut up_codes: Vec<String> = Vec::new();
        for child in &node.branches {
            let effective_side = child.side.or(inherited_side);
            let child_norm = normalize_rel(&child.path);
            if effective_side == Some(VeinSide::Upstream) {
                if !child_norm.is_empty() {
                    graph.upstream_keys.insert(path_key(&child_norm));
                    if is_bilateral {
                        if is_doc_like_node(project, &child_norm) {
                            up_docs.push(child_norm.clone());
                        } else {
                            up_codes.push(child_norm.clone());
                        }
                    }
                }
                // Bilateral upstream wing (including nested grandchildren): `child` is upstream basis of `node`
                push_reverse_edge(&mut graph.rev_adj, &child.path, &node.path);
            } else {
                push_reverse_edge(&mut graph.rev_adj, &node.path, &child.path);
            }
            walk_node(project, is_bilateral, child, effective_side, graph, seen_live);
        }
        // In bilateral veins, connect same-wing upstream code siblings to upstream doc siblings
        if is_bilateral {
            for code in &up_codes {
                for doc in &up_docs {
                    push_reverse_edge(&mut graph.rev_adj, doc, code);
                }
            }
        }
    }

    let is_bilateral = vein.layout == VeinLayout::Bilateral;
    let mut graph = VeinDriftGraph {
        rev_adj: HashMap::new(),
        live_nodes: Vec::new(),
        upstream_keys: HashSet::new(),
        center_keys: HashSet::new(),
    };
    let mut seen_live: HashSet<String> = HashSet::new();

    for pair in vein.spine.windows(2) {
        push_reverse_edge(&mut graph.rev_adj, &pair[0].path, &pair[1].path);
    }
    for node in &vein.spine {
        let norm = normalize_rel(&node.path);
        if !norm.is_empty() {
            graph.center_keys.insert(path_key(&norm));
        }
        walk_node(project, is_bilateral, node, node.side, &mut graph, &mut seen_live);
    }
    for cl in &vein.cross_links {
        push_reverse_edge(&mut graph.rev_adj, &cl.from_path, &cl.to_path);
        for ep in [&cl.from_path, &cl.to_path] {
            let norm = normalize_rel(ep);
            if !norm.is_empty()
                && is_vein_path_alive(project, &norm)
                && seen_live.insert(path_key(&norm))
            {
                graph.live_nodes.push(norm);
            }
        }
    }

    graph
}

pub(super) fn collect_causal_vein_drift(
    project: &Project,
    changes: &[GitAuditFileChange],
    out: &mut Vec<DocDriftAdvisory>,
) {
    for vein in &project.causal_veins {
        let graph = collect_vein_graph(project, vein);
        if graph.live_nodes.is_empty() {
            continue;
        }
        let is_bilateral = vein.layout == VeinLayout::Bilateral;
        let bilateral_hub_or_upstream_changed = is_bilateral
            && graph.live_nodes.iter().any(|n| {
                let k = path_key(n);
                (graph.center_keys.contains(&k) || graph.upstream_keys.contains(&k))
                    && !is_doc_like_node(project, n)
                    && changes
                        .iter()
                        .any(|c| path_matches_anchor(&c.path, n) && !is_doc_like_node(project, &c.path))
            });

        for u in &graph.live_nodes {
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

            let u_key = path_key(u);
            let block_upstream_wing = is_bilateral
                && !graph.center_keys.contains(&u_key)
                && !graph.upstream_keys.contains(&u_key)
                && !bilateral_hub_or_upstream_changed;

            let mut visited: HashSet<String> = HashSet::new();
            let mut queue: VecDeque<String> = VecDeque::new();
            let mut nearest_doc_keys: HashSet<String> = HashSet::new();

            visited.insert(u_key.clone());
            if let Some(preds) = graph.rev_adj.get(&u_key) {
                for p in preds {
                    let pk = path_key(p);
                    if block_upstream_wing && graph.upstream_keys.contains(&pk) {
                        continue;
                    }
                    if visited.insert(pk) {
                        queue.push_back(p.clone());
                    }
                }
            }

            while let Some(cand) = queue.pop_front() {
                if is_doc_like_node(project, &cand) {
                    // Stop-at-First-Doc circuit breaker: never walk upstream past the nearest doc
                    nearest_doc_keys.insert(path_key(&cand));
                    if is_vein_path_alive(project, &cand)
                        && !doc_is_updated(changes, &cand)
                        && !is_doc_muted_by_node_link(project, &cand)
                    {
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
                            section_coords: Vec::new(),
                        });
                    }
                    continue;
                }

                if let Some(preds) = graph.rev_adj.get(&path_key(&cand)) {
                    for p in preds {
                        let pk = path_key(p);
                        if block_upstream_wing && graph.upstream_keys.contains(&pk) {
                            continue;
                        }
                        if visited.insert(pk) {
                            queue.push_back(p.clone());
                        }
                    }
                }
            }

            // Change-intensity tiering: attach folded low-priority root-doc reference ONLY on high-intensity change
            let structural_ops = metrics.structural_file_ops();
            let high_intensity = !block_upstream_wing
                && (metrics.touched_guardrail
                    || (structural_ops > 0 && is_dir_anchor_on_disk(project, u))
                    || structural_ops >= 2);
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
                        && !is_doc_muted_by_node_link(project, &root_doc)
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
                            section_coords: Vec::new(),
                        });
                    }
                }
            }
        }
    }
}

