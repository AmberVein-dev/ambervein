//! Offline AI Context Graph (Agent Context Graph) engine, OS-isolated cache layer,
//! pure `project_neural_slice -> NeuralSliceIR` projection, and Attention-Native `@AV-SLICE v1`
//! renderer (`v1.1.0` `PR-01~02`).
//!
//! Hard invariants:
//! - Pure Rust, zero external model/embedding/Tree-sitter dependencies, zero-float `u128` stats.
//! - Physical cache isolation: all derived caches live strictly under `runtime_cache_dir()`,
//!   never inside `<store_dir>`, `<repo>/data/`, or `.ambervein/`.
//! - `.ambervein/` truth (`ArchGuardrail`, `CausalVein`) is NEVER baked
//!   into derived caches; it is always overlaid live in memory by `project_neural_slice`.

pub mod cache;
pub mod index;
pub mod slice;

pub use cache::{
    append_seen_records, build_and_store_neural_caches, build_neural_seen_path,
    evaluate_pre_store_short_circuit, fast_resolve_root_for_hook, hist_cache_path,
    load_seen_state, load_slim_meta_from_ambervein_dir, mcp_seed_stamp_path,
    neural_cache_needs_rebuild, neural_rebuild_stamp_path, normalize_target_path_fast,
    read_hist_cache_for_root, read_hist_cache_with_swr_for_root, read_valid_mcp_seed_stamp,
    read_wt_cache_for_root, refresh_hook_fast_mirrors, resolve_slim_project_meta_for_hook,
    spawn_debounced_neural_rebuild_thread, try_acquire_neural_rebuild_slot, write_hist_cache,
    write_mcp_seed_stamp, write_wt_cache, HistCacheRead, McpSeedStamp, PreStoreDecision,
    SeenState, SlimProjectMeta, NEURAL_REBUILD_COOLDOWN_SECS, NEURAL_WATCHER_DEBOUNCE_SECS,
};
pub(crate) use index::{
    extract_all_exported_symbols_for_ext, extract_exported_symbols_from_lines,
};
pub use index::{
    build_git_history_index, build_repo_file_index, neural_path_key, source_extension,
};
pub use slice::{
    project_neural_slice, NeuralSliceIR, NeuralSliceOptions, NeuralTruthView, SliceLawEntry,
    SlicePainEntry, SliceSilenceGate, SliceSynapseEntry, SliceVeinEntry,
};

use serde::{Deserialize, Serialize};

// ── 1. Git behavioral mining constants (0-float u128 kernel) ─────────────────────────
pub const NEURAL_MAX_COMMITS: usize = 300;
pub const NEURAL_PAIN_WINDOW_DAYS: i64 = 90;
pub const COCHANGE_MIN_FILES: usize = 2;
pub const COCHANGE_MAX_FILES: usize = 12;
pub const PAIN_MAX_COMMIT_FILES: usize = 12;
pub const MIN_COCHANGE_COUNT: u32 = 3;
/// Exact integer equivalence for `cos(A, B) >= 0.40`: `10_000 * co^2 >= 1_600 * a * b`.
pub const COS_SQ_BP_SCALE: u128 = 10_000;
pub const MIN_COS_SQ_BP: u128 = 1_600;
pub const DEFAULT_COS_MIN_BP: u16 = 4_000;
/// Strict hub circuit-breaker for all auto-discovered edges (human edges are never broken).
pub const MAX_NODE_DEGREE: usize = 20;
pub const PAIN_MIN_FIX_90D: u32 = 3;
pub const PAIN_MIN_REVERT_90D: u32 = 1;

// ── 2. Dual-channel budgets, compact wire limits & sliding refractory constants ──────
pub const MCP_SEED_STAMP_TTL_SECS: u64 = 120;
pub const REFRACTORY_TTL_SECS: u64 = 900;
pub const REFRACTORY_DEFAULT_TTL_SECS: u64 = 300;
pub const REFRACTORY_DELTA_SEQ: u32 = 10;
pub const REFRACTORY_DEFAULT_DELTA_SEQ: u32 = 6;
pub const MAX_READ_SLICES_PER_SESSION: u8 = 6;
pub const HOOK_MIN_SCOPE_DEPTH: usize = 2;
pub const MAX_LAW_LINE_BYTES: usize = 140;
pub const MAX_VEIN_SLICE_BYTES: usize = 340;
pub const MAX_VEIN_TRIPLET_BYTES: usize = 180;
pub const BUDGET_HOOK_READ_TOK: usize = 220;
pub const BUDGET_HOOK_EDIT_TOK: usize = 250;
pub const BUDGET_MCP_HANDOFF_TOK: usize = 700;

// ── 3. RepoFileIndex independent single-queue BFS budgets ────────────────────────────
pub const INDEX_MAX_DEPTH: usize = 16;
pub const INDEX_MAX_RAW_ENTRIES: usize = 50_000;
pub const INDEX_MAX_SOURCE_FILES: usize = 1_500;
pub const INDEX_MAX_FILE_BYTES: u64 = 256 * 1024;
pub const HIST_CACHE_KEEP_RECENT: usize = 3;

// ── 4. Single-Store 6-Layer Multiplex Graph edge bitmask (`kind_mask: u8`) ──────────
pub const EDGE_IMPORT_OUT: u8 = 0x01;
pub const EDGE_IMPORT_IN: u8 = 0x02;
pub const EDGE_CO_CHANGE: u8 = 0x04;
pub const EDGE_TEST_PAIR: u8 = 0x08;
pub const EDGE_DOC_PAIR: u8 = 0x10;
pub const EDGE_CROSS_BOUNDARY: u8 = 0x20;

// ── 5. Node classification (`node_kind: u8`) ─────────────────────────────────────────
pub const NODE_KIND_PROD: u8 = 0;
pub const NODE_KIND_TEST: u8 = 1;
pub const NODE_KIND_DOC: u8 = 2;
pub const NODE_KIND_CONFIG: u8 = 3;

pub const NEURAL_CACHE_FORMAT_VERSION: u8 = 1;

fn is_zero_u8(v: &u8) -> bool {
    *v == 0
}
fn is_zero_u16(v: &u16) -> bool {
    *v == 0
}
fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SliceToolMode {
    Auto,
    Read,
    Edit,
}

impl SliceToolMode {
    pub fn parse_opt(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "read" => Self::Read,
            "edit" | "write" => Self::Edit,
            _ => Self::Auto,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SliceLens {
    Auto,
    Flow,
    Data,
    Deps,
    Risk,
}

impl SliceLens {
    pub fn parse_opt(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "flow" => Self::Flow,
            "data" => Self::Data,
            "deps" | "dep" | "dependencies" => Self::Deps,
            "risk" | "pain" => Self::Risk,
            _ => Self::Auto,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Flow => "flow",
            Self::Data => "data",
            Self::Deps => "deps",
            Self::Risk => "risk",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SliceCoverage {
    Guarded,
    InVein,
    Uncovered,
}

/// Compact offline graph node stored in `wt-<fp>.json` / `hist-<fp>-<oid>.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SliceNode {
    /// Canonical platform path key (`scanner::path_key` semantics).
    #[serde(rename = "k")]
    pub path_key: String,
    /// Original relative path casing when it differs from `path_key`.
    #[serde(rename = "p", default, skip_serializing_if = "Option::is_none")]
    pub display_path: Option<String>,
    /// `0=Prod | 1=Test | 2=Doc | 3=Config`.
    #[serde(rename = "n", default, skip_serializing_if = "is_zero_u8")]
    pub node_kind: u8,
    /// Full pre-truncation graph degree (used for strict `degree <= 20` hub circuit breaker).
    #[serde(rename = "d", default, skip_serializing_if = "is_zero_u16")]
    pub degree: u16,
    /// 90-day non-test focused fix/hotfix/bugfix commit count.
    #[serde(rename = "f", default, skip_serializing_if = "is_zero_u8")]
    pub pain_fix_90d: u8,
    /// 90-day non-test focused revert commit count.
    #[serde(rename = "r", default, skip_serializing_if = "is_zero_u8")]
    pub pain_revert_90d: u8,
    /// Most recent focused fix short title (`<= 32 chars`, None for ~94.5% of nodes).
    #[serde(rename = "t", default, skip_serializing_if = "Option::is_none")]
    pub last_fix_title: Option<String>,
    /// Up to 3 exported entry symbols (定位坐标，绝不建全量符号调用图).
    #[serde(rename = "s", default, skip_serializing_if = "Vec::is_empty")]
    pub top_symbols: Vec<String>,
    /// Optional line count & exported symbol total (reused by `guardrails_discover`).
    #[serde(rename = "l", default, skip_serializing_if = "is_zero_u32")]
    pub line_count: u32,
    #[serde(rename = "e", default, skip_serializing_if = "is_zero_u16")]
    pub exported_symbol_count: u16,
    /// Total recent Git commits touching this file (reused by `guardrails_discover`).
    #[serde(rename = "g", default, skip_serializing_if = "is_zero_u16")]
    pub git_commit_count: u16,
}

impl SliceNode {
    pub fn rel_path(&self) -> &str {
        self.display_path.as_deref().unwrap_or(&self.path_key)
    }
}

/// Compact CSR edge entry serialized as a 4-element tuple `[target, kind_mask, co_cnt, cos_bp]`
/// for minimal JSON byte footprint and sub-1ms P95 parse speed at 1,500 nodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SliceEdge {
    pub target: u32,
    pub kind_mask: u8,
    pub co_cnt: u16,
    pub cos_bp: u16,
}

impl Serialize for SliceEdge {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        (self.target, self.kind_mask, self.co_cnt, self.cos_bp).serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for SliceEdge {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let (target, kind_mask, co_cnt, cos_bp) = <(u32, u8, u16, u16)>::deserialize(deserializer)?;
        Ok(Self {
            target,
            kind_mask,
            co_cnt,
            cos_bp,
        })
    }
}

/// Immutable Git-history derived cache shared across worktrees (`hist-<common_fp12>-<head_oid>.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NeuralHistCache {
    #[serde(rename = "v")]
    pub version: u8,
    #[serde(rename = "h")]
    pub head_oid: String,
    #[serde(rename = "sh", default)]
    pub is_shallow: bool,
    #[serde(rename = "cm", default)]
    pub commits_scanned: u32,
    #[serde(rename = "ts")]
    pub built_at_unix: i64,
    #[serde(rename = "n")]
    pub nodes: Vec<SliceNode>,
    /// CSR adjacency: `adj[node_idx]` holds co-change edges for `nodes[node_idx]`.
    #[serde(rename = "a")]
    pub adj: Vec<Vec<SliceEdge>>,
}

/// Worktree-local static index cache (`wt-<wt_fp12>.json`, lock-free scan + 20ms/5ms short lock).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NeuralWtCache {
    #[serde(rename = "v")]
    pub version: u8,
    #[serde(rename = "tr", default)]
    pub truncated: bool,
    #[serde(rename = "ts")]
    pub built_at_unix: i64,
    #[serde(rename = "n")]
    pub nodes: Vec<SliceNode>,
    /// CSR adjacency: `adj[node_idx]` holds static `IMPORT_IN`/`IMPORT_OUT`/`TEST_PAIR`/`DOC_PAIR` edges.
    #[serde(rename = "a")]
    pub adj: Vec<Vec<SliceEdge>>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git_ops::NeuralGitCommit;
    use crate::models::{ArchGuardrail, CausalVein, CausalVeinNode, GuardrailOrigin, VeinLayout};
    use std::time::Instant;

    #[test]
    fn zero_float_u128_cochange_and_non_test_pain_filter_correctly() {
        let now = 1_760_000_000i64;
        let commits = vec![
            NeuralGitCommit {
                hash: "aaaa001".into(),
                timestamp: now - 86_400,
                subject: "fix: handle lock race in store".into(),
                files: vec![
                    "crates/core/src/store.rs".into(),
                    "web/src/api.ts".into(),
                    "crates/core/src/store/tests.rs".into(),
                    "README.md".into(),
                ],
            },
            NeuralGitCommit {
                hash: "aaaa002".into(),
                timestamp: now - 2 * 86_400,
                subject: "hotfix(core): guard empty project id".into(),
                files: vec![
                    "crates/core/src/store.rs".into(),
                    "web/src/api.ts".into(),
                    "crates/core/src/store/tests.rs".into(),
                ],
            },
            NeuralGitCommit {
                hash: "aaaa003".into(),
                timestamp: now - 3 * 86_400,
                subject: "bugfix: retry atomic rename".into(),
                files: vec![
                    "crates/core/src/store.rs".into(),
                    "web/src/api.ts".into(),
                    "crates/core/src/store/tests.rs".into(),
                ],
            },
            NeuralGitCommit {
                hash: "aaaa004".into(),
                timestamp: now - 4 * 86_400,
                subject: "Revert \"experimental cache\"".into(),
                files: vec!["crates/core/src/store.rs".into()],
            },
            NeuralGitCommit {
                hash: "aaaa005".into(),
                timestamp: now - 5 * 86_400,
                subject: "fix: massive format sweep".into(),
                files: (0..13).map(|i| format!("src/f{}.rs", i)).collect(),
            },
        ];

        let hist = index::compute_git_history_from_commits(
            "0123456789abcdef0123456789abcdef01234567",
            false,
            &commits,
            now,
        );

        let store_idx = hist
            .nodes
            .iter()
            .position(|n| n.rel_path() == "crates/core/src/store.rs")
            .expect("store.rs must be indexed");
        let api_idx = hist
            .nodes
            .iter()
            .position(|n| n.rel_path() == "web/src/api.ts")
            .expect("api.ts must be indexed");
        let test_idx = hist
            .nodes
            .iter()
            .position(|n| n.rel_path() == "crates/core/src/store/tests.rs")
            .expect("tests.rs must be indexed for COCHANGE companion");

        assert_eq!(hist.nodes[store_idx].pain_fix_90d, 3);
        assert_eq!(hist.nodes[store_idx].pain_revert_90d, 1);
        assert!(hist.nodes[store_idx].last_fix_title.is_some());
        assert_eq!(hist.nodes[test_idx].pain_fix_90d, 0);
        assert_eq!(hist.nodes[test_idx].pain_revert_90d, 0);

        let edge_to_api = hist.adj[store_idx]
            .iter()
            .find(|e| e.target == api_idx as u32)
            .expect("store.rs <-> api.ts co-change edge must exist");
        assert_eq!(edge_to_api.co_cnt, 3);
        assert_eq!(edge_to_api.cos_bp, 10_000);
        assert_ne!(edge_to_api.kind_mask & EDGE_CO_CHANGE, 0);
        assert_ne!(edge_to_api.kind_mask & EDGE_CROSS_BOUNDARY, 0);

        let edge_to_test = hist.adj[store_idx]
            .iter()
            .find(|e| e.target == test_idx as u32)
            .expect("store.rs <-> store/tests.rs co-change edge must exist");
        assert_ne!(edge_to_test.kind_mask & EDGE_TEST_PAIR, 0);
    }

    #[test]
    fn project_neural_slice_enforces_recency_last_silence_gate_and_hub_breaker() {
        let wt = NeuralWtCache {
            version: NEURAL_CACHE_FORMAT_VERSION,
            truncated: false,
            built_at_unix: 100,
            nodes: vec![
                SliceNode {
                    path_key: "crates/core/src/store.rs".into(),
                    display_path: None,
                    node_kind: NODE_KIND_PROD,
                    degree: 3,
                    pain_fix_90d: 4,
                    pain_revert_90d: 0,
                    last_fix_title: Some("fix lock race".into()),
                    top_symbols: vec!["ProjectStore".into()],
                    line_count: 400,
                    exported_symbol_count: 5,
                    git_commit_count: 10,
                },
                SliceNode {
                    path_key: "web/src/api.ts".into(),
                    display_path: None,
                    node_kind: NODE_KIND_PROD,
                    degree: 38,
                    pain_fix_90d: 0,
                    pain_revert_90d: 0,
                    last_fix_title: None,
                    top_symbols: vec!["api".into()],
                    line_count: 300,
                    exported_symbol_count: 3,
                    git_commit_count: 12,
                },
                SliceNode {
                    path_key: "crates/core/src/git_store.rs".into(),
                    display_path: None,
                    node_kind: NODE_KIND_PROD,
                    degree: 6,
                    pain_fix_90d: 0,
                    pain_revert_90d: 0,
                    last_fix_title: None,
                    top_symbols: vec!["save_project_to_git_store".into()],
                    line_count: 500,
                    exported_symbol_count: 4,
                    git_commit_count: 8,
                },
                SliceNode {
                    path_key: "web/src/utils/kanbansearch.ts".into(),
                    display_path: Some("web/src/utils/kanbanSearch.ts".into()),
                    node_kind: NODE_KIND_PROD,
                    degree: 1,
                    pain_fix_90d: 0,
                    pain_revert_90d: 0,
                    last_fix_title: None,
                    top_symbols: vec!["filterCards".into()],
                    line_count: 45,
                    exported_symbol_count: 1,
                    git_commit_count: 1,
                },
            ],
            adj: vec![
                vec![
                    SliceEdge {
                        target: 1,
                        kind_mask: EDGE_IMPORT_IN | EDGE_CROSS_BOUNDARY,
                        co_cnt: 0,
                        cos_bp: 0,
                    },
                    SliceEdge {
                        target: 2,
                        kind_mask: EDGE_IMPORT_OUT,
                        co_cnt: 0,
                        cos_bp: 0,
                    },
                ],
                vec![],
                vec![],
                vec![],
            ],
        };

        let guardrails = vec![
            ArchGuardrail {
                id: "gr-store".into(),
                title: "Store Lock".into(),
                why_it_matters: "Prevents corruption".into(),
                path: "crates/core/src/store.rs".into(),
                symbols: vec!["ProjectStore".into()],
                scope: Some("crates/core".into()),
                when_to_use: "Store edits".into(),
                anti_pattern: "No direct fs write".into(),
                forbidden_patterns: vec!["fs::write(\"ambervein_store.json\"".into()],
                origin: GuardrailOrigin::HumanLocked,
                supersedes: vec![],
                created_at: String::new(),
                updated_at: String::new(),
            },
            ArchGuardrail {
                id: "gr-web-top".into(),
                title: "Web Top".into(),
                why_it_matters: "Web rule".into(),
                path: "web/src/App.tsx".into(),
                symbols: vec!["ConfirmDialog".into()],
                scope: Some("web".into()),
                when_to_use: "Web".into(),
                anti_pattern: "No alert".into(),
                forbidden_patterns: vec!["window.alert".into()],
                origin: GuardrailOrigin::HumanLocked,
                supersedes: vec![],
                created_at: String::new(),
                updated_at: String::new(),
            },
        ];

        let veins = vec![CausalVein {
            id: "vein-1".into(),
            title: "Persistence".into(),
            title_alias: None,
            rationale: "Store writes flow through git_store".into(),
            rationale_alias: None,
            layout: VeinLayout::Logic,
            perspective: Some(crate::models::VeinPerspective::Data),
            spine: vec![
                CausalVeinNode {
                    id: None,
                    path: "crates/core/src/store.rs".into(),
                    symbol: Some("ProjectStore".into()),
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
                    path: "crates/core/src/git_store.rs".into(),
                    symbol: None,
                    label: None,
                    relation: None,
                    relation_alias: None,
                    note: None,
                    note_alias: None,
                    side: None,
                    branches: vec![],
                },
            ],
            cross_links: vec![],
            color: None,
            pin_to_ide_rules: true,
            created_at: String::new(),
            updated_at: String::new(),
        }];

        let truth = NeuralTruthView {
            guardrails: &guardrails,
            causal_veins: &veins,
            node_links: &[],
        };

        let edit_slice = project_neural_slice(
            &truth,
            Some(&wt),
            None,
            &NeuralSliceOptions::new("crates/core/src/store.rs", SliceToolMode::Edit),
        );
        assert!(!edit_slice.silence_gate.silent);
        assert_eq!(edit_slice.coverage, SliceCoverage::Guarded);
        assert!(edit_slice.estimated_tokens <= BUDGET_HOOK_EDIT_TOK);
        assert!(edit_slice
            .synapses
            .iter()
            .all(|s| !s.path.ends_with("api.ts")));
        let lines: Vec<&str> = edit_slice.telegram_preview.lines().collect();
        assert!(lines[0].starts_with("@AV-SLICE v1 seed=crates/core/src/store.rs hash="));
        assert!(lines.last().unwrap().starts_with("[LAW|MUST] gr-store:"));
        assert!(lines.last().unwrap().contains("ambervein_store.json"));

        let read_slice = project_neural_slice(
            &truth,
            Some(&wt),
            None,
            &NeuralSliceOptions::new("crates/core/src/store.rs", SliceToolMode::Read),
        );
        assert!(read_slice.laws.is_empty());
        assert!(!read_slice.telegram_preview.contains("[LAW|MUST]"));
        assert!(read_slice.estimated_tokens <= BUDGET_HOOK_READ_TOK);

        let t4_slice = project_neural_slice(
            &truth,
            Some(&wt),
            None,
            &NeuralSliceOptions::new("web/src/utils/kanbanSearch.ts", SliceToolMode::Edit),
        );
        assert!(t4_slice.silence_gate.silent);
        assert_eq!(t4_slice.estimated_tokens, 0);
        assert!(t4_slice.telegram_preview.is_empty());

        // 4. Reverse trimming order: under tiny budget, Slot 3/1/2 trim first while Slot 0 LAW is NEVER cut
        let mut tight_opts = NeuralSliceOptions::new("crates/core/src/store.rs", SliceToolMode::Edit);
        tight_opts.token_budget = Some(40);
        let tight = project_neural_slice(&truth, Some(&wt), None, &tight_opts);
        assert!(
            !tight.laws.is_empty(),
            "Slot 0 [LAW|MUST] must NEVER be truncated even under tiny budget"
        );
        assert!(tight.telegram_preview.contains("[LAW|MUST] gr-store:"));

        // 5. MCP seed stamp absorption: suppresses VEIN & SYNAPSE while ALWAYS keeping LAW & PAIN
        let mut absorbed_opts =
            NeuralSliceOptions::new("crates/core/src/store.rs", SliceToolMode::Edit);
        absorbed_opts.absorb_vein_and_synapse = true;
        let absorbed = project_neural_slice(&truth, Some(&wt), None, &absorbed_opts);
        assert!(absorbed.veins.is_empty());
        assert!(absorbed.synapses.is_empty());
        assert!(!absorbed.laws.is_empty(), "LAW must pass through MCP seed absorption");
        assert!(!absorbed.pains.is_empty(), "PAIN must pass through MCP seed absorption");
    }

    #[test]
    fn bfs_index_filters_non_source_assets_before_counting_source_budget_and_pairs_tests_docs() {
        let tmp = std::env::temp_dir().join(format!(
            "ambervein_neural_bfs_{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(tmp.join("Assets/Textures")).unwrap();
        std::fs::create_dir_all(tmp.join("Assets/Scripts/Gameplay")).unwrap();
        std::fs::create_dir_all(tmp.join("docs")).unwrap();

        // 80 non-source asset files must NOT starve scripts in Assets/Scripts/
        for i in 0..80 {
            std::fs::write(
                tmp.join(format!("Assets/Textures/tex_{:03}.png", i)),
                b"PNGDATA",
            )
            .unwrap();
        }
        std::fs::write(
            tmp.join("Assets/Scripts/Gameplay/player.ts"),
            "export function movePlayer() { return 1; }\n",
        )
        .unwrap();
        std::fs::write(
            tmp.join("Assets/Scripts/Gameplay/player.test.ts"),
            "import { movePlayer } from './player';\nexport function runTest() { return movePlayer(); }\n",
        )
        .unwrap();
        std::fs::write(
            tmp.join("docs/gameplay.md"),
            "# Gameplay\nSee `Assets/Scripts/Gameplay/player.ts#movePlayer` for core loop.\n",
        )
        .unwrap();

        let wt = build_repo_file_index(&tmp, &[]).unwrap();
        let player_idx = wt
            .nodes
            .iter()
            .position(|n| n.rel_path() == "Assets/Scripts/Gameplay/player.ts")
            .expect("Assets/Scripts/Gameplay/player.ts must not be starved");
        let test_idx = wt
            .nodes
            .iter()
            .position(|n| n.rel_path() == "Assets/Scripts/Gameplay/player.test.ts")
            .expect("companion test must be indexed");
        let doc_idx = wt
            .nodes
            .iter()
            .position(|n| n.rel_path() == "docs/gameplay.md")
            .expect("companion doc must be indexed");

        assert_eq!(wt.nodes[player_idx].node_kind, NODE_KIND_PROD);
        assert_eq!(wt.nodes[test_idx].node_kind, NODE_KIND_TEST);
        assert_eq!(wt.nodes[doc_idx].node_kind, NODE_KIND_DOC);
        assert!(wt.nodes[player_idx].top_symbols.contains(&"movePlayer".to_string()));

        let edge_test = wt.adj[player_idx]
            .iter()
            .find(|e| e.target == test_idx as u32)
            .expect("player.ts <-> player.test.ts edge must exist");
        assert_ne!(edge_test.kind_mask & EDGE_TEST_PAIR, 0);
        assert_ne!(edge_test.kind_mask & EDGE_IMPORT_IN, 0);

        let edge_doc = wt.adj[player_idx]
            .iter()
            .find(|e| e.target == doc_idx as u32)
            .expect("player.ts <-> docs/gameplay.md DOC_PAIR edge must exist");
        assert_ne!(edge_doc.kind_mask & EDGE_DOC_PAIR, 0);
        assert_ne!(edge_doc.kind_mask & EDGE_CROSS_BOUNDARY, 0);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn hist_cache_prunes_to_recent_three_and_sliding_refractory_honors_delta_seq_and_edit_penetration() {
        let tmp = std::env::temp_dir().join(format!(
            "ambervein_neural_cache_{}",
            uuid::Uuid::new_v4()
        ));
        let fake_common = tmp.join("fake_git_common");
        std::fs::create_dir_all(&fake_common).unwrap();

        // 1. Write 4 immutable hist caches -> only the 3 most recent must remain
        let mut paths = Vec::new();
        for i in 0..4u8 {
            let oid = format!("{:040x}", i + 1);
            let hist = NeuralHistCache {
                version: NEURAL_CACHE_FORMAT_VERSION,
                head_oid: oid,
                is_shallow: false,
                commits_scanned: 5,
                built_at_unix: 1_760_000_000 + i as i64,
                nodes: vec![],
                adj: vec![],
            };
            let p = write_hist_cache(&fake_common, &hist).unwrap();
            assert!(p.is_file());
            paths.push(p);
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        let existing_count = paths.iter().filter(|p| p.is_file()).count();
        assert_eq!(existing_count, HIST_CACHE_KEEP_RECENT);
        for p in &paths {
            let _ = std::fs::remove_file(p);
        }

        // 2. Sliding refractory (`15m || delta_seq >= 10`) + Read never blocks Edit + direct-LAW penetration
        let seen_path = tmp.join("sess.seen");
        let t0 = 1_760_000_000i64;
        append_seen_records(&seen_path, false, t0, &["f:r:src/a.rs".into(), "r:emit:src/a.rs".into()]);

        let st1 = load_seen_state(&seen_path, "sess1", t0 + 10);
        assert_eq!(
            evaluate_pre_store_short_circuit(&st1, "src/a.rs", SliceToolMode::Read, "sess1", t0 + 10),
            PreStoreDecision::ShortCircuit
        );
        // Edit after Read MUST proceed!
        assert_eq!(
            evaluate_pre_store_short_circuit(&st1, "src/a.rs", SliceToolMode::Edit, "sess1", t0 + 10),
            PreStoreDecision::Proceed
        );
        // After 15m TTL expiry, Read proceeds again
        assert_eq!(
            evaluate_pre_store_short_circuit(
                &st1,
                "src/a.rs",
                SliceToolMode::Read,
                "sess1",
                t0 + REFRACTORY_TTL_SECS as i64 + 1
            ),
            PreStoreDecision::Proceed
        );

        // Edit with direct LAW enters EditDirectLawOnly within refractory window
        append_seen_records(&seen_path, false, t0 + 20, &["f:w:law:src/a.rs".into()]);
        let st2 = load_seen_state(&seen_path, "sess1", t0 + 30);
        assert_eq!(
            evaluate_pre_store_short_circuit(&st2, "src/a.rs", SliceToolMode::Edit, "sess1", t0 + 30),
            PreStoreDecision::EditDirectLawOnly
        );

        // After 10 other file touches (`delta_seq >= 10`), refractory resets to Proceed
        let fillers: Vec<String> = (0..10).map(|i| format!("f:r:src/other_{}.rs", i)).collect();
        append_seen_records(&seen_path, false, t0 + 40, &fillers);
        let st3 = load_seen_state(&seen_path, "sess1", t0 + 50);
        assert_eq!(
            evaluate_pre_store_short_circuit(&st3, "src/a.rs", SliceToolMode::Edit, "sess1", t0 + 50),
            PreStoreDecision::Proceed
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn git_history_mining_and_fast_head_work_on_real_git_repo() {
        use crate::git_ops::{read_git_head_fast, test_run_git_helper};

        let tmp = std::env::temp_dir().join(format!(
            "ambervein_neural_git_{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(tmp.join("crates/core/src")).unwrap();
        std::fs::create_dir_all(tmp.join("web/src")).unwrap();
        test_run_git_helper(&tmp, &["init", "-b", "main"]);
        test_run_git_helper(&tmp, &["config", "commit.gpgsign", "false"]);

        for i in 1..=3 {
            std::fs::write(
                tmp.join("crates/core/src/store.rs"),
                format!("pub fn save_v{}() {{}}\n", i),
            )
            .unwrap();
            std::fs::write(
                tmp.join("web/src/api.ts"),
                format!("export function callV{}() {{ return {}; }}\n", i, i),
            )
            .unwrap();
            test_run_git_helper(&tmp, &["add", "."]);
            test_run_git_helper(&tmp, &["commit", "-m", &format!("fix: sync protocol v{}", i)]);
        }

        let head = read_git_head_fast(&tmp).expect("fast head probe must succeed");
        assert_eq!(head.branch.as_deref(), Some("main"));
        assert!(head.head_oid.as_deref().is_some_and(|s| s.len() == 40));

        let hist = build_git_history_index(&tmp)
            .unwrap()
            .expect("git history index must build");
        assert_eq!(hist.commits_scanned, 3);
        let store_idx = hist
            .nodes
            .iter()
            .position(|n| n.rel_path() == "crates/core/src/store.rs")
            .expect("store.rs in hist");
        assert_eq!(hist.nodes[store_idx].pain_fix_90d, 3);
        assert!(
            hist.adj[store_idx]
                .iter()
                .any(|e| e.co_cnt == 3 && e.cos_bp == 10_000 && (e.kind_mask & EDGE_CROSS_BOUNDARY) != 0),
            "cross-language co-change edge between store.rs and web/src/api.ts must be mined"
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn qa_regression_suite_trim_order_hook_auto_read_silence_default_cap_data_dir_and_ref_security() {
        use crate::git_ops::{parse_neural_git_log_z, read_git_head_fast, test_run_git_helper};
        use std::path::Path;

        // 1. QA B P1-1: Reverse budget trimming pops Slot 2 [PAIN] BEFORE dropping human Slot 1 [VEIN]
        let wt = NeuralWtCache {
            version: NEURAL_CACHE_FORMAT_VERSION,
            truncated: false,
            built_at_unix: 100,
            nodes: vec![
                SliceNode {
                    path_key: "crates/core/src/store.rs".into(),
                    display_path: None,
                    node_kind: NODE_KIND_PROD,
                    degree: 2,
                    pain_fix_90d: 5,
                    pain_revert_90d: 1,
                    last_fix_title: Some("fix very long lock regression title".into()),
                    top_symbols: vec!["ProjectStore".into()],
                    line_count: 200,
                    exported_symbol_count: 3,
                    git_commit_count: 8,
                },
                SliceNode {
                    path_key: "crates/core/src/git_store.rs".into(),
                    display_path: None,
                    node_kind: NODE_KIND_PROD,
                    degree: 2,
                    pain_fix_90d: 4,
                    pain_revert_90d: 0,
                    last_fix_title: Some("fix git store".into()),
                    top_symbols: vec![],
                    line_count: 200,
                    exported_symbol_count: 2,
                    git_commit_count: 6,
                },
            ],
            adj: vec![
                vec![SliceEdge {
                    target: 1,
                    kind_mask: EDGE_IMPORT_OUT,
                    co_cnt: 0,
                    cos_bp: 0,
                }],
                vec![],
            ],
        };
        let guardrails = vec![
            ArchGuardrail {
                id: "gr-long".into(),
                title: "Long Regex Rule".into(),
                why_it_matters: "Test".into(),
                path: "crates/core/src/store.rs".into(),
                symbols: vec!["ProjectStore".into()],
                scope: Some("crates/core".into()),
                when_to_use: "Store".into(),
                anti_pattern: "No direct fs write".into(),
                forbidden_patterns: vec![
                    "re:very_long_forbidden_pattern_one_exceeding_normal_length_1234567890".into(),
                    "re:very_long_forbidden_pattern_two_exceeding_normal_length_abcdefghij".into(),
                ],
                origin: GuardrailOrigin::HumanLocked,
                supersedes: vec![],
                created_at: String::new(),
                updated_at: String::new(),
            },
            // Top-level depth-1 scope `crates` MUST be ignored when `is_hook_surface == true`
            ArchGuardrail {
                id: "gr-top-scope".into(),
                title: "Top Scope".into(),
                why_it_matters: "Top".into(),
                path: "crates/other/src/x.rs".into(),
                symbols: vec![],
                scope: Some("crates".into()),
                when_to_use: "Any".into(),
                anti_pattern: "Top rule".into(),
                forbidden_patterns: vec![],
                origin: GuardrailOrigin::HumanLocked,
                supersedes: vec![],
                created_at: String::new(),
                updated_at: String::new(),
            },
        ];
        let veins = vec![CausalVein {
            id: "vein-keep".into(),
            title: "Core Flow".into(),
            title_alias: None,
            rationale: "Detailed rationale".into(),
            rationale_alias: None,
            layout: VeinLayout::Logic,
            perspective: Some(crate::models::VeinPerspective::Data),
            spine: vec![
                CausalVeinNode {
                    id: None,
                    path: "crates/core/src/store.rs".into(),
                    symbol: None,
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
                    path: "crates/core/src/git_store.rs".into(),
                    symbol: None,
                    label: None,
                    relation: None,
                    relation_alias: None,
                    note: None,
                    note_alias: None,
                    side: None,
                    branches: vec![],
                },
            ],
            cross_links: vec![],
            color: None,
            pin_to_ide_rules: true,
            created_at: String::new(),
            updated_at: String::new(),
        }];
        let truth = NeuralTruthView {
            guardrails: &guardrails,
            causal_veins: &veins,
            node_links: &[],
        };

        // Choose a budget tight enough to drop PAIN (~125 tok total) while keeping folded VEIN + LAW (~92 tok)
        let mut trim_opts = NeuralSliceOptions::new("crates/core/src/store.rs", SliceToolMode::Edit);
        trim_opts.is_hook_surface = true;
        trim_opts.token_budget = Some(105);
        let trimmed = project_neural_slice(&truth, Some(&wt), None, &trim_opts);
        assert!(!trimmed.laws.is_empty(), "LAW must never be cut");
        assert!(
            trimmed.pains.is_empty(),
            "Lower-priority PAIN must trim before human VEIN"
        );
        assert!(
            !trimmed.veins.is_empty(),
            "Human VEIN must survive while lower-priority PAIN trims first (tokens={}):\n{}",
            trimmed.estimated_tokens,
            trimmed.telegram_preview
        );
        // QA B P2-2: Long forbidden regexes must NEVER clip trailing `-> src/store.rs#ProjectStore`
        assert!(
            trimmed.laws[0].rendered.ends_with("-> src/store.rs#ProjectStore"),
            "trailing replacement anchor must be preserved: {}",
            trimmed.laws[0].rendered
        );

        // 2. QA B P1-2: Hook `Auto` must stay bounded to 250 tok & reject depth-1 top scope `crates`
        let mut hook_auto_opts =
            NeuralSliceOptions::new("crates/core/src/store.rs", SliceToolMode::Auto);
        hook_auto_opts.is_hook_surface = true;
        let hook_auto = project_neural_slice(&truth, Some(&wt), None, &hook_auto_opts);
        assert_eq!(hook_auto.token_budget, BUDGET_HOOK_EDIT_TOK);
        assert!(
            hook_auto.laws.iter().all(|l| l.guardrail_id != "gr-top-scope"),
            "Hook Auto must reject depth-1 scope guardrails"
        );

        // 3. QA B P1-3: Read mode on direct-anchor-only file MUST remain silent (`direct_anchor_law_count == 0`)
        let read_only_truth = NeuralTruthView {
            guardrails: &guardrails[..1],
            causal_veins: &[],
            node_links: &[],
        };
        let read_silent = project_neural_slice(
            &read_only_truth,
            None,
            None,
            &NeuralSliceOptions::new("crates/core/src/store.rs", SliceToolMode::Read),
        );
        assert_eq!(read_silent.coverage, SliceCoverage::Guarded);
        assert_eq!(read_silent.silence_gate.direct_anchor_law_count, 0);
        assert!(read_silent.silence_gate.silent);
        assert!(read_silent.telegram_preview.is_empty());

        // 4. QA B P1-4 & QA A P2-1: `default` session `r:emit:` expires after rolling window + clock skew safety
        let tmp = std::env::temp_dir().join(format!("ambervein_qa_reg_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp).unwrap();
        let seen_def = tmp.join("default.seen");
        let t0 = 1_760_000_000i64;
        let six_reads: Vec<String> = (0..6).map(|i| format!("r:emit:src/f{}.rs", i)).collect();
        append_seen_records(&seen_def, false, t0, &six_reads);
        let st_hot = load_seen_state(&seen_def, "default", t0 + 10);
        assert_eq!(st_hot.read_emit_count, 6);
        assert_eq!(
            evaluate_pre_store_short_circuit(&st_hot, "src/new.rs", SliceToolMode::Read, "default", t0 + 10),
            PreStoreDecision::ShortCircuit
        );
        // After rolling window expires (> 1800s), `default` session recovers instead of deadlocking forever
        let st_later = load_seen_state(&seen_def, "default", t0 + 2_000);
        assert_eq!(st_later.read_emit_count, 0);
        assert_eq!(
            evaluate_pre_store_short_circuit(&st_later, "src/new.rs", SliceToolMode::Read, "default", t0 + 2_000),
            PreStoreDecision::Proceed
        );

        // Clock skew (+2s ahead) on mcp-seed stamp must stay valid (no i64->u64 wraparound)
        let stamp_p = write_mcp_seed_stamp(&tmp, "proj_skew", None, vec!["src/a.rs".into()], vec![])
            .expect("write stamp");
        let future_now = chrono::Utc::now().timestamp() - 2;
        assert!(
            read_valid_mcp_seed_stamp(&tmp, "proj_skew", future_now).is_some(),
            "+2s clock skew must stay valid without u64 wraparound"
        );
        let _ = std::fs::remove_file(&stamp_p);
        let _ = std::fs::remove_file(format!("{}.lock", stamp_p.display()));

        // 5. QA A P1-6: Layered `src/data/repository.ts` MUST NOT be blindly excluded from Git mining
        let data_commits = (0..3)
            .map(|i| NeuralGitCommit {
                hash: format!("bbbb00{}", i),
                timestamp: t0 - (i as i64) * 86_400,
                subject: "fix: repository query bug".into(),
                files: vec!["src/data/repository.ts".into(), "src/service/order.ts".into()],
            })
            .collect::<Vec<_>>();
        let hist_data = index::compute_git_history_from_commits(
            "0123456789abcdef0123456789abcdef01234567",
            false,
            &data_commits,
            t0,
        );
        let repo_node = hist_data
            .nodes
            .iter()
            .find(|n| n.rel_path() == "src/data/repository.ts")
            .expect("src/data/repository.ts must NOT be excluded from Git mining");
        assert_eq!(repo_node.pain_fix_90d, 3);

        // 6. QA A P1-1: `read_git_head_fast` rejects Windows drive ref injection (`ref: C:/...`)
        let malicious_repo = tmp.join("malicious_repo");
        std::fs::create_dir_all(malicious_repo.join(".git/objects")).unwrap();
        std::fs::write(malicious_repo.join(".git/HEAD"), "ref: C:/Windows/win.ini\n").unwrap();
        let mal_head = read_git_head_fast(&malicious_repo).expect("probe returns GitHeadFast");
        assert!(mal_head.head_oid.is_none());
        assert!(mal_head.branch.is_none());

        // Detached HEAD & packed-refs resolution + `parse_neural_git_log_z` CJK/space paths
        let real_repo = tmp.join("packed_repo");
        std::fs::create_dir_all(&real_repo).unwrap();
        test_run_git_helper(&real_repo, &["init", "-b", "main"]);
        test_run_git_helper(&real_repo, &["config", "commit.gpgsign", "false"]);
        std::fs::write(real_repo.join("a.rs"), "pub fn a() {}\n").unwrap();
        test_run_git_helper(&real_repo, &["add", "."]);
        test_run_git_helper(&real_repo, &["commit", "-m", "init"]);
        test_run_git_helper(&real_repo, &["pack-refs", "--all"]);
        let packed_head = read_git_head_fast(&real_repo).expect("packed-refs must resolve");
        assert_eq!(packed_head.branch.as_deref(), Some("main"));
        assert!(packed_head.head_oid.is_some());

        let z_raw = "\x1e0123456789abcdef0123456789abcdef01234567\x1f1760000000\x1ffix: 中文\x1f\nsub/src/模块 文件.rs\0sub/src/a.rs\0";
        let parsed = parse_neural_git_log_z(z_raw, "sub/");
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].files, vec!["src/模块 文件.rs", "src/a.rs"]);

        // 7. QA A P1-5: `build_neural_seen_path` normalizes case & path separators identically
        let p_a = build_neural_seen_path(Path::new("data/ambervein_store.json"), "AmberVein", None, "s1");
        let p_b = build_neural_seen_path(Path::new("./data/ambervein_store.json"), "ambervein", None, "s1");
        assert_eq!(p_a, p_b);

        // 8. QA A P1-2 & P0-1: `slim_meta.json` is strictly isolated per `store_path` and auto-refreshes on persist
        let store_a_path = tmp.join("store_a.json");
        let store_b_path = tmp.join("store_b.json");
        let repo_a = tmp.join("repo_a");
        let repo_b = tmp.join("repo_b");
        std::fs::create_dir_all(repo_a.join("src")).unwrap();
        std::fs::create_dir_all(repo_b.join("src")).unwrap();
        std::fs::write(repo_a.join("src/main.rs"), "pub fn alpha() {}\n").unwrap();
        std::fs::write(repo_b.join("src/main.rs"), "pub fn beta() {}\n").unwrap();
        let store_a = crate::store::ProjectStore::open(&store_a_path).unwrap();
        let store_b = crate::store::ProjectStore::open(&store_b_path).unwrap();
        let pa = store_a
            .create_project("SharedName".into(), repo_a.to_string_lossy().into(), "software_dev".into(), String::new())
            .unwrap();
        let pb = store_b
            .create_project("SharedName".into(), repo_b.to_string_lossy().into(), "software_dev".into(), String::new())
            .unwrap();
        let slim_a = resolve_slim_project_meta_for_hook(&store_a_path, "SharedName", "src/main.rs").unwrap();
        let slim_b = resolve_slim_project_meta_for_hook(&store_b_path, "SharedName", "src/main.rs").unwrap();
        assert_eq!(slim_a.project_id, pa.id);
        assert_eq!(slim_b.project_id, pb.id);
        assert_ne!(slim_a.root_path, slim_b.root_path);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn hist_cache_swr_fallback_skips_corrupt_or_wrong_version_and_debounces_rebuild() {
        use crate::git_ops::{probe_git_dirs, read_git_head_fast, test_run_git_helper};
        use crate::neural::cache::try_acquire_neural_rebuild_slot_at;

        let tmp = std::env::temp_dir().join(format!("ambervein_swr_test_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(tmp.join("src/a")).unwrap();
        std::fs::create_dir_all(tmp.join("src/b")).unwrap();
        test_run_git_helper(&tmp, &["init"]);
        test_run_git_helper(&tmp, &["config", "user.email", "test@example.com"]);
        test_run_git_helper(&tmp, &["config", "user.name", "Test"]);

        // 4 co-changed fix commits so `src/a/core.rs` <-> `src/b/peer.rs` has co-change + 90d PAIN
        for i in 1..=4 {
            std::fs::write(
                tmp.join("src/a/core.rs"),
                format!("pub fn core_fn() -> u32 {{ {} }}\n", i),
            )
            .unwrap();
            std::fs::write(
                tmp.join("src/b/peer.rs"),
                format!("pub fn peer_fn() -> u32 {{ {} }}\n", i),
            )
            .unwrap();
            test_run_git_helper(&tmp, &["add", "."]);
            test_run_git_helper(&tmp, &["commit", "-m", &format!("fix: bug {}", i)]);
        }

        let head1 = read_git_head_fast(&tmp).unwrap().head_oid.unwrap();
        let probe = probe_git_dirs(&tmp).unwrap();
        let (_wt, hist_opt, wt_path, hist1_path_opt) =
            build_and_store_neural_caches(&tmp, &[]).unwrap();
        let hist1_path = hist1_path_opt.expect("hist cache must be written");
        assert!(hist_opt.is_some());

        // 1. Exact HEAD match -> stale_head == false, no rebuild needed
        let exact = read_hist_cache_with_swr_for_root(&tmp).expect("exact hist cache hit");
        assert!(!exact.stale_head);
        assert_eq!(exact.cache.head_oid, head1);
        assert!(!neural_cache_needs_rebuild(&tmp, true, Some(&exact)));

        // 2. Make 1 normal git commit WITHOUT running `neural build` -> SWR fallback (stale_head == true)
        std::fs::write(tmp.join("README.md"), "ordinary doc commit\n").unwrap();
        test_run_git_helper(&tmp, &["add", "README.md"]);
        test_run_git_helper(&tmp, &["commit", "-m", "docs: update readme"]);
        let head2 = read_git_head_fast(&tmp).unwrap().head_oid.unwrap();
        assert_ne!(head1, head2);

        // Write newer corrupt JSON AND newer wrong-version JSON for the same repo; SWR MUST skip both
        let corrupt_path = hist_cache_path(&probe.common_dir, "deadbeefdeadbeefdeadbeefdeadbeefdeadbeef");
        let bad_ver_path = hist_cache_path(&probe.common_dir, "cafebabecafebabecafebabecafebabecafebabe");
        std::thread::sleep(std::time::Duration::from_millis(25));
        std::fs::write(&corrupt_path, b"{not valid json").unwrap();
        let mut bad_ver_cache = exact.cache.clone();
        bad_ver_cache.version = NEURAL_CACHE_FORMAT_VERSION + 99;
        bad_ver_cache.head_oid = "cafebabecafebabecafebabecafebabecafebabe".to_string();
        std::fs::write(&bad_ver_path, serde_json::to_vec(&bad_ver_cache).unwrap()).unwrap();

        let swr = read_hist_cache_with_swr_for_root(&tmp)
            .expect("SWR must fall back to valid hist cache after new commit");
        assert!(swr.stale_head, "SWR fallback must set stale_head = true");
        assert_eq!(swr.cache.head_oid, head1);
        assert!(neural_cache_needs_rebuild(&tmp, true, Some(&swr)));

        // SWR cache MUST still produce Co-change + PAIN slice (no blindness on new commit)
        let truth = NeuralTruthView::empty();
        let mut opts = NeuralSliceOptions::new("src/a/core.rs", SliceToolMode::Edit);
        opts.hist_stale_head = swr.stale_head;
        let slice = project_neural_slice(&truth, None, Some(&swr.cache), &opts);
        assert!(slice.stale_head);
        assert!(!slice.pains.is_empty(), "SWR fallback must preserve 90d PAIN");
        assert!(!slice.synapses.is_empty(), "SWR fallback must preserve Co-change synapses");

        // 3. Newer valid mtime wins over older valid cache
        std::thread::sleep(std::time::Duration::from_millis(25));
        let newer_valid_oid = "1111111111111111111111111111111111111111";
        let mut newer_valid = exact.cache.clone();
        newer_valid.head_oid = newer_valid_oid.to_string();
        let newer_valid_path = write_hist_cache(&probe.common_dir, &newer_valid).unwrap();
        let swr_newest = read_hist_cache_with_swr_for_root(&tmp).unwrap();
        assert!(swr_newest.stale_head);
        assert_eq!(swr_newest.cache.head_oid, newer_valid_oid);

        // 4. Cross-process debounce slot: suppresses rapid retriggers, expires cleanly, resists clock skew,
        //    and stays physically isolated inside runtime_cache_dir() (never inside repo / .ambervein/)
        let stamp_path = neural_rebuild_stamp_path(&tmp);
        assert!(
            !stamp_path.starts_with(&tmp),
            "rebuild stamp must live in OS runtime_cache_dir, never inside repo"
        );
        let _ = std::fs::remove_file(&stamp_path);
        assert!(try_acquire_neural_rebuild_slot_at(&tmp, 20, 1_000));
        assert!(!try_acquire_neural_rebuild_slot_at(&tmp, 20, 1_005));
        assert!(!try_acquire_neural_rebuild_slot_at(&tmp, 20, 1_019));
        assert!(try_acquire_neural_rebuild_slot_at(&tmp, 20, 1_020));
        // Future clock skew (>5s ahead) does not deadlock rebuilds
        std::fs::write(&stamp_path, "9999999999").unwrap();
        assert!(try_acquire_neural_rebuild_slot_at(&tmp, 20, 2_000));

        // 5. Non-Git directory (outside any Git repo) never triggers infinite rebuild loop once `wt-*` exists
        let non_git = std::env::temp_dir().join(format!(
            "ambervein_nongit_plain_{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&non_git).unwrap();
        assert!(neural_cache_needs_rebuild(&non_git, false, None));
        assert!(
            !neural_cache_needs_rebuild(&non_git, true, None),
            "non-Git repo with wt cache present must NOT trigger repeated rebuilds"
        );
        let _ = std::fs::remove_dir_all(&non_git);

        // 6. Single-slot background worker thread spawns once and suppresses immediate duplicate triggers
        let _ = std::fs::remove_file(&stamp_path);
        assert!(spawn_debounced_neural_rebuild_thread(
            tmp.clone(),
            vec![],
            30
        ));
        assert!(
            !spawn_debounced_neural_rebuild_thread(tmp.clone(), vec![], 30),
            "immediate duplicate background rebuild must be suppressed by in-flight guard / cooldown"
        );
        // Wait briefly for the tiny temp-repo worker to finish and verify head2 cache lands on disk
        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        let mut rebuilt_fresh = false;
        while Instant::now() < deadline {
            if let Some(r) = read_hist_cache_with_swr_for_root(&tmp) {
                if !r.stale_head && r.cache.head_oid == head2 {
                    rebuilt_fresh = true;
                    break;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        assert!(
            rebuilt_fresh,
            "background debounced worker must rebuild fresh hist cache for head2"
        );

        // Cleanup generated cache files and temp repo
        let head2_path = hist_cache_path(&probe.common_dir, &head2);
        let _ = std::fs::remove_file(&head2_path);
        let _ = std::fs::remove_file(&wt_path);
        let _ = std::fs::remove_file(&hist1_path);
        let _ = std::fs::remove_file(&corrupt_path);
        let _ = std::fs::remove_file(&bad_ver_path);
        let _ = std::fs::remove_file(&newer_valid_path);
        let _ = std::fs::remove_file(&stamp_path);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn explicit_slice_lenses_prioritize_matching_veins_and_synapses_while_auto_stays_identical() {
        assert_eq!(SliceLens::parse_opt(""), SliceLens::Auto);
        assert_eq!(SliceLens::parse_opt("auto"), SliceLens::Auto);
        assert_eq!(SliceLens::parse_opt(" FLOW "), SliceLens::Flow);
        assert_eq!(SliceLens::parse_opt("data"), SliceLens::Data);
        assert_eq!(SliceLens::parse_opt("dep"), SliceLens::Deps);
        assert_eq!(SliceLens::parse_opt("deps"), SliceLens::Deps);
        assert_eq!(SliceLens::parse_opt("dependencies"), SliceLens::Deps);
        assert_eq!(SliceLens::parse_opt("risk"), SliceLens::Risk);
        assert_eq!(SliceLens::parse_opt("pain"), SliceLens::Risk);
        assert_eq!(SliceLens::parse_opt("unknown_lens"), SliceLens::Auto);
        assert_eq!(SliceLens::Risk.as_str(), "risk");

        let make_vein = |id: &str, title: &str, perspective: Option<crate::models::VeinPerspective>| {
            crate::models::CausalVein {
                id: id.to_string(),
                title: title.to_string(),
                title_alias: None,
                rationale: format!("{} rationale", title),
                rationale_alias: None,
                layout: crate::models::VeinLayout::Logic,
                perspective,
                spine: vec![crate::models::CausalVeinNode {
                    id: None,
                    path: "src/core.rs".to_string(),
                    symbol: Some("run".to_string()),
                    label: Some("Core".to_string()),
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
            }
        };

        let veins = vec![
            make_vein("vein-a", "Alpha Deps", Some(crate::models::VeinPerspective::Deps)),
            make_vein("vein-b", "Beta Data", Some(crate::models::VeinPerspective::Data)),
            make_vein("vein-c", "Gamma Data", Some(crate::models::VeinPerspective::Data)),
            // Placed beyond 3-vein truncation cutoff to prove explicit Flow surfaces it
            make_vein("vein-z", "Zeta Flow", Some(crate::models::VeinPerspective::Flow)),
        ];

        let guardrails = vec![
            crate::models::ArchGuardrail {
                id: "gr-store".into(),
                title: "Store Facade Contract".into(),
                why_it_matters: "Protects storage invariants".into(),
                path: "src/store.rs".into(),
                symbols: vec!["ProjectStore".into()],
                scope: Some("src".into()),
                when_to_use: "Whenever mutating store".into(),
                anti_pattern: "Direct JSON writes".into(),
                forbidden_patterns: vec![],
                origin: crate::models::GuardrailOrigin::HumanLocked,
                supersedes: vec![],
                created_at: "2026-01-01T00:00:00Z".into(),
                updated_at: "2026-01-01T00:00:00Z".into(),
            },
            crate::models::ArchGuardrail {
                id: "gr-2hop".into(),
                title: "Locked Sibling Contract".into(),
                why_it_matters: "Protects sibling invariant".into(),
                path: "web/src/LockedSibling.ts".into(),
                symbols: vec!["lock".into()],
                scope: Some("web/src".into()),
                when_to_use: "Always".into(),
                anti_pattern: "Bypass".into(),
                forbidden_patterns: vec![],
                origin: crate::models::GuardrailOrigin::HumanLocked,
                supersedes: vec![],
                created_at: "2026-01-01T00:00:00Z".into(),
                updated_at: "2026-01-01T00:00:00Z".into(),
            },
            crate::models::ArchGuardrail {
                id: "gr-hub".into(),
                title: "Hub Guardrail".into(),
                why_it_matters: "High-degree hub".into(),
                path: "src/hub.rs".into(),
                symbols: vec![],
                scope: None,
                when_to_use: "Always".into(),
                anti_pattern: "None".into(),
                forbidden_patterns: vec![],
                origin: crate::models::GuardrailOrigin::HumanLocked,
                supersedes: vec![],
                created_at: "2026-01-01T00:00:00Z".into(),
                updated_at: "2026-01-01T00:00:00Z".into(),
            },
        ];

        let make_node = |key: &str, display: Option<&str>, kind: u8, deg: u16, fix: u8| SliceNode {
            path_key: key.into(),
            display_path: display.map(str::to_string),
            node_kind: kind,
            degree: deg,
            pain_fix_90d: fix,
            pain_revert_90d: 0,
            last_fix_title: None,
            top_symbols: vec![],
            line_count: 80,
            exported_symbol_count: 1,
            git_commit_count: 5,
        };

        // Graph indices:
        // 0: src/core.rs (seed)
        // 1: web/src/api.ts (1-hop CROSS_BOUNDARY | DOC_PAIR)
        // 2: src/caller.rs (1-hop IMPORT_IN)
        // 3: src/dep_out.rs (1-hop IMPORT_OUT, bridges to 6: web/src/LockedSibling.ts)
        // 4: tests/core_test.rs (1-hop CROSS_BOUNDARY | TEST_PAIR — must NOT rank 0 in Data)
        // 5: src/store/SubMod.rs (1-hop Rust facade companion submodule of locked src/store.rs)
        // 6: web/src/LockedSibling.ts (2-hop locked sibling with 2nd-hop IMPORT_IN | CROSS_BOUNDARY)
        // 7: src/hub.rs (1-hop degree=25 > MAX_NODE_DEGREE — MUST be circuit-broken in all lenses!)
        let wt = NeuralWtCache {
            version: NEURAL_CACHE_FORMAT_VERSION,
            truncated: false,
            built_at_unix: 1_760_000_000,
            nodes: vec![
                make_node("src/core.rs", None, NODE_KIND_PROD, 6, 0),
                make_node("web/src/api.ts", None, NODE_KIND_PROD, 2, 0),
                make_node("src/caller.rs", None, NODE_KIND_PROD, 2, 0),
                make_node("src/dep_out.rs", None, NODE_KIND_PROD, 3, 0),
                make_node("tests/core_test.rs", None, NODE_KIND_TEST, 2, 0),
                make_node(&index::neural_path_key("src/store/SubMod.rs"), Some("src/store/SubMod.rs"), NODE_KIND_PROD, 2, 0),
                make_node(&index::neural_path_key("web/src/LockedSibling.ts"), Some("web/src/LockedSibling.ts"), NODE_KIND_PROD, 2, 0),
                make_node("src/hub.rs", None, NODE_KIND_PROD, 25, 5),
            ],
            adj: vec![
                vec![
                    SliceEdge { target: 1, kind_mask: EDGE_CROSS_BOUNDARY | EDGE_DOC_PAIR, co_cnt: 0, cos_bp: 0 },
                    SliceEdge { target: 2, kind_mask: EDGE_IMPORT_IN, co_cnt: 0, cos_bp: 0 },
                    SliceEdge { target: 3, kind_mask: EDGE_IMPORT_OUT, co_cnt: 0, cos_bp: 0 },
                    SliceEdge { target: 4, kind_mask: EDGE_CROSS_BOUNDARY | EDGE_TEST_PAIR, co_cnt: 0, cos_bp: 0 },
                    SliceEdge { target: 5, kind_mask: EDGE_IMPORT_OUT, co_cnt: 0, cos_bp: 0 },
                    SliceEdge { target: 7, kind_mask: EDGE_IMPORT_IN | EDGE_TEST_PAIR, co_cnt: 0, cos_bp: 0 },
                ],
                vec![],
                vec![],
                // 2-hop bridge `src/dep_out.rs` -> `web/src/LockedSibling.ts` carrying IMPORT_IN | CROSS_BOUNDARY
                vec![SliceEdge { target: 6, kind_mask: EDGE_IMPORT_IN | EDGE_CROSS_BOUNDARY, co_cnt: 0, cos_bp: 0 }],
                vec![],
                vec![],
                vec![],
                vec![],
            ],
        };

        let hist = NeuralHistCache {
            version: NEURAL_CACHE_FORMAT_VERSION,
            head_oid: "1111111111111111111111111111111111111111".into(),
            built_at_unix: 1_760_000_000,
            commits_scanned: 10,
            is_shallow: false,
            nodes: vec![
                make_node("src/core.rs", None, NODE_KIND_PROD, 2, 0),
                make_node("src/cochange.rs", None, NODE_KIND_PROD, 1, 0),
                make_node("src/pain_peer.rs", None, NODE_KIND_PROD, 1, 4),
            ],
            adj: vec![
                vec![
                    SliceEdge { target: 1, kind_mask: EDGE_CO_CHANGE, co_cnt: 6, cos_bp: 8000 },
                    SliceEdge { target: 2, kind_mask: EDGE_CO_CHANGE, co_cnt: 3, cos_bp: 5000 },
                ],
                vec![],
                vec![],
            ],
        };

        let truth = NeuralTruthView {
            guardrails: &guardrails,
            causal_veins: &veins,
            node_links: &[],
        };

        // 1. Auto preserves exact tier-first synapse ordering and lexicographical vein ordering
        let mut auto_opts = NeuralSliceOptions::new("src/core.rs", SliceToolMode::Auto);
        auto_opts.apply_silence_gate = false;
        let auto_slice = project_neural_slice(&truth, Some(&wt), Some(&hist), &auto_opts);
        assert_eq!(auto_slice.active_lens, SliceLens::Data); // auto-routed because vein-b has Data perspective
        assert_eq!(auto_slice.veins[0].vein_id, "vein-a");
        assert_eq!(auto_slice.synapses[0].path, "src/cochange.rs"); // T1 stays above T3 in Auto
        assert!(auto_slice.synapses.iter().all(|s| s.path != "src/hub.rs"));

        // 2. Explicit Flow forces active_lens=Flow and floats Flow vein `vein-z` past truncation cutoff
        let mut flow_opts = auto_opts.clone();
        flow_opts.active_lens = SliceLens::Flow;
        let flow_slice = project_neural_slice(&truth, Some(&wt), Some(&hist), &flow_opts);
        assert_eq!(flow_slice.active_lens, SliceLens::Flow);
        assert_eq!(flow_slice.veins[0].vein_id, "vein-z");
        assert_eq!(flow_slice.synapses[0].path, "src/cochange.rs"); // tier-first preserved

        // 3. Explicit Data floats 1-hop DOC_PAIR/non-test CROSS_BOUNDARY above 2-hop CROSS_BOUNDARY & TEST_PAIR
        let mut data_opts = auto_opts.clone();
        data_opts.active_lens = SliceLens::Data;
        let data_slice = project_neural_slice(&truth, Some(&wt), Some(&hist), &data_opts);
        assert_eq!(data_slice.active_lens, SliceLens::Data);
        assert_eq!(data_slice.veins[0].vein_id, "vein-b");
        assert_eq!(data_slice.veins[1].vein_id, "vein-c");
        assert_eq!(data_slice.synapses[0].path, "web/src/api.ts");
        let idx_api = data_slice.synapses.iter().position(|s| s.path == "web/src/api.ts").unwrap();
        let idx_test = data_slice.synapses.iter().position(|s| s.path == "tests/core_test.rs").unwrap();
        let idx_2hop = data_slice.synapses.iter().position(|s| s.path == "web/src/LockedSibling.ts").unwrap();
        assert!(idx_api < idx_2hop, "1-hop Data edge must outrank 2-hop cross-boundary bridge");
        assert!(idx_api < idx_test, "pure CROSS_BOUNDARY|TEST_PAIR must not tie rank-0 Data edge");
        assert_ne!(auto_slice.slice_hash, data_slice.slice_hash);
        assert!(data_slice.synapses.iter().all(|s| s.path != "src/hub.rs"));

        // 4. Explicit Deps ranks 1-hop IMPORT_IN > 1-hop IMPORT_OUT > 2-hop sibling (even if 2nd hop is IMPORT_IN)
        let mut deps_opts = auto_opts.clone();
        deps_opts.active_lens = SliceLens::Deps;
        let deps_slice = project_neural_slice(&truth, Some(&wt), Some(&hist), &deps_opts);
        assert_eq!(deps_slice.active_lens, SliceLens::Deps);
        assert_eq!(deps_slice.veins[0].vein_id, "vein-a");
        assert_eq!(deps_slice.synapses[0].path, "src/caller.rs");
        let idx_in = deps_slice.synapses.iter().position(|s| s.path == "src/caller.rs").unwrap();
        let idx_out = deps_slice.synapses.iter().position(|s| s.path == "src/dep_out.rs").unwrap();
        let idx_sib = deps_slice.synapses.iter().position(|s| s.path == "web/src/LockedSibling.ts").unwrap();
        assert!(idx_in < idx_out && idx_out < idx_sib, "Deps must rank 1-hop IMPORT_IN > IMPORT_OUT > 2-hop");
        assert!(deps_slice.synapses.iter().all(|s| s.path != "src/hub.rs"));

        // 5. Explicit Risk tiers: 1-hop pain/guardrail (incl. facade submodule) > 2-hop locked bridge > TEST_PAIR > ordinary
        let mut risk_opts = auto_opts.clone();
        risk_opts.active_lens = SliceLens::Risk;
        let risk_slice = project_neural_slice(&truth, Some(&wt), Some(&hist), &risk_opts);
        assert_eq!(risk_slice.active_lens, SliceLens::Risk);
        let idx_pain = risk_slice.synapses.iter().position(|s| s.path == "src/pain_peer.rs").unwrap();
        let idx_facade = risk_slice.synapses.iter().position(|s| s.path == "src/store/SubMod.rs").unwrap();
        let idx_bridge = risk_slice.synapses.iter().position(|s| s.path == "web/src/LockedSibling.ts").unwrap();
        let idx_test_r = risk_slice.synapses.iter().position(|s| s.path == "tests/core_test.rs").unwrap();
        let idx_plain = risk_slice.synapses.iter().position(|s| s.path == "src/cochange.rs").unwrap();
        assert!(idx_pain < idx_bridge && idx_facade < idx_bridge, "1-hop pain & facade-locked anchor must outrank 2-hop bridge");
        assert!(idx_bridge < idx_test_r && idx_test_r < idx_plain, "2-hop bridge > TEST_PAIR > ordinary neighbor");
        assert!(risk_slice.synapses.iter().all(|s| s.path != "src/hub.rs"), "Hub circuit breaker must never be bypassed in Risk");
    }

    #[test]
    #[ignore = "Manual Windows Release P95 micro-benchmark for 1,500-node JSON cache format gate"]
    fn bench_1500_nodes_json_parse_p95() {
        let n_nodes = 1_500usize;
        let mut nodes = Vec::with_capacity(n_nodes);
        let mut adj = Vec::with_capacity(n_nodes);
        for i in 0..n_nodes {
            let dir = format!("crates/mod_{:02}/src", i % 25);
            let k = format!("{}/component_{:04}.rs", dir, i);
            let is_pain = i % 18 == 0;
            nodes.push(SliceNode {
                path_key: k,
                display_path: None,
                node_kind: if i % 7 == 0 {
                    NODE_KIND_TEST
                } else {
                    NODE_KIND_PROD
                },
                degree: 6,
                pain_fix_90d: if is_pain { 4 } else { 0 },
                pain_revert_90d: if is_pain && i % 36 == 0 { 1 } else { 0 },
                last_fix_title: if is_pain {
                    Some("fix race condition on lock".to_string())
                } else {
                    None
                },
                top_symbols: vec![
                    format!("handle_item_{}", i),
                    format!("build_state_{}", i),
                    format!("validate_{}", i),
                ],
                line_count: 180 + (i as u32 % 400),
                exported_symbol_count: 6,
                git_commit_count: (i % 15) as u16,
            });
            let mut edges = Vec::with_capacity(6);
            for off in 1..=6usize {
                let target = ((i + off * 7) % n_nodes) as u32;
                edges.push(SliceEdge {
                    target,
                    kind_mask: if off <= 2 {
                        EDGE_IMPORT_IN | EDGE_CO_CHANGE
                    } else if off <= 4 {
                        EDGE_IMPORT_OUT
                    } else {
                        EDGE_CO_CHANGE | EDGE_CROSS_BOUNDARY
                    },
                    co_cnt: if off <= 2 || off > 4 { 4 } else { 0 },
                    cos_bp: if off <= 2 || off > 4 { 6250 } else { 0 },
                });
            }
            adj.push(edges);
        }

        let wt = NeuralWtCache {
            version: NEURAL_CACHE_FORMAT_VERSION,
            truncated: false,
            built_at_unix: 1_760_000_000,
            nodes,
            adj,
        };
        let json_bytes = serde_json::to_vec(&wt).expect("serialize 1500-node cache");
        println!(
            "1500-node compact JSON size: {} bytes ({:.1} KiB)",
            json_bytes.len(),
            json_bytes.len() as f64 / 1024.0
        );

        for _ in 0..5 {
            let parsed: NeuralWtCache = serde_json::from_slice(&json_bytes).unwrap();
            assert_eq!(parsed.nodes.len(), n_nodes);
        }

        let runs = 50usize;
        let mut times_us = Vec::with_capacity(runs);
        for _ in 0..runs {
            let t0 = Instant::now();
            let parsed: NeuralWtCache = serde_json::from_slice(&json_bytes).unwrap();
            let elapsed = t0.elapsed().as_micros();
            std::hint::black_box(&parsed);
            times_us.push(elapsed);
        }
        times_us.sort_unstable();
        let p50_ms = times_us[runs / 2] as f64 / 1000.0;
        let p95_ms = times_us[(runs * 95) / 100] as f64 / 1000.0;
        let min_ms = times_us[0] as f64 / 1000.0;
        println!(
            "1500-node JSON parse (Release, {} runs): min={:.3}ms, P50={:.3}ms, P95={:.3}ms (gate <= 4.5ms)",
            runs, min_ms, p50_ms, p95_ms
        );
    }
}
