//! Pure `project_neural_slice -> NeuralSliceIR` projection engine and Attention-Native
//! Recency-Last `@AV-SLICE v1` renderer.
//!
//! Architectural invariants:
//! - Strictly pure in-memory function: zero disk I/O, zero git subprocesses, zero floats.
//! - Surface truth (`ArchGuardrail`, `CausalVein`, `node_links`) is
//!   ALWAYS overlaid live in memory and NEVER baked into `hist`/`wt` caches.
//! - Auto-discovered edges strictly obey `degree <= MAX_NODE_DEGREE (20)` with zero exceptions;
//!   human edges (`Slot 0 LAW`, `Slot 1 VEIN`) are never circuit-broken.
//! - Decoupled trimming vs rendering:
//!   - Trimming order: `Slot 3 [SYNAPSE]` -> `Slot 1 [VEIN]` fold to triplet -> `Slot 2 [PAIN]`
//!     -> `Slot 0 [LAW|MUST]` NEVER truncated.
//!   - Rendering order (Recency-Last): `[SYNAPSE]` -> `[VEIN]` -> `[PAIN]` -> `[LAW|MUST]` last.

use super::index::{is_cross_boundary, is_different_parent_dir, neural_path_key};
use super::{
    BUDGET_HOOK_EDIT_TOK, BUDGET_HOOK_READ_TOK, BUDGET_MCP_HANDOFF_TOK, DEFAULT_COS_MIN_BP,
    EDGE_CO_CHANGE, EDGE_CROSS_BOUNDARY, EDGE_DOC_PAIR, EDGE_IMPORT_IN, EDGE_IMPORT_OUT,
    EDGE_TEST_PAIR, HOOK_MIN_SCOPE_DEPTH, MAX_LAW_LINE_BYTES, MAX_NODE_DEGREE,
    MAX_VEIN_SLICE_BYTES, MAX_VEIN_TRIPLET_BYTES, NODE_KIND_DOC, NODE_KIND_PROD, NODE_KIND_TEST,
    NeuralHistCache, NeuralWtCache, PAIN_MIN_FIX_90D, PAIN_MIN_REVERT_90D, SliceCoverage,
    SliceLens, SliceToolMode,
};
use crate::guardrails::{guardrail_matches_scope, rust_facade_owns_submodule};
use crate::guardrails_compiler::stable_fingerprint_hex;
use crate::models::{
    ArchGuardrail, CausalVein, CausalVeinNode, GuardrailOrigin, LinkKind, NodeLink, Project,
    VeinPerspective,
};
use crate::runtime_paths::estimate_tokens_canonical;
use crate::scanner::{normalize_rel, rel_is_within};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};

/// Live `.ambervein/` truth snapshot passed to `project_neural_slice` (never cached on disk).
pub struct NeuralTruthView<'a> {
    pub guardrails: &'a [ArchGuardrail],
    pub causal_veins: &'a [CausalVein],
    pub node_links: &'a [NodeLink],
}

impl<'a> NeuralTruthView<'a> {
    pub fn from_project(p: &'a Project) -> Self {
        Self {
            guardrails: &p.arch_guardrails,
            causal_veins: &p.causal_veins,
            node_links: &p.node_links,
        }
    }

    pub fn from_slim(slim: &'a super::cache::SlimProjectMeta) -> Self {
        Self {
            guardrails: &slim.arch_guardrails,
            causal_veins: &slim.causal_veins,
            node_links: &slim.node_links,
        }
    }

    pub fn empty() -> Self {
        Self {
            guardrails: &[],
            causal_veins: &[],
            node_links: &[],
        }
    }
}

/// Query options for `project_neural_slice`.
#[derive(Debug, Clone)]
pub struct NeuralSliceOptions {
    pub seed_path: String,
    pub tool_mode: SliceToolMode,
    /// When `true` (Hook channel), even `SliceToolMode::Auto` stays strictly bounded to
    /// `BUDGET_HOOK_EDIT_TOK (250)` and `HOOK_MIN_SCOPE_DEPTH = 2` (never escalates to MCP 700 tok).
    pub is_hook_surface: bool,
    pub active_lens: SliceLens,
    pub token_budget: Option<usize>,
    pub cos_min_bp: u16,
    pub suppressed_vein_ids: HashSet<String>,
    pub absorb_vein_and_synapse: bool,
    pub law_only_penetration: bool,
    pub apply_silence_gate: bool,
    /// `true` when `hist` cache was served via SWR fallback from a prior HEAD OID.
    pub hist_stale_head: bool,
}

impl NeuralSliceOptions {
    pub fn new(seed_path: impl Into<String>, tool_mode: SliceToolMode) -> Self {
        Self {
            seed_path: seed_path.into(),
            tool_mode,
            is_hook_surface: false,
            active_lens: SliceLens::Auto,
            token_budget: None,
            cos_min_bp: DEFAULT_COS_MIN_BP,
            suppressed_vein_ids: HashSet::new(),
            absorb_vein_and_synapse: false,
            law_only_penetration: false,
            apply_silence_gate: true,
            hist_stale_head: false,
        }
    }

    pub fn effective_budget(&self) -> usize {
        self.token_budget.unwrap_or(match self.tool_mode {
            SliceToolMode::Read => BUDGET_HOOK_READ_TOK,
            SliceToolMode::Edit => BUDGET_HOOK_EDIT_TOK,
            SliceToolMode::Auto => {
                if self.is_hook_surface {
                    BUDGET_HOOK_EDIT_TOK
                } else {
                    BUDGET_MCP_HANDOFF_TOK
                }
            }
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SliceLawEntry {
    pub guardrail_id: String,
    pub path: String,
    pub is_direct_anchor: bool,
    pub is_human_locked: bool,
    pub rendered: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SliceVeinEntry {
    pub vein_id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub perspective: Option<VeinPerspective>,
    pub rendered: String,
    pub triplet: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SlicePainEntry {
    pub path: String,
    pub fix_90d: u8,
    pub revert_90d: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bridge_path: Option<String>,
    pub rendered: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SliceSynapseEntry {
    pub path: String,
    /// Tier `0=T0(Resonance)`, `1=T1(Co-change)`, `2=T2(2-hop Lock/Pain)`, `3=T3(Import/Aux)`.
    pub tier: u8,
    pub kind_mask: u8,
    pub co_cnt: u16,
    pub cos_bp: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bridge_path: Option<String>,
    pub rendered: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SliceSilenceGate {
    pub silent: bool,
    pub direct_anchor_law_count: usize,
    pub vein_count: usize,
    pub cross_dir_synapse_count: usize,
    pub focused_pain_count: usize,
}

fn is_false(v: &bool) -> bool {
    !*v
}

/// Single-source-of-truth intermediate representation consumed by Hook, CLI, MCP, and future AI X-Ray.
/// Guarantees byte-identical `slice_hash` & `telegram_preview` across every surface.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NeuralSliceIR {
    pub seed_path: String,
    pub tool_mode: SliceToolMode,
    pub active_lens: SliceLens,
    pub coverage: SliceCoverage,
    pub token_budget: usize,
    pub estimated_tokens: usize,
    pub slice_hash: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub stale_head: bool,
    pub silence_gate: SliceSilenceGate,
    pub laws: Vec<SliceLawEntry>,
    pub veins: Vec<SliceVeinEntry>,
    pub pains: Vec<SlicePainEntry>,
    pub synapses: Vec<SliceSynapseEntry>,
    pub telegram_preview: String,
}

// ── Internal merged graph view ───────────────────────────────────────────────────────

struct MergedNode<'a> {
    rel_path: &'a str,
    node_kind: u8,
    effective_degree: usize,
    pain_fix_90d: u8,
    pain_revert_90d: u8,
    last_fix_title: Option<&'a str>,
}

#[derive(Debug, Clone, Copy, Default)]
struct MergedEdge {
    kind_mask: u8,
    co_cnt: u16,
    cos_bp: u16,
}

struct MergedGraph<'a> {
    nodes: HashMap<&'a str, MergedNode<'a>>,
    wt_index: HashMap<&'a str, usize>,
    hist_index: HashMap<&'a str, usize>,
    wt: Option<&'a NeuralWtCache>,
    hist: Option<&'a NeuralHistCache>,
}

impl<'a> MergedGraph<'a> {
    fn build(wt: Option<&'a NeuralWtCache>, hist: Option<&'a NeuralHistCache>) -> Self {
        let mut nodes: HashMap<&'a str, MergedNode<'a>> = HashMap::new();
        let mut wt_index: HashMap<&'a str, usize> = HashMap::new();
        let mut hist_index: HashMap<&'a str, usize> = HashMap::new();

        if let Some(w) = wt {
            for (idx, n) in w.nodes.iter().enumerate() {
                wt_index.insert(n.path_key.as_str(), idx);
                nodes.insert(
                    n.path_key.as_str(),
                    MergedNode {
                        rel_path: n.rel_path(),
                        node_kind: n.node_kind,
                        effective_degree: n.degree as usize,
                        pain_fix_90d: n.pain_fix_90d,
                        pain_revert_90d: n.pain_revert_90d,
                        last_fix_title: n.last_fix_title.as_deref(),
                    },
                );
            }
        }
        if let Some(h) = hist {
            for (idx, n) in h.nodes.iter().enumerate() {
                hist_index.insert(n.path_key.as_str(), idx);
                nodes
                    .entry(n.path_key.as_str())
                    .and_modify(|existing| {
                        existing.effective_degree =
                            existing.effective_degree.max(n.degree as usize);
                        existing.pain_fix_90d = existing.pain_fix_90d.max(n.pain_fix_90d);
                        existing.pain_revert_90d = existing.pain_revert_90d.max(n.pain_revert_90d);
                        if existing.last_fix_title.is_none() {
                            existing.last_fix_title = n.last_fix_title.as_deref();
                        }
                    })
                    .or_insert_with(|| MergedNode {
                        rel_path: n.rel_path(),
                        node_kind: n.node_kind,
                        effective_degree: n.degree as usize,
                        pain_fix_90d: n.pain_fix_90d,
                        pain_revert_90d: n.pain_revert_90d,
                        last_fix_title: n.last_fix_title.as_deref(),
                    });
            }
        }

        Self {
            nodes,
            wt_index,
            hist_index,
            wt,
            hist,
        }
    }

    fn node(&self, key: &str) -> Option<&MergedNode<'a>> {
        self.nodes.get(key)
    }

    fn effective_degree(&self, key: &str) -> usize {
        let base_max = self.nodes.get(key).map(|n| n.effective_degree).unwrap_or(0);
        if base_max > MAX_NODE_DEGREE {
            return base_max;
        }
        // When a node exists in both `wt` and `hist`, compute the deduplicated union degree so a
        // hub split across static + co-change edges (e.g. 15 + 15 = 30) cannot evade `<= 20`.
        if let (Some(w), Some(&wi), Some(h), Some(&hi)) = (
            self.wt,
            self.wt_index.get(key),
            self.hist,
            self.hist_index.get(key),
        ) {
            let mut union: HashSet<&str> = HashSet::new();
            if let Some(we) = w.adj.get(wi) {
                for e in we {
                    if let Some(tn) = w.nodes.get(e.target as usize) {
                        union.insert(tn.path_key.as_str());
                    }
                }
            }
            if let Some(he) = h.adj.get(hi) {
                for e in he {
                    if let Some(tn) = h.nodes.get(e.target as usize) {
                        union.insert(tn.path_key.as_str());
                    }
                }
            }
            return base_max.max(union.len());
        }
        base_max
    }

    fn is_focused_pain_node(&self, key: &str) -> bool {
        self.nodes.get(key).is_some_and(|n| {
            n.node_kind == NODE_KIND_PROD
                && ((n.pain_fix_90d as u32) >= PAIN_MIN_FIX_90D
                    || (n.pain_revert_90d as u32) >= PAIN_MIN_REVERT_90D)
        })
    }

    /// Merge all 1-hop edges from `wt` and `hist` for `source_key`, filtering co-change edges
    /// dynamically by `cos_min_bp` without rebuilding the offline cache.
    fn merged_neighbors(
        &self,
        source_key: &str,
        cos_min_bp: u16,
    ) -> BTreeMap<&'a str, MergedEdge> {
        let mut out: BTreeMap<&'a str, MergedEdge> = BTreeMap::new();
        if let (Some(w), Some(&idx)) = (self.wt, self.wt_index.get(source_key)) {
            if let Some(edges) = w.adj.get(idx) {
                for e in edges {
                    if let Some(target_node) = w.nodes.get(e.target as usize) {
                        let entry = out.entry(target_node.path_key.as_str()).or_default();
                        entry.kind_mask |= e.kind_mask;
                    }
                }
            }
        }
        if let (Some(h), Some(&idx)) = (self.hist, self.hist_index.get(source_key)) {
            if let Some(edges) = h.adj.get(idx) {
                for e in edges {
                    if e.kind_mask & EDGE_CO_CHANGE != 0 && e.cos_bp < cos_min_bp {
                        continue;
                    }
                    if let Some(target_node) = h.nodes.get(e.target as usize) {
                        let entry = out.entry(target_node.path_key.as_str()).or_default();
                        entry.kind_mask |= e.kind_mask;
                        if e.co_cnt > entry.co_cnt {
                            entry.co_cnt = e.co_cnt;
                        }
                        if e.cos_bp > entry.cos_bp {
                            entry.cos_bp = e.cos_bp;
                        }
                    }
                }
            }
        }
        out
    }
}

/// Truncate UTF-8 string cleanly within `max_bytes`, appending `…` if cut.
fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    const ELLIPSIS: &str = "…";
    let cap = max_bytes.saturating_sub(ELLIPSIS.len());
    let mut end = cap.min(s.len());
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{}", s[..end].trim_end(), ELLIPSIS)
}

fn short_path_label(rel_path: &str) -> String {
    let norm = normalize_rel(rel_path);
    let parts: Vec<&str> = norm.split('/').filter(|s| !s.is_empty()).collect();
    if parts.len() <= 2 {
        norm
    } else {
        format!("{}/{}", parts[parts.len() - 2], parts[parts.len() - 1])
    }
}

fn scope_depth(scope: &str) -> usize {
    normalize_rel(scope)
        .split('/')
        .filter(|s| !s.is_empty())
        .count()
}

/// Attention-Native Q-K literal code token formatter for `[LAW|MUST]` (`<= 140 bytes`).
/// Prioritizes exact L2 `forbidden_patterns` literals and ALWAYS reserves room for the trailing
/// `-> path#symbol` replacement anchor so long regexes never clip the anchor.
fn format_law_entry(g: &ArchGuardrail) -> String {
    let anchor_short = short_path_label(&g.path);
    let anchor_ref = if !g.symbols.is_empty() {
        format!("{}#{}", anchor_short, g.symbols[0])
    } else {
        anchor_short
    };
    let prefix = format!("{}: ⛔ ", g.id);
    let suffix = format!(" -> {}", anchor_ref);

    let clean_anti = g
        .anti_pattern
        .trim()
        .trim_start_matches('⛔')
        .trim_start_matches([':', '：', ' ']);

    let mid_raw = if !g.forbidden_patterns.is_empty() {
        let tokens: Vec<String> = g
            .forbidden_patterns
            .iter()
            .take(2)
            .map(|p| p.trim().strip_prefix("re:").unwrap_or(p.trim()).to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if !tokens.is_empty() {
            tokens.join(" | ")
        } else {
            clean_anti.to_string()
        }
    } else {
        clean_anti.to_string()
    };

    let fixed_len = prefix.len() + suffix.len();
    if fixed_len + 8 < MAX_LAW_LINE_BYTES {
        let mid_budget = MAX_LAW_LINE_BYTES - fixed_len;
        let mid = truncate_utf8_bytes(&mid_raw, mid_budget);
        format!("{}{}{}", prefix, mid, suffix)
    } else {
        truncate_utf8_bytes(&format!("{}{}{}", prefix, mid_raw, suffix), MAX_LAW_LINE_BYTES)
    }
}

fn flatten_vein_nodes(vein: &CausalVein) -> Vec<&CausalVeinNode> {
    fn walk<'a>(node: &'a CausalVeinNode, out: &mut Vec<&'a CausalVeinNode>) {
        out.push(node);
        for child in &node.branches {
            walk(child, out);
        }
    }
    let mut nodes = Vec::new();
    for root in &vein.spine {
        walk(root, &mut nodes);
    }
    nodes
}

fn format_vein_node_token(node: &CausalVeinNode, highlight: bool) -> String {
    let base = short_path_label(&node.path);
    let with_sym = match node.symbol.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(sym) => format!("{}#{}", base, sym),
        None => base,
    };
    if highlight {
        format!("*{}*", with_sym)
    } else {
        with_sym
    }
}

fn vein_node_matches_seed(node_path: &str, seed_norm: &str, seed_key: &str) -> bool {
    let nk = neural_path_key(node_path);
    if nk.is_empty() || seed_key.is_empty() {
        return false;
    }
    nk == seed_key || rel_is_within(seed_norm, node_path) || rel_is_within(node_path, seed_norm)
}

fn build_vein_entry(
    vein: &CausalVein,
    seed_norm: &str,
    seed_key: &str,
    include_rationale: bool,
) -> Option<SliceVeinEntry> {
    let flat = flatten_vein_nodes(vein);
    let window = if let Some(hit_idx) = flat
        .iter()
        .position(|n| vein_node_matches_seed(&n.path, seed_norm, seed_key))
    {
        let prev = hit_idx.checked_sub(1).and_then(|i| flat.get(i).copied());
        let curr = flat[hit_idx];
        let next = flat.get(hit_idx + 1).copied();

        let mut chain = Vec::with_capacity(3);
        if let Some(p) = prev {
            chain.push(format_vein_node_token(p, false));
        }
        chain.push(format_vein_node_token(curr, true));
        if let Some(n) = next {
            chain.push(format_vein_node_token(n, false));
        }
        chain.join(" -> ")
    } else {
        let cl = vein.cross_links.iter().find(|cl| {
            vein_node_matches_seed(&cl.from_path, seed_norm, seed_key)
                || vein_node_matches_seed(&cl.to_path, seed_norm, seed_key)
        })?;
        let from_hit = vein_node_matches_seed(&cl.from_path, seed_norm, seed_key);
        let from_tok = if from_hit {
            format!("*{}*", short_path_label(&cl.from_path))
        } else {
            short_path_label(&cl.from_path)
        };
        let to_tok = if !from_hit {
            format!("*{}*", short_path_label(&cl.to_path))
        } else {
            short_path_label(&cl.to_path)
        };
        format!("{} -> {}", from_tok, to_tok)
    };

    let persp_tag = vein
        .perspective
        .map(|p| format!("[{}] ", p.as_str()))
        .unwrap_or_default();

    let rationale_snip = vein.rationale.trim();
    let triplet_raw = format!("{}{}: {}", persp_tag, vein.id, window);
    let full_raw = if include_rationale && !rationale_snip.is_empty() {
        format!(
            "{} ({})",
            triplet_raw,
            truncate_utf8_bytes(rationale_snip, 110)
        )
    } else {
        triplet_raw.clone()
    };

    Some(SliceVeinEntry {
        vein_id: vein.id.clone(),
        title: vein.title.clone(),
        perspective: vein.perspective,
        rendered: truncate_utf8_bytes(&full_raw, MAX_VEIN_SLICE_BYTES),
        triplet: truncate_utf8_bytes(&triplet_raw, MAX_VEIN_TRIPLET_BYTES),
    })
}

fn format_pain_tag(fix_90d: u8, revert_90d: u8) -> String {
    if fix_90d > 0 && revert_90d > 0 {
        format!("!fix{}/rev{}(90d)", fix_90d, revert_90d)
    } else if revert_90d > 0 {
        format!("!rev{}(90d)", revert_90d)
    } else {
        format!("!fix{}(90d)", fix_90d)
    }
}

fn format_synapse_entry(
    rel_path: &str,
    tier: u8,
    kind_mask: u8,
    co_cnt: u16,
    bridge_rel: Option<&str>,
    bridge_tag: Option<&str>,
) -> String {
    let short = short_path_label(rel_path);
    if tier == 2 {
        let tag = bridge_tag.unwrap_or("LOCK");
        let bridge_short = bridge_rel.map(short_path_label).unwrap_or_default();
        return format!("{}[{}<-{}]", short, tag, bridge_short);
    }
    if tier == 3 && (kind_mask & (EDGE_IMPORT_IN | EDGE_IMPORT_OUT | EDGE_CO_CHANGE)) == 0 {
        if kind_mask & EDGE_TEST_PAIR != 0 {
            return format!("T:{}", short);
        }
        if kind_mask & EDGE_DOC_PAIR != 0 {
            return format!("D:{}", short);
        }
    }
    let mut tags: Vec<String> = Vec::new();
    if kind_mask & EDGE_IMPORT_IN != 0 {
        tags.push("in".to_string());
    } else if kind_mask & EDGE_IMPORT_OUT != 0 {
        tags.push("out".to_string());
    }
    if kind_mask & EDGE_CO_CHANGE != 0 && co_cnt > 0 {
        tags.push(format!("co:{}", co_cnt));
    }
    if kind_mask & EDGE_TEST_PAIR != 0 && tags.is_empty() {
        return format!("T:{}", short);
    }
    if kind_mask & EDGE_DOC_PAIR != 0 && tags.is_empty() {
        return format!("D:{}", short);
    }
    if tags.is_empty() {
        short
    } else {
        format!("{}[{}]", short, tags.join("+"))
    }
}

fn render_recency_last_body(
    synapses: &[SliceSynapseEntry],
    veins: &[SliceVeinEntry],
    fold_veins_to_triplet: bool,
    pains: &[SlicePainEntry],
    laws: &[SliceLawEntry],
) -> String {
    let mut lines: Vec<String> = Vec::new();
    if !synapses.is_empty() {
        let joined = synapses
            .iter()
            .map(|s| s.rendered.as_str())
            .collect::<Vec<_>>()
            .join(" | ");
        lines.push(format!("[SYNAPSE|SOFT verify-before-edit] {}", joined));
    }
    if !veins.is_empty() {
        let joined = veins
            .iter()
            .map(|v| {
                if fold_veins_to_triplet {
                    v.triplet.as_str()
                } else {
                    v.rendered.as_str()
                }
            })
            .collect::<Vec<_>>()
            .join(" ; ");
        lines.push(format!("[VEIN|INTENT] {}", joined));
    }
    if !pains.is_empty() {
        let joined = pains
            .iter()
            .map(|p| p.rendered.as_str())
            .collect::<Vec<_>>()
            .join(" | ");
        lines.push(format!("[PAIN|WARN] {}", joined));
    }
    for law in laws {
        lines.push(format!("[LAW|MUST] {}", law.rendered));
    }
    lines.join("\n")
}

/// Pure single-source-of-truth projection function: merges live `.ambervein/` truth with
/// optional offline `hist` + `wt` caches into a deterministic `NeuralSliceIR` + `@AV-SLICE v1`.
pub fn project_neural_slice(
    truth: &NeuralTruthView<'_>,
    wt: Option<&NeuralWtCache>,
    hist: Option<&NeuralHistCache>,
    opts: &NeuralSliceOptions,
) -> NeuralSliceIR {
    let seed_norm = normalize_rel(&opts.seed_path);
    let seed_key = neural_path_key(&seed_norm);
    let budget = opts.effective_budget();

    let graph = MergedGraph::build(wt, hist);
    let one_hop = graph.merged_neighbors(&seed_key, opts.cos_min_bp);

    let mut link_doc_targets: Vec<(String, String)> = Vec::new();
    for link in truth.node_links {
        if link.kind == Some(LinkKind::Converge) {
            continue;
        }
        let fk = neural_path_key(&link.from_path);
        let tk = neural_path_key(&link.to_path);
        let other = if fk == seed_key && !tk.is_empty() && tk != seed_key {
            Some((tk, normalize_rel(&link.to_path)))
        } else if tk == seed_key && !fk.is_empty() && fk != seed_key {
            Some((fk, normalize_rel(&link.from_path)))
        } else {
            None
        };
        if let Some((ok, orel)) = other {
            if orel.to_ascii_lowercase().ends_with(".md")
                || orel.to_ascii_lowercase().ends_with(".mdx")
            {
                link_doc_targets.push((ok, orel));
            }
        }
    }

    let active_guardrails: Vec<&ArchGuardrail> = truth.guardrails.iter().collect();
    let guardrail_anchor_keys: HashSet<String> = active_guardrails
        .iter()
        .map(|g| neural_path_key(&g.path))
        .collect();

    let one_hop_keys: HashSet<&str> = one_hop.keys().copied().collect();

    // 1. Slot 1 `[VEIN|INTENT]`
    let include_vein_rationale = opts.tool_mode == SliceToolMode::Auto && !opts.is_hook_surface;
    let mut veins: Vec<SliceVeinEntry> = Vec::new();
    let mut has_any_vein_coverage = false;
    for vein in truth.causal_veins {
        if let Some(entry) =
            build_vein_entry(vein, &seed_norm, &seed_key, include_vein_rationale)
        {
            has_any_vein_coverage = true;
            if !opts.absorb_vein_and_synapse
                && !opts.law_only_penetration
                && !opts.suppressed_vein_ids.contains(&vein.id)
            {
                veins.push(entry);
            }
        }
    }
    let explicit_vein_perspective = match opts.active_lens {
        SliceLens::Flow => Some(VeinPerspective::Flow),
        SliceLens::Data => Some(VeinPerspective::Data),
        SliceLens::Deps => Some(VeinPerspective::Deps),
        SliceLens::Auto | SliceLens::Risk => None,
    };
    if let Some(target_persp) = explicit_vein_perspective {
        veins.sort_by(|a, b| {
            let ma = u8::from(a.perspective != Some(target_persp));
            let mb = u8::from(b.perspective != Some(target_persp));
            ma.cmp(&mb).then_with(|| a.vein_id.cmp(&b.vein_id))
        });
    } else {
        veins.sort_by(|a, b| a.vein_id.cmp(&b.vein_id));
    }
    veins.truncate(3);

    let resolved_lens = if opts.active_lens != SliceLens::Auto {
        opts.active_lens
    } else if veins.iter().any(|v| v.perspective == Some(VeinPerspective::Data)) {
        SliceLens::Data
    } else if veins.iter().any(|v| v.perspective == Some(VeinPerspective::Deps)) {
        SliceLens::Deps
    } else if graph.is_focused_pain_node(&seed_key) {
        SliceLens::Risk
    } else if veins.iter().any(|v| v.perspective == Some(VeinPerspective::Flow)) {
        SliceLens::Flow
    } else {
        SliceLens::Auto
    };

    // 2. Slot 0 `[LAW|MUST]`
    // Separate live truth coverage (`has_direct_anchor_truth`) from emitted `direct_anchor_law_count`
    // so Read mode (where Slot 0 == 0) never breaks the silence gate or produces contradictory IR.
    let mut has_direct_anchor_truth = false;
    let mut direct_anchor_law_count = 0usize;
    let mut laws: Vec<SliceLawEntry> = Vec::new();
    let hook_scoped_law_mode = opts.tool_mode == SliceToolMode::Edit || opts.is_hook_surface;
    for g in &active_guardrails {
        let gk = neural_path_key(&g.path);
        let is_direct = !seed_key.is_empty()
            && (gk == seed_key
                || rust_facade_owns_submodule(&g.path, &seed_norm)
                || (scope_depth(&g.path) >= HOOK_MIN_SCOPE_DEPTH
                    && rel_is_within(&seed_norm, &g.path)));
        if is_direct {
            has_direct_anchor_truth = true;
        }
        if opts.tool_mode == SliceToolMode::Read {
            continue;
        }
        if is_direct {
            direct_anchor_law_count += 1;
        }
        if opts.law_only_penetration && !is_direct {
            continue;
        }

        // Neighbor guardrail pull-in respects `degree <= MAX_NODE_DEGREE` (direct anchor is NEVER broken)
        let is_neighbor =
            one_hop_keys.contains(gk.as_str()) && graph.effective_degree(&gk) <= MAX_NODE_DEGREE;
        let include = if hook_scoped_law_mode {
            let deep_scope_match = g.scope.as_deref().is_some_and(|sc| {
                scope_depth(sc) >= HOOK_MIN_SCOPE_DEPTH
                    && guardrail_matches_scope(g, Some(&seed_norm))
            });
            is_direct || is_neighbor || deep_scope_match
        } else {
            is_direct || is_neighbor || guardrail_matches_scope(g, Some(&seed_norm))
        };

        if include {
            laws.push(SliceLawEntry {
                guardrail_id: g.id.clone(),
                path: g.path.clone(),
                is_direct_anchor: is_direct,
                is_human_locked: g.origin == GuardrailOrigin::HumanLocked,
                rendered: format_law_entry(g),
            });
        }
    }
    laws.sort_by(|a, b| {
        b.is_direct_anchor
            .cmp(&a.is_direct_anchor)
            .then_with(|| b.is_human_locked.cmp(&a.is_human_locked))
            .then_with(|| a.guardrail_id.cmp(&b.guardrail_id))
    });
    if opts.law_only_penetration {
        laws.truncate(1);
    } else if hook_scoped_law_mode {
        laws.truncate(3);
    }

    let coverage = if has_direct_anchor_truth {
        SliceCoverage::Guarded
    } else if has_any_vein_coverage {
        SliceCoverage::InVein
    } else {
        SliceCoverage::Uncovered
    };

    // 3. Slot 2 `[PAIN|WARN]`
    let mut pains: Vec<SlicePainEntry> = Vec::new();
    let mut focused_pain_count = 0usize;
    let mut pain_keys_emitted: HashSet<String> = HashSet::new();
    if !opts.law_only_penetration {
        if let Some(seed_node) = graph.node(&seed_key) {
            if graph.is_focused_pain_node(&seed_key) {
                focused_pain_count += 1;
                pain_keys_emitted.insert(seed_key.clone());
                let tag = format_pain_tag(seed_node.pain_fix_90d, seed_node.pain_revert_90d);
                let rendered = match seed_node.last_fix_title {
                    Some(t) if !t.is_empty() => format!("{} ({})", tag, t),
                    _ => tag,
                };
                pains.push(SlicePainEntry {
                    path: seed_node.rel_path.to_string(),
                    fix_90d: seed_node.pain_fix_90d,
                    revert_90d: seed_node.pain_revert_90d,
                    bridge_path: None,
                    rendered,
                });
            }
        }

        let mut neighbor_pain_cands: Vec<(u8, u8, u8, String, Option<String>)> = Vec::new();
        for (&nkey, nedge) in &one_hop {
            if graph.effective_degree(nkey) > MAX_NODE_DEGREE {
                continue;
            }
            if graph.is_focused_pain_node(nkey) {
                if let Some(nn) = graph.node(nkey) {
                    neighbor_pain_cands.push((
                        1,
                        nn.pain_revert_90d,
                        nn.pain_fix_90d,
                        nn.rel_path.to_string(),
                        None,
                    ));
                }
            }
            // Only bridge 2-hop pain across structural/co-change edges via non-test, non-doc bridges
            if (nedge.kind_mask & (EDGE_IMPORT_IN | EDGE_IMPORT_OUT | EDGE_CO_CHANGE)) == 0 {
                continue;
            }
            if let Some(bridge_node) = graph.node(nkey) {
                if bridge_node.node_kind != NODE_KIND_TEST
                    && bridge_node.node_kind != NODE_KIND_DOC
                    && graph.effective_degree(nkey) <= MAX_NODE_DEGREE
                {
                    let two_hop = graph.merged_neighbors(nkey, opts.cos_min_bp);
                    for (tkey, _) in two_hop {
                        if tkey == seed_key || one_hop.contains_key(tkey) {
                            continue;
                        }
                        if graph.effective_degree(tkey) > MAX_NODE_DEGREE {
                            continue;
                        }
                        if graph.is_focused_pain_node(tkey) {
                            if let Some(tn) = graph.node(tkey) {
                                neighbor_pain_cands.push((
                                    2,
                                    tn.pain_revert_90d,
                                    tn.pain_fix_90d,
                                    tn.rel_path.to_string(),
                                    Some(bridge_node.rel_path.to_string()),
                                ));
                            }
                        }
                    }
                }
            }
        }
        neighbor_pain_cands.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| b.1.cmp(&a.1))
                .then_with(|| b.2.cmp(&a.2))
                .then_with(|| a.3.cmp(&b.3))
        });
        neighbor_pain_cands.dedup_by(|a, b| neural_path_key(&a.3) == neural_path_key(&b.3));

        if let Some((hop, rev, fix, npath, bridge)) = neighbor_pain_cands.into_iter().next() {
            if hop == 1 {
                focused_pain_count += 1;
            }
            pain_keys_emitted.insert(neural_path_key(&npath));
            let tag = format_pain_tag(fix, rev);
            let rendered = match bridge.as_deref() {
                Some(b) => format!(
                    "2h! {}[{}<-{}]",
                    short_path_label(&npath),
                    tag,
                    short_path_label(b)
                ),
                None => format!("{}[{}]", short_path_label(&npath), tag),
            };
            pains.push(SlicePainEntry {
                path: npath,
                fix_90d: fix,
                revert_90d: rev,
                bridge_path: bridge,
                rendered,
            });
        }
        pains.truncate(2);
    }

    // 4. Slot 3 `[SYNAPSE|SOFT]`
    let mut synapses: Vec<SliceSynapseEntry> = Vec::new();
    let mut cross_dir_synapse_count = 0usize;

    if !opts.absorb_vein_and_synapse && !opts.law_only_penetration {
        for (&nkey, edge) in &one_hop {
            if graph.effective_degree(nkey) > MAX_NODE_DEGREE {
                continue;
            }
            let Some(nnode) = graph.node(nkey) else {
                continue;
            };
            let has_import = (edge.kind_mask & (EDGE_IMPORT_IN | EDGE_IMPORT_OUT)) != 0;
            let has_co = (edge.kind_mask & EDGE_CO_CHANGE) != 0 && edge.cos_bp >= opts.cos_min_bp;
            let tier = if has_import && has_co {
                0
            } else if has_co {
                1
            } else {
                3
            };
            let is_cross_bound = (edge.kind_mask & EDGE_CROSS_BOUNDARY) != 0;
            let is_diff_dir = is_different_parent_dir(&seed_key, nkey);
            // Resonance/co-change breaks silence across directories; pure static `IMPORT_IN` (no co-change)
            // only breaks silence across top-level/language boundaries (`EDGE_CROSS_BOUNDARY`) so leaf
            // sub-component helpers (e.g. `components/kanban/kanbanSearch.ts`) remain 0-tok silent.
            if (tier <= 1 && (is_cross_bound || is_diff_dir))
                || (tier == 3 && (edge.kind_mask & EDGE_IMPORT_IN) != 0 && is_cross_bound)
            {
                cross_dir_synapse_count += 1;
            }
            let rendered = format_synapse_entry(
                nnode.rel_path,
                tier,
                edge.kind_mask,
                edge.co_cnt,
                None,
                None,
            );
            synapses.push(SliceSynapseEntry {
                path: nnode.rel_path.to_string(),
                tier,
                kind_mask: edge.kind_mask,
                co_cnt: edge.co_cnt,
                cos_bp: edge.cos_bp,
                bridge_path: None,
                rendered,
            });
        }

        for (dk, drel) in link_doc_targets {
            if one_hop.contains_key(dk.as_str()) {
                continue;
            }
            let mut mask = EDGE_DOC_PAIR;
            if is_cross_boundary(&seed_key, &dk) {
                mask |= EDGE_CROSS_BOUNDARY;
            }
            let rendered = format_synapse_entry(&drel, 3, mask, 0, None, None);
            synapses.push(SliceSynapseEntry {
                path: drel,
                tier: 3,
                kind_mask: mask,
                co_cnt: 0,
                cos_bp: 0,
                bridge_path: None,
                rendered,
            });
        }

        let mut t2_seen: HashSet<&str> = HashSet::new();
        for (&bkey, bedge) in &one_hop {
            let Some(bnode) = graph.node(bkey) else {
                continue;
            };
            if bnode.node_kind == NODE_KIND_TEST
                || bnode.node_kind == NODE_KIND_DOC
                || graph.effective_degree(bkey) > MAX_NODE_DEGREE
            {
                continue;
            }
            if (bedge.kind_mask & (EDGE_IMPORT_IN | EDGE_IMPORT_OUT | EDGE_CO_CHANGE)) == 0 {
                continue;
            }
            let two_hop = graph.merged_neighbors(bkey, opts.cos_min_bp);
            for (tkey, tedge) in two_hop {
                if tkey == seed_key || one_hop.contains_key(tkey) || !t2_seen.insert(tkey) {
                    continue;
                }
                if graph.effective_degree(tkey) > MAX_NODE_DEGREE {
                    continue;
                }
                let is_locked_target = guardrail_anchor_keys.contains(tkey);
                let is_pain_target = graph.is_focused_pain_node(tkey);
                if !is_locked_target && !is_pain_target {
                    continue;
                }
                // Avoid duplicating a 2-hop pain target already emitted in Slot 2 `[PAIN|WARN]`
                if !is_locked_target && pain_keys_emitted.contains(tkey) {
                    continue;
                }
                let Some(tnode) = graph.node(tkey) else {
                    continue;
                };
                if tnode.node_kind == NODE_KIND_DOC {
                    continue;
                }
                if (tedge.kind_mask & EDGE_CROSS_BOUNDARY) != 0
                    || is_different_parent_dir(&seed_key, tkey)
                {
                    cross_dir_synapse_count += 1;
                }
                let bridge_tag = if is_locked_target {
                    "LOCK".to_string()
                } else {
                    format_pain_tag(tnode.pain_fix_90d, tnode.pain_revert_90d)
                };
                let rendered = format_synapse_entry(
                    tnode.rel_path,
                    2,
                    tedge.kind_mask,
                    tedge.co_cnt,
                    Some(bnode.rel_path),
                    Some(&bridge_tag),
                );
                synapses.push(SliceSynapseEntry {
                    path: tnode.rel_path.to_string(),
                    tier: 2,
                    kind_mask: tedge.kind_mask,
                    co_cnt: tedge.co_cnt,
                    cos_bp: tedge.cos_bp,
                    bridge_path: Some(bnode.rel_path.to_string()),
                    rendered,
                });
            }
        }

        if opts.active_lens == SliceLens::Auto || opts.active_lens == SliceLens::Flow {
            // `Auto` preserves exact CLI/MCP default tier-first ranking (`slice_hash` zero-regression);
            // explicit `Flow` keeps the same tier-first flow priority with `resolved_lens == Flow`.
            synapses.sort_by(|a, b| {
                a.tier
                    .cmp(&b.tier)
                    .then_with(|| {
                        let lens_boost = |e: &SliceSynapseEntry| -> u8 {
                            match resolved_lens {
                                SliceLens::Data => {
                                    if (e.kind_mask & (EDGE_CROSS_BOUNDARY | EDGE_DOC_PAIR)) != 0 {
                                        0
                                    } else {
                                        1
                                    }
                                }
                                SliceLens::Deps => {
                                    if (e.kind_mask & EDGE_IMPORT_IN) != 0 {
                                        0
                                    } else {
                                        1
                                    }
                                }
                                SliceLens::Risk => {
                                    if (e.kind_mask & EDGE_TEST_PAIR) != 0 {
                                        0
                                    } else {
                                        1
                                    }
                                }
                                SliceLens::Flow | SliceLens::Auto => {
                                    if (e.kind_mask & EDGE_IMPORT_IN) != 0 {
                                        0
                                    } else if (e.kind_mask & EDGE_CROSS_BOUNDARY) != 0 {
                                        1
                                    } else {
                                        2
                                    }
                                }
                            }
                        };
                        lens_boost(a).cmp(&lens_boost(b))
                    })
                    .then_with(|| b.co_cnt.cmp(&a.co_cnt))
                    .then_with(|| b.cos_bp.cmp(&a.cos_bp))
                    .then_with(|| a.path.cmp(&b.path))
            });
        } else {
            // Explicit interactive lens film (`Data | Deps | Risk`): surface 1-hop lens-matched signals
            // ahead of general tier order while preventing 2-hop (`tier == 2`) second-hop masks from
            // outranking direct 1-hop callers/contracts. Uses `sort_by_cached_key` for O(N) key work.
            synapses.sort_by_cached_key(|e| {
                let rank: u8 = match opts.active_lens {
                    SliceLens::Data => {
                        let is_direct_data_edge = e.tier != 2
                            && ((e.kind_mask & EDGE_DOC_PAIR) != 0
                                || ((e.kind_mask & EDGE_CROSS_BOUNDARY) != 0
                                    && (e.kind_mask & EDGE_TEST_PAIR) == 0));
                        if is_direct_data_edge { 0 } else { 1 }
                    }
                    SliceLens::Deps => {
                        if e.tier != 2 && (e.kind_mask & EDGE_IMPORT_IN) != 0 {
                            0
                        } else if e.tier != 2 && (e.kind_mask & EDGE_IMPORT_OUT) != 0 {
                            1
                        } else {
                            2
                        }
                    }
                    SliceLens::Risk => {
                        let key = neural_path_key(&e.path);
                        let is_guardrail_neighbor = guardrail_anchor_keys.contains(&key)
                            || active_guardrails
                                .iter()
                                .any(|g| rust_facade_owns_submodule(&g.path, &e.path));
                        if e.tier != 2
                            && (is_guardrail_neighbor || graph.is_focused_pain_node(&key))
                        {
                            0
                        } else if e.tier == 2 {
                            1
                        } else if (e.kind_mask & EDGE_TEST_PAIR) != 0 {
                            2
                        } else {
                            3
                        }
                    }
                    SliceLens::Auto | SliceLens::Flow => 0,
                };
                (
                    rank,
                    e.tier,
                    std::cmp::Reverse(e.co_cnt),
                    std::cmp::Reverse(e.cos_bp),
                    e.path.clone(),
                )
            });
        }
        synapses.truncate(8);
    }

    // 5. Silence gate
    let silent = if opts.law_only_penetration {
        laws.is_empty()
    } else {
        direct_anchor_law_count == 0
            && veins.is_empty()
            && cross_dir_synapse_count == 0
            && focused_pain_count == 0
    };

    let silence_gate = SliceSilenceGate {
        silent,
        direct_anchor_law_count,
        vein_count: veins.len(),
        cross_dir_synapse_count,
        focused_pain_count,
    };

    if (silent && opts.apply_silence_gate)
        || (laws.is_empty() && veins.is_empty() && pains.is_empty() && synapses.is_empty())
    {
        return NeuralSliceIR {
            seed_path: seed_norm,
            tool_mode: opts.tool_mode,
            active_lens: resolved_lens,
            coverage,
            token_budget: budget,
            estimated_tokens: 0,
            slice_hash: String::new(),
            stale_head: opts.hist_stale_head,
            silence_gate,
            laws: Vec::new(),
            veins: Vec::new(),
            pains: Vec::new(),
            synapses: Vec::new(),
            telegram_preview: String::new(),
        };
    }

    // 6. Reverse-order budget trimming (`Slot 3` -> `Slot 1` -> `Slot 2`; `Slot 0` NEVER cut)
    let header_overhead_tok =
        estimate_tokens_canonical(&format!("@AV-SLICE v1 seed={} hash=00000000\n", seed_norm));
    let mut fold_veins = false;

    let current_tokens = |syns: &[SliceSynapseEntry],
                          vs: &[SliceVeinEntry],
                          fold: bool,
                          ps: &[SlicePainEntry],
                          ls: &[SliceLawEntry]|
     -> usize {
        let body = render_recency_last_body(syns, vs, fold, ps, ls);
        if body.is_empty() {
            0
        } else {
            header_overhead_tok + estimate_tokens_canonical(&body)
        }
    };

    // 6. Strict reverse-order budget trimming:
    //    Slot 3 [SYNAPSE] pop -> Slot 1 [VEIN] fold to triplet -> Slot 2 [PAIN] pop
    //    -> (only if still over budget) Slot 1 [VEIN] pop -> Slot 0 [LAW|MUST] NEVER truncated.
    while !synapses.is_empty()
        && current_tokens(&synapses, &veins, fold_veins, &pains, &laws) > budget
    {
        synapses.pop();
    }
    if !veins.is_empty() && current_tokens(&synapses, &veins, fold_veins, &pains, &laws) > budget {
        fold_veins = true;
    }
    while !pains.is_empty()
        && current_tokens(&synapses, &veins, fold_veins, &pains, &laws) > budget
    {
        pains.pop();
    }
    while !veins.is_empty()
        && current_tokens(&synapses, &veins, fold_veins, &pains, &laws) > budget
    {
        veins.pop();
    }

    let body = render_recency_last_body(&synapses, &veins, fold_veins, &pains, &laws);
    if body.is_empty() {
        return NeuralSliceIR {
            seed_path: seed_norm,
            tool_mode: opts.tool_mode,
            active_lens: resolved_lens,
            coverage,
            token_budget: budget,
            estimated_tokens: 0,
            slice_hash: String::new(),
            stale_head: opts.hist_stale_head,
            silence_gate,
            laws,
            veins,
            pains,
            synapses,
            telegram_preview: String::new(),
        };
    }

    let hash_input = format!("seed={}\n{}", seed_norm, body);
    let slice_hash = stable_fingerprint_hex(&hash_input)[..8].to_string();
    let telegram_preview = format!(
        "@AV-SLICE v1 seed={} hash={}\n{}",
        seed_norm, slice_hash, body
    );
    let estimated_tokens = estimate_tokens_canonical(&telegram_preview);

    NeuralSliceIR {
        seed_path: seed_norm,
        tool_mode: opts.tool_mode,
        active_lens: resolved_lens,
        coverage,
        token_budget: budget,
        estimated_tokens,
        slice_hash,
        stale_head: opts.hist_stale_head,
        silence_gate,
        laws,
        veins,
        pains,
        synapses,
        telegram_preview,
    }
}
