use crate::bace::{evaluate_vein_semantic_drift, load_vein_anchors, VeinAnchorsFile};
use crate::guardrails::{read_text_file_for_symbol_check, symbol_exists_in_source};
use crate::models::{
    CausalVein, CausalVeinCrossLink, CausalVeinMatchItem, CausalVeinMatchResult, CausalVeinNode,
    CausalVeinStatusView, CausalVeinsEvaluation, ImpactEdgeSource, ImpactRadiusNode,
    ImpactRadiusReport, ImpactSourceKind, LinkKind, NodeRole, Project, VeinFreshness, VeinLayout,
    VeinSide, CAUSAL_VEIN_MAX_DEPTH, CAUSAL_VEIN_MAX_NODES, IMPACT_RADIUS_MAX_NODES,
};
use crate::scanner::{
    normalize_rel, rel_eq_normalized as rel_eq_ci, rel_is_within as path_within,
    resolve_node_path, validate_rel_path,
};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::Path;

const MAX_L1_BRANCHES_PER_SPINE: usize = 3;
const MAX_L1_LABEL_CHARS: usize = 36;
const MAX_L2_NOTE_CHARS: usize = 160;
const MAX_MATCHED_VEINS_IN_CARD: usize = 6;
pub const CAUSAL_VEIN_MAX_CROSS_LINKS: usize = 64;

pub(crate) fn path_key(raw: &str) -> String {
    let norm = normalize_rel(raw);
    #[cfg(any(windows, target_os = "macos"))]
    {
        norm.to_lowercase()
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        norm
    }
}

fn is_virtual_node(project: &Project, norm_path: &str) -> bool {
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

fn is_converge_node(project: &Project, norm_path: &str) -> bool {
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

fn is_excluded_impact_node(project: &Project, norm_path: &str) -> bool {
    norm_path.is_empty() || is_hidden_node(project, norm_path) || is_converge_node(project, norm_path)
}

fn check_node_symbol_alive(
    project: &Project,
    norm_path: &str,
    sym: &str,
    text_cache: &mut HashMap<String, Result<String, ()>>,
) -> bool {
    let trimmed_sym = sym.trim();
    if trimmed_sym.is_empty() {
        return true;
    }
    if is_virtual_node(project, norm_path) {
        return false;
    }
    let Ok(validated) = validate_rel_path(norm_path) else {
        return false;
    };
    let Ok(resolved) = resolve_node_path(project, &validated) else {
        return false;
    };
    if !resolved.is_file() {
        return false;
    }
    let key = path_key(norm_path);
    let cached = text_cache
        .entry(key)
        .or_insert_with(|| read_text_file_for_symbol_check(&resolved).map_err(|_| ()));
    match cached {
        Ok(text) => symbol_exists_in_source(norm_path, text, trimmed_sym),
        Err(()) => false,
    }
}

/// Zero-token liveness check for a single vein path endpoint:
/// - Hidden nodes are treated as stale.
/// - Registered `virtual_nodes` are alive.
/// - Disk paths must pass `validate_rel_path` + `resolve_node_path` (no symlink/parent escape).
pub fn is_vein_path_alive(project: &Project, raw_path: &str) -> bool {
    let norm = normalize_rel(raw_path);
    if norm.is_empty() {
        return false;
    }
    if is_hidden_node(project, &norm) {
        return false;
    }
    if is_virtual_node(project, &norm) {
        return true;
    }
    let Ok(validated) = validate_rel_path(&norm) else {
        return false;
    };
    resolve_node_path(project, &validated).is_ok()
}

fn normalize_and_validate_vein_path(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("CausalVein node path cannot be empty".to_string());
    }
    validate_rel_path(trimmed).map_err(|e| format!("Invalid CausalVein path '{}': {}", raw, e))
}

fn validate_node_recursive(
    node: &CausalVeinNode,
    depth: usize,
    total_nodes: &mut usize,
) -> Result<CausalVeinNode, String> {
    if depth > CAUSAL_VEIN_MAX_DEPTH {
        return Err(format!(
            "CausalVein tree depth exceeds maximum allowed depth of {}",
            CAUSAL_VEIN_MAX_DEPTH
        ));
    }
    *total_nodes += 1;
    if *total_nodes > CAUSAL_VEIN_MAX_NODES {
        return Err(format!(
            "CausalVein node count exceeds maximum allowed limit of {}",
            CAUSAL_VEIN_MAX_NODES
        ));
    }
    let (raw_path, inline_sym_raw) = match node.path.split_once('#') {
        Some((p, s)) => (p, Some(s)),
        None => (node.path.as_str(), None),
    };
    let norm_path = normalize_and_validate_vein_path(raw_path)?;
    let clean_opt = |v: &Option<String>| {
        v.as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let explicit_sym = clean_opt(&node.symbol);
    let inline_sym = inline_sym_raw
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let symbol = explicit_sym.or(inline_sym);

    let mut clean_branches = Vec::with_capacity(node.branches.len());
    for child in &node.branches {
        clean_branches.push(validate_node_recursive(child, depth + 1, total_nodes)?);
    }
    Ok(CausalVeinNode {
        id: clean_opt(&node.id),
        path: norm_path,
        symbol,
        label: clean_opt(&node.label),
        relation: clean_opt(&node.relation),
        relation_alias: clean_opt(&node.relation_alias),
        note: clean_opt(&node.note),
        note_alias: clean_opt(&node.note_alias),
        side: node.side,
        branches: clean_branches,
    })
}

/// Validate and normalize a CausalVein's `spine` and `cross_links`:
/// - Non-empty spine
/// - Max recursion depth <= `CAUSAL_VEIN_MAX_DEPTH` (8)
/// - Total nodes across spine + recursive branches <= `CAUSAL_VEIN_MAX_NODES` (64)
/// - Every path normalized and checked via `validate_rel_path`
pub fn validate_and_normalize_vein_structure(
    spine: &[CausalVeinNode],
    cross_links: &[CausalVeinCrossLink],
) -> Result<(Vec<CausalVeinNode>, Vec<CausalVeinCrossLink>), String> {
    if spine.is_empty() {
        return Err("CausalVein `spine` must contain at least one node".to_string());
    }
    let mut total_nodes = 0usize;
    let mut clean_spine = Vec::with_capacity(spine.len());
    for node in spine {
        clean_spine.push(validate_node_recursive(node, 1, &mut total_nodes)?);
    }

    if cross_links.len() > CAUSAL_VEIN_MAX_CROSS_LINKS {
        return Err(format!(
            "CausalVein cross_links count exceeds maximum allowed limit of {}",
            CAUSAL_VEIN_MAX_CROSS_LINKS
        ));
    }
    let mut clean_links = Vec::with_capacity(cross_links.len());
    let mut seen_links: HashSet<(String, String, String)> = HashSet::new();
    for link in cross_links {
        let from_norm = normalize_and_validate_vein_path(&link.from_path)?;
        let to_norm = normalize_and_validate_vein_path(&link.to_path)?;
        if rel_eq_ci(&from_norm, &to_norm) {
            return Err(format!(
                "CausalVein cross_link cannot point to itself ('{}')",
                from_norm
            ));
        }
        let clean_label = link
            .label
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let clean_label_alias = link
            .label_alias
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let dedup_key = (
            path_key(&from_norm),
            path_key(&to_norm),
            clean_label.clone().unwrap_or_default(),
        );
        if seen_links.insert(dedup_key) {
            clean_links.push(CausalVeinCrossLink {
                from_path: from_norm,
                to_path: to_norm,
                label: clean_label,
                label_alias: clean_label_alias,
            });
        }
    }

    Ok((clean_spine, clean_links))
}

#[derive(Default)]
struct VeinEvalCache {
    alive_cache: HashMap<String, bool>,
    text_cache: HashMap<String, Result<String, ()>>,
}

impl VeinEvalCache {
    fn is_alive(&mut self, project: &Project, norm_path: &str) -> bool {
        let key = path_key(norm_path);
        if let Some(&cached) = self.alive_cache.get(&key) {
            return cached;
        }
        let alive = is_vein_path_alive(project, norm_path);
        self.alive_cache.insert(key, alive);
        alive
    }
}

fn collect_vein_covered_paths_in_memory(vein: &CausalVein) -> BTreeSet<String> {
    fn walk(node: &CausalVeinNode, out: &mut BTreeSet<String>) {
        let norm = normalize_rel(&node.path);
        if !norm.is_empty() {
            out.insert(norm);
        }
        for child in &node.branches {
            walk(child, out);
        }
    }

    let mut covered = BTreeSet::new();
    for node in &vein.spine {
        walk(node, &mut covered);
    }
    for link in &vein.cross_links {
        for ep in [&link.from_path, &link.to_path] {
            let norm = normalize_rel(ep);
            if !norm.is_empty() {
                covered.insert(norm);
            }
        }
    }
    covered
}

#[derive(Default)]
struct VeinNodeStatsAcc {
    total_nodes: usize,
    covered: BTreeSet<String>,
    stale_paths: BTreeSet<String>,
    stale_symbols: BTreeSet<String>,
    path_only_paths: BTreeSet<String>,
    verified_symbol_count: usize,
    path_only_node_count: usize,
}

fn collect_node_stats(
    project: &Project,
    node: &CausalVeinNode,
    acc: &mut VeinNodeStatsAcc,
    cache: &mut VeinEvalCache,
) {
    acc.total_nodes += 1;
    let norm = normalize_rel(&node.path);
    if !norm.is_empty() {
        acc.covered.insert(norm.clone());
        if !cache.is_alive(project, &norm) {
            acc.stale_paths.insert(norm);
        } else if let Some(sym) = node
            .symbol
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if !check_node_symbol_alive(project, &norm, sym, &mut cache.text_cache) {
                acc.stale_symbols.insert(format!("{}#{}", norm, sym));
            } else {
                acc.verified_symbol_count += 1;
            }
        } else if !is_virtual_node(project, &norm)
            && crate::source_lex::detect_source_lang(&norm).is_some()
        {
            acc.path_only_node_count += 1;
            acc.path_only_paths.insert(norm);
        }
    }
    for child in &node.branches {
        collect_node_stats(project, child, acc, cache);
    }
}

/// Evaluate a single `CausalVein` with zero-token Rust path and symbol liveness checks.
/// Never scans directories or spawns `git`.
pub fn evaluate_causal_vein(project: &Project, vein: &CausalVein) -> CausalVeinStatusView {
    let mut cache = VeinEvalCache::default();
    let anchors = load_vein_anchors(project);
    evaluate_causal_vein_with_cache(project, vein, &mut cache, Some(&anchors), true)
}

fn evaluate_causal_vein_with_cache(
    project: &Project,
    vein: &CausalVein,
    cache: &mut VeinEvalCache,
    anchors: Option<&VeinAnchorsFile>,
    include_l1_line: bool,
) -> CausalVeinStatusView {
    let mut acc = VeinNodeStatsAcc::default();

    for node in &vein.spine {
        collect_node_stats(project, node, &mut acc, cache);
    }
    for link in &vein.cross_links {
        for ep in [&link.from_path, &link.to_path] {
            let norm = normalize_rel(ep);
            if !norm.is_empty() {
                acc.covered.insert(norm.clone());
                if !cache.is_alive(project, &norm) {
                    acc.stale_paths.insert(norm);
                }
            }
        }
    }

    let freshness =
        if acc.stale_paths.is_empty() && acc.stale_symbols.is_empty() && acc.total_nodes > 0 {
            VeinFreshness::Fresh
        } else {
            VeinFreshness::Stale
        };
    let l1_line = if include_l1_line {
        format_vein_l1_index_line_with_cache(project, vein, cache)
    } else {
        None
    };
    let drift_items = anchors
        .map(|a| evaluate_vein_semantic_drift(project, vein, a))
        .unwrap_or_default();

    CausalVeinStatusView {
        vein: vein.clone(),
        freshness,
        stale_paths: acc.stale_paths.into_iter().collect(),
        stale_symbols: acc.stale_symbols.into_iter().collect(),
        drift_items,
        path_only_paths: acc.path_only_paths.into_iter().collect(),
        verified_symbol_count: acc.verified_symbol_count,
        path_only_node_count: acc.path_only_node_count,
        total_nodes: acc.total_nodes,
        covered_paths: acc.covered.into_iter().collect(),
        l1_line,
    }
}

/// Evaluate all `CausalVein`s registered on a project in deterministic order.
pub fn evaluate_project_causal_veins(project: &Project) -> CausalVeinsEvaluation {
    let mut cache = VeinEvalCache::default();
    let anchors = load_vein_anchors(project);
    let mut items: Vec<CausalVeinStatusView> = project
        .causal_veins
        .iter()
        .map(|v| evaluate_causal_vein_with_cache(project, v, &mut cache, Some(&anchors), true))
        .collect();
    items.sort_by(|a, b| {
        b.vein
            .pin_to_ide_rules
            .cmp(&a.vein.pin_to_ide_rules)
            .then_with(|| a.vein.created_at.cmp(&b.vein.created_at))
            .then_with(|| a.vein.id.cmp(&b.vein.id))
    });
    let stale_count = items
        .iter()
        .filter(|item| item.freshness == VeinFreshness::Stale)
        .count();
    CausalVeinsEvaluation {
        project_id: project.id.clone(),
        project_name: project.name.clone(),
        total_count: items.len(),
        stale_count,
        items,
    }
}

fn truncate_inline(raw: &str, max_chars: usize) -> String {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= max_chars {
        collapsed
    } else {
        let taken: String = collapsed.chars().take(max_chars).collect();
        format!("{}…", taken.trim_end())
    }
}

/// Format a `CausalVein` into a compact single-line L1 hot index entry for IDE rules.
/// - Folds `rationale`, depth >= 2 sub-branches, and visual coordinates.
/// - Automatically omits `[STALE]` nodes so rules never cite deleted paths.
/// - Returns `None` if zero live spine/branch paths remain.
pub fn format_vein_l1_index_line(project: &Project, vein: &CausalVein) -> Option<String> {
    let mut cache = VeinEvalCache::default();
    format_vein_l1_index_line_with_cache(project, vein, &mut cache)
}

fn format_vein_l1_index_line_with_cache(
    project: &Project,
    vein: &CausalVein,
    cache: &mut VeinEvalCache,
) -> Option<String> {
    let mut segments: Vec<(Option<String>, String)> = Vec::new();
    for spine_node in &vein.spine {
        let spine_norm = normalize_rel(&spine_node.path);
        let spine_alive = cache.is_alive(project, &spine_norm);
        let mut live_branches: Vec<String> = Vec::new();
        let mut live_total = 0usize;
        for b in &spine_node.branches {
            let bn = normalize_rel(&b.path);
            if cache.is_alive(project, &bn) {
                live_total += 1;
                if live_branches.len() < MAX_L1_BRANCHES_PER_SPINE {
                    live_branches.push(format!("`{}`", bn));
                }
            }
        }
        let extra_branch_count = live_total.saturating_sub(live_branches.len());

        if !spine_alive && live_branches.is_empty() {
            continue;
        }

        let mut token = if spine_alive {
            format!("`{}`", spine_norm)
        } else {
            // If spine node itself is stale, still surface live direct branches
            String::new()
        };
        if !live_branches.is_empty() {
            let mut joined = live_branches.join(", ");
            if extra_branch_count > 0 {
                joined.push_str(&format!(", +{}", extra_branch_count));
            }
            if token.is_empty() {
                token = format!("({})", joined);
            } else {
                token.push_str(&format!(" ({})", joined));
            }
        }
        let rel = spine_node
            .relation
            .as_deref()
            .map(|r| truncate_inline(r, 24))
            .filter(|r| !r.is_empty());
        segments.push((rel, token));
    }

    if segments.is_empty() {
        return None;
    }

    let mut chain = String::new();
    for (idx, (rel, tok)) in segments.into_iter().enumerate() {
        if idx == 0 {
            chain.push_str(&tok);
        } else if let Some(r) = rel {
            chain.push_str(&format!(" --[{}]--> {}", r, tok));
        } else {
            chain.push_str(&format!(" -> {}", tok));
        }
    }

    let title = truncate_inline(&vein.title, MAX_L1_LABEL_CHARS);
    let tag = match vein.perspective {
        Some(p) => format!("{}|{}", vein.layout.as_str(), p.as_str()),
        None => vein.layout.as_str().to_string(),
    };
    Some(format!("- [{}] ({}) {}: {}", vein.id, tag, title, chain))
}

fn push_vein_node_l2_lines(
    project: &Project,
    node: &CausalVeinNode,
    depth: usize,
    is_spine: bool,
    cache: &mut VeinEvalCache,
    lines: &mut Vec<String>,
) {
    let norm = normalize_rel(&node.path);
    let alive = cache.is_alive(project, &norm);
    let clean_sym = node
        .symbol
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let display_path = match clean_sym {
        Some(sym) => format!("{}#{}", norm, sym),
        None => norm.clone(),
    };
    let indent = "  ".repeat(depth);
    let prefix = if is_spine { "- " } else { "  - " };
    let mut parts = Vec::new();
    if let Some(side) = node.side {
        let tag = match side {
            crate::models::VeinSide::Upstream => "[upstream]",
            crate::models::VeinSide::Downstream => "[downstream]",
        };
        parts.push(tag.to_string());
    }
    if let Some(rel) = node
        .relation
        .as_deref()
        .map(|r| truncate_inline(r, 28))
        .filter(|r| !r.is_empty())
    {
        parts.push(format!("--[{}]-->", rel));
    }
    let stale_tag = if !alive {
        " [STALE]"
    } else if let Some(sym) = clean_sym {
        if check_node_symbol_alive(project, &norm, sym, &mut cache.text_cache) {
            ""
        } else {
            " [STALE: missing symbol]"
        }
    } else {
        ""
    };
    let label_part = node
        .label
        .as_deref()
        .map(|l| truncate_inline(l, 40))
        .filter(|l| !l.is_empty())
        .map(|l| format!(" ({})", l))
        .unwrap_or_default();
    parts.push(format!("`{}`{}{}", display_path, label_part, stale_tag));
    if let Some(note) = node
        .note
        .as_deref()
        .map(|n| truncate_inline(n, MAX_L2_NOTE_CHARS))
        .filter(|n| !n.is_empty())
    {
        parts.push(format!("— {}", note));
    }
    lines.push(format!("{}{}{}", indent, prefix, parts.join(" ")));

    for child in &node.branches {
        push_vein_node_l2_lines(project, child, depth + 1, false, cache, lines);
    }
}

/// Render a detailed L2 Markdown card for a single `CausalVein` (used by Cursor `.mdc`, `todo(action="get")`, and `vein match`).
pub fn format_vein_detail_card(project: &Project, vein: &CausalVein) -> String {
    let mut cache = VeinEvalCache::default();
    format_vein_detail_card_with_cache(project, vein, &mut cache)
}

fn format_vein_detail_card_with_cache(
    project: &Project,
    vein: &CausalVein,
    cache: &mut VeinEvalCache,
) -> String {
    let mut lines = Vec::new();
    let header = match vein.perspective {
        Some(p) => format!(
            "### [{}] {} (`{}` · `{}`)",
            vein.id,
            vein.title.trim(),
            vein.layout.as_str(),
            p.as_str()
        ),
        None => format!(
            "### [{}] {} (`{}`)",
            vein.id,
            vein.title.trim(),
            vein.layout.as_str()
        ),
    };
    lines.push(header);
    let rationale = truncate_inline(&vein.rationale, 240);
    if !rationale.is_empty() {
        lines.push(format!("> Rationale: {}", rationale));
    }
    for node in &vein.spine {
        push_vein_node_l2_lines(project, node, 0, true, cache, &mut lines);
    }
    if !vein.cross_links.is_empty() {
        lines.push("Cross-branch links:".to_string());
        for cl in &vein.cross_links {
            let from_norm = normalize_rel(&cl.from_path);
            let to_norm = normalize_rel(&cl.to_path);
            let label = cl
                .label
                .as_deref()
                .map(|s| truncate_inline(s, 32))
                .filter(|s| !s.is_empty());
            match label {
                Some(l) => lines.push(format!("- `{}` --[{}]--> `{}`", from_norm, l, to_norm)),
                None => lines.push(format!("- `{}` -> `{}`", from_norm, to_norm)),
            }
        }
    }
    lines.join("\n")
}

/// Collect exact Cursor `.mdc` `globs` patterns for all live disk paths in a `CausalVein`.
/// Virtual nodes are excluded because Cursor globs match workspace files on disk.
pub fn collect_vein_cursor_globs(project: &Project, vein: &CausalVein) -> Vec<String> {
    let eval = evaluate_causal_vein(project, vein);
    let mut globs: BTreeSet<String> = BTreeSet::new();
    for norm in eval.covered_paths {
        if is_hidden_node(project, &norm) || is_virtual_node(project, &norm) {
            continue;
        }
        let Ok(validated) = validate_rel_path(&norm) else {
            continue;
        };
        let Ok(resolved) = resolve_node_path(project, &validated) else {
            continue;
        };
        if resolved.is_dir() {
            globs.insert(format!("{}/**", validated));
        } else if resolved.is_file() {
            globs.insert(validated);
        }
    }
    globs.into_iter().collect()
}

/// Collect all normalized directed path pairs covered inside a `CausalVein` (spine edges,
/// parent->branch edges, and cross_links) so L1 compiler can deduplicate overlapping `node_links`.
pub fn collect_vein_covered_pairs(vein: &CausalVein) -> HashSet<(String, String)> {
    fn walk_branches(node: &CausalVeinNode, pairs: &mut HashSet<(String, String)>) {
        let parent_k = path_key(&node.path);
        for child in &node.branches {
            let child_k = path_key(&child.path);
            if !parent_k.is_empty() && !child_k.is_empty() {
                pairs.insert((parent_k.clone(), child_k.clone()));
                pairs.insert((child_k, parent_k.clone()));
            }
            walk_branches(child, pairs);
        }
    }

    let mut pairs = HashSet::new();
    for pair in vein.spine.windows(2) {
        let a = path_key(&pair[0].path);
        let b = path_key(&pair[1].path);
        if !a.is_empty() && !b.is_empty() {
            pairs.insert((a.clone(), b.clone()));
            pairs.insert((b, a));
        }
    }
    for node in &vein.spine {
        walk_branches(node, &mut pairs);
    }
    for cl in &vein.cross_links {
        let a = path_key(&cl.from_path);
        let b = path_key(&cl.to_path);
        if !a.is_empty() && !b.is_empty() {
            pairs.insert((a.clone(), b.clone()));
            pairs.insert((b, a));
        }
    }
    pairs
}

pub(crate) fn path_overlaps_vein_node(query_norm: &str, vein_node_norm: &str) -> (bool, bool) {
    if query_norm.is_empty() || vein_node_norm.is_empty() {
        return (false, false);
    }
    if rel_eq_ci(query_norm, vein_node_norm) {
        return (true, true);
    }
    let q_prefix = format!("{}/", query_norm);
    let v_prefix = format!("{}/", vein_node_norm);
    #[cfg(windows)]
    let overlaps = (query_norm.len() > v_prefix.len()
        && query_norm
            .get(..v_prefix.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(&v_prefix)))
        || (vein_node_norm.len() > q_prefix.len()
            && vein_node_norm
                .get(..q_prefix.len())
                .is_some_and(|head| head.eq_ignore_ascii_case(&q_prefix)));
    #[cfg(not(windows))]
    let overlaps = query_norm.starts_with(&v_prefix) || vein_node_norm.starts_with(&q_prefix);
    (overlaps, false)
}

/// Normalize a query file path against `project.root_path` (supporting both relative paths and
/// absolute paths inside the project root, such as Claude Code `PreToolUse` hook inputs).
pub fn normalize_query_path_for_project(project: &Project, raw_path: &str) -> String {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let p = Path::new(trimmed);
    if p.is_absolute() {
        let root = Path::new(&project.root_path);
        if let Ok(rel) = p.strip_prefix(root) {
            return normalize_rel(&rel.to_string_lossy());
        }
        if let (Ok(canon_p), Ok(canon_root)) = (fs::canonicalize(p), fs::canonicalize(root)) {
            if let Ok(rel) = canon_p.strip_prefix(&canon_root) {
                return normalize_rel(&rel.to_string_lossy());
            }
        }
        // Fallback case-insensitive prefix strip on Windows
        #[cfg(windows)]
        {
            let norm_p = trimmed.replace('\\', "/");
            let norm_root = project.root_path.trim().replace('\\', "/");
            let norm_root = norm_root.trim_end_matches('/');
            let prefix = format!("{}/", norm_root);
            if norm_p.len() > prefix.len()
                && norm_p
                    .get(..prefix.len())
                    .is_some_and(|h| h.eq_ignore_ascii_case(&prefix))
            {
                return normalize_rel(&norm_p[prefix.len()..]);
            }
        }
        return String::new();
    }
    normalize_rel(trimmed)
}

/// Pure-in-memory fast match of `CausalVein`s covering one or more query paths.
/// Strictly zero `scan_project_tree` and zero `git` subprocess calls.
pub fn match_veins_for_paths(project: &Project, raw_paths: &[&str]) -> CausalVeinMatchResult {
    let mut queries: Vec<String> = Vec::new();
    for raw in raw_paths {
        let norm = normalize_query_path_for_project(project, raw);
        if !norm.is_empty() && !queries.iter().any(|q| rel_eq_ci(q, &norm)) {
            queries.push(norm);
        }
    }
    let query_display = queries.join(", ");
    if queries.is_empty() || project.causal_veins.is_empty() {
        return CausalVeinMatchResult {
            project_id: project.id.clone(),
            project_name: project.name.clone(),
            query_path: query_display,
            matched_count: 0,
            matches: Vec::new(),
            card_markdown: String::new(),
        };
    }

    // Phase 1: Pure-in-memory path pre-filter (ZERO disk I/O for non-matching veins)
    let mut candidates: Vec<(&CausalVein, Vec<String>, bool)> = Vec::new();
    for vein in &project.causal_veins {
        let covered_paths = collect_vein_covered_paths_in_memory(vein);
        let mut matched_paths: BTreeSet<String> = BTreeSet::new();
        let mut exact_match = false;

        for covered in &covered_paths {
            for q in &queries {
                let (overlaps, exact) = path_overlaps_vein_node(q, covered);
                if overlaps {
                    matched_paths.insert(covered.clone());
                    if exact {
                        exact_match = true;
                    }
                }
            }
        }

        if !matched_paths.is_empty() {
            candidates.push((vein, matched_paths.into_iter().collect(), exact_match));
        }
    }

    candidates.sort_by(|a, b| {
        b.2.cmp(&a.2)
            .then_with(|| b.1.len().cmp(&a.1.len()))
            .then_with(|| a.0.id.cmp(&b.0.id))
    });
    candidates.truncate(MAX_MATCHED_VEINS_IN_CARD);

    // Phase 2: Verify freshness & render detail cards ONLY for the final <=6 matched veins,
    // sharing one alive/text cache so each file is stat'd and read at most once.
    let mut shared_cache = VeinEvalCache::default();
    let mut matches: Vec<CausalVeinMatchItem> = Vec::with_capacity(candidates.len());
    for (vein, matched_paths, exact_match) in candidates {
        let eval = evaluate_causal_vein_with_cache(project, vein, &mut shared_cache, None, false);
        let card_markdown =
            format_vein_detail_card_with_cache(project, vein, &mut shared_cache);
        matches.push(CausalVeinMatchItem {
            vein_id: vein.id.clone(),
            title: vein.title.clone(),
            layout: vein.layout,
            perspective: vein.perspective,
            freshness: eval.freshness,
            exact_match,
            matched_paths,
            card_markdown,
        });
    }

    let card_markdown = if matches.is_empty() {
        String::new()
    } else {
        let mut sections = vec![format!(
            "[AmberVein Causal Veins L2 ({} matched for `{}`)]",
            matches.len(),
            query_display
        )];
        for item in &matches {
            sections.push(item.card_markdown.clone());
        }
        sections.join("\n\n")
    };

    CausalVeinMatchResult {
        project_id: project.id.clone(),
        project_name: project.name.clone(),
        query_path: query_display,
        matched_count: matches.len(),
        matches,
        card_markdown,
    }
}

pub fn match_veins_for_path(project: &Project, raw_path: &str) -> CausalVeinMatchResult {
    match_veins_for_paths(project, &[raw_path])
}

/// Truncate a formatted L2 card cleanly to `max_chars` (preserving UTF-8 char boundaries).
pub fn truncate_vein_card(card: &str, max_chars: usize) -> String {
    if max_chars == 0 || card.chars().count() <= max_chars {
        return card.to_string();
    }
    let suffix = "\n… (truncated)";
    let keep = max_chars.saturating_sub(suffix.chars().count());
    let head: String = card.chars().take(keep).collect();
    format!("{}{}", head.trim_end(), suffix)
}

/// Eliminate 2.3x double-serialization in MCP/API `vein(action="match")` payloads and enforce
/// `max_chars` truncation consistently.
/// - When `include_item_cards == false` (default compact mode): strips duplicated per-item
///   `matches[i].card_markdown` (omitted from JSON via `skip_serializing_if`) while keeping
///   the single combined, truncated top-level `card_markdown` plus structured item metadata.
/// - When `include_item_cards == true` (`full` mode): retains per-item cards, also capped to
///   `max_chars` when non-zero.
pub fn compact_vein_match_result(
    res: &mut CausalVeinMatchResult,
    max_chars: usize,
    include_item_cards: bool,
) {
    if !res.card_markdown.is_empty() && max_chars > 0 {
        res.card_markdown = truncate_vein_card(&res.card_markdown, max_chars);
    }
    for item in &mut res.matches {
        if !include_item_cards {
            item.card_markdown.clear();
        } else if !item.card_markdown.is_empty() && max_chars > 0 {
            item.card_markdown = truncate_vein_card(&item.card_markdown, max_chars);
        }
    }
}

/// Pure in-memory deterministic 1-2 hop downstream impact radius computation over `causal_veins`
/// and non-converge `node_links`. Never spawns `git` and never scans disk directories.
pub fn compute_impact_radius(
    project: &Project,
    raw_seeds: &[&str],
    max_hops: u8,
) -> ImpactRadiusReport {
    let max_hops = max_hops.clamp(1, 2);

    let mut seed_paths: Vec<String> = Vec::new();
    let mut seen_seed_keys: HashSet<String> = HashSet::new();
    for raw in raw_seeds {
        let norm = normalize_query_path_for_project(project, raw);
        if norm.is_empty() {
            continue;
        }
        let key = path_key(&norm);
        if seen_seed_keys.insert(key) {
            seed_paths.push(norm);
        }
    }

    if seed_paths.is_empty() {
        return ImpactRadiusReport {
            project_id: project.id.clone(),
            seed_paths,
            max_hops,
            hop1_nodes: Vec::new(),
            hop2_nodes: Vec::new(),
            affected_vein_ids: Vec::new(),
            affected_guardrail_ids: Vec::new(),
            truncated: false,
            total_impacted_count: 0,
        };
    }

    let mut adj: BTreeMap<String, Vec<(String, ImpactEdgeSource)>> = BTreeMap::new();
    let mut node_display: BTreeMap<String, String> = BTreeMap::new();

    let mut add_edge = |from_raw: &str,
                        to_raw: &str,
                        kind: ImpactSourceKind,
                        source_id: &str,
                        source_title: Option<&str>,
                        relation: Option<&str>| {
        let from_norm = normalize_rel(from_raw);
        let to_norm = normalize_rel(to_raw);
        if from_norm.is_empty() || to_norm.is_empty() || rel_eq_ci(&from_norm, &to_norm) {
            return;
        }
        if is_excluded_impact_node(project, &from_norm)
            || is_excluded_impact_node(project, &to_norm)
        {
            return;
        }
        let from_key = path_key(&from_norm);
        let to_key = path_key(&to_norm);
        node_display
            .entry(from_key.clone())
            .or_insert_with(|| from_norm.clone());
        node_display
            .entry(to_key)
            .or_insert_with(|| to_norm.clone());
        let clean_rel = relation
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let source = ImpactEdgeSource {
            kind,
            source_id: source_id.to_string(),
            source_title: source_title.map(str::to_string),
            relation: clean_rel,
            from_path: from_norm,
        };
        adj.entry(from_key).or_default().push((to_norm, source));
    };

    fn walk_bilateral_branches<F>(
        parent_path: &str,
        branch: &CausalVeinNode,
        inherited_side: Option<VeinSide>,
        vein_id: &str,
        vein_title: &str,
        add_edge: &mut F,
    ) where
        F: FnMut(&str, &str, ImpactSourceKind, &str, Option<&str>, Option<&str>),
    {
        let effective_side = branch.side.or(inherited_side);
        if effective_side == Some(VeinSide::Upstream) {
            add_edge(
                &branch.path,
                parent_path,
                ImpactSourceKind::CausalVein,
                vein_id,
                Some(vein_title),
                branch.relation.as_deref(),
            );
        } else {
            add_edge(
                parent_path,
                &branch.path,
                ImpactSourceKind::CausalVein,
                vein_id,
                Some(vein_title),
                branch.relation.as_deref(),
            );
        }
        for child in &branch.branches {
            walk_bilateral_branches(
                &branch.path,
                child,
                effective_side,
                vein_id,
                vein_title,
                add_edge,
            );
        }
    }

    fn walk_directed_branches<F>(
        parent_path: &str,
        branch: &CausalVeinNode,
        vein_id: &str,
        vein_title: &str,
        add_edge: &mut F,
    ) where
        F: FnMut(&str, &str, ImpactSourceKind, &str, Option<&str>, Option<&str>),
    {
        add_edge(
            parent_path,
            &branch.path,
            ImpactSourceKind::CausalVein,
            vein_id,
            Some(vein_title),
            branch.relation.as_deref(),
        );
        for child in &branch.branches {
            walk_directed_branches(&branch.path, child, vein_id, vein_title, add_edge);
        }
    }

    // 1. Edges from CausalVeins
    for vein in &project.causal_veins {
        for pair in vein.spine.windows(2) {
            add_edge(
                &pair[0].path,
                &pair[1].path,
                ImpactSourceKind::CausalVein,
                &vein.id,
                Some(&vein.title),
                pair[1].relation.as_deref(),
            );
        }
        for node in &vein.spine {
            if vein.layout == VeinLayout::Bilateral {
                for branch in &node.branches {
                    walk_bilateral_branches(
                        &node.path,
                        branch,
                        None,
                        &vein.id,
                        &vein.title,
                        &mut add_edge,
                    );
                }
            } else {
                for branch in &node.branches {
                    walk_directed_branches(
                        &node.path,
                        branch,
                        &vein.id,
                        &vein.title,
                        &mut add_edge,
                    );
                }
            }
        }
        for cl in &vein.cross_links {
            add_edge(
                &cl.from_path,
                &cl.to_path,
                ImpactSourceKind::CausalVein,
                &vein.id,
                Some(&vein.title),
                cl.label.as_deref(),
            );
        }
    }

    // 2. Edges from non-converge NodeLinks
    for lnk in &project.node_links {
        if lnk.kind == Some(LinkKind::Converge) {
            continue;
        }
        add_edge(
            &lnk.from_path,
            &lnk.to_path,
            ImpactSourceKind::NodeLink,
            &lnk.id,
            None,
            Some(&lnk.label),
        );
    }

    // 3. Match seeds against graph nodes (exact match or ancestor/descendant containment)
    let mut matched_seed_keys: BTreeSet<String> = BTreeSet::new();
    for (node_key, node_path) in &node_display {
        if seed_paths
            .iter()
            .any(|s| rel_eq_ci(s, node_path) || path_within(s, node_path) || path_within(node_path, s))
        {
            matched_seed_keys.insert(node_key.clone());
        }
    }

    let mut excluded_from_output: HashSet<String> = seen_seed_keys;
    excluded_from_output.extend(matched_seed_keys.iter().cloned());

    let collect_hop = |frontier: &BTreeSet<String>,
                       excluded: &HashSet<String>|
     -> BTreeMap<String, (String, Vec<ImpactEdgeSource>)> {
        let mut next: BTreeMap<String, (String, Vec<ImpactEdgeSource>)> = BTreeMap::new();
        for u_key in frontier {
            if let Some(edges) = adj.get(u_key) {
                for (target_path, edge_src) in edges {
                    let t_key = path_key(target_path);
                    if excluded.contains(&t_key) {
                        continue;
                    }
                    let entry = next
                        .entry(t_key)
                        .or_insert_with(|| (target_path.clone(), Vec::new()));
                    if !entry.1.contains(edge_src) {
                        entry.1.push(edge_src.clone());
                    }
                }
            }
        }
        next
    };

    let build_nodes = |hop: u8,
                       map: BTreeMap<String, (String, Vec<ImpactEdgeSource>)>|
     -> Vec<ImpactRadiusNode> {
        let mut nodes: Vec<ImpactRadiusNode> = map
            .into_values()
            .map(|(path, mut via_sources)| {
                via_sources.sort_by(|a, b| {
                    a.kind
                        .cmp(&b.kind)
                        .then_with(|| a.source_id.cmp(&b.source_id))
                        .then_with(|| a.from_path.cmp(&b.from_path))
                        .then_with(|| a.relation.cmp(&b.relation))
                });
                let mut gr_ids: BTreeSet<String> = BTreeSet::new();
                for g in &project.arch_guardrails {
                    let g_norm = normalize_rel(&g.path);
                    if !g_norm.is_empty() && (rel_eq_ci(&path, &g_norm) || path_within(&path, &g_norm))
                    {
                        gr_ids.insert(g.id.clone());
                    }
                }
                let guardrail_ids: Vec<String> = gr_ids.into_iter().collect();
                let touches_guardrail = !guardrail_ids.is_empty();
                ImpactRadiusNode {
                    path,
                    hop,
                    via_sources,
                    touches_guardrail,
                    guardrail_ids,
                }
            })
            .collect();
        nodes.sort_by(|a, b| {
            b.touches_guardrail
                .cmp(&a.touches_guardrail)
                .then_with(|| a.path.cmp(&b.path))
        });
        nodes
    };

    // Hop 1
    let hop1_map = collect_hop(&matched_seed_keys, &excluded_from_output);
    let hop1_keys: BTreeSet<String> = hop1_map.keys().cloned().collect();
    let mut hop1_nodes = build_nodes(1, hop1_map);

    // Hop 2
    let mut hop2_nodes = if max_hops >= 2 && !hop1_keys.is_empty() {
        let mut hop2_excluded = excluded_from_output;
        hop2_excluded.extend(hop1_keys.iter().cloned());
        let hop2_map = collect_hop(&hop1_keys, &hop2_excluded);
        build_nodes(2, hop2_map)
    } else {
        Vec::new()
    };

    let total_impacted_count = hop1_nodes.len() + hop2_nodes.len();
    let mut truncated = false;
    if hop1_nodes.len() > IMPACT_RADIUS_MAX_NODES {
        hop1_nodes.truncate(IMPACT_RADIUS_MAX_NODES);
        hop2_nodes.clear();
        truncated = true;
    } else {
        let remaining = IMPACT_RADIUS_MAX_NODES - hop1_nodes.len();
        if hop2_nodes.len() > remaining {
            hop2_nodes.truncate(remaining);
            truncated = true;
        }
    }

    let mut affected_vein_ids: BTreeSet<String> = BTreeSet::new();
    let mut affected_guardrail_ids: BTreeSet<String> = BTreeSet::new();
    for node in hop1_nodes.iter().chain(hop2_nodes.iter()) {
        for src in &node.via_sources {
            if src.kind == ImpactSourceKind::CausalVein {
                affected_vein_ids.insert(src.source_id.clone());
            }
        }
        for gid in &node.guardrail_ids {
            affected_guardrail_ids.insert(gid.clone());
        }
    }

    ImpactRadiusReport {
        project_id: project.id.clone(),
        seed_paths,
        max_hops,
        hop1_nodes,
        hop2_nodes,
        affected_vein_ids: affected_vein_ids.into_iter().collect(),
        affected_guardrail_ids: affected_guardrail_ids.into_iter().collect(),
        truncated,
        total_impacted_count,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{IdeSyncConfig, VeinLayout, VeinSide, VirtualNode};
    use std::collections::HashMap;
    use uuid::Uuid;

    fn mk_project(root: &Path) -> Project {
        Project {
            id: "vein_demo".to_string(),
            name: "VeinDemo".to_string(),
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

    fn mk_node(path: &str, relation: Option<&str>, branches: Vec<CausalVeinNode>) -> CausalVeinNode {
        CausalVeinNode {
            id: None,
            path: path.to_string(),
            symbol: None,
            label: None,
            relation: relation.map(String::from),
            relation_alias: None,
            note: None,
            note_alias: None,
            side: None,
            branches,
        }
    }

    #[test]
    fn validates_depth_node_count_and_path_traversal_limits() {
        // Empty spine rejected
        assert!(validate_and_normalize_vein_structure(&[], &[]).is_err());

        // Path traversal & leading-slash absolute paths rejected
        let bad_path = vec![mk_node("../secret.txt", None, vec![])];
        assert!(validate_and_normalize_vein_structure(&bad_path, &[]).is_err());
        let abs_unix = vec![mk_node("/etc/passwd", None, vec![])];
        assert!(validate_and_normalize_vein_structure(&abs_unix, &[]).is_err());
        let abs_unc = vec![mk_node("\\\\server\\share\\file.rs", None, vec![])];
        assert!(validate_and_normalize_vein_structure(&abs_unc, &[]).is_err());

        // Depth 9 exceeds CAUSAL_VEIN_MAX_DEPTH (8)
        let mut deep = mk_node("src/leaf.rs", None, vec![]);
        for idx in (1..=CAUSAL_VEIN_MAX_DEPTH).rev() {
            deep = mk_node(&format!("src/l{}.rs", idx), None, vec![deep]);
        }
        assert!(validate_and_normalize_vein_structure(&[deep], &[]).is_err());

        // Depth exactly 8 passes
        let mut exact_depth = mk_node("src/leaf.rs", None, vec![]);
        for idx in (1..CAUSAL_VEIN_MAX_DEPTH).rev() {
            exact_depth = mk_node(&format!("src/l{}.rs", idx), None, vec![exact_depth]);
        }
        assert!(validate_and_normalize_vein_structure(&[exact_depth], &[]).is_ok());

        // 65 nodes exceeds CAUSAL_VEIN_MAX_NODES (64)
        let too_many: Vec<CausalVeinNode> = (0..=CAUSAL_VEIN_MAX_NODES)
            .map(|i| mk_node(&format!("src/f{}.rs", i), None, vec![]))
            .collect();
        assert!(validate_and_normalize_vein_structure(&too_many, &[]).is_err());

        // Self cross_link rejected
        let ok_spine = vec![mk_node("src/a.rs", None, vec![])];
        let self_link = vec![CausalVeinCrossLink {
            from_path: "src/a.rs".to_string(),
            to_path: "src/a.rs".to_string(),
            label: None,
            label_alias: None,
        }];
        assert!(validate_and_normalize_vein_structure(&ok_spine, &self_link).is_err());
    }

    #[test]
    fn evaluates_freshness_l1_single_line_cursor_globs_and_l2_matching() {
        let tmp = std::env::temp_dir().join(format!("ambervein_veins_{}", Uuid::new_v4()));
        fs::create_dir_all(tmp.join("docs")).unwrap();
        fs::create_dir_all(tmp.join("crates/core/src")).unwrap();
        fs::create_dir_all(tmp.join("web/src")).unwrap();
        fs::write(tmp.join("docs/spec.md"), "# Spec\n").unwrap();
        fs::write(tmp.join("crates/core/src/engine.rs"), "pub fn run() {}\n").unwrap();
        fs::write(tmp.join("web/src/panel.tsx"), "export const P = () => null;\n").unwrap();

        let mut p = mk_project(&tmp);
        p.virtual_nodes.push(VirtualNode {
            id: "virtual_vision".to_string(),
            parent_path: String::new(),
            name: "virtual_vision".to_string(),
            display_name: Some("Vision".to_string()),
            is_dir: false,
            role: None,
            created_at: "2026-01-01T00:00:00Z".to_string(),
        });

        let vein = CausalVein {
            id: "vein-11223344".to_string(),
            title: "Core Engine Flow".to_string(),
            title_alias: None,
            rationale: "Left-to-right causal chain from spec to UI.".to_string(),
            rationale_alias: None,
            layout: VeinLayout::Logic,
            perspective: None,
            spine: vec![
                CausalVeinNode {
                    id: None,
                    path: "docs/spec.md".to_string(),
                    symbol: None,
                    label: Some("Spec".to_string()),
                    relation: None,
                    relation_alias: None,
                    note: None,
                    note_alias: None,
                    side: Some(VeinSide::Upstream),
                    branches: vec![mk_node("virtual_vision", Some("aligns"), vec![])],
                },
                CausalVeinNode {
                    id: None,
                    path: "crates/core/src/engine.rs".to_string(),
                    symbol: None,
                    label: Some("Engine".to_string()),
                    relation: Some("implements".to_string()),
                    relation_alias: None,
                    note: Some("Zero-token engine".to_string()),
                    note_alias: None,
                    side: Some(VeinSide::Downstream),
                    branches: vec![
                        mk_node("web/src", Some("drives"), vec![]),
                        mk_node("crates/core/src/deleted.rs", Some("legacy"), vec![]),
                    ],
                },
            ],
            cross_links: vec![CausalVeinCrossLink {
                from_path: "docs/spec.md".to_string(),
                to_path: "web/src/panel.tsx".to_string(),
                label: Some("verifies".to_string()),
                label_alias: None,
            }],
            color: Some("#f59e0b".to_string()),
            pin_to_ide_rules: true,
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        };
        p.causal_veins.push(vein.clone());

        let status = evaluate_causal_vein(&p, &vein);
        assert_eq!(status.freshness, VeinFreshness::Stale);
        assert_eq!(status.stale_paths, vec!["crates/core/src/deleted.rs"]);
        assert_eq!(status.total_nodes, 5);

        // L1 single-line index filters out stale path while preserving live spine + 1st-level branches
        let l1 = status.l1_line.expect("l1 line should be generated");
        assert!(!l1.contains('\n'));
        assert!(l1.contains("[vein-11223344] (logic) Core Engine Flow:"));
        assert!(l1.contains("`docs/spec.md` (`virtual_vision`)"));
        assert!(l1.contains("--[implements]--> `crates/core/src/engine.rs` (`web/src`)"));
        assert!(!l1.contains("deleted.rs"));
        assert!(!l1.contains("Left-to-right causal chain"));

        // Cursor globs exclude virtual nodes & deleted files, and append `/**` for directories
        let globs = collect_vein_cursor_globs(&p, &vein);
        assert!(globs.contains(&"docs/spec.md".to_string()));
        assert!(globs.contains(&"crates/core/src/engine.rs".to_string()));
        assert!(globs.contains(&"web/src/**".to_string()));
        assert!(globs.contains(&"web/src/panel.tsx".to_string()));
        assert!(!globs.iter().any(|g| g.contains("virtual_vision")));
        assert!(!globs.iter().any(|g| g.contains("deleted.rs")));

        // L2 matching works on exact path, child file under dir node, and absolute path inside root
        let m_exact = match_veins_for_path(&p, "crates/core/src/engine.rs");
        assert_eq!(m_exact.matched_count, 1);
        assert!(m_exact.matches[0].exact_match);
        assert!(m_exact.card_markdown.contains("Core Engine Flow"));

        let m_dir_child = match_veins_for_path(&p, "web/src/other.tsx");
        assert_eq!(m_dir_child.matched_count, 1);
        assert!(!m_dir_child.matches[0].exact_match);

        let abs_query = tmp.join("docs/spec.md").to_string_lossy().to_string();
        let m_abs = match_veins_for_path(&p, &abs_query);
        assert_eq!(m_abs.matched_count, 1);
        assert!(m_abs.matches[0].exact_match);

        // Unrelated path matches zero veins
        let m_none = match_veins_for_path(&p, "README.md");
        assert_eq!(m_none.matched_count, 0);
        assert!(m_none.card_markdown.is_empty());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn path_symbol_normalization_explicit_overrides_inline_and_trims() {
        let spine = vec![
            // Inline #symbol parsed and stripped from stored path
            CausalVeinNode {
                id: None,
                path: "crates/core/src/veins.rs#compute_impact_radius".to_string(),
                symbol: None,
                label: None,
                relation: None,
                relation_alias: None,
                note: None,
                note_alias: None,
                side: None,
                branches: vec![
                    // Explicit symbol overrides inline #symbol, and #... is stripped from path
                    CausalVeinNode {
                        id: None,
                        path: "crates/core/src/models.rs#OldSym".to_string(),
                        symbol: Some("  VeinPerspective  ".to_string()),
                        label: None,
                        relation: Some("uses".to_string()),
                        relation_alias: None,
                        note: None,
                        note_alias: None,
                        side: None,
                        branches: vec![],
                    },
                    // Whitespace explicit symbol falls back to inline #symbol
                    CausalVeinNode {
                        id: None,
                        path: "crates/core/src/dto.rs#ComputeImpactRadiusReq".to_string(),
                        symbol: Some("   ".to_string()),
                        label: None,
                        relation: None,
                        relation_alias: None,
                        note: None,
                        note_alias: None,
                        side: None,
                        branches: vec![],
                    },
                    // Whitespace inline & explicit both collapse to None
                    CausalVeinNode {
                        id: None,
                        path: "crates/core/src/lib.rs#   ".to_string(),
                        symbol: Some("  \t ".to_string()),
                        label: None,
                        relation: None,
                        relation_alias: None,
                        note: None,
                        note_alias: None,
                        side: None,
                        branches: vec![],
                    },
                ],
            },
        ];

        let (norm_spine, _) = validate_and_normalize_vein_structure(&spine, &[]).unwrap();
        assert_eq!(norm_spine[0].path, "crates/core/src/veins.rs");
        assert_eq!(
            norm_spine[0].symbol.as_deref(),
            Some("compute_impact_radius")
        );
        assert_eq!(norm_spine[0].branches[0].path, "crates/core/src/models.rs");
        assert_eq!(
            norm_spine[0].branches[0].symbol.as_deref(),
            Some("VeinPerspective")
        );
        assert_eq!(norm_spine[0].branches[1].path, "crates/core/src/dto.rs");
        assert_eq!(
            norm_spine[0].branches[1].symbol.as_deref(),
            Some("ComputeImpactRadiusReq")
        );
        assert_eq!(norm_spine[0].branches[2].path, "crates/core/src/lib.rs");
        assert_eq!(norm_spine[0].branches[2].symbol, None);
    }

    #[test]
    fn symbol_verification_distinguishes_stale_symbols_from_stale_paths_and_formats_perspective() {
        use crate::models::VeinPerspective;

        let tmp = std::env::temp_dir().join(format!("ambervein_vein_sym_{}", Uuid::new_v4()));
        fs::create_dir_all(tmp.join("src/subdir")).unwrap();
        fs::write(
            tmp.join("src/engine.rs"),
            "pub fn run_engine() {}\npub struct EngineState;\n",
        )
        .unwrap();
        fs::write(tmp.join("src/blob.bin"), [0u8, 1, 2, 3, 4]).unwrap();

        let mut p = mk_project(&tmp);
        p.virtual_nodes.push(VirtualNode {
            id: "virt_hub".to_string(),
            parent_path: String::new(),
            name: "virt_hub".to_string(),
            display_name: Some("Virtual Hub".to_string()),
            is_dir: false,
            role: None,
            created_at: "2026-01-01T00:00:00Z".to_string(),
        });

        // 1. All live symbols -> Fresh + perspective in L1/L2/match
        let fresh_vein = CausalVein {
            id: "vein-fresh001".to_string(),
            title: "Runtime Flow".to_string(),
            title_alias: None,
            rationale: "Verifies live symbols.".to_string(),
            rationale_alias: None,
            layout: VeinLayout::Logic,
            perspective: Some(VeinPerspective::Flow),
            spine: vec![CausalVeinNode {
                id: None,
                path: "src/engine.rs".to_string(),
                symbol: Some("run_engine".to_string()),
                label: None,
                relation: None,
                relation_alias: None,
                note: None,
                note_alias: None,
                side: None,
                branches: vec![CausalVeinNode {
                    id: None,
                    path: "src/engine.rs".to_string(),
                    symbol: Some("EngineState".to_string()),
                    label: None,
                    relation: Some("mutates".to_string()),
                    relation_alias: None,
                    note: None,
                    note_alias: None,
                    side: None,
                    branches: vec![],
                }],
            }],
            cross_links: vec![],
            color: None,
            pin_to_ide_rules: true,
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        };
        p.causal_veins.push(fresh_vein.clone());

        let ev_fresh = evaluate_causal_vein(&p, &fresh_vein);
        assert_eq!(ev_fresh.freshness, VeinFreshness::Fresh);
        assert!(ev_fresh.stale_paths.is_empty());
        assert!(ev_fresh.stale_symbols.is_empty());
        let l1 = ev_fresh.l1_line.unwrap();
        assert!(l1.contains("[vein-fresh001] (logic|flow) Runtime Flow:"));
        let l2 = format_vein_detail_card(&p, &fresh_vein);
        assert!(l2.contains("### [vein-fresh001] Runtime Flow (`logic` · `flow`)"));
        assert!(l2.contains("`src/engine.rs#run_engine`"));
        assert!(!l2.contains("[STALE"));

        let matched = match_veins_for_path(&p, "src/engine.rs");
        assert_eq!(matched.matched_count, 1);
        assert_eq!(matched.matches[0].perspective, Some(VeinPerspective::Flow));

        // 2. Missing symbol, directory with symbol, virtual node with symbol, binary file with symbol, and missing file with symbol
        let stale_vein = CausalVein {
            id: "vein-stale002".to_string(),
            title: "Symbol Audit".to_string(),
            title_alias: None,
            rationale: String::new(),
            rationale_alias: None,
            layout: VeinLayout::Logic,
            perspective: Some(VeinPerspective::Data),
            spine: vec![
                CausalVeinNode {
                    id: None,
                    path: "src/engine.rs".to_string(),
                    symbol: Some("missing_fn".to_string()),
                    label: None,
                    relation: None,
                    relation_alias: None,
                    note: None,
                    note_alias: None,
                    side: None,
                    branches: vec![
                        CausalVeinNode {
                            id: None,
                            path: "src/subdir".to_string(),
                            symbol: Some("DirSym".to_string()),
                            label: None,
                            relation: None,
                            relation_alias: None,
                            note: None,
                            note_alias: None,
                            side: None,
                            branches: vec![],
                        },
                        CausalVeinNode {
                            id: None,
                            path: "virt_hub".to_string(),
                            symbol: Some("VirtSym".to_string()),
                            label: None,
                            relation: None,
                            relation_alias: None,
                            note: None,
                            note_alias: None,
                            side: None,
                            branches: vec![],
                        },
                        CausalVeinNode {
                            id: None,
                            path: "src/blob.bin".to_string(),
                            symbol: Some("BinSym".to_string()),
                            label: None,
                            relation: None,
                            relation_alias: None,
                            note: None,
                            note_alias: None,
                            side: None,
                            branches: vec![],
                        },
                        CausalVeinNode {
                            id: None,
                            path: "src/does_not_exist.rs".to_string(),
                            symbol: Some("DeadFileSym".to_string()),
                            label: None,
                            relation: None,
                            relation_alias: None,
                            note: None,
                            note_alias: None,
                            side: None,
                            branches: vec![],
                        },
                    ],
                },
            ],
            cross_links: vec![],
            color: None,
            pin_to_ide_rules: true,
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        };
        let ev_stale = evaluate_causal_vein(&p, &stale_vein);
        assert_eq!(ev_stale.freshness, VeinFreshness::Stale);
        // Only the missing file is in stale_paths; directory/virtual/binary/missing-symbol files are NOT in stale_paths!
        assert_eq!(ev_stale.stale_paths, vec!["src/does_not_exist.rs"]);
        // Dead file is NOT double-reported into stale_symbols!
        assert_eq!(
            ev_stale.stale_symbols,
            vec![
                "src/blob.bin#BinSym",
                "src/engine.rs#missing_fn",
                "src/subdir#DirSym",
                "virt_hub#VirtSym",
            ]
        );
        let l2_stale = format_vein_detail_card(&p, &stale_vein);
        assert!(l2_stale.contains("`src/engine.rs#missing_fn` [STALE: missing symbol]"));
        assert!(l2_stale.contains("`src/subdir#DirSym` [STALE: missing symbol]"));
        assert!(l2_stale.contains("`virt_hub#VirtSym` [STALE: missing symbol]"));
        assert!(l2_stale.contains("`src/does_not_exist.rs#DeadFileSym` [STALE]"));

        // Hygiene doctor reports stale_symbols cleanly when stale_paths is empty
        let mut p_sym_only = mk_project(&tmp);
        let sym_only_vein = CausalVein {
            id: "vein-symonly3".to_string(),
            title: "Only Missing Symbol".to_string(),
            title_alias: None,
            rationale: String::new(),
            rationale_alias: None,
            layout: VeinLayout::Logic,
            perspective: None,
            spine: vec![CausalVeinNode {
                id: None,
                path: "src/engine.rs".to_string(),
                symbol: Some("gone_symbol".to_string()),
                label: None,
                relation: None,
                relation_alias: None,
                note: None,
                note_alias: None,
                side: None,
                branches: vec![],
            }],
            cross_links: vec![],
            color: None,
            pin_to_ide_rules: true,
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        };
        p_sym_only.causal_veins.push(sym_only_vein);
        let hygiene_rep = crate::hygiene::audit_project_hygiene(&p_sym_only);
        assert_eq!(hygiene_rep.summary.stale_vein_count, 1);
        let stale_issue = hygiene_rep
            .issues
            .iter()
            .find(|i| i.category == crate::models::HygieneCategory::StaleCausalVein)
            .unwrap();
        assert_eq!(stale_issue.path, "src/engine.rs#gone_symbol");
        assert!(stale_issue
            .reason
            .contains("stale symbols: src/engine.rs#gone_symbol"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn impact_radius_bilateral_vein_27f4e9ce_directional_semantics() {
        use crate::models::{ArchGuardrail, GuardrailOrigin, VeinPerspective};

        let tmp = std::env::temp_dir().join(format!("ambervein_imp_bilat_{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();
        let mut p = mk_project(&tmp);

        // Modeled on a bilateral data hub with upstream persistence/spec and downstream API/UI
        let vein = CausalVein {
            id: "vein-demo0001".to_string(),
            title: "核心模型双向放射链".to_string(),
            title_alias: None,
            rationale: "models.rs hub with upstream persistence/spec and downstream API/UI.".to_string(),
            rationale_alias: None,
            layout: VeinLayout::Bilateral,
            perspective: Some(VeinPerspective::Data),
            spine: vec![CausalVeinNode {
                id: None,
                path: "crates/ambervein-core/src/models.rs".to_string(),
                symbol: None,
                label: Some("Models Hub".to_string()),
                relation: None,
                relation_alias: None,
                note: None,
                note_alias: None,
                side: None,
                branches: vec![
                    CausalVeinNode {
                        id: None,
                        path: "crates/ambervein-core/src/git_store.rs".to_string(),
                        symbol: None,
                        label: None,
                        relation: Some("persists".to_string()),
                        relation_alias: None,
                        note: None,
                        note_alias: None,
                        side: Some(VeinSide::Upstream),
                        branches: vec![CausalVeinNode {
                            id: None,
                            path: "docs/02_git_native_storage.md".to_string(),
                            symbol: None,
                            label: None,
                            relation: Some("specifies".to_string()),
                            relation_alias: None,
                            note: None,
                            note_alias: None,
                            side: None, // inherits Upstream
                            branches: vec![],
                        }],
                    },
                    CausalVeinNode {
                        id: None,
                        path: "crates/ambervein-core/src/migrations.rs".to_string(),
                        symbol: None,
                        label: None,
                        relation: Some("migrates".to_string()),
                        relation_alias: None,
                        note: None,
                        note_alias: None,
                        side: Some(VeinSide::Upstream),
                        branches: vec![],
                    },
                    CausalVeinNode {
                        id: None,
                        path: "crates/ambervein-core/src/dto.rs".to_string(),
                        symbol: None,
                        label: None,
                        relation: Some("exposes".to_string()),
                        relation_alias: None,
                        note: None,
                        note_alias: None,
                        side: Some(VeinSide::Downstream),
                        branches: vec![],
                    },
                    CausalVeinNode {
                        id: None,
                        path: "crates/ambervein-core/src/store.rs".to_string(),
                        symbol: None,
                        label: None,
                        relation: Some("manages".to_string()),
                        relation_alias: None,
                        note: None,
                        note_alias: None,
                        side: Some(VeinSide::Downstream),
                        branches: vec![
                            mk_node("crates/ambervein-core/src/store/veins.rs", Some("veins"), vec![]),
                            mk_node("crates/ambervein-core/src/store/todos.rs", Some("todos"), vec![]),
                        ],
                    },
                    CausalVeinNode {
                        id: None,
                        path: "crates/http-api/src/main.rs".to_string(),
                        symbol: None,
                        label: None,
                        relation: Some("serves".to_string()),
                        relation_alias: None,
                        note: None,
                        note_alias: None,
                        side: Some(VeinSide::Downstream),
                        branches: vec![],
                    },
                    CausalVeinNode {
                        id: None,
                        path: "crates/desktop-host/src/main.rs".to_string(),
                        symbol: None,
                        label: None,
                        relation: Some("ipc".to_string()),
                        relation_alias: None,
                        note: None,
                        note_alias: None,
                        side: Some(VeinSide::Downstream),
                        branches: vec![],
                    },
                    CausalVeinNode {
                        id: None,
                        path: "crates/ambervein-cli/src/mcp.rs".to_string(),
                        symbol: None,
                        label: None,
                        relation: Some("mcp".to_string()),
                        relation_alias: None,
                        note: None,
                        note_alias: None,
                        side: Some(VeinSide::Downstream),
                        branches: vec![],
                    },
                ],
            }],
            cross_links: vec![CausalVeinCrossLink {
                from_path: "crates/ambervein-core/src/dto.rs".to_string(),
                to_path: "web/src/types.ts".to_string(),
                label: Some("TS contract".to_string()),
                label_alias: None,
            }],
            color: None,
            pin_to_ide_rules: true,
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        };
        p.causal_veins.push(vein);
        p.arch_guardrails.push(ArchGuardrail {
            id: "gr-models".to_string(),
            title: "Models Contract".to_string(),
            why_it_matters: "Schema compatibility".to_string(),
            path: "crates/ambervein-core/src/models.rs".to_string(),
            symbols: vec![],
            scope: None,
            when_to_use: "model changes".to_string(),
            anti_pattern: "no breaking change".to_string(),
            forbidden_patterns: vec![],
            origin: GuardrailOrigin::HumanLocked,
            supersedes: vec![],
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        });

        // Case 1: Seed `git_store.rs` -> hop1 = `models.rs` (guardrail touched), hop2 = downstream nodes ONLY
        let rep_git = compute_impact_radius(&p, &["crates/ambervein-core/src/git_store.rs"], 2);
        let h1_paths: Vec<&str> = rep_git.hop1_nodes.iter().map(|n| n.path.as_str()).collect();
        let h2_paths: Vec<&str> = rep_git.hop2_nodes.iter().map(|n| n.path.as_str()).collect();
        assert_eq!(h1_paths, vec!["crates/ambervein-core/src/models.rs"]);
        assert!(rep_git.hop1_nodes[0].touches_guardrail);
        assert_eq!(rep_git.hop1_nodes[0].guardrail_ids, vec!["gr-models"]);
        assert_eq!(rep_git.affected_guardrail_ids, vec!["gr-models"]);
        assert_eq!(rep_git.affected_vein_ids, vec!["vein-demo0001"]);
        assert!(h2_paths.contains(&"crates/ambervein-core/src/dto.rs"));
        assert!(h2_paths.contains(&"crates/ambervein-core/src/store.rs"));
        assert!(h2_paths.contains(&"crates/http-api/src/main.rs"));
        assert!(h2_paths.contains(&"crates/desktop-host/src/main.rs"));
        assert!(h2_paths.contains(&"crates/ambervein-cli/src/mcp.rs"));
        assert!(
            !h2_paths.contains(&"crates/ambervein-core/src/migrations.rs"),
            "Must NEVER flow back into sibling upstream migrations.rs"
        );
        assert!(
            !h2_paths.contains(&"docs/02_git_native_storage.md"),
            "Must NEVER flow back into upstream spec doc"
        );

        // Case 2: Seed `models.rs` -> hop1 = downstream only, hop2 = store/veins.rs, store/todos.rs, web/src/types.ts
        let rep_models = compute_impact_radius(&p, &["crates/ambervein-core/src/models.rs"], 2);
        let m1: Vec<&str> = rep_models.hop1_nodes.iter().map(|n| n.path.as_str()).collect();
        let m2: Vec<&str> = rep_models.hop2_nodes.iter().map(|n| n.path.as_str()).collect();
        assert!(!m1.contains(&"crates/ambervein-core/src/git_store.rs"));
        assert!(!m1.contains(&"crates/ambervein-core/src/migrations.rs"));
        assert!(m1.contains(&"crates/ambervein-core/src/dto.rs"));
        assert!(m1.contains(&"crates/ambervein-core/src/store.rs"));
        assert_eq!(
            m2,
            vec![
                "crates/ambervein-core/src/store/todos.rs",
                "crates/ambervein-core/src/store/veins.rs",
                "web/src/types.ts",
            ]
        );

        // Case 3: Seed `dto.rs` -> hop1 = `web/src/types.ts`, never flows back to `models.rs`
        let rep_dto = compute_impact_radius(&p, &["crates/ambervein-core/src/dto.rs"], 2);
        let d1: Vec<&str> = rep_dto.hop1_nodes.iter().map(|n| n.path.as_str()).collect();
        assert_eq!(d1, vec!["web/src/types.ts"]);
        assert!(rep_dto.hop2_nodes.is_empty());

        // Case 4: max_hops clamping (0 -> 1, 9 -> 2)
        let rep_clamp0 = compute_impact_radius(&p, &["crates/ambervein-core/src/models.rs"], 0);
        assert_eq!(rep_clamp0.max_hops, 1);
        assert!(rep_clamp0.hop2_nodes.is_empty());
        let rep_clamp9 = compute_impact_radius(&p, &["crates/ambervein-core/src/models.rs"], 9);
        assert_eq!(rep_clamp9.max_hops, 2);
        assert!(!rep_clamp9.hop2_nodes.is_empty());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn impact_radius_edge_cases_ancestor_dir_converge_hidden_dedup_and_60_cap() {
        use crate::models::NodeLink;

        let tmp = std::env::temp_dir().join(format!("ambervein_imp_edge_{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();
        let mut p = mk_project(&tmp);

        // Converge hub blocks propagation: `src/a.rs -> milestone_hub -> src/after_hub.rs`
        p.node_roles
            .insert("milestone_hub".to_string(), NodeRole::Converge);
        p.hidden_nodes.push("src/hidden.rs".to_string());

        p.causal_veins.push(CausalVein {
            id: "vein-edge".to_string(),
            title: "Edge Cases".to_string(),
            title_alias: None,
            rationale: String::new(),
            rationale_alias: None,
            layout: VeinLayout::Logic,
            perspective: None,
            spine: vec![
                mk_node("crates/core/src/store", None, vec![]),
                mk_node("crates/server/src/main.rs", Some("calls"), vec![]),
            ],
            cross_links: vec![
                CausalVeinCrossLink {
                    from_path: "src/a.rs".to_string(),
                    to_path: "milestone_hub".to_string(),
                    label: Some("converges".to_string()),
                    label_alias: None,
                },
                CausalVeinCrossLink {
                    from_path: "milestone_hub".to_string(),
                    to_path: "src/after_hub.rs".to_string(),
                    label: Some("blocked".to_string()),
                    label_alias: None,
                },
                CausalVeinCrossLink {
                    from_path: "src/a.rs".to_string(),
                    to_path: "src/hidden.rs".to_string(),
                    label: Some("hidden".to_string()),
                    label_alias: None,
                },
                CausalVeinCrossLink {
                    from_path: "src/a.rs".to_string(),
                    to_path: "src/live_b.rs".to_string(),
                    label: Some("live".to_string()),
                    label_alias: None,
                },
                // Back-edge to seed & hop1 to ensure seed never enters hop1 and hop1 never enters hop2
                CausalVeinCrossLink {
                    from_path: "src/live_b.rs".to_string(),
                    to_path: "src/a.rs".to_string(),
                    label: Some("cycle_to_seed".to_string()),
                    label_alias: None,
                },
                CausalVeinCrossLink {
                    from_path: "src/live_b.rs".to_string(),
                    to_path: "src/live_c.rs".to_string(),
                    label: Some("hop2".to_string()),
                    label_alias: None,
                },
            ],
            color: None,
            pin_to_ide_rules: true,
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        });

        // Converge NodeLink skipped, regular NodeLink included
        p.node_links.push(NodeLink {
            id: "lnk-conv".to_string(),
            from_path: "src/a.rs".to_string(),
            to_path: "src/conv_target.rs".to_string(),
            label: "converge".to_string(),
            note: None,
            color: None,
            from_port: None,
            to_port: None,
            kind: Some(LinkKind::Converge),
            flow_state: None,
            sync_watch: None,
            created_at: "2026-01-01T00:00:00Z".to_string(),
        });
        p.node_links.push(NodeLink {
            id: "lnk-norm".to_string(),
            from_path: "src/a.rs".to_string(),
            to_path: "src/via_link.rs".to_string(),
            label: "notifies".to_string(),
            note: None,
            color: None,
            from_port: None,
            to_port: None,
            kind: None,
            flow_state: None,
            sync_watch: None,
            created_at: "2026-01-01T00:00:00Z".to_string(),
        });

        // 1) Ancestor dir matching: seed `crates/core/src/store/veins.rs` matches dir anchor `crates/core/src/store`
        let rep_dir = compute_impact_radius(&p, &["crates/core/src/store/veins.rs"], 2);
        let dir_h1: Vec<&str> = rep_dir.hop1_nodes.iter().map(|n| n.path.as_str()).collect();
        assert_eq!(dir_h1, vec!["crates/server/src/main.rs"]);
        assert!(rep_dir.hop2_nodes.is_empty());

        // 2) Hidden, Converge hub blocking, LinkKind::Converge skipping, cycle dedup
        let rep_a = compute_impact_radius(&p, &["src/a.rs", "src/a.rs"], 2);
        assert_eq!(rep_a.seed_paths, vec!["src/a.rs"]);
        let a_h1: Vec<&str> = rep_a.hop1_nodes.iter().map(|n| n.path.as_str()).collect();
        let a_h2: Vec<&str> = rep_a.hop2_nodes.iter().map(|n| n.path.as_str()).collect();
        assert_eq!(a_h1, vec!["src/live_b.rs", "src/via_link.rs"]);
        assert_eq!(a_h2, vec!["src/live_c.rs"]);
        assert!(!a_h1.contains(&"milestone_hub"));
        assert!(!a_h2.contains(&"src/after_hub.rs"));
        assert!(!a_h1.contains(&"src/hidden.rs"));
        assert!(!a_h1.contains(&"src/conv_target.rs"));
        assert!(!a_h2.contains(&"src/a.rs"));

        // 3) 60-node truncation cap preserves hop1 first and reports pre-truncation total_impacted_count
        let mut p_cap = mk_project(&tmp);
        for i in 0..40 {
            p_cap.node_links.push(NodeLink {
                id: format!("lnk-h1-{}", i),
                from_path: "src/root.rs".to_string(),
                to_path: format!("src/h1_{:02}.rs", i),
                label: "h1".to_string(),
                note: None,
                color: None,
                from_port: None,
                to_port: None,
                kind: None,
                flow_state: None,
                sync_watch: None,
                created_at: "2026-01-01T00:00:00Z".to_string(),
            });
        }
        for i in 0..35 {
            p_cap.node_links.push(NodeLink {
                id: format!("lnk-h2-{}", i),
                from_path: "src/h1_00.rs".to_string(),
                to_path: format!("src/h2_{:02}.rs", i),
                label: "h2".to_string(),
                note: None,
                color: None,
                from_port: None,
                to_port: None,
                kind: None,
                flow_state: None,
                sync_watch: None,
                created_at: "2026-01-01T00:00:00Z".to_string(),
            });
        }
        let rep_cap = compute_impact_radius(&p_cap, &["src/root.rs"], 2);
        assert!(rep_cap.truncated);
        assert_eq!(rep_cap.total_impacted_count, 75);
        assert_eq!(rep_cap.hop1_nodes.len(), 40);
        assert_eq!(rep_cap.hop2_nodes.len(), IMPACT_RADIUS_MAX_NODES - 40);
        assert_eq!(
            rep_cap.hop1_nodes.len() + rep_cap.hop2_nodes.len(),
            IMPACT_RADIUS_MAX_NODES
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn legacy_veins_json_without_perspective_or_symbol_deserializes_cleanly() {
        let legacy_json = r#"[
            {
                "id": "vein-legacy01",
                "title": "Historical Snapshot Vein",
                "rationale": "Saved before perspective and symbol existed.",
                "layout": "logic",
                "spine": [
                    {
                        "path": "docs/spec.md",
                        "label": "Spec"
                    },
                    {
                        "path": "src/main.rs",
                        "relation": "implements"
                    }
                ],
                "cross_links": [],
                "created_at": "2026-01-01T00:00:00Z",
                "updated_at": "2026-01-01T00:00:00Z"
            }
        ]"#;
        let veins: Vec<CausalVein> = serde_json::from_str(legacy_json).unwrap();
        assert_eq!(veins.len(), 1);
        assert_eq!(veins[0].perspective, None);
        assert_eq!(veins[0].spine[0].symbol, None);
        assert_eq!(veins[0].spine[1].symbol, None);

        // Also verify `git_store::parse_project_from_git_store_blobs` (Time Machine path) handles legacy veins.json cleanly
        let base_proj = mk_project(Path::new("."));
        let mut blobs: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        blobs.insert(
            "project.json".to_string(),
            br#"{
                "id": "tm_proj",
                "name": "TimeMachine",
                "template_id": "software_dev",
                "description": "",
                "created_at": "2026-01-01T00:00:00Z",
                "updated_at": "2026-01-01T00:00:00Z"
            }"#
            .to_vec(),
        );
        blobs.insert("veins.json".to_string(), legacy_json.as_bytes().to_vec());
        let parsed = crate::git_store::parse_project_from_git_store_blobs(&base_proj, &blobs)
            .unwrap()
            .expect("project should parse from historical blobs");
        assert_eq!(parsed.causal_veins.len(), 1);
        assert_eq!(parsed.causal_veins[0].perspective, None);
        assert_eq!(parsed.causal_veins[0].spine[0].symbol, None);
    }
}
