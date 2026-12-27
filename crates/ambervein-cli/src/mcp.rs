use crate::{
    parse_decision, parse_dispatch_mode, parse_port, parse_priority, parse_review_lifecycle,
    parse_stage_status, parse_sync_watch, parse_todo_status, parse_triage, parse_vein_layout,
    parse_vein_perspective,
};
use anyhow::Result;
use ambervein_core::{
    audit_project_doc_drift, audit_project_guardrails, audit_project_hygiene,
    available_templates_for_locale, build_cold_start_canvas_sop_for_locale, evaluate_causal_vein,
    evaluate_stage_done_link_hints, evaluate_todo_done_action_required,
    evaluate_todo_done_link_hints, format_vein_detail_card, inspect_git_workspace,
    read_current_branch_name, read_file_preview, read_git_commit_diff, read_git_file_diff,
    read_git_log, resolve_synced_guardrail_dedup, scan_project_tree_with_locale,
    truncate_vein_card, AddCausalVeinInput, AddGuardrailInput, CausalVeinCrossLink,
    CausalVeinNode, ChangeActor, ClaimTodoInput, ConvergeLineState, GuardrailAuditTarget,
    GuardrailRetireKind, LinkKind, NodeRole, ProjectStore,
    ProposeGuardrailRetireInput, ReleaseTodoInput, ReviewLifecycle, StageStatus, StoreError,
    TodoEvidenceItem, TodoReviewExtensions, TodoReviewPin, TodoStatus, TodoVerificationItem,
    UpdateCausalVeinInput, UpdateGuardrailInput, VeinFreshness,
};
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

fn tool_definitions() -> Value {
    json!([
        {
            "name": "list_projects",
            "description": "List all managed projects and summary counts (stages, todos, reviews, pending changes).",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "get_project",
            "description": "Get project metadata without scanning disk files. Defaults to `mode: 'compact'` (low-token: omits `done` todos and heavy raw canvas/guardrail/vein maps while returning counts, and defaults `reviews_limit` to 10 without bodies). Pass `mode: 'full'` when you need complete raw maps and all todos (default `reviews_limit: 20`). Injects `cold_start_canvas_sop` automatically when a canvas is still unorganized.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project": { "type": "string", "description": "Project id or name" },
                    "mode": { "type": "string", "enum": ["compact", "full"], "description": "Payload mode: 'compact' (default, low-token) or 'full' (all todos and raw canvas/guardrail/vein maps)." },
                    "include_review_bodies": { "type": "boolean", "description": "Include full review `conclusion` Markdown bodies (default: false to avoid token bloat)." },
                    "reviews_limit": { "type": "integer", "description": "Max recent reviews to return (non-negative integer; default: 10 in compact mode, 20 in full mode; pass 0 for all)." }
                },
                "required": ["project"]
            }
        },
        {
            "name": "manage_project",
            "description": "Manage projects, ledger settings, and zero-token project hygiene: list built-in templates (`list_templates`), register a local project (`create`), reorder sidebar projects (`reorder`), update custom ledger fields (`update_fields`, prefer `entries` array), update project settings (`set_settings`, e.g. `alias_language` override or `''` to follow app locale), export UTF-8 CSV ledger (`export_csv`), toggle Git-native `.ambervein/` storage (`set_git_sync`), run hygiene audit (`doctor`), or safely purge unlocked orphan logical metadata (`purge_orphans`, never touches disk files, `human_locked_nodes`, guardrails, links, todos, or reviews).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["list_templates", "create", "reorder", "update_fields", "set_settings", "export_csv", "set_git_sync", "doctor", "purge_orphans"],
                        "description": "Operation to perform"
                    },
                    "project": { "type": "string", "description": "Project id or name (required for update_fields/set_settings/export_csv/set_git_sync/doctor/purge_orphans)" },
                    "name": { "type": "string", "description": "Project name (required for create)" },
                    "root_path": { "type": "string", "description": "Absolute local directory path (required for create)" },
                    "template_id": { "type": "string", "description": "Template id from list_templates (default: software_dev; for create)" },
                    "description": { "type": "string", "description": "Project description (for create)" },
                    "locale": { "type": "string", "description": "Optional locale tag ('en' | 'zh-CN') for list_templates/create/export_csv" },
                    "alias_language": { "type": "string", "description": "Optional project semantic alias language override ('en' | 'zh-CN', or '' on set_settings to follow app locale)" },
                    "project_ids": { "type": "array", "items": { "type": "string" }, "description": "Ordered list of project IDs (required for reorder)" },
                    "entries": {
                        "type": "array",
                        "description": "Recommended for update_fields: list of {key, value} pairs (pass empty value to delete a key)",
                        "items": {
                            "type": "object",
                            "properties": {
                                "key": { "type": "string" },
                                "value": { "type": "string" }
                            },
                            "required": ["key", "value"]
                        }
                    },
                    "fields": { "type": "object", "description": "Optional legacy key-value string map for update_fields (prefer 'entries' array)" },
                    "merge": { "type": "boolean", "description": "For update_fields: merge into existing fields (default true) or replace all (false)" },
                    "enabled": { "type": "boolean", "description": "Required for set_git_sync: enable or disable `.ambervein/` Git-native storage" }
                },
                "required": ["action"]
            }
        },
        {
            "name": "scan_project",
            "description": "Scan a project's local directory into a mind-map tree with version groups, stages, todos, and reviews. Automatically injects `cold_start_canvas_sop` when the canvas is still unorganized.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project": { "type": "string", "description": "Project id or name (e.g. my_project)" },
                    "depth": { "type": "integer", "description": "Max directory depth (default 5, max 10)" }
                },
                "required": ["project"]
            }
        },
        {
            "name": "read_file_preview",
            "description": "Safely read a text/markdown/code/office file preview inside a project root.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project": { "type": "string" },
                    "path": { "type": "string", "description": "Relative path inside project root" }
                },
                "required": ["project", "path"]
            }
        },
        {
            "name": "get_todo",
            "description": "Low-token live handoff package for resuming a single todo without fetching the whole project via get_project. Returns the todo (including any `verification_matrix`, `review_pins`, and `evidences`), `open_review_pins_count` (omitted when 0), automatically inlined `linked_review`, linked stage, node alias/note, related links, human-locked nodes, scoped core architecture guardrails (`guardrails_card` — automatically deduplicated with `guardrails_deduped: true` when the host's synced global IDE rules already carry up-to-date fresh guardrails), matched CausalVein L2 cards (`veins_card` and `matched_vein_ids`, including unresolved pin targets, always preserved), up to 3 other recent reviews, and Git brief. Omits `resume_prompt` by default (pass `include_resume_prompt: true` if needed).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project": { "type": "string" },
                    "todo_id": { "type": "string" },
                    "include_spec": { "type": "boolean", "description": "Inline full `linked_review.conclusion` body when `todo.review_id` is set (default: true; pass false for metadata-only quick check)" },
                    "include_resume_prompt": { "type": "boolean", "description": "Include copyable `resume_prompt` text (default: false to avoid duplicating todo.context)" }
                },
                "required": ["project", "todo_id"]
            }
        },
        {
            "name": "manage_todo",
            "description": "Manage project todos and the multi-agent Mission Board: create (`add`), update (`update`), delete (`delete`), inspect claimable AI tasks & occupied paths (`list_claimable`), atomically claim a task with CAS lock & handoff package (`claim`, with automatic guardrail dedup when host IDE rules are synced), or release a claim back to todo (`release`). Supports Review Workbench fields (`verification_matrix`, `review_pins`, `evidences`, and `resolve_pin_ids` on update). Updating status to 'review' or 'done' without commit_hash auto-captures Git HEAD; marking 'done' emits top-level `action_required` only when an unpromoted living plan or scoped L1 Git trigger needs follow-up. Pass empty string '' on update to clear optional string fields; omit or pass null for `verification_matrix`/`review_pins`/`evidences` to leave unchanged, or pass [] to explicitly clear.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["add", "update", "delete", "list_claimable", "claim", "release"] },
                    "project": { "type": "string" },
                    "todo_id": { "type": "string", "description": "Required for update/delete/release; optional for claim (omit to auto-pick top non-conflicting claimable todo)" },
                    "title": { "type": "string", "description": "Required for add; optional for update" },
                    "node_path": { "type": "string", "description": "Optional relative node path (for add/update; pass empty string '' on update to clear)" },
                    "stage_id": { "type": "string", "description": "Stage id (for add/update; pass empty string '' on update to clear)" },
                    "status": { "type": "string", "enum": ["todo", "in_progress", "review", "done"], "description": "For update" },
                    "priority": { "type": "string", "enum": ["low", "medium", "high", "urgent"] },
                    "assignee": { "type": "string", "description": "Assignee or target agent name (used as target agent when dispatch_mode is 'assigned_to_ai')" },
                    "dispatch_mode": {
                        "type": "string",
                        "enum": ["manual", "open_for_ai", "assigned_to_ai"],
                        "description": "AI Mission Board dispatch mode (for add/update): 'manual' (default, human-only), 'open_for_ai' (open pool for any agent), or 'assigned_to_ai' (targeted to `assignee`)"
                    },
                    "agent_label": {
                        "type": "string",
                        "description": "Caller agent identity for list_claimable/claim/release (auto-inferred from MCP clientInfo.name + git branch if omitted)"
                    },
                    "worktree_branch": {
                        "type": "string",
                        "description": "Git branch or worktree branch recorded on claim/update (auto-detected from HEAD on claim if omitted; pass '' on update to clear)"
                    },
                    "tag": {
                        "type": "string",
                        "description": "Optional case-insensitive tag filter for list_claimable or auto-pick claim"
                    },
                    "allow_path_conflict": {
                        "type": "boolean",
                        "description": "For auto-pick claim: allow picking a todo whose node_path overlaps an active in_progress todo (default: false)"
                    },
                    "include_occupied_conflicts": {
                        "type": "boolean",
                        "description": "For list_claimable: include todos overlapping active in_progress paths (flagged with conflict_with_active_path=true; default: true)"
                    },
                    "force": {
                        "type": "boolean",
                        "description": "For claim/release: force takeover of an already-claimed/manual/other-agent todo or force release regardless of owner (default: false)"
                    },
                    "include_spec": {
                        "type": "boolean",
                        "description": "For claim: inline full linked_review.conclusion inside returned handoff package (default: true)"
                    },
                    "start_date": { "type": "string", "description": "Start date (pass empty string '' on update to clear)" },
                    "due_date": { "type": "string", "description": "Due date (pass empty string '' on update to clear)" },
                    "tags": { "type": "array", "items": { "type": "string" }, "description": "Tags (for add)" },
                    "context": {
                        "type": "string",
                        "description": "Compact <=120-char 3-line handoff telegram (consensus / out-of-scope / breakpoint). Supported on add, update ('' clears), and release."
                    },
                    "review_id": {
                        "type": "string",
                        "description": "Optional bound living plan / final review id (`rev-...`) automatically inlined by `get_todo`. Pass empty string '' on update to unlink."
                    },
                    "commit_hash": {
                        "type": "string",
                        "description": "Optional Git commit hash (short or full hex). Pass empty string '' on update to clear; omit when marking review/done to auto-capture current HEAD."
                    },
                    "related_docs": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional documentation/spec relative paths linked to this todo for ActiveTodo doc-drift radar and CausalVein L2 matching (for add/update; pass [] on update to clear)."
                    },
                    "verification_matrix": {
                        "type": "array",
                        "description": "Optional structured verification scenarios for Review Workbench (O3). On update: omit or pass null to leave unchanged; pass [] to clear.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "id": { "type": "string", "description": "Optional stable id (auto-generated as ver-<8hex> if omitted)" },
                                "scenario": { "type": "string", "description": "Verification scenario description" },
                                "expected": { "type": "string", "description": "Expected outcome" },
                                "command": { "type": "string", "description": "Optional display-only suggested command (never executed)" },
                                "status": { "type": "string", "enum": ["pending", "pass", "fail", "skipped"], "description": "Verification status (default: pending)" },
                                "note": { "type": "string", "description": "Optional verification note" }
                            },
                            "required": ["scenario", "expected"]
                        }
                    },
                    "review_pins": {
                        "type": "array",
                        "description": "Optional structured code/line/symbol review pins (O4-Full). Target must be a project-relative path with optional `:L10` / `:L10-L20` or `#symbol` suffix. On update: omit or pass null to leave unchanged (preserves existing human pins); pass [] to clear.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "id": { "type": "string", "description": "Optional stable id (auto-generated as pin-<8hex> if omitted)" },
                                "target": { "type": "string", "description": "Project-relative path with optional `:L<n>` / `:L<n>-L<m>` or `#<symbol>` suffix" },
                                "comment": { "type": "string", "description": "Review feedback comment" },
                                "vein_id": { "type": "string", "description": "Optional linked CausalVein id" },
                                "guardrail_id": { "type": "string", "description": "Optional linked ArchGuardrail id" },
                                "resolved": { "type": "boolean", "description": "Whether this pin is resolved (default: false)" },
                                "created_at": { "type": "string", "description": "Optional RFC3339 timestamp" },
                                "resolved_at": { "type": "string", "description": "Optional RFC3339 timestamp (auto-managed when resolved)" }
                            },
                            "required": ["target", "comment"]
                        }
                    },
                    "evidences": {
                        "type": "array",
                        "description": "Optional local project-relative evidence artifacts (images/videos/audio/logs/reports) for Review Workbench (O5). On update: omit or pass null to leave unchanged; pass [] to clear.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "id": { "type": "string", "description": "Optional stable id (auto-generated as ev-<8hex> if omitted)" },
                                "path": { "type": "string", "description": "Project-relative file path to the evidence artifact" },
                                "kind": { "type": "string", "enum": ["image", "video", "audio", "log", "report", "other"], "description": "Evidence kind (auto-inferred from path extension when omitted or 'other')" },
                                "label": { "type": "string", "description": "Optional human-readable label" },
                                "created_at": { "type": "string", "description": "Optional RFC3339 timestamp" }
                            },
                            "required": ["path"]
                        }
                    },
                    "resolve_pin_ids": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "For update: review pin IDs to mark resolved=true (auto-stamps resolved_at) without overwriting other review_pins."
                    }
                },
                "required": ["action", "project"]
            }
        },
        {
            "name": "manage_stage",
            "description": "Create (`add`) or update (`update`) a business stage in a project. Pass empty string '' on update for start_date/due_date to clear.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["add", "update"] },
                    "project": { "type": "string" },
                    "stage_id": { "type": "string", "description": "Required for update" },
                    "name": { "type": "string", "description": "Required for add; optional for update" },
                    "status": { "type": "string", "enum": ["not_started", "in_progress", "review", "done", "blocked"] },
                    "progress": { "type": "integer", "description": "Progress percentage (0-100)" },
                    "owner": { "type": "string" },
                    "start_date": { "type": "string", "description": "Start date (pass empty string '' on update to clear)" },
                    "due_date": { "type": "string", "description": "Due date (pass empty string '' on update to clear)" },
                    "color": { "type": "string" }
                },
                "required": ["action", "project"]
            }
        },
        {
            "name": "list_reviews",
            "description": "List or filter review records (including living `plan` specs and finalized `final` reviews) for a project. Defaults to lightweight metadata summaries (omitting `conclusion` bodies) and limit=20 to keep token usage low; pass `include_bodies: true` or call `get_review` when you need full Markdown conclusions.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project": { "type": "string" },
                    "lifecycle": { "type": "string", "enum": ["plan", "final"], "description": "Optional lifecycle filter: 'plan' (active living plans) or 'final' (published reviews)" },
                    "node_path": { "type": "string", "description": "Optional exact node relative path filter" },
                    "stage_id": { "type": "string", "description": "Optional business stage id filter" },
                    "category": { "type": "string", "description": "Optional category filter" },
                    "tag": { "type": "string", "description": "Optional single tag filter" },
                    "limit": { "type": "integer", "description": "Max reviews to return (non-negative integer, default: 20; pass 0 for all)" },
                    "include_bodies": { "type": "boolean", "description": "Include full `conclusion` bodies (default: false)" }
                },
                "required": ["project"]
            }
        },
        {
            "name": "get_review",
            "description": "Fetch a single review record by id, including its full Markdown `conclusion` body.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project": { "type": "string" },
                    "review_id": { "type": "string" }
                },
                "required": ["project", "review_id"]
            }
        },
        {
            "name": "manage_review",
            "description": "Record a new living plan (`lifecycle='plan'`) or finalized deliverable review (`lifecycle='final'`, default) via `add`, or revise/promote an existing record via `update`. Pass empty string '' on update for category/commit_hash to clear; pass [] for tags to clear all tags.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["add", "update"] },
                    "project": { "type": "string" },
                    "review_id": { "type": "string", "description": "Required for update" },
                    "title": { "type": "string", "description": "Required for add; optional revised title for update" },
                    "conclusion": { "type": "string", "description": "Required for add; structured Markdown using `### ` section headings (e.g. `### 用户原始需求` / `### 最终解决方案` / `### 关键取舍与验证` / `### 涉及核心文件`)." },
                    "lifecycle": { "type": "string", "enum": ["plan", "final"], "description": "Lifecycle phase: 'plan' (living spec bound to an active todo, isolated from final reviews by default; does not auto-capture HEAD) or 'final' (published review, default on add; promoting plan->final auto-captures HEAD if unlinked)." },
                    "stage_id": { "type": "string", "description": "Optional stage id (for add)" },
                    "node_path": { "type": "string", "description": "Optional node relative path (for add)" },
                    "category": { "type": "string", "description": "Semantic category (pass empty string '' on update to clear)" },
                    "tags": { "type": "array", "items": { "type": "string" }, "description": "Short keyword tags (pass [] on update to clear all tags)" },
                    "participants": { "type": "array", "items": { "type": "string" }, "description": "Participants (for add)" },
                    "decision": { "type": "string", "enum": ["pending", "approved", "changes_requested"] },
                    "commit_hash": { "type": "string", "description": "Git commit hash. On add: omit to auto-capture HEAD for final (or leave empty for plan), pass '' to leave unlinked. On update: pass '' to unlink." }
                },
                "required": ["action", "project"]
            }
        },
        {
            "name": "update_node_meta",
            "description": "Update one or more semantic metadata properties on a single file/folder node in one call: persistent `note`, bound `stage_id`, highlight `color` (e.g. #f59e0b), asset `triage` ('keep' | 'reject'), or pin as final version (`version_final_group_key`). Pass empty string '' for note/stage_id/color/triage to clear.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project": { "type": "string" },
                    "node_path": { "type": "string", "description": "Relative path of the file or folder node" },
                    "note": { "type": "string", "description": "Persistent note/annotation (pass empty string '' to clear)" },
                    "stage_id": { "type": "string", "description": "Business stage id to bind (pass empty string '' to unbind)" },
                    "color": { "type": "string", "description": "Hex highlight color tag such as #f59e0b (pass empty string '' to clear)" },
                    "triage": { "type": "string", "enum": ["keep", "reject", ""], "description": "Asset triage status: 'keep', 'reject', or empty string '' to clear" },
                    "role": { "type": "string", "enum": ["normal", "converge", "blocker", ""], "description": "Special canvas node role: 'converge' (right-wing milestone), 'blocker' (blocking alert), or 'normal'/'' to clear" },
                    "version_final_group_key": { "type": "string", "description": "Detected version group key to pin `node_path` as the final (定稿) version" }
                },
                "required": ["project", "node_path"]
            }
        },
        {
            "name": "set_node_aliases",
            "description": "Batch-set non-destructive friendly display aliases for files/folders without renaming disk files. Prefer 'entries' array [{node_path, alias}] for reliable serialization; also accepts 'aliases' object. Pass empty alias to clear.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project": { "type": "string" },
                    "entries": {
                        "type": "array",
                        "description": "Recommended: list of {node_path, alias} pairs (pass empty alias to clear)",
                        "items": {
                            "type": "object",
                            "properties": {
                                "node_path": { "type": "string" },
                                "alias": { "type": "string" }
                            },
                            "required": ["node_path", "alias"]
                        }
                    },
                    "aliases": { "type": "object", "description": "Optional legacy path-to-alias string map (prefer 'entries' array)" }
                },
                "required": ["project"]
            }
        },
        {
            "name": "manage_canvas_node",
            "description": "Propose non-destructive logical mind-map tree edits: `add` a logical node, `delete` (hide) a node, `move` a node under `target_parent`, or `reorder` sibling nodes under `parent_path` (pass empty `ordered_children` to reset to default order). Never touches disk files.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["add", "delete", "move", "reorder"] },
                    "project": { "type": "string" },
                    "node_path": { "type": "string", "description": "Target node relative path (required for delete/move)" },
                    "parent_path": { "type": "string", "description": "Parent relative path (required for add; optional for reorder, empty string for root)" },
                    "name": { "type": "string", "description": "Logical node name (required for add)" },
                    "display_name": { "type": "string", "description": "Optional friendly display name (for add)" },
                    "is_dir": { "type": "boolean", "description": "Whether the logical node is a folder (for add, default false)" },
                    "role": { "type": "string", "enum": ["normal", "converge", "blocker"], "description": "Optional special node role for add: 'converge' (right-wing convergence milestone) or 'blocker' (blocking alert node)" },
                    "target_parent": { "type": "string", "description": "Target parent relative path (required for move; empty string for root)" },
                    "ordered_children": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Ordered child relative paths under parent_path (for reorder; pass empty array [] to reset to default natural order)"
                    },
                    "reason": { "type": "string", "description": "Optional move rationale (for move)" }
                },
                "required": ["action", "project"]
            }
        },
        {
            "name": "manage_node_link",
            "description": "Create (`add`), update (`update`), or delete (`delete`) a cross-branch semantic/logic dashed link between two nodes on the mind map.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["add", "update", "delete"] },
                    "project": { "type": "string" },
                    "link_id": { "type": "string", "description": "Required for update/delete" },
                    "from_path": { "type": "string", "description": "Required for add; optional for update to reroute source" },
                    "to_path": { "type": "string", "description": "Required for add; optional for update to reroute target (e.g. another converge node)" },
                    "label": { "type": "string", "description": "Optional link label (for add/update)" },
                    "note": { "type": "string", "description": "Optional detailed note/explanation for the link (for add/update; empty string clears)" },
                    "color": { "type": "string", "description": "Optional hex color (for add/update)" },
                    "from_port": { "type": "string", "enum": ["", "top", "right", "bottom", "left"] },
                    "to_port": { "type": "string", "enum": ["", "top", "right", "bottom", "left"] },
                    "kind": { "type": "string", "enum": ["", "logic", "converge"], "description": "Link kind: 'converge' for right-wing convergence lines (auto-detected when target is a converge node), 'logic' or '' for standard" },
                    "flow_state": { "type": "string", "enum": ["", "idle", "active", "blocked", "done"], "description": "Optional manual state override for converge links ('idle' | 'active' | 'blocked' | 'done'; empty string '' restores auto-derivation)" },
                    "sync_watch": { "type": "string", "enum": ["auto", "watch", "mute"], "description": "Doc-Drift Radar watch mode: 'auto' (default, auto-detect doc<->code links), 'watch' (force reverse doc-drift reminder), or 'mute' (silence reminders on this link)" },
                    "swap_direction": { "type": "boolean", "description": "For update: swap from_path/to_path and their ports" }
                },
                "required": ["action", "project"]
            }
        },
        {
            "name": "manage_sub_canvas",
            "description": "Create/update (`add`), rename (`rename`), or delete (`delete`) a focused sub-canvas pinned to a folder or virtual-group node.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["add", "rename", "delete"] },
                    "project": { "type": "string" },
                    "canvas_id": { "type": "string", "description": "Required for rename/delete" },
                    "name": { "type": "string", "description": "Required for add/rename" },
                    "root_path": { "type": "string", "description": "Relative folder or virtual-group path (required for add; cannot be empty root)" },
                    "color": { "type": "string", "description": "Optional hex color (for add)" }
                },
                "required": ["action", "project"]
            }
        },
        {
            "name": "manage_changes",
            "description": "Inspect (`list`) pending human/agent canvas change notices and `human_locked_nodes`, or acknowledge (`ack`) a notice after absorbing human overrides.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["list", "ack"] },
                    "project": { "type": "string" },
                    "change_id": { "type": "string", "description": "Required for ack" }
                },
                "required": ["action", "project"]
            }
        },
        {
            "name": "inspect_git",
            "description": "Read-only Git workspace inspection scoped to the project root: live working-tree status, locked-node violations, guardrail summary, hygiene hints & non-blocking `doc_drift_advisories` (`status`), unified diff for a file (`file_diff`), commit history (`log`), or commit metadata & diff (`commit_diff`).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["status", "file_diff", "log", "commit_diff"] },
                    "project": { "type": "string", "description": "Project id or name" },
                    "path": { "type": "string", "description": "Relative file path inside project root (required for file_diff)" },
                    "limit": { "type": "integer", "description": "Maximum number of commits to return for log (1-200, default 40)" },
                    "commit_hash": { "type": "string", "description": "Git commit hash (4..=40 hex chars; required for commit_diff)" }
                },
                "required": ["action", "project"]
            }
        },
        {
            "name": "manage_guardrails",
            "description": "Manage high-risk Architecture Guardrails (5-12 per project/scope with zero-token Rust path/symbol freshness checks): inspect (`list`, defaults to compact <=600-token guardrail card), register (`add`, supports `forbidden_patterns` & `supersedes`), revise (`update`), remove unlocked (`delete`), attach a non-destructive semantic retirement proposal (`retire`, allowed even on `human_locked` rules), inspect read-only Compile-to-IDE sync preview (`sync_preview`, zero disk writes), run 4-level Git Diff self-audit (`audit`: L1 symbol broken / L2 forbidden pattern are blocking violations; L3 anchor touched / L4 cross-scope drift and `doc_drift_advisories` are non-blocking human review advisories — never duplicate code to avoid L3/L4 and never silently rewrite specs/docs), or run the bounded read-only cold-start static pre-screener (`discover`: ranks Top 8-12 candidate core anchors by import fan-in, Git churn & entry symbols without fabricating prose drafts). Never log ordinary UI/CRUD files; only humans (via Desktop UI or CLI) may lock or unlock `human_locked` guardrails, and AI cannot modify, delete, or unlock them.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["list", "add", "update", "delete", "retire", "sync_preview", "audit", "discover"] },
                    "project": { "type": "string", "description": "Project id or name" },
                    "guardrail_id": { "type": "string", "description": "Guardrail id (required for update/delete/retire)" },
                    "title": { "type": "string", "description": "Plain-language capability name (required for add)" },
                    "why_it_matters": { "type": "string", "description": "Plain-language consequence if AI forgets/bypasses this guardrail (required for add)" },
                    "path": { "type": "string", "description": "Relative file or directory anchor inside project root (required for add)" },
                    "symbols": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional 1-3 key symbols/anchors verified by Rust (omit or pass [] for directory/non-code rules)"
                    },
                    "scope": { "type": "string", "description": "Optional scope prefix (e.g. 'crates/core' or 'packages/billing'); omit for global, or pass '' on update to reset to global" },
                    "when_to_use": { "type": "string", "description": "Concise trigger scenario/keywords (required for add)" },
                    "anti_pattern": { "type": "string", "description": "Forbidden downgrade/bypass anti-pattern (`⛔`, required for add)" },
                    "forbidden_patterns": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional literal or `re:<regex>` forbidden patterns scanned on Git diff '+' lines (for add/update)"
                    },
                    "supersedes": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional old guardrail IDs superseded by this new guardrail during refactoring (for add/update)"
                    },
                    "retire_kind": {
                        "type": "string",
                        "enum": ["migrated", "removed"],
                        "description": "For retire: whether the old guardrail was 'migrated' to a new path/guardrail or 'removed' by the new architecture"
                    },
                    "target_path": { "type": "string", "description": "For retire (retire_kind='migrated'): new relative file/directory path" },
                    "replaced_by": { "type": "string", "description": "For retire (retire_kind='migrated'): replacement guardrail id (e.g. 'gr-xxxx')" },
                    "reason": { "type": "string", "description": "For retire: concise explanation of why the old guardrail no longer applies" },
                    "staged": { "type": "boolean", "description": "For audit: when true, audit only staged changes (--staged); default false audits full working tree" },
                    "commit_hash": { "type": "string", "description": "For audit: optional Git commit hash to audit instead of working tree" },
                    "keyword": { "type": "string", "description": "Optional search keyword filter (for list)" },
                    "format": { "type": "string", "enum": ["compact", "full"], "description": "For list: 'compact' (default, low-token guardrail card + id index) or 'full' (complete fields + changelog)" },
                    "limit": { "type": "integer", "description": "For discover: max candidate core anchors to return (1-12, default: 10)" },
                    "include_guarded": { "type": "boolean", "description": "For discover: include files already covered by existing guardrails (default: false)" },
                    "locale": { "type": "string", "description": "For discover: optional locale for the generated AI bootstrap prompt ('en' | 'zh-CN')" }
                },
                "required": ["action", "project"]
            }
        },
        {
            "name": "manage_vein",
            "description": "Manage declarative Causal Veins (5 layout archetypes: logic | bilateral | vertical_axis | horizontal_axis | fishbone; optional perspective: flow | data | deps) with zero-token Rust path and symbol freshness checks, L1/L2 context matching, and deterministic 1-2 hop downstream impact radius calculation: inspect (`list`, default compact index with `l1_line` or `full`, optional `perspective` filter), fetch detailed L2 card (`get`), create (`add`), revise (`update`), delete unlocked (`delete`), run fast zero-scan L2 path matching (`match`), or compute 1-2 hop downstream impact radius (`impact`). Only humans (via Desktop UI or CLI) may lock or unlock `human_locked` veins; AI can never modify, delete, lock, or unlock them.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["list", "get", "add", "update", "delete", "match", "impact"],
                        "description": "Operation to perform (only humans may lock/unlock human_locked veins)"
                    },
                    "project": { "type": "string", "description": "Project id or name" },
                    "vein_id": { "type": "string", "description": "Causal vein id (required for get/update/delete)" },
                    "title": { "type": "string", "description": "Canonical English vein title (required for add; optional for update)" },
                    "title_alias": { "type": "string", "description": "Optional human-readable semantic alias for title following project alias_language (pass '' on update to clear)" },
                    "layout": {
                        "type": "string",
                        "enum": ["logic", "bilateral", "vertical_axis", "horizontal_axis", "fishbone"],
                        "description": "Layout archetype (required for add; optional for update)"
                    },
                    "perspective": {
                        "type": "string",
                        "enum": ["", "flow", "data", "deps"],
                        "description": "Optional architectural perspective ('flow' | 'data' | 'deps'; pass '' on update to clear; optional filter on list)"
                    },
                    "rationale": { "type": "string", "description": "Canonical architectural rationale explaining this causal chain (optional for add/update)" },
                    "rationale_alias": { "type": "string", "description": "Optional localized semantic alias for rationale (pass '' on update to clear)" },
                    "spine": {
                        "type": "array",
                        "description": "Ordered spine nodes (required for add; optional for update). Each node may include nested `branches` arrays of the same shape (max depth 8, total <= 64 nodes).",
                        "items": {
                            "type": "object",
                            "properties": {
                                "id": { "type": "string" },
                                "path": { "type": "string", "description": "Relative file, directory, or virtual-node path inside project root (optional inline `path#symbol` syntax supported)" },
                                "symbol": { "type": "string", "description": "Optional symbol/anchor inside the file verified zero-token by Rust (explicit symbol overrides inline `#symbol`)" },
                                "label": { "type": "string" },
                                "relation": { "type": "string", "description": "Canonical causal edge label leading into this node" },
                                "relation_alias": { "type": "string", "description": "Optional localized semantic alias for edge relation" },
                                "note": { "type": "string" },
                                "note_alias": { "type": "string", "description": "Optional localized semantic alias for node note" },
                                "side": { "type": "string", "enum": ["upstream", "downstream"] },
                                "branches": {
                                    "type": "array",
                                    "description": "Optional recursive sub-branch nodes of the same object shape",
                                    "items": { "type": "object" }
                                }
                            },
                            "required": ["path"]
                        }
                    },
                    "cross_links": {
                        "type": "array",
                        "description": "Optional cross-branch DAG links (for add/update; pass [] on update to clear)",
                        "items": {
                            "type": "object",
                            "properties": {
                                "from_path": { "type": "string" },
                                "to_path": { "type": "string" },
                                "label": { "type": "string" },
                                "label_alias": { "type": "string" }
                            },
                            "required": ["from_path", "to_path"]
                        }
                    },
                    "color": { "type": "string", "description": "Optional hex highlight color tag (pass '' on update to clear)" },
                    "pin_to_ide_rules": { "type": "boolean", "description": "Whether to compile this vein into L1 global IDE hot index (default true on add)" },
                    "format": {
                        "type": "string",
                        "enum": ["compact", "full"],
                        "description": "For list: 'compact' (default, lightweight index + l1_line) or 'full' (complete CausalVeinsEvaluation)"
                    },
                    "path": { "type": "string", "description": "Relative or project-rooted file/directory path (required for match; optional single-seed fallback for impact)" },
                    "paths": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Seed relative or project-rooted file/directory paths for impact radius calculation (for impact)"
                    },
                    "max_hops": {
                        "type": "integer",
                        "description": "For impact: maximum downstream hops to traverse (1 or 2, default: 2)"
                    },
                    "max_chars": { "type": "integer", "description": "For match: max characters for truncated card_markdown (default: 2400; pass 0 for unlimited)" }
                },
                "required": ["action", "project"]
            }
        }
    ])
}

fn parse_opt_typed_array<T: serde::de::DeserializeOwned>(
    args: &Value,
    key: &str,
) -> Result<Option<Vec<T>>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(_)) => {
            let parsed: Vec<T> = serde_json::from_value(args[key].clone())
                .map_err(|e| anyhow::anyhow!("Invalid '{}': {}", key, e))?;
            Ok(Some(parsed))
        }
        Some(_) => anyhow::bail!("Invalid '{}': expected an array", key),
    }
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
        "hint": "Call manage_project(action='doctor') for full list or manage_project(action='purge_orphans') to safely clean unlocked orphan metadata."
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
    let req_str = |k: &str| -> Result<String> {
        args.get(k)
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .ok_or_else(|| anyhow::anyhow!("Missing required argument: {}", k))
    };
    let opt_str = |k: &str| -> Option<String> {
        args.get(k).and_then(|v| v.as_str()).map(|s| s.to_string())
    };
    let opt_nullable_str = |k: &str| -> Option<Option<String>> {
        args.get(k).map(|v| {
            v.as_str()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
    };
    let opt_str_vec = |k: &str| -> Vec<String> {
        args.get(k)
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|x| x.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default()
    };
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
        "list_projects" => Ok(serde_json::to_value(store.list_summaries())?),
        "get_project" => {
            let proj = store.get_project(&req_str("project")?)?;
            let mode = match args.get("mode") {
                None | Some(Value::Null) => "compact".to_string(),
                Some(Value::String(s)) => match s.trim() {
                    "compact" => "compact".to_string(),
                    "full" => "full".to_string(),
                    other => anyhow::bail!(
                        "Invalid mode '{}' for get_project (expected: compact | full)",
                        other
                    ),
                },
                Some(_) => anyhow::bail!(
                    "Invalid 'mode' for get_project: expected string ('compact' | 'full')"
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
        "manage_project" => match req_str("action")?.as_str() {
            "list_templates" => Ok(serde_json::to_value(available_templates_for_locale(
                opt_str("locale").as_deref(),
            ))?),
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
            "reorder" => {
                let ids = opt_str_vec("project_ids");
                if ids.is_empty() {
                    anyhow::bail!("project_ids must be a non-empty array of strings");
                }
                store.reorder_projects(ids)?;
                Ok(json!({ "ok": true }))
            }
            "update_fields" => {
                let project = req_str("project")?;
                let merge = args.get("merge").and_then(|v| v.as_bool()).unwrap_or(true);
                let mut pairs: Vec<(String, String)> = Vec::new();
                let mut has_input = false;
                if let Some(arr) = args.get("entries").and_then(|v| v.as_array()) {
                    has_input = true;
                    for item in arr {
                        let key = item
                            .get("key")
                            .and_then(|v| v.as_str())
                            .ok_or_else(|| anyhow::anyhow!("Each entry must have string 'key'"))?;
                        let value = item.get("value").and_then(|v| v.as_str()).unwrap_or("");
                        pairs.push((key.to_string(), value.to_string()));
                    }
                }
                if let Some(obj) = args.get("fields").and_then(|v| v.as_object()) {
                    has_input = true;
                    for (k, v) in obj {
                        pairs.push((k.clone(), v.as_str().unwrap_or("").to_string()));
                    }
                }
                if !has_input {
                    anyhow::bail!("Missing 'entries' array or 'fields' object");
                }
                let mut map: HashMap<String, String> = if merge {
                    store.get_project(&project)?.custom_fields
                } else {
                    HashMap::new()
                };
                for (k, v) in pairs {
                    let key = k.trim().to_string();
                    if key.is_empty() {
                        continue;
                    }
                    let val = v.trim();
                    if val.is_empty() {
                        map.remove(&key);
                    } else {
                        map.insert(key, val.to_string());
                    }
                }
                let updated = store.update_project_fields(&project, map)?;
                Ok(serde_json::to_value(updated.custom_fields)?)
            }
            "export_csv" => {
                let csv = store.export_ledger_csv_with_locale(
                    &req_str("project")?,
                    opt_str("locale").as_deref(),
                )?;
                Ok(json!({ "csv": csv }))
            }
            "set_git_sync" => {
                let enabled = args
                    .get("enabled")
                    .and_then(|v| v.as_bool())
                    .ok_or_else(|| anyhow::anyhow!("Missing required boolean argument: enabled"))?;
                let updated = store.set_git_sync(&req_str("project")?, enabled)?;
                Ok(json!({
                    "ok": true,
                    "project_id": updated.id,
                    "git_sync_enabled": updated.git_sync_enabled,
                    "root_path": updated.root_path,
                }))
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
                "Invalid action '{}' for manage_project (expected: list_templates | create | reorder | update_fields | set_settings | export_csv | set_git_sync | doctor | purge_orphans)",
                other
            ),
        },
        "scan_project" => {
            let proj = store.get_project(&req_str("project")?)?;
            let depth = (args.get("depth").and_then(|v| v.as_u64()).unwrap_or(5) as usize).min(10);
            let res = scan_project_tree_with_locale(&proj, depth, proj.alias_language.as_deref())?;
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
        "read_file_preview" => {
            let proj = store.get_project(&req_str("project")?)?;
            let preview = read_file_preview(&proj, &req_str("path")?)?;
            Ok(serde_json::to_value(preview)?)
        }
        "get_todo" => {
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
            let guardrail_dedup = store.get_project(&project).ok().and_then(|proj| {
                resolve_synced_guardrail_dedup(
                    &proj,
                    session.client_name.as_deref(),
                    pkg.todo.node_path.as_deref(),
                )
            });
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
        "manage_todo" => match req_str("action")?.as_str() {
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
                let verification_matrix: Option<Vec<TodoVerificationItem>> =
                    parse_opt_typed_array(args, "verification_matrix")?;
                let review_pins: Option<Vec<TodoReviewPin>> =
                    parse_opt_typed_array(args, "review_pins")?;
                let evidences: Option<Vec<TodoEvidenceItem>> =
                    parse_opt_typed_array(args, "evidences")?;
                let item = store.add_todo_extended(
                    &req_str("project")?,
                    req_str("title")?,
                    opt_str("node_path"),
                    opt_str("stage_id"),
                    priority,
                    opt_str("assignee").unwrap_or_else(|| "AI".to_string()),
                    opt_str("start_date"),
                    opt_str("due_date"),
                    opt_str_vec("tags"),
                    opt_str("context"),
                    opt_str("commit_hash"),
                    opt_str("review_id"),
                    dispatch_mode,
                    related_docs,
                    TodoReviewExtensions {
                        verification_matrix,
                        review_pins,
                        evidences,
                        resolve_pin_ids: None,
                    },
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
                // Tri-state guard: missing or null MUST remain `None` (leave unchanged);
                // only an explicit JSON array `[]` clears the field.
                let verification_matrix: Option<Vec<TodoVerificationItem>> =
                    parse_opt_typed_array(args, "verification_matrix")?;
                let review_pins: Option<Vec<TodoReviewPin>> =
                    parse_opt_typed_array(args, "review_pins")?;
                let evidences: Option<Vec<TodoEvidenceItem>> =
                    parse_opt_typed_array(args, "evidences")?;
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
                    opt_nullable_str("start_date"),
                    opt_nullable_str("due_date"),
                    opt_nullable_str("stage_id"),
                    opt_nullable_str("context"),
                    opt_nullable_str("commit_hash"),
                    opt_nullable_str("review_id"),
                    dispatch_mode,
                    opt_nullable_str("worktree_branch"),
                    related_docs,
                    TodoReviewExtensions {
                        verification_matrix,
                        review_pins,
                        evidences,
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
                        let guardrail_dedup = store.get_project(&project).ok().and_then(|proj| {
                            resolve_synced_guardrail_dedup(
                                &proj,
                                session.client_name.as_deref(),
                                outcome.todo.node_path.as_deref(),
                            )
                        });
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
                            "ALREADY_CLAIMED(by={}, todo_id={}{}): This todo was already claimed by another agent. Call manage_todo(action=\"list_claimable\", project=\"{}\") to inspect remaining open tasks and claim another one.",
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
                "Invalid action '{}' for manage_todo (expected: add | update | delete | list_claimable | claim | release)",
                other
            ),
        },
        "manage_stage" => match req_str("action")?.as_str() {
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
                "Invalid action '{}' for manage_stage (expected: add | update)",
                other
            ),
        },
        "list_reviews" => {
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
        "get_review" => {
            let proj = store.get_project(&req_str("project")?)?;
            let review_id = req_str("review_id")?;
            let rev = proj
                .reviews
                .iter()
                .find(|r| r.id == review_id)
                .ok_or_else(|| anyhow::anyhow!("Review not found: {}", review_id))?;
            Ok(serde_json::to_value(rev)?)
        }
        "manage_review" => match req_str("action")?.as_str() {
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
                "Invalid action '{}' for manage_review (expected: add | update)",
                other
            ),
        },
        "update_node_meta" => {
            let project = req_str("project")?;
            let node_path = req_str("node_path")?;
            let mut updated: Vec<&str> = Vec::new();

            if let Some(note_val) = args.get("note") {
                let note = note_val.as_str().unwrap_or("").to_string();
                store.set_node_note_for_actor(&project, &node_path, note, ChangeActor::Agent)?;
                updated.push("note");
            }
            if args.get("stage_id").is_some() {
                let stage_id = opt_str("stage_id")
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
                store.set_node_stage_for_actor(
                    &project,
                    &node_path,
                    stage_id,
                    ChangeActor::Agent,
                )?;
                updated.push("stage_id");
            }
            if args.get("color").is_some() {
                let color = opt_str("color")
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
                store.set_node_color_for_actor(&project, &node_path, color, ChangeActor::Agent)?;
                updated.push("color");
            }
            if args.get("triage").is_some() {
                let status = opt_str("triage")
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .as_deref()
                    .map(parse_triage)
                    .transpose()?;
                store.set_node_triage_for_actor(&project, &node_path, status, ChangeActor::Agent)?;
                updated.push("triage");
            }
            if args.get("role").is_some() {
                let role = match opt_str("role").as_deref().map(str::trim) {
                    None | Some("") | Some("normal") => None,
                    Some(raw) => Some(NodeRole::parse_opt(raw).ok_or_else(|| {
                        anyhow::anyhow!("Invalid role '{}' (expected: normal | converge | blocker)", raw)
                    })?),
                };
                store.set_node_role_for_actor(&project, &node_path, role, ChangeActor::Agent)?;
                updated.push("role");
            }
            if let Some(group_key) = opt_str("version_final_group_key")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
            {
                store.mark_version_final_for_actor(
                    &project,
                    &group_key,
                    &node_path,
                    ChangeActor::Agent,
                )?;
                updated.push("version_final");
            }
            if updated.is_empty() {
                anyhow::bail!(
                    "At least one of note, stage_id, color, triage, role, or version_final_group_key must be provided"
                );
            }
            Ok(json!({ "ok": true, "updated": updated }))
        }
        "set_node_aliases" => {
            let mut map: HashMap<String, String> = HashMap::new();
            let mut has_input = false;
            if let Some(arr) = args.get("entries").and_then(|v| v.as_array()) {
                has_input = true;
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
            }
            if let Some(obj) = args.get("aliases").and_then(|v| v.as_object()) {
                has_input = true;
                for (k, v) in obj {
                    if let Some(s) = v.as_str() {
                        map.insert(k.clone(), s.to_string());
                    }
                }
            }
            if !has_input {
                anyhow::bail!("Missing 'entries' array or 'aliases' object");
            }
            let count = store.set_node_aliases_batch_for_actor(
                &req_str("project")?,
                map,
                ChangeActor::Agent,
            )?;
            Ok(json!({ "updated": count }))
        }
        "manage_canvas_node" => match req_str("action")?.as_str() {
            "add" => {
                let is_dir = args.get("is_dir").and_then(|v| v.as_bool()).unwrap_or(false);
                let role = match opt_str("role").as_deref().map(str::trim) {
                    None | Some("") | Some("normal") => None,
                    Some(raw) => Some(NodeRole::parse_opt(raw).ok_or_else(|| {
                        anyhow::anyhow!("Invalid role '{}' (expected: normal | converge | blocker)", raw)
                    })?),
                };
                let (vn, notice) = store.add_canvas_node(
                    &req_str("project")?,
                    &req_str("parent_path")?,
                    &req_str("name")?,
                    opt_str("display_name"),
                    is_dir,
                    role,
                    ChangeActor::Agent,
                )?;
                Ok(json!({ "node": vn, "notice": notice }))
            }
            "delete" => {
                let notice = store.delete_canvas_node(
                    &req_str("project")?,
                    &req_str("node_path")?,
                    ChangeActor::Agent,
                )?;
                Ok(serde_json::to_value(notice)?)
            }
            "move" => {
                let notice = store.move_node_logical(
                    &req_str("project")?,
                    &req_str("node_path")?,
                    &req_str("target_parent")?,
                    ChangeActor::Agent,
                    opt_str("reason"),
                )?;
                Ok(serde_json::to_value(notice)?)
            }
            "reorder" => {
                let parent_path = opt_str("parent_path").unwrap_or_default();
                let ordered_children = match args.get("ordered_children") {
                    Some(v) => v
                        .as_array()
                        .ok_or_else(|| anyhow::anyhow!("'ordered_children' must be an array of strings"))?
                        .iter()
                        .map(|item| {
                            item.as_str()
                                .map(|s| s.to_string())
                                .ok_or_else(|| anyhow::anyhow!("Each element in 'ordered_children' must be a string"))
                        })
                        .collect::<anyhow::Result<Vec<String>>>()?,
                    None => anyhow::bail!("Missing required parameter 'ordered_children' for reorder"),
                };
                let saved = store.reorder_children(
                    &req_str("project")?,
                    &parent_path,
                    ordered_children,
                    ChangeActor::Agent,
                )?;
                Ok(json!({
                    "parent_path": parent_path,
                    "ordered_children": saved
                }))
            }
            other => anyhow::bail!(
                "Invalid action '{}' for manage_canvas_node (expected: add | delete | move | reorder)",
                other
            ),
        },
        "manage_node_link" => match req_str("action")?.as_str() {
            "add" => {
                let from_port = opt_str("from_port")
                    .filter(|s| !s.is_empty())
                    .as_deref()
                    .map(parse_port)
                    .transpose()?;
                let to_port = opt_str("to_port")
                    .filter(|s| !s.is_empty())
                    .as_deref()
                    .map(parse_port)
                    .transpose()?;
                let kind = match opt_str("kind").as_deref().map(str::trim) {
                    None | Some("") => None,
                    Some(raw) => Some(LinkKind::parse_opt(raw).ok_or_else(|| {
                        anyhow::anyhow!("Invalid kind '{}' (expected: logic | converge)", raw)
                    })?),
                };
                let flow_state = match opt_str("flow_state").as_deref().map(str::trim) {
                    None | Some("") => None,
                    Some(raw) => Some(ConvergeLineState::parse_opt(raw).ok_or_else(|| {
                        anyhow::anyhow!(
                            "Invalid flow_state '{}' (expected: idle | active | blocked | done)",
                            raw
                        )
                    })?),
                };
                let sync_watch = match args.get("sync_watch") {
                    None | Some(Value::Null) => None,
                    Some(Value::Bool(b)) => Some(*b),
                    Some(Value::String(s)) => parse_sync_watch(s)?,
                    _ => anyhow::bail!(
                        "Invalid sync_watch (expected: 'auto' | 'watch' | 'mute' or boolean)"
                    ),
                };
                let link = store.add_node_link(
                    &req_str("project")?,
                    &req_str("from_path")?,
                    &req_str("to_path")?,
                    opt_str("label").unwrap_or_default(),
                    opt_str("note"),
                    opt_str("color"),
                    from_port,
                    to_port,
                    kind,
                    flow_state,
                    sync_watch,
                )?;
                Ok(serde_json::to_value(link)?)
            }
            "update" => {
                let from_port = match args.get("from_port").and_then(|v| v.as_str()) {
                    Some("") => Some(None),
                    Some(s) => Some(Some(parse_port(s)?)),
                    None => None,
                };
                let to_port = match args.get("to_port").and_then(|v| v.as_str()) {
                    Some("") => Some(None),
                    Some(s) => Some(Some(parse_port(s)?)),
                    None => None,
                };
                let kind = match args.get("kind").and_then(|v| v.as_str()).map(str::trim) {
                    Some("") => Some(None),
                    Some(raw) => Some(Some(LinkKind::parse_opt(raw).ok_or_else(|| {
                        anyhow::anyhow!("Invalid kind '{}' (expected: logic | converge)", raw)
                    })?)),
                    None => None,
                };
                let flow_state = match args.get("flow_state").and_then(|v| v.as_str()).map(str::trim) {
                    Some("") => Some(None),
                    Some(raw) => Some(Some(ConvergeLineState::parse_opt(raw).ok_or_else(|| {
                        anyhow::anyhow!(
                            "Invalid flow_state '{}' (expected: idle | active | blocked | done)",
                            raw
                        )
                    })?)),
                    None => None,
                };
                let sync_watch = match args.get("sync_watch") {
                    None => None,
                    Some(Value::Null) => Some(None),
                    Some(Value::Bool(b)) => Some(Some(*b)),
                    Some(Value::String(s)) => Some(parse_sync_watch(s)?),
                    _ => anyhow::bail!(
                        "Invalid sync_watch (expected: 'auto' | 'watch' | 'mute' or boolean)"
                    ),
                };
                let swap_direction = args
                    .get("swap_direction")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let link = store.update_node_link(
                    &req_str("project")?,
                    &req_str("link_id")?,
                    opt_str("label"),
                    opt_str("note"),
                    opt_str("color"),
                    from_port,
                    to_port,
                    swap_direction,
                    opt_str("from_path"),
                    opt_str("to_path"),
                    kind,
                    flow_state,
                    sync_watch,
                )?;
                Ok(serde_json::to_value(link)?)
            }
            "delete" => {
                let notice = store.delete_node_link(
                    &req_str("project")?,
                    &req_str("link_id")?,
                    ChangeActor::Agent,
                )?;
                Ok(json!({ "ok": true, "notice": notice }))
            }
            other => anyhow::bail!(
                "Invalid action '{}' for manage_node_link (expected: add | update | delete)",
                other
            ),
        },
        "manage_sub_canvas" => match req_str("action")?.as_str() {
            "add" => {
                let sc = store.add_sub_canvas(
                    &req_str("project")?,
                    req_str("name")?,
                    req_str("root_path")?,
                    opt_str("color"),
                )?;
                Ok(serde_json::to_value(sc)?)
            }
            "rename" => {
                let sc = store.rename_sub_canvas(
                    &req_str("project")?,
                    &req_str("canvas_id")?,
                    req_str("name")?,
                )?;
                Ok(serde_json::to_value(sc)?)
            }
            "delete" => {
                store.delete_sub_canvas(&req_str("project")?, &req_str("canvas_id")?)?;
                Ok(json!({ "ok": true }))
            }
            other => anyhow::bail!(
                "Invalid action '{}' for manage_sub_canvas (expected: add | rename | delete)",
                other
            ),
        },
        "manage_changes" => match req_str("action")?.as_str() {
            "list" => {
                let p = store.get_project(&req_str("project")?)?;
                Ok(json!({
                    "change_notices": p.change_notices,
                    "human_locked_nodes": p.human_locked_nodes,
                    "node_parent_overrides": p.node_parent_overrides
                }))
            }
            "ack" => {
                store.confirm_change(&req_str("project")?, &req_str("change_id")?, false)?;
                Ok(json!({ "ok": true }))
            }
            other => anyhow::bail!(
                "Invalid action '{}' for manage_changes (expected: list | ack)",
                other
            ),
        },
        "manage_guardrails" => match req_str("action")?.as_str() {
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
                                if let Some(prop) = &v.guardrail.retire_proposal {
                                    obj["retire_proposal"] = json!(prop);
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
                            "retire_pending_count": eval.retire_pending_count,
                            "expired_count": eval.expired_count,
                            "soft_limit": eval.soft_limit,
                            "over_soft_limit": eval.over_soft_limit,
                            "ide_sync": eval.ide_sync,
                            "card_markdown": eval.card_markdown,
                            "items": compact_items
                        }))
                    }
                    other => anyhow::bail!(
                        "Invalid format '{}' for manage_guardrails list (expected: compact | full)",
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
            "lock" => anyhow::bail!(
                "Action 'lock' is human-only and cannot be invoked via MCP; lock guardrails in the Desktop UI or via `ambervein-cli guardrail lock`."
            ),
            "retire" => {
                let raw_kind = req_str("retire_kind")?;
                let kind = GuardrailRetireKind::parse_opt(&raw_kind).ok_or_else(|| {
                    anyhow::anyhow!(
                        "Invalid retire_kind '{}' for manage_guardrails retire (expected: migrated | removed)",
                        raw_kind
                    )
                })?;
                let updated = store.propose_guardrail_retire(
                    &req_str("project")?,
                    &req_str("guardrail_id")?,
                    ProposeGuardrailRetireInput {
                        kind,
                        target_path: opt_str("target_path"),
                        replaced_by: opt_str("replaced_by"),
                        reason: req_str("reason")?,
                    },
                    ChangeActor::Agent,
                )?;
                Ok(serde_json::to_value(updated)?)
            }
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
                    if let Some(hygiene) = build_compact_hygiene_hint(&proj) {
                        if let Some(obj) = val.as_object_mut() {
                            obj.insert("hygiene".to_string(), hygiene);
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
                    .map(|n| n as usize);
                let include_guarded = args
                    .get("include_guarded")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let locale = opt_str("locale");
                let report = store.discover_guardrail_candidates(
                    &project_name,
                    limit,
                    include_guarded,
                    locale.as_deref(),
                )?;
                Ok(serde_json::to_value(report)?)
            }
            other => anyhow::bail!(
                "Invalid action '{}' for manage_guardrails (expected: list | add | update | delete | retire | sync_preview | audit | discover)",
                other
            ),
        },
        "manage_vein" => match req_str("action")?.as_str() {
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
                                    "human_locked": v.vein.human_locked,
                                    "l1_line": v.l1_line,
                                });
                                if let Some(p) = v.vein.perspective {
                                    obj["perspective"] = json!(p);
                                }
                                if !v.stale_symbols.is_empty() {
                                    obj["stale_symbols"] = json!(v.stale_symbols);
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
                        "Invalid format '{}' for manage_vein list (expected: compact | full)",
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
            "lock" => anyhow::bail!(
                "Action 'lock' is human-only and cannot be invoked via MCP; lock veins in the Desktop UI or via `ambervein-cli vein lock`."
            ),
            "match" => {
                let max_chars = args
                    .get("max_chars")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(2400) as usize;
                let mut res =
                    store.match_causal_veins(&req_str("project")?, &req_str("path")?)?;
                if !res.card_markdown.is_empty() {
                    res.card_markdown = truncate_vein_card(&res.card_markdown, max_chars);
                }
                Ok(serde_json::to_value(res)?)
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
                "Invalid action '{}' for manage_vein (expected: list | get | add | update | delete | match | impact)",
                other
            ),
        },
        "inspect_git" => match req_str("action")?.as_str() {
            "status" => {
                let project = store.get_project(&req_str("project")?)?;
                let snap = inspect_git_workspace(&project);
                let mut val = serde_json::to_value(&snap)?;
                let mut doc_drift = Vec::new();
                if snap.is_git_repo && !project.arch_guardrails.is_empty() {
                    if let Ok(report) =
                        audit_project_guardrails(&project, GuardrailAuditTarget::Workspace, None)
                    {
                        doc_drift = report.doc_drift_advisories;
                        if let Some(obj) = val.as_object_mut() {
                            obj.insert(
                                "guardrail_audit".to_string(),
                                serde_json::to_value(report.summary)?,
                            );
                        }
                    }
                } else if snap.is_git_repo && !snap.files.is_empty() {
                    if let Ok(advisories) = audit_project_doc_drift(&project, false, None) {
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
                let diff = read_git_file_diff(&project, &req_str("path")?)?;
                Ok(serde_json::to_value(diff)?)
            }
            "log" => {
                let project = store.get_project(&req_str("project")?)?;
                let limit = args
                    .get("limit")
                    .and_then(|v| v.as_u64())
                    .map(|n| n as usize);
                let log = read_git_log(&project, limit);
                Ok(serde_json::to_value(log)?)
            }
            "commit_diff" => {
                let project = store.get_project(&req_str("project")?)?;
                let diff = read_git_commit_diff(&project, &req_str("commit_hash")?)?;
                Ok(serde_json::to_value(diff)?)
            }
            other => anyhow::bail!(
                "Invalid action '{}' for inspect_git (expected: status | file_diff | log | commit_diff)",
                other
            ),
        },
        _ => anyhow::bail!("Unknown tool: {}", name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ambervein_core::GuardrailOrigin;
    use std::process::{Command, Stdio};

    fn run_git_test(dir: &std::path::Path, args: &[&str]) -> bool {
        Command::new("git")
            .args(["-c", "core.fsmonitor=false"])
            .args(args)
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .current_dir(dir)
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }

    #[test]
    fn mcp_validates_progress_enums_updates_review_meta_and_reads_git_diff() {
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!("ambervein_mcp_test_{}", ts));
        let repo = base.join("repo");
        std::fs::create_dir_all(&repo).unwrap();

        // Initialize a tiny git repo with one modified file
        let git_ok = run_git_test(&repo, &["init", "-b", "main"]);
        if git_ok {
            let _ = run_git_test(&repo, &["config", "user.email", "qa@example.com"]);
            let _ = run_git_test(&repo, &["config", "user.name", "QA"]);
            let _ = run_git_test(&repo, &["config", "commit.gpgsign", "false"]);
            std::fs::write(repo.join("hello.txt"), "line1\n").unwrap();
            let _ = run_git_test(&repo, &["add", "."]);
            let _ = run_git_test(&repo, &["commit", "-m", "init"]);
            std::fs::write(repo.join("hello.txt"), "line1\nline2\n").unwrap();
        }

        let store = ProjectStore::open(base.join("store.json")).unwrap();
        let proj = store
            .create_project(
                "MCP QA".to_string(),
                repo.to_string_lossy().to_string(),
                "game_develop".to_string(),
                String::new(),
            )
            .unwrap();

        // Reject invalid progress (>100 and negative), invalid status, and invalid action
        assert!(dispatch_tool(
            &store,
            "manage_stage",
            &json!({ "action": "add", "project": proj.id, "name": "Bad", "progress": 300 })
        )
        .is_err());
        assert!(dispatch_tool(
            &store,
            "manage_stage",
            &json!({ "action": "add", "project": proj.id, "name": "BadNeg", "progress": -5 })
        )
        .is_err());
        assert!(dispatch_tool(
            &store,
            "manage_stage",
            &json!({ "action": "add", "project": proj.id, "name": "BadStatus", "status": "bogus" })
        )
        .is_err());
        assert!(dispatch_tool(
            &store,
            "manage_stage",
            &json!({ "action": "bogus", "project": proj.id })
        )
        .is_err());

        // Add review then update (set then clear)
        let rev = dispatch_tool(
            &store,
            "manage_review",
            &json!({
                "action": "add",
                "project": proj.id,
                "title": "QA Review",
                "conclusion": "OK",
                "category": "质检",
                "tags": ["git", "mcp"]
            }),
        )
        .unwrap();
        let rev_id = rev.get("id").and_then(|v| v.as_str()).unwrap().to_string();

        let updated = dispatch_tool(
            &store,
            "manage_review",
            &json!({
                "action": "update",
                "project": proj.id,
                "review_id": rev_id,
                "category": "",
                "tags": []
            }),
        )
        .unwrap();
        assert!(updated.get("category").unwrap().is_null());
        assert_eq!(updated.get("tags").unwrap().as_array().unwrap().len(), 0);

        // Git status + diff + log via inspect_git
        if git_ok {
            let status = dispatch_tool(
                &store,
                "inspect_git",
                &json!({ "action": "status", "project": proj.id }),
            )
            .unwrap();
            assert_eq!(
                status.get("is_git_repo").and_then(|v| v.as_bool()),
                Some(true)
            );
            let diff = dispatch_tool(
                &store,
                "inspect_git",
                &json!({ "action": "file_diff", "project": proj.id, "path": "hello.txt" }),
            )
            .unwrap();
            assert!(diff
                .get("diff_text")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .contains("+line2"));
            let log = dispatch_tool(
                &store,
                "inspect_git",
                &json!({ "action": "log", "project": proj.id, "limit": 5 }),
            )
            .unwrap();
            assert_eq!(log["commits"].as_array().unwrap().len(), 1);

            // End-to-end Doc-Drift Radar via MCP (`inspect_git(status)` & `manage_guardrails(audit)`)
            std::fs::create_dir_all(repo.join("docs")).unwrap();
            std::fs::create_dir_all(repo.join("src")).unwrap();
            std::fs::write(repo.join("docs/plan.md"), "# Plan\n").unwrap();
            std::fs::write(repo.join("src/core.rs"), "pub fn init() {}\n").unwrap();
            let _ = run_git_test(&repo, &["add", "docs/plan.md", "src/core.rs"]);
            let _ = run_git_test(&repo, &["commit", "-m", "add doc and core"]);

            let link_val = dispatch_tool(
                &store,
                "manage_node_link",
                &json!({
                    "action": "add",
                    "project": proj.id,
                    "from_path": "docs/plan.md",
                    "to_path": "src",
                    "label": "指导实现"
                }),
            )
            .unwrap();
            let link_id = link_val["id"].as_str().unwrap().to_string();

            // Minor 1-line edit -> zero doc_drift_advisories (anti-noise)
            std::fs::write(repo.join("src/core.rs"), "pub fn init() { let _ = 1; }\n").unwrap();
            let status_minor = dispatch_tool(
                &store,
                "inspect_git",
                &json!({ "action": "status", "project": proj.id }),
            )
            .unwrap();
            assert!(status_minor.get("doc_drift_advisories").is_none());

            // Structural change (new module file) -> advisory emitted on both status & audit, audit still passes
            std::fs::write(repo.join("src/new_engine.rs"), "pub fn engine() {}\n").unwrap();
            let status_drift = dispatch_tool(
                &store,
                "inspect_git",
                &json!({ "action": "status", "project": proj.id }),
            )
            .unwrap();
            let status_advs = status_drift["doc_drift_advisories"].as_array().unwrap();
            assert_eq!(status_advs.len(), 1);
            assert_eq!(status_advs[0]["doc_path"], "docs/plan.md");
            assert_eq!(status_advs[0]["link_id"], link_id);

            let audit_drift = dispatch_tool(
                &store,
                "manage_guardrails",
                &json!({ "action": "audit", "project": proj.id }),
            )
            .unwrap();
            assert_eq!(audit_drift["summary"]["passed"], true);
            assert_eq!(audit_drift["doc_drift_advisories"].as_array().unwrap().len(), 1);

            // Mute via `sync_watch: "mute"` -> advisory silenced
            let muted = dispatch_tool(
                &store,
                "manage_node_link",
                &json!({
                    "action": "update",
                    "project": proj.id,
                    "link_id": link_id,
                    "sync_watch": "mute"
                }),
            )
            .unwrap();
            assert_eq!(muted["sync_watch"], false);
            let audit_muted = dispatch_tool(
                &store,
                "manage_guardrails",
                &json!({ "action": "audit", "project": proj.id }),
            )
            .unwrap();
            assert!(audit_muted.get("doc_drift_advisories").is_none());

            // Re-enable via `sync_watch: "auto"` then update `docs/plan.md` -> advisory suppressed
            let reset_auto = dispatch_tool(
                &store,
                "manage_node_link",
                &json!({
                    "action": "update",
                    "project": proj.id,
                    "link_id": link_id,
                    "sync_watch": "auto"
                }),
            )
            .unwrap();
            assert!(reset_auto.get("sync_watch").is_none());
            std::fs::write(repo.join("docs/plan.md"), "# Plan\n- Added new_engine\n").unwrap();
            let audit_synced = dispatch_tool(
                &store,
                "manage_guardrails",
                &json!({ "action": "audit", "project": proj.id }),
            )
            .unwrap();
            assert!(audit_synced.get("doc_drift_advisories").is_none());
        }

        // Low-token get_todo handoff + context set/clear via manage_todo
        let todo_val = dispatch_tool(
            &store,
            "manage_todo",
            &json!({
                "action": "add",
                "project": proj.id,
                "title": "Handoff MCP Test",
                "node_path": "hello.txt",
                "context": "共识：低Token\n断点：验证get_todo"
            }),
        )
        .unwrap();
        let todo_id = todo_val.get("id").and_then(|v| v.as_str()).unwrap().to_string();
        let handoff = dispatch_tool(
            &store,
            "get_todo",
            &json!({ "project": proj.id, "todo_id": todo_id }),
        )
        .unwrap();
        assert_eq!(handoff["todo"]["id"], todo_id);
        assert!(
            handoff.get("resume_prompt").is_none(),
            "get_todo should omit resume_prompt by default to avoid duplicating todo.context"
        );
        let handoff_with_prompt = dispatch_tool(
            &store,
            "get_todo",
            &json!({ "project": proj.id, "todo_id": todo_id, "include_resume_prompt": true }),
        )
        .unwrap();
        assert!(handoff_with_prompt
            .get("resume_prompt")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .contains(&todo_id));
        let cleared_todo = dispatch_tool(
            &store,
            "manage_todo",
            &json!({ "action": "update", "project": proj.id, "todo_id": todo_id, "context": "" }),
        )
        .unwrap();
        assert!(cleared_todo.get("context").is_none());

        // Depth cap works without error
        let scan = dispatch_tool(
            &store,
            "scan_project",
            &json!({ "project": proj.id, "depth": 999 }),
        )
        .unwrap();
        assert!(scan.get("root").is_some());

        let _ = std::fs::remove_dir_all(&base);
    }

    fn call_mcp_jsonrpc(store: &ProjectStore, id: u64, tool: &str, args: Value) -> Value {
        let req = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": {
                "name": tool,
                "arguments": args
            }
        });
        let resp = handle_jsonrpc_line(store, &req.to_string())
            .unwrap()
            .expect("tools/call must return a JSON-RPC response");
        assert_eq!(resp["id"], id);
        assert!(
            resp["result"].get("isError").and_then(|v| v.as_bool()) != Some(true),
            "Unexpected MCP tool error for {}: {}",
            tool,
            resp
        );
        let text = resp["result"]["content"][0]["text"].as_str().unwrap();
        serde_json::from_str(text).unwrap()
    }

    #[test]
    fn mcp_jsonrpc_protocol_lifecycle_and_error_handling() {
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!("ambervein_mcp_proto_{}", ts));
        std::fs::create_dir_all(&base).unwrap();
        let store = ProjectStore::open(base.join("store.json")).unwrap();

        // Blank lines & notifications produce no response
        assert!(handle_jsonrpc_line(&store, "   ").unwrap().is_none());
        assert!(handle_jsonrpc_line(
            &store,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#
        )
        .unwrap()
        .is_none());

        // Malformed JSON yields -32700 Parse error
        let parse_err = handle_jsonrpc_line(&store, "{broken").unwrap().unwrap();
        assert_eq!(parse_err["error"]["code"], -32700);

        // BOM-prefixed initialize succeeds
        let init = handle_jsonrpc_line(
            &store,
            "\u{FEFF}{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}",
        )
        .unwrap()
        .unwrap();
        assert_eq!(init["result"]["serverInfo"]["name"], "ambervein-mcp");
        assert!(init["result"]["capabilities"]["tools"].is_object());

        // ping succeeds
        let ping = handle_jsonrpc_line(&store, r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#)
            .unwrap()
            .unwrap();
        assert_eq!(ping["result"], json!({}));

        // Unknown method yields -32601
        let unknown_method = handle_jsonrpc_line(
            &store,
            r#"{"jsonrpc":"2.0","id":3,"method":"does/not/exist"}"#,
        )
        .unwrap()
        .unwrap();
        assert_eq!(unknown_method["error"]["code"], -32601);

        // tools/list returns exactly 20 unique, well-formed portable schemas
        let listed = handle_jsonrpc_line(
            &store,
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/list"}"#,
        )
        .unwrap()
        .unwrap();
        let tools = listed["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 20, "expected 20 slimmed MCP tools, got {}", tools.len());
        let mut names = std::collections::HashSet::new();
        for t in tools {
            let name = t["name"].as_str().unwrap();
            assert!(
                names.insert(name.to_string()),
                "duplicate MCP tool name: {}",
                name
            );
            assert!(!t["description"].as_str().unwrap_or("").is_empty());
            assert_eq!(t["inputSchema"]["type"], "object");
        }
        for expected in [
            "list_projects",
            "get_project",
            "manage_project",
            "scan_project",
            "read_file_preview",
            "get_todo",
            "manage_todo",
            "manage_stage",
            "list_reviews",
            "get_review",
            "manage_review",
            "update_node_meta",
            "set_node_aliases",
            "manage_canvas_node",
            "manage_node_link",
            "manage_sub_canvas",
            "manage_changes",
            "inspect_git",
            "manage_guardrails",
            "manage_vein",
        ] {
            assert!(names.contains(expected), "missing MCP tool: {}", expected);
        }

        // Every tool's inputSchema must stay within the portable JSON Schema subset
        // (no minimum/maximum, no type arrays, no null in enum, no object additionalProperties, no oneOf/anyOf)
        fn assert_portable_schema(tool: &str, path: &str, schema: &Value) {
            let Some(obj) = schema.as_object() else {
                return;
            };
            const DISALLOWED_KEYS: &[&str] = &[
                "minimum",
                "maximum",
                "exclusiveMinimum",
                "exclusiveMaximum",
                "oneOf",
                "anyOf",
                "allOf",
                "not",
                "$ref",
                "$defs",
                "definitions",
            ];
            for key in DISALLOWED_KEYS {
                assert!(
                    !obj.contains_key(*key),
                    "MCP tool '{}' schema at '{}' uses non-portable keyword '{}'",
                    tool,
                    path,
                    key
                );
            }
            if let Some(ty) = obj.get("type") {
                assert!(
                    ty.is_string() && ty.as_str() != Some("null"),
                    "MCP tool '{}' schema at '{}' must use a single non-null string 'type', got {}",
                    tool,
                    path,
                    ty
                );
            }
            if let Some(en) = obj.get("enum").and_then(|v| v.as_array()) {
                for item in en {
                    assert!(
                        !item.is_null(),
                        "MCP tool '{}' schema at '{}' has null in 'enum'",
                        tool,
                        path
                    );
                }
            }
            if let Some(ap) = obj.get("additionalProperties") {
                assert!(
                    !ap.is_object(),
                    "MCP tool '{}' schema at '{}' uses object-typed 'additionalProperties'",
                    tool,
                    path
                );
            }
            if let Some(props) = obj.get("properties").and_then(|v| v.as_object()) {
                for (k, v) in props {
                    assert_portable_schema(tool, &format!("{}.{}", path, k), v);
                }
            }
            if let Some(items) = obj.get("items") {
                assert_portable_schema(tool, &format!("{}[]", path), items);
            }
        }
        for t in tools {
            let name = t["name"].as_str().unwrap();
            assert_portable_schema(name, "inputSchema", &t["inputSchema"]);
        }

        // Unknown / removed legacy tool call returns isError: true
        let unknown_tool = handle_jsonrpc_line(
            &store,
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"set_node_color","arguments":{}}}"#,
        )
        .unwrap()
        .unwrap();
        assert_eq!(unknown_tool["result"]["isError"], true);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn mcp_canvas_state_machine_links_subcanvases_and_change_ack_flow() {
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!("ambervein_mcp_sm_{}", ts));
        let repo = base.join("proj");
        std::fs::create_dir_all(repo.join("docs")).unwrap();
        std::fs::write(repo.join("docs").join("spec.md"), "# Spec\n").unwrap();
        let store = ProjectStore::open(base.join("store.json")).unwrap();

        let created = call_mcp_jsonrpc(
            &store,
            10,
            "manage_project",
            json!({
                "action": "create",
                "name": "SM Project",
                "root_path": repo.to_string_lossy(),
                "template_id": "software_dev"
            }),
        );
        let pid = created["id"].as_str().unwrap().to_string();

        // Add logical node -> pending change created -> ack clears it
        call_mcp_jsonrpc(
            &store,
            11,
            "manage_canvas_node",
            json!({
                "action": "add",
                "project": pid,
                "parent_path": "docs",
                "name": "plan.md",
                "display_name": "计划文档",
                "is_dir": false
            }),
        );
        let pending = call_mcp_jsonrpc(
            &store,
            12,
            "manage_changes",
            json!({ "action": "list", "project": pid }),
        );
        let notices = pending["change_notices"].as_array().unwrap();
        assert_eq!(notices.len(), 1);
        let notice_id = notices[0]["id"].as_str().unwrap().to_string();

        call_mcp_jsonrpc(
            &store,
            13,
            "manage_changes",
            json!({ "action": "ack", "project": pid, "change_id": notice_id }),
        );
        let pending_after = call_mcp_jsonrpc(
            &store,
            14,
            "manage_changes",
            json!({ "action": "list", "project": pid }),
        );
        assert_eq!(pending_after["change_notices"].as_array().unwrap().len(), 0);

        // Node links, atomic update_node_meta (color + triage + note), aliases, and sub-canvas lifecycle
        let link = call_mcp_jsonrpc(
            &store,
            15,
            "manage_node_link",
            json!({
                "action": "add",
                "project": pid,
                "from_path": "docs/spec.md",
                "to_path": "docs/plan.md",
                "label": "产出",
                "from_port": "right",
                "to_port": "left"
            }),
        );
        let link_id = link["id"].as_str().unwrap().to_string();

        let sc = call_mcp_jsonrpc(
            &store,
            16,
            "manage_sub_canvas",
            json!({ "action": "add", "project": pid, "name": "文档子画布", "root_path": "docs" }),
        );
        let sc_id = sc["id"].as_str().unwrap().to_string();
        let renamed = call_mcp_jsonrpc(
            &store,
            17,
            "manage_sub_canvas",
            json!({ "action": "rename", "project": pid, "canvas_id": sc_id, "name": "核心文档域" }),
        );
        assert_eq!(renamed["name"], "核心文档域");

        let meta_res = call_mcp_jsonrpc(
            &store,
            18,
            "update_node_meta",
            json!({
                "project": pid,
                "node_path": "docs/spec.md",
                "color": "#f97316",
                "triage": "keep",
                "note": "核心规格文档"
            }),
        );
        assert_eq!(meta_res["updated"].as_array().unwrap().len(), 3);

        // Review add & update (sets updated_at)
        let rev = call_mcp_jsonrpc(
            &store,
            20,
            "manage_review",
            json!({
                "action": "add",
                "project": pid,
                "title": "SM Review",
                "conclusion": "v1 conclusion"
            }),
        );
        let rev_id = rev["id"].as_str().unwrap().to_string();
        let rev_amended = call_mcp_jsonrpc(
            &store,
            21,
            "manage_review",
            json!({
                "action": "update",
                "project": pid,
                "review_id": rev_id,
                "conclusion": "v2 amended conclusion"
            }),
        );
        assert_eq!(rev_amended["conclusion"], "v2 amended conclusion");
        assert!(rev_amended["updated_at"].as_str().is_some());

        // Cleanup sub-canvas & link
        call_mcp_jsonrpc(
            &store,
            22,
            "manage_node_link",
            json!({ "action": "delete", "project": pid, "link_id": link_id }),
        );
        call_mcp_jsonrpc(
            &store,
            23,
            "manage_sub_canvas",
            json!({ "action": "delete", "project": pid, "canvas_id": sc_id }),
        );

        let proj_final = call_mcp_jsonrpc(&store, 24, "get_project", json!({ "project": pid }));
        assert_eq!(proj_final["mode"], "compact");
        assert!(proj_final.get("node_links").is_none());
        assert!(proj_final.get("node_notes").is_none());
        assert_eq!(proj_final["node_links_count"], 0);
        assert_eq!(proj_final["node_notes_count"], 1);
        assert_eq!(proj_final["sub_canvases"].as_array().unwrap().len(), 0);
        assert_eq!(proj_final["node_colors"]["docs/spec.md"], "#f97316");
        assert_eq!(proj_final["node_triage"]["docs/spec.md"], "keep");
        // Default get_project omits review conclusion bodies to save tokens
        assert_eq!(proj_final["reviews_total"], 1);
        assert_eq!(proj_final["reviews_truncated"], false);
        assert_eq!(proj_final["review_bodies_omitted"], true);
        assert!(proj_final["reviews"][0].get("conclusion").is_none());
        assert_eq!(proj_final["reviews"][0]["title"], "SM Review");

        // Opt-in mode='full' + include_review_bodies returns raw maps and full conclusion
        let proj_full = call_mcp_jsonrpc(
            &store,
            25,
            "get_project",
            json!({ "project": pid, "mode": "full", "include_review_bodies": true }),
        );
        assert_eq!(proj_full["mode"], "full");
        assert_eq!(proj_full["node_links"].as_array().unwrap().len(), 0);
        assert_eq!(proj_full["node_notes"]["docs/spec.md"], "核心规格文档");
        assert_eq!(proj_full["review_bodies_omitted"], false);
        assert_eq!(
            proj_full["reviews"][0]["conclusion"],
            "v2 amended conclusion"
        );

        // On-demand list_reviews & get_review
        let listed = call_mcp_jsonrpc(
            &store,
            26,
            "list_reviews",
            json!({ "project": pid, "limit": 10 }),
        );
        assert_eq!(listed["total"], 1);
        assert_eq!(listed["returned"], 1);
        assert_eq!(listed["bodies_omitted"], true);
        assert!(listed["reviews"][0].get("conclusion").is_none());

        let single_rev = call_mcp_jsonrpc(
            &store,
            27,
            "get_review",
            json!({ "project": pid, "review_id": rev_id }),
        );
        assert_eq!(single_rev["id"], rev_id);
        assert_eq!(single_rev["conclusion"], "v2 amended conclusion");

        // ArchGuardrail add -> list(compact/full) -> lock -> agent tamper blocked
        let gr = call_mcp_jsonrpc(
            &store,
            28,
            "manage_guardrails",
            json!({
                "action": "add",
                "project": pid,
                "title": "规格文档锚点",
                "why_it_matters": "避免跳过需求规格直写",
                "path": "docs/spec.md",
                "symbols": ["Spec"],
                "when_to_use": "修改文档",
                "anti_pattern": "禁绕过规格直接改版"
            }),
        );
        let gr_id = gr["id"].as_str().unwrap().to_string();
        let gr_list = call_mcp_jsonrpc(
            &store,
            29,
            "manage_guardrails",
            json!({ "action": "list", "project": pid }),
        );
        assert_eq!(gr_list["total_count"], 1);
        assert_eq!(gr_list["stale_count"], 0);
        assert!(gr_list["card_markdown"].as_str().unwrap().contains("docs/spec.md#Spec"));

        // AI cannot self-lock guardrails via MCP; only Human can promote to human_locked
        assert!(dispatch_tool(
            &store,
            "manage_guardrails",
            &json!({ "action": "lock", "project": pid, "guardrail_id": gr_id })
        )
        .is_err());
        let gr_locked = store
            .set_guardrail_origin(&pid, &gr_id, GuardrailOrigin::HumanLocked, ChangeActor::Human)
            .unwrap();
        assert_eq!(gr_locked.origin, GuardrailOrigin::HumanLocked);
        assert!(dispatch_tool(
            &store,
            "manage_guardrails",
            &json!({ "action": "delete", "project": pid, "guardrail_id": gr_id })
        )
        .is_err());

        // Semantic retirement proposal via MCP (`retire`) succeeds even on `human_locked` without unlocking
        let gr_v2 = call_mcp_jsonrpc(
            &store,
            301,
            "manage_guardrails",
            json!({
                "action": "add",
                "project": pid,
                "title": "规格 V2",
                "why_it_matters": "新架构唯一规格锚点",
                "path": "docs/spec.md",
                "symbols": ["Spec"],
                "when_to_use": "文档修改",
                "anti_pattern": "禁绕过新版规格",
                "supersedes": [gr_id]
            }),
        );
        let gr_v2_id = gr_v2["id"].as_str().unwrap().to_string();
        assert_eq!(gr_v2["supersedes"][0], gr_id);

        let retired = call_mcp_jsonrpc(
            &store,
            302,
            "manage_guardrails",
            json!({
                "action": "retire",
                "project": pid,
                "guardrail_id": gr_id,
                "retire_kind": "migrated",
                "target_path": "docs/spec.md",
                "replaced_by": gr_v2_id,
                "reason": "Migrated to V2 spec contract"
            }),
        );
        assert_eq!(retired["origin"], "human_locked");
        assert_eq!(retired["retire_proposal"]["kind"], "migrated");

        let gr_list_after_retire = call_mcp_jsonrpc(
            &store,
            303,
            "manage_guardrails",
            json!({ "action": "list", "project": pid }),
        );
        assert_eq!(gr_list_after_retire["retire_pending_count"], 1);
        assert_eq!(gr_list_after_retire["expired_count"], 1);
        assert!(gr_list_after_retire["card_markdown"]
            .as_str()
            .unwrap()
            .contains("[RETIRE(migrated"));

        // Read-only sync_preview works via MCP without writing any IDE files to disk
        let sync_prev = call_mcp_jsonrpc(
            &store,
            304,
            "manage_guardrails",
            json!({ "action": "sync_preview", "project": pid }),
        );
        assert_eq!(sync_prev["config"]["enabled"], false);
        assert_eq!(sync_prev["skipped_stale_locked"].as_array().unwrap().len(), 1);

        // Read-only audit via MCP runs cleanly on non-Git demo workspace without crashing
        let audit_res = call_mcp_jsonrpc(
            &store,
            305,
            "manage_guardrails",
            json!({ "action": "audit", "project": pid }),
        );
        assert_eq!(audit_res["is_git_repo"], false);
        assert_eq!(audit_res["summary"]["passed"], true);
        assert_eq!(audit_res["summary"]["blocking_count"], 0);
        assert_eq!(audit_res["summary"]["total"], 0);

        // Route B+: living plan (`lifecycle='plan'`) bound to todo -> get_todo inlining -> done hint -> promote to final
        let plan_rev = call_mcp_jsonrpc(
            &store,
            31,
            "manage_review",
            json!({
                "action": "add",
                "project": pid,
                "title": "Living Spec Plan",
                "conclusion": "### Solution\nDetailed lossless plan body",
                "lifecycle": "plan",
                "decision": "approved"
            }),
        );
        let plan_id = plan_rev["id"].as_str().unwrap().to_string();
        assert_eq!(plan_rev["lifecycle"], "plan");

        let plan_list = call_mcp_jsonrpc(
            &store,
            32,
            "list_reviews",
            json!({ "project": pid, "lifecycle": "plan" }),
        );
        assert_eq!(plan_list["total"], 1);
        assert_eq!(plan_list["reviews"][0]["id"], plan_id);

        let bound_todo = call_mcp_jsonrpc(
            &store,
            33,
            "manage_todo",
            json!({
                "action": "add",
                "project": pid,
                "title": "Execute Living Spec",
                "review_id": plan_id,
                "context": "共识：详见活方案\n不做：插大夹层\n断点：待开工"
            }),
        );
        let bound_tid = bound_todo["id"].as_str().unwrap().to_string();
        assert_eq!(bound_todo["review_id"], plan_id);

        let handoff = call_mcp_jsonrpc(
            &store,
            34,
            "get_todo",
            json!({ "project": pid, "todo_id": bound_tid }),
        );
        assert_eq!(handoff["linked_review"]["id"], plan_id);
        assert_eq!(handoff["linked_review"]["lifecycle"], "plan");
        assert!(handoff["linked_review"]["conclusion"]
            .as_str()
            .unwrap()
            .contains("Detailed lossless plan body"));

        let handoff_no_spec = call_mcp_jsonrpc(
            &store,
            35,
            "get_todo",
            json!({ "project": pid, "todo_id": bound_tid, "include_spec": false }),
        );
        assert_eq!(handoff_no_spec["linked_review_body_omitted"], true);
        assert!(handoff_no_spec["linked_review"].get("conclusion").is_none());

        let done_res = call_mcp_jsonrpc(
            &store,
            36,
            "manage_todo",
            json!({ "action": "update", "project": pid, "todo_id": bound_tid, "status": "done" }),
        );
        assert!(done_res.get("hint").is_none());
        assert!(done_res["action_required"]
            .as_str()
            .unwrap_or("")
            .contains("promote living plan"));
        assert!(done_res["action_required"]
            .as_str()
            .unwrap_or("")
            .contains(&plan_id));

        let promoted = call_mcp_jsonrpc(
            &store,
            37,
            "manage_review",
            json!({
                "action": "update",
                "project": pid,
                "review_id": plan_id,
                "lifecycle": "final",
                "conclusion": "### Solution\nShipped and verified"
            }),
        );
        assert_eq!(promoted["lifecycle"], "final");

        // Project Hygiene Doctor via MCP: inject orphan metadata, verify doctor + auto-attach on audit & inspect_git + purge_orphans
        call_mcp_jsonrpc(
            &store,
            38,
            "set_node_aliases",
            json!({
                "project": pid,
                "entries": [{ "node_path": "docs/deleted_legacy.md", "alias": "历史死别名" }]
            }),
        );
        let doc_before = call_mcp_jsonrpc(
            &store,
            39,
            "manage_project",
            json!({ "action": "doctor", "project": pid }),
        );
        assert_eq!(doc_before["root_exists"], true);
        assert!(doc_before["summary"]["orphan_metadata_count"].as_u64().unwrap() >= 1);
        assert!(doc_before["summary"]["auto_cleanable_count"].as_u64().unwrap() >= 1);

        let audit_with_hygiene = call_mcp_jsonrpc(
            &store,
            40,
            "manage_guardrails",
            json!({ "action": "audit", "project": pid }),
        );
        assert!(audit_with_hygiene["hygiene"]["summary"]["orphan_metadata_count"].as_u64().unwrap() >= 1);

        let git_with_hygiene = call_mcp_jsonrpc(
            &store,
            41,
            "inspect_git",
            json!({ "action": "status", "project": pid }),
        );
        assert!(git_with_hygiene["hygiene"]["summary"]["orphan_metadata_count"].as_u64().unwrap() >= 1);

        let purged = call_mcp_jsonrpc(
            &store,
            42,
            "manage_project",
            json!({ "action": "purge_orphans", "project": pid }),
        );
        assert!(purged["purged_count"].as_u64().unwrap() >= 1);
        assert_eq!(purged["purged_by_field"]["node_aliases"], 1);
        assert!(purged["remaining_issues"].is_u64());

        let doc_after = call_mcp_jsonrpc(
            &store,
            43,
            "manage_project",
            json!({ "action": "doctor", "project": pid }),
        );
        assert_eq!(doc_after["summary"]["orphan_metadata_count"], 0);

        // Agent Mission Board end-to-end via MCP session (clientInfo inference -> list_claimable -> claim -> ALREADY_CLAIMED -> release)
        let mut session_a = McpSession::default();
        let init_line = json!({
            "jsonrpc": "2.0",
            "id": 100,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "clientInfo": { "name": "ClaudeCode", "version": "1.0" }
            }
        })
        .to_string();
        let init_resp = handle_jsonrpc_line_with_session(&store, &mut session_a, &init_line)
            .unwrap()
            .unwrap();
        assert_eq!(init_resp["result"]["serverInfo"]["name"], "ambervein-mcp");
        assert_eq!(session_a.client_name.as_deref(), Some("ClaudeCode"));

        let open_todo = call_mcp_jsonrpc(
            &store,
            101,
            "manage_todo",
            json!({
                "action": "add",
                "project": pid,
                "title": "Mission Board Spec Task",
                "node_path": "docs/spec.md",
                "priority": "high",
                "dispatch_mode": "open_for_ai",
                "tags": ["mission"],
                "context": "共识：CAS认领\n不做：破坏旧格式\n断点：待认领"
            }),
        );
        let mtid = open_todo["id"].as_str().unwrap().to_string();
        assert_eq!(open_todo["dispatch_mode"], "open_for_ai");

        let claimable = dispatch_tool_with_session(
            &store,
            &mut session_a,
            "manage_todo",
            &json!({ "action": "list_claimable", "project": pid, "tag": "mission" }),
        )
        .unwrap();
        assert_eq!(claimable["total_claimable"], 1);
        assert_eq!(claimable["claimable"][0]["id"], mtid);

        // Claim with explicit worktree_branch (no agent_label) -> inferred label becomes "ClaudeCode@feat/isolated"
        let claimed = dispatch_tool_with_session(
            &store,
            &mut session_a,
            "manage_todo",
            &json!({
                "action": "claim",
                "project": pid,
                "todo_id": mtid,
                "worktree_branch": "feat/isolated"
            }),
        )
        .unwrap();
        assert_eq!(claimed["claimed"], true);
        assert_eq!(claimed["todo"]["status"], "in_progress");
        assert_eq!(claimed["todo"]["claimed_by"], "ClaudeCode@feat/isolated");
        assert_eq!(
            session_a.claimed_labels.get(&mtid).map(String::as_str),
            Some("ClaudeCode@feat/isolated")
        );
        assert!(claimed["handoff"].get("resume_prompt").is_none());
        assert!(claimed["handoff"]["guardrails_card"]
            .as_str()
            .unwrap_or("")
            .contains("docs/spec.md"));

        // Second agent racing on same todo receives ALREADY_CLAIMED guidance
        let err_second = dispatch_tool(
            &store,
            "manage_todo",
            &json!({
                "action": "claim",
                "project": pid,
                "todo_id": mtid,
                "agent_label": "Codex"
            }),
        )
        .unwrap_err();
        let err_text = err_second.to_string();
        assert!(err_text.contains("ALREADY_CLAIMED(by=ClaudeCode@feat/isolated"));
        assert!(err_text.contains("list_claimable"));

        // P1 #3 regression: Owner releases cleanly omitting BOTH agent_label and worktree_branch
        // (resolved via session.claimed_labels without self-lockout!)
        let released = dispatch_tool_with_session(
            &store,
            &mut session_a,
            "manage_todo",
            &json!({
                "action": "release",
                "project": pid,
                "todo_id": mtid,
                "context": "共识：CAS认领\n不做：破坏旧格式\n断点：已释放待接手"
            }),
        )
        .unwrap();
        assert_eq!(released["status"], "todo");
        assert!(released.get("claimed_by").is_none());
        assert!(!session_a.claimed_labels.contains_key(&mtid));
        assert!(released["context"]
            .as_str()
            .unwrap()
            .contains("已释放待接手"));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn mcp_causal_veins_lifecycle_lock_guard_related_docs_and_done_link_hints() {
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!("ambervein_mcp_vein_test_{}", ts));
        let repo = base.join("repo");
        std::fs::create_dir_all(repo.join("docs")).unwrap();
        std::fs::create_dir_all(repo.join("src/core")).unwrap();
        std::fs::write(repo.join("docs/arch.md"), "# Architecture\n").unwrap();
        std::fs::write(repo.join("docs/campaign_plan.md"), "# Campaign Plan\n").unwrap();
        std::fs::write(repo.join("src/core/engine.rs"), "pub fn run() {}\n").unwrap();
        std::fs::write(repo.join("src/core/api.rs"), "pub fn serve() {}\n").unwrap();

        let store = ProjectStore::open(base.join("store.json")).unwrap();
        let proj = store
            .create_project(
                "Vein MCP QA".to_string(),
                repo.to_string_lossy().to_string(),
                "software_dev".to_string(),
                String::new(),
            )
            .unwrap();
        let pid = proj.id.clone();

        // 1. manage_vein add -> list (compact & full) -> get -> match -> update -> lock -> AI blocked on update/delete/unlock
        let created = call_mcp_jsonrpc(
            &store,
            501,
            "manage_vein",
            json!({
                "action": "add",
                "project": pid,
                "title": "Architecture to API Chain",
                "title_alias": "架构到接口链路",
                "layout": "logic",
                "rationale": "Spec drives engine and API handlers.",
                "rationale_alias": "设计规范驱动核心引擎与接口层。",
                "color": "#f59e0b",
                "spine": [
                    {
                        "path": "docs/arch.md",
                        "label": "Arch Spec",
                        "side": "upstream",
                        "branches": [
                            { "path": "docs/campaign_plan.md", "relation": "plans", "relation_alias": "规划" }
                        ]
                    },
                    {
                        "path": "src/core/engine.rs",
                        "relation": "implements",
                        "relation_alias": "实现",
                        "note": "Core state machine",
                        "note_alias": "核心状态机"
                    }
                ],
                "cross_links": [
                    { "from_path": "src/core/engine.rs", "to_path": "src/core/api.rs", "label": "exposes", "label_alias": "对外暴露" }
                ]
            }),
        );
        let vein_id = created["id"].as_str().unwrap().to_string();
        assert_eq!(created["layout"], "logic");
        assert_eq!(created["title_alias"], "架构到接口链路");
        assert_eq!(created["rationale_alias"], "设计规范驱动核心引擎与接口层。");
        assert_eq!(created["spine"][1]["relation_alias"], "实现");
        assert_eq!(created["spine"][1]["note_alias"], "核心状态机");
        assert_eq!(created["cross_links"][0]["label_alias"], "对外暴露");
        // pin_to_ide_rules defaults to true and is omitted by skip_serializing_if = "is_true"
        assert!(created.get("pin_to_ide_rules").is_none());
        assert!(created.get("human_locked").is_none());

        let list_compact = call_mcp_jsonrpc(
            &store,
            502,
            "manage_vein",
            json!({ "action": "list", "project": pid }),
        );
        assert_eq!(list_compact["total_count"], 1);
        assert_eq!(list_compact["stale_count"], 0);
        let compact_item = &list_compact["items"][0];
        assert_eq!(compact_item["id"], vein_id);
        assert_eq!(compact_item["freshness"], "fresh");
        assert_eq!(compact_item["total_nodes"], 3);
        assert_eq!(compact_item["pin_to_ide_rules"], true);
        assert_eq!(compact_item["human_locked"], false);
        assert!(compact_item["l1_line"]
            .as_str()
            .unwrap()
            .contains("docs/arch.md"));
        assert!(compact_item.get("spine").is_none());

        let list_full = call_mcp_jsonrpc(
            &store,
            503,
            "manage_vein",
            json!({ "action": "list", "project": pid, "format": "full" }),
        );
        assert_eq!(list_full["items"][0]["spine"].as_array().unwrap().len(), 2);
        assert_eq!(
            list_full["items"][0]["covered_paths"]
                .as_array()
                .unwrap()
                .len(),
            4
        );

        let fetched = call_mcp_jsonrpc(
            &store,
            504,
            "manage_vein",
            json!({ "action": "get", "project": pid, "vein_id": vein_id }),
        );
        assert_eq!(fetched["id"], vein_id);
        assert_eq!(fetched["freshness"], "fresh");
        assert!(fetched["card_markdown"]
            .as_str()
            .unwrap()
            .contains("Cross-branch links:"));

        let matched = call_mcp_jsonrpc(
            &store,
            505,
            "manage_vein",
            json!({
                "action": "match",
                "project": pid,
                "path": "src/core/api.rs",
                "max_chars": 120
            }),
        );
        assert_eq!(matched["matched_count"], 1);
        assert_eq!(matched["matches"][0]["vein_id"], vein_id);
        assert!(matched["card_markdown"].as_str().unwrap().chars().count() <= 120);

        let updated_vein = call_mcp_jsonrpc(
            &store,
            506,
            "manage_vein",
            json!({
                "action": "update",
                "project": pid,
                "vein_id": vein_id,
                "title": "Architecture to API Chain v2",
                "title_alias": "",
                "rationale_alias": "更新后的中文原理说明",
                "layout": "bilateral",
                "color": "",
                "pin_to_ide_rules": false
            }),
        );
        assert_eq!(updated_vein["title"], "Architecture to API Chain v2");
        assert!(updated_vein.get("title_alias").is_none());
        assert_eq!(updated_vein["rationale_alias"], "更新后的中文原理说明");
        assert_eq!(updated_vein["layout"], "bilateral");
        assert!(updated_vein.get("color").is_none());
        assert_eq!(updated_vein["pin_to_ide_rules"], false);

        // AI cannot self-lock veins via MCP; only Human can lock/unlock
        assert!(dispatch_tool(
            &store,
            "manage_vein",
            &json!({ "action": "lock", "project": pid, "vein_id": vein_id })
        )
        .is_err());
        let locked_vein = store
            .set_causal_vein_lock(&pid, &vein_id, true, ChangeActor::Human)
            .unwrap();
        assert!(locked_vein.human_locked);

        // AI is strictly blocked from updating, deleting, or unlocking a human_locked vein
        assert!(dispatch_tool(
            &store,
            "manage_vein",
            &json!({
                "action": "update",
                "project": pid,
                "vein_id": vein_id,
                "title": "Illegal Tamper"
            })
        )
        .is_err());
        assert!(dispatch_tool(
            &store,
            "manage_vein",
            &json!({ "action": "delete", "project": pid, "vein_id": vein_id })
        )
        .is_err());
        assert!(dispatch_tool(
            &store,
            "manage_vein",
            &json!({ "action": "unlock", "project": pid, "vein_id": vein_id })
        )
        .is_err());

        // Unlocked vein can be deleted cleanly by AI
        let temp_vein = call_mcp_jsonrpc(
            &store,
            508,
            "manage_vein",
            json!({
                "action": "add",
                "project": pid,
                "title": "Temp Vein",
                "layout": "fishbone",
                "spine": [{ "path": "docs/arch.md" }]
            }),
        );
        let temp_vein_id = temp_vein["id"].as_str().unwrap().to_string();
        let del_res = call_mcp_jsonrpc(
            &store,
            509,
            "manage_vein",
            json!({ "action": "delete", "project": pid, "vein_id": temp_vein_id }),
        );
        assert_eq!(del_res["ok"], true);

        // 2. manage_todo related_docs add/update + get_todo automatically inlining veins_card & matched_vein_ids
        let stage = call_mcp_jsonrpc(
            &store,
            510,
            "manage_stage",
            json!({ "action": "add", "project": pid, "name": "Campaign Phase 1" }),
        );
        let stage_id = stage["id"].as_str().unwrap().to_string();

        // Add doc<->code links: one temporary planning link (should recommend mute) and one temporary task link (should recommend delete)
        let plan_link = call_mcp_jsonrpc(
            &store,
            511,
            "manage_node_link",
            json!({
                "action": "add",
                "project": pid,
                "from_path": "docs/campaign_plan.md",
                "to_path": "src/core/engine.rs",
                "label": "指导实现"
            }),
        );
        let plan_link_id = plan_link["id"].as_str().unwrap().to_string();
        let temp_link = call_mcp_jsonrpc(
            &store,
            512,
            "manage_node_link",
            json!({
                "action": "add",
                "project": pid,
                "from_path": "docs/arch.md",
                "to_path": "src/core/api.rs",
                "label": "临时待迁移"
            }),
        );
        let temp_link_id = temp_link["id"].as_str().unwrap().to_string();

        // Bind docs/arch.md to stage so stage-done also picks up temp_link
        call_mcp_jsonrpc(
            &store,
            513,
            "update_node_meta",
            json!({ "project": pid, "node_path": "docs/arch.md", "stage_id": stage_id }),
        );

        let todo_with_docs = call_mcp_jsonrpc(
            &store,
            514,
            "manage_todo",
            json!({
                "action": "add",
                "project": pid,
                "title": "Implement Engine Rules",
                "node_path": "src/core/engine.rs",
                "stage_id": stage_id,
                "related_docs": ["docs/campaign_plan.md"]
            }),
        );
        let tid = todo_with_docs["id"].as_str().unwrap().to_string();
        assert_eq!(todo_with_docs["related_docs"], json!(["docs/campaign_plan.md"]));

        // get_todo automatically inlines veins_card and matched_vein_ids
        let handoff = call_mcp_jsonrpc(
            &store,
            515,
            "get_todo",
            json!({ "project": pid, "todo_id": tid }),
        );
        assert_eq!(handoff["matched_vein_ids"], json!([vein_id]));
        assert!(handoff["veins_card"]
            .as_str()
            .unwrap()
            .contains("Architecture to API Chain v2"));

        // Updating todo without related_docs keeps existing related_docs intact
        let todo_keep = call_mcp_jsonrpc(
            &store,
            516,
            "manage_todo",
            json!({
                "action": "update",
                "project": pid,
                "todo_id": tid,
                "priority": "high"
            }),
        );
        assert_eq!(todo_keep["related_docs"], json!(["docs/campaign_plan.md"]));

        // Updating related_docs replaces them; marking done emits link_review_hints
        let todo_done = call_mcp_jsonrpc(
            &store,
            517,
            "manage_todo",
            json!({
                "action": "update",
                "project": pid,
                "todo_id": tid,
                "status": "done",
                "related_docs": ["docs/campaign_plan.md", "docs/arch.md"]
            }),
        );
        assert_eq!(
            todo_done["related_docs"],
            json!(["docs/campaign_plan.md", "docs/arch.md"])
        );
        let todo_hints = todo_done["link_review_hints"].as_array().unwrap();
        assert_eq!(todo_hints.len(), 2);
        assert_eq!(todo_hints[0]["link_id"], temp_link_id);
        assert_eq!(todo_hints[0]["recommended_action"], "delete");
        assert_eq!(todo_hints[1]["link_id"], plan_link_id);
        assert_eq!(todo_hints[1]["recommended_action"], "mute");

        // Passing related_docs: [] clears related_docs
        let todo_cleared = call_mcp_jsonrpc(
            &store,
            518,
            "manage_todo",
            json!({
                "action": "update",
                "project": pid,
                "todo_id": tid,
                "related_docs": []
            }),
        );
        assert!(todo_cleared.get("related_docs").is_none());

        // 3. manage_stage status="done" emits link_review_hints
        let stage_done = call_mcp_jsonrpc(
            &store,
            519,
            "manage_stage",
            json!({
                "action": "update",
                "project": pid,
                "stage_id": stage_id,
                "status": "done",
                "progress": 100
            }),
        );
        let stage_hints = stage_done["link_review_hints"].as_array().unwrap();
        assert_eq!(stage_hints.len(), 2);
        assert_eq!(stage_hints[0]["link_id"], temp_link_id);
        assert_eq!(stage_hints[0]["recommended_action"], "delete");
        assert_eq!(stage_hints[1]["link_id"], plan_link_id);
        assert_eq!(stage_hints[1]["recommended_action"], "mute");

        // 4. inspect_git(status) runs 4-source Doc-Drift Radar even when arch_guardrails AND node_links are empty!
        let git_root = base.join("git_repo_vein_only");
        std::fs::create_dir_all(git_root.join("docs")).unwrap();
        std::fs::create_dir_all(git_root.join("src")).unwrap();
        std::fs::write(git_root.join("docs/spec.md"), "# Spec\n").unwrap();
        std::fs::write(git_root.join("src/engine.rs"), "pub fn run() {}\n").unwrap();
        assert!(run_git_test(&git_root, &["init", "-b", "main"]));
        assert!(run_git_test(&git_root, &["config", "user.name", "MCP Tester"]));
        assert!(run_git_test(&git_root, &["config", "user.email", "mcp@ambervein.local"]));
        assert!(run_git_test(&git_root, &["add", "."]));
        assert!(run_git_test(&git_root, &["commit", "-m", "init"]));

        let gp = store
            .create_project(
                "VeinOnlyGit".to_string(),
                git_root.to_string_lossy().to_string(),
                "software_dev".to_string(),
                String::new(),
            )
            .unwrap();
        let _ = call_mcp_jsonrpc(
            &store,
            520,
            "manage_vein",
            json!({
                "action": "add",
                "project": gp.id,
                "title": "Spec to Engine",
                "layout": "logic",
                "spine": [
                    { "path": "docs/spec.md" },
                    { "path": "src" }
                ]
            }),
        );
        // Add a new file under `src/` (structural change) without touching `docs/spec.md`; zero guardrails & zero node_links!
        std::fs::write(git_root.join("src/added_module.rs"), "pub fn extra() {}\n").unwrap();

        let git_status = call_mcp_jsonrpc(
            &store,
            521,
            "inspect_git",
            json!({ "action": "status", "project": gp.id }),
        );
        let drift_arr = git_status["doc_drift_advisories"]
            .as_array()
            .expect("inspect_git(status) must emit CausalVein doc_drift_advisories even with empty guardrails & node_links");
        assert!(drift_arr
            .iter()
            .any(|a| a["doc_path"] == "docs/spec.md" && a["source"] == "causal_vein"));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn mcp_campaign_f0_compact_json_get_project_cold_start_dedup_and_done_action_required() {
        use ambervein_core::{IdeGitMode, IdeSyncConfig, IdeSyncTarget};

        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!("ambervein_mcp_f0_{}", ts));
        let repo = base.join("repo");
        std::fs::create_dir_all(repo.join("src/core")).unwrap();
        std::fs::create_dir_all(repo.join("other")).unwrap();
        std::fs::create_dir_all(repo.join("docs")).unwrap();
        std::fs::write(repo.join("src/core/engine.rs"), "pub fn engine_run() {}\n").unwrap();
        std::fs::write(repo.join("src/core/helper.rs"), "pub fn help() {}\n").unwrap();
        std::fs::write(repo.join("other/misc.rs"), "pub fn misc() {}\n").unwrap();
        std::fs::write(repo.join("docs/spec.md"), "# Spec\n").unwrap();

        let git_ok = run_git_test(&repo, &["init", "-b", "main"]);
        assert!(git_ok, "git must be available for Campaign F0 MCP tests");
        assert!(run_git_test(&repo, &["config", "user.name", "F0 QA"]));
        assert!(run_git_test(&repo, &["config", "user.email", "f0@ambervein.local"]));
        assert!(run_git_test(&repo, &["config", "commit.gpgsign", "false"]));
        assert!(run_git_test(&repo, &["add", "."]));
        assert!(run_git_test(&repo, &["commit", "-m", "init"]));

        let store_path = base.join("store.json");
        let store = ProjectStore::open(&store_path).unwrap();
        let proj = store
            .create_project(
                "CampaignF0".to_string(),
                repo.to_string_lossy().to_string(),
                "software_dev".to_string(),
                String::new(),
            )
            .unwrap();
        let pid = proj.id.clone();

        // 1. Global compact JSON: JSON-RPC tools/call text payload has NO pretty indentation (`\n  `)
        let raw_list_resp = handle_jsonrpc_line(
            &store,
            &json!({
                "jsonrpc": "2.0",
                "id": 701,
                "method": "tools/call",
                "params": { "name": "list_projects", "arguments": {} }
            })
            .to_string(),
        )
        .unwrap()
        .unwrap();
        let raw_text = raw_list_resp["result"]["content"][0]["text"].as_str().unwrap();
        assert!(
            !raw_text.contains("\n  "),
            "MCP tools/call payload must be compact JSON without pretty indentation"
        );
        let parsed_list: Value = serde_json::from_str(raw_text).unwrap();
        assert_eq!(parsed_list.as_array().unwrap().len(), 1);

        // 2. Cold-start SOP triggers on unorganized project for BOTH get_project and scan_project
        // Default (English baseline) emits English 4-Step SOP; switching project alias_language to zh-CN emits Chinese SOP.
        let gp_cold = call_mcp_jsonrpc(&store, 702, "get_project", json!({ "project": pid }));
        assert_eq!(gp_cold["mode"], "compact");
        assert!(gp_cold["cold_start_canvas_sop"]
            .as_str()
            .unwrap_or("")
            .contains("4-Step Vein Map Organization SOP"));
        let scan_cold = call_mcp_jsonrpc(&store, 703, "scan_project", json!({ "project": pid }));
        assert!(scan_cold["cold_start_canvas_sop"]
            .as_str()
            .unwrap_or("")
            .contains("4-Step Vein Map Organization SOP"));

        let set_lang = call_mcp_jsonrpc(
            &store,
            704,
            "manage_project",
            json!({ "action": "set_settings", "project": pid, "alias_language": "zh-CN" }),
        );
        assert_eq!(set_lang["alias_language"], "zh-CN");
        let gp_cold_zh = call_mcp_jsonrpc(&store, 705, "get_project", json!({ "project": pid }));
        assert!(gp_cold_zh["cold_start_canvas_sop"]
            .as_str()
            .unwrap_or("")
            .contains("4 步 SOP"));
        let clear_lang = call_mcp_jsonrpc(
            &store,
            706,
            "manage_project",
            json!({ "action": "set_settings", "project": pid, "alias_language": "" }),
        );
        assert!(clear_lang["alias_language"].is_null());

        // 3. Seed 22 reviews, 2 active + 1 done todo, aliases/notes/orders/stage_links/vein -> test compact vs full
        for i in 1..=22 {
            call_mcp_jsonrpc(
                &store,
                710 + i,
                "manage_review",
                json!({
                    "action": "add",
                    "project": pid,
                    "title": format!("Review {}", i),
                    "conclusion": format!("Body {}", i)
                }),
            );
        }
        let t_active = call_mcp_jsonrpc(
            &store,
            740,
            "manage_todo",
            json!({
                "action": "add",
                "project": pid,
                "title": "Active Engine Task",
                "node_path": "src/core/engine.rs",
                "dispatch_mode": "open_for_ai"
            }),
        );
        let tid_active = t_active["id"].as_str().unwrap().to_string();
        let t_done = call_mcp_jsonrpc(
            &store,
            741,
            "manage_todo",
            json!({
                "action": "add",
                "project": pid,
                "title": "Done Helper Task",
                "node_path": "src/core/helper.rs"
            }),
        );
        let tid_done = t_done["id"].as_str().unwrap().to_string();
        let done_clean = call_mcp_jsonrpc(
            &store,
            742,
            "manage_todo",
            json!({
                "action": "update",
                "project": pid,
                "todo_id": tid_done,
                "status": "done"
            }),
        );
        assert!(
            done_clean.get("action_required").is_none(),
            "Clean L0 todo must omit action_required"
        );

        // Organize canvas (3 aliases + 1 note + 1 vein) -> suppresses cold_start_canvas_sop
        call_mcp_jsonrpc(
            &store,
            743,
            "set_node_aliases",
            json!({
                "project": pid,
                "entries": [
                    { "node_path": "src", "alias": "源码" },
                    { "node_path": "docs", "alias": "文档" },
                    { "node_path": "other", "alias": "其他" }
                ]
            }),
        );
        call_mcp_jsonrpc(
            &store,
            744,
            "update_node_meta",
            json!({ "project": pid, "node_path": "src/core/engine.rs", "note": "核心引擎" }),
        );
        let vein_val = call_mcp_jsonrpc(
            &store,
            745,
            "manage_vein",
            json!({
                "action": "add",
                "project": pid,
                "title": "Spec Drives Engine",
                "layout": "logic",
                "rationale": "Spec drives core engine.",
                "spine": [
                    { "path": "docs/spec.md" },
                    { "path": "src/core/engine.rs", "relation": "implements" }
                ]
            }),
        );
        let vein_id = vein_val["id"].as_str().unwrap().to_string();

        // Cold-start SOP is now suppressed in both get_project and scan_project
        let gp_compact = call_mcp_jsonrpc(&store, 746, "get_project", json!({ "project": pid }));
        assert_eq!(gp_compact["mode"], "compact");
        assert!(gp_compact.get("cold_start_canvas_sop").is_none());
        let scan_org = call_mcp_jsonrpc(&store, 747, "scan_project", json!({ "project": pid }));
        assert!(scan_org.get("cold_start_canvas_sop").is_none());

        // Verify compact mode: default reviews_limit=10, done todos filtered, raw fields omitted with counts
        assert_eq!(gp_compact["reviews_total"], 22);
        assert_eq!(gp_compact["reviews"].as_array().unwrap().len(), 10);
        assert_eq!(gp_compact["reviews_truncated"], true);
        assert_eq!(gp_compact["todo_total_count"], 2);
        assert_eq!(gp_compact["todo_done_count"], 1);
        assert_eq!(gp_compact["todos_done_omitted"], true);
        assert_eq!(gp_compact["todos"].as_array().unwrap().len(), 1);
        assert_eq!(gp_compact["todos"][0]["id"], tid_active);
        for omitted in [
            "node_aliases",
            "node_notes",
            "node_links",
            "node_orders",
            "node_stage_links",
            "arch_guardrails",
            "causal_veins",
            "guardrail_changelog",
        ] {
            assert!(
                gp_compact.get(omitted).is_none(),
                "compact get_project must omit {}",
                omitted
            );
        }
        assert_eq!(gp_compact["node_aliases_count"], 3);
        assert_eq!(gp_compact["node_notes_count"], 1);
        assert_eq!(gp_compact["node_links_count"], 0);
        assert_eq!(gp_compact["node_orders_count"], 0);
        assert_eq!(gp_compact["node_stage_links_count"], 0);
        assert_eq!(gp_compact["arch_guardrails_count"], 0);
        assert_eq!(gp_compact["causal_veins_count"], 1);
        assert_eq!(gp_compact["guardrail_changelog_count"], 0);
        assert_eq!(gp_compact["omitted_fields"].as_array().unwrap().len(), 8);

        // Verify full mode: default reviews_limit=20, all todos + raw maps returned
        let gp_full = call_mcp_jsonrpc(
            &store,
            748,
            "get_project",
            json!({ "project": pid, "mode": "full" }),
        );
        assert_eq!(gp_full["mode"], "full");
        assert_eq!(gp_full["reviews"].as_array().unwrap().len(), 20);
        assert_eq!(gp_full["reviews_truncated"], true);
        assert_eq!(gp_full["todos"].as_array().unwrap().len(), 2);
        assert_eq!(gp_full["node_aliases"]["src"], "源码");
        assert_eq!(gp_full["causal_veins"].as_array().unwrap().len(), 1);

        // Explicit reviews_limit=0 returns all 22 reviews even in compact mode
        let gp_all_rev = call_mcp_jsonrpc(
            &store,
            749,
            "get_project",
            json!({ "project": pid, "reviews_limit": 0 }),
        );
        assert_eq!(gp_all_rev["reviews"].as_array().unwrap().len(), 22);
        assert_eq!(gp_all_rev["reviews_truncated"], false);

        // Invalid mode strictly errors
        assert!(dispatch_tool(
            &store,
            "get_project",
            &json!({ "project": pid, "mode": "brief" })
        )
        .is_err());
        assert!(dispatch_tool(
            &store,
            "get_project",
            &json!({ "project": pid, "mode": "" })
        )
        .is_err());

        // 4. get_todo & claim 4-condition guardrail dedup (NEVER touches veins_card / matched_vein_ids)
        let gr = call_mcp_jsonrpc(
            &store,
            750,
            "manage_guardrails",
            json!({
                "action": "add",
                "project": pid,
                "title": "核心引擎入口",
                "why_it_matters": "禁止绕过核心引擎",
                "path": "src/core/engine.rs",
                "symbols": ["engine_run"],
                "when_to_use": "改动引擎",
                "anti_pattern": "禁直接绕过 engine_run"
            }),
        );
        let gr_id = gr["id"].as_str().unwrap().to_string();
        store
            .set_guardrail_origin(&pid, &gr_id, GuardrailOrigin::HumanLocked, ChangeActor::Human)
            .unwrap();

        // Sync CLAUDE.md + Cursor via Human actor on store
        store
            .sync_ide_guardrails(
                &pid,
                Some(IdeSyncConfig {
                    enabled: true,
                    targets: vec![IdeSyncTarget::ClaudeMd, IdeSyncTarget::Cursor],
                    include_pending: false,
                    include_logic_map: true,
                    git_mode: IdeGitMode::LocalExclude,
                    last_synced_at: None,
                    last_fingerprint: None,
                }),
                ChangeActor::Human,
            )
            .unwrap();

        let mut claude_session = McpSession {
            client_name: Some("claude-code".to_string()),
            claimed_labels: HashMap::new(),
        };
        let mut cursor_session = McpSession {
            client_name: Some("cursor".to_string()),
            claimed_labels: HashMap::new(),
        };
        let mut orca_session = McpSession {
            client_name: Some("orca".to_string()),
            claimed_labels: HashMap::new(),
        };
        let mut unknown_session = McpSession::default();

        // Happy path: claude-code gets deduped guardrails_card AND intact veins_card + matched_vein_ids!
        let handoff_dedup = dispatch_tool_with_session(
            &store,
            &mut claude_session,
            "get_todo",
            &json!({ "project": pid, "todo_id": tid_active }),
        )
        .unwrap();
        assert_eq!(handoff_dedup["guardrails_deduped"], true);
        assert_eq!(
            handoff_dedup["guardrails_card"],
            "guardrails: 1/1 matched, all fresh (synced in CLAUDE.md; call manage_guardrails(action=\"list\") if full text needed)"
        );
        assert_eq!(handoff_dedup["matched_vein_ids"], json!([vein_id]));
        assert!(handoff_dedup["veins_card"]
            .as_str()
            .unwrap()
            .contains("Spec Drives Engine"));

        // Claim with claude-code also dedups guardrails_card while preserving veins_card!
        let claimed_dedup = dispatch_tool_with_session(
            &store,
            &mut claude_session,
            "manage_todo",
            &json!({ "action": "claim", "project": pid, "todo_id": tid_active }),
        )
        .unwrap();
        assert_eq!(claimed_dedup["handoff"]["guardrails_deduped"], true);
        assert!(claimed_dedup["handoff"]["guardrails_card"]
            .as_str()
            .unwrap()
            .contains("synced in CLAUDE.md"));
        assert_eq!(claimed_dedup["handoff"]["matched_vein_ids"], json!([vein_id]));
        assert!(claimed_dedup["handoff"]["veins_card"]
            .as_str()
            .unwrap()
            .contains("Spec Drives Engine"));

        // Release claim for subsequent checks
        dispatch_tool_with_session(
            &store,
            &mut claude_session,
            "manage_todo",
            &json!({ "action": "release", "project": pid, "todo_id": tid_active }),
        )
        .unwrap();

        // Cursor / Orca / unknown hosts MUST fall back to full guardrails_card
        for sess in [&mut cursor_session, &mut orca_session, &mut unknown_session] {
            let h = dispatch_tool_with_session(
                &store,
                sess,
                "get_todo",
                &json!({ "project": pid, "todo_id": tid_active }),
            )
            .unwrap();
            assert!(h.get("guardrails_deduped").is_none());
            assert!(h["guardrails_card"]
                .as_str()
                .unwrap()
                .contains("src/core/engine.rs#engine_run"));
        }

        // Tampered CLAUDE.md on disk -> fallback
        let claude_file = repo.join("CLAUDE.md");
        let saved_claude = std::fs::read_to_string(&claude_file).unwrap();
        std::fs::write(
            &claude_file,
            saved_claude.replace("engine_run", "tampered_fn"),
        )
        .unwrap();
        let h_tampered = dispatch_tool_with_session(
            &store,
            &mut claude_session,
            "get_todo",
            &json!({ "project": pid, "todo_id": tid_active }),
        )
        .unwrap();
        assert!(h_tampered.get("guardrails_deduped").is_none());
        assert!(h_tampered["guardrails_card"]
            .as_str()
            .unwrap()
            .contains("src/core/engine.rs#engine_run"));

        // Deleted CLAUDE.md on disk -> fallback (and never recreated)
        std::fs::remove_file(&claude_file).unwrap();
        let h_deleted = dispatch_tool_with_session(
            &store,
            &mut claude_session,
            "get_todo",
            &json!({ "project": pid, "todo_id": tid_active }),
        )
        .unwrap();
        assert!(h_deleted.get("guardrails_deduped").is_none());
        assert!(!claude_file.exists());

        // Restore CLAUDE.md -> dedup works again
        std::fs::write(&claude_file, &saved_claude).unwrap();
        let h_restored = dispatch_tool_with_session(
            &store,
            &mut claude_session,
            "get_todo",
            &json!({ "project": pid, "todo_id": tid_active }),
        )
        .unwrap();
        assert_eq!(h_restored["guardrails_deduped"], true);

        // Fingerprint drift (simulate out-of-band store update with stale last_fingerprint) -> fallback
        let saved_store_raw = std::fs::read_to_string(&store_path).unwrap();
        let mut store_json: Value = serde_json::from_str(&saved_store_raw).unwrap();
        store_json["projects"][0]["ide_sync"]["last_fingerprint"] =
            json!("drifted_fingerprint_000000");
        std::fs::write(
            &store_path,
            serde_json::to_string_pretty(&store_json).unwrap(),
        )
        .unwrap();
        let h_drifted = dispatch_tool_with_session(
            &store,
            &mut claude_session,
            "get_todo",
            &json!({ "project": pid, "todo_id": tid_active }),
        )
        .unwrap();
        assert!(
            h_drifted.get("guardrails_deduped").is_none(),
            "fingerprint drift must prevent guardrail dedup"
        );
        // Re-sync via store so fingerprint matches disk again
        store
            .sync_ide_guardrails(&pid, None, ChangeActor::Human)
            .unwrap();
        assert_eq!(
            dispatch_tool_with_session(
                &store,
                &mut claude_session,
                "get_todo",
                &json!({ "project": pid, "todo_id": tid_active })
            )
            .unwrap()["guardrails_deduped"],
            true
        );

        // Uncompiled pending (ai_discovered) guardrail with include_pending=false -> fallback
        let gr_pending = call_mcp_jsonrpc(
            &store,
            754,
            "manage_guardrails",
            json!({
                "action": "add",
                "project": pid,
                "title": "待确认护栏",
                "why_it_matters": "尚未人工锁定",
                "path": "src/core/helper.rs",
                "symbols": ["help"],
                "when_to_use": "改动 helper",
                "anti_pattern": "禁绕过 help"
            }),
        );
        let gr_pending_id = gr_pending["id"].as_str().unwrap().to_string();
        let h_pending = dispatch_tool_with_session(
            &store,
            &mut claude_session,
            "get_todo",
            &json!({ "project": pid, "todo_id": tid_active }),
        )
        .unwrap();
        assert!(h_pending.get("guardrails_deduped").is_none());
        call_mcp_jsonrpc(
            &store,
            755,
            "manage_guardrails",
            json!({ "action": "delete", "project": pid, "guardrail_id": gr_pending_id }),
        );

        // Stale guardrail on disk (rename symbol inside engine.rs) -> fallback
        std::fs::write(repo.join("src/core/engine.rs"), "pub fn renamed_fn() {}\n").unwrap();
        let h_stale = dispatch_tool_with_session(
            &store,
            &mut claude_session,
            "get_todo",
            &json!({ "project": pid, "todo_id": tid_active }),
        )
        .unwrap();
        assert!(h_stale.get("guardrails_deduped").is_none());
        assert!(h_stale["guardrails_card"]
            .as_str()
            .unwrap()
            .contains("[STALE"));
        // Restore engine.rs clean
        assert!(run_git_test(&repo, &["checkout", "--", "src/core/engine.rs"]));

        // 5. manage_todo(done) action_required end-to-end:
        //    5a) Dirty workspace isolation: other/ has new file, scoped todo on src/core/helper.rs has 1 tiny edit -> NO action_required!
        std::fs::write(repo.join("other/unrelated_new.rs"), "pub fn u() {}\n").unwrap();
        std::fs::write(repo.join("src/core/helper.rs"), "pub fn help() { let _ = 1; }\n").unwrap();
        let t_iso = call_mcp_jsonrpc(
            &store,
            760,
            "manage_todo",
            json!({
                "action": "add",
                "project": pid,
                "title": "Small Helper Tweak",
                "node_path": "src/core/helper.rs"
            }),
        );
        let done_iso = call_mcp_jsonrpc(
            &store,
            761,
            "manage_todo",
            json!({
                "action": "update",
                "project": pid,
                "todo_id": t_iso["id"],
                "status": "done"
            }),
        );
        assert!(
            done_iso.get("action_required").is_none(),
            "dirty other/ must not trigger action_required on scoped L0 todo"
        );

        //    5b) Scoped guardrail anchor touched (`src/core/engine.rs`) + structural file under `src/core/` -> action_required emitted!
        std::fs::write(
            repo.join("src/core/engine.rs"),
            "pub fn engine_run() { let _ = 2; }\n",
        )
        .unwrap();
        std::fs::write(repo.join("src/core/new_mod.rs"), "pub fn nm() {}\n").unwrap();
        let t_l1 = call_mcp_jsonrpc(
            &store,
            762,
            "manage_todo",
            json!({
                "action": "add",
                "project": pid,
                "title": "Core Structural & Guardrail Change",
                "node_path": "src/core"
            }),
        );
        let done_l1 = call_mcp_jsonrpc(
            &store,
            763,
            "manage_todo",
            json!({
                "action": "update",
                "project": pid,
                "todo_id": t_l1["id"],
                "status": "done"
            }),
        );
        let ar = done_l1["action_required"]
            .as_str()
            .expect("scoped guardrail + structural changes must emit action_required");
        assert!(ar.contains("guardrail anchor touched"));
        assert!(ar.contains("1 added/deleted/renamed file(s) in scope"));
        assert!(ar.contains("(judge L0/L1 strictly by files you changed)"));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn mcp_manage_vein_perspective_symbol_and_impact_radius() {
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!("ambervein_mcp_f1_{}", ts));
        let repo = base.join("repo");
        std::fs::create_dir_all(repo.join("src")).unwrap();
        std::fs::write(repo.join("src/models.rs"), "pub struct Model;\n").unwrap();
        std::fs::write(repo.join("src/store.rs"), "pub fn save_model() {}\n").unwrap();
        std::fs::write(repo.join("src/api.rs"), "pub fn handle() {}\n").unwrap();

        let store = ProjectStore::open(base.join("store.json")).unwrap();
        let proj = store
            .create_project(
                "MCP F1".to_string(),
                repo.to_string_lossy().to_string(),
                "software_dev".to_string(),
                String::new(),
            )
            .unwrap();

        // 1. Add vein with perspective="data" and path#symbol
        let v_data = dispatch_tool(
            &store,
            "manage_vein",
            &json!({
                "action": "add",
                "project": proj.id,
                "title": "Data Contract Flow",
                "layout": "logic",
                "perspective": "data",
                "spine": [
                    { "path": "src/models.rs#Model" },
                    { "path": "src/store.rs#save_model", "relation": "persists" },
                    { "path": "src/api.rs#missing_sym", "relation": "serves" }
                ]
            }),
        )
        .unwrap();
        let v_data_id = v_data["id"].as_str().unwrap().to_string();
        assert_eq!(v_data["perspective"], "data");
        assert_eq!(v_data["spine"][0]["path"], "src/models.rs");
        assert_eq!(v_data["spine"][0]["symbol"], "Model");

        // 2. Add second vein with perspective="flow"
        let v_flow = dispatch_tool(
            &store,
            "manage_vein",
            &json!({
                "action": "add",
                "project": proj.id,
                "title": "Request Flow",
                "layout": "logic",
                "perspective": "flow",
                "spine": [{ "path": "src/api.rs#handle" }]
            }),
        )
        .unwrap();
        assert_eq!(v_flow["perspective"], "flow");

        // 3. List filtered by perspective="data" reports stale_symbols
        let list_data = dispatch_tool(
            &store,
            "manage_vein",
            &json!({
                "action": "list",
                "project": proj.id,
                "perspective": "data"
            }),
        )
        .unwrap();
        assert_eq!(list_data["total_count"], 1);
        assert_eq!(list_data["stale_count"], 1);
        assert_eq!(list_data["items"][0]["perspective"], "data");
        assert_eq!(
            list_data["items"][0]["stale_symbols"],
            json!(["src/api.rs#missing_sym"])
        );

        // 4. Update clears perspective with ""
        let cleared = dispatch_tool(
            &store,
            "manage_vein",
            &json!({
                "action": "update",
                "project": proj.id,
                "vein_id": v_data_id,
                "perspective": ""
            }),
        )
        .unwrap();
        assert!(cleared.get("perspective").is_none());

        // 5. Impact action computes 1-2 hop downstream from src/models.rs
        let impact = dispatch_tool(
            &store,
            "manage_vein",
            &json!({
                "action": "impact",
                "project": proj.id,
                "paths": ["src/models.rs"],
                "max_hops": 2
            }),
        )
        .unwrap();
        assert_eq!(impact["total_impacted_count"], 2);
        assert_eq!(impact["hop1_nodes"][0]["path"], "src/store.rs");
        assert_eq!(impact["hop2_nodes"][0]["path"], "src/api.rs");
        assert_eq!(impact["affected_vein_ids"], json!([v_data_id]));

        // Single-path fallback on impact works too & empty arrays serialize explicitly as []
        let impact_single = dispatch_tool(
            &store,
            "manage_vein",
            &json!({
                "action": "impact",
                "project": proj.id,
                "path": "src/models.rs",
                "max_hops": 1
            }),
        )
        .unwrap();
        assert_eq!(impact_single["total_impacted_count"], 1);
        assert_eq!(impact_single["hop1_nodes"][0]["path"], "src/store.rs");
        assert_eq!(impact_single["hop2_nodes"], json!([]));
        assert_eq!(impact_single["affected_guardrail_ids"], json!([]));

        // 6. Empty string perspective="" is accepted cleanly on add and list (matching advertised schema)
        let v_empty_p = dispatch_tool(
            &store,
            "manage_vein",
            &json!({
                "action": "add",
                "project": proj.id,
                "title": "Unscoped Vein",
                "layout": "logic",
                "perspective": "",
                "spine": [{ "path": "src/models.rs" }]
            }),
        )
        .unwrap();
        assert!(v_empty_p.get("perspective").is_none());

        let list_all_empty_p = dispatch_tool(
            &store,
            "manage_vein",
            &json!({
                "action": "list",
                "project": proj.id,
                "perspective": ""
            }),
        )
        .unwrap();
        assert_eq!(list_all_empty_p["total_count"], 3);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn mcp_review_workbench_verification_pins_evidences_handoff_and_guards() {
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!("ambervein_mcp_f2_{}", ts));
        let repo = base.join("repo");
        std::fs::create_dir_all(repo.join("src")).unwrap();
        std::fs::create_dir_all(repo.join("artifacts")).unwrap();
        std::fs::write(repo.join("src/core.rs"), "pub fn process() {}\n").unwrap();
        std::fs::write(repo.join("src/pins_target.rs"), "pub fn check_pin() {}\n").unwrap();
        std::fs::write(repo.join("artifacts/shot.png"), b"png").unwrap();

        let store = ProjectStore::open(base.join("store.json")).unwrap();
        let proj = store
            .create_project(
                "MCP F2 Workbench".to_string(),
                repo.to_string_lossy().to_string(),
                "software_dev".to_string(),
                String::new(),
            )
            .unwrap();

        // Register a CausalVein covering `src/pins_target.rs` (NOT `src/core.rs`)
        let vein = dispatch_tool(
            &store,
            "manage_vein",
            &json!({
                "action": "add",
                "project": proj.id,
                "title": "Pin Target Causal Flow",
                "layout": "logic",
                "spine": [
                    { "path": "src/pins_target.rs#check_pin" }
                ]
            }),
        )
        .unwrap();
        let vein_id = vein["id"].as_str().unwrap().to_string();

        // 1. Ordinary todo has ZERO extra tokens on get_todo (open_review_pins_count omitted, empty vecs omitted)
        let plain_todo = dispatch_tool(
            &store,
            "manage_todo",
            &json!({
                "action": "add",
                "project": proj.id,
                "title": "Plain Todo",
                "node_path": "src/core.rs"
            }),
        )
        .unwrap();
        assert!(plain_todo.get("verification_matrix").is_none());
        assert!(plain_todo.get("review_pins").is_none());
        assert!(plain_todo.get("evidences").is_none());

        let plain_handoff = dispatch_tool(
            &store,
            "get_todo",
            &json!({
                "project": proj.id,
                "todo_id": plain_todo["id"]
            }),
        )
        .unwrap();
        assert!(
            plain_handoff.get("open_review_pins_count").is_none(),
            "F0 zero-token: open_review_pins_count must be omitted when 0"
        );
        assert!(plain_handoff.get("veins_card").is_none());

        // 2. Add todo with verification_matrix, review_pins, and evidences
        let rich_todo = dispatch_tool(
            &store,
            "manage_todo",
            &json!({
                "action": "add",
                "project": proj.id,
                "title": "Review Workbench Todo",
                "node_path": "src/core.rs",
                "verification_matrix": [
                    {
                        "scenario": "Happy path",
                        "expected": "Returns 200 OK",
                        "command": "cargo test --workspace",
                        "status": "pass"
                    },
                    {
                        "scenario": "Traversal guard",
                        "expected": "Rejects ../ paths"
                    }
                ],
                "review_pins": [
                    {
                        "target": "src\\pins_target.rs:L10-L22",
                        "comment": "Check null boundary here",
                        "vein_id": vein_id
                    },
                    {
                        "target": "src/core.rs#process",
                        "comment": "Add doc comment"
                    }
                ],
                "evidences": [
                    {
                        "path": "artifacts\\shot.png",
                        "label": "UI screenshot"
                    },
                    {
                        "path": "artifacts/run.log"
                    }
                ]
            }),
        )
        .unwrap();
        let todo_id = rich_todo["id"].as_str().unwrap().to_string();
        assert_eq!(rich_todo["verification_matrix"].as_array().unwrap().len(), 2);
        assert!(rich_todo["verification_matrix"][0]["id"]
            .as_str()
            .unwrap()
            .starts_with("ver-"));
        assert_eq!(rich_todo["verification_matrix"][1]["status"], "pending");

        let pins = rich_todo["review_pins"].as_array().unwrap();
        assert_eq!(pins.len(), 2);
        let pin1_id = pins[0]["id"].as_str().unwrap().to_string();
        let pin2_id = pins[1]["id"].as_str().unwrap().to_string();
        assert!(pin1_id.starts_with("pin-"));
        assert_eq!(pins[0]["target"], "src/pins_target.rs:L10-L22");
        assert_eq!(pins[0]["resolved"], false);
        assert!(pins[0].get("resolved_at").is_none());

        let evs = rich_todo["evidences"].as_array().unwrap();
        assert_eq!(evs.len(), 2);
        assert_eq!(evs[0]["path"], "artifacts/shot.png");
        assert_eq!(evs[0]["kind"], "image");
        assert_eq!(evs[1]["kind"], "log");

        // 3. Updating status/context WITHOUT passing review_pins (and also passing null) preserves existing pins, matrix, and evidences!
        let after_ctx_update = dispatch_tool(
            &store,
            "manage_todo",
            &json!({
                "action": "update",
                "project": proj.id,
                "todo_id": todo_id,
                "status": "review",
                "context": "共识：保留人工审查钉",
                "review_pins": null,
                "verification_matrix": null,
                "evidences": null
            }),
        )
        .unwrap();
        assert_eq!(after_ctx_update["review_pins"].as_array().unwrap().len(), 2);
        assert_eq!(
            after_ctx_update["verification_matrix"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert_eq!(after_ctx_update["evidences"].as_array().unwrap().len(), 2);

        // 4. get_todo returns open_review_pins_count=2, includes open pin paths in veins_card matching, and lists open pins in resume_prompt
        let handoff = dispatch_tool(
            &store,
            "get_todo",
            &json!({
                "project": proj.id,
                "todo_id": todo_id,
                "include_resume_prompt": true
            }),
        )
        .unwrap();
        assert_eq!(handoff["open_review_pins_count"], 2);
        assert_eq!(handoff["matched_vein_ids"], json!([vein_id]));
        assert!(handoff["veins_card"]
            .as_str()
            .unwrap()
            .contains("Pin Target Causal Flow"));
        let resume = handoff["resume_prompt"].as_str().unwrap();
        assert!(resume.contains(&pin1_id));
        assert!(resume.contains("Check null boundary here"));

        // 5. resolve_pin_ids resolves ONLY the target pin and sets resolved_at without touching other pins
        let after_resolve = dispatch_tool(
            &store,
            "manage_todo",
            &json!({
                "action": "update",
                "project": proj.id,
                "todo_id": todo_id,
                "resolve_pin_ids": [pin1_id]
            }),
        )
        .unwrap();
        let pins_after = after_resolve["review_pins"].as_array().unwrap();
        assert_eq!(pins_after.len(), 2);
        assert_eq!(pins_after[0]["resolved"], true);
        assert!(pins_after[0]["resolved_at"]
            .as_str()
            .is_some_and(|s| !s.is_empty()));
        assert_eq!(pins_after[1]["resolved"], false);
        assert!(pins_after[1].get("resolved_at").is_none());

        // After resolving pin1 (which pointed at src/pins_target.rs), open_review_pins_count drops to 1
        // and src/pins_target.rs is no longer injected into veins_card matching
        let handoff_after_resolve = dispatch_tool(
            &store,
            "get_todo",
            &json!({
                "project": proj.id,
                "todo_id": todo_id
            }),
        )
        .unwrap();
        assert_eq!(handoff_after_resolve["open_review_pins_count"], 1);
        assert!(handoff_after_resolve.get("veins_card").is_none());

        // Resolve remaining pin -> open_review_pins_count omitted (0)
        let _ = dispatch_tool(
            &store,
            "manage_todo",
            &json!({
                "action": "update",
                "project": proj.id,
                "todo_id": todo_id,
                "resolve_pin_ids": [pin2_id]
            }),
        )
        .unwrap();
        let handoff_all_resolved = dispatch_tool(
            &store,
            "get_todo",
            &json!({
                "project": proj.id,
                "todo_id": todo_id
            }),
        )
        .unwrap();
        assert!(handoff_all_resolved.get("open_review_pins_count").is_none());

        // Explicit [] clears review_pins
        let cleared = dispatch_tool(
            &store,
            "manage_todo",
            &json!({
                "action": "update",
                "project": proj.id,
                "todo_id": todo_id,
                "review_pins": []
            }),
        )
        .unwrap();
        assert!(cleared.get("review_pins").is_none());

        // 6. Path traversal, URI schemes, and Windows drive prefixes are rejected cleanly
        for bad_target in [
            "../secret.rs:L1",
            "http://evil.com/a.png",
            "https://evil.com/x.rs#sym",
            "file:///etc/passwd",
            "C:\\Windows\\foo.txt",
            "C:/Windows/foo.txt:L5",
        ] {
            let err = dispatch_tool(
                &store,
                "manage_todo",
                &json!({
                    "action": "update",
                    "project": proj.id,
                    "todo_id": todo_id,
                    "review_pins": [{ "target": bad_target, "comment": "bad" }]
                }),
            );
            assert!(
                err.is_err(),
                "expected bad review_pin target '{}' to be rejected",
                bad_target
            );
        }

        for bad_ev in [
            "../secret.png",
            "http://evil.com/a.png",
            "C:\\Windows\\system32\\cmd.exe",
        ] {
            let err = dispatch_tool(
                &store,
                "manage_todo",
                &json!({
                    "action": "update",
                    "project": proj.id,
                    "todo_id": todo_id,
                    "evidences": [{ "path": bad_ev }]
                }),
            );
            assert!(
                err.is_err(),
                "expected bad evidence path '{}' to be rejected",
                bad_ev
            );
        }

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn mcp_manage_guardrails_discover_returns_ranked_candidates_without_mutating_store() {
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!("ambervein_mcp_discover_{}", ts));
        let repo = base.join("repo");
        std::fs::create_dir_all(repo.join("src")).unwrap();
        let pad = (0..35).map(|i| format!("// line {}\n", i)).collect::<String>();
        std::fs::write(
            repo.join("src/engine.ts"),
            format!("export function runCoreEngine() {{ return 1; }}\n{}", pad),
        )
        .unwrap();
        std::fs::write(
            repo.join("src/a.ts"),
            format!("import {{ runCoreEngine }} from './engine';\nexport const a = runCoreEngine();\n{}", pad),
        )
        .unwrap();
        std::fs::write(
            repo.join("src/b.ts"),
            format!("import {{ runCoreEngine }} from './engine';\nexport const b = runCoreEngine();\n{}", pad),
        )
        .unwrap();

        let store = ProjectStore::open(base.join("store.json")).unwrap();
        let proj = store
            .create_project(
                "DiscoverMCP".to_string(),
                repo.to_string_lossy().to_string(),
                "software_dev".to_string(),
                String::new(),
            )
            .unwrap();

        // Confirm tool schema advertises `discover`
        let tools = tool_definitions();
        let gr_tool = tools
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "manage_guardrails")
            .unwrap();
        let actions = gr_tool["inputSchema"]["properties"]["action"]["enum"]
            .as_array()
            .unwrap();
        assert!(actions.iter().any(|a| a == "discover"));

        let res = dispatch_tool(
            &store,
            "manage_guardrails",
            &json!({
                "action": "discover",
                "project": proj.id,
                "limit": 8,
                "locale": "en"
            }),
        )
        .unwrap();
        let candidates = res["candidates"].as_array().unwrap();
        assert!(!candidates.is_empty());
        assert_eq!(candidates[0]["path"], "src/engine.ts");
        assert!(candidates[0]["reference_count"].as_u64().unwrap() >= 2);
        assert!(res["ai_bootstrap_prompt"]
            .as_str()
            .unwrap()
            .contains("src/engine.ts"));
        // Read-only invariant: discover must never auto-insert guardrails
        assert!(store.get_project(&proj.id).unwrap().arch_guardrails.is_empty());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn mcp_rejects_non_object_json_with_invalid_request() {
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!("ambervein_mcp_invalid_req_{}", ts));
        std::fs::create_dir_all(&base).unwrap();
        let store = ProjectStore::open(base.join("store.json")).unwrap();
        let mut session = McpSession::default();

        for payload in ["[]", "42", "null", "\"hello\"", "true"] {
            let resp = handle_jsonrpc_line_with_session(&store, &mut session, payload)
                .unwrap()
                .unwrap_or_else(|| panic!("expected -32600 response for payload {}", payload));
            assert_eq!(resp["jsonrpc"], "2.0");
            assert!(resp["id"].is_null());
            assert_eq!(
                resp["error"]["code"], -32600,
                "expected -32600 Invalid Request for {}",
                payload
            );
        }

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn mcp_bounded_line_reader_rejects_oversized_line_and_recovers() {
        let input = format!("{}\n{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}}\r\n", "a".repeat(200));
        let mut cursor = io::Cursor::new(input.into_bytes());
        assert_eq!(
            read_bounded_jsonrpc_line(&mut cursor, 64).unwrap(),
            BoundedLine::TooLong
        );
        assert_eq!(
            read_bounded_jsonrpc_line(&mut cursor, 64).unwrap(),
            BoundedLine::Line("{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}".to_string())
        );
        assert_eq!(
            read_bounded_jsonrpc_line(&mut cursor, 64).unwrap(),
            BoundedLine::Eof
        );
    }

    #[test]
    fn mcp_node_meta_and_aliases_reject_human_locked_nodes() {
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!("ambervein_mcp_lock_meta_{}", ts));
        let repo = base.join("repo");
        std::fs::create_dir_all(repo.join("src")).unwrap();
        std::fs::write(repo.join("src/core.rs"), "pub fn init() {}\n").unwrap();

        let store = ProjectStore::open(base.join("store.json")).unwrap();
        let proj = store
            .create_project(
                "LockMetaMcp".to_string(),
                repo.to_string_lossy().to_string(),
                "software_dev".to_string(),
                String::new(),
            )
            .unwrap();
        store.set_node_lock(&proj.id, "src", true).unwrap();

        // AI MCP update_node_meta, set_node_aliases & manage_canvas_node(add) must fail on locked node & its descendants
        assert!(dispatch_tool(
            &store,
            "update_node_meta",
            &json!({ "project": proj.id, "node_path": "src/core.rs", "note": "tampered" })
        )
        .is_err());
        assert!(dispatch_tool(
            &store,
            "set_node_aliases",
            &json!({ "project": proj.id, "aliases": { "src/core.rs": "Tampered" } })
        )
        .is_err());
        assert!(dispatch_tool(
            &store,
            "manage_canvas_node",
            &json!({
                "action": "add",
                "project": proj.id,
                "parent_path": "src",
                "name": "core.rs",
                "display_name": "Tampered",
                "role": "blocker"
            })
        )
        .is_err());

        // Human API still succeeds on locked node
        store
            .set_node_note(&proj.id, "src/core.rs", "human note".to_string())
            .unwrap();
        assert_eq!(
            store
                .get_project(&proj.id)
                .unwrap()
                .node_notes
                .get("src/core.rs")
                .map(String::as_str),
            Some("human note")
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    fn rpc_call_tool(
        store: &ProjectStore,
        session: &mut McpSession,
        id: Value,
        tool: &str,
        arguments: Value,
    ) -> Value {
        let req = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": {
                "name": tool,
                "arguments": arguments
            }
        });
        handle_jsonrpc_line_with_session(store, session, &req.to_string())
            .unwrap()
            .expect("tools/call with id must return a JSON-RPC response")
    }

    fn parse_rpc_ok_payload(resp: &Value) -> Value {
        assert_ne!(
            resp["result"]["isError"], true,
            "expected successful tool call, got error: {}",
            resp
        );
        let text = resp["result"]["content"][0]["text"]
            .as_str()
            .expect("tool content[0].text must be a string");
        serde_json::from_str(text).expect("tool response text must be valid JSON")
    }

    #[test]
    fn mcp_jsonrpc_protocol_edge_cases_ids_bom_notifications_malformed_and_session_state() {
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!("ambervein_mcp_rpc_edge_{}", ts));
        let repo = base.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let store = ProjectStore::open(base.join("store.json")).unwrap();
        let mut session = McpSession::default();

        // 1. Empty, whitespace, CRLF, and BOM-only lines produce no response
        for blank in ["", "   ", "\r\n", "\t\n", "\u{FEFF}", "\u{FEFF}   \r\n"] {
            assert!(
                handle_jsonrpc_line_with_session(&store, &mut session, blank)
                    .unwrap()
                    .is_none(),
                "blank input {:?} should yield None",
                blank
            );
        }

        // 2. Malformed / truncated JSON yields -32700 Parse error with id: null
        for broken in ["{", "{\"jsonrpc\":\"2.0\",\"id\":1", "]", "not json at all"] {
            let err = handle_jsonrpc_line_with_session(&store, &mut session, broken)
                .unwrap()
                .unwrap();
            assert_eq!(err["jsonrpc"], "2.0");
            assert!(err["id"].is_null());
            assert_eq!(err["error"]["code"], -32700);
            assert!(err["error"]["message"]
                .as_str()
                .unwrap()
                .starts_with("Parse error:"));
        }

        // 3. BUG-06 fixed: valid non-object JSON payloads return JSON-RPC -32600 Invalid Request with id: null
        for non_obj in ["null", "42", "\"hello\"", "[]", "true"] {
            let err = handle_jsonrpc_line_with_session(&store, &mut session, non_obj)
                .unwrap()
                .unwrap_or_else(|| panic!("expected -32600 response for non-object payload {}", non_obj));
            assert_eq!(err["jsonrpc"], "2.0");
            assert!(err["id"].is_null());
            assert_eq!(err["error"]["code"], -32600);
        }

        // 4. Requests without `id` are notifications (silent) and `notifications/initialized` is silent even with an `id`
        for notif in [
            r#"{"jsonrpc":"2.0","method":"ping"}"#,
            r#"{"jsonrpc":"2.0","method":"tools/list"}"#,
            r#"{"jsonrpc":"2.0","method":"tools/call","params":{"name":"list_projects","arguments":{}}}"#,
            r#"{"jsonrpc":"2.0","id":99,"method":"notifications/initialized"}"#,
        ] {
            assert!(
                handle_jsonrpc_line_with_session(&store, &mut session, notif)
                    .unwrap()
                    .is_none(),
                "notification {} should produce None",
                notif
            );
        }

        // 5. Diverse JSON-RPC `id` types (string, 0, negative int, null) are echoed verbatim
        for id_val in [json!("req-str-1"), json!(0), json!(-7), Value::Null] {
            let req = json!({
                "jsonrpc": "2.0",
                "id": id_val,
                "method": "ping"
            });
            let resp = handle_jsonrpc_line_with_session(&store, &mut session, &req.to_string())
                .unwrap()
                .unwrap();
            assert_eq!(resp["id"], id_val);
            assert_eq!(resp["result"], json!({}));
        }

        // 6. Initialize ignores whitespace-only clientInfo.name, then captures trimmed clientInfo.name
        let init_blank = json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "initialize",
            "params": { "clientInfo": { "name": "   " } }
        });
        let _ = handle_jsonrpc_line_with_session(&store, &mut session, &init_blank.to_string())
            .unwrap()
            .unwrap();
        assert_eq!(session.client_name, None);

        let init_ok = json!({
            "jsonrpc": "2.0",
            "id": 11,
            "method": "initialize",
            "params": { "clientInfo": { "name": "  Claude Code  " } }
        });
        let init_resp =
            handle_jsonrpc_line_with_session(&store, &mut session, &init_ok.to_string())
                .unwrap()
                .unwrap();
        assert_eq!(init_resp["result"]["protocolVersion"], "2024-11-05");
        assert_eq!(session.client_name.as_deref(), Some("Claude Code"));

        // Verify session.client_name is automatically used as agent_label during manage_todo(action="claim")
        let proj = store
            .create_project(
                "SessionClaimDemo".to_string(),
                repo.to_string_lossy().to_string(),
                "software_dev".to_string(),
                String::new(),
            )
            .unwrap();
        let added_todo = parse_rpc_ok_payload(&rpc_call_tool(
            &store,
            &mut session,
            json!("t-add"),
            "manage_todo",
            json!({
                "action": "add",
                "project": proj.id,
                "title": "Auto-label task",
                "dispatch_mode": "open_for_ai"
            }),
        ));
        let claimed = parse_rpc_ok_payload(&rpc_call_tool(
            &store,
            &mut session,
            json!("t-claim"),
            "manage_todo",
            json!({
                "action": "claim",
                "project": proj.id,
                "todo_id": added_todo["id"]
            }),
        ));
        assert!(claimed["todo"]["claimed_by"]
            .as_str()
            .unwrap()
            .contains("Claude Code"));

        // 7. Malformed tools/call shapes (missing params, missing name, non-string name, non-object arguments) return isError: true without panicking
        for bad_call in [
            r#"{"jsonrpc":"2.0","id":20,"method":"tools/call"}"#,
            r#"{"jsonrpc":"2.0","id":21,"method":"tools/call","params":{}}"#,
            r#"{"jsonrpc":"2.0","id":22,"method":"tools/call","params":{"name":123,"arguments":{}}}"#,
            r#"{"jsonrpc":"2.0","id":23,"method":"tools/call","params":{"name":"get_project","arguments":[1,2,3]}}"#,
            r#"{"jsonrpc":"2.0","id":24,"method":"tools/call","params":{"name":"get_project","arguments":"not_obj"}}"#,
        ] {
            let resp = handle_jsonrpc_line_with_session(&store, &mut session, bad_call)
                .unwrap()
                .unwrap();
            assert_eq!(resp["result"]["isError"], true, "expected isError for {}", bad_call);
            assert!(resp["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .starts_with("Tool error:"));
        }

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn mcp_jsonrpc_end_to_end_project_guardrails_stage_preview_and_non_git_boundaries() {
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!("ambervein_mcp_e2e_bounds_{}", ts));
        let repo = base.join("repo");
        std::fs::create_dir_all(repo.join("中文 目录")).unwrap();
        std::fs::write(repo.join("中文 目录/说明 文档.md"), "# 规范\n核心逻辑").unwrap();
        std::fs::write(repo.join("core.rs"), "pub fn core_api() {}\n").unwrap();

        let store = ProjectStore::open(base.join("store.json")).unwrap();
        let mut session = McpSession::default();

        // 1. Empty store list_projects returns []
        let empty_list = parse_rpc_ok_payload(&rpc_call_tool(
            &store,
            &mut session,
            json!(1),
            "list_projects",
            json!({}),
        ));
        assert_eq!(empty_list, json!([]));

        // 2. manage_project: create, list_templates, update_fields (merge/replace/delete), set_settings, export_csv, set_git_sync, doctor, purge_orphans, invalid actions
        let tpls = parse_rpc_ok_payload(&rpc_call_tool(
            &store,
            &mut session,
            json!(2),
            "manage_project",
            json!({ "action": "list_templates", "locale": "en" }),
        ));
        assert!(!tpls.as_array().unwrap().is_empty());

        let created = parse_rpc_ok_payload(&rpc_call_tool(
            &store,
            &mut session,
            json!(3),
            "manage_project",
            json!({
                "action": "create",
                "name": "RpcE2E",
                "root_path": repo.to_string_lossy().to_string(),
                "template_id": "software_dev"
            }),
        ));
        let pid = created["id"].as_str().unwrap().to_string();

        // Missing entries/fields -> isError
        let bad_fields = rpc_call_tool(
            &store,
            &mut session,
            json!(4),
            "manage_project",
            json!({ "action": "update_fields", "project": pid }),
        );
        assert_eq!(bad_fields["result"]["isError"], true);

        // Update fields with entries, then delete via empty value, then replace with merge=false
        let f1 = parse_rpc_ok_payload(&rpc_call_tool(
            &store,
            &mut session,
            json!(5),
            "manage_project",
            json!({
                "action": "update_fields",
                "project": pid,
                "entries": [
                    { "key": "owner", "value": "Alice" },
                    { "key": "tier", "value": "P0" }
                ]
            }),
        ));
        assert_eq!(f1["owner"], "Alice");
        assert_eq!(f1["tier"], "P0");

        let f2 = parse_rpc_ok_payload(&rpc_call_tool(
            &store,
            &mut session,
            json!(6),
            "manage_project",
            json!({
                "action": "update_fields",
                "project": pid,
                "entries": [{ "key": "tier", "value": "" }],
                "merge": true
            }),
        ));
        assert_eq!(f2["owner"], "Alice");
        assert!(f2.get("tier").is_none());

        let f3 = parse_rpc_ok_payload(&rpc_call_tool(
            &store,
            &mut session,
            json!(7),
            "manage_project",
            json!({
                "action": "update_fields",
                "project": pid,
                "fields": { "env": "prod" },
                "merge": false
            }),
        ));
        assert_eq!(f3, json!({ "env": "prod" }));

        // Empty reorder rejected; valid reorder succeeds
        assert_eq!(
            rpc_call_tool(
                &store,
                &mut session,
                json!(8),
                "manage_project",
                json!({ "action": "reorder", "project_ids": [] })
            )["result"]["isError"],
            true
        );
        let reordered = parse_rpc_ok_payload(&rpc_call_tool(
            &store,
            &mut session,
            json!(9),
            "manage_project",
            json!({ "action": "reorder", "project_ids": [pid] }),
        ));
        assert_eq!(reordered["ok"], true);

        // set_git_sync missing enabled -> error; true -> creates .ambervein
        assert_eq!(
            rpc_call_tool(
                &store,
                &mut session,
                json!(10),
                "manage_project",
                json!({ "action": "set_git_sync", "project": pid })
            )["result"]["isError"],
            true
        );
        let synced = parse_rpc_ok_payload(&rpc_call_tool(
            &store,
            &mut session,
            json!(11),
            "manage_project",
            json!({ "action": "set_git_sync", "project": pid, "enabled": true }),
        ));
        assert_eq!(synced["git_sync_enabled"], true);

        // doctor & purge_orphans & export_csv & invalid action
        let _doc = parse_rpc_ok_payload(&rpc_call_tool(
            &store,
            &mut session,
            json!(12),
            "manage_project",
            json!({ "action": "doctor", "project": pid }),
        ));
        let _purged = parse_rpc_ok_payload(&rpc_call_tool(
            &store,
            &mut session,
            json!(13),
            "manage_project",
            json!({ "action": "purge_orphans", "project": pid }),
        ));
        let csv = parse_rpc_ok_payload(&rpc_call_tool(
            &store,
            &mut session,
            json!(14),
            "manage_project",
            json!({ "action": "export_csv", "project": pid, "locale": "en" }),
        ));
        assert!(csv["csv"].as_str().unwrap().contains("Type,ID,Title/Name"));
        assert_eq!(
            rpc_call_tool(
                &store,
                &mut session,
                json!(15),
                "manage_project",
                json!({ "action": "unknown_action" })
            )["result"]["isError"],
            true
        );

        // 3. get_project mode & missing project boundaries
        for bad_mode in [json!("verbose"), json!(123)] {
            assert_eq!(
                rpc_call_tool(
                    &store,
                    &mut session,
                    json!(16),
                    "get_project",
                    json!({ "project": pid, "mode": bad_mode })
                )["result"]["isError"],
                true
            );
        }
        assert_eq!(
            rpc_call_tool(
                &store,
                &mut session,
                json!(17),
                "get_project",
                json!({ "project": "no_such_proj" })
            )["result"]["isError"],
            true
        );

        // 4. read_file_preview handles CJK/space path and rejects traversal
        let prev = parse_rpc_ok_payload(&rpc_call_tool(
            &store,
            &mut session,
            json!(18),
            "read_file_preview",
            json!({ "project": pid, "path": "中文 目录/说明 文档.md" }),
        ));
        assert_eq!(prev["kind"], "markdown");
        assert!(prev["content"].as_str().unwrap().contains("核心逻辑"));
        assert_eq!(
            rpc_call_tool(
                &store,
                &mut session,
                json!(19),
                "read_file_preview",
                json!({ "project": pid, "path": "../escape.txt" })
            )["result"]["isError"],
            true
        );

        // 5. manage_guardrails full JSON-RPC boundary suite (type errors, lock guard, retire, audit non-git)
        assert_eq!(
            rpc_call_tool(
                &store,
                &mut session,
                json!(20),
                "manage_guardrails",
                json!({
                    "action": "add",
                    "project": pid,
                    "title": "Bad Syms",
                    "why_it_matters": "x",
                    "path": "core.rs",
                    "symbols": "not_an_array",
                    "when_to_use": "x",
                    "anti_pattern": "x"
                })
            )["result"]["isError"],
            true
        );
        let gr = parse_rpc_ok_payload(&rpc_call_tool(
            &store,
            &mut session,
            json!(21),
            "manage_guardrails",
            json!({
                "action": "add",
                "project": pid,
                "title": "Core API",
                "why_it_matters": "Keep contract",
                "path": "core.rs",
                "symbols": ["core_api"],
                "when_to_use": "Core changes",
                "anti_pattern": "No bypass"
            }),
        ));
        let gr_id = gr["id"].as_str().unwrap().to_string();

        // Invalid list format rejected
        assert_eq!(
            rpc_call_tool(
                &store,
                &mut session,
                json!(22),
                "manage_guardrails",
                json!({ "action": "list", "project": pid, "format": "xml" })
            )["result"]["isError"],
            true
        );
        // AI cannot self-lock via MCP; Human locks guardrail -> agent update & delete blocked, retire allowed (with invalid retire_kind rejected)
        assert_eq!(
            rpc_call_tool(
                &store,
                &mut session,
                json!(23),
                "manage_guardrails",
                json!({ "action": "lock", "project": pid, "guardrail_id": gr_id }),
            )["result"]["isError"],
            true
        );
        let locked_gr = store
            .set_guardrail_origin(&pid, &gr_id, GuardrailOrigin::HumanLocked, ChangeActor::Human)
            .unwrap();
        assert_eq!(locked_gr.origin, GuardrailOrigin::HumanLocked);
        assert_eq!(
            rpc_call_tool(
                &store,
                &mut session,
                json!(24),
                "manage_guardrails",
                json!({ "action": "update", "project": pid, "guardrail_id": gr_id, "title": "Tamper" })
            )["result"]["isError"],
            true
        );
        assert_eq!(
            rpc_call_tool(
                &store,
                &mut session,
                json!(25),
                "manage_guardrails",
                json!({ "action": "delete", "project": pid, "guardrail_id": gr_id })
            )["result"]["isError"],
            true
        );
        assert_eq!(
            rpc_call_tool(
                &store,
                &mut session,
                json!(26),
                "manage_guardrails",
                json!({
                    "action": "retire",
                    "project": pid,
                    "guardrail_id": gr_id,
                    "retire_kind": "invalid_kind",
                    "reason": "test"
                })
            )["result"]["isError"],
            true
        );
        let retired = parse_rpc_ok_payload(&rpc_call_tool(
            &store,
            &mut session,
            json!(27),
            "manage_guardrails",
            json!({
                "action": "retire",
                "project": pid,
                "guardrail_id": gr_id,
                "retire_kind": "removed",
                "reason": "Obsolete"
            }),
        ));
        assert_eq!(retired["retire_proposal"]["kind"], "removed");

        // Audit on non-git repo returns clean non-git report
        let audit_res = parse_rpc_ok_payload(&rpc_call_tool(
            &store,
            &mut session,
            json!(28),
            "manage_guardrails",
            json!({ "action": "audit", "project": pid }),
        ));
        assert_eq!(audit_res["is_git_repo"], false);
        assert_eq!(audit_res["summary"]["passed"], true);

        // 6. manage_stage progress boundaries (0 and 100 valid; 101, -1, "50" rejected)
        for bad_prog in [json!(101), json!(-1), json!("50")] {
            assert_eq!(
                rpc_call_tool(
                    &store,
                    &mut session,
                    json!(29),
                    "manage_stage",
                    json!({ "action": "add", "project": pid, "name": "BadStage", "progress": bad_prog })
                )["result"]["isError"],
                true
            );
        }
        let st = parse_rpc_ok_payload(&rpc_call_tool(
            &store,
            &mut session,
            json!(30),
            "manage_stage",
            json!({ "action": "add", "project": pid, "name": "BoundaryStage", "progress": 100 }),
        ));
        assert_eq!(st["progress"], 100);

        // 7. inspect_git on non-git repo degrades gracefully
        let git_status = parse_rpc_ok_payload(&rpc_call_tool(
            &store,
            &mut session,
            json!(31),
            "inspect_git",
            json!({ "project": pid, "action": "status" }),
        ));
        assert_eq!(git_status["is_git_repo"], false);

        let _ = std::fs::remove_dir_all(&base);
    }
}
