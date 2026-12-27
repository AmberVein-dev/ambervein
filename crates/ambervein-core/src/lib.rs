pub mod aliases;
pub mod assets;
pub mod dto;
pub mod git_ops;
pub mod git_semantic;
pub mod git_store;
pub mod guardrails;
pub mod guardrails_audit;
pub mod guardrails_compiler;
pub mod guardrails_discover;
pub mod hygiene;
pub mod mcp_runtime;
pub mod migrations;
pub mod models;
pub mod office;
pub mod scanner;
pub mod storage_lock;
pub mod store;
pub mod templates;
pub mod veins;
pub mod version;

pub use aliases::{
    infer_builtin_alias_for_locale, infer_chinese_alias, is_chinese_locale, normalize_locale_tag,
    resolve_display_alias, resolve_display_alias_for_locale,
};
pub use assets::{
    parse_byte_range, percent_decode, read_project_asset, AssetReadError, ProjectAssetPayload,
};
pub use dto::{
    commit_git_staged_and_bind, deserialize_double_option, normalize_optional_trimmed,
    parse_sync_watch_sentinel, parse_tristate_empty_string, read_git_node_evolution_timeline,
    resolve_semantic_commit_paths, AddCausalVeinReq, AddGuardrailReq, AddReviewReq, AddTodoReq,
    ClaimTodoReq, ComputeImpactRadiusReq, CreateProjectReq, ReleaseTodoReq, UpdateCausalVeinReq,
    UpdateGuardrailReq, UpdateProjectSettingsReq, UpdateReviewMetaReq, UpdateTodoReq,
    UpsertStageReq,
};
pub use git_ops::{
    collect_git_audit_changes, collect_git_file_churn, commit_git_staged, create_git_checkpoint,
    delete_git_checkpoint, detect_git_summary, git_watch_signature, inspect_git_workspace, list_git_checkpoints,
    list_git_time_machine_frames, read_current_branch_name, read_git_commit_diff,
    read_git_file_diff, read_git_file_hunks, read_git_log, read_git_node_log,
    read_git_time_machine_snapshot, read_git_time_machine_snapshot_with_locale,
    read_head_commit_hash, restore_git_checkpoint,
    revert_git_file_hunk, revert_git_tracked_file, scan_git_large_files, stage_git_paths,
    unstage_git_paths, validate_commit_hash, CheckpointRestoreMode, CheckpointSource,
    CommitGitReq, CreateCheckpointReq, DiffFileAdvisory, DiffHunkRiskLevel, DiffHunkRiskReason,
    DiffLineKind, GitAuditFileChange, GitCheckpoint, GitCheckpointList, GitCheckpointResult,
    GitCommitDiff, GitCommitEntry, GitCommitFileStat, GitCommitResult, GitDiffHunk, GitDiffLine,
    GitFileDiff, GitFileHunkDiff, GitFileKind, GitFileStatus, GitHunkRevertResult,
    GitLargeFileReport, GitLargeFileWarning, GitLogSnapshot, GitRestoreCheckpointResult,
    GitRevertResult, GitStageResult, GitTimeMachineCheckpointBadge, GitTimeMachineFrameMeta,
    GitTimeMachineIndex, GitTimeMachineSnapshot, GitWorkspaceSnapshot, RestoreCheckpointReq,
    StageGitPathsReq, TimeMachineFrameSummary, TimeMachineStageBrief,
    DEFAULT_LARGE_FILE_THRESHOLD_BYTES,
};
pub use git_semantic::{
    build_node_evolution_timeline, generate_semantic_commit_message, GitNodeTimeline,
    NodeTimelineCheckpointBadge, NodeTimelineEventKind, NodeTimelineItem, SemanticCommitDraft,
    SemanticCommitReq,
};
pub use guardrails::{
    evaluate_guardrail, evaluate_project_guardrails, format_guardrail_line, format_guardrails_card,
    guardrail_matches_keyword, guardrail_matches_scope, symbol_exists_in_text,
};
pub use guardrails_audit::{audit_project_guardrails, validate_forbidden_patterns};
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
    audit_project_doc_drift, audit_project_hygiene, detect_doc_drift,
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
pub use scanner::{
    build_virtual_scan_from_entries, build_virtual_scan_from_entries_with_locale, is_path_locked,
    read_file_preview, resolve_node_path, scan_project_tree, scan_project_tree_with_locale,
    strip_windows_verbatim_prefix, validate_rel_path, VirtualGitTreeEntry,
};
pub use store::{
    evaluate_todo_done_action_required, paths_overlap, validate_and_normalize_pin_target,
    ProjectStore, StoreError, TodoReviewExtensions, MAX_TODO_EVIDENCES, MAX_TODO_REVIEW_PINS,
    MAX_TODO_VERIFICATION_ITEMS,
};
pub use templates::{
    available_templates, available_templates_for_locale, build_default_stages,
    build_default_stages_for_locale, default_custom_fields, default_custom_fields_for_locale,
    infer_stage_for_path,
};
pub use veins::{
    collect_vein_covered_pairs, collect_vein_cursor_globs, compute_impact_radius,
    evaluate_causal_vein, evaluate_project_causal_veins, format_vein_detail_card,
    format_vein_l1_index_line, is_vein_path_alive, match_veins_for_path, match_veins_for_paths,
    normalize_query_path_for_project, truncate_vein_card, validate_and_normalize_vein_structure,
};
