mod dispatch_guardrails_vein;
mod dispatch_todo_review;
mod schema;
#[cfg(test)]
mod tests;

use schema::tool_definitions;

pub(super) fn req_str(args: &Value, k: &str) -> Result<String> {
    args.get(k)
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .ok_or_else(|| anyhow::anyhow!("Missing required argument: {}", k))
}

pub(super) fn opt_str(args: &Value, k: &str) -> Option<String> {
    args.get(k).and_then(|v| v.as_str()).map(|s| s.to_string())
}

pub(super) fn opt_nullable_str(args: &Value, k: &str) -> Option<Option<String>> {
    args.get(k).map(|v| {
        v.as_str()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    })
}

pub(super) fn opt_str_vec(args: &Value, k: &str) -> Vec<String> {
    args.get(k)
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default()
}

use crate::{parse_stage_status, parse_triage};
use ambervein_core::{
    audit_project_hygiene, build_cold_start_canvas_sop_for_locale,
    evaluate_stage_done_link_hints, read_current_branch_name, read_file_preview,
    scan_project_tree_with_locale, scanner::normalize_rel, ChangeActor, ConvergeLineState,
    LinkKind, NodeRole, ProjectStore, StageStatus, TodoStatus,
};
use anyhow::Result;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{self, BufRead, Write};
use std::path::Path;

#[derive(Debug, Default, Clone)]
struct McpSession {
    client_name: Option<String>,
    claimed_labels: HashMap<String, String>,
}

const MAX_MCP_LINE_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
enum BoundedLine {
    Eof,
    Line(String),
    TooLong,
}

fn read_bounded_jsonrpc_line<R: BufRead>(
    reader: &mut R,
    max_bytes: usize,
) -> io::Result<BoundedLine> {
    let mut buf: Vec<u8> = Vec::new();
    let mut exceeded = false;

    loop {
        let available = match reader.fill_buf() {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if available.is_empty() {
            if exceeded {
                return Ok(BoundedLine::TooLong);
            }
            if buf.is_empty() {
                return Ok(BoundedLine::Eof);
            }
            break;
        }

        let newline_pos = available.iter().position(|&b| b == b'\n');
        let consume_len = newline_pos.map_or(available.len(), |pos| pos + 1);

        if !exceeded {
            let chunk = &available[..consume_len];
            if buf.len().saturating_add(chunk.len()) > max_bytes {
                exceeded = true;
                buf.clear();
                buf.shrink_to_fit();
            } else {
                buf.extend_from_slice(chunk);
            }
        }

        reader.consume(consume_len);
        if newline_pos.is_some() {
            if exceeded {
                return Ok(BoundedLine::TooLong);
            }
            break;
        }
    }

    if buf.ends_with(b"\n") {
        buf.pop();
    }
    if buf.ends_with(b"\r") {
        buf.pop();
    }
    let line = String::from_utf8(buf)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    Ok(BoundedLine::Line(line))
}

pub fn run_mcp_server(store: &ProjectStore) -> Result<()> {
    let stdin = io::stdin();
    let mut reader = stdin.lock();
    let mut stdout = io::stdout();
    let mut session = McpSession::default();

    loop {
        match read_bounded_jsonrpc_line(&mut reader, MAX_MCP_LINE_BYTES)? {
            BoundedLine::Eof => break,
            BoundedLine::TooLong => {
                let err_resp = json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": {
                        "code": -32600,
                        "message": format!("Invalid Request: JSON-RPC line exceeds {} bytes limit", MAX_MCP_LINE_BYTES)
                    }
                });
                writeln!(stdout, "{}", err_resp)?;
                stdout.flush()?;
            }
            BoundedLine::Line(line) => {
                if let Some(response) =
                    handle_jsonrpc_line_with_session(store, &mut session, &line)?
                {
                    writeln!(stdout, "{}", response)?;
                    stdout.flush()?;
                }
            }
        }
    }

    Ok(())
}

#[allow(dead_code)]
fn handle_jsonrpc_line(store: &ProjectStore, line: &str) -> Result<Option<Value>> {
    let mut session = McpSession::default();
    handle_jsonrpc_line_with_session(store, &mut session, line)
}

fn handle_jsonrpc_line_with_session(
    store: &ProjectStore,
    session: &mut McpSession,
    line: &str,
) -> Result<Option<Value>> {
    let trimmed = line.trim().trim_start_matches('\u{FEFF}');
    if trimmed.is_empty() {
        return Ok(None);
    }
    let req: Value = match serde_json::from_str(trimmed) {
        Ok(v) => v,
        Err(e) => {
            return Ok(Some(json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": { "code": -32700, "message": format!("Parse error: {}", e) }
            })));
        }
    };

    if !req.is_object() {
        return Ok(Some(json!({
            "jsonrpc": "2.0",
            "id": Value::Null,
            "error": { "code": -32600, "message": "Invalid Request: expected JSON object" }
        })));
    }

    let id = req.get("id").cloned();
    let method = req.get("method").and_then(|m| m.as_str()).unwrap_or("");
    let params = req.get("params").cloned().unwrap_or_else(|| json!({}));

    // Notifications have no id and expect no reply
    if id.is_none() || method == "notifications/initialized" {
        return Ok(None);
    }

    let response = match method {
        "initialize" => {
            if let Some(cn) = params
                .get("clientInfo")
                .and_then(|ci| ci.get("name"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                session.client_name = Some(cn.to_string());
            }
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "protocolVersion": "2024-11-05",
                    "capabilities": { "tools": {} },
                    "serverInfo": {
                        "name": "ambervein-mcp",
                        "version": env!("CARGO_PKG_VERSION")
                    }
                }
            })
        }
        "ping" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {}
        }),
        "tools/list" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": { "tools": tool_definitions() }
        }),
        "tools/call" => {
            let tool_name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            match dispatch_tool_with_session(store, session, tool_name, &args) {
                Ok(payload) => json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "content": [{
                            "type": "text",
                            "text": serde_json::to_string(&payload)?
                        }]
                    }
                }),
                Err(err) => json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "isError": true,
                        "content": [{
                            "type": "text",
                            "text": format!("Tool error: {}", err)
                        }]
                    }
                }),
            }
        }
        _ => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {
                "code": -32601,
                "message": format!("Method not found: {}", method)
            }
        }),
    };

    Ok(Some(response))
}

fn is_cold_start_canvas(project: &ambervein_core::Project) -> bool {
    project.node_aliases.len() <= 2
        && project.node_links.is_empty()
        && project.causal_veins.is_empty()
}

fn review_to_brief(r: &ambervein_core::ReviewRecord) -> Value {
    json!({
        "id": r.id,
        "title": r.title,
        "decision": r.decision,
        "lifecycle": r.lifecycle,
        "category": r.category,
        "tags": r.tags,
        "node_path": r.node_path,
        "stage_id": r.stage_id,
        "commit_hash": r.commit_hash,
        "created_at": r.created_at,
        "updated_at": r.updated_at,
    })
}

fn build_compact_hygiene_hint(project: &ambervein_core::Project) -> Option<Value> {
    let report = audit_project_hygiene(project);
    if !report.root_exists || report.summary.total_issues == 0 {
        return None;
    }
    let sample_issues: Vec<Value> = report
        .issues
        .iter()
        .take(5)
        .map(|it| {
            let mut obj = json!({
                "category": it.category,
                "path": it.path,
                "reason": it.reason,
                "auto_cleanable": it.auto_cleanable,
            });
            if let Some(ref lbl) = it.label {
                obj["label"] = json!(lbl);
            }
            if let Some(rec) = it.recommended_action {
                obj["recommended_action"] = json!(rec);
            }
            obj
        })
        .collect();
    Some(json!({
        "summary": report.summary,
        "sample_issues": sample_issues,
        "truncated": report.issues.len() > 5,
        "hint": "Call project(action='doctor') for full list or project(action='purge_orphans') to safely clean orphan logical metadata."
    }))
}

fn infer_agent_label(
    store: &ProjectStore,
    project: &str,
    explicit_label: Option<&str>,
    explicit_branch: Option<&str>,
    session: &McpSession,
) -> String {
    if let Some(lbl) = explicit_label.map(str::trim).filter(|s| !s.is_empty()) {
        return lbl.to_string();
    }
    if let Some(ref client) = session.client_name {
        let branch = explicit_branch
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| {
                store
                    .get_project(project)
                    .ok()
                    .and_then(|p| read_current_branch_name(Path::new(&p.root_path)))
            });
        if let Some(b) = branch {
            return format!("{}@{}", client, b);
        }
        return client.clone();
    }
    "AI-Agent".to_string()
}

#[allow(dead_code)]
fn dispatch_tool(store: &ProjectStore, name: &str, args: &Value) -> Result<Value> {
    let mut session = McpSession::default();
    dispatch_tool_with_session(store, &mut session, name, args)
}

fn dispatch_tool_with_session(
    store: &ProjectStore,
    session: &mut McpSession,
    name: &str,
    args: &Value,
) -> Result<Value> {
    let req_str = |k: &str| req_str(args, k);
    let opt_str = |k: &str| opt_str(args, k);
    let opt_nullable_str = |k: &str| opt_nullable_str(args, k);
    let opt_progress = || -> Result<Option<u8>> {
        match args.get("progress") {
            None | Some(Value::Null) => Ok(None),
            Some(v) => {
                let n = v.as_u64().ok_or_else(|| {
                    anyhow::anyhow!("Argument 'progress' must be an integer between 0 and 100")
                })?;
                if n > 100 {
                    anyhow::bail!(
                        "Invalid progress {}: expected an integer between 0 and 100",
                        n
                    );
                }
                Ok(Some(n as u8))
            }
        }
    };

    match name {
        "project" => match req_str("action")?.as_str() {
            "list" => Ok(serde_json::to_value(store.list_summaries())?),
            "get" => {
                let proj = store.get_project(&req_str("project")?)?;
                let mode = match args.get("mode") {
                    None | Some(Value::Null) => "compact".to_string(),
                    Some(Value::String(s)) => match s.trim() {
                        "compact" => "compact".to_string(),
                        "full" => "full".to_string(),
                        other => anyhow::bail!(
                            "Invalid mode '{}' for project(action='get') (expected: compact | full)",
                            other
                        ),
                    },
                    Some(_) => anyhow::bail!(
                        "Invalid 'mode' for project(action='get'): expected string ('compact' | 'full')"
                    ),
                };
                let is_compact = mode == "compact";
                let include_review_bodies = args
                    .get("include_review_bodies")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let default_reviews_limit = if is_compact { 10 } else { 20 };
                let reviews_limit = args
                    .get("reviews_limit")
                    .and_then(|v| v.as_u64())
                    .map(|n| n as usize)
                    .unwrap_or(default_reviews_limit);
                let total_reviews = proj.reviews.len();
                let slice = if reviews_limit == 0 || reviews_limit >= total_reviews {
                    &proj.reviews[..]
                } else {
                    &proj.reviews[..reviews_limit]
                };
                let reviews_val = if include_review_bodies {
                    serde_json::to_value(slice)?
                } else {
                    Value::Array(slice.iter().map(review_to_brief).collect())
                };
                let mut val = serde_json::to_value(&proj)?;
                if let Some(obj) = val.as_object_mut() {
                    obj.insert("mode".to_string(), json!(mode));
                    obj.insert("reviews".to_string(), reviews_val);
                    obj.insert("reviews_total".to_string(), json!(total_reviews));
                    obj.insert(
                        "reviews_truncated".to_string(),
                        json!(slice.len() < total_reviews),
                    );
                    obj.insert(
                        "review_bodies_omitted".to_string(),
                        json!(!include_review_bodies && !slice.is_empty()),
                    );
                    if is_compact {
                        let todo_total_count = proj.todos.len();
                        let active_todos: Vec<&ambervein_core::TodoItem> = proj
                            .todos
                            .iter()
                            .filter(|t| t.status != TodoStatus::Done)
                            .collect();
                        let todo_done_count = todo_total_count - active_todos.len();
                        obj.insert("todos".to_string(), serde_json::to_value(active_todos)?);
                        obj.insert("todo_total_count".to_string(), json!(todo_total_count));
                        obj.insert("todo_done_count".to_string(), json!(todo_done_count));
                        obj.insert(
                            "todos_done_omitted".to_string(),
                            json!(todo_done_count > 0),
                        );

                        const COMPACT_OMITTED_FIELDS: &[&str] = &[
                            "node_aliases",
                            "node_notes",
                            "node_links",
                            "node_orders",
                            "node_stage_links",
                            "arch_guardrails",
                            "causal_veins",
                            "guardrail_changelog",
                        ];
                        for field in COMPACT_OMITTED_FIELDS {
                            obj.remove(*field);
                        }
                        obj.insert(
                            "node_aliases_count".to_string(),
                            json!(proj.node_aliases.len()),
                        );
                        obj.insert("node_notes_count".to_string(), json!(proj.node_notes.len()));
                        obj.insert("node_links_count".to_string(), json!(proj.node_links.len()));
                        obj.insert(
                            "node_orders_count".to_string(),
                            json!(proj.node_orders.len()),
                        );
                        obj.insert(
                            "node_stage_links_count".to_string(),
                            json!(proj.node_stage_links.len()),
                        );
                        obj.insert(
                            "arch_guardrails_count".to_string(),
                            json!(proj.arch_guardrails.len()),
                        );
                        obj.insert(
                            "causal_veins_count".to_string(),
                            json!(proj.causal_veins.len()),
                        );
                        obj.insert(
                            "guardrail_changelog_count".to_string(),
                            json!(proj.guardrail_changelog.len()),
                        );
                        obj.insert("omitted_fields".to_string(), json!(COMPACT_OMITTED_FIELDS));
                    }
                    if is_cold_start_canvas(&proj) {
                        obj.insert(
                            "cold_start_canvas_sop".to_string(),
                            json!(build_cold_start_canvas_sop_for_locale(
                                proj.alias_language.as_deref()
                            )),
                        );
                    }
                }
                Ok(val)
            }
            "create" => {
                let p = store.create_project_with_options(
                    req_str("name")?,
                    req_str("root_path")?,
                    opt_str("template_id").unwrap_or_else(|| "software_dev".to_string()),
                    opt_str("description").unwrap_or_default(),
                    opt_str("locale").as_deref(),
                    opt_str("alias_language"),
                )?;
                Ok(serde_json::to_value(p)?)
            }
            "set_settings" => {
                let alias_language = opt_nullable_str("alias_language");
                let updated =
                    store.update_project_settings(&req_str("project")?, alias_language)?;
                Ok(json!({
                    "ok": true,
                    "project_id": updated.id,
                    "alias_language": updated.alias_language,
                }))
            }
            "scan" => {
                let proj = store.get_project(&req_str("project")?)?;
                let depth =
                    (args.get("depth").and_then(|v| v.as_u64()).unwrap_or(5) as usize).min(10);
                let res =
                    scan_project_tree_with_locale(&proj, depth, proj.alias_language.as_deref())?;
                let mut val = serde_json::to_value(res)?;
                if is_cold_start_canvas(&proj) {
                    if let Some(obj) = val.as_object_mut() {
                        obj.insert(
                            "cold_start_canvas_sop".to_string(),
                            json!(build_cold_start_canvas_sop_for_locale(
                                proj.alias_language.as_deref()
                            )),
                        );
                    }
                }
                Ok(val)
            }
            "read_file" => {
                let proj = store.get_project(&req_str("project")?)?;
                let preview = read_file_preview(&proj, &req_str("path")?)?;
                Ok(serde_json::to_value(preview)?)
            }
            "doctor" => {
                let report = store.audit_project_hygiene(&req_str("project")?)?;
                Ok(serde_json::to_value(report)?)
            }
            "purge_orphans" => {
                let res = store.purge_project_orphans(&req_str("project")?)?;
                Ok(serde_json::to_value(res)?)
            }
            other => anyhow::bail!(
                "Invalid action '{}' for project (expected: list | get | create | set_settings | scan | read_file | doctor | purge_orphans)",
                other
            ),
        },
        "stage" => match req_str("action")?.as_str() {
            "add" => {
                let status = opt_str("status")
                    .as_deref()
                    .map(parse_stage_status)
                    .transpose()?;
                let st = store.upsert_stage(
                    &req_str("project")?,
                    None,
                    Some(req_str("name")?),
                    status,
                    opt_str("owner"),
                    opt_progress()?,
                    opt_nullable_str("start_date"),
                    opt_nullable_str("due_date"),
                    opt_str("color"),
                )?;
                Ok(serde_json::to_value(st)?)
            }
            "update" => {
                let project = req_str("project")?;
                let status = opt_str("status")
                    .as_deref()
                    .map(parse_stage_status)
                    .transpose()?;
                let transitioned_to_done = matches!(status, Some(StageStatus::Done));
                let st = store.upsert_stage(
                    &project,
                    Some(req_str("stage_id")?),
                    opt_str("name"),
                    status,
                    opt_str("owner"),
                    opt_progress()?,
                    opt_nullable_str("start_date"),
                    opt_nullable_str("due_date"),
                    opt_str("color"),
                )?;
                let mut val = serde_json::to_value(&st)?;
                if transitioned_to_done {
                    if let Ok(proj) = store.get_project(&project) {
                        let link_hints = evaluate_stage_done_link_hints(&proj, &st.id);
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
            other => anyhow::bail!(
                "Invalid action '{}' for stage (expected: add | update)",
                other
            ),
        },
        "canvas" => match req_str("action")?.as_str() {
            "set_aliases" => {
                let arr = args
                    .get("entries")
                    .and_then(|v| v.as_array())
                    .ok_or_else(|| anyhow::anyhow!("Missing required 'entries' array"))?;
                let mut map: HashMap<String, String> = HashMap::with_capacity(arr.len());
                for item in arr {
                    let node_path = item
                        .get("node_path")
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| {
                            anyhow::anyhow!("Each entry must have string 'node_path'")
                        })?;
                    let alias = item.get("alias").and_then(|v| v.as_str()).unwrap_or("");
                    map.insert(node_path.to_string(), alias.to_string());
                }
                let count = store.set_node_aliases_batch_for_actor(
                    &req_str("project")?,
                    map,
                    ChangeActor::Agent,
                )?;
                Ok(json!({ "updated": count }))
            }
            "upsert_node" => {
                let project = req_str("project")?;
                let parsed_role = if args.get("role").is_some() {
                    Some(match opt_str("role").as_deref().map(str::trim) {
                        None | Some("") | Some("normal") => None,
                        Some(raw) => Some(NodeRole::parse_opt(raw).ok_or_else(|| {
                            anyhow::anyhow!(
                                "Invalid role '{}' (expected: normal | converge | blocker)",
                                raw
                            )
                        })?),
                    })
                } else {
                    None
                };

                let mut created_node: Option<ambervein_core::VirtualNode> = None;
                let mut matched_virtual = false;
                let mut updated: Vec<&str> = Vec::new();

                // Resolve target node_path: either create/reuse a virtual node (`name` provided)
                // or target an existing path (`node_path` provided).
                let target_path = if let Some(name) =
                    opt_str("name").map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
                {
                    let role_opt = parsed_role.flatten();
                    let parent_path = if role_opt == Some(NodeRole::Converge) {
                        String::new()
                    } else {
                        normalize_rel(&opt_str("parent_path").unwrap_or_default())
                    };
                    let clean_name = name.trim().replace(['/', '\\'], "_");
                    let candidate_id = if parent_path.is_empty() {
                        normalize_rel(&clean_name)
                    } else {
                        normalize_rel(&format!("{}/{}", parent_path, clean_name))
                    };
                    let proj = store.get_project(&project)?;
                    let already_virtual = proj.virtual_nodes.iter().any(|v| v.id == candidate_id);
                    if !already_virtual {
                        let is_dir = args.get("is_dir").and_then(|v| v.as_bool()).unwrap_or(false);
                        let vn = store.add_canvas_node(
                            &project,
                            &parent_path,
                            &name,
                            opt_str("display_name"),
                            is_dir,
                            role_opt,
                            ChangeActor::Agent,
                        )?;
                        let id = vn.id.clone();
                        created_node = Some(vn);
                        id
                    } else {
                        matched_virtual = true;
                        if let Some(disp) = opt_str("display_name") {
                            store.set_node_alias_for_actor(
                                &project,
                                &candidate_id,
                                disp,
                                ChangeActor::Agent,
                            )?;
                            updated.push("display_name");
                        }
                        candidate_id
                    }
                } else {
                    let np = req_str("node_path")?;
                    if let Some(disp) = opt_str("display_name") {
                        store.set_node_alias_for_actor(
                            &project,
                            &np,
                            disp,
                            ChangeActor::Agent,
                        )?;
                        updated.push("display_name");
                    }
                    np
                };

                if let Some(note_val) = args.get("note") {
                    let note = note_val.as_str().unwrap_or("").to_string();
                    store.set_node_note_for_actor(
                        &project,
                        &target_path,
                        note,
                        ChangeActor::Agent,
                    )?;
                    updated.push("note");
                }
                if args.get("stage_id").is_some() {
                    let stage_id = opt_str("stage_id")
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty());
                    store.set_node_stage_for_actor(
                        &project,
                        &target_path,
                        stage_id,
                        ChangeActor::Agent,
                    )?;
                    updated.push("stage_id");
                }
                if args.get("color").is_some() {
                    let color = opt_str("color")
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty());
                    store.set_node_color_for_actor(
                        &project,
                        &target_path,
                        color,
                        ChangeActor::Agent,
                    )?;
                    updated.push("color");
                }
                if args.get("triage").is_some() {
                    let status = opt_str("triage")
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .as_deref()
                        .map(parse_triage)
                        .transpose()?;
                    store.set_node_triage_for_actor(
                        &project,
                        &target_path,
                        status,
                        ChangeActor::Agent,
                    )?;
                    updated.push("triage");
                }
                if let Some(role) = parsed_role {
                    if created_node.is_none() {
                        store.set_node_role_for_actor(
                            &project,
                            &target_path,
                            role,
                            ChangeActor::Agent,
                        )?;
                        updated.push("role");
                    }
                }
                if let Some(group_key) = opt_str("version_final_group_key")
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                {
                    store.mark_version_final_for_actor(
                        &project,
                        &group_key,
                        &target_path,
                        ChangeActor::Agent,
                    )?;
                    updated.push("version_final");
                }
                if let Some(hide_flag) = args.get("hide").and_then(|v| v.as_bool()) {
                    if hide_flag {
                        store.delete_canvas_node(&project, &target_path, ChangeActor::Agent)?;
                    } else {
                        store.unhide_canvas_node(&project, &target_path, ChangeActor::Agent)?;
                    }
                    updated.push("hide");
                }

                if created_node.is_none() && !matched_virtual && updated.is_empty() {
                    anyhow::bail!(
                        "At least one of name, note, stage_id, color, triage, role, version_final_group_key, display_name, or hide must be provided"
                    );
                }

                let mut res = json!({
                    "ok": true,
                    "node_path": target_path,
                    "updated": updated,
                });
                if let Some(vn) = created_node {
                    if let Some(obj) = res.as_object_mut() {
                        obj.insert("node".to_string(), serde_json::to_value(vn)?);
                    }
                }
                Ok(res)
            }
            "delete_node" => {
                store.delete_canvas_node(
                    &req_str("project")?,
                    &req_str("node_path")?,
                    ChangeActor::Agent,
                )?;
                Ok(json!({ "ok": true }))
            }
            "upsert_link" => {
                let project = req_str("project")?;
                let kind_opt = match args.get("kind").and_then(|v| v.as_str()).map(str::trim) {
                    None => None,
                    Some("") => Some(None),
                    Some(raw) => Some(Some(LinkKind::parse_opt(raw).ok_or_else(|| {
                        anyhow::anyhow!("Invalid kind '{}' (expected: logic | converge)", raw)
                    })?)),
                };
                let flow_state_opt =
                    match args.get("flow_state").and_then(|v| v.as_str()).map(str::trim) {
                        None => None,
                        Some("") => Some(None),
                        Some(raw) => Some(Some(ConvergeLineState::parse_opt(raw).ok_or_else(
                            || {
                                anyhow::anyhow!(
                                    "Invalid flow_state '{}' (expected: idle | active | blocked | done)",
                                    raw
                                )
                            },
                        )?)),
                    };

                if let Some(link_id) =
                    opt_str("link_id").map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
                {
                    let swap_direction = args
                        .get("swap_direction")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    let link = store.update_node_link_for_actor(
                        &project,
                        &link_id,
                        opt_str("label"),
                        opt_str("note"),
                        opt_str("color"),
                        None,
                        None,
                        swap_direction,
                        opt_str("from_path"),
                        opt_str("to_path"),
                        kind_opt,
                        flow_state_opt,
                        None,
                        ChangeActor::Agent,
                    )?;
                    Ok(serde_json::to_value(link)?)
                } else {
                    let link = store.add_node_link_for_actor(
                        &project,
                        &req_str("from_path")?,
                        &req_str("to_path")?,
                        opt_str("label").unwrap_or_default(),
                        opt_str("note"),
                        opt_str("color"),
                        None,
                        None,
                        kind_opt.flatten(),
                        flow_state_opt.flatten(),
                        None,
                        ChangeActor::Agent,
                    )?;
                    Ok(serde_json::to_value(link)?)
                }
            }
            "delete_link" => {
                store.delete_node_link(
                    &req_str("project")?,
                    &req_str("link_id")?,
                    ChangeActor::Agent,
                )?;
                Ok(json!({ "ok": true }))
            }
            "pin_view" => {
                let project = req_str("project")?;
                let remove = args
                    .get("remove")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                if remove {
                    store.delete_sub_canvas(&project, &req_str("canvas_id")?)?;
                    Ok(json!({ "ok": true }))
                } else if let Some(canvas_id) = opt_str("canvas_id")
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                {
                    let sc = store.rename_sub_canvas(&project, &canvas_id, req_str("name")?)?;
                    Ok(serde_json::to_value(sc)?)
                } else {
                    let sc = store.add_sub_canvas(
                        &project,
                        req_str("name")?,
                        req_str("root_path")?,
                        opt_str("color"),
                    )?;
                    Ok(serde_json::to_value(sc)?)
                }
            }
            other => anyhow::bail!(
                "Invalid action '{}' for canvas (expected: set_aliases | upsert_node | delete_node | upsert_link | delete_link | pin_view)",
                other
            ),
        },
        "todo" | "review" => {
            dispatch_todo_review::dispatch_todo_or_review(store, session, name, args)
        }
        "guardrail" | "vein" | "git" => {
            dispatch_guardrails_vein::dispatch_guardrails_vein_or_git(store, name, args)
        }
        _ => anyhow::bail!("Unknown tool: {}", name),
    }
}
