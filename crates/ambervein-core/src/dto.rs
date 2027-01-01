use crate::git_ops::{
    commit_git_staged, inspect_git_workspace, list_git_checkpoints, read_git_node_log,
    CommitGitReq, GitCommitResult,
};
use crate::git_semantic::{
    build_node_evolution_timeline, GitNodeTimeline, SemanticCommitReq,
};
use crate::models::{
    AddCausalVeinInput, AddGuardrailInput, CausalVeinCrossLink, CausalVeinNode, ClaimTodoInput,
    GuardrailCollisionAction, Project, ReleaseTodoInput, ResolveGuardrailCollisionInput,
    ReviewDecision, ReviewLifecycle, StageStatus, TodoDispatchMode, TodoEvidenceItem, TodoPriority,
    TodoReviewPin, TodoStatus, TodoVerificationItem, UpdateCausalVeinInput, UpdateGuardrailInput,
    VeinLayout, VeinPerspective,
};
use crate::store::{ProjectStore, StoreError, TodoReviewExtensions};
use serde::{Deserialize, Deserializer};

/// Deserialize tri-state JSON fields (`missing` -> `None`, `null` -> `Some(None)`, `"val"` -> `Some(Some("val"))`).
pub fn deserialize_double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateProjectReq {
    pub name: String,
    pub root_path: String,
    pub template_id: Option<String>,
    pub description: Option<String>,
    #[serde(default)]
    pub locale: Option<String>,
    #[serde(default)]
    pub alias_language: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct UpdateProjectSettingsReq {
    /// Tri-state: omitted = unchanged, `null` or `""` = follow app locale, `"en"`/`"zh-CN"` = override.
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub alias_language: Option<Option<String>>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpsertStageReq {
    pub id: Option<String>,
    pub name: Option<String>,
    pub status: Option<StageStatus>,
    pub owner: Option<String>,
    pub progress: Option<u8>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub start_date: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub due_date: Option<Option<String>>,
    pub color: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AddTodoReq {
    pub title: String,
    pub node_path: Option<String>,
    pub stage_id: Option<String>,
    pub priority: Option<TodoPriority>,
    pub assignee: Option<String>,
    pub start_date: Option<String>,
    pub due_date: Option<String>,
    pub tags: Option<Vec<String>>,
    pub context: Option<String>,
    pub commit_hash: Option<String>,
    pub review_id: Option<String>,
    pub dispatch_mode: Option<TodoDispatchMode>,
    #[serde(default)]
    pub related_docs: Option<Vec<String>>,
    #[serde(default)]
    pub verification_matrix: Option<Vec<TodoVerificationItem>>,
    #[serde(default)]
    pub review_pins: Option<Vec<TodoReviewPin>>,
    #[serde(default)]
    pub evidences: Option<Vec<TodoEvidenceItem>>,
}

impl AddTodoReq {
    pub fn take_review_extensions(&mut self) -> TodoReviewExtensions {
        TodoReviewExtensions {
            verification_matrix: self.verification_matrix.take(),
            review_pins: self.review_pins.take(),
            evidences: self.evidences.take(),
            resolve_pin_ids: None,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpdateTodoReq {
    pub title: Option<String>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub node_path: Option<Option<String>>,
    pub status: Option<TodoStatus>,
    pub priority: Option<TodoPriority>,
    pub assignee: Option<String>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub start_date: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub due_date: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub stage_id: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub context: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub commit_hash: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub review_id: Option<Option<String>>,
    pub dispatch_mode: Option<TodoDispatchMode>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub worktree_branch: Option<Option<String>>,
    #[serde(default)]
    pub related_docs: Option<Vec<String>>,
    #[serde(default)]
    pub tags: Option<Vec<String>>,
    #[serde(default)]
    pub verification_matrix: Option<Vec<TodoVerificationItem>>,
    #[serde(default)]
    pub review_pins: Option<Vec<TodoReviewPin>>,
    #[serde(default)]
    pub evidences: Option<Vec<TodoEvidenceItem>>,
    #[serde(default)]
    pub resolve_pin_ids: Option<Vec<String>>,
}

impl UpdateTodoReq {
    pub fn take_review_extensions(&mut self) -> TodoReviewExtensions {
        TodoReviewExtensions {
            verification_matrix: self.verification_matrix.take(),
            review_pins: self.review_pins.take(),
            evidences: self.evidences.take(),
            resolve_pin_ids: self.resolve_pin_ids.take(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct ClaimTodoReq {
    pub todo_id: Option<String>,
    pub agent_label: String,
    pub worktree_branch: Option<String>,
    pub tag: Option<String>,
    #[serde(default)]
    pub allow_path_conflict: bool,
    #[serde(default)]
    pub force: bool,
}

impl From<ClaimTodoReq> for ClaimTodoInput {
    fn from(req: ClaimTodoReq) -> Self {
        Self {
            todo_id: req.todo_id,
            agent_label: req.agent_label,
            worktree_branch: req.worktree_branch,
            tag: req.tag,
            allow_path_conflict: req.allow_path_conflict,
            force: req.force,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ReleaseTodoReq {
    pub agent_label: Option<String>,
    pub context: Option<String>,
    #[serde(default)]
    pub force: bool,
}

impl ReleaseTodoReq {
    pub fn into_input(self, todo_id: String) -> ReleaseTodoInput {
        ReleaseTodoInput {
            todo_id,
            agent_label: self.agent_label,
            context: self.context,
            force: self.force,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct AddReviewReq {
    pub title: String,
    pub stage_id: Option<String>,
    pub node_path: Option<String>,
    pub participants: Option<Vec<String>>,
    pub conclusion: String,
    pub decision: Option<ReviewDecision>,
    pub lifecycle: Option<ReviewLifecycle>,
    pub category: Option<String>,
    pub tags: Option<Vec<String>>,
    pub commit_hash: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpdateReviewMetaReq {
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub category: Option<Option<String>>,
    #[serde(default)]
    pub tags: Option<Vec<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub commit_hash: Option<Option<String>>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub conclusion: Option<String>,
    #[serde(default)]
    pub decision: Option<ReviewDecision>,
    #[serde(default)]
    pub lifecycle: Option<ReviewLifecycle>,
}

/// Normalize a tri-state optional string by trimming inner values and collapsing empty strings to `None`.
pub fn normalize_optional_trimmed(val: Option<Option<String>>) -> Option<Option<String>> {
    val.map(|opt| {
        opt.map(|c| c.trim().to_string())
            .filter(|c| !c.is_empty())
    })
}

#[derive(Debug, Clone, Deserialize)]
pub struct AddGuardrailReq {
    pub title: String,
    pub why_it_matters: String,
    pub path: String,
    #[serde(default)]
    pub symbols: Vec<String>,
    pub scope: Option<String>,
    pub when_to_use: String,
    pub anti_pattern: String,
    #[serde(default)]
    pub forbidden_patterns: Vec<String>,
    #[serde(default)]
    pub supersedes: Vec<String>,
}

impl From<AddGuardrailReq> for AddGuardrailInput {
    fn from(req: AddGuardrailReq) -> Self {
        Self {
            title: req.title,
            why_it_matters: req.why_it_matters,
            path: req.path,
            symbols: req.symbols,
            scope: req.scope,
            when_to_use: req.when_to_use,
            anti_pattern: req.anti_pattern,
            forbidden_patterns: req.forbidden_patterns,
            supersedes: req.supersedes,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpdateGuardrailReq {
    pub title: Option<String>,
    pub why_it_matters: Option<String>,
    pub path: Option<String>,
    pub symbols: Option<Vec<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub scope: Option<Option<String>>,
    pub when_to_use: Option<String>,
    pub anti_pattern: Option<String>,
    pub forbidden_patterns: Option<Vec<String>>,
    pub supersedes: Option<Vec<String>>,
}

impl From<UpdateGuardrailReq> for UpdateGuardrailInput {
    fn from(req: UpdateGuardrailReq) -> Self {
        Self {
            title: req.title,
            why_it_matters: req.why_it_matters,
            path: req.path,
            symbols: req.symbols,
            scope: req.scope,
            when_to_use: req.when_to_use,
            anti_pattern: req.anti_pattern,
            forbidden_patterns: req.forbidden_patterns,
            supersedes: req.supersedes,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct DryRunGuardrailPatternsReq {
    pub anchor_path: String,
    #[serde(default)]
    pub scope: Option<String>,
    #[serde(default)]
    pub patterns: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ResolveGuardrailCollisionReq {
    pub action: GuardrailCollisionAction,
    #[serde(default)]
    pub new_path: Option<String>,
    #[serde(default)]
    pub new_symbols: Option<Vec<String>>,
    #[serde(default)]
    pub new_title: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}

impl From<ResolveGuardrailCollisionReq> for ResolveGuardrailCollisionInput {
    fn from(req: ResolveGuardrailCollisionReq) -> Self {
        Self {
            action: req.action,
            new_path: req.new_path,
            new_symbols: req.new_symbols,
            new_title: req.new_title,
            note: req.note,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct ApproveGuardrailProposalReq {
    #[serde(default)]
    pub overrides: Option<UpdateGuardrailReq>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct RejectGuardrailProposalReq {
    #[serde(default)]
    pub note: Option<String>,
}

fn default_pin_to_ide_rules() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize)]
pub struct AddCausalVeinReq {
    pub title: String,
    #[serde(default)]
    pub title_alias: Option<String>,
    #[serde(default)]
    pub rationale: String,
    #[serde(default)]
    pub rationale_alias: Option<String>,
    pub layout: VeinLayout,
    #[serde(default)]
    pub perspective: Option<VeinPerspective>,
    pub spine: Vec<CausalVeinNode>,
    #[serde(default)]
    pub cross_links: Vec<CausalVeinCrossLink>,
    pub color: Option<String>,
    #[serde(default = "default_pin_to_ide_rules")]
    pub pin_to_ide_rules: bool,
}

impl From<AddCausalVeinReq> for AddCausalVeinInput {
    fn from(req: AddCausalVeinReq) -> Self {
        Self {
            title: req.title,
            title_alias: req.title_alias,
            rationale: req.rationale,
            rationale_alias: req.rationale_alias,
            layout: req.layout,
            perspective: req.perspective,
            spine: req.spine,
            cross_links: req.cross_links,
            color: req.color,
            pin_to_ide_rules: req.pin_to_ide_rules,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct MatchCausalVeinsBatchReq {
    #[serde(default)]
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpdateCausalVeinReq {
    pub title: Option<String>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub title_alias: Option<Option<String>>,
    pub rationale: Option<String>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub rationale_alias: Option<Option<String>>,
    pub layout: Option<VeinLayout>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub perspective: Option<Option<VeinPerspective>>,
    pub spine: Option<Vec<CausalVeinNode>>,
    pub cross_links: Option<Vec<CausalVeinCrossLink>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub color: Option<Option<String>>,
    pub pin_to_ide_rules: Option<bool>,
}

impl From<UpdateCausalVeinReq> for UpdateCausalVeinInput {
    fn from(req: UpdateCausalVeinReq) -> Self {
        Self {
            title: req.title,
            title_alias: req.title_alias,
            rationale: req.rationale,
            rationale_alias: req.rationale_alias,
            layout: req.layout,
            perspective: req.perspective,
            spine: req.spine,
            cross_links: req.cross_links,
            color: req.color,
            pin_to_ide_rules: req.pin_to_ide_rules,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct ComputeImpactRadiusReq {
    #[serde(default)]
    pub seed_paths: Vec<String>,
    #[serde(default)]
    pub max_hops: Option<u8>,
}

/// Parse desktop/HTTP string sentinels for `sync_watch` (`watch`/`true`/`on`/`1` -> `Some(true)`, `mute`/`false`/`off`/`0` -> `Some(false)`).
pub fn parse_sync_watch_sentinel(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "watch" | "true" | "on" | "1" => Some(true),
        "mute" | "false" | "off" | "0" => Some(false),
        _ => None,
    }
}

/// Convert an optional string parameter into a tri-state update where an empty/whitespace string clears the field.
pub fn parse_tristate_empty_string(raw: Option<String>) -> Option<Option<String>> {
    raw.map(|s| {
        let t = s.trim().to_string();
        if t.is_empty() {
            None
        } else {
            Some(t)
        }
    })
}

/// Resolve target paths for semantic commit generation: explicit non-empty `req.paths`, or currently staged Git paths.
pub fn resolve_semantic_commit_paths(project: &Project, req: &SemanticCommitReq) -> Vec<String> {
    match req.paths {
        Some(ref explicit) if !explicit.is_empty() => explicit.clone(),
        _ => inspect_git_workspace(project)
            .files
            .into_iter()
            .filter(|f| f.staged)
            .map(|f| f.path)
            .collect(),
    }
}

/// Commit staged Git changes and bind the resulting commit hash to any selected todo/review IDs in the store.
pub fn commit_git_staged_and_bind(
    store: &ProjectStore,
    project_id: &str,
    project: &Project,
    req: CommitGitReq,
) -> Result<GitCommitResult, StoreError> {
    let bind_todos = req.bind_todo_ids.clone().unwrap_or_default();
    let bind_reviews = req.bind_review_ids.clone().unwrap_or_default();
    let mut res = commit_git_staged(project, req)?;
    if res.committed {
        if let Some(ref hash) = res.commit_hash {
            if !bind_todos.is_empty() || !bind_reviews.is_empty() {
                match store.bind_commit_hash_to_items(project_id, hash, &bind_todos, &bind_reviews)
                {
                    Ok((bt, br)) => {
                        res.bound_todo_ids = bt;
                        res.bound_review_ids = br;
                    }
                    Err(bind_err) => {
                        res.message.push_str(&format!(
                            " Warning: commit succeeded, but failed to bind commit hash to selected todo/review items: {}",
                            bind_err
                        ));
                    }
                }
            }
        }
    }
    Ok(res)
}

/// Read Git node history + checkpoint tags and build the unified node evolution timeline.
pub fn read_git_node_evolution_timeline(
    project: &Project,
    rel_path: &str,
    limit: Option<usize>,
) -> Result<GitNodeTimeline, StoreError> {
    let log = read_git_node_log(project, rel_path, limit)?;
    let cp_list = list_git_checkpoints(project, Some(200))?;
    Ok(build_node_evolution_timeline(
        project,
        rel_path,
        &log,
        &cp_list.checkpoints,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Deserialize)]
    struct DoubleOptionHolder {
        #[serde(default, deserialize_with = "deserialize_double_option")]
        value: Option<Option<String>>,
    }

    #[test]
    fn deserialize_double_option_distinguishes_missing_null_and_value() {
        let missing: DoubleOptionHolder = serde_json::from_str("{}").unwrap();
        assert_eq!(missing.value, None);

        let cleared: DoubleOptionHolder = serde_json::from_str(r#"{"value":null}"#).unwrap();
        assert_eq!(cleared.value, Some(None));

        let present: DoubleOptionHolder = serde_json::from_str(r#"{"value":"abc"}"#).unwrap();
        assert_eq!(present.value, Some(Some("abc".to_string())));
    }

    #[test]
    fn update_todo_req_deserializes_tristate_fields_and_enums() {
        let absent: UpdateTodoReq = serde_json::from_str(r#"{"title":"task"}"#).unwrap();
        assert_eq!(absent.title.as_deref(), Some("task"));
        assert_eq!(absent.node_path, None);
        assert_eq!(absent.start_date, None);
        assert_eq!(absent.due_date, None);
        assert_eq!(absent.stage_id, None);
        assert_eq!(absent.context, None);
        assert_eq!(absent.commit_hash, None);
        assert_eq!(absent.review_id, None);
        assert_eq!(absent.worktree_branch, None);

        let cleared: UpdateTodoReq = serde_json::from_str(
            r#"{
                "node_path": null,
                "start_date": null,
                "due_date": null,
                "stage_id": null,
                "context": null,
                "commit_hash": null,
                "review_id": null,
                "worktree_branch": null
            }"#,
        )
        .unwrap();
        assert_eq!(cleared.node_path, Some(None));
        assert_eq!(cleared.start_date, Some(None));
        assert_eq!(cleared.due_date, Some(None));
        assert_eq!(cleared.stage_id, Some(None));
        assert_eq!(cleared.context, Some(None));
        assert_eq!(cleared.commit_hash, Some(None));
        assert_eq!(cleared.review_id, Some(None));
        assert_eq!(cleared.worktree_branch, Some(None));

        let updated: UpdateTodoReq = serde_json::from_str(
            r#"{
                "status": "review",
                "priority": "high",
                "dispatch_mode": "open_for_ai",
                "due_date": "2026-12-31",
                "stage_id": "stage-1",
                "worktree_branch": "feat/d1"
            }"#,
        )
        .unwrap();
        assert_eq!(updated.status, Some(TodoStatus::Review));
        assert_eq!(updated.priority, Some(TodoPriority::High));
        assert_eq!(updated.dispatch_mode, Some(TodoDispatchMode::OpenForAi));
        assert_eq!(updated.due_date, Some(Some("2026-12-31".to_string())));
        assert_eq!(updated.stage_id, Some(Some("stage-1".to_string())));
        assert_eq!(
            updated.worktree_branch,
            Some(Some("feat/d1".to_string()))
        );
    }

    #[test]
    fn update_review_meta_req_and_normalize_optional_trimmed() {
        let empty: UpdateReviewMetaReq = serde_json::from_str("{}").unwrap();
        assert_eq!(empty.category, None);
        assert_eq!(empty.commit_hash, None);
        assert_eq!(empty.tags, None);
        assert_eq!(normalize_optional_trimmed(empty.category), None);

        let req: UpdateReviewMetaReq = serde_json::from_str(
            r#"{
                "category": null,
                "commit_hash": "  deadbeef  ",
                "tags": ["arch"],
                "title": "Updated",
                "conclusion": "Done",
                "decision": "approved",
                "lifecycle": "final"
            }"#,
        )
        .unwrap();
        assert_eq!(req.category, Some(None));
        assert_eq!(normalize_optional_trimmed(req.category), Some(None));
        assert_eq!(
            normalize_optional_trimmed(req.commit_hash),
            Some(Some("deadbeef".to_string()))
        );
        assert_eq!(req.tags, Some(vec!["arch".to_string()]));
        assert_eq!(req.decision, Some(ReviewDecision::Approved));
        assert_eq!(req.lifecycle, Some(ReviewLifecycle::Final));

        assert_eq!(
            normalize_optional_trimmed(Some(Some("   ".to_string()))),
            Some(None)
        );
    }

    #[test]
    fn guardrail_and_claim_req_deserialize_and_convert() {
        let update_absent: UpdateGuardrailReq = serde_json::from_str("{}").unwrap();
        assert_eq!(update_absent.scope, None);

        let update_clear: UpdateGuardrailReq =
            serde_json::from_str(r#"{"scope":null,"title":"New Title"}"#).unwrap();
        assert_eq!(update_clear.scope, Some(None));
        let update_input: UpdateGuardrailInput = update_clear.into();
        assert_eq!(update_input.scope, Some(None));
        assert_eq!(update_input.title.as_deref(), Some("New Title"));

        let update_set: UpdateGuardrailReq =
            serde_json::from_str(r#"{"scope":"crates/ambervein-core"}"#).unwrap();
        assert_eq!(
            update_set.scope,
            Some(Some("crates/ambervein-core".to_string()))
        );

        let add_req: AddGuardrailReq = serde_json::from_str(
            r#"{
                "title": "Path Guard",
                "why_it_matters": "Prevent traversal",
                "path": "crates/ambervein-core/src/scanner.rs",
                "when_to_use": "File access",
                "anti_pattern": "Raw join"
            }"#,
        )
        .unwrap();
        let add_input: AddGuardrailInput = add_req.into();
        assert_eq!(add_input.title, "Path Guard");
        assert!(add_input.symbols.is_empty());
        assert!(add_input.forbidden_patterns.is_empty());
        assert!(add_input.supersedes.is_empty());

        let claim_req: ClaimTodoReq =
            serde_json::from_str(r#"{"agent_label":"Agent-1"}"#).unwrap();
        let claim_input: ClaimTodoInput = claim_req.into();
        assert_eq!(claim_input.agent_label, "Agent-1");
        assert!(!claim_input.allow_path_conflict);
        assert!(!claim_input.force);

        let release_req = ReleaseTodoReq {
            agent_label: Some("Agent-1".to_string()),
            context: Some("Breakpoint: paused".to_string()),
            force: true,
        };
        let release_input = release_req.into_input("todo-42".to_string());
        assert_eq!(release_input.todo_id, "todo-42");
        assert_eq!(release_input.agent_label.as_deref(), Some("Agent-1"));
        assert_eq!(
            release_input.context.as_deref(),
            Some("Breakpoint: paused")
        );
        assert!(release_input.force);

        let stage_clear: UpsertStageReq =
            serde_json::from_str(r#"{"start_date":null,"due_date":"2026-06-01"}"#).unwrap();
        assert_eq!(stage_clear.start_date, Some(None));
        assert_eq!(stage_clear.due_date, Some(Some("2026-06-01".to_string())));
    }

    #[test]
    fn parse_sync_watch_sentinel_and_tristate_empty_string_work() {
        assert_eq!(parse_sync_watch_sentinel("watch"), Some(true));
        assert_eq!(parse_sync_watch_sentinel(" TRUE "), Some(true));
        assert_eq!(parse_sync_watch_sentinel("On"), Some(true));
        assert_eq!(parse_sync_watch_sentinel("1"), Some(true));

        assert_eq!(parse_sync_watch_sentinel("mute"), Some(false));
        assert_eq!(parse_sync_watch_sentinel(" False "), Some(false));
        assert_eq!(parse_sync_watch_sentinel("OFF"), Some(false));
        assert_eq!(parse_sync_watch_sentinel("0"), Some(false));

        assert_eq!(parse_sync_watch_sentinel(""), None);
        assert_eq!(parse_sync_watch_sentinel("auto"), None);

        assert_eq!(parse_tristate_empty_string(None), None);
        assert_eq!(parse_tristate_empty_string(Some(String::new())), Some(None));
        assert_eq!(
            parse_tristate_empty_string(Some("   \t ".to_string())),
            Some(None)
        );
        assert_eq!(
            parse_tristate_empty_string(Some("  right  ".to_string())),
            Some(Some("right".to_string()))
        );
    }

    #[test]
    fn update_todo_req_review_extensions_tristate_omitted_null_empty_and_populated() {
        use crate::models::{TodoEvidenceKind, VerificationStatus};

        // Omitted fields deserialize as None (no change)
        let omitted: UpdateTodoReq = serde_json::from_str(r#"{"status":"review"}"#).unwrap();
        assert!(omitted.verification_matrix.is_none());
        assert!(omitted.review_pins.is_none());
        assert!(omitted.evidences.is_none());
        assert!(omitted.resolve_pin_ids.is_none());

        // Explicit JSON null ALSO deserializes as None (no change — protects human data)
        let nulls: UpdateTodoReq = serde_json::from_str(
            r#"{
                "verification_matrix": null,
                "review_pins": null,
                "evidences": null,
                "resolve_pin_ids": null
            }"#,
        )
        .unwrap();
        assert!(nulls.verification_matrix.is_none());
        assert!(nulls.review_pins.is_none());
        assert!(nulls.evidences.is_none());
        assert!(nulls.resolve_pin_ids.is_none());

        // Explicit empty array [] deserializes as Some(vec![]) (clear)
        let cleared: UpdateTodoReq = serde_json::from_str(
            r#"{
                "verification_matrix": [],
                "review_pins": [],
                "evidences": [],
                "resolve_pin_ids": []
            }"#,
        )
        .unwrap();
        assert_eq!(cleared.verification_matrix, Some(vec![]));
        assert_eq!(cleared.review_pins, Some(vec![]));
        assert_eq!(cleared.evidences, Some(vec![]));
        assert_eq!(cleared.resolve_pin_ids, Some(vec![]));

        // Populated values deserialize with defaults cleanly
        let mut populated: UpdateTodoReq = serde_json::from_str(
            r#"{
                "verification_matrix": [{"scenario":"S1","expected":"E1"}],
                "review_pins": [{"target":"src/a.rs:L10","comment":"Check"}],
                "evidences": [{"path":"out/report.json"}],
                "resolve_pin_ids": ["pin-12345678"]
            }"#,
        )
        .unwrap();
        let ext = populated.take_review_extensions();
        let vm = ext.verification_matrix.unwrap();
        assert_eq!(vm.len(), 1);
        assert_eq!(vm[0].status, VerificationStatus::Pending);
        let pins = ext.review_pins.unwrap();
        assert_eq!(pins.len(), 1);
        assert!(!pins[0].resolved);
        let evs = ext.evidences.unwrap();
        assert_eq!(evs.len(), 1);
        assert_eq!(evs[0].kind, TodoEvidenceKind::Other);
        assert_eq!(ext.resolve_pin_ids, Some(vec!["pin-12345678".to_string()]));
    }
}
