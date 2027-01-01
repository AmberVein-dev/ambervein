use super::{build_compact_hygiene_hint, opt_nullable_str, opt_str, req_str};
use crate::{parse_vein_layout, parse_vein_perspective};
use ambervein_core::{
    audit_project_doc_drift_with_snapshot, audit_project_guardrails_with_snapshot,
    compact_vein_match_result, evaluate_causal_vein, format_vein_detail_card,
    inspect_git_workspace_with_context, normalize_query_path_for_project,
    neural_cache_needs_rebuild, project_neural_slice,
    read_git_commit_diff, read_git_file_diff_with_options, read_git_log,
    read_hist_cache_with_swr_for_root,
    read_wt_cache_for_root, spawn_debounced_neural_rebuild_thread, AddCausalVeinInput,
    AddGuardrailInput, CausalVeinCrossLink, CausalVeinNode, ChangeActor, GuardrailAuditTarget,
    GuardrailOrigin, NeuralSliceOptions, NeuralTruthView, ProjectStore, SliceToolMode,
    UpdateCausalVeinInput, UpdateGuardrailInput, VeinFreshness, NEURAL_REBUILD_COOLDOWN_SECS,
};
use anyhow::Result;
use serde_json::{json, Value};
use std::path::Path;

pub(super) fn dispatch_guardrails_vein_or_git(
    store: &ProjectStore,
    name: &str,
    args: &Value,
) -> Result<Value> {
    let req_str = |k: &str| req_str(args, k);
    let opt_str = |k: &str| opt_str(args, k);
    let opt_nullable_str = |k: &str| opt_nullable_str(args, k);

    match name {
        "guardrail" => match req_str("action")?.as_str() {
            "list" => {
                let project = req_str("project")?;
                let scope = opt_str("scope");
                let keyword = opt_str("keyword");
                let format = opt_str("format").unwrap_or_else(|| "compact".to_string());
                let eval = store.list_guardrails(&project, scope.as_deref(), keyword.as_deref())?;
                match format.as_str() {
                    "full" => Ok(serde_json::to_value(eval)?),
                    "compact" => {
                        let compact_items: Vec<Value> = eval
                            .items
                            .iter()
                            .map(|v| {
                                let mut obj = json!({
                                    "id": v.guardrail.id,
                                    "path": v.guardrail.path,
                                    "origin": v.guardrail.origin,
                                    "freshness": v.freshness,
                                });
                                if let Some(sc) = &v.guardrail.scope {
                                    obj["scope"] = json!(sc);
                                }
                                if let Some(reason) = &v.stale_reason {
                                    obj["stale_reason"] = json!(reason);
                                }
                                if !v.guardrail.forbidden_patterns.is_empty() {
                                    obj["forbidden_patterns"] =
                                        json!(v.guardrail.forbidden_patterns);
                                }
                                if !v.guardrail.supersedes.is_empty() {
                                    obj["supersedes"] = json!(v.guardrail.supersedes);
                                }
                                obj
                            })
                            .collect();
                        Ok(json!({
                            "project_id": eval.project_id,
                            "project_name": eval.project_name,
                            "total_count": eval.total_count,
                            "matched_count": eval.matched_count,
                            "stale_count": eval.stale_count,
                            "expired_count": eval.expired_count,
                            "pending_proposal_count": eval.pending_proposal_count,
                            "soft_limit": eval.soft_limit,
                            "over_soft_limit": eval.over_soft_limit,
                            "ide_sync": eval.ide_sync,
                            "card_markdown": eval.card_markdown,
                            "items": compact_items
                        }))
                    }
                    other => anyhow::bail!(
                        "Invalid format '{}' for guardrail(action='list') (expected: compact | full)",
                        other
                    ),
                }
            }
            "add" => {
                let symbols: Vec<String> = match args.get("symbols") {
                    Some(Value::Array(arr)) => arr
                        .iter()
                        .filter_map(|v| v.as_str().map(|s| s.to_string()))
                        .collect(),
                    Some(Value::Null) | None => Vec::new(),
                    _ => anyhow::bail!("Invalid 'symbols': expected an array of strings"),
                };
                let forbidden_patterns: Vec<String> = match args.get("forbidden_patterns") {
                    Some(Value::Array(arr)) => arr
                        .iter()
                        .filter_map(|v| v.as_str().map(|s| s.to_string()))
                        .collect(),
                    Some(Value::Null) | None => Vec::new(),
                    _ => anyhow::bail!("Invalid 'forbidden_patterns': expected an array of strings"),
                };
                let supersedes: Vec<String> = match args.get("supersedes") {
                    Some(Value::Array(arr)) => arr
                        .iter()
                        .filter_map(|v| v.as_str().map(|s| s.to_string()))
                        .collect(),
                    Some(Value::Null) | None => Vec::new(),
                    _ => anyhow::bail!("Invalid 'supersedes': expected an array of strings"),
                };
                let (item, warning) = store.add_guardrail(
                    &req_str("project")?,
                    AddGuardrailInput {
                        title: req_str("title")?,
                        why_it_matters: req_str("why_it_matters")?,
                        path: req_str("path")?,
                        symbols,
                        scope: opt_str("scope"),
                        when_to_use: req_str("when_to_use")?,
                        anti_pattern: req_str("anti_pattern")?,
                        forbidden_patterns,
                        supersedes,
                    },
                    ChangeActor::Agent,
                )?;
                let mut val = serde_json::to_value(item)?;
                if let (Some(warn), Some(obj)) = (warning, val.as_object_mut()) {
                    obj.insert("warning".to_string(), json!(warn));
                }
                Ok(val)
            }
            "update" => {
                let symbols = match args.get("symbols") {
                    Some(Value::Array(arr)) => Some(
                        arr.iter()
                            .filter_map(|v| v.as_str().map(|s| s.to_string()))
                            .collect(),
                    ),
                    Some(Value::Null) => Some(Vec::new()),
                    None => None,
                    _ => anyhow::bail!("Invalid 'symbols': expected an array of strings"),
                };
                let forbidden_patterns = match args.get("forbidden_patterns") {
                    Some(Value::Array(arr)) => Some(
                        arr.iter()
                            .filter_map(|v| v.as_str().map(|s| s.to_string()))
                            .collect(),
                    ),
                    Some(Value::Null) => Some(Vec::new()),
                    None => None,
                    _ => anyhow::bail!("Invalid 'forbidden_patterns': expected an array of strings"),
                };
                let supersedes = match args.get("supersedes") {
                    Some(Value::Array(arr)) => Some(
                        arr.iter()
                            .filter_map(|v| v.as_str().map(|s| s.to_string()))
                            .collect(),
                    ),
                    Some(Value::Null) => Some(Vec::new()),
                    None => None,
                    _ => anyhow::bail!("Invalid 'supersedes': expected an array of strings"),
                };
                let scope = match args.get("scope") {
                    Some(Value::String(s)) if s.trim().is_empty() => Some(None),
                    Some(Value::String(s)) => Some(Some(s.clone())),
                    Some(Value::Null) => Some(None),
                    None => None,
                    _ => anyhow::bail!("Invalid 'scope': expected string"),
                };
                let updated = store.update_guardrail(
                    &req_str("project")?,
                    &req_str("guardrail_id")?,
                    UpdateGuardrailInput {
                        title: opt_str("title"),
                        why_it_matters: opt_str("why_it_matters"),
                        path: opt_str("path"),
                        symbols,
                        scope,
                        when_to_use: opt_str("when_to_use"),
                        anti_pattern: opt_str("anti_pattern"),
                        forbidden_patterns,
                        supersedes,
                    },
                    ChangeActor::Agent,
                )?;
                Ok(serde_json::to_value(updated)?)
            }
            "delete" => {
                store.delete_guardrail(
                    &req_str("project")?,
                    &req_str("guardrail_id")?,
                    ChangeActor::Agent,
                )?;
                Ok(json!({ "ok": true }))
            }
            "propose" => {
                let symbols: Vec<String> = match args.get("symbols") {
                    Some(Value::Array(arr)) => arr
                        .iter()
                        .filter_map(|v| v.as_str().map(|s| s.to_string()))
                        .collect(),
                    Some(Value::Null) | None => Vec::new(),
                    _ => anyhow::bail!("Invalid 'symbols': expected an array of strings"),
                };
                let forbidden_patterns: Vec<String> = match args.get("forbidden_patterns") {
                    Some(Value::Array(arr)) => arr
                        .iter()
                        .filter_map(|v| v.as_str().map(|s| s.to_string()))
                        .collect(),
                    Some(Value::Null) | None => Vec::new(),
                    _ => anyhow::bail!("Invalid 'forbidden_patterns': expected an array of strings"),
                };
                let supersedes: Vec<String> = match args.get("supersedes") {
                    Some(Value::Array(arr)) => arr
                        .iter()
                        .filter_map(|v| v.as_str().map(|s| s.to_string()))
                        .collect(),
                    Some(Value::Null) | None => Vec::new(),
                    _ => anyhow::bail!("Invalid 'supersedes': expected an array of strings"),
                };
                let proposal = store.propose_guardrail(
                    &req_str("project")?,
                    AddGuardrailInput {
                        title: req_str("title")?,
                        why_it_matters: req_str("why_it_matters")?,
                        path: req_str("path")?,
                        symbols,
                        scope: opt_str("scope"),
                        when_to_use: req_str("when_to_use")?,
                        anti_pattern: req_str("anti_pattern")?,
                        forbidden_patterns,
                        supersedes,
                    },
                    ChangeActor::Agent,
                    None,
                )?;
                Ok(serde_json::to_value(proposal)?)
            }
            "list_proposals" => {
                let include_decided = args
                    .get("include_decided")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let items = store.list_guardrail_proposals(&req_str("project")?, include_decided)?;
                Ok(json!({
                    "count": items.len(),
                    "items": items
                }))
            }
            "lock" | "approve" | "reject" | "resolve_collision" => anyhow::bail!(
                "Action '{}' is human-only and cannot be invoked via MCP; use the Desktop UI or local `ambervein-cli guardrail`.",
                req_str("action")?
            ),
            "sync_preview" => {
                let preview = store.preview_ide_guardrails_sync(&req_str("project")?, None)?;
                Ok(serde_json::to_value(preview)?)
            }
            "audit" => {
                let project_name = req_str("project")?;
                let staged = args.get("staged").and_then(|v| v.as_bool()).unwrap_or(false);
                let commit_hash = opt_str("commit_hash");
                let target = if commit_hash.is_some() {
                    GuardrailAuditTarget::Commit
                } else if staged {
                    GuardrailAuditTarget::Staged
                } else {
                    GuardrailAuditTarget::Workspace
                };
                let report =
                    store.audit_guardrails(&project_name, target, commit_hash.as_deref())?;
                let mut val = serde_json::to_value(report)?;
                if let Ok(proj) = store.get_project(&project_name) {
                    if let Some(obj) = val.as_object_mut() {
                        if let Some(hygiene) = build_compact_hygiene_hint(&proj) {
                            obj.insert("hygiene".to_string(), hygiene);
                        }
                        let eval = ambervein_core::evaluate_project_guardrails(&proj, None, None);
                        if eval.stale_count > 0 {
                            obj.insert("stale_guardrail_count".to_string(), json!(eval.stale_count));
                        }
                        let unconfirmed_draft_count = eval
                            .items
                            .iter()
                            .filter(|i| i.guardrail.origin == GuardrailOrigin::AiDiscovered)
                            .count();
                        if unconfirmed_draft_count > 0 {
                            obj.insert(
                                "unconfirmed_draft_count".to_string(),
                                json!(unconfirmed_draft_count),
                            );
                        }
                        if let Ok(pending) = store.list_guardrail_proposals(&project_name, false) {
                            if !pending.is_empty() {
                                obj.insert(
                                    "pending_proposal_count".to_string(),
                                    json!(pending.len()),
                                );
                            }
                        }
                    }
                }
                Ok(val)
            }
            "discover" => {
                let project_name = req_str("project")?;
                let limit = args
                    .get("limit")
                    .and_then(|v| v.as_u64())
                    .map(|n| usize::try_from(n).unwrap_or(usize::MAX));
                let include_guarded = args
                    .get("include_guarded")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let locale = opt_str("locale");
                let format = opt_str("format").unwrap_or_else(|| "full".to_string());
                let mut report = store.discover_guardrail_candidates(
                    &project_name,
                    limit,
                    include_guarded,
                    locale.as_deref(),
                )?;
                match format.as_str() {
                    "compact" => {
                        // Compact mode strictly strips verbose `ai_bootstrap_prompt`
                        report.ai_bootstrap_prompt.clear();
                        Ok(serde_json::to_value(report)?)
                    }
                    "full" => Ok(serde_json::to_value(report)?),
                    other => anyhow::bail!(
                        "Invalid format '{}' for guardrail(action='discover') (expected: compact | full)",
                        other
                    ),
                }
            }
            other => anyhow::bail!(
                "Invalid action '{}' for guardrail (expected: list | add | update | delete | propose | list_proposals | sync_preview | audit | discover)",
                other
            ),
        },
        "vein" => match req_str("action")?.as_str() {
            "list" => {
                let project = req_str("project")?;
                let format = opt_str("format").unwrap_or_else(|| "compact".to_string());
                let perspective_filter = opt_str("perspective")
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(parse_vein_perspective)
                    .transpose()?;
                let mut eval = store.list_causal_veins(&project)?;
                if let Some(p) = perspective_filter {
                    eval.items.retain(|v| v.vein.perspective == Some(p));
                    eval.total_count = eval.items.len();
                    eval.stale_count = eval
                        .items
                        .iter()
                        .filter(|v| v.freshness == VeinFreshness::Stale)
                        .count();
                }
                match format.as_str() {
                    "full" => Ok(serde_json::to_value(eval)?),
                    "compact" => {
                        let compact_items: Vec<Value> = eval
                            .items
                            .iter()
                            .map(|v| {
                                let mut obj = json!({
                                    "id": v.vein.id,
                                    "title": v.vein.title,
                                    "layout": v.vein.layout,
                                    "freshness": v.freshness,
                                    "stale_paths": v.stale_paths,
                                    "total_nodes": v.total_nodes,
                                    "pin_to_ide_rules": v.vein.pin_to_ide_rules,
                                    "l1_line": v.l1_line,
                                });
                                if let Some(p) = v.vein.perspective {
                                    obj["perspective"] = json!(p);
                                }
                                if !v.stale_symbols.is_empty() {
                                    obj["stale_symbols"] = json!(v.stale_symbols);
                                }
                                if !v.drift_items.is_empty() {
                                    obj["drift_items"] = json!(v.drift_items);
                                }
                                obj
                            })
                            .collect();
                        Ok(json!({
                            "project_id": eval.project_id,
                            "project_name": eval.project_name,
                            "total_count": eval.total_count,
                            "stale_count": eval.stale_count,
                            "items": compact_items
                        }))
                    }
                    other => anyhow::bail!(
                        "Invalid format '{}' for vein(action='list') (expected: compact | full)",
                        other
                    ),
                }
            }
            "get" => {
                let proj = store.get_project(&req_str("project")?)?;
                let vein_id = req_str("vein_id")?;
                let vein = proj
                    .causal_veins
                    .iter()
                    .find(|v| v.id == vein_id)
                    .ok_or_else(|| anyhow::anyhow!("CausalVein not found: {}", vein_id))?;
                let view = evaluate_causal_vein(&proj, vein);
                let card_markdown = format_vein_detail_card(&proj, vein);
                let mut val = serde_json::to_value(view)?;
                if let Some(obj) = val.as_object_mut() {
                    obj.insert("card_markdown".to_string(), json!(card_markdown));
                }
                Ok(val)
            }
            "add" => {
                let layout = parse_vein_layout(&req_str("layout")?)?;
                let perspective = opt_str("perspective")
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(parse_vein_perspective)
                    .transpose()?;
                let spine_val = args
                    .get("spine")
                    .ok_or_else(|| anyhow::anyhow!("Missing required argument: spine"))?;
                let spine: Vec<CausalVeinNode> = serde_json::from_value(spine_val.clone())
                    .map_err(|e| anyhow::anyhow!("Invalid 'spine' array: {}", e))?;
                let cross_links: Vec<CausalVeinCrossLink> = match args.get("cross_links") {
                    None | Some(Value::Null) => Vec::new(),
                    Some(v) => serde_json::from_value(v.clone())
                        .map_err(|e| anyhow::anyhow!("Invalid 'cross_links' array: {}", e))?,
                };
                let pin_to_ide_rules = args
                    .get("pin_to_ide_rules")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                let vein = store.add_causal_vein(
                    &req_str("project")?,
                    AddCausalVeinInput {
                        title: req_str("title")?,
                        title_alias: opt_str("title_alias"),
                        rationale: opt_str("rationale").unwrap_or_default(),
                        rationale_alias: opt_str("rationale_alias"),
                        layout,
                        perspective,
                        spine,
                        cross_links,
                        color: opt_str("color"),
                        pin_to_ide_rules,
                    },
                    ChangeActor::Agent,
                )?;
                Ok(serde_json::to_value(vein)?)
            }
            "update" => {
                let layout = opt_str("layout")
                    .as_deref()
                    .map(parse_vein_layout)
                    .transpose()?;
                let perspective = match opt_nullable_str("perspective") {
                    None => None,
                    Some(None) => Some(None),
                    Some(Some(raw)) => Some(Some(parse_vein_perspective(&raw)?)),
                };
                let spine: Option<Vec<CausalVeinNode>> = match args.get("spine") {
                    None => None,
                    Some(v) => Some(
                        serde_json::from_value(v.clone())
                            .map_err(|e| anyhow::anyhow!("Invalid 'spine' array: {}", e))?,
                    ),
                };
                let cross_links: Option<Vec<CausalVeinCrossLink>> = match args.get("cross_links") {
                    None => None,
                    Some(Value::Null) => Some(Vec::new()),
                    Some(v) => Some(
                        serde_json::from_value(v.clone())
                            .map_err(|e| anyhow::anyhow!("Invalid 'cross_links' array: {}", e))?,
                    ),
                };
                let pin_to_ide_rules = match args.get("pin_to_ide_rules") {
                    None | Some(Value::Null) => None,
                    Some(Value::Bool(b)) => Some(*b),
                    _ => anyhow::bail!("Invalid 'pin_to_ide_rules': expected boolean"),
                };
                let updated = store.update_causal_vein(
                    &req_str("project")?,
                    &req_str("vein_id")?,
                    UpdateCausalVeinInput {
                        title: opt_str("title"),
                        title_alias: opt_nullable_str("title_alias"),
                        rationale: opt_str("rationale"),
                        rationale_alias: opt_nullable_str("rationale_alias"),
                        layout,
                        perspective,
                        spine,
                        cross_links,
                        color: opt_nullable_str("color"),
                        pin_to_ide_rules,
                    },
                    ChangeActor::Agent,
                )?;
                Ok(serde_json::to_value(updated)?)
            }
            "delete" => {
                store.delete_causal_vein(
                    &req_str("project")?,
                    &req_str("vein_id")?,
                    ChangeActor::Agent,
                )?;
                Ok(json!({ "ok": true }))
            }
            "match" => {
                let project_name = req_str("project")?;
                let query_path = req_str("path")?;
                let max_chars = args
                    .get("max_chars")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(2400) as usize;
                let format = opt_str("format").unwrap_or_else(|| "compact".to_string());
                let include_item_cards = match format.as_str() {
                    "compact" => false,
                    "full" => true,
                    other => anyhow::bail!(
                        "Invalid format '{}' for vein(action='match') (expected: compact | full)",
                        other
                    ),
                };
                let mut res = store.match_causal_veins(&project_name, &query_path)?;
                compact_vein_match_result(&mut res, max_chars, include_item_cards);

                // Project identical single-source-of-truth `NeuralSliceIR` from live `.ambervein/`
                // truth + optional OS-cached offline graph (`slice_hash` matches CLI & future X-Ray).
                let mut val = serde_json::to_value(&res)?;
                if let Ok(proj) = store.get_project(&project_name) {
                    let seed_norm = normalize_query_path_for_project(&proj, &query_path);
                    if !seed_norm.is_empty() {
                        let root = Path::new(&proj.root_path);
                        let wt = read_wt_cache_for_root(root);
                        let hist_read = read_hist_cache_with_swr_for_root(root);
                        let hist_stale_head = hist_read.as_ref().is_some_and(|r| r.stale_head);
                        let should_rebuild =
                            neural_cache_needs_rebuild(root, wt.is_some(), hist_read.as_ref());
                        let hist = hist_read.map(|r| r.cache);
                        let truth = NeuralTruthView::from_project(&proj);
                        let mut opts = NeuralSliceOptions::new(seed_norm, SliceToolMode::Auto);
                        opts.apply_silence_gate = false;
                        opts.hist_stale_head = hist_stale_head;
                        let slice =
                            project_neural_slice(&truth, wt.as_ref(), hist.as_ref(), &opts);
                        if should_rebuild {
                            spawn_debounced_neural_rebuild_thread(
                                root.to_path_buf(),
                                proj.ignore_patterns.clone(),
                                NEURAL_REBUILD_COOLDOWN_SECS,
                            );
                        }
                        if let Some(obj) = val.as_object_mut() {
                            let slice_val = if include_item_cards {
                                serde_json::to_value(&slice)?
                            } else {
                                let mut compact = json!({
                                    "seed_path": slice.seed_path,
                                    "active_lens": slice.active_lens,
                                    "coverage": slice.coverage,
                                    "estimated_tokens": slice.estimated_tokens,
                                    "slice_hash": slice.slice_hash,
                                    "silence_gate": slice.silence_gate,
                                    "telegram_preview": slice.telegram_preview,
                                });
                                if slice.stale_head {
                                    if let Some(m) = compact.as_object_mut() {
                                        m.insert("stale_head".to_string(), json!(true));
                                    }
                                }
                                compact
                            };
                            obj.insert("neural_slice".to_string(), slice_val);
                        }
                    }
                }
                Ok(val)
            }
            "impact" => {
                let mut paths: Vec<String> = match args.get("paths") {
                    None | Some(Value::Null) => Vec::new(),
                    Some(Value::Array(arr)) => {
                        let mut out = Vec::with_capacity(arr.len());
                        for item in arr {
                            let s = item
                                .as_str()
                                .ok_or_else(|| {
                                    anyhow::anyhow!("Invalid 'paths' entry: expected string")
                                })?
                                .trim();
                            if !s.is_empty() {
                                out.push(s.to_string());
                            }
                        }
                        out
                    }
                    _ => anyhow::bail!("Invalid 'paths': expected array of strings"),
                };
                if paths.is_empty() {
                    if let Some(single) = opt_str("path") {
                        paths.push(single);
                    }
                }
                if paths.is_empty() {
                    anyhow::bail!(
                        "Missing required argument: 'paths' (non-empty array of seed paths) or 'path'"
                    );
                }
                let max_hops = match args.get("max_hops") {
                    None | Some(Value::Null) => 2u8,
                    Some(v) => {
                        let n = v.as_u64().ok_or_else(|| {
                            anyhow::anyhow!("Invalid 'max_hops': expected positive integer (1 or 2)")
                        })?;
                        n.min(u8::MAX as u64) as u8
                    }
                };
                let report =
                    store.compute_impact_radius(&req_str("project")?, &paths, max_hops)?;
                Ok(serde_json::to_value(report)?)
            }
            other => anyhow::bail!(
                "Invalid action '{}' for vein (expected: list | get | add | update | delete | match | impact)",
                other
            ),
        },
        "git" => match req_str("action")?.as_str() {
            "status" => {
                let project = store.get_project(&req_str("project")?)?;
                let (snap, repo_ctx) = inspect_git_workspace_with_context(&project);
                let mut val = serde_json::to_value(&snap)?;
                let mut doc_drift = Vec::new();
                if snap.is_git_repo && !project.arch_guardrails.is_empty() {
                    if let Ok(report) = audit_project_guardrails_with_snapshot(
                        &project,
                        &snap,
                        repo_ctx.as_ref(),
                    ) {
                        doc_drift = report.doc_drift_advisories;
                        if let Some(obj) = val.as_object_mut() {
                            obj.insert(
                                "guardrail_audit".to_string(),
                                serde_json::to_value(report.summary)?,
                            );
                        }
                    }
                } else if snap.is_git_repo && !snap.files.is_empty() {
                    if let Ok(advisories) = audit_project_doc_drift_with_snapshot(
                        &project,
                        &snap,
                        repo_ctx.as_ref(),
                    ) {
                        doc_drift = advisories;
                    }
                }
                if !doc_drift.is_empty() {
                    if let Some(obj) = val.as_object_mut() {
                        obj.insert(
                            "doc_drift_advisories".to_string(),
                            serde_json::to_value(doc_drift)?,
                        );
                    }
                }
                if let Some(hygiene) = build_compact_hygiene_hint(&project) {
                    if let Some(obj) = val.as_object_mut() {
                        obj.insert("hygiene".to_string(), hygiene);
                    }
                }
                Ok(val)
            }
            "file_diff" => {
                let project = store.get_project(&req_str("project")?)?;
                let commit_hash = opt_str("commit_hash");
                let limit = args
                    .get("limit")
                    .and_then(|v| v.as_u64())
                    .map(|n| usize::try_from(n).unwrap_or(usize::MAX));
                let diff = read_git_file_diff_with_options(
                    &project,
                    &req_str("path")?,
                    commit_hash.as_deref(),
                    limit,
                )?;
                Ok(serde_json::to_value(diff)?)
            }
            "log" => {
                let project = store.get_project(&req_str("project")?)?;
                let limit = args
                    .get("limit")
                    .and_then(|v| v.as_u64())
                    .map(|n| usize::try_from(n).unwrap_or(usize::MAX));
                let log = read_git_log(&project, limit);
                Ok(serde_json::to_value(log)?)
            }
            "commit_diff" => {
                let project = store.get_project(&req_str("project")?)?;
                let diff = read_git_commit_diff(&project, &req_str("commit_hash")?)?;
                Ok(serde_json::to_value(diff)?)
            }
            other => anyhow::bail!(
                "Invalid action '{}' for git (expected: status | file_diff | log | commit_diff)",
                other
            ),
        },
        _ => anyhow::bail!("Unknown tool: {}", name),
    }
}
