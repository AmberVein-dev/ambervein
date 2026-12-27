use crate::aliases::resolve_display_alias_for_locale;
use crate::git_ops::{CheckpointSource, GitCheckpoint, GitLogSnapshot};
use crate::models::{Project, ReviewDecision, ReviewLifecycle, TodoPriority, TodoStatus};
use crate::scanner::{normalize_rel, rel_is_within as rel_is_within_path};
use crate::store::paths_overlap;
use chrono::DateTime;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashSet};
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SemanticCommitReq {
    #[serde(default)]
    pub paths: Option<Vec<String>>,
    /// Strict isolation:
    /// - `false` (default): Pure English mode. Never includes `node_aliases`, `infer_chinese_alias`,
    ///   stage names, or non-English todo/review titles in `subject` or `body`.
    /// - `true` (opt-in): Alias-Language semantic mode. Incorporates configured node aliases
    ///   (in any language), bound stages, and selected todo/review titles.
    #[serde(default)]
    pub use_aliases: bool,
    #[serde(default)]
    pub commit_type: Option<String>,
    #[serde(default)]
    pub todo_ids: Option<Vec<String>>,
    #[serde(default)]
    pub review_ids: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SemanticCommitDraft {
    pub subject: String,
    pub body: String,
    pub full_message: String,
    pub commit_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    pub used_aliases: bool,
    #[serde(default)]
    pub matched_paths: Vec<String>,
    #[serde(default)]
    pub matched_aliases: Vec<String>,
    #[serde(default)]
    pub matched_stages: Vec<String>,
    #[serde(default)]
    pub matched_todo_ids: Vec<String>,
    #[serde(default)]
    pub matched_review_ids: Vec<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NodeTimelineEventKind {
    Checkpoint,
    Commit,
    Review,
    Todo,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NodeTimelineCheckpointBadge {
    pub tag_name: String,
    pub label: String,
    pub source: CheckpointSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relative_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeTimelineItem {
    pub id: String,
    pub kind: NodeTimelineEventKind,
    pub timestamp: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub short_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkpoint_source: Option<CheckpointSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_decision: Option<ReviewDecision>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_lifecycle: Option<ReviewLifecycle>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub todo_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub todo_status: Option<TodoStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub todo_priority: Option<TodoPriority>,
    #[serde(default)]
    pub checkpoints: Vec<NodeTimelineCheckpointBadge>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitNodeTimeline {
    pub is_git_repo: bool,
    pub node_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_alias: Option<String>,
    pub total_count: usize,
    pub checkpoint_count: usize,
    pub commit_count: usize,
    pub review_count: usize,
    pub todo_count: usize,
    pub items: Vec<NodeTimelineItem>,
}

fn sanitize_ascii_slug(raw: &str) -> Option<String> {
    let mut out = String::new();
    let mut prev_sep = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_sep = false;
        } else if matches!(ch, '-' | '_' | '.') {
            if !out.is_empty() && !prev_sep {
                out.push(ch);
                prev_sep = true;
            }
        } else if !out.is_empty() && !prev_sep {
            out.push('-');
            prev_sep = true;
        }
        if out.len() >= 28 {
            break;
        }
    }
    let trimmed = out.trim_matches(|c| matches!(c, '-' | '_' | '.')).to_string();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

fn sanitize_semantic_scope_token(raw: &str) -> Option<String> {
    let clean: String = raw
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '(' | ')' | ':' | '\r' | '\n'))
        .collect::<String>()
        .trim()
        .chars()
        .take(32)
        .collect();
    if clean.is_empty() {
        None
    } else {
        Some(clean)
    }
}

fn is_doc_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    let ext = Path::new(&lower)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");
    matches!(ext, "md" | "mdx" | "txt" | "rst" | "adoc")
        || lower.starts_with("docs/")
        || lower.contains("/docs/")
        || lower.starts_with("roadmap/")
        || lower.contains("/roadmap/")
}

fn is_test_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.starts_with("tests/")
        || lower.contains("/tests/")
        || lower.contains("/__tests__/")
        || lower.contains(".test.")
        || lower.contains(".spec.")
        || lower.ends_with("_test.rs")
        || lower.ends_with("_test.go")
        || lower.ends_with("_test.py")
}

fn is_style_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    let ext = Path::new(&lower)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");
    matches!(ext, "css" | "scss" | "sass" | "less" | "styl")
}

fn is_chore_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    let name = Path::new(&lower)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("");
    matches!(
        name,
        "cargo.toml"
            | "cargo.lock"
            | "package.json"
            | "package-lock.json"
            | "pnpm-lock.yaml"
            | "yarn.lock"
            | ".gitignore"
            | ".gitattributes"
            | "tsconfig.json"
            | "vite.config.ts"
            | "dockerfile"
    ) || lower.starts_with(".github/")
        || lower.ends_with(".yml")
        || lower.ends_with(".yaml")
        || lower.ends_with(".toml")
}

fn infer_commit_type(paths: &[String], requested: Option<&str>, has_bug_tag: bool) -> String {
    if let Some(raw) = requested {
        let lower = raw.trim().to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "feat" | "fix" | "docs" | "refactor" | "chore" | "style" | "test"
        ) {
            return lower;
        }
    }
    if has_bug_tag {
        return "fix".to_string();
    }
    if !paths.is_empty() {
        if paths.iter().all(|p| is_doc_path(p)) {
            return "docs".to_string();
        }
        if paths.iter().all(|p| is_test_path(p)) {
            return "test".to_string();
        }
        if paths.iter().all(|p| is_style_path(p)) {
            return "style".to_string();
        }
        if paths.iter().all(|p| is_chore_path(p)) {
            return "chore".to_string();
        }
    }
    "feat".to_string()
}

fn derive_ascii_scope(paths: &[String]) -> Option<String> {
    if paths.is_empty() {
        return None;
    }
    let dir_lists: Vec<Vec<&str>> = paths
        .iter()
        .map(|p| {
            let parts: Vec<&str> = p.split('/').filter(|s| !s.is_empty()).collect();
            if parts.len() > 1 {
                parts[..parts.len() - 1].to_vec()
            } else {
                Vec::new()
            }
        })
        .collect();

    // Find longest common directory prefix across all paths
    let mut common: Vec<&str> = Vec::new();
    if let Some(first) = dir_lists.first() {
        for (idx, seg) in first.iter().enumerate() {
            if dir_lists.iter().all(|d| d.get(idx) == Some(seg)) {
                common.push(*seg);
            } else {
                break;
            }
        }
    }

    let generic_wrappers = ["src", "crates", "web", "packages", "apps", "lib", "components"];
    // Prefer the deepest non-generic segment in the common prefix
    for seg in common.iter().rev() {
        let lower = seg.to_ascii_lowercase();
        if !generic_wrappers.contains(&lower.as_str()) {
            if let Some(slug) = sanitize_ascii_slug(seg) {
                return Some(slug);
            }
        }
    }
    // Fallback to any ASCII segment in common prefix
    for seg in common.iter().rev() {
        if let Some(slug) = sanitize_ascii_slug(seg) {
            return Some(slug);
        }
    }
    // Fallback to the first path's meaningful directory or stem
    if let Some(first_path) = paths.first() {
        let parts: Vec<&str> = first_path.split('/').filter(|s| !s.is_empty()).collect();
        if parts.len() > 1 {
            for seg in parts[..parts.len() - 1].iter().rev() {
                let lower = seg.to_ascii_lowercase();
                if !generic_wrappers.contains(&lower.as_str()) {
                    if let Some(slug) = sanitize_ascii_slug(seg) {
                        return Some(slug);
                    }
                }
            }
            for seg in parts[..parts.len() - 1].iter().rev() {
                if let Some(slug) = sanitize_ascii_slug(seg) {
                    return Some(slug);
                }
            }
        } else if let Some(file_name) = parts.first() {
            let stem = Path::new(file_name)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(file_name);
            if let Some(slug) = sanitize_ascii_slug(stem) {
                return Some(slug);
            }
        }
    }
    None
}

fn ascii_safe_basename(path: &str) -> Option<String> {
    let name = Path::new(path)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(path)
        .trim();
    if name.is_empty() || !name.is_ascii() {
        return None;
    }
    if name.chars().all(|c| !c.is_control()) {
        Some(name.to_string())
    } else {
        None
    }
}

fn lookup_alias_for_path(project: &Project, rel_path: &str) -> Option<String> {
    let norm = normalize_rel(rel_path);
    if norm.is_empty() {
        return None;
    }
    // 1. Direct user-configured alias (supports any language: Chinese, Japanese, Korean, French, etc.)
    if let Some(a) = project.node_aliases.get(&norm) {
        let trimmed = a.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    // 2. Walk ancestor directories for a user-configured module alias
    let mut cur = norm.as_str();
    while let Some(idx) = cur.rfind('/') {
        cur = &cur[..idx];
        if let Some(a) = project.node_aliases.get(cur) {
            let trimmed = a.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    // 3. Built-in display alias fallback (ONLY called when `use_aliases == true`, strictly locale-gated)
    let alias_locale = project.alias_language.as_deref();
    let name = Path::new(&norm)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(&norm);
    if let Some(a) =
        resolve_display_alias_for_locale(&project.node_aliases, &norm, name, false, alias_locale)
    {
        return Some(a);
    }
    if let Some(idx) = norm.rfind('/') {
        let parent = &norm[..idx];
        let parent_name = Path::new(parent)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(parent);
        if let Some(a) = resolve_display_alias_for_locale(
            &project.node_aliases,
            parent,
            parent_name,
            true,
            alias_locale,
        ) {
            return Some(a);
        }
    }
    None
}

fn lookup_stage_name_for_path<'a>(project: &'a Project, rel_path: &str) -> Option<&'a str> {
    let norm = normalize_rel(rel_path);
    if norm.is_empty() {
        return None;
    }
    let mut cur = norm.as_str();
    loop {
        if let Some(sid) = project.node_stage_links.get(cur) {
            if let Some(stage) = project.stages.iter().find(|s| s.id == *sid) {
                let name = stage.name.trim();
                if !name.is_empty() {
                    return Some(name);
                }
            }
        }
        match cur.rfind('/') {
            Some(idx) => cur = &cur[..idx],
            None => break,
        }
    }
    None
}

/// Generate a semantic Git commit message draft with strict isolation between:
/// - **Default pure English mode (`req.use_aliases == false`)**: zero leakage of `node_aliases`,
///   built-in Chinese dictionary aliases, stage names, or non-English todo/review titles.
/// - **Opt-in alias-language mode (`req.use_aliases == true`)**: enriches subject and body with
///   user-configured node aliases (any language), bound stages, and selected todo/review titles.
pub fn generate_semantic_commit_message(
    project: &Project,
    staged_or_selected_paths: &[String],
    req: &SemanticCommitReq,
) -> SemanticCommitDraft {
    let mut matched_paths: Vec<String> = Vec::new();
    let mut path_seen: HashSet<String> = HashSet::new();
    for raw in staged_or_selected_paths {
        let norm = normalize_rel(raw);
        if !norm.is_empty() && path_seen.insert(norm.clone()) {
            matched_paths.push(norm);
        }
    }

    let requested_todo_set: HashSet<&str> = req
        .todo_ids
        .as_deref()
        .unwrap_or(&[])
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    let requested_review_set: HashSet<&str> = req
        .review_ids
        .as_deref()
        .unwrap_or(&[])
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();

    let selected_todos: Vec<&crate::models::TodoItem> = project
        .todos
        .iter()
        .filter(|t| requested_todo_set.contains(t.id.as_str()))
        .collect();
    let selected_reviews: Vec<&crate::models::ReviewRecord> = project
        .reviews
        .iter()
        .filter(|r| requested_review_set.contains(r.id.as_str()))
        .collect();

    let matched_todo_ids: Vec<String> = selected_todos.iter().map(|t| t.id.clone()).collect();
    let matched_review_ids: Vec<String> = selected_reviews.iter().map(|r| r.id.clone()).collect();

    let has_bug_tag = selected_todos.iter().any(|t| {
        t.tags.iter().any(|tg| {
            let l = tg.trim().to_ascii_lowercase();
            l == "bug" || l == "fix" || l == "bugfix" || l == "hotfix"
        })
    });
    let commit_type = infer_commit_type(&matched_paths, req.commit_type.as_deref(), has_bug_tag);

    let ascii_refs: Vec<String> = matched_todo_ids
        .iter()
        .chain(matched_review_ids.iter())
        .filter(|id| id.is_ascii())
        .cloned()
        .collect();

    // =========================================================================
    // Branch 1: Strict Pure English Mode (DEFAULT: use_aliases == false)
    // =========================================================================
    if !req.use_aliases {
        let scope = derive_ascii_scope(&matched_paths);
        let prefix = match &scope {
            Some(sc) => format!("{}({}): ", commit_type, sc),
            None => format!("{}: ", commit_type),
        };

        let verb = match commit_type.as_str() {
            "fix" => "fix",
            "docs" => "document",
            "test" => "test",
            "style" => "style",
            "chore" => "maintain",
            "refactor" => "refactor",
            _ => "update",
        };

        let summary = match matched_paths.len() {
            0 => format!("{} project files", verb),
            1 => match ascii_safe_basename(&matched_paths[0]) {
                Some(name) => format!("{} {}", verb, name),
                None => format!("{} 1 file", verb),
            },
            2 => match (
                ascii_safe_basename(&matched_paths[0]),
                ascii_safe_basename(&matched_paths[1]),
            ) {
                (Some(a), Some(b)) if a.len() + b.len() <= 44 => {
                    format!("{} {} and {}", verb, a, b)
                }
                _ => format!("{} 2 files", verb),
            },
            n => match ascii_safe_basename(&matched_paths[0]) {
                Some(first) if first.len() <= 36 => {
                    format!("{} {} and {} other files", verb, first, n - 1)
                }
                _ => format!("{} {} files", verb, n),
            },
        };

        let subject = format!("{}{}", prefix, summary);

        let mut body_sections: Vec<String> = Vec::new();
        if !matched_paths.is_empty() {
            let mut lines = vec!["Changed files:".to_string()];
            for p in matched_paths.iter().take(20) {
                lines.push(format!("- {}", p));
            }
            if matched_paths.len() > 20 {
                lines.push(format!("- ... and {} more files", matched_paths.len() - 20));
            }
            body_sections.push(lines.join("\n"));
        }
        if !ascii_refs.is_empty() {
            body_sections.push(format!("Refs: {}", ascii_refs.join(", ")));
        }

        let body = body_sections.join("\n\n");
        let full_message = if body.is_empty() {
            subject.clone()
        } else {
            format!("{}\n\n{}", subject, body)
        };

        return SemanticCommitDraft {
            subject,
            body,
            full_message,
            commit_type,
            scope,
            used_aliases: false,
            matched_paths,
            matched_aliases: Vec::new(),
            matched_stages: Vec::new(),
            matched_todo_ids,
            matched_review_ids,
        };
    }

    // =========================================================================
    // Branch 2: Opt-in Alias-Language Semantic Mode (use_aliases == true)
    // =========================================================================
    let mut matched_aliases: Vec<String> = Vec::new();
    let mut alias_seen: HashSet<String> = HashSet::new();
    for p in &matched_paths {
        if let Some(alias) = lookup_alias_for_path(project, p) {
            if alias_seen.insert(alias.clone()) {
                matched_aliases.push(alias);
            }
        }
    }

    let mut matched_stages: Vec<String> = Vec::new();
    let mut stage_seen: HashSet<String> = HashSet::new();
    for p in &matched_paths {
        if let Some(sname) = lookup_stage_name_for_path(project, p) {
            if stage_seen.insert(sname.to_string()) {
                matched_stages.push(sname.to_string());
            }
        }
    }
    for todo in &selected_todos {
        if let Some(ref sid) = todo.stage_id {
            if let Some(stage) = project.stages.iter().find(|s| s.id == *sid) {
                let name = stage.name.trim();
                if !name.is_empty() && stage_seen.insert(name.to_string()) {
                    matched_stages.push(name.to_string());
                }
            }
        }
    }
    for rev in &selected_reviews {
        if let Some(ref sid) = rev.stage_id {
            if let Some(stage) = project.stages.iter().find(|s| s.id == *sid) {
                let name = stage.name.trim();
                if !name.is_empty() && stage_seen.insert(name.to_string()) {
                    matched_stages.push(name.to_string());
                }
            }
        }
    }

    let scope = matched_aliases
        .first()
        .and_then(|a| sanitize_semantic_scope_token(a))
        .or_else(|| derive_ascii_scope(&matched_paths));

    let prefix = match &scope {
        Some(sc) => format!("{}({}): ", commit_type, sc),
        None => format!("{}: ", commit_type),
    };

    let clean_single_line = |s: &str| -> String {
        s.lines()
            .next()
            .unwrap_or("")
            .trim()
            .chars()
            .take(64)
            .collect()
    };

    let summary = if let Some(first_todo) = selected_todos.first() {
        let title = clean_single_line(&first_todo.title);
        if selected_todos.len() > 1 {
            format!("{} (+{})", title, selected_todos.len() - 1)
        } else {
            title
        }
    } else if let Some(first_rev) = selected_reviews.first() {
        let title = clean_single_line(&first_rev.title);
        if selected_reviews.len() > 1 {
            format!("{} (+{})", title, selected_reviews.len() - 1)
        } else {
            title
        }
    } else if !matched_aliases.is_empty() {
        let distinct_from_scope: Vec<&String> = matched_aliases
            .iter()
            .filter(|a| scope.as_deref() != Some(a.as_str()))
            .collect();
        if !distinct_from_scope.is_empty() {
            let head: Vec<&str> = distinct_from_scope
                .iter()
                .take(2)
                .map(|s| s.as_str())
                .collect();
            if distinct_from_scope.len() > 2 {
                format!("{} (+{})", head.join(" / "), distinct_from_scope.len() - 2)
            } else {
                head.join(" / ")
            }
        } else if matched_paths.len() == 1 {
            let name = Path::new(&matched_paths[0])
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(&matched_paths[0]);
            format!("{} ({})", matched_aliases[0], name)
        } else {
            format!("{} ({} files)", matched_aliases[0], matched_paths.len())
        }
    } else if matched_paths.len() == 1 {
        Path::new(&matched_paths[0])
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&matched_paths[0])
            .to_string()
    } else if matched_paths.is_empty() {
        "project update".to_string()
    } else {
        format!("{} files", matched_paths.len())
    };

    let subject = format!("{}{}", prefix, summary);

    let mut body_sections: Vec<String> = Vec::new();
    let mut meta_lines: Vec<String> = Vec::new();
    if !matched_stages.is_empty() {
        meta_lines.push(format!("Stage: {}", matched_stages.join(", ")));
    }
    if !matched_aliases.is_empty() {
        meta_lines.push(format!("Nodes: {}", matched_aliases.join(", ")));
    }
    if !meta_lines.is_empty() {
        body_sections.push(meta_lines.join("\n"));
    }

    if !selected_todos.is_empty() {
        let mut lines = vec!["Todos:".to_string()];
        for t in &selected_todos {
            lines.push(format!("- [{}] {}", t.id, clean_single_line(&t.title)));
        }
        body_sections.push(lines.join("\n"));
    }

    if !selected_reviews.is_empty() {
        let mut lines = vec!["Reviews:".to_string()];
        for r in &selected_reviews {
            lines.push(format!("- [{}] {}", r.id, clean_single_line(&r.title)));
        }
        body_sections.push(lines.join("\n"));
    }

    if !matched_paths.is_empty() {
        let mut lines = vec!["Files:".to_string()];
        for p in matched_paths.iter().take(20) {
            lines.push(format!("- {}", p));
        }
        if matched_paths.len() > 20 {
            lines.push(format!("- ... (+{})", matched_paths.len() - 20));
        }
        body_sections.push(lines.join("\n"));
    }

    if !ascii_refs.is_empty() {
        body_sections.push(format!("Refs: {}", ascii_refs.join(", ")));
    }

    let body = body_sections.join("\n\n");
    let full_message = if body.is_empty() {
        subject.clone()
    } else {
        format!("{}\n\n{}", subject, body)
    };

    SemanticCommitDraft {
        subject,
        body,
        full_message,
        commit_type,
        scope,
        used_aliases: true,
        matched_paths,
        matched_aliases,
        matched_stages,
        matched_todo_ids,
        matched_review_ids,
    }
}

fn commit_hash_matches(a: &str, b: &str) -> bool {
    let na = a.trim().to_ascii_lowercase();
    let nb = b.trim().to_ascii_lowercase();
    if na.len() < 4 || nb.len() < 4 {
        return false;
    }
    na == nb || na.starts_with(&nb) || nb.starts_with(&na)
}

fn path_matches_scope(candidate: &str, target_node_path: &str) -> bool {
    if target_node_path.is_empty() {
        return true;
    }
    let cand = normalize_rel(candidate);
    if cand.is_empty() {
        return false;
    }
    rel_is_within_path(&cand, target_node_path)
        || rel_is_within_path(target_node_path, &cand)
        || paths_overlap(&cand, target_node_path)
}

fn timeline_kind_rank(kind: NodeTimelineEventKind) -> u8 {
    match kind {
        NodeTimelineEventKind::Checkpoint => 0,
        NodeTimelineEventKind::Commit => 1,
        NodeTimelineEventKind::Review => 2,
        NodeTimelineEventKind::Todo => 3,
    }
}

fn parse_rfc3339_epoch_nanos(ts: &str) -> Option<i128> {
    let dt = DateTime::parse_from_rfc3339(ts.trim()).ok()?;
    Some((dt.timestamp() as i128) * 1_000_000_000 + (dt.timestamp_subsec_nanos() as i128))
}

/// Pure aggregator that merges path-scoped Git commits, Step 5 checkpoints (`ambervein/cp/*`),
/// AmberVein reviews, and todos into a unified newest-first node evolution timeline.
pub fn build_node_evolution_timeline(
    project: &Project,
    node_path: &str,
    log: &GitLogSnapshot,
    checkpoints: &[GitCheckpoint],
) -> GitNodeTimeline {
    let target = normalize_rel(node_path);
    let node_alias = if target.is_empty() {
        Some(project.name.clone())
    } else {
        let alias_locale = project.alias_language.as_deref();
        let name = Path::new(&target)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&target);
        resolve_display_alias_for_locale(
            &project.node_aliases,
            &target,
            name,
            false,
            alias_locale,
        )
        .or_else(|| {
            resolve_display_alias_for_locale(
                &project.node_aliases,
                &target,
                name,
                true,
                alias_locale,
            )
        })
    };

    let commit_hashes: Vec<String> = log
        .commits
        .iter()
        .map(|c| c.hash.to_ascii_lowercase())
        .collect();

    let mut items: Vec<NodeTimelineItem> = Vec::new();
    let mut commit_count = 0usize;
    let mut checkpoint_count = 0usize;
    let mut review_count = 0usize;
    let mut todo_count = 0usize;

    // 1. Commits + attached Step 5 checkpoint badges
    for c in &log.commits {
        let badges: Vec<NodeTimelineCheckpointBadge> = checkpoints
            .iter()
            .filter(|cp| commit_hash_matches(&cp.commit_hash, &c.hash))
            .map(|cp| NodeTimelineCheckpointBadge {
                tag_name: cp.tag_name.clone(),
                label: cp.label.clone(),
                source: cp.source,
                relative_path: cp.relative_path.clone(),
            })
            .collect();

        let subtitle = if !c.author.is_empty() {
            Some(format!("{} · {} file(s)", c.author, c.file_count))
        } else {
            Some(format!("{} file(s)", c.file_count))
        };

        items.push(NodeTimelineItem {
            id: format!("commit:{}", c.hash),
            kind: NodeTimelineEventKind::Commit,
            timestamp: c.authored_at.clone(),
            title: c.subject.clone(),
            subtitle,
            commit_hash: Some(c.hash.clone()),
            short_hash: Some(c.short_hash.clone()),
            node_path: if target.is_empty() {
                c.files.first().cloned()
            } else {
                Some(target.clone())
            },
            tag_name: None,
            checkpoint_source: None,
            review_id: None,
            review_decision: None,
            review_lifecycle: None,
            todo_id: None,
            todo_status: None,
            todo_priority: None,
            checkpoints: badges,
        });
        commit_count += 1;
    }

    // 2. Step 5 Checkpoints matching target subtree OR matching a node commit
    let mut seen_tags: BTreeSet<String> = BTreeSet::new();
    for cp in checkpoints {
        let matches_path = if target.is_empty() {
            true
        } else {
            cp.relative_path
                .as_deref()
                .is_some_and(|rp| path_matches_scope(rp, &target))
        };
        let matches_commit = commit_hashes
            .iter()
            .any(|h| commit_hash_matches(&cp.commit_hash, h));
        if !(matches_path || matches_commit) {
            continue;
        }
        if !seen_tags.insert(cp.tag_name.clone()) {
            continue;
        }

        let subtitle = if !cp.note.trim().is_empty() {
            Some(cp.note.trim().to_string())
        } else {
            cp.relative_path.clone()
        };

        items.push(NodeTimelineItem {
            id: format!("checkpoint:{}", cp.tag_name),
            kind: NodeTimelineEventKind::Checkpoint,
            timestamp: cp.created_at.clone(),
            title: cp.label.clone(),
            subtitle,
            commit_hash: Some(cp.commit_hash.clone()),
            short_hash: Some(cp.short_hash.clone()),
            node_path: cp.relative_path.clone(),
            tag_name: Some(cp.tag_name.clone()),
            checkpoint_source: Some(cp.source),
            review_id: None,
            review_decision: None,
            review_lifecycle: None,
            todo_id: None,
            todo_status: None,
            todo_priority: None,
            checkpoints: Vec::new(),
        });
        checkpoint_count += 1;
    }

    // 3. Reviews matching target subtree OR commit_hash
    for r in &project.reviews {
        let matches_path = if target.is_empty() {
            true
        } else {
            r.node_path
                .as_deref()
                .is_some_and(|np| path_matches_scope(np, &target))
        };
        let matches_commit = r.commit_hash.as_deref().is_some_and(|ch| {
            commit_hashes
                .iter()
                .any(|h| commit_hash_matches(ch, h))
        });
        if !(matches_path || matches_commit) {
            continue;
        }

        let ts = r
            .updated_at
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&r.created_at)
            .to_string();
        let short_hash = r
            .commit_hash
            .as_deref()
            .map(|h| h.chars().take(7).collect::<String>());
        let subtitle = r
            .category
            .clone()
            .or_else(|| r.node_path.clone());

        items.push(NodeTimelineItem {
            id: format!("review:{}", r.id),
            kind: NodeTimelineEventKind::Review,
            timestamp: ts,
            title: r.title.clone(),
            subtitle,
            commit_hash: r.commit_hash.clone(),
            short_hash,
            node_path: r.node_path.clone(),
            tag_name: None,
            checkpoint_source: None,
            review_id: Some(r.id.clone()),
            review_decision: Some(r.decision.clone()),
            review_lifecycle: Some(r.lifecycle),
            todo_id: None,
            todo_status: None,
            todo_priority: None,
            checkpoints: Vec::new(),
        });
        review_count += 1;
    }

    // 4. Todos matching target subtree OR commit_hash
    for t in &project.todos {
        let matches_path = if target.is_empty() {
            true
        } else {
            t.node_path
                .as_deref()
                .is_some_and(|np| path_matches_scope(np, &target))
        };
        let matches_commit = t.commit_hash.as_deref().is_some_and(|ch| {
            commit_hashes
                .iter()
                .any(|h| commit_hash_matches(ch, h))
        });
        if !(matches_path || matches_commit) {
            continue;
        }

        let ts = if !t.updated_at.trim().is_empty() {
            t.updated_at.clone()
        } else {
            t.created_at.clone()
        };
        let short_hash = t
            .commit_hash
            .as_deref()
            .map(|h| h.chars().take(7).collect::<String>());
        let subtitle = if !t.assignee.trim().is_empty() {
            Some(t.assignee.clone())
        } else {
            t.node_path.clone()
        };

        items.push(NodeTimelineItem {
            id: format!("todo:{}", t.id),
            kind: NodeTimelineEventKind::Todo,
            timestamp: ts,
            title: t.title.clone(),
            subtitle,
            commit_hash: t.commit_hash.clone(),
            short_hash,
            node_path: t.node_path.clone(),
            tag_name: None,
            checkpoint_source: None,
            review_id: None,
            review_decision: None,
            review_lifecycle: None,
            todo_id: Some(t.id.clone()),
            todo_status: Some(t.status.clone()),
            todo_priority: Some(t.priority.clone()),
            checkpoints: Vec::new(),
        });
        todo_count += 1;
    }

    // Sort newest-first by parsed RFC3339 timestamp, deterministic tie-breaker
    items.sort_by(|a, b| {
        let ts_cmp = match (
            parse_rfc3339_epoch_nanos(&a.timestamp),
            parse_rfc3339_epoch_nanos(&b.timestamp),
        ) {
            (Some(ta), Some(tb)) => tb.cmp(&ta),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => b.timestamp.cmp(&a.timestamp),
        };
        ts_cmp
            .then_with(|| timeline_kind_rank(a.kind).cmp(&timeline_kind_rank(b.kind)))
            .then_with(|| a.id.cmp(&b.id))
    });

    let total_count = items.len();
    GitNodeTimeline {
        is_git_repo: log.is_git_repo,
        node_path: target,
        node_alias,
        total_count,
        checkpoint_count,
        commit_count,
        review_count,
        todo_count,
        items,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git_ops::GitCommitEntry;
    use crate::models::{BusinessStage, ReviewRecord, StageStatus, TodoItem};
    use std::collections::HashMap;

    fn sample_project() -> Project {
        let mut aliases = HashMap::new();
        aliases.insert(
            "crates/ambervein-core/src/git_ops.rs".to_string(),
            "Git工作区引擎".to_string(),
        );
        aliases.insert(
            "web/src/components/git/VisualStagingDrawer.tsx".to_string(),
            "ビジュアルステージング".to_string(), // Japanese alias to verify multi-language support
        );
        aliases.insert(
            "crates/ambervein-core".to_string(),
            "核心业务引擎".to_string(),
        );

        let mut stage_links = HashMap::new();
        stage_links.insert(
            "crates/ambervein-core/src/git_ops.rs".to_string(),
            "stage-m2".to_string(),
        );

        Project {
            id: "proj-1".to_string(),
            name: "AmberVein".to_string(),
            root_path: "/tmp/ambervein".to_string(),
            template_id: "software_dev".to_string(),
            description: String::new(),
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
            ignore_patterns: vec![],
            stages: vec![BusinessStage {
                id: "stage-m2".to_string(),
                name: "M2 语义提交阶段".to_string(),
                order: 2,
                status: StageStatus::InProgress,
                owner: "Dev".to_string(),
                start_date: None,
                due_date: None,
                progress: 60,
                color: "#f59e0b".to_string(),
                deliverables: vec![],
            }],
            reviews: vec![ReviewRecord {
                id: "rev-abc12345".to_string(),
                stage_id: Some("stage-m2".to_string()),
                node_path: Some("crates/ambervein-core/src/git_ops.rs".to_string()),
                title: "语义提交架构评审".to_string(),
                category: Some("architecture".to_string()),
                tags: vec![],
                participants: vec!["AI".to_string()],
                conclusion: "Approved".to_string(),
                decision: ReviewDecision::Approved,
                lifecycle: ReviewLifecycle::Final,
                commit_hash: Some("1111111".to_string()),
                created_at: "2026-03-10T10:00:00Z".to_string(),
                updated_at: None,
            }],
            todos: vec![TodoItem {
                id: "todo-12345678".to_string(),
                title: "实现可视化暂存与语义提交".to_string(),
                node_path: Some("crates/ambervein-core/src/git_ops.rs".to_string()),
                stage_id: Some("stage-m2".to_string()),
                status: TodoStatus::InProgress,
                priority: TodoPriority::High,
                assignee: "AI".to_string(),
                start_date: None,
                due_date: None,
                tags: vec!["git".to_string()],
                context: None,
                review_id: None,
                commit_hash: Some("2222222".to_string()),
                dispatch_mode: None,
                claimed_by: None,
                claimed_at: None,
                worktree_branch: None,
                related_docs: vec![],
                verification_matrix: vec![],
                review_pins: vec![],
                evidences: vec![],
                created_at: "2026-03-09T09:00:00Z".to_string(),
                updated_at: "2026-03-11T11:00:00Z".to_string(),
            }],
            version_finals: HashMap::new(),
            node_stage_links: stage_links,
            node_notes: HashMap::new(),
            custom_fields: HashMap::new(),
            node_parent_overrides: HashMap::new(),
            node_orders: HashMap::new(),
            human_locked_nodes: vec![],
            change_notices: vec![],
            node_aliases: aliases,
            virtual_nodes: vec![],
            hidden_nodes: vec![],
            node_links: vec![],
            node_colors: HashMap::new(),
            node_triage: HashMap::new(),
            node_roles: HashMap::new(),
            sub_canvases: vec![],
            arch_guardrails: vec![],
            causal_veins: vec![],
            guardrail_changelog: vec![],
            ide_sync: Default::default(),
            alias_language: None,
            git_sync_enabled: false,
        }
    }

    #[test]
    fn default_english_mode_has_zero_alias_or_non_ascii_leakage() {
        let project = sample_project();
        let paths = vec![
            "crates/ambervein-core/src/git_ops.rs".to_string(),
            "web/src/components/git/VisualStagingDrawer.tsx".to_string(),
        ];
        let req = SemanticCommitReq {
            paths: None,
            use_aliases: false,
            commit_type: None,
            todo_ids: Some(vec!["todo-12345678".to_string()]),
            review_ids: Some(vec!["rev-abc12345".to_string()]),
        };

        let draft = generate_semantic_commit_message(&project, &paths, &req);
        assert!(!draft.used_aliases);
        assert!(draft.matched_aliases.is_empty());
        assert!(draft.matched_stages.is_empty());
        assert!(
            draft.subject.is_ascii(),
            "English subject leaked non-ASCII: {}",
            draft.subject
        );
        assert!(
            draft.body.is_ascii(),
            "English body leaked non-ASCII: {}",
            draft.body
        );
        assert!(
            draft.full_message.is_ascii(),
            "English full_message leaked non-ASCII: {}",
            draft.full_message
        );
        assert!(!draft.full_message.contains("Git工作区引擎"));
        assert!(!draft.full_message.contains("ビジュアルステージング"));
        assert!(!draft.full_message.contains("M2 语义提交阶段"));
        assert!(!draft.full_message.contains("实现可视化暂存与语义提交"));
        assert!(!draft.full_message.contains("语义提交架构评审"));
        assert!(draft.body.contains("Refs: todo-12345678, rev-abc12345"));
        assert!(draft.body.contains("- crates/ambervein-core/src/git_ops.rs"));
    }

    #[test]
    fn opt_in_alias_mode_includes_multilanguage_aliases_stages_todos_and_reviews() {
        let project = sample_project();
        let paths = vec![
            "crates/ambervein-core/src/git_ops.rs".to_string(),
            "web/src/components/git/VisualStagingDrawer.tsx".to_string(),
        ];
        let req = SemanticCommitReq {
            paths: None,
            use_aliases: true,
            commit_type: Some("feat".to_string()),
            todo_ids: Some(vec!["todo-12345678".to_string()]),
            review_ids: Some(vec!["rev-abc12345".to_string()]),
        };

        let draft = generate_semantic_commit_message(&project, &paths, &req);
        assert!(draft.used_aliases);
        assert_eq!(draft.commit_type, "feat");
        assert!(draft.matched_aliases.contains(&"Git工作区引擎".to_string()));
        assert!(draft
            .matched_aliases
            .contains(&"ビジュアルステージング".to_string()));
        assert!(draft.matched_stages.contains(&"M2 语义提交阶段".to_string()));
        assert!(draft.subject.contains("Git工作区引擎"));
        assert!(draft.subject.contains("实现可视化暂存与语义提交"));
        assert!(draft.body.contains("Stage: M2 语义提交阶段"));
        assert!(draft.body.contains("ビジュアルステージング"));
        assert!(draft.body.contains("[todo-12345678] 实现可视化暂存与语义提交"));
        assert!(draft.body.contains("[rev-abc12345] 语义提交架构评审"));
        assert!(draft.body.contains("Refs: todo-12345678, rev-abc12345"));
    }

    #[test]
    fn timeline_merges_commits_checkpoints_reviews_and_todos_sorted_newest_first() {
        let project = sample_project();
        let log = GitLogSnapshot {
            is_git_repo: true,
            branch: Some("main".to_string()),
            commits: vec![
                GitCommitEntry {
                    hash: "2222222aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string(),
                    short_hash: "2222222".to_string(),
                    subject: "feat(git): stage and commit".to_string(),
                    body: String::new(),
                    author: "Alice".to_string(),
                    authored_at: "2026-03-11T08:00:00Z".to_string(),
                    files: vec!["crates/ambervein-core/src/git_ops.rs".to_string()],
                    file_count: 1,
                },
                GitCommitEntry {
                    hash: "1111111bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".to_string(),
                    short_hash: "1111111".to_string(),
                    subject: "feat(git): initial engine".to_string(),
                    body: String::new(),
                    author: "Bob".to_string(),
                    authored_at: "2026-03-09T12:00:00Z".to_string(),
                    files: vec!["crates/ambervein-core/src/git_ops.rs".to_string()],
                    file_count: 1,
                },
            ],
            has_more: false,
        };

        let checkpoints = vec![
            GitCheckpoint {
                tag_name: "ambervein/cp/20260311-stage-v1".to_string(),
                label: "Stage v1 Final".to_string(),
                note: "Locked milestone".to_string(),
                commit_hash: "2222222aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string(),
                short_hash: "2222222".to_string(),
                created_at: "2026-03-11T08:05:00Z".to_string(),
                source: CheckpointSource::VersionFinal,
                group_key: None,
                relative_path: Some("crates/ambervein-core/src/git_ops.rs".to_string()),
                is_head: true,
            },
            GitCheckpoint {
                tag_name: "ambervein/cp/20260312-unrelated".to_string(),
                label: "Unrelated Asset".to_string(),
                note: String::new(),
                commit_hash: "9999999ccccccccccccccccccccccccccccccccc".to_string(),
                short_hash: "9999999".to_string(),
                created_at: "2026-03-12T08:00:00Z".to_string(),
                source: CheckpointSource::Manual,
                group_key: None,
                relative_path: Some("assets/other.png".to_string()),
                is_head: false,
            },
        ];

        let timeline = build_node_evolution_timeline(
            &project,
            "crates/ambervein-core/src/git_ops.rs",
            &log,
            &checkpoints,
        );

        assert!(timeline.is_git_repo);
        assert_eq!(timeline.node_alias.as_deref(), Some("Git工作区引擎"));
        assert_eq!(timeline.commit_count, 2);
        assert_eq!(timeline.checkpoint_count, 1);
        assert_eq!(timeline.review_count, 1);
        assert_eq!(timeline.todo_count, 1);
        assert_eq!(timeline.total_count, 5);

        // Unrelated checkpoint must be excluded
        assert!(!timeline
            .items
            .iter()
            .any(|i| i.tag_name.as_deref() == Some("ambervein/cp/20260312-unrelated")));

        // Verify newest-first ordering:
        // 1. todo (2026-03-11T11:00Z)
        // 2. checkpoint (2026-03-11T08:05Z)
        // 3. commit 2222222 (2026-03-11T08:00Z) with checkpoint badge attached
        // 4. review (2026-03-10T10:00Z)
        // 5. commit 1111111 (2026-03-09T12:00Z)
        let kinds: Vec<NodeTimelineEventKind> = timeline.items.iter().map(|i| i.kind).collect();
        assert_eq!(
            kinds,
            vec![
                NodeTimelineEventKind::Todo,
                NodeTimelineEventKind::Checkpoint,
                NodeTimelineEventKind::Commit,
                NodeTimelineEventKind::Review,
                NodeTimelineEventKind::Commit,
            ]
        );

        // Verify checkpoint badge attached onto matching commit
        assert_eq!(timeline.items[2].checkpoints.len(), 1);
        assert_eq!(
            timeline.items[2].checkpoints[0].tag_name,
            "ambervein/cp/20260311-stage-v1"
        );
    }

    #[test]
    fn english_project_never_leaks_builtin_chinese_aliases_in_timeline_or_commit() {
        let mut project = sample_project();
        project.alias_language = Some("en".to_string());
        project.node_aliases.clear();

        let log = GitLogSnapshot {
            is_git_repo: true,
            branch: Some("main".to_string()),
            commits: vec![],
            has_more: false,
        };

        // Standard paths (`src/main.rs`, `README.md`) must NOT receive built-in Chinese aliases
        let tl_src = build_node_evolution_timeline(&project, "src", &log, &[]);
        assert_eq!(tl_src.node_alias, None);
        let tl_readme = build_node_evolution_timeline(&project, "README.md", &log, &[]);
        assert_eq!(tl_readme.node_alias, None);

        // Even with use_aliases=true, English project must not inject "核心源码" / "项目说明文档"
        let draft = generate_semantic_commit_message(
            &project,
            &["src/main.rs".to_string(), "README.md".to_string()],
            &SemanticCommitReq {
                paths: None,
                commit_type: Some("feat".to_string()),
                use_aliases: true,
                todo_ids: None,
                review_ids: None,
            },
        );
        assert!(
            !draft.full_message.contains("核心源码")
                && !draft.full_message.contains("项目说明文档"),
            "English project leaked built-in Chinese alias into commit message: {}",
            draft.full_message
        );

        // Switching alias_language to zh-CN activates built-in Chinese aliases as expected
        project.alias_language = Some("zh-CN".to_string());
        let tl_zh = build_node_evolution_timeline(&project, "README.md", &log, &[]);
        assert_eq!(tl_zh.node_alias.as_deref(), Some("项目说明文档"));
    }
}
