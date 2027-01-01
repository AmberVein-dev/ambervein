//! Zero-token workspace hygiene, read-only doctor, doc-drift radar, L0 doc facts, and
//! opt-in hook templates. Preserves all public symbols on `crate::hygiene` via cohesive submodules.

pub mod doc_l0;
pub mod doctor_lite;

mod doc_drift;
mod doc_drift_sources;
mod doc_drift_vein;
mod doctor;
mod hooks;
mod link_hints;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_drift;
#[cfg(test)]
mod tests_hygiene;

/// Minimum total changed lines (insertions + deletions) across a linked code subtree to trigger
/// `DiffThresholdExceeded` when no files were added/deleted and no locked guardrail anchor was touched.
pub const DOC_DRIFT_LINE_THRESHOLD: usize = 40;
pub(super) const MAX_DRIFT_SAMPLE_FILES: usize = 5;
pub(super) const NOISY_DIR_FILE_THRESHOLD: usize = 30;
pub(super) const MAX_BOUNDED_DIR_VISITS: usize = 2000;
pub(super) const PROXIMITY_DOC_WHITELIST: [&str; 4] = [
    "README.md",
    "ARCHITECTURE.md",
    "SPEC.md",
    "DESIGN.md",
];

pub use doc_drift_sources::{
    audit_project_doc_drift, audit_project_doc_drift_with_snapshot, detect_doc_drift,
};
pub use doctor::{audit_project_hygiene, purge_orphan_metadata};
pub use hooks::{
    render_guardrail_hook_templates, render_guardrail_hook_templates_with_runtime,
    render_guardrail_hook_templates_with_runtime_and_locale, render_pre_commit_hook_template,
    render_pre_commit_hook_template_with_store, GuardrailHookTemplates,
};
pub use link_hints::{evaluate_stage_done_link_hints, evaluate_todo_done_link_hints};
