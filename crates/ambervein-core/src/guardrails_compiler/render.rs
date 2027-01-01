use super::fs_safety::safe_target_path;
use super::{
    CURSOR_FILE_EXT, CURSOR_FILE_PREFIX, CURSOR_RULES_DIR, CURSOR_VEIN_FILE_PREFIX,
    MANAGED_BLOCK_END, MANAGED_BLOCK_START_PREFIX, MAX_LOGIC_ALIAS_CHARS, MAX_LOGIC_NOTE_CHARS,
};
use crate::models::{CausalVein, GuardrailOrigin, GuardrailStatusView, NodeLink, Project};
use crate::scanner::{normalize_rel, rel_eq_normalized as rel_eq_ci};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

fn truncate_single_line(raw: &str, max_chars: usize) -> String {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= max_chars {
        collapsed
    } else {
        let taken: String = collapsed.chars().take(max_chars).collect();
        format!("{}…", taken.trim_end())
    }
}

fn lookup_node_alias<'a>(project: &'a Project, norm_path: &str) -> Option<&'a str> {
    if let Some(exact) = project.node_aliases.get(norm_path) {
        let trimmed = exact.trim();
        if !trimmed.is_empty() {
            return Some(trimmed);
        }
    }
    project
        .node_aliases
        .iter()
        .find(|(k, v)| !v.trim().is_empty() && rel_eq_ci(&normalize_rel(k), norm_path))
        .map(|(_, v)| v.trim())
}

fn format_endpoint_with_alias(project: &Project, norm_path: &str) -> String {
    if norm_path.is_empty() {
        return "`<root>`".to_string();
    }
    if let Some(alias) = lookup_node_alias(project, norm_path) {
        let short = truncate_single_line(alias, MAX_LOGIC_ALIAS_CHARS);
        format!("`{}` ({})", norm_path, short)
    } else {
        format!("`{}`", norm_path)
    }
}

pub(crate) fn format_compiled_logic_line(project: &Project, link: &NodeLink) -> String {
    let from_s = format_endpoint_with_alias(project, &link.from_path);
    let to_s = format_endpoint_with_alias(project, &link.to_path);
    let label = if link.label.trim().is_empty() {
        "related"
    } else {
        link.label.trim()
    };
    let clean_note = link
        .note
        .as_deref()
        .map(|n| truncate_single_line(n, MAX_LOGIC_NOTE_CHARS))
        .filter(|n| !n.is_empty());
    match clean_note {
        Some(note) => format!("- {} --[{}]--> {}：{}", from_s, label, to_s, note),
        None => format!("- {} --[{}]--> {}", from_s, label, to_s),
    }
}

fn push_logic_map_section(
    lines: &mut Vec<String>,
    project: &Project,
    vein_l1_lines: &[String],
    logic_links: &[NodeLink],
) {
    if vein_l1_lines.is_empty() {
        // Case A (Legacy project: 0 compiled L1 veins)
        if logic_links.is_empty() {
            return;
        }
        lines.push(String::new());
        lines.push("### Core Logic Map (Cross-Layer Causal Chains · Rust Verified)".to_string());
        lines.push(
            "> Follow these verified cross-layer chains before broad grep/ls exploration; broken paths are filtered out automatically."
                .to_string(),
        );
        for lnk in logic_links {
            lines.push(format_compiled_logic_line(project, lnk));
        }
        return;
    }

    // Case B (Project has >= 1 compiled L1 veins)
    lines.push(String::new());
    lines.push("### Core Causal Veins (L1 Hot Index · Rust Verified)".to_string());
    let proj_lit = serde_json::to_string(&project.name)
        .unwrap_or_else(|_| format!("\"{}\"", project.name));
    lines.push(format!(
        "> Single-line causal skeletons (visual layout & deep branches folded into L2). Call MCP `vein(project={proj}, action=\"match\", path=\"<file>\")` (or CLI `ambervein-cli vein match {proj} --path <file>`) or `todo(action=\"get\")` for full L2 branch details.",
        proj = proj_lit
    ));
    for line in vein_l1_lines {
        lines.push(line.clone());
    }

    if !logic_links.is_empty() {
        lines.push(String::new());
        lines.push("### Additional Logic Links (Rust Verified)".to_string());
        for lnk in logic_links {
            lines.push(format_compiled_logic_line(project, lnk));
        }
    }
}

/// Format one compiled guardrail bullet line (ultra-compact density matching `guardrails_card`).
fn format_compiled_line(view: &GuardrailStatusView) -> String {
    let g = &view.guardrail;
    let sym_suffix = if g.symbols.is_empty() {
        String::new()
    } else {
        format!("#{}", g.symbols.join(","))
    };
    let clean_anti = g
        .anti_pattern
        .trim()
        .trim_start_matches('⛔')
        .trim_start_matches([':', '：', ' ']);
    let origin_tag = if g.origin == GuardrailOrigin::AiDiscovered {
        "[Pending Review] "
    } else {
        ""
    };
    format!(
        "- {}{}{sym}：{} — ⛔{}",
        origin_tag,
        g.path,
        g.title.trim(),
        clean_anti,
        sym = sym_suffix
    )
}

/// Build the deterministic rule body (hash-covered, free of volatile timestamps).
pub(super) fn build_markdown_body(
    project: &Project,
    views: &[&GuardrailStatusView],
    vein_l1_lines: &[String],
    logic_links: &[NodeLink],
) -> String {
    let mut lines = Vec::new();
    let has_logic_map = !vein_l1_lines.is_empty() || !logic_links.is_empty();
    let heading = if !has_logic_map {
        format!("## AmberVein Architecture Guardrails ({})", project.name)
    } else {
        format!("## AmberVein Architecture Map & Guardrails ({})", project.name)
    };
    lines.push(heading);
    lines.push(
        "> Auto-compiled read-only rules from AmberVein (SSOT · Rust freshness verified). **Locked Zone vs. Exploration Zone**: strictly obey locked guardrails below (never bypass or downgrade); outside these protected modules, refactor boldly and cleanly without stacking legacy compatibility patches — edit/approve in AmberVein Guardrails Desk."
            .to_string(),
    );

    push_logic_map_section(&mut lines, project, vein_l1_lines, logic_links);

    if views.is_empty() {
        if !has_logic_map {
            lines.push("- (No active verified guardrails for this project)".to_string());
        }
        return lines.join("\n");
    }

    // Group cleanly: Global first, then each scope alphabetically
    let mut grouped: BTreeMap<Option<String>, Vec<&GuardrailStatusView>> = BTreeMap::new();
    for v in views {
        grouped.entry(v.guardrail.scope.clone()).or_default().push(*v);
    }

    for (scope, items) in grouped {
        let heading = match scope {
            None => "### Global".to_string(),
            Some(sc) => format!("### Scope: `{}`", sc),
        };
        lines.push(String::new());
        lines.push(heading);
        for item in items {
            lines.push(format_compiled_line(item));
        }
    }

    lines.join("\n")
}

/// Build the deterministic rule body for a single Cursor `.mdc` file (global or one scope).
pub(super) fn build_cursor_body(
    project: &Project,
    scope: Option<&str>,
    views: &[&GuardrailStatusView],
    vein_l1_lines: &[String],
    logic_links: &[NodeLink],
) -> String {
    let scope_label = scope.unwrap_or("Global");
    let has_logic_map = !vein_l1_lines.is_empty() || !logic_links.is_empty();
    let mut lines = Vec::with_capacity(views.len() + vein_l1_lines.len() + logic_links.len() + 8);
    lines.push(format!(
        "# AmberVein Architecture Guardrails — {} ({})",
        project.name, scope_label
    ));
    lines.push(
        "> Auto-compiled read-only rules from AmberVein (SSOT · Rust freshness verified). **Locked Zone vs. Exploration Zone**: strictly obey locked guardrails below (never bypass or downgrade); outside these protected modules, refactor boldly without stacking legacy patches — do not hand-edit; approve or update in AmberVein."
            .to_string(),
    );
    if scope.is_none() {
        push_logic_map_section(&mut lines, project, vein_l1_lines, logic_links);
    }
    if !views.is_empty() {
        lines.push(String::new());
        if scope.is_none() && has_logic_map {
            lines.push("### Global Guardrails".to_string());
        }
        for v in views {
            lines.push(format_compiled_line(v));
        }
    }
    lines.join("\n")
}

pub(super) fn wrap_managed_block(body: &str, hash: &str, synced_date: &str) -> String {
    format!(
        "{} hash={} synced={} -->\n{}\n{}",
        MANAGED_BLOCK_START_PREFIX,
        hash,
        synced_date,
        body.trim_end(),
        MANAGED_BLOCK_END
    )
}

fn sanitize_frontmatter_inline(raw: &str) -> String {
    raw.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace("---", "—")
}

pub(super) fn wrap_cursor_mdc(
    project_name: &str,
    scope: Option<&str>,
    body: &str,
    hash: &str,
    synced_date: &str,
) -> String {
    let frontmatter = match scope {
        None => format!(
            "---\ndescription: AmberVein Architecture Guardrails for {} (Global)\nalwaysApply: true\n---",
            project_name
        ),
        Some(sc) => format!(
            "---\ndescription: AmberVein Architecture Guardrails for {} (scope: {})\nglobs:\n  - \"{}/**\"\nalwaysApply: false\n---",
            project_name, sc, sc
        ),
    };
    format!(
        "{}\n\n{}\n",
        frontmatter,
        wrap_managed_block(body, hash, synced_date)
    )
}

pub(super) fn wrap_cursor_vein_mdc(
    vein: &CausalVein,
    globs: &[String],
    body: &str,
    hash: &str,
    synced_date: &str,
) -> String {
    let safe_id = sanitize_frontmatter_inline(&vein.id);
    let safe_title = sanitize_frontmatter_inline(&vein.title);
    let mut frontmatter_lines = Vec::with_capacity(globs.len() + 5);
    frontmatter_lines.push("---".to_string());
    frontmatter_lines.push(format!(
        "description: AmberVein Causal Vein [{}] — {} ({})",
        safe_id,
        safe_title,
        vein.layout.as_str()
    ));
    frontmatter_lines.push("globs:".to_string());
    for g in globs {
        let escaped = g.replace('\\', "/").replace('"', "\\\"");
        frontmatter_lines.push(format!("  - \"{}\"", escaped));
    }
    frontmatter_lines.push("alwaysApply: false".to_string());
    frontmatter_lines.push("---".to_string());

    format!(
        "{}\n\n{}\n",
        frontmatter_lines.join("\n"),
        wrap_managed_block(body, hash, synced_date)
    )
}

/// Generate a compact, human-readable unified diff preview for UI inspection.
pub(super) fn build_compact_diff(
    rel_path: &str,
    existing: Option<&str>,
    next: Option<&str>,
) -> String {
    match (existing, next) {
        (None, Some(new_text)) => {
            let mut lines = vec![
                "--- /dev/null".to_string(),
                format!("+++ {}", rel_path),
            ];
            for l in new_text.lines().take(60) {
                lines.push(format!("+{}", l));
            }
            if new_text.lines().count() > 60 {
                lines.push("... (truncated)".to_string());
            }
            lines.join("\n")
        }
        (Some(old_text), None) => {
            let mut lines = vec![
                format!("--- {}", rel_path),
                "+++ /dev/null".to_string(),
            ];
            for l in old_text.lines().take(40) {
                lines.push(format!("-{}", l));
            }
            if old_text.lines().count() > 40 {
                lines.push("... (truncated)".to_string());
            }
            lines.join("\n")
        }
        (Some(old_text), Some(new_text)) if old_text == new_text => {
            format!("(unchanged) {}", rel_path)
        }
        (Some(old_text), Some(new_text)) => {
            let old_lines: Vec<&str> = old_text.lines().collect();
            let new_lines: Vec<&str> = new_text.lines().collect();
            let mut prefix = 0;
            while prefix < old_lines.len()
                && prefix < new_lines.len()
                && old_lines[prefix] == new_lines[prefix]
            {
                prefix += 1;
            }
            let mut suffix = 0;
            while suffix < (old_lines.len() - prefix)
                && suffix < (new_lines.len() - prefix)
                && old_lines[old_lines.len() - 1 - suffix]
                    == new_lines[new_lines.len() - 1 - suffix]
            {
                suffix += 1;
            }
            let old_mid_end = old_lines.len() - suffix;
            let new_mid_end = new_lines.len() - suffix;
            let mut out = vec![
                format!("--- a/{}", rel_path),
                format!("+++ b/{}", rel_path),
                format!(
                    "@@ -{},{} +{},{} @@",
                    prefix + 1,
                    old_mid_end - prefix,
                    prefix + 1,
                    new_mid_end - prefix
                ),
            ];
            for l in &old_lines[prefix..old_mid_end].iter().take(40).collect::<Vec<_>>() {
                out.push(format!("-{}", l));
            }
            for l in &new_lines[prefix..new_mid_end].iter().take(40).collect::<Vec<_>>() {
                out.push(format!("+{}", l));
            }
            out.join("\n")
        }
        (None, None) => String::new(),
    }
}

/// Collect all existing AmberVein-managed Cursor `.mdc` files under `.cursor/rules/`.
pub(super) fn list_existing_managed_cursor_files(project_root: &Path) -> Vec<String> {
    let Ok(dir) = safe_target_path(project_root, CURSOR_RULES_DIR) else {
        return Vec::new();
    };
    let Ok(entries) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let is_managed_prefix =
            name.starts_with(CURSOR_FILE_PREFIX) || name.starts_with(CURSOR_VEIN_FILE_PREFIX);
        if !is_managed_prefix || !name.ends_with(CURSOR_FILE_EXT) {
            continue;
        }
        if let Ok(raw) = fs::read_to_string(&path) {
            if raw.contains(MANAGED_BLOCK_START_PREFIX) {
                found.push(format!("{}/{}", CURSOR_RULES_DIR, name));
            }
        }
    }
    found.sort();
    found
}

