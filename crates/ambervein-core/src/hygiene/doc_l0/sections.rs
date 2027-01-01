//! Markdown section parsing, truth-tier classification, managed/fenced block masking,
//! and minimal section coordinate resolution for L0 doc fact checking.

use crate::git_store::GIT_STORE_DIR;
use crate::models::{CausalVeinNode, DocSectionCoord, DocTruthTier, Project, VeinSide};
use crate::scanner::{normalize_rel, resolve_node_path, validate_rel_path};
use crate::veins::path_key;
use std::collections::HashSet;
use std::fs;

const MAX_DOC_BYTES: u64 = 256 * 1024;
const MANAGED_START_PREFIX: &str = "<!-- ambervein:guardrails:start";
const MANAGED_END_MARKER: &str = "<!-- ambervein:guardrails:end -->";

#[derive(Debug, Clone)]
pub(super) struct ParsedSection {
    pub(super) coord: DocSectionCoord,
    pub(super) start_idx: usize, // 0-indexed inclusive
    pub(super) end_idx: usize,   // 0-indexed exclusive
}

/// Returns true if a Git change path belongs to AmberVein metadata, `.git/`, or self-compiled IDE rules.
pub fn is_ignored_drift_change_path(raw_path: &str) -> bool {
    let norm = normalize_rel(raw_path);
    if norm.is_empty() {
        return true;
    }
    let lower = norm.to_ascii_lowercase();
    let git_store_lower = GIT_STORE_DIR.to_ascii_lowercase();
    lower == git_store_lower
        || lower.starts_with(&format!("{}/", git_store_lower))
        || lower == ".git"
        || lower.starts_with(".git/")
        || lower == ".agents/rules/ambervein-guardrails.md"
        || lower.starts_with(".cursor/rules/ambervein-guardrails")
        || lower.starts_with(".cursor/rules/ambervein-vein-")
}

pub(super) fn is_markdown_path(norm: &str) -> bool {
    let lower = norm.to_ascii_lowercase();
    lower.ends_with(".md") || lower.ends_with(".mdx") || lower.ends_with(".markdown")
}

pub(super) fn is_archive_doc_path(norm: &str) -> bool {
    let lower = norm.to_ascii_lowercase();
    let fname = lower.rsplit('/').next().unwrap_or(&lower);
    if fname.starts_with("changelog")
        || fname.starts_with("release_notes")
        || fname.starts_with("benchmarks")
    {
        return true;
    }
    lower.split('/').any(|seg| {
        matches!(
            seg,
            "overnight_reports" | "archive" | "archives" | "history" | "historical" | "legacy"
        )
    })
}

fn is_normative_doc_path(norm: &str, normative_vein_docs: &HashSet<String>) -> bool {
    if normative_vein_docs.contains(&path_key(norm)) {
        return true;
    }
    let lower = norm.to_ascii_lowercase();
    let fname = lower.rsplit('/').next().unwrap_or(&lower);
    if fname.starts_with("spec")
        || fname.starts_with("adr")
        || fname.starts_with("rfc-")
        || fname == "design.md"
        || fname == "architecture.md"
    {
        return true;
    }
    lower
        .split('/')
        .any(|seg| seg.ends_with("_roadmap") || seg == "specs" || seg == "adr" || seg == "adrs")
}

fn parse_tier_override(line: &str) -> Option<DocTruthTier> {
    let trimmed = line.trim();
    if !trimmed.contains("<!--") || !trimmed.contains("-->") {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    let idx = lower.find("ambervein:doc-tier=")?;
    let rest = &lower[idx + "ambervein:doc-tier=".len()..];
    let token: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphabetic() || *c == '_' || *c == '-')
        .collect();
    match token.as_str() {
        "normative" => Some(DocTruthTier::Normative),
        "descriptive" => Some(DocTruthTier::Descriptive),
        "progress" => Some(DocTruthTier::Progress),
        "archive" | "historical" | "archive_or_historical" => {
            Some(DocTruthTier::ArchiveOrHistorical)
        }
        _ => None,
    }
}

fn is_historical_heading_or_preamble(
    heading: &str,
    section_lines: &[&str],
    skip_slice: &[bool],
) -> bool {
    const CN_HIST: [&str; 9] = [
        "现状", "历史", "痛点", "短板", "硬伤", "背景", "旧版", "附录", "归档",
    ];
    const EN_HIST: [&str; 6] = [
        "legacy",
        "historical",
        "history",
        "background",
        "appendix",
        "archive",
    ];
    if CN_HIST.iter().any(|kw| heading.contains(kw)) {
        return true;
    }
    let lower = heading.to_ascii_lowercase();
    if lower
        .split(|c: char| !c.is_ascii_alphabetic())
        .any(|t| EN_HIST.contains(&t))
    {
        return true;
    }
    if heading == "(top)" {
        for (l, &skip) in section_lines.iter().zip(skip_slice.iter()).take(8) {
            if skip {
                continue;
            }
            let trimmed = l.trim();
            if trimmed.starts_with('>')
                && (trimmed.contains("核心诊断")
                    || trimmed.contains("历史背景")
                    || trimmed.to_ascii_lowercase().contains("historical note"))
            {
                return true;
            }
        }
    }
    false
}

fn is_progress_section(heading: &str, section_lines: &[&str], skip_slice: &[bool]) -> bool {
    const CN_PROG: [&str; 6] = ["进度", "路线", "清单", "状态", "里程碑", "待办"];
    const EN_PROG: [&str; 7] = [
        "checklist",
        "roadmap",
        "status",
        "wave",
        "todo",
        "backlog",
        "progress",
    ];
    if CN_PROG.iter().any(|kw| heading.contains(kw)) {
        return true;
    }
    let lower = heading.to_ascii_lowercase();
    if lower
        .split(|c: char| !c.is_ascii_alphabetic())
        .any(|t| EN_PROG.contains(&t))
    {
        return true;
    }
    let mut checklist_count = 0usize;
    for (l, &skip) in section_lines.iter().zip(skip_slice.iter()) {
        if skip {
            continue;
        }
        let t = l.trim_start();
        if t.starts_with("- [ ] ")
            || t.starts_with("- [x] ")
            || t.starts_with("- [X] ")
            || t.starts_with("* [ ] ")
            || t.starts_with("* [x] ")
            || t.starts_with("* [X] ")
        {
            checklist_count += 1;
            if checklist_count >= 2 {
                return true;
            }
        }
    }
    false
}

pub(super) fn collect_normative_vein_docs(project: &Project) -> HashSet<String> {
    fn walk_upstream(
        node: &CausalVeinNode,
        inherited: Option<VeinSide>,
        out: &mut HashSet<String>,
    ) {
        let eff = node.side.or(inherited);
        if eff == Some(VeinSide::Upstream) {
            let norm = normalize_rel(&node.path);
            if is_markdown_path(&norm) {
                out.insert(path_key(&norm));
            }
        }
        for child in &node.branches {
            walk_upstream(child, eff, out);
        }
    }

    let mut out = HashSet::new();
    for vein in &project.causal_veins {
        if let Some(first) = vein.spine.first() {
            let norm = normalize_rel(&first.path);
            if is_markdown_path(&norm) {
                out.insert(path_key(&norm));
            }
        }
        for node in &vein.spine {
            walk_upstream(node, node.side, &mut out);
        }
    }
    out
}

fn fence_run(trimmed: &str) -> Option<(char, usize, &str)> {
    let first = trimmed.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let len = trimmed.bytes().take_while(|&b| b == first as u8).count();
    if len < 3 {
        return None;
    }
    Some((first, len, &trimmed[len..]))
}

/// Document-wide single-pass mask marking lines inside fenced code blocks or AmberVein
/// Compile-to-IDE managed guardrail blocks (`<!-- ambervein:guardrails:start` .. `end -->`).
/// Never resets across headings so multi-heading managed blocks in `CLAUDE.md`/`AGENTS.md`
/// are skipped cleanly.
pub(super) fn compute_skipped_lines(lines: &[&str]) -> Vec<bool> {
    let mut skip = vec![false; lines.len()];
    let mut in_fence: Option<(char, usize)> = None;
    let mut in_managed = false;

    for (idx, line) in lines.iter().enumerate() {
        let trimmed = line.trim_start();
        if in_fence.is_none() && trimmed.starts_with(MANAGED_START_PREFIX) {
            in_managed = true;
            skip[idx] = true;
            continue;
        }
        if in_managed {
            skip[idx] = true;
            if trimmed.contains(MANAGED_END_MARKER) {
                in_managed = false;
            }
            continue;
        }
        if let Some((fc, len, rest)) = fence_run(trimmed) {
            match in_fence {
                Some((open_fc, open_len))
                    if open_fc == fc && len >= open_len && rest.trim().is_empty() =>
                {
                    skip[idx] = true;
                    in_fence = None;
                    continue;
                }
                None if fc != '`' || !rest.contains('`') => {
                    skip[idx] = true;
                    in_fence = Some((fc, len));
                    continue;
                }
                _ => {}
            }
        }
        if in_fence.is_some() {
            skip[idx] = true;
        }
    }
    skip
}

fn is_atx_heading(trimmed: &str) -> bool {
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    (1..=6).contains(&hashes)
        && trimmed
            .as_bytes()
            .get(hashes)
            .is_some_and(|&b| b == b' ' || b == b'\t')
}

pub(super) fn parse_markdown_sections(
    doc_path: &str,
    lines: &[&str],
    skip_lines: &[bool],
    normative_vein_docs: &HashSet<String>,
) -> Vec<ParsedSection> {
    if lines.is_empty() {
        return Vec::new();
    }

    let doc_is_archive = is_archive_doc_path(doc_path);
    let doc_is_normative = is_normative_doc_path(doc_path, normative_vein_docs);

    let mut boundaries: Vec<(usize, String)> = Vec::new();
    for (idx, line) in lines.iter().enumerate() {
        if skip_lines[idx] {
            continue;
        }
        let trimmed = line.trim_start();
        if is_atx_heading(trimmed) {
            boundaries.push((idx, trimmed.trim_end().to_string()));
        }
    }

    if boundaries.first().is_none_or(|(idx, _)| *idx > 0) {
        boundaries.insert(0, (0, "(top)".to_string()));
    }

    let mut sections = Vec::with_capacity(boundaries.len());
    for i in 0..boundaries.len() {
        let (start_idx, ref heading) = boundaries[i];
        let end_idx = boundaries
            .get(i + 1)
            .map(|(n, _)| *n)
            .unwrap_or(lines.len());
        let slice = &lines[start_idx..end_idx];
        let skip_slice = &skip_lines[start_idx..end_idx];

        let override_tier = slice
            .iter()
            .zip(skip_slice.iter())
            .find_map(|(l, &skip)| (!skip).then(|| parse_tier_override(l)).flatten());
        let truth_tier = if let Some(t) = override_tier {
            t
        } else if doc_is_archive || is_historical_heading_or_preamble(heading, slice, skip_slice) {
            DocTruthTier::ArchiveOrHistorical
        } else if is_progress_section(heading, slice, skip_slice) {
            DocTruthTier::Progress
        } else if doc_is_normative {
            DocTruthTier::Normative
        } else {
            DocTruthTier::Descriptive
        };

        sections.push(ParsedSection {
            coord: DocSectionCoord {
                doc_path: doc_path.to_string(),
                heading: heading.clone(),
                line_range: [start_idx + 1, end_idx.max(start_idx + 1)],
                truth_tier,
            },
            start_idx,
            end_idx,
        });
    }
    sections
}

pub(super) fn read_safe_markdown(project: &Project, rel_path: &str) -> Option<String> {
    let norm = normalize_rel(rel_path);
    if !is_markdown_path(&norm) || is_ignored_drift_change_path(&norm) {
        return None;
    }
    let validated = validate_rel_path(&norm).ok()?;
    let resolved = resolve_node_path(project, &validated).ok()?;
    let meta = fs::metadata(&resolved).ok()?;
    if !meta.is_file() || meta.len() > MAX_DOC_BYTES {
        return None;
    }
    fs::read_to_string(&resolved).ok()
}

/// Resolve minimal section coordinates `{doc_path, heading, line_range, truth_tier}` for a
/// Markdown document given changed file/anchor hints.
pub fn resolve_doc_section_coords(
    project: &Project,
    doc_path: &str,
    hints: &[String],
    max_coords: usize,
) -> Vec<DocSectionCoord> {
    if max_coords == 0 {
        return Vec::new();
    }
    let norm = normalize_rel(doc_path);
    let Some(content) = read_safe_markdown(project, &norm) else {
        return Vec::new();
    };
    let lines: Vec<&str> = content.lines().collect();
    let skip_lines = compute_skipped_lines(&lines);
    let normative_vein_docs = collect_normative_vein_docs(project);
    let sections = parse_markdown_sections(&norm, &lines, &skip_lines, &normative_vein_docs);
    if sections.is_empty() {
        return Vec::new();
    }

    let lower_hints: Vec<(String, String)> = hints
        .iter()
        .map(|h| {
            let n = normalize_rel(h).to_ascii_lowercase();
            let base = n.rsplit('/').next().unwrap_or(&n).to_string();
            (n, base)
        })
        .filter(|(n, _)| !n.is_empty())
        .collect();

    let mut scored: Vec<(usize, usize, DocSectionCoord)> = Vec::new();
    for (idx, sec) in sections.iter().enumerate() {
        if sec.coord.truth_tier == DocTruthTier::ArchiveOrHistorical {
            continue;
        }
        let visible: Vec<&str> = (sec.start_idx..sec.end_idx)
            .filter(|&i| !skip_lines[i])
            .map(|i| lines[i])
            .collect();
        if visible.is_empty() {
            continue;
        }
        let body_lower = visible.join("\n").to_ascii_lowercase();
        let mut score = 0usize;
        for (full, base) in &lower_hints {
            if body_lower.contains(full.as_str()) {
                score += 3;
            } else if base.len() >= 4 && body_lower.contains(base.as_str()) {
                score += 1;
            }
        }
        if score > 0 {
            scored.push((score, idx, sec.coord.clone()));
        }
    }

    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let mut coords: Vec<DocSectionCoord> = scored
        .into_iter()
        .take(max_coords)
        .map(|(_, _, c)| c)
        .collect();

    if coords.is_empty() {
        if let Some(first_non_archive) = sections
            .iter()
            .find(|s| s.coord.truth_tier != DocTruthTier::ArchiveOrHistorical)
        {
            coords.push(first_non_archive.coord.clone());
        } else if let Some(first) = sections.first() {
            coords.push(first.coord.clone());
        }
    }
    coords
}
