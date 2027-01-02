//! MCP 8-tool slim schema definitions (`tool_definitions()`).
//!
//! Hard Step-3 wire-budget & portability invariants (enforced by unit tests in `mcp::tests`):
//! - Frozen at exactly 8 tools: `project`, `vein`, `guardrail`, `git`, `todo`, `review`, `canvas`, `stage`.
//! - Compact JSON wire size <= 10,500 bytes (zero eager-host tax).
//! - Portable schema compliance across strict hosts: `bare_objs == 0`, no `$ref`/`oneOf`/`anyOf`.
//! - Zero hidden dispatch actions: schema `action` enums match production dispatch 1:1.

use serde_json::{json, Value};

#[cfg(test)]
pub(super) const MCP_TOOL_COUNT_FROZEN: usize = 8;
#[cfg(test)]
pub(super) const MCP_SCHEMA_MAX_WIRE_BYTES: usize = 10_500;

/// Build a strongly-typed CausalVein node schema supporting 5 nested levels
/// (L1->L5; runtime deserialization still supports the full 8-level recursive core limit)
/// with zero bare `{"type":"object"}` shapes and `side` available on L1/L2 for `bilateral` layouts.
fn vein_node_schema(depth: usize) -> Value {
    let mut props = serde_json::Map::new();
    props.insert("path".into(), json!({ "type": "string" }));
    props.insert("symbol".into(), json!({ "type": "string" }));
    props.insert("label".into(), json!({ "type": "string" }));
    props.insert("relation".into(), json!({ "type": "string" }));
    props.insert("relation_alias".into(), json!({ "type": "string" }));
    props.insert("note".into(), json!({ "type": "string" }));
    props.insert("note_alias".into(), json!({ "type": "string" }));
    if depth <= 2 {
        props.insert(
            "side".into(),
            json!({ "type": "string", "enum": ["upstream", "downstream"] }),
        );
    }
    if depth < 5 {
        props.insert(
            "branches".into(),
            json!({ "type": "array", "items": vein_node_schema(depth + 1) }),
        );
    }
    json!({
        "type": "object",
        "properties": Value::Object(props),
        "required": ["path"]
    })
}

fn tool_annotations(read_only: bool, destructive: bool, idempotent: bool) -> Value {
    json!({
        "readOnlyHint": read_only,
        "destructiveHint": destructive,
        "idempotentHint": idempotent,
        "openWorldHint": false
    })
}

pub(super) fn tool_definitions() -> Value {
    json!([
        {
            "name": "project",
            "description": "Projects & files: `list`, `get` (default compact; injects cold_start_canvas_sop if unorganized), `create`, `set_settings` (`alias_language`), `scan`, `read_file` (text/code/office/PDF preview), `doctor` (hygiene), or `purge_orphans` (logical only).",
            "annotations": tool_annotations(false, true, false),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["list", "get", "create", "set_settings", "scan", "read_file", "doctor", "purge_orphans"]
                    },
                    "project": { "type": "string" },
                    "mode": { "type": "string", "enum": ["compact", "full"] },
                    "include_review_bodies": { "type": "boolean" },
                    "reviews_limit": { "type": "integer" },
                    "depth": { "type": "integer", "description": "Scan depth (default 5, max 10)" },
                    "path": { "type": "string", "description": "Relative path for read_file" },
                    "name": { "type": "string" },
                    "root_path": { "type": "string" },
                    "template_id": { "type": "string" },
                    "description": { "type": "string" },
                    "locale": { "type": "string" },
                    "alias_language": { "type": "string" }
                },
                "required": ["action"]
            }
        },
        {
            "name": "vein",
            "description": "File/symbol-level code causal chains (for macro module skeleton/notes/colors/triage/milestones use `canvas`). Layouts: logic|bilateral|vertical_axis|horizontal_axis|fishbone; perspective: flow|data|deps. Actions: list|get|add|update|delete|match|impact.",
            "annotations": tool_annotations(false, true, false),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["list", "get", "add", "update", "delete", "match", "impact"]
                    },
                    "project": { "type": "string" },
                    "vein_id": { "type": "string" },
                    "title": { "type": "string" },
                    "title_alias": { "type": "string" },
                    "layout": {
                        "type": "string",
                        "enum": ["logic", "bilateral", "vertical_axis", "horizontal_axis", "fishbone"]
                    },
                    "perspective": { "type": "string", "enum": ["", "flow", "data", "deps"] },
                    "rationale": { "type": "string" },
                    "rationale_alias": { "type": "string" },
                    "spine": {
                        "type": "array",
                        "description": "Nested causal tree (<=8 depth, <=64 nodes; `path#symbol` supported)",
                        "items": vein_node_schema(1)
                    },
                    "cross_links": {
                        "type": "array",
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
                    "color": { "type": "string" },
                    "pin_to_ide_rules": { "type": "boolean" },
                    "format": { "type": "string", "enum": ["compact", "full"] },
                    "path": { "type": "string" },
                    "paths": { "type": "array", "items": { "type": "string" } },
                    "max_hops": { "type": "integer" },
                    "max_chars": { "type": "integer" }
                },
                "required": ["action", "project"]
            }
        },
        {
            "name": "guardrail",
            "description": "Architecture Guardrails (sole human_locked boundary; AI proposes/drafts/audits only, never locks/approves/edits locked). Unprotected modules are exploration zones.",
            "annotations": tool_annotations(false, true, false),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["list", "add", "update", "delete", "propose", "list_proposals", "sync_preview", "audit", "discover"]
                    },
                    "project": { "type": "string" },
                    "guardrail_id": { "type": "string" },
                    "title": { "type": "string" },
                    "why_it_matters": { "type": "string" },
                    "path": { "type": "string" },
                    "symbols": { "type": "array", "items": { "type": "string" } },
                    "scope": { "type": "string" },
                    "when_to_use": { "type": "string" },
                    "anti_pattern": { "type": "string" },
                    "forbidden_patterns": { "type": "array", "items": { "type": "string" } },
                    "supersedes": { "type": "array", "items": { "type": "string" } },
                    "include_decided": { "type": "boolean" },
                    "staged": { "type": "boolean" },
                    "commit_hash": { "type": "string" },
                    "keyword": { "type": "string" },
                    "format": { "type": "string", "enum": ["compact", "full"] },
                    "limit": { "type": "integer" },
                    "include_guarded": { "type": "boolean" },
                    "locale": { "type": "string" }
                },
                "required": ["action", "project"]
            }
        },
        {
            "name": "git",
            "description": "Read-only Git: `status` (with guardrails & doc_drift), `file_diff`, `log`, or `commit_diff`.",
            "annotations": tool_annotations(true, false, true),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["status", "file_diff", "log", "commit_diff"]
                    },
                    "project": { "type": "string" },
                    "path": { "type": "string" },
                    "limit": { "type": "integer" },
                    "commit_hash": { "type": "string" }
                },
                "required": ["action", "project"]
            }
        },
        {
            "name": "todo",
            "description": "Task Board & Mission Board: `get` (low-token handoff), `add`, `update`, `delete`, `list_claimable`, atomic `claim`, or `release`. Pass '' to clear strings, [] to clear arrays.",
            "annotations": tool_annotations(false, true, false),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["get", "add", "update", "delete", "list_claimable", "claim", "release"]
                    },
                    "project": { "type": "string" },
                    "todo_id": { "type": "string" },
                    "title": { "type": "string" },
                    "node_path": { "type": "string" },
                    "stage_id": { "type": "string" },
                    "status": { "type": "string", "enum": ["todo", "in_progress", "review", "done"] },
                    "priority": { "type": "string", "enum": ["low", "medium", "high", "urgent"] },
                    "assignee": { "type": "string" },
                    "dispatch_mode": { "type": "string", "enum": ["manual", "open_for_ai", "assigned_to_ai"] },
                    "agent_label": { "type": "string" },
                    "worktree_branch": { "type": "string" },
                    "tag": { "type": "string" },
                    "allow_path_conflict": { "type": "boolean" },
                    "include_occupied_conflicts": { "type": "boolean" },
                    "force": { "type": "boolean" },
                    "include_spec": { "type": "boolean" },
                    "include_resume_prompt": { "type": "boolean" },
                    "tags": { "type": "array", "items": { "type": "string" } },
                    "context": { "type": "string" },
                    "review_id": { "type": "string" },
                    "commit_hash": { "type": "string" },
                    "related_docs": { "type": "array", "items": { "type": "string" } },
                    "resolve_pin_ids": { "type": "array", "items": { "type": "string" } }
                },
                "required": ["action", "project"]
            }
        },
        {
            "name": "review",
            "description": "Living `plan` & finalized `final` reviews: `list` (summaries, default limit=20), `get`, `add`, or `update` (promote/amend).",
            "annotations": tool_annotations(false, false, false),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["list", "get", "add", "update"] },
                    "project": { "type": "string" },
                    "review_id": { "type": "string" },
                    "title": { "type": "string" },
                    "conclusion": { "type": "string" },
                    "lifecycle": { "type": "string", "enum": ["plan", "final"] },
                    "decision": { "type": "string", "enum": ["pending", "approved", "changes_requested"] },
                    "stage_id": { "type": "string" },
                    "node_path": { "type": "string" },
                    "category": { "type": "string" },
                    "tag": { "type": "string" },
                    "tags": { "type": "array", "items": { "type": "string" } },
                    "participants": { "type": "array", "items": { "type": "string" } },
                    "commit_hash": { "type": "string" },
                    "limit": { "type": "integer" },
                    "include_bodies": { "type": "boolean" }
                },
                "required": ["action", "project"]
            }
        },
        {
            "name": "canvas",
            "description": "Logical Vein Map overlay only (never mutates disk). Macro module skeleton, node notes/colors/stage bindings, multimodal triage/finals, convergence milestones, and focused views (for file/symbol causal chains use `vein`).",
            "annotations": tool_annotations(false, true, false),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["set_aliases", "upsert_node", "delete_node", "upsert_link", "delete_link", "pin_view"]
                    },
                    "project": { "type": "string" },
                    "entries": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "node_path": { "type": "string" },
                                "alias": { "type": "string" }
                            },
                            "required": ["node_path", "alias"]
                        }
                    },
                    "node_path": { "type": "string" },
                    "parent_path": { "type": "string" },
                    "name": { "type": "string" },
                    "display_name": { "type": "string" },
                    "is_dir": { "type": "boolean" },
                    "note": { "type": "string" },
                    "color": { "type": "string" },
                    "role": { "type": "string", "enum": ["normal", "converge", "blocker", ""] },
                    "stage_id": { "type": "string" },
                    "triage": { "type": "string", "enum": ["keep", "reject", ""] },
                    "version_final_group_key": { "type": "string" },
                    "hide": { "type": "boolean" },
                    "link_id": { "type": "string" },
                    "from_path": { "type": "string" },
                    "to_path": { "type": "string" },
                    "label": { "type": "string" },
                    "kind": { "type": "string", "enum": ["", "logic", "converge"] },
                    "flow_state": { "type": "string", "enum": ["", "idle", "active", "blocked", "done"] },
                    "swap_direction": { "type": "boolean" },
                    "canvas_id": { "type": "string" },
                    "root_path": { "type": "string" },
                    "remove": { "type": "boolean" }
                },
                "required": ["action", "project"]
            }
        },
        {
            "name": "stage",
            "description": "Business stages: `add` or `update` progress (0-100) and status. Pass '' for start_date/due_date to clear.",
            "annotations": tool_annotations(false, false, false),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["add", "update"] },
                    "project": { "type": "string" },
                    "stage_id": { "type": "string" },
                    "name": { "type": "string" },
                    "status": {
                        "type": "string",
                        "enum": ["not_started", "in_progress", "review", "done", "blocked"]
                    },
                    "progress": { "type": "integer" },
                    "owner": { "type": "string" },
                    "start_date": { "type": "string" },
                    "due_date": { "type": "string" },
                    "color": { "type": "string" }
                },
                "required": ["action", "project"]
            }
        }
    ])
}
