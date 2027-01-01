use super::link_hints::is_logical_path_alive;
use super::{DOC_DRIFT_LINE_THRESHOLD, MAX_DRIFT_SAMPLE_FILES};
use crate::git_ops::{GitAuditFileChange, GitFileKind};
use crate::guardrails::rust_facade_owns_submodule;
use crate::models::{DocDriftTriggerKind, GuardrailOrigin, LinkKind, NodeLink, Project};
use crate::scanner::{
    normalize_rel, rel_eq_normalized as rel_eq_ci, resolve_node_path, validate_rel_path,
};

pub(super) fn path_matches_anchor(changed_path: &str, anchor: &str) -> bool {
    let c = normalize_rel(changed_path);
    let a = normalize_rel(anchor);
    if c.is_empty() || a.is_empty() {
        return false;
    }
    if rel_eq_ci(&c, &a) {
        return true;
    }
    let prefix = format!("{}/", a);
    #[cfg(windows)]
    {
        c.len() > prefix.len()
            && c.get(..prefix.len())
                .is_some_and(|head| head.eq_ignore_ascii_case(&prefix))
    }
    #[cfg(not(windows))]
    {
        c.starts_with(&prefix)
    }
}

pub(super) fn node_display_alias(project: &Project, norm_path: &str) -> Option<String> {
    if let Some((_, alias)) = project
        .node_aliases
        .iter()
        .find(|(k, v)| !v.trim().is_empty() && rel_eq_ci(&normalize_rel(k), norm_path))
    {
        return Some(alias.trim().to_string());
    }
    project
        .virtual_nodes
        .iter()
        .find(|v| rel_eq_ci(&normalize_rel(&v.id), norm_path))
        .and_then(|v| v.display_name.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
}

/// Heuristic classification of whether a node path represents a documentation/planning/design spec.
/// Code/config extensions are strictly excluded so source files never masquerade as docs.
pub(super) fn is_doc_like_node(project: &Project, raw_path: &str) -> bool {
    let norm = normalize_rel(raw_path);
    if norm.is_empty() {
        return false;
    }

    let file_name = norm.rsplit('/').next().unwrap_or(&norm);
    let ext_opt = file_name
        .rsplit_once('.')
        .filter(|(stem, _)| !stem.is_empty())
        .map(|(_, ext)| ext.to_ascii_lowercase());

    if let Some(ref ext) = ext_opt {
        if matches!(
            ext.as_str(),
            "md" | "mdx"
                | "markdown"
                | "txt"
                | "rst"
                | "adoc"
                | "org"
                | "csv"
                | "doc"
                | "docx"
                | "pdf"
                | "ppt"
                | "pptx"
                | "xls"
                | "xlsx"
                | "odt"
                | "ods"
                | "odp"
        ) {
            return true;
        }
        // Explicitly exclude code, config, markup, and binary media files from folder/alias heuristics
        if matches!(
            ext.as_str(),
            "rs" | "ts"
                | "tsx"
                | "js"
                | "jsx"
                | "mjs"
                | "cjs"
                | "py"
                | "go"
                | "java"
                | "kt"
                | "swift"
                | "c"
                | "cc"
                | "cpp"
                | "h"
                | "hpp"
                | "cs"
                | "rb"
                | "php"
                | "lua"
                | "json"
                | "toml"
                | "yaml"
                | "yml"
                | "xml"
                | "css"
                | "scss"
                | "less"
                | "html"
                | "htm"
                | "sql"
                | "sh"
                | "bash"
                | "zsh"
                | "ps1"
                | "bat"
                | "cmd"
                | "lock"
                | "png"
                | "jpg"
                | "jpeg"
                | "webp"
                | "gif"
                | "svg"
                | "mp3"
                | "wav"
                | "ogg"
                | "mp4"
                | "webm"
        ) {
            return false;
        }
    }

    // For extensionless directories or virtual planning nodes, check path segments & aliases
    let lower_path = norm.to_ascii_lowercase();
    let doc_segments = [
        "docs",
        "doc",
        "documentation",
        "specs",
        "spec",
        "rfcs",
        "rfc",
        "adr",
        "adrs",
        "design",
        "designs",
        "planning",
        "plan",
        "plans",
        "roadmap",
        "proposals",
        "proposal",
        "prd",
        "gdd",
        "wiki",
        "architecture",
    ];
    for seg in lower_path.split('/') {
        if doc_segments.contains(&seg)
            || seg.ends_with("_roadmap")
            || seg.ends_with("_docs")
            || seg.ends_with("_spec")
        {
            return true;
        }
    }

    let doc_cn_keywords = [
        "立项",
        "规划",
        "策划",
        "设计文档",
        "规格",
        "架构文档",
        "路线图",
        "需求文档",
        "白皮书",
        "说明文档",
    ];
    if doc_cn_keywords.iter().any(|kw| norm.contains(kw)) {
        return true;
    }
    if let Some(alias) = node_display_alias(project, &norm) {
        if doc_cn_keywords.iter().any(|kw| alias.contains(kw)) {
            return true;
        }
    }
    false
}

/// Resolve a `NodeLink` into `(doc_path, code_anchor, explicit_watch)` if it participates in
/// Doc-Drift Radar. Respects `sync_watch` (`Some(false)` mutes, `Some(true)` forces watch,
/// `None` auto-detects non-converge doc<->code links in either direction).
pub(super) fn resolve_doc_drift_link(project: &Project, link: &NodeLink) -> Option<(String, String, bool)> {
    if link.sync_watch == Some(false) || link.kind == Some(LinkKind::Converge) {
        return None;
    }
    let from = normalize_rel(&link.from_path);
    let to = normalize_rel(&link.to_path);
    if from.is_empty() || to.is_empty() || rel_eq_ci(&from, &to) {
        return None;
    }

    let explicit = link.sync_watch == Some(true);

    let from_is_doc = is_doc_like_node(project, &from);
    let to_is_doc = is_doc_like_node(project, &to);

    let (doc_path, code_anchor) = match (from_is_doc, to_is_doc) {
        (true, false) => (from, to),
        (false, true) => (to, from),
        _ if explicit => (from, to), // Directed convention: upstream `from_path` -> downstream `to_path`
        _ => return None,
    };

    // Skip broken non-virtual doc paths (Hygiene Doctor already reports them as `BrokenLogicLink`)
    if !is_logical_path_alive(project, &doc_path) {
        return None;
    }

    Some((doc_path, code_anchor, explicit))
}

pub(super) fn change_touches_locked_guardrail(project: &Project, changed_path: &str) -> bool {
    let changed_norm = normalize_rel(changed_path);
    if changed_norm.is_empty() {
        return false;
    }
    for g in &project.arch_guardrails {
        if g.origin != GuardrailOrigin::HumanLocked {
            continue;
        }
        let g_norm = normalize_rel(&g.path);
        if g_norm.is_empty() {
            continue;
        }
        if rel_eq_ci(&changed_norm, &g_norm) || rust_facade_owns_submodule(&g_norm, &changed_norm) {
            return true;
        }
        let is_dir_anchor = validate_rel_path(&g_norm)
            .ok()
            .and_then(|v| resolve_node_path(project, &v).ok())
            .is_some_and(|p| p.is_dir());
        if is_dir_anchor && path_matches_anchor(&changed_norm, &g_norm) {
            return true;
        }
    }
    false
}

pub(super) fn doc_is_updated(changes: &[GitAuditFileChange], doc_path: &str) -> bool {
    changes.iter().any(|c| path_matches_anchor(&c.path, doc_path))
}

pub(super) fn is_doc_muted_by_node_link(project: &Project, doc_path: &str) -> bool {
    let norm_doc = normalize_rel(doc_path);
    if norm_doc.is_empty() {
        return false;
    }
    project.node_links.iter().any(|link| {
        link.sync_watch == Some(false)
            && (rel_eq_ci(&normalize_rel(&link.from_path), &norm_doc)
                || rel_eq_ci(&normalize_rel(&link.to_path), &norm_doc))
    })
}

pub(super) struct DriftChangeMetrics {
    pub(super) triggers: Vec<DocDriftTriggerKind>,
    pub(super) changed_files: Vec<String>,
    pub(super) changed_file_count: usize,
    pub(super) added_file_count: usize,
    pub(super) deleted_file_count: usize,
    pub(super) renamed_file_count: usize,
    pub(super) total_changed_lines: usize,
    pub(super) touched_guardrail: bool,
}

impl DriftChangeMetrics {
    pub(super) fn structural_file_ops(&self) -> usize {
        self.added_file_count
            + self.deleted_file_count
            + self.renamed_file_count
    }

    pub(super) fn reason_summary_en(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if self.structural_file_ops() > 0 {
            let mut ops = Vec::new();
            if self.added_file_count > 0 {
                ops.push(format!("{} added", self.added_file_count));
            }
            if self.deleted_file_count > 0 {
                ops.push(format!("{} deleted", self.deleted_file_count));
            }
            if self.renamed_file_count > 0 {
                ops.push(format!("{} renamed", self.renamed_file_count));
            }
            parts.push(ops.join("/"));
        }
        if self.touched_guardrail {
            parts.push("locked guardrail anchor touched".to_string());
        }
        if self.total_changed_lines >= DOC_DRIFT_LINE_THRESHOLD {
            parts.push(format!("{} lines changed", self.total_changed_lines));
        }
        parts.join(", ")
    }
}

pub(super) fn evaluate_matched_changes(
    project: &Project,
    matched: &[&GitAuditFileChange],
) -> Option<DriftChangeMetrics> {
    if matched.is_empty() {
        return None;
    }

    let mut added_file_count = 0usize;
    let mut deleted_file_count = 0usize;
    let mut renamed_file_count = 0usize;
    let mut total_changed_lines = 0usize;
    let mut touched_guardrail = false;

    for c in matched {
        match c.kind {
            GitFileKind::Added | GitFileKind::Untracked => added_file_count += 1,
            GitFileKind::Deleted => deleted_file_count += 1,
            GitFileKind::Renamed => renamed_file_count += 1,
            GitFileKind::Modified | GitFileKind::Conflicted => {}
        }
        total_changed_lines = total_changed_lines
            .saturating_add(c.added_lines.len())
            .saturating_add(c.deleted_line_count);
        if !touched_guardrail && change_touches_locked_guardrail(project, &c.path) {
            touched_guardrail = true;
        }
    }

    let mut triggers: Vec<DocDriftTriggerKind> = Vec::new();
    if added_file_count > 0 || deleted_file_count > 0 || renamed_file_count > 0 {
        triggers.push(DocDriftTriggerKind::StructuralFileChange);
    }
    if touched_guardrail {
        triggers.push(DocDriftTriggerKind::GuardrailAnchorTouched);
    }
    if total_changed_lines >= DOC_DRIFT_LINE_THRESHOLD {
        triggers.push(DocDriftTriggerKind::DiffThresholdExceeded);
    }

    if triggers.is_empty() {
        return None;
    }

    let mut changed_files: Vec<String> = matched.iter().map(|c| c.path.clone()).collect();
    changed_files.sort();
    changed_files.dedup();
    let changed_file_count = changed_files.len();
    changed_files.truncate(MAX_DRIFT_SAMPLE_FILES);

    Some(DriftChangeMetrics {
        triggers,
        changed_files,
        changed_file_count,
        added_file_count,
        deleted_file_count,
        renamed_file_count,
        total_changed_lines,
        touched_guardrail,
    })
}

