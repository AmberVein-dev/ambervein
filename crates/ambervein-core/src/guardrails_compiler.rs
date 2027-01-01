//! Compile-to-IDE non-destructive managed-block compiler and zero-residue uninstaller.
//! Preserves all `gr-07656f3b` public entrypoints (`preview_ide_sync`, `apply_ide_sync`,
//! `uninstall_ide_sync`) via this Rust facade while delegating to cohesive submodules.

mod fs_safety;
mod markdown;
mod render;
mod sync;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_safety;

use crate::models::IdeSyncFileAction;

pub const MANAGED_BLOCK_START_PREFIX: &str = "<!-- ambervein:guardrails:start";
pub const MANAGED_BLOCK_END: &str = "<!-- ambervein:guardrails:end -->";

pub(super) const EXCLUDE_BLOCK_START: &str = "# ambervein:guardrails:start";
pub(super) const EXCLUDE_BLOCK_END: &str = "# ambervein:guardrails:end";

pub(super) const CURSOR_RULES_DIR: &str = ".cursor/rules";
pub(super) const CURSOR_FILE_PREFIX: &str = "ambervein-guardrails-";
pub(super) const CURSOR_VEIN_FILE_PREFIX: &str = "ambervein-vein-";
pub(super) const CURSOR_FILE_EXT: &str = ".mdc";
pub(super) const AGENTS_RULES_PATH: &str = ".agents/rules/ambervein-guardrails.md";

pub(super) const MAX_COMPILED_LOGIC_LINKS: usize = 24;
pub(super) const MAX_LOGIC_NOTE_CHARS: usize = 140;
pub(super) const MAX_LOGIC_ALIAS_CHARS: usize = 28;

/// Internal compiled file operation ready for preview or atomic execution.
pub(super) struct PlannedFileOp {
    pub(super) relative_path: String,
    pub(super) target_label: String,
    pub(super) action: IdeSyncFileAction,
    pub(super) managed_block_only: bool,
    pub(super) guardrail_count: usize,
    pub(super) existing_content: Option<String>,
    pub(super) next_content: Option<String>,
    pub(super) is_git_exclude: bool,
}

pub use fs_safety::{
    normalize_ide_sync_config, scope_to_cursor_slug, stable_fingerprint_hex, vein_id_to_cursor_slug,
};
pub use markdown::{
    evaluate_project_logic_links, strip_managed_markdown_block, upsert_managed_markdown_block,
};
pub(crate) use render::format_compiled_logic_line;
pub use sync::{
    apply_ide_sync, map_mcp_client_to_global_sync_target, preview_ide_sync,
    resolve_synced_guardrail_dedup, uninstall_ide_sync, GuardrailDedupSummary,
};
