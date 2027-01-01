pub mod aliases;
pub mod assets;
pub mod auto_subtitle;
pub mod bace;
pub mod dto;
pub mod git_ops;
pub mod git_semantic;
pub mod git_store;
pub mod guardrails;
pub mod guardrails_audit;
pub mod guardrails_compiler;
pub mod guardrails_discover;
pub mod hygiene;
pub use hygiene::{doc_l0, doctor_lite};
pub mod mcp_runtime;
pub mod migrations;
pub mod models;
pub mod neural;
pub mod office;
pub mod runtime_paths;
pub mod scanner;
pub mod source_lex;
pub mod storage_lock;
pub mod store;
pub mod templates;
pub mod vein_coverage;
pub mod veins;
pub mod version;

pub use aliases::{
    infer_builtin_alias_for_locale, infer_chinese_alias, is_chinese_locale, normalize_locale_tag,
    resolve_display_alias_for_locale,
};
pub use assets::{
    parse_byte_range, percent_decode, read_project_asset, AssetReadError, ProjectAssetPayload,
};
pub use bace::{
    compare_anchor_drift, compute_git_blob_oid_lf, evaluate_vein_semantic_drift,
    fingerprint_source_file, load_vein_anchors, prune_vein_anchors, refresh_vein_anchors,
    vein_anchors_path, VeinAnchorsFile, VeinNodeAnchor, VEIN_ANCHORS_FILENAME,
};
pub use doctor_lite::{
    evaluate_doctor_lite, DoctorLiteOutput, DOCTOR_BLOATED_FILE_LINES, DOCTOR_BUDGET_GUARDRAIL_TOK,
    DOCTOR_BUDGET_LINK_TOK, DOCTOR_BUDGET_TOTAL_TOK, DOCTOR_BUDGET_VEIN_TOK, DOCTOR_MAX_FACTS,
};
pub use dto::{
    commit_git_staged_and_bind, deserialize_double_option, normalize_optional_trimmed,
    parse_sync_watch_sentinel, parse_tristate_empty_string, read_git_node_evolution_timeline,
    resolve_semantic_commit_paths, AddCausalVeinReq, AddGuardrailReq, AddReviewReq, AddTodoReq,
    ApproveGuardrailProposalReq, ClaimTodoReq, ComputeImpactRadiusReq, CreateProjectReq,
    DryRunGuardrailPatternsReq, MatchCausalVeinsBatchReq, RejectGuardrailProposalReq,
    ReleaseTodoReq, ResolveGuardrailCollisionReq, UpdateCausalVeinReq, UpdateGuardrailReq,
    UpdateProjectSettingsReq, UpdateReviewMetaReq, UpdateTodoReq, UpsertStageReq,
};
pub use git_ops::{
    collect_git_audit_changes, collect_git_file_churn, commit_git_staged, create_git_checkpoint,
    delete_git_checkpoint, detect_git_summary, git_watch_signature, inspect_git_workspace,
    inspect_git_workspace_with_context, list_git_checkpoints, list_git_time_machine_frames,
    probe_git_dirs, read_current_branch_name,
    read_git_commit_diff, read_git_file_diff, read_git_file_diff_with_options,
    read_git_file_hunks, read_git_log,
    read_git_node_log, read_git_time_machine_snapshot, read_git_time_machine_snapshot_with_locale,
    read_head_commit_hash, restore_git_checkpoint, revert_git_file_hunk, revert_git_tracked_file,
    scan_git_large_files, stage_git_paths, unstage_git_paths, validate_commit_hash,
    CheckpointRestoreMode, CheckpointSource, CommitGitReq, CreateCheckpointReq, DiffFileAdvisory,
    DiffHunkRiskLevel, DiffHunkRiskReason, DiffLineKind, GitAuditFileChange, GitCheckpoint,
    GitCheckpointList, GitCheckpointResult, GitCommitDiff, GitCommitEntry, GitCommitFileStat,
    GitCommitResult, GitDiffHunk, GitDiffLine, GitDirProbe, GitFileDiff, GitFileHunkDiff,
    GitFileKind, GitFileStatus, GitHunkRevertResult, GitLargeFileReport, GitLargeFileWarning,
    GitLogSnapshot, GitRepoContext, GitRestoreCheckpointResult, GitRevertResult, GitStageResult,
    GitTimeMachineCheckpointBadge, GitTimeMachineFrameMeta, GitTimeMachineIndex,
    GitTimeMachineSnapshot, GitWorkspaceSnapshot, RestoreCheckpointReq, StageGitPathsReq,
    TimeMachineFrameSummary, TimeMachineStageBrief, DEFAULT_LARGE_FILE_THRESHOLD_BYTES,
};
pub use git_semantic::{
    build_node_evolution_timeline, generate_semantic_commit_message, GitNodeTimeline,
    NodeTimelineCheckpointBadge, NodeTimelineEventKind, NodeTimelineItem, SemanticCommitDraft,
    SemanticCommitReq,
};
pub use guardrails::{
    evaluate_guardrail, evaluate_project_guardrails, format_guardrail_line, format_guardrails_card,
    guardrail_matches_keyword, guardrail_matches_scope, read_guardrail_code_window,
    suggest_guardrail_symbols, symbol_exists_in_source, symbol_exists_in_text,
};
pub use guardrails_audit::{
    audit_project_guardrails, audit_project_guardrails_with_snapshot, dry_run_forbidden_patterns,
    validate_forbidden_patterns,
};
pub use guardrails_compiler::{
    apply_ide_sync, evaluate_project_logic_links, map_mcp_client_to_global_sync_target,
    normalize_ide_sync_config, preview_ide_sync, resolve_synced_guardrail_dedup,
    scope_to_cursor_slug, stable_fingerprint_hex, strip_managed_markdown_block, uninstall_ide_sync,
    upsert_managed_markdown_block, vein_id_to_cursor_slug, GuardrailDedupSummary,
};
pub use guardrails_discover::{
    discover_guardrail_candidates, GuardrailCandidateAnchor, GuardrailDiscoverReport,
    DEFAULT_DISCOVER_LIMIT, MAX_DISCOVER_LIMIT,
};
pub use hygiene::{
    audit_project_doc_drift, audit_project_doc_drift_with_snapshot, audit_project_hygiene,
    detect_doc_drift,
    evaluate_stage_done_link_hints, evaluate_todo_done_link_hints, purge_orphan_metadata,
    render_guardrail_hook_templates, render_guardrail_hook_templates_with_runtime,
    render_guardrail_hook_templates_with_runtime_and_locale, render_pre_commit_hook_template,
    render_pre_commit_hook_template_with_store, GuardrailHookTemplates, DOC_DRIFT_LINE_THRESHOLD,
};
pub use mcp_runtime::{
    absolutize_store_path, build_cold_start_canvas_sop, build_cold_start_canvas_sop_for_locale,
    detect_mcp_runtime, detect_mcp_runtime_with_locale, resolve_cli_binary_info,
    test_mcp_handshake, test_mcp_handshake_with_locale, McpHandshakeResult, McpHostCategory,
    McpHostPreset, McpRuntimeInfo, McpStdioFields,
};
pub use models::*;
pub use neural::{
    append_seen_records, build_and_store_neural_caches, build_git_history_index,
    build_neural_seen_path, build_repo_file_index, evaluate_pre_store_short_circuit,
    fast_resolve_root_for_hook, hist_cache_path, load_seen_state,
    load_slim_meta_from_ambervein_dir, mcp_seed_stamp_path, neural_cache_needs_rebuild,
    neural_path_key, neural_rebuild_stamp_path, normalize_target_path_fast, project_neural_slice,
    read_hist_cache_for_root, read_hist_cache_with_swr_for_root, read_valid_mcp_seed_stamp,
    read_wt_cache_for_root, refresh_hook_fast_mirrors, resolve_slim_project_meta_for_hook,
    spawn_debounced_neural_rebuild_thread, try_acquire_neural_rebuild_slot, write_hist_cache,
    write_mcp_seed_stamp, write_wt_cache, HistCacheRead, McpSeedStamp, NeuralHistCache,
    NeuralSliceIR, NeuralSliceOptions, NeuralTruthView, NeuralWtCache, PreStoreDecision, SeenState,
    SliceCoverage, SliceEdge, SliceLawEntry, SliceLens, SliceNode, SlicePainEntry,
    SliceSilenceGate, SliceSynapseEntry, SliceToolMode, SliceVeinEntry, SlimProjectMeta,
    BUDGET_HOOK_EDIT_TOK, BUDGET_HOOK_READ_TOK, BUDGET_MCP_HANDOFF_TOK, DEFAULT_COS_MIN_BP,
    EDGE_CO_CHANGE, EDGE_CROSS_BOUNDARY, EDGE_DOC_PAIR, EDGE_IMPORT_IN, EDGE_IMPORT_OUT,
    EDGE_TEST_PAIR, HOOK_MIN_SCOPE_DEPTH, MAX_NODE_DEGREE, MCP_SEED_STAMP_TTL_SECS,
    NEURAL_MAX_COMMITS, NEURAL_REBUILD_COOLDOWN_SECS, NEURAL_WATCHER_DEBOUNCE_SECS,
    NODE_KIND_CONFIG, NODE_KIND_DOC, NODE_KIND_PROD, NODE_KIND_TEST,
};
pub use runtime_paths::{
    estimate_tokens_canonical, runtime_cache_dir, runtime_state_dir, AdvisoryItem, AdvisorySlot,
    AnalysisCache, CachedBytesEntry, GitCommitBucketKey, WorktreeRawDiffKey,
    ADVISORY_MAX_CANONICAL_TOKENS, ADVISORY_MAX_ITEMS,
};
pub use scanner::{
    build_virtual_scan_from_entries, build_virtual_scan_from_entries_with_locale,
    read_file_preview, resolve_node_path, scan_project_tree, scan_project_tree_with_locale,
    strip_windows_verbatim_prefix, validate_rel_path, VirtualGitTreeEntry,
};
pub use store::{
    evaluate_todo_done_action_required, guardrail_inbox_path, paths_overlap,
    validate_and_normalize_pin_target, HumanApprovalSeal, ProjectStore, StoreError,
    TodoReviewExtensions, MAX_TODO_EVIDENCES, MAX_TODO_REVIEW_PINS, MAX_TODO_VERIFICATION_ITEMS,
};
pub use templates::{
    available_templates, available_templates_for_locale, build_default_stages,
    build_default_stages_for_locale, default_custom_fields, default_custom_fields_for_locale,
    infer_stage_for_path,
};
pub use veins::{
    collect_vein_covered_pairs, collect_vein_cursor_globs, compact_vein_match_result,
    compute_impact_radius, evaluate_causal_vein, evaluate_project_causal_veins,
    format_vein_detail_card, format_vein_l1_index_line, is_vein_path_alive, match_veins_for_path,
    match_veins_for_paths, normalize_query_path_for_project, truncate_vein_card,
    validate_and_normalize_vein_structure,
};
