use super::{find_mut, ProjectStore, StoreError};
use crate::guardrails::evaluate_project_guardrails;
use crate::models::{
    ClaimTodoInput, ClaimTodoOutcome, ClaimableTodoBrief, ClaimableTodosResult, OccupiedNodePath,
    Project, ReleaseTodoInput, ReviewLifecycle, ReviewRecord, TodoDispatchMode, TodoEvidenceItem,
    TodoEvidenceKind, TodoGitBrief, TodoHandoffPackage, TodoItem, TodoPriority, TodoReviewBrief,
    TodoReviewPin, TodoStageBrief, TodoStatus, TodoVerificationItem,
};
use crate::scanner::{normalize_rel, validate_rel_path};
use crate::veins::match_veins_for_paths;
use chrono::Utc;
use std::collections::HashSet;
use std::path::Path;
use uuid::Uuid;

pub const MAX_TODO_VERIFICATION_ITEMS: usize = 50;
pub const MAX_TODO_REVIEW_PINS: usize = 50;
pub const MAX_TODO_EVIDENCES: usize = 30;

#[derive(Debug, Clone, Default)]
pub struct TodoReviewExtensions {
    pub verification_matrix: Option<Vec<TodoVerificationItem>>,
    pub review_pins: Option<Vec<TodoReviewPin>>,
    pub evidences: Option<Vec<TodoEvidenceItem>>,
    pub resolve_pin_ids: Option<Vec<String>>,
}

fn has_windows_drive_prefix(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn validate_no_uri_or_drive_prefix(raw: &str, field_name: &str) -> Result<(), StoreError> {
    if raw.contains("://") {
        return Err(StoreError::RuleViolation(format!(
            "Invalid {} '{}': URI schemes are not allowed; use a project-relative path",
            field_name, raw
        )));
    }
    if has_windows_drive_prefix(raw) {
        return Err(StoreError::RuleViolation(format!(
            "Invalid {} '{}': Windows drive letter prefix is not allowed; use a project-relative path",
            field_name, raw
        )));
    }
    Ok(())
}

/// Parse an exact trailing `:L\d+(-L?\d+)?` line anchor suffix when `:` is present in `trimmed`.
/// Any `:` in a review pin target MUST form a valid trailing line suffix (no NTFS ADS `foo:bar`,
/// no malformed `:L`, `:Labc`, `:10`, `:L10:L20`).
fn split_trailing_line_suffix(trimmed: &str) -> Result<Option<(&str, &str)>, StoreError> {
    let Some(colon_idx) = trimmed.rfind(':') else {
        return Ok(None);
    };
    let path_part = &trimmed[..colon_idx];
    if path_part.contains(':') {
        return Err(StoreError::RuleViolation(format!(
            "Invalid review pin target '{}': unexpected ':' in path portion",
            trimmed
        )));
    }
    let after = &trimmed[colon_idx + 1..];
    let Some(rest) = after.strip_prefix('L') else {
        return Err(StoreError::RuleViolation(format!(
            "Invalid review pin line suffix in '{}': expected :L<line> or :L<start>-L<end>",
            trimmed
        )));
    };
    if rest.is_empty() {
        return Err(StoreError::RuleViolation(format!(
            "Invalid review pin line suffix in '{}': expected :L<line> or :L<start>-L<end>",
            trimmed
        )));
    }

    if let Some((start_str, end_raw)) = rest.split_once('-') {
        let end_str = end_raw.strip_prefix('L').unwrap_or(end_raw);
        if start_str.is_empty()
            || !start_str.bytes().all(|b| b.is_ascii_digit())
            || end_str.is_empty()
            || !end_str.bytes().all(|b| b.is_ascii_digit())
        {
            return Err(StoreError::RuleViolation(format!(
                "Invalid review pin line range suffix in '{}': expected :L<start>-L<end> or :L<start>-<end>",
                trimmed
            )));
        }
        let start: usize = start_str.parse().map_err(|_| {
            StoreError::RuleViolation(format!("Invalid review pin start line in '{}'", trimmed))
        })?;
        let end: usize = end_str.parse().map_err(|_| {
            StoreError::RuleViolation(format!("Invalid review pin end line in '{}'", trimmed))
        })?;
        if start == 0 || end < start {
            return Err(StoreError::RuleViolation(format!(
                "Invalid review pin line range in '{}': line numbers must be positive with end >= start",
                trimmed
            )));
        }
    } else {
        if !rest.bytes().all(|b| b.is_ascii_digit()) {
            return Err(StoreError::RuleViolation(format!(
                "Invalid review pin line suffix in '{}': expected :L<line>",
                trimmed
            )));
        }
        let line: usize = rest.parse().map_err(|_| {
            StoreError::RuleViolation(format!("Invalid review pin line number in '{}'", trimmed))
        })?;
        if line == 0 {
            return Err(StoreError::RuleViolation(format!(
                "Invalid review pin line number in '{}': line numbers must be >= 1",
                trimmed
            )));
        }
    }

    Ok(Some((path_part, &trimmed[colon_idx..])))
}

/// Strictly validate and normalize a review pin target into `(normalized_target, validated_rel_path)`.
/// Supports plain relative paths (`src/app.rs`), trailing line suffixes (`src/app.rs:L10`,
/// `src/app.rs:L10-20`, `src/app.rs:L10-L20`), and trailing symbol suffixes (`src/app.rs#symbol`).
/// Blocks URIs (`://`), Windows drive prefixes, stray colons/NTFS ADS, malformed `:L`/`#` anchors,
/// absolute paths, and `..` traversal.
pub fn validate_and_normalize_pin_target(raw: &str) -> Result<(String, String), StoreError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(StoreError::RuleViolation(
            "Review pin target cannot be empty".to_string(),
        ));
    }
    if trimmed.contains('\0') {
        return Err(StoreError::RuleViolation(
            "Review pin target contains illegal NUL byte".to_string(),
        ));
    }
    validate_no_uri_or_drive_prefix(trimmed, "review pin target")?;

    let (path_part, suffix): (&str, Option<&str>) = if let Some(hash_idx) = trimmed.find('#') {
        let p = &trimmed[..hash_idx];
        let sym = &trimmed[hash_idx + 1..];
        if p.contains(':') {
            return Err(StoreError::RuleViolation(format!(
                "Invalid review pin target '{}': cannot combine ':' with '#symbol' anchor",
                raw
            )));
        }
        if sym.is_empty()
            || sym.contains('#')
            || sym.contains('/')
            || sym.contains('\\')
            || sym.contains("..")
            || sym.chars().any(char::is_whitespace)
        {
            return Err(StoreError::RuleViolation(format!(
                "Invalid review pin symbol suffix in '{}': symbol must be non-empty and free of whitespace, '#', '/', '\\', or '..'",
                raw
            )));
        }
        (p, Some(&trimmed[hash_idx..]))
    } else if let Some((p, s)) = split_trailing_line_suffix(trimmed)? {
        (p, Some(s))
    } else {
        (trimmed, None)
    };

    let validated_path = validate_rel_path(path_part).map_err(|e| {
        StoreError::RuleViolation(format!("Invalid review pin target '{}': {}", raw, e))
    })?;

    let normalized_target = match suffix {
        Some(suf) => format!("{}{}", validated_path, suf),
        None => validated_path.clone(),
    };
    Ok((normalized_target, validated_path))
}

fn clean_verification_matrix(
    raw: Vec<TodoVerificationItem>,
) -> Result<Vec<TodoVerificationItem>, StoreError> {
    if raw.len() > MAX_TODO_VERIFICATION_ITEMS {
        return Err(StoreError::RuleViolation(format!(
            "Too many verification_matrix items ({}): max is {}",
            raw.len(),
            MAX_TODO_VERIFICATION_ITEMS
        )));
    }
    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut out = Vec::with_capacity(raw.len());
    for item in raw {
        let scenario = item.scenario.trim().to_string();
        if scenario.is_empty() {
            return Err(StoreError::RuleViolation(
                "Verification matrix item `scenario` cannot be empty".to_string(),
            ));
        }
        let expected = item.expected.trim().to_string();
        if expected.is_empty() {
            return Err(StoreError::RuleViolation(
                "Verification matrix item `expected` cannot be empty".to_string(),
            ));
        }
        let raw_id = item.id.trim();
        let id = if !raw_id.is_empty() && !seen_ids.contains(raw_id) {
            raw_id.to_string()
        } else {
            format!("ver-{}", &Uuid::new_v4().to_string()[..8])
        };
        seen_ids.insert(id.clone());
        let command = item
            .command
            .map(|c| c.trim().to_string())
            .filter(|c| !c.is_empty());
        let note = item
            .note
            .map(|n| n.trim().to_string())
            .filter(|n| !n.is_empty());
        out.push(TodoVerificationItem {
            id,
            scenario,
            expected,
            command,
            status: item.status,
            note,
        });
    }
    Ok(out)
}

fn clean_review_pins(
    raw: Vec<TodoReviewPin>,
    existing: &[TodoReviewPin],
    now: &str,
) -> Result<Vec<TodoReviewPin>, StoreError> {
    if raw.len() > MAX_TODO_REVIEW_PINS {
        return Err(StoreError::RuleViolation(format!(
            "Too many review_pins ({}): max is {}",
            raw.len(),
            MAX_TODO_REVIEW_PINS
        )));
    }
    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut out = Vec::with_capacity(raw.len());
    for pin in raw {
        let (target, _) = validate_and_normalize_pin_target(&pin.target)?;
        let comment = pin.comment.trim().to_string();
        if comment.is_empty() {
            return Err(StoreError::RuleViolation(
                "Review pin `comment` cannot be empty".to_string(),
            ));
        }
        let raw_id = pin.id.trim();
        let id = if !raw_id.is_empty() && !seen_ids.contains(raw_id) {
            raw_id.to_string()
        } else {
            format!("pin-{}", &Uuid::new_v4().to_string()[..8])
        };
        seen_ids.insert(id.clone());
        let prev = existing.iter().find(|p| p.id == id);

        let vein_id = pin
            .vein_id
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        let guardrail_id = pin
            .guardrail_id
            .map(|g| g.trim().to_string())
            .filter(|g| !g.is_empty());
        let created_at = if !pin.created_at.trim().is_empty() {
            pin.created_at.trim().to_string()
        } else if let Some(prev_pin) = prev.filter(|p| !p.created_at.trim().is_empty()) {
            prev_pin.created_at.clone()
        } else {
            now.to_string()
        };
        let resolved_at = if pin.resolved {
            pin.resolved_at
                .map(|r| r.trim().to_string())
                .filter(|r| !r.is_empty())
                .or_else(|| {
                    prev.and_then(|p| p.resolved_at.as_deref())
                        .map(str::trim)
                        .filter(|r| !r.is_empty())
                        .map(str::to_string)
                })
                .or_else(|| Some(now.to_string()))
        } else {
            None
        };

        out.push(TodoReviewPin {
            id,
            target,
            comment,
            vein_id,
            guardrail_id,
            resolved: pin.resolved,
            created_at,
            resolved_at,
        });
    }
    Ok(out)
}

fn clean_evidences(
    raw: Vec<TodoEvidenceItem>,
    existing: &[TodoEvidenceItem],
    now: &str,
) -> Result<Vec<TodoEvidenceItem>, StoreError> {
    if raw.len() > MAX_TODO_EVIDENCES {
        return Err(StoreError::RuleViolation(format!(
            "Too many evidences ({}): max is {}",
            raw.len(),
            MAX_TODO_EVIDENCES
        )));
    }
    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut out: Vec<TodoEvidenceItem> = Vec::with_capacity(raw.len());
    for ev in raw {
        let trimmed_path = ev.path.trim();
        if trimmed_path.is_empty() {
            return Err(StoreError::RuleViolation(
                "Evidence `path` cannot be empty".to_string(),
            ));
        }
        validate_no_uri_or_drive_prefix(trimmed_path, "evidence path")?;
        if trimmed_path.contains(':') {
            return Err(StoreError::RuleViolation(format!(
                "Invalid evidence path '{}': ':' is not allowed in project-relative file paths",
                ev.path
            )));
        }
        let validated = validate_rel_path(trimmed_path).map_err(|e| {
            StoreError::RuleViolation(format!("Invalid evidence path '{}': {}", ev.path, e))
        })?;
        let already_present = out.iter().any(|item| {
            #[cfg(windows)]
            {
                item.path.eq_ignore_ascii_case(&validated)
            }
            #[cfg(not(windows))]
            {
                item.path == validated
            }
        });
        if already_present {
            continue;
        }
        let kind = if ev.kind == TodoEvidenceKind::Other {
            TodoEvidenceKind::infer_from_path(&validated)
        } else {
            ev.kind
        };
        let raw_id = ev.id.trim();
        let id = if !raw_id.is_empty() && !seen_ids.contains(raw_id) {
            raw_id.to_string()
        } else {
            format!("ev-{}", &Uuid::new_v4().to_string()[..8])
        };
        seen_ids.insert(id.clone());
        let prev = existing.iter().find(|e| {
            e.id == id || {
                #[cfg(windows)]
                {
                    e.path.eq_ignore_ascii_case(&validated)
                }
                #[cfg(not(windows))]
                {
                    e.path == validated
                }
            }
        });
        let label = ev
            .label
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty());
        let created_at = if !ev.created_at.trim().is_empty() {
            ev.created_at.trim().to_string()
        } else if let Some(prev_ev) = prev.filter(|e| !e.created_at.trim().is_empty()) {
            prev_ev.created_at.clone()
        } else {
            now.to_string()
        };
        out.push(TodoEvidenceItem {
            id,
            path: validated,
            kind,
            label,
            created_at,
        });
    }
    Ok(out)
}

fn clean_related_docs(raw: Vec<String>) -> Result<Vec<String>, StoreError> {
    let mut out: Vec<String> = Vec::new();
    for entry in raw {
        let trimmed = entry.trim();
        if trimmed.is_empty() {
            continue;
        }
        let validated = validate_rel_path(trimmed).map_err(|e| {
            StoreError::RuleViolation(format!("Invalid related_docs path '{}': {}", entry, e))
        })?;
        if !out.iter().any(|existing| {
            #[cfg(windows)]
            {
                existing.eq_ignore_ascii_case(&validated)
            }
            #[cfg(not(windows))]
            {
                existing == &validated
            }
        }) {
            out.push(validated);
        }
    }
    Ok(out)
}

fn normalize_overlap_path(raw: &str) -> String {
    raw.trim()
        .replace('\\', "/")
        .split('/')
        .filter(|seg| !seg.is_empty() && *seg != ".")
        .collect::<Vec<_>>()
        .join("/")
}

/// Returns true if two relative node paths represent the same path or a parent/child prefix.
/// Empty or dot-only paths never conflict. Uses case-insensitive matching on Windows and macOS APFS.
pub fn paths_overlap(a: &str, b: &str) -> bool {
    let na = normalize_overlap_path(a);
    let nb = normalize_overlap_path(b);
    if na.is_empty() || nb.is_empty() {
        return false;
    }
    #[cfg(any(windows, target_os = "macos"))]
    let (na, nb) = (na.to_lowercase(), nb.to_lowercase());
    na == nb
        || na.starts_with(&format!("{}/", nb))
        || nb.starts_with(&format!("{}/", na))
}

fn agent_matches_assignee(assignee: &str, agent_label: &str) -> bool {
    let target = assignee.trim();
    let caller = agent_label.trim();
    if target.is_empty() || caller.is_empty() {
        return false;
    }
    if target.eq_ignore_ascii_case(caller) {
        return true;
    }
    // Also match base client name before `@branch` (e.g. assignee "Claude" matches "Claude@feat/x")
    caller
        .split('@')
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_some_and(|base| target.eq_ignore_ascii_case(base))
}

impl ProjectStore {
    #[allow(clippy::too_many_arguments)]
    pub fn add_todo(
        &self,
        project_id: &str,
        title: String,
        node_path: Option<String>,
        stage_id: Option<String>,
        priority: TodoPriority,
        assignee: String,
        start_date: Option<String>,
        due_date: Option<String>,
        tags: Vec<String>,
        context: Option<String>,
        commit_hash: Option<String>,
        review_id: Option<String>,
        dispatch_mode: Option<TodoDispatchMode>,
    ) -> Result<TodoItem, StoreError> {
        self.add_todo_with_docs(
            project_id,
            title,
            node_path,
            stage_id,
            priority,
            assignee,
            start_date,
            due_date,
            tags,
            context,
            commit_hash,
            review_id,
            dispatch_mode,
            Vec::new(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add_todo_with_docs(
        &self,
        project_id: &str,
        title: String,
        node_path: Option<String>,
        stage_id: Option<String>,
        priority: TodoPriority,
        assignee: String,
        start_date: Option<String>,
        due_date: Option<String>,
        tags: Vec<String>,
        context: Option<String>,
        commit_hash: Option<String>,
        review_id: Option<String>,
        dispatch_mode: Option<TodoDispatchMode>,
        related_docs: Vec<String>,
    ) -> Result<TodoItem, StoreError> {
        self.add_todo_extended(
            project_id,
            title,
            node_path,
            stage_id,
            priority,
            assignee,
            start_date,
            due_date,
            tags,
            context,
            commit_hash,
            review_id,
            dispatch_mode,
            related_docs,
            TodoReviewExtensions::default(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add_todo_extended(
        &self,
        project_id: &str,
        title: String,
        node_path: Option<String>,
        stage_id: Option<String>,
        priority: TodoPriority,
        assignee: String,
        start_date: Option<String>,
        due_date: Option<String>,
        tags: Vec<String>,
        context: Option<String>,
        commit_hash: Option<String>,
        review_id: Option<String>,
        dispatch_mode: Option<TodoDispatchMode>,
        related_docs: Vec<String>,
        extensions: TodoReviewExtensions,
    ) -> Result<TodoItem, StoreError> {
        let now = Utc::now().to_rfc3339();
        let cleaned_docs = clean_related_docs(related_docs)?;
        let cleaned_verification = extensions
            .verification_matrix
            .map(clean_verification_matrix)
            .transpose()?
            .unwrap_or_default();
        let cleaned_pins = extensions
            .review_pins
            .map(|pins| clean_review_pins(pins, &[], &now))
            .transpose()?
            .unwrap_or_default();
        let cleaned_evidences = extensions
            .evidences
            .map(|evs| clean_evidences(evs, &[], &now))
            .transpose()?
            .unwrap_or_default();

        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let clean_context = context
            .map(|c| c.trim().to_string())
            .filter(|c| !c.is_empty());
        let resolved_commit = match commit_hash {
            Some(raw) => {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    Some(crate::git_ops::validate_commit_hash(trimmed)?)
                }
            }
            None => None,
        };
        let resolved_review_id = match review_id {
            Some(raw) => {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    None
                } else if p.reviews.iter().any(|r| r.id == trimmed) {
                    Some(trimmed.to_string())
                } else {
                    return Err(StoreError::ItemNotFound(format!("Review {}", trimmed)));
                }
            }
            None => None,
        };
        let resolved_assignee = if assignee.trim().is_empty() {
            "Unassigned".to_string()
        } else {
            assignee
        };
        let normalized_dispatch = TodoDispatchMode::normalize_opt(dispatch_mode);
        let assignee_trimmed = resolved_assignee.trim();
        if normalized_dispatch == Some(TodoDispatchMode::AssignedToAi)
            && (assignee_trimmed.is_empty()
                || assignee_trimmed.eq_ignore_ascii_case("unassigned")
                || assignee_trimmed == "未指派")
        {
            return Err(StoreError::RuleViolation(
                "dispatch_mode='assigned_to_ai' requires a non-empty target agent in `assignee`"
                    .to_string(),
            ));
        }
        let item = TodoItem {
            id: format!("todo-{}", &Uuid::new_v4().to_string()[..8]),
            title,
            node_path: node_path.map(|s| normalize_rel(&s)),
            stage_id,
            status: TodoStatus::Todo,
            priority,
            assignee: resolved_assignee,
            start_date,
            due_date,
            tags,
            context: clean_context,
            review_id: resolved_review_id,
            commit_hash: resolved_commit,
            dispatch_mode: normalized_dispatch,
            claimed_by: None,
            claimed_at: None,
            worktree_branch: None,
            related_docs: cleaned_docs,
            verification_matrix: cleaned_verification,
            review_pins: cleaned_pins,
            evidences: cleaned_evidences,
            created_at: now.clone(),
            updated_at: now,
        };
        p.todos.push(item.clone());
        p.updated_at = Utc::now().to_rfc3339();
        let persisted_project_id = p.id.clone();
        self.persist_for_project_by_id(&mut guard, &persisted_project_id)?;
        Ok(item)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_todo(
        &self,
        project_id: &str,
        todo_id: &str,
        title: Option<String>,
        node_path: Option<Option<String>>,
        status: Option<TodoStatus>,
        priority: Option<TodoPriority>,
        assignee: Option<String>,
        start_date: Option<Option<String>>,
        due_date: Option<Option<String>>,
        stage_id: Option<Option<String>>,
        context: Option<Option<String>>,
        commit_hash: Option<Option<String>>,
        review_id: Option<Option<String>>,
        dispatch_mode: Option<TodoDispatchMode>,
        worktree_branch: Option<Option<String>>,
    ) -> Result<TodoItem, StoreError> {
        self.update_todo_with_docs(
            project_id,
            todo_id,
            title,
            node_path,
            status,
            priority,
            assignee,
            start_date,
            due_date,
            stage_id,
            context,
            commit_hash,
            review_id,
            dispatch_mode,
            worktree_branch,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_todo_with_docs(
        &self,
        project_id: &str,
        todo_id: &str,
        title: Option<String>,
        node_path: Option<Option<String>>,
        status: Option<TodoStatus>,
        priority: Option<TodoPriority>,
        assignee: Option<String>,
        start_date: Option<Option<String>>,
        due_date: Option<Option<String>>,
        stage_id: Option<Option<String>>,
        context: Option<Option<String>>,
        commit_hash: Option<Option<String>>,
        review_id: Option<Option<String>>,
        dispatch_mode: Option<TodoDispatchMode>,
        worktree_branch: Option<Option<String>>,
        related_docs: Option<Vec<String>>,
    ) -> Result<TodoItem, StoreError> {
        self.update_todo_extended(
            project_id,
            todo_id,
            title,
            node_path,
            status,
            priority,
            assignee,
            start_date,
            due_date,
            stage_id,
            context,
            commit_hash,
            review_id,
            dispatch_mode,
            worktree_branch,
            related_docs,
            None,
            TodoReviewExtensions::default(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_todo_extended(
        &self,
        project_id: &str,
        todo_id: &str,
        title: Option<String>,
        node_path: Option<Option<String>>,
        status: Option<TodoStatus>,
        priority: Option<TodoPriority>,
        assignee: Option<String>,
        start_date: Option<Option<String>>,
        due_date: Option<Option<String>>,
        stage_id: Option<Option<String>>,
        context: Option<Option<String>>,
        commit_hash: Option<Option<String>>,
        review_id: Option<Option<String>>,
        dispatch_mode: Option<TodoDispatchMode>,
        worktree_branch: Option<Option<String>>,
        related_docs: Option<Vec<String>>,
        tags: Option<Vec<String>>,
        extensions: TodoReviewExtensions,
    ) -> Result<TodoItem, StoreError> {
        let cleaned_docs_update = related_docs.map(clean_related_docs).transpose()?;
        let cleaned_verification_update = extensions
            .verification_matrix
            .map(clean_verification_matrix)
            .transpose()?;
        let transitioned_to_review_or_done =
            matches!(status, Some(TodoStatus::Review | TodoStatus::Done));
        // Read Git HEAD outside the exclusive store lock when auto-capturing commit hash on Review/Done.
        let auto_head_commit = if commit_hash.is_none() && transitioned_to_review_or_done {
            self.get_project(project_id)
                .ok()
                .and_then(|proj| crate::git_ops::read_head_commit_hash(Path::new(&proj.root_path)))
        } else {
            None
        };

        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let resolved_review_update = match review_id {
            Some(Some(raw)) if !raw.trim().is_empty() => {
                let trimmed = raw.trim();
                if p.reviews.iter().any(|r| r.id == trimmed) {
                    Some(Some(trimmed.to_string()))
                } else {
                    return Err(StoreError::ItemNotFound(format!("Review {}", trimmed)));
                }
            }
            Some(_) => Some(None),
            None => None,
        };
        let item = p
            .todos
            .iter_mut()
            .find(|t| t.id == todo_id)
            .ok_or_else(|| StoreError::ItemNotFound(todo_id.to_string()))?;

        let now = Utc::now().to_rfc3339();
        let cleaned_pins_update = extensions
            .review_pins
            .map(|pins| clean_review_pins(pins, &item.review_pins, &now))
            .transpose()?;
        let cleaned_evidences_update = extensions
            .evidences
            .map(|evs| clean_evidences(evs, &item.evidences, &now))
            .transpose()?;

        let next_dispatch = match dispatch_mode {
            Some(dm) => TodoDispatchMode::normalize_opt(Some(dm)),
            None => item.dispatch_mode,
        };
        let next_assignee = assignee
            .as_deref()
            .map(str::trim)
            .unwrap_or(item.assignee.trim());
        if next_dispatch == Some(TodoDispatchMode::AssignedToAi)
            && (next_assignee.is_empty()
                || next_assignee.eq_ignore_ascii_case("unassigned")
                || next_assignee == "未指派")
        {
            return Err(StoreError::RuleViolation(
                "dispatch_mode='assigned_to_ai' requires a non-empty target agent in `assignee`"
                    .to_string(),
            ));
        }

        // Pre-validate commit_hash and resolve_pin_ids before mutating item so errors leave state clean
        let resolved_commit_update = match commit_hash {
            Some(Some(raw)) if !raw.trim().is_empty() => {
                Some(Some(crate::git_ops::validate_commit_hash(&raw)?))
            }
            Some(_) => Some(None),
            None => None,
        };
        let resolve_ids_clean: Option<Vec<String>> = extensions.resolve_pin_ids.map(|ids| {
            ids.into_iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        });
        if let Some(ref rids) = resolve_ids_clean {
            let target_pins = cleaned_pins_update.as_deref().unwrap_or(&item.review_pins);
            for rid in rids {
                if !target_pins.iter().any(|pin| pin.id == *rid) {
                    return Err(StoreError::ItemNotFound(format!("Review pin {}", rid)));
                }
            }
        }

        if let Some(t) = title {
            item.title = t;
        }
        if let Some(np) = node_path {
            item.node_path = np.map(|s| normalize_rel(&s)).filter(|s| !s.is_empty());
        }
        if let Some(s) = status {
            if s == TodoStatus::Todo && item.claimed_by.is_some() {
                item.claimed_by = None;
                item.claimed_at = None;
                if worktree_branch.is_none() {
                    item.worktree_branch = None;
                }
            }
            item.status = s;
        }
        if let Some(pr) = priority {
            item.priority = pr;
        }
        if let Some(a) = assignee {
            item.assignee = a;
        }
        if let Some(sd) = start_date {
            item.start_date = sd;
        }
        if let Some(dd) = due_date {
            item.due_date = dd;
        }
        if let Some(st) = stage_id {
            item.stage_id = st;
        }
        if let Some(ctx) = context {
            item.context = ctx.map(|c| c.trim().to_string()).filter(|c| !c.is_empty());
        }
        if let Some(rid_opt) = resolved_review_update {
            item.review_id = rid_opt;
        }
        if let Some(dm) = dispatch_mode {
            item.dispatch_mode = TodoDispatchMode::normalize_opt(Some(dm));
        }
        if let Some(wb_opt) = worktree_branch {
            item.worktree_branch = wb_opt
                .map(|b| b.trim().to_string())
                .filter(|b| !b.is_empty());
        }
        if let Some(docs) = cleaned_docs_update {
            item.related_docs = docs;
        }
        if let Some(raw_tags) = tags {
            let mut clean_tags: Vec<String> = Vec::new();
            for t in raw_tags {
                let trimmed = t.trim().to_string();
                if !trimmed.is_empty() && !clean_tags.contains(&trimmed) {
                    clean_tags.push(trimmed);
                }
            }
            item.tags = clean_tags;
        }
        if let Some(vm) = cleaned_verification_update {
            item.verification_matrix = vm;
        }
        if let Some(pins) = cleaned_pins_update {
            item.review_pins = pins;
        }
        if let Some(evs) = cleaned_evidences_update {
            item.evidences = evs;
        }
        if let Some(rids) = resolve_ids_clean {
            for rid in rids {
                for pin in &mut item.review_pins {
                    if pin.id == rid {
                        pin.resolved = true;
                        if pin
                            .resolved_at
                            .as_deref()
                            .map(str::trim)
                            .unwrap_or("")
                            .is_empty()
                        {
                            pin.resolved_at = Some(now.clone());
                        }
                    }
                }
            }
        }
        if let Some(hash_opt) = resolved_commit_update {
            item.commit_hash = hash_opt;
        } else if transitioned_to_review_or_done && item.commit_hash.is_none() {
            item.commit_hash = auto_head_commit;
        }
        item.updated_at = now.clone();
        let cloned = item.clone();
        p.updated_at = now;
        let persisted_project_id = p.id.clone();
        self.persist_for_project_by_id(&mut guard, &persisted_project_id)?;
        Ok(cloned)
    }

    /// List claimable AI-dispatched todos alongside currently occupied `in_progress` node paths.
    pub fn list_claimable_todos(
        &self,
        project_id: &str,
        agent_label: Option<&str>,
        tag: Option<&str>,
        include_occupied_conflicts: bool,
    ) -> Result<ClaimableTodosResult, StoreError> {
        let guard = self.lock_for_read()?;
        let p = guard
            .projects
            .iter()
            .find(|p| p.id.eq_ignore_ascii_case(project_id) || p.name.eq_ignore_ascii_case(project_id))
            .ok_or_else(|| StoreError::ProjectNotFound(project_id.to_string()))?;

        let occupied_paths = collect_occupied_paths(p, None);
        let agent_filter = agent_label.map(str::trim).filter(|s| !s.is_empty());
        let tag_filter = tag.map(str::trim).filter(|s| !s.is_empty());

        let mut claimable: Vec<ClaimableTodoBrief> = p
            .todos
            .iter()
            .filter_map(|t| {
                if t.status != TodoStatus::Todo || t.claimed_by.is_some() {
                    return None;
                }
                let mode = t.dispatch_mode.unwrap_or(TodoDispatchMode::Manual);
                match mode {
                    TodoDispatchMode::Manual => return None,
                    TodoDispatchMode::OpenForAi => {}
                    TodoDispatchMode::AssignedToAi => {
                        if let Some(caller) = agent_filter {
                            if !agent_matches_assignee(&t.assignee, caller) {
                                return None;
                            }
                        }
                    }
                }
                if let Some(tf) = tag_filter {
                    if !t.tags.iter().any(|tg| tg.trim().eq_ignore_ascii_case(tf)) {
                        return None;
                    }
                }
                let conflict_with_active_path = t.node_path.as_deref().is_some_and(|np| {
                    occupied_paths
                        .iter()
                        .any(|occ| paths_overlap(np, &occ.node_path))
                });
                if !include_occupied_conflicts && conflict_with_active_path {
                    return None;
                }
                let has_linked_plan = t.review_id.as_deref().is_some_and(|rid| {
                    p.reviews
                        .iter()
                        .any(|r| r.id == rid && r.lifecycle == ReviewLifecycle::Plan)
                });
                Some(ClaimableTodoBrief {
                    id: t.id.clone(),
                    title: t.title.clone(),
                    priority: t.priority.clone(),
                    status: t.status.clone(),
                    dispatch_mode: mode,
                    assignee: t.assignee.clone(),
                    node_path: t.node_path.clone(),
                    stage_id: t.stage_id.clone(),
                    tags: t.tags.clone(),
                    has_linked_plan,
                    context_preview: t.context.as_deref().map(truncate_context_preview),
                    conflict_with_active_path,
                    created_at: t.created_at.clone(),
                })
            })
            .collect();

        claimable.sort_by(|a, b| {
            let assigned_rank = |m: TodoDispatchMode| match m {
                TodoDispatchMode::AssignedToAi => 0u8,
                TodoDispatchMode::OpenForAi => 1u8,
                TodoDispatchMode::Manual => 2u8,
            };
            assigned_rank(a.dispatch_mode)
                .cmp(&assigned_rank(b.dispatch_mode))
                .then_with(|| a.conflict_with_active_path.cmp(&b.conflict_with_active_path))
                .then_with(|| priority_rank(&a.priority).cmp(&priority_rank(&b.priority)))
                .then_with(|| a.created_at.cmp(&b.created_at))
                .then_with(|| a.id.cmp(&b.id))
        });

        let total_claimable = claimable.len();
        Ok(ClaimableTodosResult {
            project_id: p.id.clone(),
            project_name: p.name.clone(),
            claimable,
            occupied_paths,
            total_claimable,
        })
    }

    /// Atomically claim a specific todo or auto-pick the highest-priority non-conflicting claimable todo.
    /// Uses OS-level cross-process exclusive file locking (`lock_and_reload`) as a CAS barrier,
    /// while performing Git branch detection and handoff assembly strictly outside the exclusive lock.
    pub fn claim_todo(
        &self,
        project_id: &str,
        input: ClaimTodoInput,
    ) -> Result<ClaimTodoOutcome, StoreError> {
        let agent_label = input.agent_label.trim().to_string();
        if agent_label.is_empty() {
            return Err(StoreError::RuleViolation(
                "agent_label cannot be empty".to_string(),
            ));
        }

        let explicit_branch = input
            .worktree_branch
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let fallback_head_branch = if explicit_branch.is_some() {
            None
        } else {
            let root_path = self.get_project(project_id)?.root_path;
            crate::git_ops::read_current_branch_name(Path::new(&root_path))
        };

        let (project_snapshot, claimed_todo, updated_occupied, took_over_from) = {
            let mut guard = self.lock_and_reload()?;
            let p = find_mut(&mut guard.projects, project_id)?;
            let occupied_paths = collect_occupied_paths(p, None);

            let target_idx = if let Some(raw_tid) = input
                .todo_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let idx = p
                    .todos
                    .iter()
                    .position(|t| t.id == raw_tid)
                    .ok_or_else(|| StoreError::ItemNotFound(raw_tid.to_string()))?;
                let todo = &p.todos[idx];
                if todo.status == TodoStatus::Done {
                    return Err(StoreError::ClaimRejected {
                        code: "TODO_NOT_CLAIMABLE",
                        message: format!("Todo '{}' is already done and cannot be claimed", todo.id),
                    });
                }
                if let Some(ref owner) = todo.claimed_by {
                    if !input.force {
                        return Err(StoreError::AlreadyClaimed {
                            todo_id: todo.id.clone(),
                            claimed_by: owner.clone(),
                            claimed_at: todo.claimed_at.clone(),
                        });
                    }
                }
                if todo.status != TodoStatus::Todo && !input.force {
                    return Err(StoreError::ClaimRejected {
                        code: "TODO_NOT_CLAIMABLE",
                        message: format!(
                            "Todo '{}' has status {:?} and cannot be claimed without force=true",
                            todo.id, todo.status
                        ),
                    });
                }
                if !input.force {
                    match todo.dispatch_mode.unwrap_or(TodoDispatchMode::Manual) {
                        TodoDispatchMode::Manual => {
                            return Err(StoreError::ClaimRejected {
                                code: "NOT_DISPATCHED_FOR_AI",
                                message: format!(
                                    "Todo '{}' is in manual dispatch mode; mark it open_for_ai or assigned_to_ai before claiming, or pass force=true",
                                    todo.id
                                ),
                            });
                        }
                        TodoDispatchMode::AssignedToAi => {
                            if !agent_matches_assignee(&todo.assignee, &agent_label) {
                                return Err(StoreError::ClaimRejected {
                                    code: "ASSIGNED_TO_OTHER_AGENT",
                                    message: format!(
                                        "Todo '{}' is assigned to '{}' (caller is '{}'); pass force=true to take over",
                                        todo.id, todo.assignee, agent_label
                                    ),
                                });
                            }
                        }
                        TodoDispatchMode::OpenForAi => {}
                    }
                }
                idx
            } else {
                let tag_filter = input.tag.as_deref().map(str::trim).filter(|s| !s.is_empty());
                let mut candidates: Vec<(usize, TodoDispatchMode, bool)> = p
                    .todos
                    .iter()
                    .enumerate()
                    .filter_map(|(idx, t)| {
                        if t.status != TodoStatus::Todo || t.claimed_by.is_some() {
                            return None;
                        }
                        let mode = t.dispatch_mode.unwrap_or(TodoDispatchMode::Manual);
                        match mode {
                            TodoDispatchMode::Manual => return None,
                            TodoDispatchMode::OpenForAi => {}
                            TodoDispatchMode::AssignedToAi => {
                                if !agent_matches_assignee(&t.assignee, &agent_label) {
                                    return None;
                                }
                            }
                        }
                        if let Some(tf) = tag_filter {
                            if !t.tags.iter().any(|tg| tg.trim().eq_ignore_ascii_case(tf)) {
                                return None;
                            }
                        }
                        let conflict = t.node_path.as_deref().is_some_and(|np| {
                            occupied_paths
                                .iter()
                                .any(|occ| paths_overlap(np, &occ.node_path))
                        });
                        if !input.allow_path_conflict && conflict {
                            return None;
                        }
                        Some((idx, mode, conflict))
                    })
                    .collect();

                candidates.sort_by(|&(ia, ma, ca), &(ib, mb, cb)| {
                    let ta = &p.todos[ia];
                    let tb = &p.todos[ib];
                    let assigned_rank = |m: TodoDispatchMode| match m {
                        TodoDispatchMode::AssignedToAi => 0u8,
                        TodoDispatchMode::OpenForAi => 1u8,
                        TodoDispatchMode::Manual => 2u8,
                    };
                    assigned_rank(ma)
                        .cmp(&assigned_rank(mb))
                        .then_with(|| ca.cmp(&cb))
                        .then_with(|| priority_rank(&ta.priority).cmp(&priority_rank(&tb.priority)))
                        .then_with(|| ta.created_at.cmp(&tb.created_at))
                        .then_with(|| ta.id.cmp(&tb.id))
                });

                candidates
                    .first()
                    .map(|&(idx, _, _)| idx)
                    .ok_or_else(|| StoreError::ClaimRejected {
                        code: "NO_CLAIMABLE_TODO",
                        message: "No claimable todo matches the requested agent/tag/path constraints"
                            .to_string(),
                    })?
            };

            let now = Utc::now().to_rfc3339();
            let todo = &mut p.todos[target_idx];
            let prev_owner = todo.claimed_by.clone();
            let is_force_takeover = input.force && prev_owner.is_some();
            let took_over_from = prev_owner
                .filter(|prev| !prev.trim().eq_ignore_ascii_case(&agent_label));
            if input.force && todo.dispatch_mode == Some(TodoDispatchMode::AssignedToAi) {
                todo.assignee = agent_label.clone();
            }
            let next_branch = if explicit_branch.is_some() {
                explicit_branch
            } else if is_force_takeover && todo.worktree_branch.is_some() {
                todo.worktree_branch.clone()
            } else {
                fallback_head_branch
            };
            todo.status = TodoStatus::InProgress;
            todo.claimed_by = Some(agent_label);
            todo.claimed_at = Some(now.clone());
            todo.worktree_branch = next_branch;
            todo.updated_at = now.clone();
            let claimed_todo = todo.clone();
            let target_pid = p.id.clone();
            p.updated_at = now;
            let updated_occupied = collect_occupied_paths(p, None);
            let project_snapshot = p.clone();
            self.persist_for_project_by_id(&mut guard, &target_pid)?;
            (project_snapshot, claimed_todo, updated_occupied, took_over_from)
        };

        let handoff = build_todo_handoff_from_project(project_snapshot, &claimed_todo.id)?;
        Ok(ClaimTodoOutcome {
            claimed: true,
            todo: claimed_todo,
            handoff,
            occupied_paths: updated_occupied,
            took_over_from,
        })
    }

    /// Release a claimed todo back to `TodoStatus::Todo`, optionally updating its handoff `context`.
    pub fn release_todo(
        &self,
        project_id: &str,
        input: ReleaseTodoInput,
    ) -> Result<TodoItem, StoreError> {
        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let target_pid = p.id.clone();
        let todo = p
            .todos
            .iter_mut()
            .find(|t| t.id == input.todo_id)
            .ok_or_else(|| StoreError::ItemNotFound(input.todo_id.clone()))?;

        if todo.status == TodoStatus::Done {
            return Err(StoreError::ClaimRejected {
                code: "TODO_NOT_CLAIMABLE",
                message: format!("Todo '{}' is already done and cannot be released", todo.id),
            });
        }

        if todo.claimed_by.is_none() {
            return Err(StoreError::ClaimRejected {
                code: "NOT_CLAIMED",
                message: format!("Todo '{}' is not currently claimed", todo.id),
            });
        }

        if !input.force {
            if let Some(ref owner) = todo.claimed_by {
                let caller = input.agent_label.as_deref().map(str::trim).unwrap_or("");
                if caller.is_empty() || !owner.trim().eq_ignore_ascii_case(caller) {
                    return Err(StoreError::ClaimRejected {
                        code: "NOT_CLAIM_OWNER",
                        message: format!(
                            "Todo '{}' is claimed by '{}'; caller '{}' cannot release it without force=true",
                            todo.id,
                            owner,
                            if caller.is_empty() {
                                "<unspecified>"
                            } else {
                                caller
                            }
                        ),
                    });
                }
            }
        }

        todo.claimed_by = None;
        todo.claimed_at = None;
        todo.worktree_branch = None;
        todo.status = TodoStatus::Todo;
        if let Some(ctx) = input
            .context
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            todo.context = Some(ctx.to_string());
        }
        let now = Utc::now().to_rfc3339();
        todo.updated_at = now.clone();
        let cloned = todo.clone();
        p.updated_at = now;
        self.persist_for_project_by_id(&mut guard, &target_pid)?;
        Ok(cloned)
    }

    /// Build a low-token live handoff package for a single todo, automatically attaching
    /// mechanical context (stage, node alias/note, links, locked guardrails, recent reviews, Git brief).
    pub fn get_todo_handoff(
        &self,
        project_id: &str,
        todo_id: &str,
    ) -> Result<TodoHandoffPackage, StoreError> {
        let p = self.get_project(project_id)?;
        build_todo_handoff_from_project(p, todo_id)
    }

    pub fn delete_todo(&self, project_id: &str, todo_id: &str) -> Result<(), StoreError> {
        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let before = p.todos.len();
        p.todos.retain(|t| t.id != todo_id);
        if p.todos.len() == before {
            return Err(StoreError::ItemNotFound(todo_id.to_string()));
        }
        p.updated_at = Utc::now().to_rfc3339();
        let persisted_project_id = p.id.clone();
        self.persist_for_project_by_id(&mut guard, &persisted_project_id)?;
        Ok(())
    }
}

fn build_todo_handoff_from_project(
    p: Project,
    todo_id: &str,
) -> Result<TodoHandoffPackage, StoreError> {
    let todo = p
        .todos
        .iter()
        .find(|t| t.id == todo_id)
        .cloned()
        .ok_or_else(|| StoreError::ItemNotFound(todo_id.to_string()))?;

    let stage = todo.stage_id.as_deref().and_then(|sid| {
        p.stages.iter().find(|s| s.id == sid).map(|s| TodoStageBrief {
            id: s.id.clone(),
            name: s.name.clone(),
            status: s.status.clone(),
            progress: s.progress,
        })
    });

    let (node_alias, node_note, related_links) = match todo.node_path.as_deref() {
        Some(np) if !np.is_empty() => {
            let alias = p.node_aliases.get(np).cloned();
            let note = p.node_notes.get(np).cloned();
            let links = p
                .node_links
                .iter()
                .filter(|l| l.from_path == np || l.to_path == np)
                .cloned()
                .collect();
            (alias, note, links)
        }
        _ => (None, None, Vec::new()),
    };

    let linked_review: Option<ReviewRecord> = todo
        .review_id
        .as_deref()
        .and_then(|rid| p.reviews.iter().find(|r| r.id == rid).cloned());

    let recent_reviews: Vec<TodoReviewBrief> = p
        .reviews
        .iter()
        .filter(|r| {
            if todo.review_id.as_deref() == Some(r.id.as_str()) {
                return false;
            }
            let path_match = todo
                .node_path
                .as_deref()
                .is_some_and(|np| r.node_path.as_deref() == Some(np));
            let stage_match = todo
                .stage_id
                .as_deref()
                .is_some_and(|sid| r.stage_id.as_deref() == Some(sid));
            path_match || stage_match
        })
        .take(3)
        .map(|r| TodoReviewBrief {
            id: r.id.clone(),
            title: r.title.clone(),
            decision: r.decision.clone(),
            lifecycle: r.lifecycle,
            created_at: r.created_at.clone(),
        })
        .collect();

    let git = {
        let snap = crate::git_ops::inspect_git_workspace(&p);
        if snap.is_git_repo {
            let mut dirty_files: Vec<String> = snap.files.iter().map(|f| f.path.clone()).collect();
            dirty_files.sort();
            dirty_files.truncate(20);
            Some(TodoGitBrief {
                branch: snap.branch,
                head_short: snap.head_short,
                dirty_files,
            })
        } else {
            None
        }
    };

    let gr_eval = evaluate_project_guardrails(&p, todo.node_path.as_deref(), None);
    let guardrails_card = (!gr_eval.card_markdown.is_empty()).then_some(gr_eval.card_markdown);
    let guardrails_total = gr_eval.total_count;
    let guardrails_stale = gr_eval.stale_count;

    let open_review_pins_count = todo.review_pins.iter().filter(|pin| !pin.resolved).count();

    // Match CausalVeins L2 cards covering this todo's `node_path`, `related_docs`, and unresolved `review_pins` (zero-scan, pure in-memory)
    let open_pin_paths: Vec<String> = todo
        .review_pins
        .iter()
        .filter(|pin| !pin.resolved)
        .filter_map(|pin| {
            validate_and_normalize_pin_target(&pin.target)
                .ok()
                .map(|(_, rel_path)| rel_path)
        })
        .collect();
    let mut vein_query_paths: Vec<&str> = Vec::new();
    if let Some(np) = todo.node_path.as_deref().filter(|s| !s.trim().is_empty()) {
        vein_query_paths.push(np);
    }
    for doc in &todo.related_docs {
        if !doc.trim().is_empty() {
            vein_query_paths.push(doc.as_str());
        }
    }
    for pin_path in &open_pin_paths {
        if !pin_path.is_empty() {
            vein_query_paths.push(pin_path.as_str());
        }
    }
    let vein_match = match_veins_for_paths(&p, &vein_query_paths);
    let matched_vein_ids: Vec<String> = vein_match
        .matches
        .iter()
        .map(|m| m.vein_id.clone())
        .collect();
    let veins_card = (!vein_match.card_markdown.is_empty()).then_some(vein_match.card_markdown);

    let mut prompt_lines = vec![format!(
        "请续接橙脉项目「{}」中的待办 [{}]：{}",
        p.name, todo.id, todo.title
    )];
    prompt_lines.push(format!(
        "开工前请先调用 MCP 工具 `todo(action=\"get\", project=\"{}\", todo_id=\"{}\")` 读取完整低 Token 交接包（无需拉取整库）。",
        p.id, todo.id
    ));
    if let Some(np) = todo.node_path.as_deref().filter(|s| !s.is_empty()) {
        let alias_suffix = node_alias
            .as_deref()
            .map(|a| format!("（{}）", a))
            .unwrap_or_default();
        prompt_lines.push(format!("核心锚点：{np}{alias_suffix}"));
    }
    if let Some(ctx) = todo.context.as_deref().filter(|s| !s.is_empty()) {
        const MAX_RESUME_CTX_CHARS: usize = 280;
        let char_count = ctx.chars().count();
        if char_count <= MAX_RESUME_CTX_CHARS {
            prompt_lines.push(format!("交接电报：\n{ctx}"));
        } else {
            let excerpt: String = ctx.chars().take(MAX_RESUME_CTX_CHARS).collect();
            prompt_lines.push(format!(
                "交接电报（节选，完整内容见 todo.context）：\n{excerpt}…"
            ));
        }
    }
    if let Some(ref lr) = linked_review {
        let kind_label = if lr.lifecycle == ReviewLifecycle::Plan {
            "活方案"
        } else {
            "正式评审"
        };
        prompt_lines.push(format!(
            "绑定{}：[{}] {}（完整方案正文已随 todo(action=\"get\") 自动内联）",
            kind_label, lr.id, lr.title
        ));
    }
    if guardrails_card.is_some() {
        prompt_lines.push(format!(
            "架构护栏：已随包附带 {} 条适用护栏（全仓共 {} 条），动手前请先核对 guardrails_card。",
            gr_eval.matched_count, guardrails_total
        ));
    }
    if open_review_pins_count > 0 {
        let mut pin_lines = vec![format!(
            "待处理审查钉（共 {} 条，请逐项核查修复并在完成后通过 `resolve_pin_ids` 标记已解决）：",
            open_review_pins_count
        )];
        for pin in todo.review_pins.iter().filter(|pin| !pin.resolved).take(5) {
            pin_lines.push(format!("- [{}] {}: {}", pin.id, pin.target, pin.comment));
        }
        if open_review_pins_count > 5 {
            pin_lines.push(format!(
                "… 其余 {} 条待处理审查钉见 todo.review_pins",
                open_review_pins_count - 5
            ));
        }
        prompt_lines.push(pin_lines.join("\n"));
    }

    Ok(TodoHandoffPackage {
        project_id: p.id,
        project_name: p.name,
        root_path: p.root_path,
        todo,
        stage,
        node_alias,
        node_note,
        related_links,
        linked_review,
        recent_reviews,
        git,
        guardrails_card,
        guardrails_total,
        guardrails_stale,
        veins_card,
        matched_vein_ids,
        open_review_pins_count,
        resume_prompt: prompt_lines.join("\n"),
    })
}

fn collect_occupied_paths(p: &Project, exclude_todo_id: Option<&str>) -> Vec<OccupiedNodePath> {
    let mut occupied: Vec<OccupiedNodePath> = p
        .todos
        .iter()
        .filter(|t| t.status == TodoStatus::InProgress && exclude_todo_id != Some(t.id.as_str()))
        .filter_map(|t| {
            let norm = t
                .node_path
                .as_deref()
                .map(normalize_overlap_path)
                .filter(|s| !s.is_empty())?;
            Some(OccupiedNodePath {
                node_path: norm,
                todo_id: t.id.clone(),
                claimed_by: t.claimed_by.clone(),
                worktree_branch: t.worktree_branch.clone(),
            })
        })
        .collect();
    occupied.sort_by(|a, b| {
        a.node_path
            .cmp(&b.node_path)
            .then_with(|| a.todo_id.cmp(&b.todo_id))
    });
    occupied
}

fn priority_rank(p: &TodoPriority) -> u8 {
    match p {
        TodoPriority::Urgent => 0,
        TodoPriority::High => 1,
        TodoPriority::Medium => 2,
        TodoPriority::Low => 3,
    }
}

fn truncate_context_preview(raw: &str) -> String {
    const MAX_CHARS: usize = 140;
    let trimmed = raw.trim();
    if trimmed.chars().count() <= MAX_CHARS {
        trimmed.to_string()
    } else {
        let head: String = trimmed.chars().take(MAX_CHARS).collect();
        format!("{}…", head)
    }
}

/// Pure read-only, zero-error L0/L1 closure check invoked when a todo transitions to `done`.
/// Detects unpromoted living plans and scoped Git L1 triggers (guardrail anchor touched,
/// added/deleted/renamed structural files, or >2 changed files) while preventing dirty-workspace
/// cross-contamination from unrelated directories. Reuses `crate::git_ops::inspect_git_workspace`.
pub fn evaluate_todo_done_action_required(project: &Project, todo: &TodoItem) -> Option<String> {
    let mut clauses: Vec<String> = Vec::new();

    // 1. Unpromoted living plan (works even when root_path is missing or non-Git)
    if let Some(rid) = todo
        .review_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if project
            .reviews
            .iter()
            .any(|r| r.id == rid && r.lifecycle == ReviewLifecycle::Plan)
        {
            clauses.push(format!(
                "promote living plan '{}' via review(action=\"update\", review_id=\"{}\", lifecycle=\"final\")",
                rid, rid
            ));
        }
    }

    // 2. Scoped Git dirty workspace check (reuses crate::git_ops::inspect_git_workspace)
    // Exclude AmberVein's own `.ambervein/` Git-native store metadata so persisting `status="done"`
    // never contaminates L0/L1 triggers or `other_dirty_count`.
    let snap = crate::git_ops::inspect_git_workspace(project);
    let user_files: Vec<&crate::git_ops::GitFileStatus> = snap
        .files
        .iter()
        .filter(|f| !paths_overlap(&f.path, crate::git_store::GIT_STORE_DIR))
        .collect();
    if snap.is_git_repo && !user_files.is_empty() {
        let mut anchors: Vec<&str> = Vec::new();
        if let Some(np) = todo
            .node_path
            .as_deref()
            .filter(|s| !normalize_overlap_path(s).is_empty())
        {
            anchors.push(np);
        }
        for doc in &todo.related_docs {
            if !normalize_overlap_path(doc).is_empty() {
                anchors.push(doc.as_str());
            }
        }

        let has_scope = !anchors.is_empty();
        let mut scoped_files: Vec<&crate::git_ops::GitFileStatus> = Vec::new();
        let mut other_dirty_count = 0usize;

        if has_scope {
            for f in user_files {
                if anchors.iter().any(|a| paths_overlap(&f.path, a)) {
                    scoped_files.push(f);
                } else {
                    other_dirty_count += 1;
                }
            }
        } else {
            scoped_files = user_files;
        }

        if !scoped_files.is_empty() {
            let guardrail_touched = scoped_files.iter().any(|f| {
                project
                    .arch_guardrails
                    .iter()
                    .any(|g| paths_overlap(&f.path, &g.path))
            });
            let structural_count = scoped_files
                .iter()
                .filter(|f| {
                    matches!(
                        f.kind,
                        crate::git_ops::GitFileKind::Added
                            | crate::git_ops::GitFileKind::Untracked
                            | crate::git_ops::GitFileKind::Deleted
                            | crate::git_ops::GitFileKind::Renamed
                    )
                })
                .count();
            let many_files = scoped_files.len() > 2;

            let mut git_clauses: Vec<String> = Vec::new();
            if guardrail_touched {
                git_clauses.push(
                    "guardrail anchor touched -> run guardrail(action=\"audit\") + write L1 review"
                        .to_string(),
                );
            }
            if structural_count > 0 {
                git_clauses.push(format!(
                    "{} added/deleted/renamed file(s) in scope -> sync canvas & write L1 review",
                    structural_count
                ));
            } else if !guardrail_touched && many_files {
                git_clauses.push(format!(
                    "{} files changed in scope (>2) -> write L1 review",
                    scoped_files.len()
                ));
            }

            if !git_clauses.is_empty() {
                let mut joined_git = git_clauses.join("; ");
                if other_dirty_count > 0 || !has_scope {
                    joined_git.push_str(" (judge L0/L1 strictly by files you changed)");
                }
                clauses.push(joined_git);
            }
        }
    }

    if clauses.is_empty() {
        None
    } else {
        Some(clauses.join("; "))
    }
}

#[cfg(test)]
mod done_action_tests {
    use super::*;
    use crate::git_ops::test_run_git_helper;
    use crate::models::{ArchGuardrail, GuardrailOrigin, IdeSyncConfig, ReviewDecision};
    use std::collections::HashMap;
    use std::fs;

    fn mk_project(root: &Path) -> Project {
        Project {
            id: "proj-test".to_string(),
            name: "DoneActionTest".to_string(),
            root_path: root.to_string_lossy().to_string(),
            template_id: "software_dev".to_string(),
            description: String::new(),
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
            ignore_patterns: vec![],
            stages: vec![],
            reviews: vec![],
            todos: vec![],
            version_finals: HashMap::new(),
            node_stage_links: HashMap::new(),
            node_notes: HashMap::new(),
            custom_fields: HashMap::new(),
            node_parent_overrides: HashMap::new(),
            node_orders: HashMap::new(),
            node_aliases: HashMap::new(),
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
            ide_sync: IdeSyncConfig::default(),
            alias_language: None,
            git_sync_enabled: false,
        }
    }

    fn mk_todo(node_path: Option<&str>, review_id: Option<&str>, related_docs: Vec<&str>) -> TodoItem {
        TodoItem {
            id: "todo-1".to_string(),
            title: "Test Todo".to_string(),
            node_path: node_path.map(String::from),
            stage_id: None,
            status: TodoStatus::Done,
            priority: TodoPriority::Medium,
            assignee: "AI".to_string(),
            start_date: None,
            due_date: None,
            tags: vec![],
            context: None,
            review_id: review_id.map(String::from),
            commit_hash: None,
            dispatch_mode: None,
            claimed_by: None,
            claimed_at: None,
            worktree_branch: None,
            related_docs: related_docs.into_iter().map(String::from).collect(),
            verification_matrix: vec![],
            review_pins: vec![],
            evidences: vec![],
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        }
    }

    fn init_git_repo(dir: &Path) {
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::create_dir_all(dir.join("other")).unwrap();
        fs::write(dir.join("src/a.rs"), "pub fn a() {}\n").unwrap();
        fs::write(dir.join("src/b.rs"), "pub fn b() {}\n").unwrap();
        fs::write(dir.join("src/c.rs"), "pub fn c() {}\n").unwrap();
        fs::write(dir.join("other/x.rs"), "pub fn x() {}\n").unwrap();
        test_run_git_helper(dir, &["init", "-b", "main"]);
        test_run_git_helper(dir, &["add", "."]);
        test_run_git_helper(dir, &["commit", "-m", "init"]);
    }

    #[test]
    fn clean_l0_and_non_git_unpromoted_plan_behavior() {
        let missing = std::env::temp_dir().join(format!("ambervein_missing_done_{}", Uuid::new_v4()));
        let mut proj = mk_project(&missing);
        let todo_plain = mk_todo(Some("src/a.rs"), None, vec![]);
        assert_eq!(evaluate_todo_done_action_required(&proj, &todo_plain), None);

        // Unpromoted living plan still triggers even when root_path does not exist / non-Git
        proj.reviews.push(ReviewRecord {
            id: "rev-plan1".to_string(),
            title: "Plan".to_string(),
            stage_id: None,
            node_path: Some("src/a.rs".to_string()),
            participants: vec![],
            conclusion: "plan body".to_string(),
            decision: ReviewDecision::Approved,
            lifecycle: ReviewLifecycle::Plan,
            category: None,
            tags: vec![],
            commit_hash: None,
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: None,
        });
        let todo_with_plan = mk_todo(Some("src/a.rs"), Some("rev-plan1"), vec![]);
        let msg = evaluate_todo_done_action_required(&proj, &todo_with_plan)
            .expect("unpromoted plan must trigger");
        assert!(msg.contains("promote living plan 'rev-plan1'"));
        assert!(!msg.contains('\n'));

        // Once promoted to Final, returns None
        proj.reviews[0].lifecycle = ReviewLifecycle::Final;
        assert_eq!(evaluate_todo_done_action_required(&proj, &todo_with_plan), None);
    }

    #[test]
    fn git_workspace_isolation_and_scoped_l1_triggers() {
        let tmp = std::env::temp_dir().join(format!("ambervein_done_git_{}", Uuid::new_v4()));
        init_git_repo(&tmp);

        let mut proj = mk_project(&tmp);
        proj.arch_guardrails.push(ArchGuardrail {
            id: "gr-a".to_string(),
            title: "Core A".to_string(),
            why_it_matters: "Critical".to_string(),
            path: "src/a.rs".to_string(),
            symbols: vec!["a".to_string()],
            scope: None,
            when_to_use: "always".to_string(),
            anti_pattern: "no bypass".to_string(),
            forbidden_patterns: vec![],
            origin: GuardrailOrigin::HumanLocked,
            supersedes: vec![],
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        });

        let scoped_src = mk_todo(Some("src"), None, vec![]);
        let scoped_b = mk_todo(Some("src/b.rs"), None, vec![]);
        let unscoped = mk_todo(None, None, vec![]);

        // 1. Clean repo -> None
        assert_eq!(evaluate_todo_done_action_required(&proj, &scoped_src), None);

        // 2. Dirty other/ dir (structural new file + modified file) while src/b.rs only has 1 small edit -> ZERO cross-contamination!
        fs::write(tmp.join("other/x.rs"), "pub fn x() { let _ = 1; }\n").unwrap();
        fs::write(tmp.join("other/new_other.rs"), "pub fn y() {}\n").unwrap();
        fs::write(tmp.join("src/b.rs"), "pub fn b() { let _ = 1; }\n").unwrap();
        assert_eq!(
            evaluate_todo_done_action_required(&proj, &scoped_b),
            None,
            "unrelated dirty files in other/ must NOT contaminate scoped L0 todo"
        );
        assert_eq!(
            evaluate_todo_done_action_required(&proj, &scoped_src),
            None,
            "1 modified non-guardrail file in src/ is L0 even when other/ is dirty"
        );

        // Unscoped todo sees the structural new file in other/ and includes the caveat
        let unscoped_msg = evaluate_todo_done_action_required(&proj, &unscoped)
            .expect("unscoped todo should report structural change");
        assert!(unscoped_msg.contains("1 added/deleted/renamed file(s) in scope"));
        assert!(unscoped_msg.contains("(judge L0/L1 strictly by files you changed)"));

        // 3. Scoped >2 modified files in src/ (b.rs + c.rs + clean a.rs? wait a.rs is guardrail, test with d.rs tracked first)
        // Add structural untracked file inside src/ -> triggers structural + caveat because other/ is dirty
        fs::write(tmp.join("src/added.rs"), "pub fn added() {}\n").unwrap();
        let struct_msg = evaluate_todo_done_action_required(&proj, &scoped_src)
            .expect("structural file in scope must trigger");
        assert!(struct_msg.contains("1 added/deleted/renamed file(s) in scope -> sync canvas & write L1 review"));
        assert!(struct_msg.contains("(judge L0/L1 strictly by files you changed)"));
        assert!(!struct_msg.contains('\n'));
        fs::remove_file(tmp.join("src/added.rs")).unwrap();

        // 4. Scoped guardrail anchor touched (`src/a.rs`) -> triggers guardrail clause
        fs::write(tmp.join("src/a.rs"), "pub fn a() { let _ = 42; }\n").unwrap();
        let gr_msg = evaluate_todo_done_action_required(&proj, &scoped_src)
            .expect("guardrail anchor touch must trigger");
        assert!(gr_msg.contains("guardrail anchor touched -> run guardrail(action=\"audit\") + write L1 review"));
        assert!(gr_msg.contains("(judge L0/L1 strictly by files you changed)"));

        // 5. Scoped >2 modified non-guardrail files (clean other/ & remove guardrail so caveat is absent!)
        fs::remove_file(tmp.join("other/new_other.rs")).unwrap();
        test_run_git_helper(&tmp, &["checkout", "--", "other/x.rs"]);
        proj.arch_guardrails.clear();
        fs::write(tmp.join("src/c.rs"), "pub fn c() { let _ = 3; }\n").unwrap();
        // Now src/a.rs, src/b.rs, src/c.rs are all Modified (3 files > 2, 0 structural, 0 guardrails, 0 other dirty)
        let many_msg = evaluate_todo_done_action_required(&proj, &scoped_src)
            .expect(">2 modified files in scope must trigger");
        assert_eq!(many_msg, "3 files changed in scope (>2) -> write L1 review");
        assert!(!many_msg.contains("judge L0/L1"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn ambervein_meta_ignored_related_docs_delete_rename_and_windows_case_overlap() {
        let tmp = std::env::temp_dir().join(format!("ambervein_done_edge_{}", Uuid::new_v4()));
        init_git_repo(&tmp);

        // Seed tracked `.ambervein/project.json` + `docs/spec.md`
        fs::create_dir_all(tmp.join(".ambervein")).unwrap();
        fs::create_dir_all(tmp.join("docs")).unwrap();
        fs::write(tmp.join(".ambervein/project.json"), "{\"v\":1}\n").unwrap();
        fs::write(tmp.join("docs/spec.md"), "# Spec\n").unwrap();
        test_run_git_helper(&tmp, &["add", "."]);
        test_run_git_helper(&tmp, &["commit", "-m", "add ambervein meta and docs"]);

        let mut proj = mk_project(&tmp);
        proj.arch_guardrails.push(ArchGuardrail {
            id: "gr-a".to_string(),
            title: "Core A".to_string(),
            why_it_matters: "Critical".to_string(),
            path: "src/a.rs".to_string(),
            symbols: vec!["a".to_string()],
            scope: None,
            when_to_use: "always".to_string(),
            anti_pattern: "no bypass".to_string(),
            forbidden_patterns: vec![],
            origin: GuardrailOrigin::HumanLocked,
            supersedes: vec![],
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        });

        // 1. Dirty `.ambervein/project.json` (modified) + `.ambervein/todos.json` (untracked)
        //    plus 1 small code edit on `src/b.rs` -> BOTH unscoped and scoped L0 todos return None!
        fs::write(tmp.join(".ambervein/project.json"), "{\"v\":2}\n").unwrap();
        fs::write(tmp.join(".ambervein/todos.json"), "[]\n").unwrap();
        fs::write(tmp.join("src/b.rs"), "pub fn b() { let _ = 1; }\n").unwrap();

        let unscoped = mk_todo(None, None, vec![]);
        let scoped_b = mk_todo(Some("src/b.rs"), None, vec![]);
        assert_eq!(
            evaluate_todo_done_action_required(&proj, &unscoped),
            None,
            ".ambervein/ modified+untracked metadata must not trigger L1 on unscoped L0 todo"
        );
        assert_eq!(
            evaluate_todo_done_action_required(&proj, &scoped_b),
            None,
            ".ambervein/ metadata must not contaminate scoped L0 todo"
        );

        // And when a scoped L1 trigger DOES fire (`src/a.rs` guardrail touched) while ONLY `.ambervein/`
        // is dirty outside scope, `other_dirty_count` must stay 0 (no false caveat)!
        test_run_git_helper(&tmp, &["checkout", "--", "src/b.rs"]);
        fs::write(tmp.join("src/a.rs"), "pub fn a() { let _ = 9; }\n").unwrap();
        let scoped_a = mk_todo(Some("src/a.rs"), None, vec![]);
        let a_msg = evaluate_todo_done_action_required(&proj, &scoped_a)
            .expect("guardrail touch must trigger");
        assert_eq!(
            a_msg,
            "guardrail anchor touched -> run guardrail(action=\"audit\") + write L1 review"
        );
        assert!(
            !a_msg.contains("judge L0/L1"),
            "dirty .ambervein/ must NOT produce a false other_dirty_count caveat"
        );

        // Windows case-insensitive `paths_overlap` & guardrail detection with differing ASCII case
        #[cfg(windows)]
        {
            assert!(paths_overlap("SRC/A.RS", "src/a.rs"));
            assert!(paths_overlap("Src", "src/a.rs"));
            assert!(paths_overlap("src/a.rs", "SRC"));
            let mut mixed_case_proj = proj.clone();
            mixed_case_proj.arch_guardrails[0].path = "SRC/A.RS".to_string();
            let upper_todo = mk_todo(Some("SRC/a.rs"), None, vec![]);
            let case_msg = evaluate_todo_done_action_required(&mixed_case_proj, &upper_todo)
                .expect("Windows case-differing node_path and guardrail path must match");
            assert!(case_msg.contains("guardrail anchor touched"));
        }

        test_run_git_helper(&tmp, &["checkout", "--", "src/a.rs", "src/b.rs"]);

        // 2. `related_docs` included in scope matching (new file added under `docs/` matched via `related_docs`)
        fs::write(tmp.join("docs/new_design.md"), "# New Design\n").unwrap();
        let todo_with_docs = mk_todo(Some("src/b.rs"), None, vec!["docs"]);
        let doc_msg = evaluate_todo_done_action_required(&proj, &todo_with_docs)
            .expect("related_docs scope must detect structural change under docs/");
        assert_eq!(
            doc_msg,
            "1 added/deleted/renamed file(s) in scope -> sync canvas & write L1 review"
        );
        fs::remove_file(tmp.join("docs/new_design.md")).unwrap();

        // 3. `GitFileKind::Deleted` structural detection in scope
        fs::remove_file(tmp.join("src/c.rs")).unwrap();
        let scoped_src = mk_todo(Some("src"), None, vec![]);
        let del_msg = evaluate_todo_done_action_required(&proj, &scoped_src)
            .expect("deleted tracked file in scope must trigger structural L1");
        assert_eq!(
            del_msg,
            "1 added/deleted/renamed file(s) in scope -> sync canvas & write L1 review"
        );
        test_run_git_helper(&tmp, &["checkout", "--", "src/c.rs"]);

        // 4. `GitFileKind::Renamed` structural detection in scope (`git mv`)
        test_run_git_helper(&tmp, &["mv", "src/c.rs", "src/c_renamed.rs"]);
        let ren_msg = evaluate_todo_done_action_required(&proj, &scoped_src)
            .expect("renamed tracked file in scope must trigger structural L1");
        assert_eq!(
            ren_msg,
            "1 added/deleted/renamed file(s) in scope -> sync canvas & write L1 review"
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn pin_target_validation_and_evidence_kind_inference() {
        use crate::models::{TodoEvidenceKind, VerificationStatus};

        // Valid pin targets
        assert_eq!(
            validate_and_normalize_pin_target("src\\app.rs:L10-L25").unwrap(),
            ("src/app.rs:L10-L25".to_string(), "src/app.rs".to_string())
        );
        assert_eq!(
            validate_and_normalize_pin_target("src/app.rs:L10-25").unwrap(),
            ("src/app.rs:L10-25".to_string(), "src/app.rs".to_string())
        );
        assert_eq!(
            validate_and_normalize_pin_target("./src/app.rs:L42").unwrap(),
            ("src/app.rs:L42".to_string(), "src/app.rs".to_string())
        );
        assert_eq!(
            validate_and_normalize_pin_target("src/app.rs#handle_req").unwrap(),
            ("src/app.rs#handle_req".to_string(), "src/app.rs".to_string())
        );
        assert_eq!(
            validate_and_normalize_pin_target("src/app.rs#MyStruct::run").unwrap(),
            (
                "src/app.rs#MyStruct::run".to_string(),
                "src/app.rs".to_string()
            )
        );
        assert_eq!(
            validate_and_normalize_pin_target("crates/core/src/lib.rs").unwrap(),
            (
                "crates/core/src/lib.rs".to_string(),
                "crates/core/src/lib.rs".to_string()
            )
        );

        // Invalid pin targets
        for bad in [
            "",
            "   ",
            "../secret.rs:L1",
            "a/../../b.rs#sym",
            "http://evil.com/a.rs",
            "https://evil.com/a.rs:L1",
            "file:///etc/passwd",
            "C:\\Windows\\foo.rs",
            "C:/Windows/foo.rs:L10",
            "/etc/passwd:L1",
            "src/a.rs:L0",
            "src/a.rs:L20-L10",
            "foo/bar:baz",
            "src/app.rs:L",
            "src/app.rs:Labc",
            "src/app.rs:L-",
            "src/app.rs:10",
            "src/app.rs:L10:L20",
            "src/app.rs#",
            "src/app.rs#foo bar",
            "src/app.rs#foo/bar",
            "src/app.rs#../foo",
            "src/app.rs#..",
            "src/app.rs#foo..bar",
            "src/app.rs#a#b",
            "src/app.rs:L10#sym",
            ":L10",
            "#sym",
        ] {
            assert!(
                validate_and_normalize_pin_target(bad).is_err(),
                "expected '{}' to be rejected",
                bad
            );
        }

        // Evidence path colon/ADS rejection
        let ads_ev = vec![TodoEvidenceItem {
            id: String::new(),
            path: "artifacts/shot.png:ads".to_string(),
            kind: TodoEvidenceKind::Image,
            label: None,
            created_at: String::new(),
        }];
        assert!(clean_evidences(ads_ev, &[], "2026-01-01T00:00:00Z").is_err());

        // Evidence kind inference
        assert_eq!(TodoEvidenceKind::infer_from_path("a/b.PNG"), TodoEvidenceKind::Image);
        assert_eq!(TodoEvidenceKind::infer_from_path("clip.webm"), TodoEvidenceKind::Video);
        assert_eq!(TodoEvidenceKind::infer_from_path("voice.opus"), TodoEvidenceKind::Audio);
        assert_eq!(TodoEvidenceKind::infer_from_path("build.log"), TodoEvidenceKind::Log);
        assert_eq!(TodoEvidenceKind::infer_from_path("test.junit"), TodoEvidenceKind::Report);
        assert_eq!(TodoEvidenceKind::infer_from_path("blob.bin"), TodoEvidenceKind::Other);

        // Enum parse_opt helpers
        assert_eq!(VerificationStatus::parse_opt("PASS"), Some(VerificationStatus::Pass));
        assert_eq!(VerificationStatus::parse_opt("skipped"), Some(VerificationStatus::Skipped));
        assert_eq!(VerificationStatus::parse_opt("unknown"), None);
        assert_eq!(TodoEvidenceKind::parse_opt("Report"), Some(TodoEvidenceKind::Report));
        assert_eq!(TodoEvidenceKind::parse_opt("nope"), None);
    }

    #[test]
    fn extended_todo_caps_dedup_and_resolved_at_lifecycle() {
        let tmp = std::env::temp_dir().join(format!("ambervein_todo_ext_{}", Uuid::new_v4()));
        let repo = tmp.join("repo");
        fs::create_dir_all(&repo).unwrap();
        let store = ProjectStore::open(tmp.join("store.json")).unwrap();
        let proj = store
            .create_project(
                "ExtTodo".to_string(),
                repo.to_string_lossy().to_string(),
                "software_dev".to_string(),
                String::new(),
            )
            .unwrap();

        // Cap enforcement on verification_matrix
        let too_many_vm: Vec<TodoVerificationItem> = (0..=MAX_TODO_VERIFICATION_ITEMS)
            .map(|i| TodoVerificationItem {
                id: String::new(),
                scenario: format!("S{}", i),
                expected: "OK".to_string(),
                command: None,
                status: crate::models::VerificationStatus::Pending,
                note: None,
            })
            .collect();
        assert!(store
            .add_todo_extended(
                &proj.id,
                "OverCap".to_string(),
                None,
                None,
                TodoPriority::Medium,
                "AI".to_string(),
                None,
                None,
                vec![],
                None,
                None,
                None,
                None,
                vec![],
                TodoReviewExtensions {
                    verification_matrix: Some(too_many_vm),
                    ..Default::default()
                },
            )
            .is_err());

        // Evidence dedup + auto-infer kind + resolved_at management
        let item = store
            .add_todo_extended(
                &proj.id,
                "Workbench".to_string(),
                Some("src/main.rs".to_string()),
                None,
                TodoPriority::High,
                "AI".to_string(),
                None,
                None,
                vec![],
                None,
                None,
                None,
                None,
                vec![],
                TodoReviewExtensions {
                    review_pins: Some(vec![TodoReviewPin {
                        id: "pin-fixed".to_string(),
                        target: "src/main.rs:L5".to_string(),
                        comment: "Already done".to_string(),
                        vein_id: None,
                        guardrail_id: None,
                        resolved: true,
                        created_at: String::new(),
                        resolved_at: None,
                    }]),
                    evidences: Some(vec![
                        TodoEvidenceItem {
                            id: String::new(),
                            path: "out\\pic.png".to_string(),
                            kind: TodoEvidenceKind::Other,
                            label: Some("First".to_string()),
                            created_at: String::new(),
                        },
                        TodoEvidenceItem {
                            id: String::new(),
                            path: "out/pic.png".to_string(),
                            kind: TodoEvidenceKind::Other,
                            label: Some("Duplicate".to_string()),
                            created_at: String::new(),
                        },
                    ]),
                    ..Default::default()
                },
            )
            .unwrap();

        assert_eq!(item.evidences.len(), 1);
        assert_eq!(item.evidences[0].path, "out/pic.png");
        assert_eq!(item.evidences[0].kind, TodoEvidenceKind::Image);
        assert!(item.review_pins[0].resolved_at.is_some());
        let orig_resolved_at = item.review_pins[0].resolved_at.clone();

        // Re-saving resolved pin preserves resolved_at; un-resolving clears resolved_at
        let kept = store
            .update_todo_extended(
                &proj.id,
                &item.id,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                TodoReviewExtensions {
                    review_pins: Some(vec![TodoReviewPin {
                        id: "pin-fixed".to_string(),
                        target: "src/main.rs:L5".to_string(),
                        comment: "Still resolved".to_string(),
                        vein_id: None,
                        guardrail_id: None,
                        resolved: true,
                        created_at: String::new(),
                        resolved_at: None,
                    }]),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(kept.review_pins[0].resolved_at, orig_resolved_at);

        let reopened = store
            .update_todo_extended(
                &proj.id,
                &item.id,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                Some(vec![
                    " alpha ".to_string(),
                    "alpha".to_string(),
                    "".to_string(),
                    "beta".to_string(),
                ]),
                TodoReviewExtensions {
                    review_pins: Some(vec![TodoReviewPin {
                        id: "pin-fixed".to_string(),
                        target: "src/main.rs:L5".to_string(),
                        comment: "Reopened".to_string(),
                        vein_id: None,
                        guardrail_id: None,
                        resolved: false,
                        created_at: String::new(),
                        resolved_at: Some("2026-01-01T00:00:00Z".to_string()),
                    }]),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(reopened.review_pins[0].resolved_at.is_none());
        assert_eq!(reopened.tags, vec!["alpha".to_string(), "beta".to_string()]);

        let _ = fs::remove_dir_all(&tmp);
    }
}
