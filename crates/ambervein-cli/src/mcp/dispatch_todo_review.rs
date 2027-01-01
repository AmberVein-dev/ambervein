use super::{
    infer_agent_label, opt_nullable_str, opt_str, opt_str_vec, req_str, review_to_brief,
    McpSession,
};
use crate::{
    parse_decision, parse_dispatch_mode, parse_priority, parse_review_lifecycle, parse_todo_status,
};
use ambervein_core::{
    evaluate_todo_done_action_required, evaluate_todo_done_link_hints, neural_path_key,
    refresh_hook_fast_mirrors, resolve_synced_guardrail_dedup, write_mcp_seed_stamp,
    ClaimTodoInput, ProjectStore, ReleaseTodoInput, ReviewLifecycle, StoreError,
    TodoReviewExtensions, TodoStatus,
};
use anyhow::Result;
use serde_json::{json, Value};
use std::path::Path;

fn collect_todo_seed_paths(todo: &ambervein_core::TodoItem) -> Vec<String> {
    let mut paths = Vec::new();
    if let Some(ref np) = todo.node_path {
        let key = neural_path_key(np);
        if !key.is_empty() {
            paths.push(key);
        }
    }
    for doc in &todo.related_docs {
        let key = neural_path_key(doc);
        if !key.is_empty() && !paths.contains(&key) {
            paths.push(key);
        }
    }
    paths
}

pub(super) fn dispatch_todo_or_review(
    store: &ProjectStore,
    session: &mut McpSession,
    name: &str,
    args: &Value,
) -> Result<Value> {
    let req_str = |k: &str| req_str(args, k);
    let opt_str = |k: &str| opt_str(args, k);
    let opt_nullable_str = |k: &str| opt_nullable_str(args, k);
    let opt_str_vec = |k: &str| opt_str_vec(args, k);

    match name {
        "todo" => match req_str("action")?.as_str() {
            "get" => {
                let project = req_str("project")?;
                let pkg = store.get_todo_handoff(&project, &req_str("todo_id")?)?;
                let include_spec = args
                    .get("include_spec")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                let include_prompt = args
                    .get("include_resume_prompt")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let linked_brief = if !include_spec {
                    pkg.linked_review.as_ref().map(review_to_brief)
                } else {
                    None
                };
                let proj_opt = store.get_project(&project).ok();
                let guardrail_dedup = proj_opt.as_ref().and_then(|proj| {
                    resolve_synced_guardrail_dedup(
                        proj,
                        session.client_name.as_deref(),
                        pkg.todo.node_path.as_deref(),
                    )
                });
                // Write `<512B` cross-process MCP seed stamp (TTL 120s) so immediate Hook invocations
                // absorb duplicate VEIN/SYNAPSE while always letting LAW/PAIN pass.
                if let Some(ref proj) = proj_opt {
                    let seed_paths = collect_todo_seed_paths(&pkg.todo);
                    if !seed_paths.is_empty() || !pkg.matched_vein_ids.is_empty() {
                        let _ = write_mcp_seed_stamp(
                            Path::new(&proj.root_path),
                            &proj.id,
                            pkg.todo.worktree_branch.as_deref(),
                            seed_paths,
                            pkg.matched_vein_ids.clone(),
                        );
                    }
                    refresh_hook_fast_mirrors(store.store_path(), proj);
                }
                let mut val = serde_json::to_value(pkg)?;
                if let Some(obj) = val.as_object_mut() {
                    if !include_prompt {
                        obj.remove("resume_prompt");
                    }
                    if let Some(brief) = linked_brief {
                        obj.insert("linked_review".to_string(), brief);
                        obj.insert("linked_review_body_omitted".to_string(), json!(true));
                    }
                    if let Some(dedup) = guardrail_dedup {
                        obj.insert("guardrails_card".to_string(), json!(dedup.compact_line));
                        obj.insert("guardrails_deduped".to_string(), json!(true));
                    }
                }
                Ok(val)
            }
            "add" => {
                let priority = match opt_str("priority") {
                    Some(p) => parse_priority(&p)?,
                    None => ambervein_core::TodoPriority::Medium,
                };
                let dispatch_mode = opt_str("dispatch_mode")
                    .as_deref()
                    .map(parse_dispatch_mode)
                    .transpose()?;
                let related_docs: Vec<String> = match args.get("related_docs") {
                    None | Some(Value::Null) => Vec::new(),
                    Some(Value::Array(arr)) => arr
                        .iter()
                        .map(|item| {
                            item.as_str()
                                .map(|s| s.to_string())
                                .ok_or_else(|| {
                                    anyhow::anyhow!("Every item in 'related_docs' must be a string")
                                })
                        })
                        .collect::<anyhow::Result<Vec<String>>>()?,
                    _ => anyhow::bail!("Invalid 'related_docs': expected an array of strings"),
                };
                let item = store.add_todo_extended(
                    &req_str("project")?,
                    req_str("title")?,
                    opt_str("node_path"),
                    opt_str("stage_id"),
                    priority,
                    opt_str("assignee").unwrap_or_else(|| "AI".to_string()),
                    None,
                    None,
                    opt_str_vec("tags"),
                    opt_str("context"),
                    opt_str("commit_hash"),
                    opt_str("review_id"),
                    dispatch_mode,
                    related_docs,
                    TodoReviewExtensions::default(),
                )?;
                Ok(serde_json::to_value(item)?)
            }
            "update" => {
                let project = req_str("project")?;
                let status = opt_str("status")
                    .as_deref()
                    .map(parse_todo_status)
                    .transpose()?;
                let priority = opt_str("priority")
                    .as_deref()
                    .map(parse_priority)
                    .transpose()?;
                let dispatch_mode = opt_str("dispatch_mode")
                    .as_deref()
                    .map(parse_dispatch_mode)
                    .transpose()?;
                let related_docs: Option<Vec<String>> = match args.get("related_docs") {
                    None => None,
                    Some(Value::Null) => Some(Vec::new()),
                    Some(Value::Array(arr)) => Some(
                        arr.iter()
                            .map(|item| {
                                item.as_str()
                                    .map(|s| s.to_string())
                                    .ok_or_else(|| {
                                        anyhow::anyhow!(
                                            "Every item in 'related_docs' must be a string"
                                        )
                                    })
                            })
                            .collect::<anyhow::Result<Vec<String>>>()?,
                    ),
                    _ => anyhow::bail!("Invalid 'related_docs': expected an array of strings"),
                };
                let tags_update: Option<Vec<String>> = match args.get("tags") {
                    None => None,
                    Some(Value::Null) => Some(Vec::new()),
                    Some(Value::Array(arr)) => Some(
                        arr.iter()
                            .map(|item| {
                                item.as_str()
                                    .map(|s| s.to_string())
                                    .ok_or_else(|| {
                                        anyhow::anyhow!("Every item in 'tags' must be a string")
                                    })
                            })
                            .collect::<anyhow::Result<Vec<String>>>()?,
                    ),
                    _ => anyhow::bail!("Invalid 'tags': expected an array of strings"),
                };
                let resolve_pin_ids: Option<Vec<String>> = match args.get("resolve_pin_ids") {
                    None | Some(Value::Null) => None,
                    Some(Value::Array(arr)) => Some(
                        arr.iter()
                            .map(|item| {
                                item.as_str().map(|s| s.to_string()).ok_or_else(|| {
                                    anyhow::anyhow!(
                                        "Every item in 'resolve_pin_ids' must be a string"
                                    )
                                })
                            })
                            .collect::<anyhow::Result<Vec<String>>>()?,
                    ),
                    _ => anyhow::bail!("Invalid 'resolve_pin_ids': expected an array of strings"),
                };
                let transitioned_to_done = matches!(status, Some(TodoStatus::Done));
                let item = store.update_todo_extended(
                    &project,
                    &req_str("todo_id")?,
                    opt_str("title"),
                    opt_nullable_str("node_path"),
                    status,
                    priority,
                    opt_str("assignee"),
                    None,
                    None,
                    opt_nullable_str("stage_id"),
                    opt_nullable_str("context"),
                    opt_nullable_str("commit_hash"),
                    opt_nullable_str("review_id"),
                    dispatch_mode,
                    opt_nullable_str("worktree_branch"),
                    related_docs,
                    tags_update,
                    TodoReviewExtensions {
                        verification_matrix: None,
                        review_pins: None,
                        evidences: None,
                        resolve_pin_ids,
                    },
                )?;
                let mut val = serde_json::to_value(&item)?;
                if transitioned_to_done {
                    if let Ok(proj) = store.get_project(&project) {
                        if let Some(action_required) =
                            evaluate_todo_done_action_required(&proj, &item)
                        {
                            if let Some(obj) = val.as_object_mut() {
                                obj.insert("action_required".to_string(), json!(action_required));
                            }
                        }
                        let link_hints = evaluate_todo_done_link_hints(&proj, &item);
                        if !link_hints.is_empty() {
                            if let Some(obj) = val.as_object_mut() {
                                obj.insert(
                                    "link_review_hints".to_string(),
                                    serde_json::to_value(link_hints)?,
                                );
                            }
                        }
                    }
                }
                Ok(val)
            }
            "list_claimable" => {
                let project = req_str("project")?;
                let agent_label = infer_agent_label(
                    store,
                    &project,
                    opt_str("agent_label").as_deref(),
                    opt_str("worktree_branch").as_deref(),
                    session,
                );
                let tag = opt_str("tag");
                let include_occupied_conflicts = args
                    .get("include_occupied_conflicts")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                let res = store.list_claimable_todos(
                    &project,
                    Some(&agent_label),
                    tag.as_deref(),
                    include_occupied_conflicts,
                )?;
                Ok(serde_json::to_value(res)?)
            }
            "claim" => {
                let project = req_str("project")?;
                let worktree_branch = opt_str("worktree_branch");
                let agent_label = infer_agent_label(
                    store,
                    &project,
                    opt_str("agent_label").as_deref(),
                    worktree_branch.as_deref(),
                    session,
                );
                let include_spec = args
                    .get("include_spec")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                let input = ClaimTodoInput {
                    todo_id: opt_str("todo_id").filter(|s| !s.trim().is_empty()),
                    agent_label: agent_label.clone(),
                    worktree_branch,
                    tag: opt_str("tag"),
                    allow_path_conflict: args
                        .get("allow_path_conflict")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false),
                    force: args.get("force").and_then(|v| v.as_bool()).unwrap_or(false),
                };
                match store.claim_todo(&project, input) {
                    Ok(outcome) => {
                        session
                            .claimed_labels
                            .insert(outcome.todo.id.clone(), agent_label);
                        let linked_brief = if !include_spec {
                            outcome.handoff.linked_review.as_ref().map(review_to_brief)
                        } else {
                            None
                        };
                        let proj_opt = store.get_project(&project).ok();
                        let guardrail_dedup = proj_opt.as_ref().and_then(|proj| {
                            resolve_synced_guardrail_dedup(
                                proj,
                                session.client_name.as_deref(),
                                outcome.todo.node_path.as_deref(),
                            )
                        });
                        if let Some(ref proj) = proj_opt {
                            let seed_paths = collect_todo_seed_paths(&outcome.todo);
                            if !seed_paths.is_empty() || !outcome.handoff.matched_vein_ids.is_empty()
                            {
                                let _ = write_mcp_seed_stamp(
                                    Path::new(&proj.root_path),
                                    &proj.id,
                                    outcome.todo.worktree_branch.as_deref(),
                                    seed_paths,
                                    outcome.handoff.matched_vein_ids.clone(),
                                );
                            }
                            refresh_hook_fast_mirrors(store.store_path(), proj);
                        }
                        let mut val = serde_json::to_value(outcome)?;
                        if let Some(handoff_obj) =
                            val.get_mut("handoff").and_then(|h| h.as_object_mut())
                        {
                            handoff_obj.remove("resume_prompt");
                            if let Some(brief) = linked_brief {
                                handoff_obj.insert("linked_review".to_string(), brief);
                                handoff_obj
                                    .insert("linked_review_body_omitted".to_string(), json!(true));
                            }
                            if let Some(dedup) = guardrail_dedup {
                                handoff_obj.insert(
                                    "guardrails_card".to_string(),
                                    json!(dedup.compact_line),
                                );
                                handoff_obj
                                    .insert("guardrails_deduped".to_string(), json!(true));
                            }
                        }
                        Ok(val)
                    }
                    Err(StoreError::AlreadyClaimed {
                        todo_id,
                        claimed_by,
                        claimed_at,
                    }) => {
                        let at_part = claimed_at
                            .map(|t| format!(", at={}", t))
                            .unwrap_or_default();
                        anyhow::bail!(
                            "ALREADY_CLAIMED(by={}, todo_id={}{}): This todo was already claimed by another agent. Call todo(action=\"list_claimable\", project=\"{}\") to inspect remaining open tasks and claim another one.",
                            claimed_by,
                            todo_id,
                            at_part,
                            project
                        );
                    }
                    Err(err) => Err(err.into()),
                }
            }
            "release" => {
                let project = req_str("project")?;
                let todo_id = req_str("todo_id")?;
                let force = args.get("force").and_then(|v| v.as_bool()).unwrap_or(false);
                let explicit_label = opt_str("agent_label")
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
                let resolved_label = explicit_label
                    .or_else(|| session.claimed_labels.get(&todo_id).cloned())
                    .unwrap_or_else(|| {
                        infer_agent_label(
                            store,
                            &project,
                            None,
                            opt_str("worktree_branch").as_deref(),
                            session,
                        )
                    });
                let item = store.release_todo(
                    &project,
                    ReleaseTodoInput {
                        todo_id: todo_id.clone(),
                        agent_label: Some(resolved_label),
                        context: opt_str("context"),
                        force,
                    },
                )?;
                session.claimed_labels.remove(&todo_id);
                Ok(serde_json::to_value(item)?)
            }
            "delete" => {
                store.delete_todo(&req_str("project")?, &req_str("todo_id")?)?;
                Ok(json!({ "ok": true }))
            }
            other => anyhow::bail!(
                "Invalid action '{}' for todo (expected: get | add | update | delete | list_claimable | claim | release)",
                other
            ),
        },
        "review" => match req_str("action")?.as_str() {
            "list" => {
                let proj = store.get_project(&req_str("project")?)?;
                let filter_lifecycle = opt_str("lifecycle")
                    .as_deref()
                    .map(parse_review_lifecycle)
                    .transpose()?;
                let filter_node = opt_str("node_path");
                let filter_stage = opt_str("stage_id");
                let filter_category = opt_str("category");
                let filter_tag = opt_str("tag");
                let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(20) as usize;
                let include_bodies = args
                    .get("include_bodies")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);

                let matched: Vec<&ambervein_core::ReviewRecord> = proj
                    .reviews
                    .iter()
                    .filter(|r| {
                        if let Some(lc) = filter_lifecycle {
                            if r.lifecycle != lc {
                                return false;
                            }
                        }
                        if let Some(ref np) = filter_node {
                            if r.node_path.as_deref() != Some(np.as_str()) {
                                return false;
                            }
                        }
                        if let Some(ref sid) = filter_stage {
                            if r.stage_id.as_deref() != Some(sid.as_str()) {
                                return false;
                            }
                        }
                        if let Some(ref cat) = filter_category {
                            if r.category.as_deref() != Some(cat.as_str()) {
                                return false;
                            }
                        }
                        if let Some(ref tag) = filter_tag {
                            if !r.tags.iter().any(|t| t == tag) {
                                return false;
                            }
                        }
                        true
                    })
                    .collect();

                let total = matched.len();
                let slice = if limit == 0 || limit >= total {
                    &matched[..]
                } else {
                    &matched[..limit]
                };
                let reviews_val = if include_bodies {
                    Value::Array(
                        slice
                            .iter()
                            .map(serde_json::to_value)
                            .collect::<std::result::Result<Vec<_>, _>>()?,
                    )
                } else {
                    Value::Array(slice.iter().map(|r| review_to_brief(r)).collect())
                };

                Ok(json!({
                    "total": total,
                    "returned": slice.len(),
                    "truncated": slice.len() < total,
                    "bodies_omitted": !include_bodies && !slice.is_empty(),
                    "reviews": reviews_val,
                }))
            }
            "get" => {
                let proj = store.get_project(&req_str("project")?)?;
                let review_id = req_str("review_id")?;
                let rev = proj
                    .reviews
                    .iter()
                    .find(|r| r.id == review_id)
                    .ok_or_else(|| anyhow::anyhow!("Review not found: {}", review_id))?;
                Ok(serde_json::to_value(rev)?)
            }
            "add" => {
                let decision = match opt_str("decision") {
                    Some(d) => parse_decision(&d)?,
                    None => ambervein_core::ReviewDecision::Approved,
                };
                let lifecycle = match opt_str("lifecycle") {
                    Some(lc) => parse_review_lifecycle(&lc)?,
                    None => ReviewLifecycle::Final,
                };
                let rec = store.add_review(
                    &req_str("project")?,
                    req_str("title")?,
                    opt_str("stage_id"),
                    opt_str("node_path"),
                    opt_str_vec("participants"),
                    req_str("conclusion")?,
                    decision,
                    lifecycle,
                    opt_str("category"),
                    opt_str_vec("tags"),
                    opt_str("commit_hash"),
                )?;
                Ok(serde_json::to_value(rec)?)
            }
            "update" => {
                let cat_update = opt_nullable_str("category");
                let commit_update = opt_nullable_str("commit_hash");
                let title_update = opt_str("title");
                let conclusion_update = opt_str("conclusion");
                let decision_update = match opt_str("decision") {
                    Some(d) => Some(parse_decision(&d)?),
                    None => None,
                };
                let lifecycle_update = opt_str("lifecycle")
                    .as_deref()
                    .map(parse_review_lifecycle)
                    .transpose()?;
                let tags_update = if let Some(val) = args.get("tags") {
                    let arr = val.as_array().ok_or_else(|| {
                        anyhow::anyhow!("Argument 'tags' must be an array of strings")
                    })?;
                    let mut tags = Vec::with_capacity(arr.len());
                    for item in arr {
                        let s = item.as_str().ok_or_else(|| {
                            anyhow::anyhow!("Every item in 'tags' must be a string")
                        })?;
                        tags.push(s.to_string());
                    }
                    Some(tags)
                } else {
                    None
                };
                let rec = store.update_review_meta(
                    &req_str("project")?,
                    &req_str("review_id")?,
                    cat_update,
                    tags_update,
                    commit_update,
                    title_update,
                    conclusion_update,
                    decision_update,
                    lifecycle_update,
                )?;
                Ok(serde_json::to_value(rec)?)
            }
            other => anyhow::bail!(
                "Invalid action '{}' for review (expected: list | get | add | update)",
                other
            ),
        },
        _ => anyhow::bail!("Unknown tool: {}", name),
    }
}
