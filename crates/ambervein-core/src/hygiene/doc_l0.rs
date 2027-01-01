//! L0 deterministic Markdown section coordinate extraction and fact checking
//! (broken relative path references & all-done `todo-*` citations) for `doctor` and `audit`.
//! Strictly read-only: never modifies repository files and never injects dynamic text into IDE rules.

mod facts;
mod refs;
mod sections;
#[cfg(test)]
mod tests;

pub use facts::{collect_doc_l0_facts_delta, collect_doc_l0_facts_full};
pub use sections::{is_ignored_drift_change_path, resolve_doc_section_coords};
