use crate::cli_args_work::{
    LinkAction, NodeAction, ReviewAction, StageAction, SubCanvasAction, TodoAction,
};
use ambervein_core::DEFAULT_COS_MIN_BP;
use clap::{Parser, Subcommand};
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "ambervein-cli",
    version,
    about = "橙脉 (AmberVein) local-first Project & File Manager CLI + MCP Server"
)]
pub(crate) struct Cli {
    /// Path to JSON store file (default: data/ambervein_store.json or $AMBERVEIN_STORE_PATH)
    #[arg(long, global = true)]
    pub(crate) store: Option<PathBuf>,

    /// Output compact JSON for scripting & AI agents
    #[arg(long, global = true)]
    pub(crate) json: bool,

    #[command(subcommand)]
    pub(crate) command: Commands,
}

#[derive(Subcommand)]
pub(crate) enum Commands {
    /// Start stdio Model Context Protocol (MCP) server for AI agents (Claude Code / Cursor / Windsurf / Antigravity / Orca)
    Mcp,
    /// Manage projects, templates, custom fields, and ledger export
    Project {
        #[command(subcommand)]
        action: ProjectAction,
    },
    /// Manage todos attached to files or stages
    Todo {
        #[command(subcommand)]
        action: Box<TodoAction>,
    },
    /// Manage business stages
    Stage {
        #[command(subcommand)]
        action: StageAction,
    },
    /// Manage review records
    Review {
        #[command(subcommand)]
        action: ReviewAction,
    },
    /// Manage file notes, stage links, aliases, colors, triage, version finals, and logical nodes
    Node {
        #[command(subcommand)]
        action: NodeAction,
    },
    /// Manage cross-branch semantic links between nodes
    Link {
        #[command(subcommand)]
        action: LinkAction,
    },
    /// Manage focused sub-canvases pinned to specific folders/groups
    SubCanvas {
        #[command(subcommand)]
        action: SubCanvasAction,
    },
    /// Inspect Git working-tree status, read file diffs, or safely revert tracked files
    Git {
        #[command(subcommand)]
        action: GitAction,
    },
    /// Manage high-risk Architecture Guardrails with zero-token freshness checks
    Guardrail {
        #[command(subcommand)]
        action: GuardrailAction,
    },
    /// Manage declarative Causal Veins (5 layout archetypes + zero-token L1/L2 context engine)
    Vein {
        #[command(subcommand)]
        action: VeinAction,
    },
    /// Build offline Agent Context Graph caches in OS-isolated `runtime_cache_dir()`
    Neural {
        #[command(subcommand)]
        action: NeuralAction,
    },
}

#[derive(Subcommand)]
pub(crate) enum NeuralAction {
    /// Build OS-isolated offline Agent Context Graph caches (`hist-*` and `wt-*`)
    Build {
        /// Registered project id or name (optional when `--repo` is provided)
        project: Option<String>,
        /// Zero-ledger repository path to build offline caches without opening `ambervein_store.json`
        #[arg(long)]
        repo: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
pub(crate) enum VeinAction {
    /// List evaluated causal veins for a project with zero-token freshness status
    List {
        project: String,
        /// Optional perspective filter: flow | data | deps
        #[arg(long)]
        perspective: Option<String>,
    },
    /// Get a single evaluated causal vein and its L2 Markdown detail card
    Get { project: String, vein_id: String },
    /// Create a new causal vein
    Add {
        project: String,
        #[arg(long)]
        title: String,
        #[arg(long)]
        title_alias: Option<String>,
        /// Layout archetype: logic | bilateral | vertical_axis | horizontal_axis | fishbone
        #[arg(long)]
        layout: String,
        /// Optional architectural perspective: flow | data | deps
        #[arg(long)]
        perspective: Option<String>,
        #[arg(long, default_value = "")]
        rationale: String,
        #[arg(long)]
        rationale_alias: Option<String>,
        /// JSON array of CausalVeinNode objects for the ordered spine
        #[arg(long = "spine-json")]
        spine_json: String,
        /// Optional JSON array of CausalVeinCrossLink objects
        #[arg(long = "cross-links-json")]
        cross_links_json: Option<String>,
        #[arg(long)]
        color: Option<String>,
        /// Exclude from L1 global IDE hot index (default: pinned)
        #[arg(long)]
        unpinned: bool,
        /// Mark actor as AI/Agent instead of Human (leaves vein unlocked)
        #[arg(long)]
        ai: bool,
    },
    /// Update an existing causal vein
    Update {
        project: String,
        vein_id: String,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        title_alias: Option<String>,
        #[arg(long)]
        clear_title_alias: bool,
        #[arg(long)]
        layout: Option<String>,
        /// Optional architectural perspective: flow | data | deps (pass "" to clear)
        #[arg(long)]
        perspective: Option<String>,
        #[arg(long)]
        clear_perspective: bool,
        #[arg(long)]
        rationale: Option<String>,
        #[arg(long)]
        rationale_alias: Option<String>,
        #[arg(long)]
        clear_rationale_alias: bool,
        #[arg(long = "spine-json")]
        spine_json: Option<String>,
        #[arg(long = "cross-links-json")]
        cross_links_json: Option<String>,
        #[arg(long)]
        color: Option<String>,
        #[arg(long)]
        clear_color: bool,
        #[arg(long)]
        pin: bool,
        #[arg(long)]
        unpin: bool,
        #[arg(long)]
        ai: bool,
    },
    /// Delete a causal vein
    Delete {
        project: String,
        vein_id: String,
        #[arg(long)]
        ai: bool,
    },
    /// Fast `<15ms` hook slice lookup or zero-ledger `--explain` white-box verification
    Match {
        /// Project id or name (optional when `--repo` is supplied with `--explain`)
        project: Option<String>,
        /// Target file/directory path (relative or absolute inside project root)
        #[arg(long = "path")]
        path_flag: Option<String>,
        /// Positional target file/directory path (alternative to --path)
        path_pos: Option<String>,
        /// Read PreToolUse hook JSON from stdin (extracts path, session_id & tool_name; zero jq)
        #[arg(long = "hook-stdin", conflicts_with_all = ["path_flag", "path_pos"])]
        hook_stdin: bool,
        /// Optional session dedup file recording sliding refractory namespaces
        #[arg(long = "seen-file")]
        seen_file: Option<PathBuf>,
        /// Max characters for legacy L2 card_markdown (default: 2400)
        #[arg(long = "max-chars", default_value_t = 2400)]
        max_chars: usize,
        /// Hook tool mode (`auto` | `read` | `edit`; Read=220 tok & Slot0=0, Edit=250 tok & depth>=2)
        #[arg(long = "tool-mode", default_value = "auto")]
        tool_mode: String,
        /// Multi-lens projection focus for `--explain` (`auto` | `flow` | `data` | `deps` | `risk`)
        #[arg(long = "lens")]
        lens: Option<String>,
        /// White-box verification mode: prints NeuralSliceIR evidence, silence gate & `@AV-SLICE v1`
        #[arg(long)]
        explain: bool,
        /// Zero-ledger repository root for `--explain` (no `ambervein_store.json` required)
        #[arg(long)]
        repo: Option<PathBuf>,
        /// Minimum co-change cosine basis points (`0..=10000`, default 4000 = 0.40; try 5500 for 0.55)
        #[arg(long = "cos-min-bp", default_value_t = DEFAULT_COS_MIN_BP)]
        cos_min_bp: u16,
    },
    /// Compute deterministic 1-2 hop downstream impact radius for seed paths
    Impact {
        project: String,
        /// One or more seed relative or project-rooted paths
        #[arg(long = "paths", num_args = 1.., required = true)]
        paths: Vec<String>,
        /// Max downstream hops (1 or 2, default: 2)
        #[arg(long = "max-hops", default_value_t = 2)]
        max_hops: u8,
    },
}

#[derive(Subcommand)]
pub(crate) enum GuardrailAction {
    /// List evaluated guardrails and print the compact guardrail card
    List {
        project: String,
        #[arg(long)]
        scope: Option<String>,
        #[arg(long)]
        keyword: Option<String>,
        /// Print only the compact markdown guardrail card
        #[arg(long)]
        card: bool,
    },
    /// Register a new architectural guardrail
    Add {
        project: String,
        #[arg(long)]
        title: String,
        #[arg(long)]
        why: String,
        #[arg(long)]
        path: String,
        /// Optional repeatable key symbols/anchors verified by Rust
        #[arg(long = "symbol")]
        symbols: Vec<String>,
        #[arg(long)]
        scope: Option<String>,
        #[arg(long)]
        when: String,
        #[arg(long)]
        anti: String,
        /// Optional repeatable literal or `re:<regex>` forbidden patterns scanned on Git diff `+` lines
        #[arg(long = "forbidden-pattern")]
        forbidden_patterns: Vec<String>,
        /// Optional repeatable old guardrail IDs superseded by this guardrail
        #[arg(long = "supersedes")]
        supersedes: Vec<String>,
        /// Mark as ai_discovered instead of human_locked
        #[arg(long)]
        ai: bool,
    },
    /// Update an existing architectural guardrail
    Update {
        project: String,
        guardrail_id: String,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        why: Option<String>,
        #[arg(long)]
        path: Option<String>,
        #[arg(long = "symbol")]
        symbols: Option<Vec<String>>,
        /// Pass empty string "" to reset scope to global
        #[arg(long)]
        scope: Option<String>,
        #[arg(long)]
        when: Option<String>,
        #[arg(long)]
        anti: Option<String>,
        #[arg(long = "forbidden-pattern")]
        forbidden_patterns: Option<Vec<String>>,
        #[arg(long = "supersedes")]
        supersedes: Option<Vec<String>>,
    },
    /// Batch-purge all expired (physical STALE) guardrails, unlock-free (Human)
    PurgeStale { project: String },
    /// Compile and sync verified Architecture Guardrails, Causal Veins (L1/L2), & Core Logic Map to IDE native rule files (Cursor / CLAUDE.md / AGENTS.md / GEMINI.md / .agents/rules)
    Sync {
        project: String,
        /// Repeatable target hosts: cursor | claude_md | agents_md | gemini_md | agents_rules (omit to reuse saved targets)
        #[arg(long = "target")]
        targets: Vec<String>,
        /// Git pollution governance: local_exclude (default) | team_shared
        #[arg(long)]
        git_mode: Option<String>,
        /// Also include AI-discovered (unapproved) Fresh guardrails tagged `[Pending Review]`
        #[arg(long)]
        include_pending: bool,
        /// Omit the verified Core Logic Map / Causal Veins L1 section (compile guardrails only)
        #[arg(long)]
        no_logic_map: bool,
        /// Re-enable the verified Core Logic Map / Causal Veins L1 section if previously disabled
        #[arg(long)]
        with_logic_map: bool,
        /// Preview planned file paths & diffs without writing to disk
        #[arg(long)]
        dry_run: bool,
    },
    /// Remove all AmberVein-managed IDE rule files/blocks and disable IDE sync (zero residue)
    UninstallSync { project: String },
    /// Run 4-level Git Diff Architecture Guardrail audit (L1 symbol / L2 forbidden pattern / L3 anchor touch / L4 cross-scope)
    Audit {
        project: String,
        /// Audit staged changes (`git diff --cached`) instead of full working tree
        #[arg(long)]
        staged: bool,
        /// Optional Git commit hash to audit instead of working tree
        #[arg(long)]
        commit: Option<String>,
        /// Exit with code 2 if any finding meets or exceeds severity: critical | high | warning | info
        #[arg(long)]
        fail_on: Option<String>,
        /// Silent end-of-turn Stop Hook mode: 0 bytes output when all clear; emits a 1-line heads-up only on blocking/L3/stale/pending proposals (fail-open, exit 0)
        #[arg(long)]
        stop_hook: bool,
        /// Optional output locale for `--stop-hook` ('en' | 'zh-CN'; defaults to project alias_language)
        #[arg(long)]
        locale: Option<String>,
    },
    /// Cold-start read-only static pre-screener returning Top 8-12 candidate core anchors (import fan-in / Git churn / entry symbols)
    Discover {
        project: String,
        /// Max candidate anchors to return (1-12, default: 10)
        #[arg(long, default_value_t = 10)]
        limit: usize,
        /// Include files already covered by existing guardrails
        #[arg(long)]
        include_guarded: bool,
        /// Optional locale for the generated AI cold-start prompt ('en' | 'zh-CN')
        #[arg(long)]
        locale: Option<String>,
    },
    /// Delete an architectural guardrail
    Delete { project: String, guardrail_id: String },
    /// Lock an architectural guardrail (`human_locked`)
    Lock { project: String, guardrail_id: String },
    /// Unlock an architectural guardrail back to `ai_discovered`
    Unlock { project: String, guardrail_id: String },
    /// List queued guardrail proposals from `guardrail_inbox.json`
    Proposals {
        project: String,
        /// Include already approved/rejected proposals
        #[arg(long)]
        all: bool,
    },
    /// Approve a queued guardrail proposal (`grp-*`) into a `human_locked` guardrail (Human only)
    Approve {
        project: String,
        proposal_id: String,
        /// Optional override title
        #[arg(long)]
        title: Option<String>,
        /// Optional override symbols
        #[arg(long = "symbol")]
        symbols: Option<Vec<String>>,
        /// Optional override forbidden patterns
        #[arg(long = "forbidden-pattern")]
        forbidden_patterns: Option<Vec<String>>,
    },
    /// Reject a queued guardrail proposal (`grp-*`) (Human only)
    Reject {
        project: String,
        proposal_id: String,
        #[arg(long)]
        note: Option<String>,
    },
}

#[derive(Subcommand)]
pub(crate) enum GitAction {
    /// Inspect live Git status, diff stats, directory counts, and locked-node violations
    Status { project: String },
    /// Read unified diff for a specific file relative to the project root
    Diff { project: String, path: String },
    /// Read read-only Git commit history scoped to the project root
    Log {
        project: String,
        #[arg(long)]
        limit: Option<usize>,
    },
    /// Read metadata, file stats, and unified diff for a specific commit hash
    CommitDiff { project: String, hash: String },
    /// Safely revert a Git-tracked file back to HEAD (blocks untracked files)
    Revert { project: String, path: String },
}

#[derive(Subcommand)]
pub(crate) enum ProjectAction {
    /// List all managed projects with summary counts
    List,
    /// Get full project metadata (stages, todos, reviews, links, sub-canvases) without scanning disk
    Get { project: String },
    /// List built-in project templates
    Templates {
        /// Optional UI locale (e.g. 'en', 'zh-CN')
        #[arg(long)]
        locale: Option<String>,
    },
    /// Register a new local project
    Create {
        #[arg(long)]
        name: String,
        #[arg(long)]
        root: String,
        #[arg(long, default_value = "software_dev")]
        template: String,
        #[arg(long, default_value = "")]
        description: String,
        /// Optional UI locale for initial default stages/fields (e.g. 'en', 'zh-CN')
        #[arg(long)]
        locale: Option<String>,
        /// Optional explicit semantic alias language override (e.g. 'en', 'zh-CN')
        #[arg(long = "alias-language")]
        alias_language: Option<String>,
    },
    /// Reorder projects in the sidebar/store by ID
    Reorder {
        #[arg(required = true)]
        project_ids: Vec<String>,
    },
    /// Set or replace custom ledger fields (KEY=VALUE pairs)
    Fields {
        project: String,
        /// Key=Value pairs to set (use KEY= with empty value to remove when merging)
        #[arg(long = "set", value_name = "KEY=VALUE")]
        sets: Vec<String>,
        /// Replace all existing custom fields instead of merging
        #[arg(long)]
        replace: bool,
    },
    /// Export stages and todos as UTF-8 BOM CSV ledger
    ExportCsv {
        project: String,
        /// Optional output file path (prints to stdout if omitted)
        #[arg(long)]
        out: Option<PathBuf>,
        /// Optional locale for CSV headers (e.g. 'en', 'zh-CN')
        #[arg(long)]
        locale: Option<String>,
    },
    /// Enable or disable Git-native `.ambervein/` collaborative storage for a project
    GitSync {
        project: String,
        /// Enable `.ambervein/` mirroring inside the project root directory
        #[arg(long)]
        enable: bool,
        /// Disable `.ambervein/` mirroring (keeps metadata in ambervein_store.json without deleting `.ambervein/`)
        #[arg(long)]
        disable: bool,
    },
    /// Scan a project's local directory into a mind-map tree
    Scan {
        project: String,
        #[arg(long, default_value_t = 5)]
        depth: usize,
        /// Optional app locale fallback for built-in directory aliases (e.g. 'en', 'zh-CN')
        #[arg(long)]
        locale: Option<String>,
    },
    /// Read a text/markdown/code/office file preview inside a project root
    Preview { project: String, path: String },
    /// Audit project hygiene (orphan logical metadata, broken/noisy logic links, stale guardrails, stale causal veins, stale todos/related docs, unpromoted plans)
    Doctor {
        project: String,
        /// Exit with code 2 if any hygiene issue is detected
        #[arg(long)]
        fail_on_issues: bool,
        /// Print an opt-in Git pre-commit hook script combining guardrail audit and hygiene doctor (does not modify .git/hooks)
        #[arg(long)]
        print_pre_commit_hook: bool,
    },
    /// Safely purge orphan logical metadata (never touches disk files, guardrails, links, todos, or reviews)
    PurgeOrphans { project: String },
    /// Set or clear project-level semantic alias language override (omit or pass --clear to follow app locale)
    SetAliasLanguage {
        project: String,
        #[arg(long)]
        language: Option<String>,
        #[arg(long)]
        clear: bool,
    },
}
