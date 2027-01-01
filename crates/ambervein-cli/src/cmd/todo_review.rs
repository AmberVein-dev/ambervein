use crate::cli_args_work::{ReviewAction, StageAction, TodoAction};
use crate::parsers::{
    format_todo_handoff_human, parse_cli_pin, parse_decision, parse_dispatch_mode, parse_priority,
    parse_review_lifecycle, parse_stage_status, parse_todo_status, print_out,
};
use ambervein_core::{
    ClaimTodoInput, ProjectStore, ReleaseTodoInput, TodoEvidenceItem, TodoEvidenceKind,
    TodoReviewExtensions, TodoReviewPin, TodoVerificationItem,
};
use anyhow::{bail, Result};

pub(crate) fn run_todo(store: &ProjectStore, action: TodoAction, json: bool) -> Result<()> {
    match action {
        TodoAction::List {
            project,
            status,
            stage,
        } => {
            let p = store.get_project(&project)?;
            let status_filter = status.as_deref().map(parse_todo_status).transpose()?;
            let filtered: Vec<_> = p
                .todos
                .into_iter()
                .filter(|t| status_filter.as_ref().is_none_or(|st| &t.status == st))
                .filter(|t| {
                    stage
                        .as_deref()
                        .is_none_or(|sid| t.stage_id.as_deref() == Some(sid))
                })
                .collect();
            print_out(&filtered, json)?;
        }
        TodoAction::Get { project, todo_id } => {
            let pkg = store.get_todo_handoff(&project, &todo_id)?;
            if json {
                print_out(&pkg, true)?;
            } else {
                println!("{}", format_todo_handoff_human(&pkg));
            }
        }
        TodoAction::Add {
            project,
            title,
            node,
            stage,
            priority,
            assignee,
            start,
            due,
            tags,
            context,
            commit,
            review_id,
            dispatch_mode,
            related_docs,
            verification_json,
            review_pins_json,
            pins,
            evidences_json,
            evidences,
        } => {
            let dm = dispatch_mode
                .as_deref()
                .map(parse_dispatch_mode)
                .transpose()?;
            let verification_matrix: Option<Vec<TodoVerificationItem>> = verification_json
                .map(|raw| {
                    serde_json::from_str(&raw)
                        .map_err(|e| anyhow::anyhow!("Invalid --verification-json: {}", e))
                })
                .transpose()?;
            let mut review_pins: Option<Vec<TodoReviewPin>> = review_pins_json
                .map(|raw| {
                    serde_json::from_str(&raw)
                        .map_err(|e| anyhow::anyhow!("Invalid --review-pins-json: {}", e))
                })
                .transpose()?;
            if !pins.is_empty() {
                let list = review_pins.get_or_insert_with(Vec::new);
                for spec in pins {
                    list.push(parse_cli_pin(&spec)?);
                }
            }
            let mut evidence_items: Option<Vec<TodoEvidenceItem>> = evidences_json
                .map(|raw| {
                    serde_json::from_str(&raw)
                        .map_err(|e| anyhow::anyhow!("Invalid --evidences-json: {}", e))
                })
                .transpose()?;
            if !evidences.is_empty() {
                let list = evidence_items.get_or_insert_with(Vec::new);
                for path in evidences {
                    list.push(TodoEvidenceItem {
                        id: String::new(),
                        path,
                        kind: TodoEvidenceKind::Other,
                        label: None,
                        created_at: String::new(),
                    });
                }
            }
            let item = store.add_todo_extended(
                &project,
                title,
                node,
                stage,
                parse_priority(&priority)?,
                assignee,
                start,
                due,
                tags,
                context,
                commit,
                review_id,
                dm,
                related_docs,
                TodoReviewExtensions {
                    verification_matrix,
                    review_pins,
                    evidences: evidence_items,
                    resolve_pin_ids: None,
                },
            )?;
            print_out(&item, json)?;
        }
        TodoAction::Update {
            project,
            todo_id,
            status,
            priority,
            assignee,
            title,
            node,
            start,
            due,
            stage,
            context,
            commit,
            review_id,
            dispatch_mode,
            worktree_branch,
            related_docs,
            clear_related_docs,
            tags,
            clear_tags,
            verification_json,
            clear_verification,
            review_pins_json,
            clear_pins,
            evidences_json,
            clear_evidences,
            resolve_pins,
            clear_start,
            clear_node,
            clear_due,
            clear_stage,
            clear_context,
            clear_commit,
            clear_review,
            clear_worktree_branch,
        } => {
            let node_opt = if clear_node {
                Some(None)
            } else {
                node.map(Some)
            };
            let start_opt = if clear_start {
                Some(None)
            } else {
                start.map(Some)
            };
            let due_opt = if clear_due { Some(None) } else { due.map(Some) };
            let stage_opt = if clear_stage {
                Some(None)
            } else {
                stage.map(Some)
            };
            let context_opt = if clear_context {
                Some(None)
            } else {
                context.map(Some)
            };
            let commit_opt = if clear_commit {
                Some(None)
            } else {
                commit.map(Some)
            };
            let review_opt = if clear_review {
                Some(None)
            } else {
                review_id.map(Some)
            };
            let dm_opt = dispatch_mode
                .as_deref()
                .map(parse_dispatch_mode)
                .transpose()?;
            let branch_opt = if clear_worktree_branch {
                Some(None)
            } else {
                worktree_branch.map(Some)
            };
            let related_docs_opt = if clear_related_docs {
                Some(Vec::new())
            } else {
                related_docs
            };
            let tags_opt = if clear_tags { Some(Vec::new()) } else { tags };
            let verification_opt: Option<Vec<TodoVerificationItem>> = if clear_verification {
                Some(Vec::new())
            } else {
                verification_json
                    .map(|raw| {
                        serde_json::from_str(&raw)
                            .map_err(|e| anyhow::anyhow!("Invalid --verification-json: {}", e))
                    })
                    .transpose()?
            };
            let pins_opt: Option<Vec<TodoReviewPin>> = if clear_pins {
                Some(Vec::new())
            } else {
                review_pins_json
                    .map(|raw| {
                        serde_json::from_str(&raw)
                            .map_err(|e| anyhow::anyhow!("Invalid --review-pins-json: {}", e))
                    })
                    .transpose()?
            };
            let evidences_opt: Option<Vec<TodoEvidenceItem>> = if clear_evidences {
                Some(Vec::new())
            } else {
                evidences_json
                    .map(|raw| {
                        serde_json::from_str(&raw)
                            .map_err(|e| anyhow::anyhow!("Invalid --evidences-json: {}", e))
                    })
                    .transpose()?
            };
            let resolve_pin_ids = if resolve_pins.is_empty() {
                None
            } else {
                Some(resolve_pins)
            };
            let item = store.update_todo_extended(
                &project,
                &todo_id,
                title,
                node_opt,
                status.as_deref().map(parse_todo_status).transpose()?,
                priority.as_deref().map(parse_priority).transpose()?,
                assignee,
                start_opt,
                due_opt,
                stage_opt,
                context_opt,
                commit_opt,
                review_opt,
                dm_opt,
                branch_opt,
                related_docs_opt,
                tags_opt,
                TodoReviewExtensions {
                    verification_matrix: verification_opt,
                    review_pins: pins_opt,
                    evidences: evidences_opt,
                    resolve_pin_ids,
                },
            )?;
            print_out(&item, json)?;
        }
        TodoAction::Claimable {
            project,
            agent,
            tag,
            exclude_conflicts,
        } => {
            let res = store.list_claimable_todos(
                &project,
                agent.as_deref(),
                tag.as_deref(),
                !exclude_conflicts,
            )?;
            print_out(&res, json)?;
        }
        TodoAction::Claim {
            project,
            todo_id,
            agent,
            branch,
            tag,
            allow_path_conflict,
            force,
        } => {
            let outcome = store.claim_todo(
                &project,
                ClaimTodoInput {
                    todo_id,
                    agent_label: agent,
                    worktree_branch: branch,
                    tag,
                    allow_path_conflict,
                    force,
                },
            )?;
            print_out(&outcome, json)?;
        }
        TodoAction::Release {
            project,
            todo_id,
            agent,
            context,
            force,
        } => {
            let item = store.release_todo(
                &project,
                ReleaseTodoInput {
                    todo_id,
                    agent_label: agent,
                    context,
                    force,
                },
            )?;
            print_out(&item, json)?;
        }
        TodoAction::Delete { project, todo_id } => {
            store.delete_todo(&project, &todo_id)?;
            print_out(&serde_json::json!({"ok": true}), json)?;
        }
    }
    Ok(())
}

pub(crate) fn run_stage(store: &ProjectStore, action: StageAction, json: bool) -> Result<()> {
    match action {
        StageAction::List { project } => {
            let p = store.get_project(&project)?;
            print_out(&p.stages, json)?;
        }
        StageAction::Add {
            project,
            name,
            status,
            progress,
            owner,
            start,
            due,
            color,
        } => {
            if let Some(p) = progress {
                if p > 100 {
                    bail!("Invalid progress {}: expected 0..=100", p);
                }
            }
            let st = store.upsert_stage(
                &project,
                None,
                Some(name),
                status.as_deref().map(parse_stage_status).transpose()?,
                owner,
                progress,
                start.map(Some),
                due.map(Some),
                color,
            )?;
            print_out(&st, json)?;
        }
        StageAction::Update {
            project,
            stage_id,
            name,
            status,
            progress,
            owner,
            start,
            due,
            color,
            clear_start,
            clear_due,
        } => {
            if let Some(p) = progress {
                if p > 100 {
                    bail!("Invalid progress {}: expected 0..=100", p);
                }
            }
            let start_opt = if clear_start {
                Some(None)
            } else {
                start.map(Some)
            };
            let due_opt = if clear_due { Some(None) } else { due.map(Some) };
            let st = store.upsert_stage(
                &project,
                Some(stage_id),
                name,
                status.as_deref().map(parse_stage_status).transpose()?,
                owner,
                progress,
                start_opt,
                due_opt,
                color,
            )?;
            print_out(&st, json)?;
        }
    }
    Ok(())
}

pub(crate) fn run_review(store: &ProjectStore, action: ReviewAction, json: bool) -> Result<()> {
    match action {
        ReviewAction::List { project, lifecycle } => {
            let p = store.get_project(&project)?;
            let lc_filter = lifecycle
                .as_deref()
                .map(parse_review_lifecycle)
                .transpose()?;
            let filtered: Vec<_> = p
                .reviews
                .into_iter()
                .filter(|r| lc_filter.is_none_or(|lc| r.lifecycle == lc))
                .collect();
            print_out(&filtered, json)?;
        }
        ReviewAction::Add {
            project,
            title,
            conclusion,
            stage,
            node,
            participants,
            decision,
            lifecycle,
            category,
            tag,
            commit_hash,
        } => {
            let rec = store.add_review(
                &project,
                title,
                stage,
                node,
                participants,
                conclusion,
                parse_decision(&decision)?,
                parse_review_lifecycle(&lifecycle)?,
                category,
                tag,
                commit_hash,
            )?;
            print_out(&rec, json)?;
        }
        ReviewAction::Update {
            project,
            review_id,
            category,
            tag,
            clear_tags,
            commit_hash,
            clear_commit,
            title,
            conclusion,
            decision,
            lifecycle,
        } => {
            let cat_update = category.map(|c| {
                let t = c.trim().to_string();
                if t.is_empty() {
                    None
                } else {
                    Some(t)
                }
            });
            let tags_update = if clear_tags {
                Some(Vec::new())
            } else if tag.is_empty() {
                None
            } else {
                Some(tag)
            };
            let commit_update = if clear_commit {
                Some(None)
            } else {
                commit_hash.map(|c| {
                    let t = c.trim().to_string();
                    if t.is_empty() {
                        None
                    } else {
                        Some(t)
                    }
                })
            };
            let decision_update = match decision {
                Some(d) => Some(parse_decision(&d)?),
                None => None,
            };
            let lifecycle_update = lifecycle
                .as_deref()
                .map(parse_review_lifecycle)
                .transpose()?;
            let rec = store.update_review_meta(
                &project,
                &review_id,
                cat_update,
                tags_update,
                commit_update,
                title,
                conclusion,
                decision_update,
                lifecycle_update,
            )?;
            print_out(&rec, json)?;
        }
    }
    Ok(())
}
