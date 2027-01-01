use super::{
    EXCLUDE_BLOCK_END, EXCLUDE_BLOCK_START, MANAGED_BLOCK_END, MANAGED_BLOCK_START_PREFIX,
    MAX_COMPILED_LOGIC_LINKS,
};
use crate::models::{BrokenLogicLinkItem, LinkKind, NodeLink, NodeRole, Project};
use crate::scanner::{
    normalize_rel, rel_eq_normalized as rel_eq_ci, resolve_node_path, validate_rel_path, ScanError,
};

/// Extract the `hash=<hex>` value from an existing managed block start marker if present.
pub(super) fn extract_managed_block_hash(content: &str) -> Option<String> {
    let start = content.find(MANAGED_BLOCK_START_PREFIX)?;
    let tail = &content[start..];
    let end_tag = tail.find("-->")?;
    let header = &tail[..end_tag];
    let hash_pos = header.find("hash=")?;
    let after = &header[hash_pos + 5..];
    let token: String = after
        .chars()
        .take_while(|c| c.is_ascii_hexdigit())
        .collect();
    if token.is_empty() {
        None
    } else {
        Some(token)
    }
}

/// Replace or append an idempotent managed block inside a Markdown document, preserving all user prose.
pub fn upsert_managed_markdown_block(existing: Option<&str>, block: &str) -> String {
    let Some(raw) = existing else {
        return format!("{}\n", block.trim_end());
    };

    if let Some(start_idx) = raw.find(MANAGED_BLOCK_START_PREFIX) {
        if let Some(end_rel) = raw[start_idx..].find(MANAGED_BLOCK_END) {
            let end_idx = start_idx + end_rel + MANAGED_BLOCK_END.len();
            let mut out = String::with_capacity(raw.len() + block.len());
            out.push_str(&raw[..start_idx]);
            out.push_str(block.trim_end());
            out.push_str(&raw[end_idx..]);
            if !out.ends_with('\n') {
                out.push('\n');
            }
            return out;
        }
    }

    // No existing block: append cleanly with a blank line separator
    let trimmed = raw.trim_end_matches(['\r', '\n']);
    if trimmed.is_empty() {
        format!("{}\n", block.trim_end())
    } else {
        format!("{}\n\n{}\n", trimmed, block.trim_end())
    }
}

/// Remove an AmberVein managed block from a Markdown document.
/// Returns `Ok(None)` if no managed block existed, `Ok(Some(None))` if removing the block leaves an
/// empty file (caller may delete the file), or `Ok(Some(Some(remaining)))` if user prose remains.
pub fn strip_managed_markdown_block(raw: &str) -> Option<Option<String>> {
    let start_idx = raw.find(MANAGED_BLOCK_START_PREFIX)?;
    let end_rel = raw[start_idx..].find(MANAGED_BLOCK_END)?;
    let end_idx = start_idx + end_rel + MANAGED_BLOCK_END.len();

    let before = raw[..start_idx].trim_end_matches(['\r', '\n']);
    let after = raw[end_idx..].trim_start_matches(['\r', '\n']);

    let combined = match (before.is_empty(), after.is_empty()) {
        (true, true) => return Some(None),
        (true, false) => format!("{}\n", after.trim_end_matches(['\r', '\n'])),
        (false, true) => format!("{}\n", before),
        (false, false) => format!("{}\n\n{}\n", before, after.trim_end_matches(['\r', '\n'])),
    };
    Some(Some(combined))
}

pub(super) fn upsert_exclude_block(existing: Option<&str>, patterns: &[String]) -> String {
    let block = if patterns.is_empty() {
        String::new()
    } else {
        let mut lines = Vec::with_capacity(patterns.len() + 2);
        lines.push(EXCLUDE_BLOCK_START.to_string());
        for p in patterns {
            lines.push(p.clone());
        }
        lines.push(EXCLUDE_BLOCK_END.to_string());
        lines.join("\n")
    };

    let Some(raw) = existing else {
        return if block.is_empty() {
            String::new()
        } else {
            format!("{}\n", block)
        };
    };

    if let Some(start_idx) = raw.find(EXCLUDE_BLOCK_START) {
        if let Some(end_rel) = raw[start_idx..].find(EXCLUDE_BLOCK_END) {
            let end_idx = start_idx + end_rel + EXCLUDE_BLOCK_END.len();
            if block.is_empty() {
                let before = raw[..start_idx].trim_end_matches(['\r', '\n']);
                let after = raw[end_idx..].trim_start_matches(['\r', '\n']);
                return match (before.is_empty(), after.is_empty()) {
                    (true, true) => String::new(),
                    (true, false) => format!("{}\n", after.trim_end_matches(['\r', '\n'])),
                    (false, true) => format!("{}\n", before),
                    (false, false) => format!("{}\n\n{}\n", before, after.trim_end_matches(['\r', '\n'])),
                };
            }
            let mut out = String::with_capacity(raw.len() + block.len());
            out.push_str(&raw[..start_idx]);
            out.push_str(&block);
            out.push_str(&raw[end_idx..]);
            if !out.ends_with('\n') {
                out.push('\n');
            }
            return out;
        }
    }

    if block.is_empty() {
        return raw.to_string();
    }

    let trimmed = raw.trim_end_matches(['\r', '\n']);
    if trimmed.is_empty() {
        format!("{}\n", block)
    } else {
        format!("{}\n\n{}\n", trimmed, block)
    }
}

fn is_converge_role(project: &Project, norm_path: &str) -> bool {
    if project
        .node_roles
        .iter()
        .any(|(k, r)| *r == NodeRole::Converge && rel_eq_ci(&normalize_rel(k), norm_path))
    {
        return true;
    }
    project.virtual_nodes.iter().any(|v| {
        v.role == Some(NodeRole::Converge) && rel_eq_ci(&normalize_rel(&v.id), norm_path)
    })
}

fn is_converge_logic_link(project: &Project, link: &NodeLink) -> bool {
    if link.kind == Some(LinkKind::Converge) {
        return true;
    }
    let from_norm = normalize_rel(&link.from_path);
    let to_norm = normalize_rel(&link.to_path);
    is_converge_role(project, &to_norm) || is_converge_role(project, &from_norm)
}

fn check_logic_endpoint_alive(project: &Project, raw_path: &str) -> Result<String, String> {
    let norm = normalize_rel(raw_path);
    if norm.is_empty() {
        return Ok(String::new());
    }
    if project
        .hidden_nodes
        .iter()
        .any(|h| rel_eq_ci(&normalize_rel(h), &norm))
    {
        return Err("node is logically hidden on the map".to_string());
    }
    if project
        .virtual_nodes
        .iter()
        .any(|v| rel_eq_ci(&normalize_rel(&v.id), &norm))
    {
        return Ok(norm);
    }
    let validated = validate_rel_path(&norm).map_err(|_| "invalid or out-of-root path".to_string())?;
    match resolve_node_path(project, &validated) {
        Ok(_) => Ok(validated),
        Err(ScanError::OutsideRoot) => {
            Err("path escapes project root or symlink boundary".to_string())
        }
        Err(_) => Err("path does not exist on disk".to_string()),
    }
}

/// Zero-token Rust freshness evaluator for architecture/causal `node_links`.
/// Excludes project-management `Converge` milestone lines; checks both endpoints via
/// `hidden_nodes`, `virtual_nodes`, and `validate_rel_path` + `resolve_node_path`.
/// Returns `(fresh_links, broken_links)` in deterministic sorted order.
pub fn evaluate_project_logic_links(
    project: &Project,
) -> (Vec<NodeLink>, Vec<BrokenLogicLinkItem>) {
    let mut fresh: Vec<NodeLink> = Vec::new();
    let mut broken: Vec<BrokenLogicLinkItem> = Vec::new();

    for lnk in &project.node_links {
        if is_converge_logic_link(project, lnk) {
            continue;
        }
        let from_res = check_logic_endpoint_alive(project, &lnk.from_path);
        let to_res = check_logic_endpoint_alive(project, &lnk.to_path);

        match (from_res, to_res) {
            (Ok(from_norm), Ok(to_norm)) => {
                let mut clean = lnk.clone();
                clean.from_path = from_norm;
                clean.to_path = to_norm;
                fresh.push(clean);
            }
            (from_r, to_r) => {
                let mut reasons = Vec::new();
                if let Err(err) = from_r {
                    reasons.push(format!("Source '{}': {}", lnk.from_path, err));
                }
                if let Err(err) = to_r {
                    reasons.push(format!("Target '{}': {}", lnk.to_path, err));
                }
                broken.push(BrokenLogicLinkItem {
                    id: lnk.id.clone(),
                    from_path: lnk.from_path.clone(),
                    to_path: lnk.to_path.clone(),
                    label: lnk.label.clone(),
                    reason: reasons.join("; "),
                });
            }
        }
    }

    fresh.sort_by(|a, b| {
        a.from_path
            .cmp(&b.from_path)
            .then_with(|| a.to_path.cmp(&b.to_path))
            .then_with(|| a.label.cmp(&b.label))
            .then_with(|| a.id.cmp(&b.id))
    });
    fresh.truncate(MAX_COMPILED_LOGIC_LINKS);

    broken.sort_by(|a, b| {
        a.from_path
            .cmp(&b.from_path)
            .then_with(|| a.to_path.cmp(&b.to_path))
            .then_with(|| a.id.cmp(&b.id))
    });

    (fresh, broken)
}

