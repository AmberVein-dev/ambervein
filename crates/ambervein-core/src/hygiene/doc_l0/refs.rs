//! Candidate Markdown document collection, relative link & backtick strong-path
//! extraction, bounded path matching, and `todo-*` citation heuristics.

use super::sections::{is_archive_doc_path, is_ignored_drift_change_path, is_markdown_path};
use crate::models::{CausalVeinNode, LinkKind, Project, ReviewLifecycle, TodoItem};
use crate::scanner::{
    normalize_rel, rel_eq_normalized as rel_eq_ci, resolve_node_path, validate_rel_path,
};
use crate::veins::path_key;
use std::collections::HashSet;
use std::fs;

const MAX_SCAN_DOCS: usize = 64;

const OPTIONAL_GENERATED_PREFIXES: [&str; 8] = [
    ".agents/rules/",
    ".cursor/rules/",
    ".claude/",
    ".github/",
    ".ambervein/",
    "target/",
    "dist/",
    "node_modules/",
];

const KNOWN_PATH_EXTS: [&str; 17] = [
    "rs", "ts", "tsx", "js", "jsx", "py", "go", "md", "toml", "json", "yaml", "yml", "sql", "css",
    "html", "sh", "ps1",
];

fn is_hidden_or_muted_doc(project: &Project, norm_path: &str) -> bool {
    if project
        .hidden_nodes
        .iter()
        .any(|h| rel_eq_ci(&normalize_rel(h), norm_path))
    {
        return true;
    }
    project.node_links.iter().any(|link| {
        link.sync_watch == Some(false)
            && (rel_eq_ci(&normalize_rel(&link.from_path), norm_path)
                || rel_eq_ci(&normalize_rel(&link.to_path), norm_path))
    })
}

pub(super) fn collect_candidate_docs(project: &Project) -> Vec<String> {
    fn walk_vein(node: &CausalVeinNode, raw_docs: &mut Vec<String>) {
        raw_docs.push(node.path.clone());
        for child in &node.branches {
            walk_vein(child, raw_docs);
        }
    }

    let mut raw_docs: Vec<String> = Vec::new();
    for vein in &project.causal_veins {
        for n in &vein.spine {
            walk_vein(n, &mut raw_docs);
        }
        for cl in &vein.cross_links {
            raw_docs.push(cl.from_path.clone());
            raw_docs.push(cl.to_path.clone());
        }
    }
    for link in &project.node_links {
        if link.sync_watch == Some(false) || link.kind == Some(LinkKind::Converge) {
            continue;
        }
        raw_docs.push(link.from_path.clone());
        raw_docs.push(link.to_path.clone());
    }
    for todo in &project.todos {
        for d in &todo.related_docs {
            raw_docs.push(d.clone());
        }
    }
    for rev in &project.reviews {
        if let Some(ref np) = rev.node_path {
            raw_docs.push(np.clone());
        }
    }

    if let Ok(root_abs) = resolve_node_path(project, "") {
        if let Ok(entries) = fs::read_dir(root_abs) {
            let mut root_mds: Vec<String> = entries
                .flatten()
                .filter_map(|e| {
                    if !e.file_type().ok()?.is_file() {
                        return None;
                    }
                    let name = e.file_name().to_string_lossy().to_string();
                    is_markdown_path(&name).then_some(name)
                })
                .collect();
            root_mds.sort();
            raw_docs.extend(root_mds);
        }
    }

    let mut seen: HashSet<String> = HashSet::new();
    let mut docs: Vec<String> = Vec::new();
    for raw in raw_docs {
        let norm = normalize_rel(&raw);
        if norm.is_empty()
            || !is_markdown_path(&norm)
            || is_ignored_drift_change_path(&norm)
            || is_archive_doc_path(&norm)
            || is_hidden_or_muted_doc(project, &norm)
        {
            continue;
        }
        if seen.insert(path_key(&norm)) {
            docs.push(norm);
            if docs.len() >= MAX_SCAN_DOCS {
                break;
            }
        }
    }
    docs.sort();
    docs
}

pub(super) fn collect_root_top_dirs(project: &Project) -> HashSet<String> {
    let mut dirs = HashSet::new();
    if let Ok(root_abs) = resolve_node_path(project, "") {
        if let Ok(entries) = fs::read_dir(root_abs) {
            for e in entries.flatten() {
                if e.file_type().is_ok_and(|ft| ft.is_dir()) {
                    let name = e.file_name().to_string_lossy().to_ascii_lowercase();
                    if !name.is_empty() {
                        dirs.insert(name);
                    }
                }
            }
        }
    }
    dirs
}

pub(super) fn strip_path_suffix(raw: &str) -> &str {
    let s = raw.split('#').next().unwrap_or(raw);
    let s = s.split('?').next().unwrap_or(s);
    if let Some((head, tail)) = s.rsplit_once(':') {
        let tail_trimmed = tail.trim_start_matches(['L', 'l']);
        if !tail_trimmed.is_empty()
            && tail_trimmed
                .bytes()
                .all(|b| b.is_ascii_digit() || b == b'-' || b == b'L' || b == b'l')
        {
            return head;
        }
    }
    s
}

pub(super) fn is_optional_generated_path(norm: &str) -> bool {
    let lower = norm.to_ascii_lowercase();
    OPTIONAL_GENERATED_PREFIXES
        .iter()
        .any(|p| lower.starts_with(p))
}

pub(super) fn extract_link_path_token(raw_target: &str) -> &str {
    let trimmed = raw_target.trim();
    if let Some(rest) = trimmed.strip_prefix('<') {
        if let Some(end) = rest.find('>') {
            return rest[..end].trim();
        }
    }
    trimmed.split_whitespace().next().unwrap_or("")
}

pub(super) fn resolve_relative_link_target(doc_path: &str, raw_target: &str) -> Option<String> {
    let target = extract_link_path_token(raw_target);
    let cleaned = strip_path_suffix(target);
    let lower = cleaned.to_ascii_lowercase();
    if cleaned.is_empty()
        || cleaned.starts_with('#')
        || cleaned.starts_with('/')
        || cleaned.contains("://")
        || lower.starts_with("mailto:")
        || lower.starts_with("data:")
        || lower.starts_with("tel:")
        || lower.starts_with("javascript:")
        || cleaned.contains('<')
        || cleaned.contains('>')
        || cleaned.contains('*')
        || cleaned.contains('{')
        || cleaned.contains('}')
        || cleaned.contains('$')
    {
        return None;
    }

    let doc_dir = doc_path.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
    let mut parts: Vec<&str> = if doc_dir.is_empty() {
        Vec::new()
    } else {
        doc_dir.split('/').collect()
    };
    let normalized_cleaned = cleaned.replace('\\', "/");
    for seg in normalized_cleaned.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            other => parts.push(other),
        }
    }
    if parts.is_empty() {
        return None;
    }
    Some(parts.join("/"))
}

fn strip_inline_backticks(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut in_tick = false;
    for ch in line.chars() {
        if ch == '`' {
            in_tick = !in_tick;
            out.push(' ');
        } else if !in_tick {
            out.push(ch);
        }
    }
    out
}

pub(super) fn extract_markdown_links(line: &str) -> Vec<String> {
    let stripped = strip_inline_backticks(line);
    let mut out = Vec::new();
    let bytes = stripped.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b']' && i + 1 < bytes.len() && bytes[i + 1] == b'(' {
            let start = i + 2;
            if let Some(rel_end) = stripped[start..].find(')') {
                let raw = &stripped[start..start + rel_end];
                if !raw.is_empty() {
                    out.push(raw.to_string());
                }
                i = start + rel_end + 1;
                continue;
            }
        }
        i += 1;
    }
    out
}

pub(super) fn extract_backtick_strong_paths(
    line: &str,
    root_top_dirs: &HashSet<String>,
) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = line;
    while let Some(open) = rest.find('`') {
        let after = &rest[open + 1..];
        let Some(close) = after.find('`') else {
            break;
        };
        let token = after[..close].trim();
        rest = &after[close + 1..];
        if token.is_empty()
            || token.contains(' ')
            || token.contains("://")
            || token.contains('<')
            || token.contains('>')
            || token.contains('*')
            || token.contains('{')
            || token.contains('}')
            || token.contains('$')
            || token.contains("..")
        {
            continue;
        }
        let cleaned = normalize_rel(strip_path_suffix(token));
        let Some((first_seg, tail)) = cleaned.split_once('/') else {
            continue;
        };
        if !root_top_dirs.contains(&first_seg.to_ascii_lowercase()) {
            continue;
        }
        let fname = tail.rsplit('/').next().unwrap_or(tail);
        let Some((stem, ext)) = fname.rsplit_once('.') else {
            continue;
        };
        if stem.is_empty() || !KNOWN_PATH_EXTS.contains(&ext.to_ascii_lowercase().as_str()) {
            continue;
        }
        out.push(cleaned);
    }
    out
}

fn is_path_boundary_byte(b: u8) -> bool {
    !(b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'/' | b'-'))
}

pub(super) fn contains_path_bounded(line: &str, target_path: &str) -> bool {
    if target_path.is_empty() {
        return false;
    }
    let norm_line = line.replace('\\', "/").to_ascii_lowercase();
    let needle = normalize_rel(target_path).to_ascii_lowercase();
    if needle.is_empty() {
        return false;
    }
    let bytes = norm_line.as_bytes();
    let nlen = needle.len();
    let mut offset = 0usize;
    while let Some(pos) = norm_line[offset..].find(&needle) {
        let start = offset + pos;
        let end = start + nlen;
        let left_ok = start == 0 || is_path_boundary_byte(bytes[start - 1]);
        let right_ok = end == bytes.len() || is_path_boundary_byte(bytes[end]);
        if left_ok && right_ok {
            return true;
        }
        let step = norm_line[start..].chars().next().map_or(1, char::len_utf8);
        offset = start + step;
    }
    false
}

pub(super) fn line_looks_completed(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    if lower.contains("- [x]")
        || lower.contains("* [x]")
        || line.contains("✅")
        || line.contains("已完成")
        || lower.contains("(done)")
        || lower.contains("[done]")
        || lower.contains("~~todo-")
        || lower.contains("~~`todo-")
    {
        return true;
    }
    // Markdown table cells marked `Done` / `Completed`
    if line.contains('|') {
        for cell in line.split('|') {
            let trimmed = cell
                .trim()
                .trim_matches(|c| matches!(c, '*' | '`' | '_' | ' '));
            if trimmed.eq_ignore_ascii_case("done") || trimmed.eq_ignore_ascii_case("completed") {
                return true;
            }
        }
    }
    false
}

fn is_todo_boundary_byte(b: u8) -> bool {
    !(b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub(super) fn extract_todo_ids(line: &str) -> Vec<String> {
    let mut ids = Vec::new();
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i + 13 <= bytes.len() {
        if bytes[i..i + 5].eq_ignore_ascii_case(b"todo-") {
            let left_ok = i == 0 || is_todo_boundary_byte(bytes[i - 1]);
            let hex_ok = bytes[i + 5..i + 13].iter().all(|b| b.is_ascii_hexdigit());
            let right_ok = i + 13 == bytes.len() || is_todo_boundary_byte(bytes[i + 13]);
            if left_ok && hex_ok && right_ok {
                let id = line[i..i + 13].to_ascii_lowercase();
                if !ids.contains(&id) {
                    ids.push(id);
                }
                i += 13;
                continue;
            }
        }
        i += 1;
    }
    ids
}

fn contains_word_ci(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return false;
    }
    let h = haystack.to_ascii_lowercase();
    let n = needle.to_ascii_lowercase();
    let bytes = h.as_bytes();
    let nlen = n.len();
    let mut offset = 0usize;
    while let Some(pos) = h[offset..].find(&n) {
        let start = offset + pos;
        let end = start + nlen;
        let left_ok = start == 0 || is_todo_boundary_byte(bytes[start - 1]);
        let right_ok = end == bytes.len() || is_todo_boundary_byte(bytes[end]);
        if left_ok && right_ok {
            return true;
        }
        let step = h[start..].chars().next().map_or(1, char::len_utf8);
        offset = start + step;
    }
    false
}

fn commits_prefix_match(a: Option<&str>, b: Option<&str>) -> bool {
    let (Some(a), Some(b)) = (a.map(str::trim), b.map(str::trim)) else {
        return false;
    };
    if a.len() < 7 || b.len() < 7 {
        return false;
    }
    let al = a.to_ascii_lowercase();
    let bl = b.to_ascii_lowercase();
    al.starts_with(&bl) || bl.starts_with(&al)
}

pub(super) fn has_conflicting_active_todo(
    project: &Project,
    done_todo: &TodoItem,
    active_todos: &[&TodoItem],
) -> bool {
    if let Some(ref ctx) = done_todo.context {
        if active_todos
            .iter()
            .any(|act| contains_word_ci(ctx, &act.id))
        {
            return true;
        }
    }
    for rev in &project.reviews {
        if rev.lifecycle != ReviewLifecycle::Final {
            continue;
        }
        if !commits_prefix_match(rev.commit_hash.as_deref(), done_todo.commit_hash.as_deref()) {
            continue;
        }
        let rev_matches_done = done_todo.review_id.as_deref() == Some(rev.id.as_str())
            || contains_word_ci(&rev.title, &done_todo.id)
            || contains_word_ci(&rev.conclusion, &done_todo.id);
        if rev_matches_done
            && active_todos
                .iter()
                .any(|act| act.review_id.as_deref() == Some(rev.id.as_str()))
        {
            return true;
        }
    }
    false
}

pub(super) fn path_alive_on_disk(project: &Project, rel: &str) -> bool {
    validate_rel_path(rel)
        .ok()
        .and_then(|v| resolve_node_path(project, &v).ok())
        .is_some()
}
