#![recursion_limit = "256"]

mod mcp;

use anyhow::{bail, Result};
use clap::{Parser, Subcommand};
use ambervein_core::{
    absolutize_store_path, available_templates_for_locale, evaluate_causal_vein,
    format_vein_detail_card, inspect_git_workspace, read_file_preview, read_git_commit_diff,
    read_git_file_diff, read_git_log, render_pre_commit_hook_template_with_store,
    resolve_cli_binary_info, revert_git_tracked_file, scan_project_tree_with_locale,
    stable_fingerprint_hex, storage_lock::FileLockGuard, truncate_vein_card, AddCausalVeinInput,
    AddGuardrailInput, CausalVeinCrossLink, CausalVeinMatchResult, CausalVeinNode, ChangeActor,
    ClaimTodoInput, GuardrailAuditSeverity, GuardrailAuditTarget, GuardrailOrigin,
    GuardrailRetireKind, IdeGitMode, IdeSyncConfig, IdeSyncTarget, ProjectStore,
    ProposeGuardrailRetireInput, ReleaseTodoInput, ReviewDecision, ReviewLifecycle, StageStatus,
    TodoDispatchMode, TodoEvidenceItem, TodoEvidenceKind, TodoHandoffPackage, TodoPriority,
    TodoReviewExtensions, TodoReviewPin, TodoStatus, TodoVerificationItem, UpdateCausalVeinInput,
    UpdateGuardrailInput, VeinFreshness, VeinLayout, VeinPerspective, VerificationStatus,
};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Parser)]
#[command(
    name = "ambervein-cli",
    version,
    about = "橙脉 (AmberVein) local-first Project & File Manager CLI + MCP Server"
)]
struct Cli {
    /// Path to JSON store file (default: data/ambervein_store.json or $AMBERVEIN_STORE_PATH)
    #[arg(long, global = true)]
    store: Option<PathBuf>,

    /// Output compact JSON for scripting & AI agents
    #[arg(long, global = true)]
    json: bool,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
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
    /// Inspect, acknowledge, confirm, or revert pending human/agent canvas changes
    Change {
        #[command(subcommand)]
        action: ChangeActionCmd,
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
}

#[derive(Subcommand)]
enum VeinAction {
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
    /// Lock a causal vein (`human_locked = true`) so AI cannot modify or delete it
    Lock { project: String, vein_id: String },
    /// Unlock a causal vein (`human_locked = false`, Human only)
    Unlock { project: String, vein_id: String },
    /// Fast zero-scan/zero-git lookup of L2 Causal Veins covering a target path
    Match {
        project: String,
        /// Target file/directory path (relative or absolute inside project root)
        #[arg(long = "path")]
        path_flag: Option<String>,
        /// Positional target file/directory path (alternative to --path)
        path_pos: Option<String>,
        /// Read Claude Code PreToolUse hook JSON from stdin (extracts tool_input.file_path/path & session_id; zero jq required)
        #[arg(long = "hook-stdin", conflicts_with_all = ["path_flag", "path_pos"])]
        hook_stdin: bool,
        /// Optional session dedup file recording emitted vein IDs (one per line)
        #[arg(long = "seen-file")]
        seen_file: Option<PathBuf>,
        /// Max characters for the formatted L2 card_markdown (default: 2400)
        #[arg(long = "max-chars", default_value_t = 2400)]
        max_chars: usize,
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
enum GuardrailAction {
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
    /// Propose non-destructive semantic retirement (`migrated` | `removed`) for a guardrail
    Retire {
        project: String,
        guardrail_id: String,
        /// Retirement kind: migrated | removed
        #[arg(long)]
        kind: String,
        /// New target file/directory path (for migrated)
        #[arg(long)]
        target_path: Option<String>,
        /// Replacement guardrail id (for migrated)
        #[arg(long)]
        replaced_by: Option<String>,
        /// Reason why the old guardrail is retired
        #[arg(long)]
        reason: String,
    },
    /// Dismiss a semantic retirement proposal on a guardrail (Human)
    DismissRetire { project: String, guardrail_id: String },
    /// Batch-purge all expired guardrails (physical STALE + semantic retire proposals), unlock-free (Human)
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
}

#[derive(Subcommand)]
enum GitAction {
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
enum ProjectAction {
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
    /// Safely purge unlocked orphan logical metadata (never touches disk files, human_locked_nodes, guardrails, links, todos, or reviews)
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

#[derive(Subcommand)]
enum TodoAction {
    List {
        project: String,
        #[arg(long)]
        status: Option<String>,
        #[arg(long)]
        stage: Option<String>,
    },
    /// Get a low-token live handoff package for a single todo (context + mechanical metadata + resume prompt)
    Get {
        project: String,
        todo_id: String,
    },
    Add {
        project: String,
        #[arg(long)]
        title: String,
        #[arg(long)]
        node: Option<String>,
        #[arg(long)]
        stage: Option<String>,
        #[arg(long, default_value = "medium")]
        priority: String,
        #[arg(long, default_value = "Unassigned")]
        assignee: String,
        #[arg(long)]
        start: Option<String>,
        #[arg(long)]
        due: Option<String>,
        #[arg(long)]
        tags: Vec<String>,
        /// Compact <=120-char 3-line handoff telegram (共识：/不做：/断点：)
        #[arg(long)]
        context: Option<String>,
        /// Optional Git commit hash (short or full hex) to associate with this todo
        #[arg(long)]
        commit: Option<String>,
        /// Optional bound living plan / final review id (`rev-...`)
        #[arg(long = "review-id")]
        review_id: Option<String>,
        /// AI dispatch mode: manual | open_for_ai | assigned_to_ai
        #[arg(long = "dispatch-mode")]
        dispatch_mode: Option<String>,
        /// Optional repeatable documentation/spec relative paths linked to this todo
        #[arg(long = "related-doc")]
        related_docs: Vec<String>,
        /// Optional JSON array of TodoVerificationItem objects (O3)
        #[arg(long = "verification-json")]
        verification_json: Option<String>,
        /// Optional JSON array of TodoReviewPin objects (O4-Full)
        #[arg(long = "review-pins-json")]
        review_pins_json: Option<String>,
        /// Optional repeatable review pin shorthand `TARGET::COMMENT`
        #[arg(long = "pin", value_name = "TARGET::COMMENT")]
        pins: Vec<String>,
        /// Optional JSON array of TodoEvidenceItem objects (O5)
        #[arg(long = "evidences-json")]
        evidences_json: Option<String>,
        /// Optional repeatable local relative path shorthand for evidence artifacts
        #[arg(long = "evidence", value_name = "PATH")]
        evidences: Vec<String>,
    },
    Update {
        project: String,
        todo_id: String,
        #[arg(long)]
        status: Option<String>,
        #[arg(long)]
        priority: Option<String>,
        #[arg(long)]
        assignee: Option<String>,
        #[arg(long)]
        title: Option<String>,
        /// Relocate bound node relative path
        #[arg(long)]
        node: Option<String>,
        #[arg(long)]
        start: Option<String>,
        #[arg(long)]
        due: Option<String>,
        #[arg(long)]
        stage: Option<String>,
        /// Compact <=120-char 3-line handoff telegram (共识：/不做：/断点：)
        #[arg(long)]
        context: Option<String>,
        /// Optional Git commit hash (short or full hex) to bind to this todo
        #[arg(long)]
        commit: Option<String>,
        /// Bind or switch the linked living plan / review id (`rev-...`)
        #[arg(long = "review-id")]
        review_id: Option<String>,
        /// AI dispatch mode: manual | open_for_ai | assigned_to_ai
        #[arg(long = "dispatch-mode")]
        dispatch_mode: Option<String>,
        /// Set or update the worktree/git branch recorded on this todo
        #[arg(long = "worktree-branch")]
        worktree_branch: Option<String>,
        /// Optional repeatable documentation/spec relative paths linked to this todo
        #[arg(long = "related-doc")]
        related_docs: Option<Vec<String>>,
        /// Clear all related_docs on this todo
        #[arg(long)]
        clear_related_docs: bool,
        /// Optional JSON array replacing verification_matrix (omit to leave unchanged)
        #[arg(long = "verification-json")]
        verification_json: Option<String>,
        /// Clear all verification_matrix items on this todo
        #[arg(long)]
        clear_verification: bool,
        /// Optional JSON array replacing review_pins (omit to leave unchanged)
        #[arg(long = "review-pins-json")]
        review_pins_json: Option<String>,
        /// Clear all review_pins on this todo
        #[arg(long)]
        clear_pins: bool,
        /// Optional JSON array replacing evidences (omit to leave unchanged)
        #[arg(long = "evidences-json")]
        evidences_json: Option<String>,
        /// Clear all evidences on this todo
        #[arg(long)]
        clear_evidences: bool,
        /// Optional repeatable pin IDs to mark resolved without overwriting other pins
        #[arg(long = "resolve-pin", value_name = "PIN_ID")]
        resolve_pins: Vec<String>,
        #[arg(long)]
        clear_start: bool,
        /// Clear bound node_path
        #[arg(long)]
        clear_node: bool,
        #[arg(long)]
        clear_due: bool,
        #[arg(long)]
        clear_stage: bool,
        /// Clear the todo's handoff context
        #[arg(long)]
        clear_context: bool,
        /// Clear the todo's linked Git commit hash
        #[arg(long)]
        clear_commit: bool,
        /// Unlink the bound living plan / review id
        #[arg(long)]
        clear_review: bool,
        /// Clear worktree_branch
        #[arg(long)]
        clear_worktree_branch: bool,
    },
    /// List AI-claimable todos and currently occupied in_progress node paths
    Claimable {
        project: String,
        /// Optional agent label to filter assigned_to_ai todos
        #[arg(long)]
        agent: Option<String>,
        /// Optional tag filter
        #[arg(long)]
        tag: Option<String>,
        /// Exclude todos whose node_path overlaps with an active in_progress todo
        #[arg(long)]
        exclude_conflicts: bool,
    },
    /// Atomically claim a specific todo or auto-pick the highest-priority non-conflicting open todo
    Claim {
        project: String,
        /// Specific todo id to claim (omit to auto-pick)
        #[arg(long)]
        todo_id: Option<String>,
        /// Agent identity label recorded in claimed_by
        #[arg(long)]
        agent: String,
        /// Optional Git worktree or branch name (auto-detected from HEAD if omitted)
        #[arg(long)]
        branch: Option<String>,
        /// Optional tag filter when auto-picking
        #[arg(long)]
        tag: Option<String>,
        /// Allow auto-picking a todo whose node_path overlaps an active in_progress todo
        #[arg(long)]
        allow_path_conflict: bool,
        /// Force claim / takeover even if already claimed or manual/assigned to another agent
        #[arg(long)]
        force: bool,
    },
    /// Release a claimed todo back to todo status
    Release {
        project: String,
        todo_id: String,
        /// Agent label requesting release (must match claimed_by unless --force is passed)
        #[arg(long)]
        agent: Option<String>,
        /// Optional updated handoff breakpoint context
        #[arg(long)]
        context: Option<String>,
        /// Force release regardless of current claimed_by owner
        #[arg(long)]
        force: bool,
    },
    Delete {
        project: String,
        todo_id: String,
    },
}

#[derive(Subcommand)]
enum StageAction {
    List {
        project: String,
    },
    Add {
        project: String,
        #[arg(long)]
        name: String,
        #[arg(long)]
        status: Option<String>,
        #[arg(long)]
        progress: Option<u8>,
        #[arg(long)]
        owner: Option<String>,
        #[arg(long)]
        start: Option<String>,
        #[arg(long)]
        due: Option<String>,
        #[arg(long)]
        color: Option<String>,
    },
    Update {
        project: String,
        stage_id: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        status: Option<String>,
        #[arg(long)]
        progress: Option<u8>,
        #[arg(long)]
        owner: Option<String>,
        #[arg(long)]
        start: Option<String>,
        #[arg(long)]
        due: Option<String>,
        #[arg(long)]
        color: Option<String>,
        #[arg(long)]
        clear_start: bool,
        #[arg(long)]
        clear_due: bool,
    },
}

#[derive(Subcommand)]
enum ReviewAction {
    List {
        project: String,
        /// Optional lifecycle filter (plan | final)
        #[arg(long)]
        lifecycle: Option<String>,
    },
    Add {
        project: String,
        #[arg(long)]
        title: String,
        #[arg(long)]
        conclusion: String,
        #[arg(long)]
        stage: Option<String>,
        #[arg(long)]
        node: Option<String>,
        #[arg(long)]
        participants: Vec<String>,
        #[arg(long, default_value = "approved")]
        decision: String,
        /// Lifecycle phase: `plan` (active living spec) or `final` (published review)
        #[arg(long, default_value = "final")]
        lifecycle: String,
        #[arg(long)]
        category: Option<String>,
        #[arg(long)]
        tag: Vec<String>,
        /// Optional Git commit hash (omit to auto-capture HEAD for final; pass "" to leave unlinked)
        #[arg(long)]
        commit_hash: Option<String>,
    },
    /// Update an existing review's content, lifecycle, category, tags, and/or linked commit hash
    Update {
        project: String,
        review_id: String,
        #[arg(long)]
        category: Option<String>,
        #[arg(long)]
        tag: Vec<String>,
        /// Explicitly clear all tags on this review
        #[arg(long)]
        clear_tags: bool,
        /// Bind or change linked Git commit hash
        #[arg(long)]
        commit_hash: Option<String>,
        /// Explicitly unlink commit hash
        #[arg(long)]
        clear_commit: bool,
        /// Revise review title
        #[arg(long)]
        title: Option<String>,
        /// Revise review conclusion body
        #[arg(long)]
        conclusion: Option<String>,
        /// Revise review decision (pending / approved / changes_requested)
        #[arg(long)]
        decision: Option<String>,
        /// Transition review lifecycle (plan | final)
        #[arg(long)]
        lifecycle: Option<String>,
    },
}

#[derive(Subcommand)]
enum NodeAction {
    Note {
        project: String,
        path: String,
        note: String,
    },
    LinkStage {
        project: String,
        path: String,
        /// Business stage ID to bind (omit or pass --clear to unbind)
        stage_id: Option<String>,
        #[arg(long)]
        clear: bool,
    },
    MarkFinal {
        project: String,
        group_key: String,
        path: String,
    },
    Alias {
        project: String,
        path: String,
        alias: String,
    },
    /// Set or clear a custom highlight color hex tag (e.g. #f59e0b)
    Color {
        project: String,
        path: String,
        color: Option<String>,
    },
    /// Set or clear asset triage status ("keep" | "reject"; omit to clear)
    Triage {
        project: String,
        path: String,
        status: Option<String>,
    },
    Move {
        project: String,
        path: String,
        target_parent: String,
        #[arg(long)]
        reason: Option<String>,
    },
    Add {
        project: String,
        parent_path: String,
        name: String,
        #[arg(long)]
        alias: Option<String>,
        #[arg(long)]
        dir: bool,
    },
    Delete {
        project: String,
        path: String,
    },
    /// Set custom sibling order under a parent path (pass empty children to reset to default)
    Reorder {
        project: String,
        /// Parent relative path (empty string for project root)
        #[arg(long, default_value = "")]
        parent_path: String,
        /// Ordered child relative paths (omit to reset to default order)
        children: Vec<String>,
    },
}

#[derive(Subcommand)]
enum LinkAction {
    List {
        project: String,
    },
    Add {
        project: String,
        from_path: String,
        to_path: String,
        #[arg(long, default_value = "")]
        label: String,
        #[arg(long)]
        note: Option<String>,
        #[arg(long)]
        color: Option<String>,
        /// Anchor port on source node: top | right | bottom | left
        #[arg(long)]
        from_port: Option<String>,
        /// Anchor port on target node: top | right | bottom | left
        #[arg(long)]
        to_port: Option<String>,
        /// Doc-Drift Radar watch toggle: auto | watch | mute
        #[arg(long)]
        sync_watch: Option<String>,
    },
    Update {
        project: String,
        link_id: String,
        #[arg(long)]
        label: Option<String>,
        #[arg(long)]
        note: Option<String>,
        #[arg(long)]
        color: Option<String>,
        #[arg(long)]
        from_port: Option<String>,
        #[arg(long)]
        to_port: Option<String>,
        /// Doc-Drift Radar watch toggle: auto | watch | mute
        #[arg(long)]
        sync_watch: Option<String>,
        #[arg(long)]
        swap_direction: bool,
    },
    Delete {
        project: String,
        link_id: String,
    },
}

#[derive(Subcommand)]
enum SubCanvasAction {
    List {
        project: String,
    },
    Add {
        project: String,
        #[arg(long)]
        name: String,
        #[arg(long)]
        root: String,
        #[arg(long)]
        color: Option<String>,
    },
    Rename {
        project: String,
        canvas_id: String,
        #[arg(long)]
        name: String,
    },
    Delete {
        project: String,
        canvas_id: String,
    },
}

#[derive(Subcommand)]
enum ChangeActionCmd {
    List {
        project: String,
    },
    /// Acknowledge and clear a pending change notice without touching disk files
    Ack {
        project: String,
        change_id: String,
    },
    /// Confirm a pending change notice, optionally applying it to disk
    Confirm {
        project: String,
        change_id: String,
        #[arg(long)]
        apply_to_disk: bool,
    },
    /// Revert a pending change notice
    Revert {
        project: String,
        change_id: String,
    },
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let store_path = cli.store.unwrap_or_else(ProjectStore::default_store_path);

    // Fast path for `--hook-stdin`: parse stdin BEFORE opening ProjectStore so empty/unmatched
    // hook payloads never acquire file locks or deserialize the store, and store/lookup errors
    // never block the host agent's Read/Edit tool in non-JSON hook mode.
    if let Commands::Vein {
        action:
            VeinAction::Match {
                ref project,
                hook_stdin: true,
                ref seen_file,
                max_chars,
                ..
            },
    } = cli.command
    {
        const MAX_HOOK_STDIN_BYTES: u64 = 4 * 1024 * 1024;
        let mut raw_bytes = Vec::new();
        let mut limited = std::io::Read::take(std::io::stdin(), MAX_HOOK_STDIN_BYTES);
        let _ = std::io::Read::read_to_end(&mut limited, &mut raw_bytes);
        let raw_text = String::from_utf8_lossy(&raw_bytes);
        if let Some(output) = run_hook_stdin_match(
            &store_path,
            project,
            &raw_text,
            seen_file.as_deref(),
            max_chars,
            cli.json,
        )? {
            println!("{}", output);
        }
        return Ok(());
    }

    let store = ProjectStore::open(store_path)?;

    match cli.command {
        Commands::Mcp => {
            mcp::run_mcp_server(&store)?;
        }
        Commands::Project { action } => match action {
            ProjectAction::List => {
                let list = store.list_summaries();
                print_out(&list, cli.json)?;
            }
            ProjectAction::Get { project } => {
                let p = store.get_project(&project)?;
                print_out(&p, cli.json)?;
            }
            ProjectAction::Templates { locale } => {
                let templates = available_templates_for_locale(locale.as_deref());
                print_out(&templates, cli.json)?;
            }
            ProjectAction::Create {
                name,
                root,
                template,
                description,
                locale,
                alias_language,
            } => {
                let p = store.create_project_with_options(
                    name,
                    root,
                    template,
                    description,
                    locale.as_deref(),
                    alias_language,
                )?;
                print_out(&p, cli.json)?;
            }
            ProjectAction::Reorder { project_ids } => {
                store.reorder_projects(project_ids)?;
                print_out(&serde_json::json!({"ok": true}), cli.json)?;
            }
            ProjectAction::Fields {
                project,
                sets,
                replace,
            } => {
                let mut map: HashMap<String, String> = if replace {
                    HashMap::new()
                } else {
                    store.get_project(&project)?.custom_fields
                };
                for pair in sets {
                    let Some((k, v)) = pair.split_once('=') else {
                        bail!("Invalid --set entry '{}', expected KEY=VALUE", pair);
                    };
                    let key = k.trim().to_string();
                    if key.is_empty() {
                        bail!("Custom field key cannot be empty");
                    }
                    let val = v.trim().to_string();
                    if val.is_empty() {
                        map.remove(&key);
                    } else {
                        map.insert(key, val);
                    }
                }
                let updated = store.update_project_fields(&project, map)?;
                print_out(&updated.custom_fields, cli.json)?;
            }
            ProjectAction::ExportCsv {
                project,
                out,
                locale,
            } => {
                let csv = store.export_ledger_csv_with_locale(&project, locale.as_deref())?;
                if let Some(out_path) = out {
                    std::fs::write(&out_path, csv)?;
                    print_out(
                        &serde_json::json!({ "ok": true, "path": out_path }),
                        cli.json,
                    )?;
                } else {
                    print!("{}", csv);
                }
            }
            ProjectAction::GitSync {
                project,
                enable,
                disable,
            } => {
                if enable == disable {
                    bail!("Please pass exactly one of --enable or --disable");
                }
                let updated = store.set_git_sync(&project, enable)?;
                print_out(
                    &serde_json::json!({
                        "ok": true,
                        "project_id": updated.id,
                        "git_sync_enabled": updated.git_sync_enabled,
                        "root_path": updated.root_path,
                    }),
                    cli.json,
                )?;
            }
            ProjectAction::Scan {
                project,
                depth,
                locale,
            } => {
                let p = store.get_project(&project)?;
                let res = scan_project_tree_with_locale(&p, depth.min(10), locale.as_deref())?;
                print_out(&res, cli.json)?;
            }
            ProjectAction::Preview { project, path } => {
                let p = store.get_project(&project)?;
                let preview = read_file_preview(&p, &path)?;
                print_out(&preview, cli.json)?;
            }
            ProjectAction::Doctor {
                project,
                fail_on_issues,
                print_pre_commit_hook,
            } => {
                if print_pre_commit_hook {
                    let p = store.get_project(&project)?;
                    let (cli_path, cli_exists) = resolve_cli_binary_info();
                    let bin_str = if cli_exists {
                        cli_path.to_string_lossy().to_string()
                    } else {
                        "ambervein-cli".to_string()
                    };
                    let store_str = absolutize_store_path(store.store_path())
                        .to_string_lossy()
                        .to_string();
                    print!(
                        "{}",
                        render_pre_commit_hook_template_with_store(
                            &p.name,
                            &bin_str,
                            Some(&store_str)
                        )
                    );
                } else {
                    let report = store.audit_project_hygiene(&project)?;
                    let total = report.summary.total_issues;
                    print_out(&report, cli.json)?;
                    if fail_on_issues && total > 0 {
                        std::process::exit(2);
                    }
                }
            }
            ProjectAction::PurgeOrphans { project } => {
                let res = store.purge_project_orphans(&project)?;
                print_out(&res, cli.json)?;
            }
            ProjectAction::SetAliasLanguage {
                project,
                language,
                clear,
            } => {
                let opt = if clear {
                    Some(None)
                } else {
                    Some(
                        language
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string),
                    )
                };
                let updated = store.update_project_settings(&project, opt)?;
                print_out(
                    &serde_json::json!({
                        "ok": true,
                        "project_id": updated.id,
                        "alias_language": updated.alias_language,
                    }),
                    cli.json,
                )?;
            }
        },
        Commands::Todo { action } => match *action {
            TodoAction::List {
                project,
                status,
                stage,
            } => {
                let p = store.get_project(&project)?;
                let status_filter = status.as_deref().map(parse_todo_status).transpose()?;
                let filtered: Vec<_> = p
                    .todos
                    .into_iter()
                    .filter(|t| status_filter.as_ref().is_none_or(|st| &t.status == st))
                    .filter(|t| {
                        stage
                            .as_deref()
                            .is_none_or(|sid| t.stage_id.as_deref() == Some(sid))
                    })
                    .collect();
                print_out(&filtered, cli.json)?;
            }
            TodoAction::Get { project, todo_id } => {
                let pkg = store.get_todo_handoff(&project, &todo_id)?;
                if cli.json {
                    print_out(&pkg, true)?;
                } else {
                    println!("{}", format_todo_handoff_human(&pkg));
                }
            }
            TodoAction::Add {
                project,
                title,
                node,
                stage,
                priority,
                assignee,
                start,
                due,
                tags,
                context,
                commit,
                review_id,
                dispatch_mode,
                related_docs,
                verification_json,
                review_pins_json,
                pins,
                evidences_json,
                evidences,
            } => {
                let dm = dispatch_mode
                    .as_deref()
                    .map(parse_dispatch_mode)
                    .transpose()?;
                let verification_matrix: Option<Vec<TodoVerificationItem>> = verification_json
                    .map(|raw| {
                        serde_json::from_str(&raw)
                            .map_err(|e| anyhow::anyhow!("Invalid --verification-json: {}", e))
                    })
                    .transpose()?;
                let mut review_pins: Option<Vec<TodoReviewPin>> = review_pins_json
                    .map(|raw| {
                        serde_json::from_str(&raw)
                            .map_err(|e| anyhow::anyhow!("Invalid --review-pins-json: {}", e))
                    })
                    .transpose()?;
                if !pins.is_empty() {
                    let list = review_pins.get_or_insert_with(Vec::new);
                    for spec in pins {
                        list.push(parse_cli_pin(&spec)?);
                    }
                }
                let mut evidence_items: Option<Vec<TodoEvidenceItem>> = evidences_json
                    .map(|raw| {
                        serde_json::from_str(&raw)
                            .map_err(|e| anyhow::anyhow!("Invalid --evidences-json: {}", e))
                    })
                    .transpose()?;
                if !evidences.is_empty() {
                    let list = evidence_items.get_or_insert_with(Vec::new);
                    for path in evidences {
                        list.push(TodoEvidenceItem {
                            id: String::new(),
                            path,
                            kind: TodoEvidenceKind::Other,
                            label: None,
                            created_at: String::new(),
                        });
                    }
                }
                let item = store.add_todo_extended(
                    &project,
                    title,
                    node,
                    stage,
                    parse_priority(&priority)?,
                    assignee,
                    start,
                    due,
                    tags,
                    context,
                    commit,
                    review_id,
                    dm,
                    related_docs,
                    TodoReviewExtensions {
                        verification_matrix,
                        review_pins,
                        evidences: evidence_items,
                        resolve_pin_ids: None,
                    },
                )?;
                print_out(&item, cli.json)?;
            }
            TodoAction::Update {
                project,
                todo_id,
                status,
                priority,
                assignee,
                title,
                node,
                start,
                due,
                stage,
                context,
                commit,
                review_id,
                dispatch_mode,
                worktree_branch,
                related_docs,
                clear_related_docs,
                verification_json,
                clear_verification,
                review_pins_json,
                clear_pins,
                evidences_json,
                clear_evidences,
                resolve_pins,
                clear_start,
                clear_node,
                clear_due,
                clear_stage,
                clear_context,
                clear_commit,
                clear_review,
                clear_worktree_branch,
            } => {
                let node_opt = if clear_node {
                    Some(None)
                } else {
                    node.map(Some)
                };
                let start_opt = if clear_start {
                    Some(None)
                } else {
                    start.map(Some)
                };
                let due_opt = if clear_due { Some(None) } else { due.map(Some) };
                let stage_opt = if clear_stage {
                    Some(None)
                } else {
                    stage.map(Some)
                };
                let context_opt = if clear_context {
                    Some(None)
                } else {
                    context.map(Some)
                };
                let commit_opt = if clear_commit {
                    Some(None)
                } else {
                    commit.map(Some)
                };
                let review_opt = if clear_review {
                    Some(None)
                } else {
                    review_id.map(Some)
                };
                let dm_opt = dispatch_mode
                    .as_deref()
                    .map(parse_dispatch_mode)
                    .transpose()?;
                let branch_opt = if clear_worktree_branch {
                    Some(None)
                } else {
                    worktree_branch.map(Some)
                };
                let related_docs_opt = if clear_related_docs {
                    Some(Vec::new())
                } else {
                    related_docs
                };
                let verification_opt: Option<Vec<TodoVerificationItem>> = if clear_verification {
                    Some(Vec::new())
                } else {
                    verification_json
                        .map(|raw| {
                            serde_json::from_str(&raw)
                                .map_err(|e| anyhow::anyhow!("Invalid --verification-json: {}", e))
                        })
                        .transpose()?
                };
                let pins_opt: Option<Vec<TodoReviewPin>> = if clear_pins {
                    Some(Vec::new())
                } else {
                    review_pins_json
                        .map(|raw| {
                            serde_json::from_str(&raw)
                                .map_err(|e| anyhow::anyhow!("Invalid --review-pins-json: {}", e))
                        })
                        .transpose()?
                };
                let evidences_opt: Option<Vec<TodoEvidenceItem>> = if clear_evidences {
                    Some(Vec::new())
                } else {
                    evidences_json
                        .map(|raw| {
                            serde_json::from_str(&raw)
                                .map_err(|e| anyhow::anyhow!("Invalid --evidences-json: {}", e))
                        })
                        .transpose()?
                };
                let resolve_pin_ids = if resolve_pins.is_empty() {
                    None
                } else {
                    Some(resolve_pins)
                };
                let item = store.update_todo_extended(
                    &project,
                    &todo_id,
                    title,
                    node_opt,
                    status.as_deref().map(parse_todo_status).transpose()?,
                    priority.as_deref().map(parse_priority).transpose()?,
                    assignee,
                    start_opt,
                    due_opt,
                    stage_opt,
                    context_opt,
                    commit_opt,
                    review_opt,
                    dm_opt,
                    branch_opt,
                    related_docs_opt,
                    TodoReviewExtensions {
                        verification_matrix: verification_opt,
                        review_pins: pins_opt,
                        evidences: evidences_opt,
                        resolve_pin_ids,
                    },
                )?;
                print_out(&item, cli.json)?;
            }
            TodoAction::Claimable {
                project,
                agent,
                tag,
                exclude_conflicts,
            } => {
                let res = store.list_claimable_todos(
                    &project,
                    agent.as_deref(),
                    tag.as_deref(),
                    !exclude_conflicts,
                )?;
                print_out(&res, cli.json)?;
            }
            TodoAction::Claim {
                project,
                todo_id,
                agent,
                branch,
                tag,
                allow_path_conflict,
                force,
            } => {
                let outcome = store.claim_todo(
                    &project,
                    ClaimTodoInput {
                        todo_id,
                        agent_label: agent,
                        worktree_branch: branch,
                        tag,
                        allow_path_conflict,
                        force,
                    },
                )?;
                print_out(&outcome, cli.json)?;
            }
            TodoAction::Release {
                project,
                todo_id,
                agent,
                context,
                force,
            } => {
                let item = store.release_todo(
                    &project,
                    ReleaseTodoInput {
                        todo_id,
                        agent_label: agent,
                        context,
                        force,
                    },
                )?;
                print_out(&item, cli.json)?;
            }
            TodoAction::Delete { project, todo_id } => {
                store.delete_todo(&project, &todo_id)?;
                print_out(&serde_json::json!({"ok": true}), cli.json)?;
            }
        },
        Commands::Stage { action } => match action {
            StageAction::List { project } => {
                let p = store.get_project(&project)?;
                print_out(&p.stages, cli.json)?;
            }
            StageAction::Add {
                project,
                name,
                status,
                progress,
                owner,
                start,
                due,
                color,
            } => {
                if let Some(p) = progress {
                    if p > 100 {
                        bail!("Invalid progress {}: expected 0..=100", p);
                    }
                }
                let st = store.upsert_stage(
                    &project,
                    None,
                    Some(name),
                    status.as_deref().map(parse_stage_status).transpose()?,
                    owner,
                    progress,
                    start.map(Some),
                    due.map(Some),
                    color,
                )?;
                print_out(&st, cli.json)?;
            }
            StageAction::Update {
                project,
                stage_id,
                name,
                status,
                progress,
                owner,
                start,
                due,
                color,
                clear_start,
                clear_due,
            } => {
                if let Some(p) = progress {
                    if p > 100 {
                        bail!("Invalid progress {}: expected 0..=100", p);
                    }
                }
                let start_opt = if clear_start {
                    Some(None)
                } else {
                    start.map(Some)
                };
                let due_opt = if clear_due { Some(None) } else { due.map(Some) };
                let st = store.upsert_stage(
                    &project,
                    Some(stage_id),
                    name,
                    status.as_deref().map(parse_stage_status).transpose()?,
                    owner,
                    progress,
                    start_opt,
                    due_opt,
                    color,
                )?;
                print_out(&st, cli.json)?;
            }
        },
        Commands::Review { action } => match action {
            ReviewAction::List { project, lifecycle } => {
                let p = store.get_project(&project)?;
                let lc_filter = lifecycle
                    .as_deref()
                    .map(parse_review_lifecycle)
                    .transpose()?;
                let filtered: Vec<_> = p
                    .reviews
                    .into_iter()
                    .filter(|r| lc_filter.is_none_or(|lc| r.lifecycle == lc))
                    .collect();
                print_out(&filtered, cli.json)?;
            }
            ReviewAction::Add {
                project,
                title,
                conclusion,
                stage,
                node,
                participants,
                decision,
                lifecycle,
                category,
                tag,
                commit_hash,
            } => {
                let rec = store.add_review(
                    &project,
                    title,
                    stage,
                    node,
                    participants,
                    conclusion,
                    parse_decision(&decision)?,
                    parse_review_lifecycle(&lifecycle)?,
                    category,
                    tag,
                    commit_hash,
                )?;
                print_out(&rec, cli.json)?;
            }
            ReviewAction::Update {
                project,
                review_id,
                category,
                tag,
                clear_tags,
                commit_hash,
                clear_commit,
                title,
                conclusion,
                decision,
                lifecycle,
            } => {
                let cat_update = category.map(|c| {
                    let t = c.trim().to_string();
                    if t.is_empty() { None } else { Some(t) }
                });
                let tags_update = if clear_tags {
                    Some(Vec::new())
                } else if tag.is_empty() {
                    None
                } else {
                    Some(tag)
                };
                let commit_update = if clear_commit {
                    Some(None)
                } else {
                    commit_hash.map(|c| {
                        let t = c.trim().to_string();
                        if t.is_empty() { None } else { Some(t) }
                    })
                };
                let decision_update = match decision {
                    Some(d) => Some(parse_decision(&d)?),
                    None => None,
                };
                let lifecycle_update = lifecycle
                    .as_deref()
                    .map(parse_review_lifecycle)
                    .transpose()?;
                let rec = store.update_review_meta(
                    &project,
                    &review_id,
                    cat_update,
                    tags_update,
                    commit_update,
                    title,
                    conclusion,
                    decision_update,
                    lifecycle_update,
                )?;
                print_out(&rec, cli.json)?;
            }
        },
        Commands::Node { action } => match action {
            NodeAction::Note {
                project,
                path,
                note,
            } => {
                store.set_node_note(&project, &path, note)?;
                print_out(&serde_json::json!({"ok": true}), cli.json)?;
            }
            NodeAction::LinkStage {
                project,
                path,
                stage_id,
                clear,
            } => {
                let target = if clear { None } else { stage_id };
                store.set_node_stage(&project, &path, target)?;
                print_out(&serde_json::json!({"ok": true}), cli.json)?;
            }
            NodeAction::MarkFinal {
                project,
                group_key,
                path,
            } => {
                store.mark_version_final(&project, &group_key, &path)?;
                print_out(&serde_json::json!({"ok": true}), cli.json)?;
            }
            NodeAction::Alias {
                project,
                path,
                alias,
            } => {
                store.set_node_alias(&project, &path, alias)?;
                print_out(&serde_json::json!({"ok": true}), cli.json)?;
            }
            NodeAction::Color {
                project,
                path,
                color,
            } => {
                store.set_node_color(&project, &path, color)?;
                print_out(&serde_json::json!({"ok": true}), cli.json)?;
            }
            NodeAction::Triage {
                project,
                path,
                status,
            } => {
                let parsed = status.as_deref().map(parse_triage).transpose()?;
                store.set_node_triage(&project, &path, parsed)?;
                print_out(&serde_json::json!({"ok": true}), cli.json)?;
            }
            NodeAction::Move {
                project,
                path,
                target_parent,
                reason,
            } => {
                let notice = store.move_node_logical(
                    &project,
                    &path,
                    &target_parent,
                    ChangeActor::Agent,
                    reason,
                )?;
                print_out(&notice, cli.json)?;
            }
            NodeAction::Add {
                project,
                parent_path,
                name,
                alias,
                dir,
            } => {
                let (vn, notice) = store.add_canvas_node(
                    &project,
                    &parent_path,
                    &name,
                    alias,
                    dir,
                    None,
                    ChangeActor::Agent,
                )?;
                print_out(&serde_json::json!({ "node": vn, "notice": notice }), cli.json)?;
            }
            NodeAction::Delete { project, path } => {
                let notice = store.delete_canvas_node(&project, &path, ChangeActor::Agent)?;
                print_out(&notice, cli.json)?;
            }
            NodeAction::Reorder {
                project,
                parent_path,
                children,
            } => {
                let ordered = store.reorder_children(
                    &project,
                    &parent_path,
                    children,
                    ChangeActor::Agent,
                )?;
                print_out(
                    &serde_json::json!({
                        "parent_path": parent_path,
                        "ordered_children": ordered
                    }),
                    cli.json,
                )?;
            }
        },
        Commands::Link { action } => match action {
            LinkAction::List { project } => {
                let p = store.get_project(&project)?;
                print_out(&p.node_links, cli.json)?;
            }
            LinkAction::Add {
                project,
                from_path,
                to_path,
                label,
                note,
                color,
                from_port,
                to_port,
                sync_watch,
            } => {
                let fp = from_port.as_deref().map(parse_port).transpose()?;
                let tp = to_port.as_deref().map(parse_port).transpose()?;
                let sw = match sync_watch.as_deref() {
                    Some(raw) => parse_sync_watch(raw)?,
                    None => None,
                };
                let link = store.add_node_link(
                    &project,
                    &from_path,
                    &to_path,
                    label,
                    note,
                    color,
                    fp,
                    tp,
                    None,
                    None,
                    sw,
                )?;
                print_out(&link, cli.json)?;
            }
            LinkAction::Update {
                project,
                link_id,
                label,
                note,
                color,
                from_port,
                to_port,
                sync_watch,
                swap_direction,
            } => {
                let fp = match from_port.as_deref() {
                    Some("") => Some(None),
                    Some(s) => Some(Some(parse_port(s)?)),
                    None => None,
                };
                let tp = match to_port.as_deref() {
                    Some("") => Some(None),
                    Some(s) => Some(Some(parse_port(s)?)),
                    None => None,
                };
                let sw = match sync_watch.as_deref() {
                    Some(raw) => Some(parse_sync_watch(raw)?),
                    None => None,
                };
                let link = store.update_node_link(
                    &project,
                    &link_id,
                    label,
                    note,
                    color,
                    fp,
                    tp,
                    swap_direction,
                    None,
                    None,
                    None,
                    None,
                    sw,
                )?;
                print_out(&link, cli.json)?;
            }
            LinkAction::Delete { project, link_id } => {
                let notice = store.delete_node_link(&project, &link_id, ChangeActor::Agent)?;
                print_out(&serde_json::json!({"ok": true, "notice": notice}), cli.json)?;
            }
        },
        Commands::SubCanvas { action } => match action {
            SubCanvasAction::List { project } => {
                let p = store.get_project(&project)?;
                print_out(&p.sub_canvases, cli.json)?;
            }
            SubCanvasAction::Add {
                project,
                name,
                root,
                color,
            } => {
                let sc = store.add_sub_canvas(&project, name, root, color)?;
                print_out(&sc, cli.json)?;
            }
            SubCanvasAction::Rename {
                project,
                canvas_id,
                name,
            } => {
                let sc = store.rename_sub_canvas(&project, &canvas_id, name)?;
                print_out(&sc, cli.json)?;
            }
            SubCanvasAction::Delete { project, canvas_id } => {
                store.delete_sub_canvas(&project, &canvas_id)?;
                print_out(&serde_json::json!({"ok": true}), cli.json)?;
            }
        },
        Commands::Change { action } => match action {
            ChangeActionCmd::List { project } => {
                let p = store.get_project(&project)?;
                print_out(
                    &serde_json::json!({
                        "change_notices": p.change_notices,
                        "human_locked_nodes": p.human_locked_nodes,
                        "node_parent_overrides": p.node_parent_overrides
                    }),
                    cli.json,
                )?;
            }
            ChangeActionCmd::Ack { project, change_id } => {
                store.confirm_change(&project, &change_id, false)?;
                print_out(&serde_json::json!({"ok": true}), cli.json)?;
            }
            ChangeActionCmd::Confirm {
                project,
                change_id,
                apply_to_disk,
            } => {
                store.confirm_change(&project, &change_id, apply_to_disk)?;
                print_out(&serde_json::json!({"ok": true}), cli.json)?;
            }
            ChangeActionCmd::Revert { project, change_id } => {
                store.revert_change(&project, &change_id)?;
                print_out(&serde_json::json!({"ok": true}), cli.json)?;
            }
        },
        Commands::Git { action } => match action {
            GitAction::Status { project } => {
                let p = store.get_project(&project)?;
                let snap = inspect_git_workspace(&p);
                print_out(&snap, cli.json)?;
            }
            GitAction::Diff { project, path } => {
                let p = store.get_project(&project)?;
                let diff = read_git_file_diff(&p, &path)?;
                print_out(&diff, cli.json)?;
            }
            GitAction::Log { project, limit } => {
                let p = store.get_project(&project)?;
                let log = read_git_log(&p, limit);
                print_out(&log, cli.json)?;
            }
            GitAction::CommitDiff { project, hash } => {
                let p = store.get_project(&project)?;
                let diff = read_git_commit_diff(&p, &hash)?;
                print_out(&diff, cli.json)?;
            }
            GitAction::Revert { project, path } => {
                let p = store.get_project(&project)?;
                let res = revert_git_tracked_file(&p, &path)?;
                print_out(&res, cli.json)?;
            }
        },
        Commands::Guardrail { action } => match action {
            GuardrailAction::List {
                project,
                scope,
                keyword,
                card,
            } => {
                let eval = store.list_guardrails(&project, scope.as_deref(), keyword.as_deref())?;
                if card && !cli.json {
                    println!("{}", eval.card_markdown);
                } else {
                    print_out(&eval, cli.json)?;
                }
            }
            GuardrailAction::Add {
                project,
                title,
                why,
                path,
                symbols,
                scope,
                when,
                anti,
                forbidden_patterns,
                supersedes,
                ai,
            } => {
                let actor = if ai {
                    ChangeActor::Agent
                } else {
                    ChangeActor::Human
                };
                let (item, warning) = store.add_guardrail(
                    &project,
                    AddGuardrailInput {
                        title,
                        why_it_matters: why,
                        path,
                        symbols,
                        scope,
                        when_to_use: when,
                        anti_pattern: anti,
                        forbidden_patterns,
                        supersedes,
                    },
                    actor,
                )?;
                let mut val = serde_json::to_value(item)?;
                if let (Some(warn), Some(obj)) = (warning, val.as_object_mut()) {
                    obj.insert("warning".to_string(), serde_json::json!(warn));
                }
                print_out(&val, cli.json)?;
            }
            GuardrailAction::Update {
                project,
                guardrail_id,
                title,
                why,
                path,
                symbols,
                scope,
                when,
                anti,
                forbidden_patterns,
                supersedes,
            } => {
                let parsed_scope = scope.map(|s| if s.trim().is_empty() { None } else { Some(s) });
                let updated = store.update_guardrail(
                    &project,
                    &guardrail_id,
                    UpdateGuardrailInput {
                        title,
                        why_it_matters: why,
                        path,
                        symbols,
                        scope: parsed_scope,
                        when_to_use: when,
                        anti_pattern: anti,
                        forbidden_patterns,
                        supersedes,
                    },
                    ChangeActor::Human,
                )?;
                print_out(&updated, cli.json)?;
            }
            GuardrailAction::Retire {
                project,
                guardrail_id,
                kind,
                target_path,
                replaced_by,
                reason,
            } => {
                let parsed_kind = GuardrailRetireKind::parse_opt(&kind).ok_or_else(|| {
                    anyhow::anyhow!(
                        "Invalid retire kind '{}' (expected: migrated | removed)",
                        kind
                    )
                })?;
                let updated = store.propose_guardrail_retire(
                    &project,
                    &guardrail_id,
                    ProposeGuardrailRetireInput {
                        kind: parsed_kind,
                        target_path,
                        replaced_by,
                        reason,
                    },
                    ChangeActor::Human,
                )?;
                print_out(&updated, cli.json)?;
            }
            GuardrailAction::DismissRetire {
                project,
                guardrail_id,
            } => {
                let updated = store.dismiss_guardrail_retire(
                    &project,
                    &guardrail_id,
                    ChangeActor::Human,
                )?;
                print_out(&updated, cli.json)?;
            }
            GuardrailAction::PurgeStale { project } => {
                let res = store.purge_stale_guardrails(&project, ChangeActor::Human)?;
                print_out(&res, cli.json)?;
            }
            GuardrailAction::Sync {
                project,
                targets,
                git_mode,
                include_pending,
                no_logic_map,
                with_logic_map,
                dry_run,
            } => {
                let existing = store.get_project(&project)?.ide_sync;
                let parsed_targets = if targets.is_empty() {
                    existing.targets.clone()
                } else {
                    let mut out = Vec::with_capacity(targets.len());
                    for raw in targets {
                        let t = IdeSyncTarget::parse_opt(&raw).ok_or_else(|| {
                            anyhow::anyhow!(
                                "Invalid IDE target '{}' (expected: cursor | claude_md | agents_md | gemini_md | agents_rules)",
                                raw
                            )
                        })?;
                        out.push(t);
                    }
                    out
                };
                let parsed_git_mode = match git_mode {
                    Some(raw) => IdeGitMode::parse_opt(&raw).ok_or_else(|| {
                        anyhow::anyhow!(
                            "Invalid git_mode '{}' (expected: local_exclude | team_shared)",
                            raw
                        )
                    })?,
                    None => existing.git_mode,
                };
                let cfg = IdeSyncConfig {
                    enabled: true,
                    targets: parsed_targets,
                    include_pending: include_pending || existing.include_pending,
                    include_logic_map: if no_logic_map {
                        false
                    } else if with_logic_map {
                        true
                    } else {
                        existing.include_logic_map
                    },
                    git_mode: parsed_git_mode,
                    last_synced_at: existing.last_synced_at,
                    last_fingerprint: existing.last_fingerprint,
                };
                if dry_run {
                    let preview = store.preview_ide_guardrails_sync(&project, Some(cfg))?;
                    print_out(&preview, cli.json)?;
                } else {
                    let res = store.sync_ide_guardrails(&project, Some(cfg), ChangeActor::Human)?;
                    print_out(&res, cli.json)?;
                }
            }
            GuardrailAction::UninstallSync { project } => {
                let res = store.uninstall_ide_guardrails(&project, ChangeActor::Human)?;
                print_out(&res, cli.json)?;
            }
            GuardrailAction::Audit {
                project,
                staged,
                commit,
                fail_on,
            } => {
                let threshold = match fail_on {
                    Some(raw) => Some(GuardrailAuditSeverity::parse_opt(&raw).ok_or_else(|| {
                        anyhow::anyhow!(
                            "Invalid --fail-on '{}' (expected: critical | high | warning | info)",
                            raw
                        )
                    })?),
                    None => None,
                };
                let target = if commit.is_some() {
                    GuardrailAuditTarget::Commit
                } else if staged {
                    GuardrailAuditTarget::Staged
                } else {
                    GuardrailAuditTarget::Workspace
                };
                let report = store.audit_guardrails(&project, target, commit.as_deref())?;
                print_out(&report, cli.json)?;
                if let Some(min_sev) = threshold {
                    if report.findings.iter().any(|f| f.severity >= min_sev) {
                        std::process::exit(2);
                    }
                }
            }
            GuardrailAction::Discover {
                project,
                limit,
                include_guarded,
                locale,
            } => {
                let report = store.discover_guardrail_candidates(
                    &project,
                    Some(limit),
                    include_guarded,
                    locale.as_deref(),
                )?;
                print_out(&report, cli.json)?;
            }
            GuardrailAction::Delete {
                project,
                guardrail_id,
            } => {
                store.delete_guardrail(&project, &guardrail_id, ChangeActor::Human)?;
                print_out(&serde_json::json!({"ok": true}), cli.json)?;
            }
            GuardrailAction::Lock {
                project,
                guardrail_id,
            } => {
                let updated = store.set_guardrail_origin(
                    &project,
                    &guardrail_id,
                    GuardrailOrigin::HumanLocked,
                    ChangeActor::Human,
                )?;
                print_out(&updated, cli.json)?;
            }
            GuardrailAction::Unlock {
                project,
                guardrail_id,
            } => {
                let updated = store.set_guardrail_origin(
                    &project,
                    &guardrail_id,
                    GuardrailOrigin::AiDiscovered,
                    ChangeActor::Human,
                )?;
                print_out(&updated, cli.json)?;
            }
        },
        Commands::Vein { action } => match action {
            VeinAction::List {
                project,
                perspective,
            } => {
                let filter_p = perspective
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(parse_vein_perspective)
                    .transpose()?;
                let mut eval = store.list_causal_veins(&project)?;
                if let Some(p) = filter_p {
                    eval.items.retain(|v| v.vein.perspective == Some(p));
                    eval.total_count = eval.items.len();
                    eval.stale_count = eval
                        .items
                        .iter()
                        .filter(|v| v.freshness == VeinFreshness::Stale)
                        .count();
                }
                print_out(&eval, cli.json)?;
            }
            VeinAction::Get { project, vein_id } => {
                let proj = store.get_project(&project)?;
                let vein = proj
                    .causal_veins
                    .iter()
                    .find(|v| v.id == vein_id)
                    .ok_or_else(|| anyhow::anyhow!("CausalVein not found: {}", vein_id))?;
                let view = evaluate_causal_vein(&proj, vein);
                let card_markdown = format_vein_detail_card(&proj, vein);
                let mut val = serde_json::to_value(view)?;
                if let Some(obj) = val.as_object_mut() {
                    obj.insert("card_markdown".to_string(), serde_json::json!(card_markdown));
                }
                print_out(&val, cli.json)?;
            }
            VeinAction::Add {
                project,
                title,
                title_alias,
                layout,
                perspective,
                rationale,
                rationale_alias,
                spine_json,
                cross_links_json,
                color,
                unpinned,
                ai,
            } => {
                let parsed_layout = parse_vein_layout(&layout)?;
                let parsed_perspective = perspective
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(parse_vein_perspective)
                    .transpose()?;
                let spine: Vec<CausalVeinNode> = serde_json::from_str(&spine_json)
                    .map_err(|e| anyhow::anyhow!("Invalid --spine-json: {}", e))?;
                let cross_links: Vec<CausalVeinCrossLink> = match cross_links_json {
                    Some(raw) if !raw.trim().is_empty() => serde_json::from_str(&raw)
                        .map_err(|e| anyhow::anyhow!("Invalid --cross-links-json: {}", e))?,
                    _ => Vec::new(),
                };
                let actor = if ai {
                    ChangeActor::Agent
                } else {
                    ChangeActor::Human
                };
                let vein = store.add_causal_vein(
                    &project,
                    AddCausalVeinInput {
                        title,
                        title_alias,
                        rationale,
                        rationale_alias,
                        layout: parsed_layout,
                        perspective: parsed_perspective,
                        spine,
                        cross_links,
                        color,
                        pin_to_ide_rules: !unpinned,
                    },
                    actor,
                )?;
                print_out(&vein, cli.json)?;
            }
            VeinAction::Update {
                project,
                vein_id,
                title,
                title_alias,
                clear_title_alias,
                layout,
                perspective,
                clear_perspective,
                rationale,
                rationale_alias,
                clear_rationale_alias,
                spine_json,
                cross_links_json,
                color,
                clear_color,
                pin,
                unpin,
                ai,
            } => {
                if pin && unpin {
                    bail!("Cannot pass both --pin and --unpin");
                }
                let parsed_layout = layout.as_deref().map(parse_vein_layout).transpose()?;
                let perspective_opt = if clear_perspective {
                    Some(None)
                } else if let Some(raw) = perspective {
                    let t = raw.trim();
                    if t.is_empty() {
                        Some(None)
                    } else {
                        Some(Some(parse_vein_perspective(t)?))
                    }
                } else {
                    None
                };
                let spine: Option<Vec<CausalVeinNode>> = match spine_json {
                    Some(raw) => Some(
                        serde_json::from_str(&raw)
                            .map_err(|e| anyhow::anyhow!("Invalid --spine-json: {}", e))?,
                    ),
                    None => None,
                };
                let cross_links: Option<Vec<CausalVeinCrossLink>> = match cross_links_json {
                    Some(raw) => Some(
                        serde_json::from_str(&raw)
                            .map_err(|e| anyhow::anyhow!("Invalid --cross-links-json: {}", e))?,
                    ),
                    None => None,
                };
                let color_opt = if clear_color {
                    Some(None)
                } else {
                    color.map(|c| {
                        let t = c.trim().to_string();
                        if t.is_empty() {
                            None
                        } else {
                            Some(t)
                        }
                    })
                };
                let title_alias_opt = if clear_title_alias {
                    Some(None)
                } else {
                    title_alias.map(|s| {
                        let t = s.trim().to_string();
                        if t.is_empty() { None } else { Some(t) }
                    })
                };
                let rationale_alias_opt = if clear_rationale_alias {
                    Some(None)
                } else {
                    rationale_alias.map(|s| {
                        let t = s.trim().to_string();
                        if t.is_empty() { None } else { Some(t) }
                    })
                };
                let pin_to_ide_rules = if pin {
                    Some(true)
                } else if unpin {
                    Some(false)
                } else {
                    None
                };
                let actor = if ai {
                    ChangeActor::Agent
                } else {
                    ChangeActor::Human
                };
                let updated = store.update_causal_vein(
                    &project,
                    &vein_id,
                    UpdateCausalVeinInput {
                        title,
                        title_alias: title_alias_opt,
                        rationale,
                        rationale_alias: rationale_alias_opt,
                        layout: parsed_layout,
                        perspective: perspective_opt,
                        spine,
                        cross_links,
                        color: color_opt,
                        pin_to_ide_rules,
                    },
                    actor,
                )?;
                print_out(&updated, cli.json)?;
            }
            VeinAction::Delete {
                project,
                vein_id,
                ai,
            } => {
                let actor = if ai {
                    ChangeActor::Agent
                } else {
                    ChangeActor::Human
                };
                store.delete_causal_vein(&project, &vein_id, actor)?;
                print_out(&serde_json::json!({ "ok": true }), cli.json)?;
            }
            VeinAction::Lock { project, vein_id } => {
                let updated =
                    store.set_causal_vein_lock(&project, &vein_id, true, ChangeActor::Human)?;
                print_out(&updated, cli.json)?;
            }
            VeinAction::Unlock { project, vein_id } => {
                let updated =
                    store.set_causal_vein_lock(&project, &vein_id, false, ChangeActor::Human)?;
                print_out(&updated, cli.json)?;
            }
            VeinAction::Match {
                project,
                path_flag,
                path_pos,
                hook_stdin: _,
                seen_file,
                max_chars,
            } => {
                let target_path = path_flag
                    .or(path_pos)
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
                let Some(target_path) = target_path else {
                    if cli.json {
                        bail!("Missing target path: pass --path <PATH>, a positional <PATH>, or --hook-stdin");
                    }
                    return Ok(());
                };
                let result = execute_vein_match(
                    &store,
                    &project,
                    &target_path,
                    seen_file.as_deref(),
                    max_chars,
                )?;
                if cli.json {
                    print_out(&result, true)?;
                } else if !result.card_markdown.is_empty() {
                    println!("{}", result.card_markdown);
                }
            }
            VeinAction::Impact {
                project,
                paths,
                max_hops,
            } => {
                let report = store.compute_impact_radius(&project, &paths, max_hops)?;
                print_out(&report, cli.json)?;
            }
        },
    }

    Ok(())
}

/// Parse AI Agent `PreToolUse` / `BeforeTool` hook stdin JSON without external tools (`jq` / `bash`).
/// Supports multiple agent payload shapes (Claude Code, Cursor, Gemini CLI, Antigravity, etc.):
/// extracts `(target_path, sanitized_session_id)` from common nested or top-level path fields
/// (treating empty/whitespace strings as absent) and session/conversation ID fields
/// (ASCII alphanumeric/`_`/`-`, max 64 chars, fallback `"default"`).
fn parse_hook_stdin_payload(raw: &str) -> Option<(String, String)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let val: serde_json::Value = serde_json::from_str(trimmed).ok()?;
    let pick = |ptr: &str| {
        val.pointer(ptr)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
    };
    const PATH_POINTERS: &[&str] = &[
        "/tool_input/file_path",
        "/tool_input/path",
        "/tool_input/target_file",
        "/tool_input/TargetFile",
        "/tool_input/Path",
        "/input/file_path",
        "/input/path",
        "/input/target_file",
        "/arguments/file_path",
        "/arguments/path",
        "/file_path",
        "/path",
        "/target_file",
    ];
    let target_path = PATH_POINTERS.iter().find_map(|ptr| pick(ptr))?.to_string();

    const SESSION_POINTERS: &[&str] = &[
        "/session_id",
        "/sessionId",
        "/conversation_id",
        "/conversationId",
    ];
    let raw_sid = SESSION_POINTERS
        .iter()
        .find_map(|ptr| pick(ptr))
        .unwrap_or("default");
    let sanitized: String = raw_sid
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .take(64)
        .collect();
    let sid = if sanitized.is_empty() {
        "default".to_string()
    } else {
        sanitized
    };
    Some((target_path, sid))
}

fn build_default_hook_seen_path(store_path: &Path, project: &str, sanitized_sid: &str) -> PathBuf {
    let abs_store = absolutize_store_path(store_path);
    let scope_key = format!("{}::{}", abs_store.to_string_lossy(), project);
    let fp = &stable_fingerprint_hex(&scope_key)[..12];
    std::env::temp_dir()
        .join("ambervein-vein-seen")
        .join(format!("v-{}-{}.seen", fp, sanitized_sid))
}

/// End-to-end `--hook-stdin` handler: parses stdin BEFORE opening `ProjectStore` so empty/unmatched
/// hook payloads never acquire file locks or deserialize the store, and suppresses non-fatal
/// store/project lookup errors in non-JSON mode so `PreToolUse` never blocks host tools.
fn run_hook_stdin_match(
    store_path: &Path,
    project: &str,
    raw_stdin: &str,
    seen_file: Option<&Path>,
    max_chars: usize,
    json_mode: bool,
) -> Result<Option<String>> {
    let Some((target_path, sanitized_sid)) = parse_hook_stdin_payload(raw_stdin) else {
        if json_mode {
            bail!("Invalid or missing tool_input path in --hook-stdin JSON payload");
        }
        return Ok(None);
    };
    let store = match ProjectStore::open(store_path) {
        Ok(s) => s,
        Err(_) if !json_mode => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let default_seen;
    let effective_seen = match seen_file {
        Some(p) => p,
        None => {
            default_seen = build_default_hook_seen_path(store_path, project, &sanitized_sid);
            default_seen.as_path()
        }
    };
    let result = match execute_vein_match(
        &store,
        project,
        &target_path,
        Some(effective_seen),
        max_chars,
    ) {
        Ok(res) => res,
        Err(_) if !json_mode => return Ok(None),
        Err(e) => return Err(e),
    };
    if json_mode {
        Ok(Some(serde_json::to_string_pretty(&result)?))
    } else if !result.card_markdown.is_empty() {
        Ok(Some(result.card_markdown))
    } else {
        Ok(None)
    }
}

/// Pure-in-memory fast lookup of Causal Veins covering `target_path` with optional session dedup
/// (`seen_file`) and `max_chars` truncation. Strictly zero directory scan and zero git subprocess calls.
fn execute_vein_match(
    store: &ProjectStore,
    project: &str,
    target_path: &str,
    seen_file: Option<&Path>,
    max_chars: usize,
) -> Result<CausalVeinMatchResult> {
    let mut result = store.match_causal_veins(project, target_path)?;
    if let Some(seen_path) = seen_file {
        if let Some(parent) = seen_path.parent() {
            if !parent.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        // Serialize concurrent Read/Edit hook invocations sharing the same session seen-file.
        let lock_path = PathBuf::from(format!("{}.lock", seen_path.display()));
        let _seen_lock = FileLockGuard::lock_exclusive(&lock_path).ok();

        let mut seen_ids: HashSet<String> = HashSet::new();
        let mut needs_leading_newline = false;
        if let Ok(raw) = std::fs::read_to_string(seen_path) {
            needs_leading_newline = !raw.is_empty() && !raw.ends_with('\n');
            for line in raw.lines() {
                let trimmed = line.trim();
                if !trimmed.is_empty() {
                    seen_ids.insert(trimmed.to_string());
                }
            }
        }
        if !seen_ids.is_empty() {
            result
                .matches
                .retain(|item| !seen_ids.contains(&item.vein_id));
        }
        result.matched_count = result.matches.len();
        result.card_markdown = if result.matches.is_empty() {
            String::new()
        } else {
            let mut sections = vec![format!(
                "[AmberVein Causal Veins L2 ({} matched for `{}`)]",
                result.matches.len(),
                result.query_path
            )];
            for item in &result.matches {
                sections.push(item.card_markdown.clone());
            }
            sections.join("\n\n")
        };
        if !result.matches.is_empty() {
            if let Ok(mut file) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(seen_path)
            {
                if needs_leading_newline {
                    let _ = writeln!(file);
                }
                for item in &result.matches {
                    let _ = writeln!(file, "{}", item.vein_id);
                }
            }
        }
    }
    if !result.card_markdown.is_empty() {
        result.card_markdown = truncate_vein_card(&result.card_markdown, max_chars);
    }
    Ok(result)
}

fn parse_cli_pin(raw: &str) -> Result<TodoReviewPin> {
    let Some((target_raw, comment_raw)) = raw.split_once("::") else {
        bail!("Invalid --pin '{}': expected format TARGET::COMMENT", raw);
    };
    let target = target_raw.trim().to_string();
    let comment = comment_raw.trim().to_string();
    if target.is_empty() || comment.is_empty() {
        bail!(
            "Invalid --pin '{}': both TARGET and COMMENT must be non-empty",
            raw
        );
    }
    Ok(TodoReviewPin {
        id: String::new(),
        target,
        comment,
        vein_id: None,
        guardrail_id: None,
        resolved: false,
        created_at: String::new(),
        resolved_at: None,
    })
}

fn format_todo_handoff_human(pkg: &TodoHandoffPackage) -> String {
    let mut lines: Vec<String> = Vec::new();
    let t = &pkg.todo;
    lines.push(format!(
        "[{}] {} ({:?} | {:?} | {})",
        t.id, t.title, t.status, t.priority, t.assignee
    ));
    lines.push(format!("Project: {} ({})", pkg.project_name, pkg.project_id));
    if let Some(ref np) = t.node_path {
        let alias = pkg
            .node_alias
            .as_deref()
            .map(|a| format!(" ({})", a))
            .unwrap_or_default();
        lines.push(format!("Node: {}{}", np, alias));
    }
    if let Some(ref st) = pkg.stage {
        lines.push(format!(
            "Stage: {} [{:?} {}%]",
            st.name, st.status, st.progress
        ));
    }
    if let Some(ref ctx) = t.context {
        lines.push(format!("Context:\n{}", ctx));
    }
    if let Some(ref lr) = pkg.linked_review {
        lines.push(format!(
            "Linked Review: [{}] {} ({:?} / {:?})",
            lr.id, lr.title, lr.lifecycle, lr.decision
        ));
    }

    lines.push(format!(
        "Open Review Pins: {} (total: {})",
        pkg.open_review_pins_count,
        t.review_pins.len()
    ));
    for pin in t.review_pins.iter().filter(|p| !p.resolved) {
        lines.push(format!("  - [{}] {}: {}", pin.id, pin.target, pin.comment));
    }

    if !t.verification_matrix.is_empty() {
        let pass = t
            .verification_matrix
            .iter()
            .filter(|v| v.status == VerificationStatus::Pass)
            .count();
        let fail = t
            .verification_matrix
            .iter()
            .filter(|v| v.status == VerificationStatus::Fail)
            .count();
        let pending = t
            .verification_matrix
            .iter()
            .filter(|v| v.status == VerificationStatus::Pending)
            .count();
        let skipped = t
            .verification_matrix
            .iter()
            .filter(|v| v.status == VerificationStatus::Skipped)
            .count();
        lines.push(format!(
            "Verification Matrix ({} total: {} pass, {} fail, {} pending, {} skipped):",
            t.verification_matrix.len(),
            pass,
            fail,
            pending,
            skipped
        ));
        for v in &t.verification_matrix {
            let status_tag = match v.status {
                VerificationStatus::Pass => "PASS",
                VerificationStatus::Fail => "FAIL",
                VerificationStatus::Pending => "PENDING",
                VerificationStatus::Skipped => "SKIPPED",
            };
            lines.push(format!(
                "  - [{}] ({}) {} => {}",
                status_tag, v.id, v.scenario, v.expected
            ));
            if let Some(ref cmd) = v.command {
                lines.push(format!("      cmd: {}", cmd));
            }
            if let Some(ref note) = v.note {
                lines.push(format!("      note: {}", note));
            }
        }
    }

    if !t.evidences.is_empty() {
        lines.push(format!("Evidences ({}):", t.evidences.len()));
        for ev in &t.evidences {
            let lbl = ev
                .label
                .as_deref()
                .map(|l| format!(" — {}", l))
                .unwrap_or_default();
            lines.push(format!("  - [{:?}] ({}) {}{}", ev.kind, ev.id, ev.path, lbl));
        }
    }

    if let Some(ref card) = pkg.guardrails_card {
        lines.push(format!("Guardrails:\n{}", card));
    }
    if let Some(ref vcard) = pkg.veins_card {
        lines.push(format!("Causal Veins:\n{}", vcard));
    }

    lines.join("\n")
}

fn print_out<T: serde::Serialize>(val: &T, compact_json: bool) -> Result<()> {
    if compact_json {
        println!("{}", serde_json::to_string(val)?);
    } else {
        println!("{}", serde_json::to_string_pretty(val)?);
    }
    Ok(())
}

pub fn parse_priority(s: &str) -> Result<TodoPriority> {
    match s.trim().to_lowercase().as_str() {
        "low" => Ok(TodoPriority::Low),
        "medium" => Ok(TodoPriority::Medium),
        "high" => Ok(TodoPriority::High),
        "urgent" => Ok(TodoPriority::Urgent),
        other => bail!(
            "Invalid priority '{}': expected one of low, medium, high, urgent",
            other
        ),
    }
}

pub fn parse_todo_status(s: &str) -> Result<TodoStatus> {
    match s.trim().to_lowercase().as_str() {
        "todo" => Ok(TodoStatus::Todo),
        "in_progress" | "doing" => Ok(TodoStatus::InProgress),
        "review" => Ok(TodoStatus::Review),
        "done" | "completed" => Ok(TodoStatus::Done),
        other => bail!(
            "Invalid todo status '{}': expected one of todo, in_progress, review, done",
            other
        ),
    }
}

pub fn parse_dispatch_mode(s: &str) -> Result<TodoDispatchMode> {
    TodoDispatchMode::parse_opt(s).ok_or_else(|| {
        anyhow::anyhow!(
            "Invalid dispatch_mode '{}': expected one of manual, open_for_ai, assigned_to_ai",
            s
        )
    })
}

pub fn parse_stage_status(s: &str) -> Result<StageStatus> {
    match s.trim().to_lowercase().as_str() {
        "not_started" => Ok(StageStatus::NotStarted),
        "in_progress" => Ok(StageStatus::InProgress),
        "review" => Ok(StageStatus::Review),
        "done" => Ok(StageStatus::Done),
        "blocked" => Ok(StageStatus::Blocked),
        other => bail!(
            "Invalid stage status '{}': expected one of not_started, in_progress, review, done, blocked",
            other
        ),
    }
}

pub fn parse_decision(s: &str) -> Result<ReviewDecision> {
    match s.trim().to_lowercase().as_str() {
        "pending" => Ok(ReviewDecision::Pending),
        "approved" => Ok(ReviewDecision::Approved),
        "changes_requested" => Ok(ReviewDecision::ChangesRequested),
        other => bail!(
            "Invalid review decision '{}': expected one of pending, approved, changes_requested",
            other
        ),
    }
}

pub fn parse_review_lifecycle(s: &str) -> Result<ReviewLifecycle> {
    ReviewLifecycle::parse_opt(s).ok_or_else(|| {
        anyhow::anyhow!(
            "Invalid review lifecycle '{}': expected one of plan, final",
            s
        )
    })
}

pub fn parse_triage(s: &str) -> Result<String> {
    match s.trim().to_lowercase().as_str() {
        "keep" => Ok("keep".to_string()),
        "reject" => Ok("reject".to_string()),
        other => bail!(
            "Invalid triage status '{}': expected 'keep' or 'reject' (or omit to clear)",
            other
        ),
    }
}

pub fn parse_port(s: &str) -> Result<String> {
    match s.trim().to_lowercase().as_str() {
        "top" => Ok("top".to_string()),
        "right" => Ok("right".to_string()),
        "bottom" => Ok("bottom".to_string()),
        "left" => Ok("left".to_string()),
        other => bail!(
            "Invalid port '{}': expected one of top, right, bottom, left",
            other
        ),
    }
}

pub fn parse_sync_watch(s: &str) -> Result<Option<bool>> {
    match s.trim().to_ascii_lowercase().as_str() {
        "" | "auto" | "default" => Ok(None),
        "watch" | "true" | "on" | "1" => Ok(Some(true)),
        "mute" | "false" | "off" | "0" => Ok(Some(false)),
        other => bail!(
            "Invalid sync_watch '{}': expected one of auto, watch, mute",
            other
        ),
    }
}

pub(crate) fn parse_vein_layout(raw: &str) -> Result<VeinLayout> {
    VeinLayout::parse_opt(raw).ok_or_else(|| {
        anyhow::anyhow!(
            "Invalid vein layout '{}': expected one of logic, bilateral, vertical_axis, horizontal_axis, fishbone",
            raw
        )
    })
}

pub(crate) fn parse_vein_perspective(raw: &str) -> Result<VeinPerspective> {
    VeinPerspective::parse_opt(raw).ok_or_else(|| {
        anyhow::anyhow!(
            "Invalid vein perspective '{}': expected one of flow, data, deps",
            raw
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vein_match_session_seen_file_dedup_and_max_chars_truncation() {
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!("ambervein_cli_vein_match_{}", ts));
        let repo = base.join("repo");
        std::fs::create_dir_all(repo.join("docs")).unwrap();
        std::fs::create_dir_all(repo.join("src")).unwrap();
        std::fs::write(repo.join("docs/spec.md"), "# Spec\n").unwrap();
        std::fs::write(repo.join("src/engine.rs"), "pub fn run() {}\n").unwrap();
        std::fs::write(repo.join("src/ui.rs"), "pub fn view() {}\n").unwrap();

        let store = ProjectStore::open(base.join("store.json")).unwrap();
        let proj = store
            .create_project(
                "VeinMatchCLI".to_string(),
                repo.to_string_lossy().to_string(),
                "software_dev".to_string(),
                String::new(),
            )
            .unwrap();

        let v1 = store
            .add_causal_vein(
                &proj.id,
                AddCausalVeinInput {
                    title: "Spec To Engine Pipeline".to_string(),
                    title_alias: None,
                    rationale: "Detailed architectural rationale explaining why spec drives engine state transitions cleanly.".to_string(),
                    rationale_alias: None,
                    layout: VeinLayout::Logic,
                    perspective: None,
                    spine: vec![
                        CausalVeinNode {
                            id: None,
                            path: "docs/spec.md".to_string(),
                            symbol: None,
                            label: Some("Core Spec".to_string()),
                            relation: None,
                            relation_alias: None,
                            note: Some("Authoritative specification".to_string()),
                            note_alias: None,
                            side: None,
                            branches: vec![],
                        },
                        CausalVeinNode {
                            id: None,
                            path: "src/engine.rs".to_string(),
                            symbol: None,
                            label: Some("Engine".to_string()),
                            relation: Some("implements".to_string()),
                            relation_alias: None,
                            note: Some("Executes domain rules".to_string()),
                            note_alias: None,
                            side: None,
                            branches: vec![],
                        },
                    ],
                    cross_links: vec![],
                    color: None,
                    pin_to_ide_rules: true,
                },
                ChangeActor::Agent,
            )
            .unwrap();

        let v2 = store
            .add_causal_vein(
                &proj.id,
                AddCausalVeinInput {
                    title: "Engine To UI Flow".to_string(),
                    title_alias: None,
                    rationale: "Connects engine output to UI rendering layer.".to_string(),
                    rationale_alias: None,
                    layout: VeinLayout::HorizontalAxis,
                    perspective: None,
                    spine: vec![
                        CausalVeinNode {
                            id: None,
                            path: "src/engine.rs".to_string(),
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
                            path: "src/ui.rs".to_string(),
                            symbol: None,
                            label: None,
                            relation: Some("renders".to_string()),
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
                },
                ChangeActor::Agent,
            )
            .unwrap();

        let seen_file = base.join("nested").join("session.seen");

        // 1. First match on `docs/spec.md` matches v1 only and writes v1.id to seen_file
        let first =
            execute_vein_match(&store, &proj.id, "docs/spec.md", Some(&seen_file), 2400).unwrap();
        assert_eq!(first.matched_count, 1);
        assert_eq!(first.matches[0].vein_id, v1.id);
        assert!(first.card_markdown.contains(&v1.id));
        assert!(seen_file.is_file());

        // 2. Repeating match on `docs/spec.md` with same seen_file suppresses v1 completely (empty card)
        let repeat =
            execute_vein_match(&store, &proj.id, "docs/spec.md", Some(&seen_file), 2400).unwrap();
        assert_eq!(repeat.matched_count, 0);
        assert!(repeat.matches.is_empty());
        assert!(repeat.card_markdown.is_empty());

        // 3. Matching `src/engine.rs` (covered by both v1 and v2) filters out already-seen v1, returning only v2
        let second =
            execute_vein_match(&store, &proj.id, "src/engine.rs", Some(&seen_file), 2400).unwrap();
        assert_eq!(second.matched_count, 1);
        assert_eq!(second.matches[0].vein_id, v2.id);
        assert!(second.card_markdown.contains(&v2.id));
        assert!(!second.card_markdown.contains(&v1.id));

        // 4. Repeating match on `src/engine.rs` now returns 0 unseen matches
        let third =
            execute_vein_match(&store, &proj.id, "src/engine.rs", Some(&seen_file), 2400).unwrap();
        assert_eq!(third.matched_count, 0);
        assert!(third.card_markdown.is_empty());

        // 5. Without seen_file, `--max-chars` truncates card cleanly preserving UTF-8 boundaries
        let truncated = execute_vein_match(&store, &proj.id, "src/engine.rs", None, 90).unwrap();
        assert_eq!(truncated.matched_count, 2);
        assert!(truncated.card_markdown.chars().count() <= 90);
        assert!(truncated.card_markdown.ends_with("… (truncated)"));

        // 6. Verify clap parses vein match positional, --path, and todo --related-doc flags cleanly
        let parsed_match_flag = Cli::try_parse_from([
            "ambervein-cli",
            "vein",
            "match",
            "demo",
            "--path",
            "src/engine.rs",
            "--seen-file",
            "s.seen",
            "--max-chars",
            "500",
        ]);
        assert!(parsed_match_flag.is_ok());
        let parsed_match_pos =
            Cli::try_parse_from(["ambervein-cli", "vein", "match", "demo", "src/engine.rs"]);
        assert!(parsed_match_pos.is_ok());
        let parsed_match_hook = Cli::try_parse_from([
            "ambervein-cli",
            "vein",
            "match",
            "demo",
            "--hook-stdin",
            "--max-chars",
            "2400",
        ]);
        assert!(parsed_match_hook.is_ok());
        // `--hook-stdin` must reject conflicting explicit `--path`
        let parsed_match_conflict = Cli::try_parse_from([
            "ambervein-cli",
            "vein",
            "match",
            "demo",
            "--hook-stdin",
            "--path",
            "src/engine.rs",
        ]);
        assert!(parsed_match_conflict.is_err());

        // Verify zero-jq --hook-stdin JSON payload parsing, empty file_path fallback & session_id sanitization/truncation
        let (hp, sid) = parse_hook_stdin_payload(
            r#"{"session_id":"sess_01-ABC","tool_input":{"file_path":"src/engine.rs"}}"#,
        )
        .expect("valid PreToolUse payload must parse");
        assert_eq!(hp, "src/engine.rs");
        assert_eq!(sid, "sess_01-ABC");

        let (hp_fb, _) = parse_hook_stdin_payload(
            r#"{"session_id":"s2","tool_input":{"file_path":"   ","path":"docs/spec.md"}}"#,
        )
        .expect("blank file_path must fall back to tool_input.path");
        assert_eq!(hp_fb, "docs/spec.md");

        // Multi-host stdin JSON shapes (e.g. Gemini CLI / Cursor / Antigravity / generic)
        let (hp_alt, sid_alt) = parse_hook_stdin_payload(
            r#"{"conversationId":"conv_99","arguments":{"file_path":"src/engine.rs"}}"#,
        )
        .expect("arguments.file_path + conversationId must parse");
        assert_eq!(hp_alt, "src/engine.rs");
        assert_eq!(sid_alt, "conv_99");

        let (hp_top, sid_top) = parse_hook_stdin_payload(
            r#"{"sessionId":"s_top","target_file":"src/ui.tsx"}"#,
        )
        .expect("top-level target_file + sessionId must parse");
        assert_eq!(hp_top, "src/ui.tsx");
        assert_eq!(sid_top, "s_top");

        let long_sid = "a".repeat(90);
        let (_, sid_trunc) = parse_hook_stdin_payload(&format!(
            r#"{{"session_id":"{}","tool_input":{{"file_path":"src/engine.rs"}}}}"#,
            long_sid
        ))
        .expect("long session_id must truncate to 64 chars");
        assert_eq!(sid_trunc.len(), 64);

        let (hp2, sid2) = parse_hook_stdin_payload(
            r#"{"session_id":"../../etc/passwd!@#","tool_input":{"path":"docs/spec.md"}}"#,
        )
        .expect("fallback tool_input.path must parse");
        assert_eq!(hp2, "docs/spec.md");
        assert_eq!(sid2, "etcpasswd");
        assert!(!sid2.contains(".."));
        assert!(!sid2.contains('/'));

        let (_, sid_default) = parse_hook_stdin_payload(
            r#"{"session_id":"///...","tool_input":{"file_path":"src/engine.rs"}}"#,
        )
        .expect("empty sanitized sid must fall back to default");
        assert_eq!(sid_default, "default");
        assert!(parse_hook_stdin_payload(r#"{"tool_input":{}}"#).is_none());
        assert!(parse_hook_stdin_payload("not-json").is_none());

        // End-to-end verification of `run_hook_stdin_match` (stdin -> L2 output -> session dedup -> non-blocking error fallback)
        let e2e_store_path = store.store_path().to_path_buf();
        let e2e_sid = format!("e2e_{}", std::process::id());
        let e2e_seen = build_default_hook_seen_path(&e2e_store_path, &proj.name, &e2e_sid);
        let _ = std::fs::remove_file(&e2e_seen);
        let _ = std::fs::remove_file(format!("{}.lock", e2e_seen.display()));

        let e2e_payload = format!(
            r#"{{"session_id":"{}","tool_input":{{"file_path":"{}"}}}}"#,
            e2e_sid,
            repo.join("src/engine.rs")
                .to_string_lossy()
                .replace('\\', "\\\\")
        );

        let first_out =
            run_hook_stdin_match(&e2e_store_path, &proj.name, &e2e_payload, None, 2400, false)
                .expect("first --hook-stdin must succeed")
                .expect("first --hook-stdin must emit matched L2 veins");
        assert!(first_out.contains("Spec To Engine"));
        assert!(first_out.contains("Engine To UI"));

        let second_out =
            run_hook_stdin_match(&e2e_store_path, &proj.name, &e2e_payload, None, 2400, false)
                .expect("second --hook-stdin must succeed");
        assert!(
            second_out.is_none(),
            "second --hook-stdin in same session must deduplicate to None"
        );

        // Empty/invalid stdin returns None without opening store (and returns Err in --json mode)
        let corrupt_store = base.join("corrupt_store.json");
        std::fs::write(&corrupt_store, "{not valid json").unwrap();
        assert!(
            run_hook_stdin_match(&corrupt_store, &proj.name, "{}", None, 2400, false)
                .unwrap()
                .is_none()
        );
        assert!(run_hook_stdin_match(&corrupt_store, &proj.name, "{}", None, 2400, true).is_err());

        // Missing project and corrupt store must return Ok(None) silently in non-JSON mode
        assert!(run_hook_stdin_match(
            &e2e_store_path,
            "NonExistentProjectXYZ",
            &e2e_payload,
            None,
            2400,
            false
        )
        .unwrap()
        .is_none());
        assert!(
            run_hook_stdin_match(&corrupt_store, &proj.name, &e2e_payload, None, 2400, false)
                .unwrap()
                .is_none()
        );

        // Cleanup default temp seen file + lock created by e2e test
        let _ = std::fs::remove_file(&e2e_seen);
        let _ = std::fs::remove_file(format!("{}.lock", e2e_seen.display()));
        let parsed_todo_docs = Cli::try_parse_from([
            "ambervein-cli",
            "todo",
            "add",
            "demo",
            "--title",
            "WithDocs",
            "--related-doc",
            "docs/spec.md",
            "--related-doc",
            "README.md",
            "--pin",
            "src/engine.rs:L10::Check boundary",
            "--evidence",
            "artifacts/shot.png",
        ]);
        assert!(parsed_todo_docs.is_ok());

        let parsed_todo_update = Cli::try_parse_from([
            "ambervein-cli",
            "todo",
            "update",
            "demo",
            "todo-1",
            "--resolve-pin",
            "pin-12345678",
        ]);
        assert!(parsed_todo_update.is_ok());

        let parsed_discover = Cli::try_parse_from([
            "ambervein-cli",
            "guardrail",
            "discover",
            "demo",
            "--limit",
            "10",
            "--include-guarded",
            "--locale",
            "en",
        ]);
        assert!(parsed_discover.is_ok());

        let pin = parse_cli_pin("src/engine.rs:L10::Check boundary").unwrap();
        assert_eq!(pin.target, "src/engine.rs:L10");
        assert_eq!(pin.comment, "Check boundary");
        assert!(parse_cli_pin("missing-separator").is_err());

        let t = store
            .add_todo_extended(
                &proj.id,
                "Human Output Todo".to_string(),
                Some("src/engine.rs".to_string()),
                None,
                TodoPriority::High,
                "AI".to_string(),
                None,
                None,
                vec![],
                None,
                None,
                None,
                None,
                vec![],
                TodoReviewExtensions {
                    verification_matrix: Some(vec![TodoVerificationItem {
                        id: "ver-1".to_string(),
                        scenario: "Smoke".to_string(),
                        expected: "Passes".to_string(),
                        command: Some("cargo test".to_string()),
                        status: VerificationStatus::Pass,
                        note: None,
                    }]),
                    review_pins: Some(vec![pin]),
                    evidences: Some(vec![TodoEvidenceItem {
                        id: "ev-1".to_string(),
                        path: "artifacts/shot.png".to_string(),
                        kind: TodoEvidenceKind::Other,
                        label: Some("Shot".to_string()),
                        created_at: String::new(),
                    }]),
                    resolve_pin_ids: None,
                },
            )
            .unwrap();
        let pkg = store.get_todo_handoff(&proj.id, &t.id).unwrap();
        let human = format_todo_handoff_human(&pkg);
        assert!(human.contains("Open Review Pins: 1 (total: 1)"));
        assert!(human.contains("Check boundary"));
        assert!(human.contains("Verification Matrix (1 total: 1 pass"));
        assert!(human.contains("artifacts/shot.png"));

        let _ = std::fs::remove_dir_all(&base);
    }
}
