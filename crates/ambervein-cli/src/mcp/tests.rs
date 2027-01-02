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
            "stage",
            &json!({ "action": "add", "project": proj.id, "name": "Bad", "progress": 300 })
        )
        .is_err());
        assert!(dispatch_tool(
            &store,
            "stage",
            &json!({ "action": "add", "project": proj.id, "name": "BadNeg", "progress": -5 })
        )
        .is_err());
        assert!(dispatch_tool(
            &store,
            "stage",
            &json!({ "action": "add", "project": proj.id, "name": "BadStatus", "status": "bogus" })
        )
        .is_err());
        assert!(dispatch_tool(
            &store,
            "stage",
            &json!({ "action": "bogus", "project": proj.id })
        )
        .is_err());

        // Add review then update (set then clear)
        let rev = dispatch_tool(
            &store,
            "review",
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
            "review",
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
                "git",
                &json!({ "action": "status", "project": proj.id }),
            )
            .unwrap();
            assert_eq!(
                status.get("is_git_repo").and_then(|v| v.as_bool()),
                Some(true)
            );
            let diff = dispatch_tool(
                &store,
                "git",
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
                "git",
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
                "canvas",
                &json!({
                    "action": "upsert_link",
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
                "git",
                &json!({ "action": "status", "project": proj.id }),
            )
            .unwrap();
            assert!(status_minor.get("doc_drift_advisories").is_none());

            // Structural change (new module file) -> advisory emitted on both status & audit, audit still passes
            std::fs::write(repo.join("src/new_engine.rs"), "pub fn engine() {}\n").unwrap();
            let status_drift = dispatch_tool(
                &store,
                "git",
                &json!({ "action": "status", "project": proj.id }),
            )
            .unwrap();
            let status_advs = status_drift["doc_drift_advisories"].as_array().unwrap();
            assert_eq!(status_advs.len(), 1);
            assert_eq!(status_advs[0]["doc_path"], "docs/plan.md");
            assert_eq!(status_advs[0]["link_id"], link_id);

            let audit_drift = dispatch_tool(
                &store,
                "guardrail",
                &json!({ "action": "audit", "project": proj.id }),
            )
            .unwrap();
            assert_eq!(audit_drift["summary"]["passed"], true);
            assert_eq!(audit_drift["doc_drift_advisories"].as_array().unwrap().len(), 1);

            // Mute via human/CLI store surface (sync_watch retired from MCP) -> advisory silenced
            let muted = store
                .update_node_link(
                    &proj.id,
                    &link_id,
                    None,
                    None,
                    None,
                    None,
                    None,
                    false,
                    None,
                    None,
                    None,
                    None,
                    Some(Some(false)),
                )
                .unwrap();
            assert_eq!(muted.sync_watch, Some(false));
            let audit_muted = dispatch_tool(
                &store,
                "guardrail",
                &json!({ "action": "audit", "project": proj.id }),
            )
            .unwrap();
            assert!(audit_muted.get("doc_drift_advisories").is_none());

            // Re-enable via store then update `docs/plan.md` -> advisory suppressed
            let reset_auto = store
                .update_node_link(
                    &proj.id,
                    &link_id,
                    None,
                    None,
                    None,
                    None,
                    None,
                    false,
                    None,
                    None,
                    None,
                    None,
                    Some(None),
                )
                .unwrap();
            assert!(reset_auto.sync_watch.is_none());
            std::fs::write(repo.join("docs/plan.md"), "# Plan\n- Added new_engine\n").unwrap();
            let audit_synced = dispatch_tool(
                &store,
                "guardrail",
                &json!({ "action": "audit", "project": proj.id }),
            )
            .unwrap();
            assert!(audit_synced.get("doc_drift_advisories").is_none());
        }

        // Low-token todo(action="get") handoff + context set/clear via todo
        let todo_val = dispatch_tool(
            &store,
            "todo",
            &json!({
                "action": "add",
                "project": proj.id,
                "title": "Handoff MCP Test",
                "node_path": "hello.txt",
                "context": "共识：低Token\n断点：验证todo get"
            }),
        )
        .unwrap();
        let todo_id = todo_val.get("id").and_then(|v| v.as_str()).unwrap().to_string();
        let handoff = dispatch_tool(
            &store,
            "todo",
            &json!({ "action": "get", "project": proj.id, "todo_id": todo_id }),
        )
        .unwrap();
        assert_eq!(handoff["todo"]["id"], todo_id);
        assert!(
            handoff.get("resume_prompt").is_none(),
            "todo(get) should omit resume_prompt by default to avoid duplicating todo.context"
        );
        let handoff_with_prompt = dispatch_tool(
            &store,
            "todo",
            &json!({ "action": "get", "project": proj.id, "todo_id": todo_id, "include_resume_prompt": true }),
        )
        .unwrap();
        assert!(handoff_with_prompt
            .get("resume_prompt")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .contains(&todo_id));
        let cleared_todo = dispatch_tool(
            &store,
            "todo",
            &json!({ "action": "update", "project": proj.id, "todo_id": todo_id, "context": "" }),
        )
        .unwrap();
        assert!(cleared_todo.get("context").is_none());

        // Depth cap works without error
        let scan = dispatch_tool(
            &store,
            "project",
            &json!({ "action": "scan", "project": proj.id, "depth": 999 }),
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

        // tools/list returns exactly MCP_TOOL_COUNT_FROZEN unique, well-formed portable schemas
        let listed = handle_jsonrpc_line(
            &store,
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/list"}"#,
        )
        .unwrap()
        .unwrap();
        let tools = listed["result"]["tools"].as_array().unwrap();
        assert_eq!(
            tools.len(),
            schema::MCP_TOOL_COUNT_FROZEN,
            "expected {} slimmed MCP tools, got {}",
            schema::MCP_TOOL_COUNT_FROZEN,
            tools.len()
        );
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
            "project",
            "vein",
            "guardrail",
            "git",
            "todo",
            "review",
            "canvas",
            "stage",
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
            "project",
            json!({
                "action": "create",
                "name": "SM Project",
                "root_path": repo.to_string_lossy(),
                "template_id": "software_dev"
            }),
        );
        let pid = created["id"].as_str().unwrap().to_string();

        // Add logical node (virtual node created cleanly via canvas upsert_node)
        let added_node = call_mcp_jsonrpc(
            &store,
            11,
            "canvas",
            json!({
                "action": "upsert_node",
                "project": pid,
                "parent_path": "docs",
                "name": "plan.md",
                "display_name": "计划文档",
                "is_dir": false
            }),
        );
        assert_eq!(added_node["ok"], true);
        assert_eq!(added_node["node"]["id"], "docs/plan.md");

        // Removed legacy tools return error
        for legacy in ["manage_changes", "list_projects", "manage_canvas_node", "read_file_preview"] {
            assert!(dispatch_tool(&store, legacy, &json!({ "project": pid })).is_err());
        }

        // Node links, atomic upsert_node (color + triage + note + converge milestone), aliases, and pin_view lifecycle
        let link = call_mcp_jsonrpc(
            &store,
            15,
            "canvas",
            json!({
                "action": "upsert_link",
                "project": pid,
                "from_path": "docs/spec.md",
                "to_path": "docs/plan.md",
                "label": "产出",
                "kind": "logic",
                "color": "#0ea5e9"
            }),
        );
        let link_id = link["id"].as_str().unwrap().to_string();

        let sc = call_mcp_jsonrpc(
            &store,
            16,
            "canvas",
            json!({ "action": "pin_view", "project": pid, "name": "文档子画布", "root_path": "docs" }),
        );
        let sc_id = sc["id"].as_str().unwrap().to_string();
        let renamed = call_mcp_jsonrpc(
            &store,
            17,
            "canvas",
            json!({ "action": "pin_view", "project": pid, "canvas_id": sc_id, "name": "核心文档域" }),
        );
        assert_eq!(renamed["name"], "核心文档域");

        let meta_res = call_mcp_jsonrpc(
            &store,
            18,
            "canvas",
            json!({
                "action": "upsert_node",
                "project": pid,
                "node_path": "docs/spec.md",
                "color": "#f97316",
                "triage": "keep",
                "note": "核心规格文档",
                "version_final_group_key": "docs/spec"
            }),
        );
        assert_eq!(meta_res["updated"].as_array().unwrap().len(), 4);

        // Right-wing converge milestone node + idempotent upsert + converge link + hide/unhide symmetry
        let milestone = call_mcp_jsonrpc(
            &store,
            181,
            "canvas",
            json!({
                "action": "upsert_node",
                "project": pid,
                "name": "v1_1_release",
                "display_name": "v1.1 公开版里程碑",
                "role": "converge",
                "color": "#10b981"
            }),
        );
        assert_eq!(milestone["node"]["id"], "v1_1_release");
        let milestone_reup = call_mcp_jsonrpc(
            &store,
            182,
            "canvas",
            json!({
                "action": "upsert_node",
                "project": pid,
                "name": "v1_1_release",
                "display_name": "v1.1 正式发版",
                "note": "收束核心交付模块"
            }),
        );
        assert!(milestone_reup.get("node").is_none());
        assert_eq!(milestone_reup["node_path"], "v1_1_release");
        // Pure retry of canvas(upsert_node, name=...) without extra fields is idempotent
        let milestone_pure_retry = call_mcp_jsonrpc(
            &store,
            1825,
            "canvas",
            json!({
                "action": "upsert_node",
                "project": pid,
                "name": "v1_1_release"
            }),
        );
        assert_eq!(milestone_pure_retry["ok"], true);
        assert_eq!(milestone_pure_retry["node_path"], "v1_1_release");

        let conv_link = call_mcp_jsonrpc(
            &store,
            183,
            "canvas",
            json!({
                "action": "upsert_link",
                "project": pid,
                "from_path": "docs/spec.md",
                "to_path": "v1_1_release",
                "kind": "converge",
                "flow_state": "active",
                "label": "规格收口"
            }),
        );
        assert_eq!(conv_link["kind"], "converge");
        assert_eq!(conv_link["flow_state"], "active");
        call_mcp_jsonrpc(
            &store,
            184,
            "canvas",
            json!({ "action": "delete_link", "project": pid, "link_id": conv_link["id"] }),
        );
        call_mcp_jsonrpc(
            &store,
            185,
            "canvas",
            json!({ "action": "delete_node", "project": pid, "node_path": "v1_1_release" }),
        );
        call_mcp_jsonrpc(
            &store,
            186,
            "canvas",
            json!({ "action": "upsert_node", "project": pid, "node_path": "docs/spec.md", "hide": true }),
        );
        assert!(store.get_project(&pid).unwrap().hidden_nodes.contains(&"docs/spec.md".to_string()));
        call_mcp_jsonrpc(
            &store,
            187,
            "canvas",
            json!({ "action": "upsert_node", "project": pid, "node_path": "docs/spec.md", "hide": false }),
        );
        assert!(!store.get_project(&pid).unwrap().hidden_nodes.contains(&"docs/spec.md".to_string()));

        // Review add & update (sets updated_at, preserves participants)
        let rev = call_mcp_jsonrpc(
            &store,
            20,
            "review",
            json!({
                "action": "add",
                "project": pid,
                "title": "SM Review",
                "participants": ["Architect", "QA"],
                "conclusion": "v1 conclusion"
            }),
        );
        assert_eq!(rev["participants"], json!(["Architect", "QA"]));
        let rev_id = rev["id"].as_str().unwrap().to_string();
        let rev_amended = call_mcp_jsonrpc(
            &store,
            21,
            "review",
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
            "canvas",
            json!({ "action": "delete_link", "project": pid, "link_id": link_id }),
        );
        call_mcp_jsonrpc(
            &store,
            23,
            "canvas",
            json!({ "action": "pin_view", "project": pid, "canvas_id": sc_id, "remove": true }),
        );

        let proj_final = call_mcp_jsonrpc(
            &store,
            24,
            "project",
            json!({ "action": "get", "project": pid }),
        );
        assert_eq!(proj_final["mode"], "compact");
        assert!(proj_final.get("node_links").is_none());
        assert!(proj_final.get("node_notes").is_none());
        assert_eq!(proj_final["node_links_count"], 0);
        assert_eq!(proj_final["node_notes_count"], 1);
        assert_eq!(proj_final["sub_canvases"].as_array().unwrap().len(), 0);
        assert_eq!(proj_final["node_colors"]["docs/spec.md"], "#f97316");
        assert_eq!(proj_final["node_triage"]["docs/spec.md"], "keep");
        // Default project(get) omits review conclusion bodies to save tokens
        assert_eq!(proj_final["reviews_total"], 1);
        assert_eq!(proj_final["reviews_truncated"], false);
        assert_eq!(proj_final["review_bodies_omitted"], true);
        assert!(proj_final["reviews"][0].get("conclusion").is_none());
        assert_eq!(proj_final["reviews"][0]["title"], "SM Review");

        // Opt-in mode='full' + include_review_bodies returns raw maps and full conclusion
        let proj_full = call_mcp_jsonrpc(
            &store,
            25,
            "project",
            json!({ "action": "get", "project": pid, "mode": "full", "include_review_bodies": true }),
        );
        assert_eq!(proj_full["mode"], "full");
        assert_eq!(proj_full["node_links"].as_array().unwrap().len(), 0);
        assert_eq!(proj_full["node_notes"]["docs/spec.md"], "核心规格文档");
        assert_eq!(proj_full["review_bodies_omitted"], false);
        assert_eq!(
            proj_full["reviews"][0]["conclusion"],
            "v2 amended conclusion"
        );

        // On-demand review(list) & review(get)
        let listed = call_mcp_jsonrpc(
            &store,
            26,
            "review",
            json!({ "action": "list", "project": pid, "limit": 10 }),
        );
        assert_eq!(listed["total"], 1);
        assert_eq!(listed["returned"], 1);
        assert_eq!(listed["bodies_omitted"], true);
        assert!(listed["reviews"][0].get("conclusion").is_none());

        let single_rev = call_mcp_jsonrpc(
            &store,
            27,
            "review",
            json!({ "action": "get", "project": pid, "review_id": rev_id }),
        );
        assert_eq!(single_rev["id"], rev_id);
        assert_eq!(single_rev["conclusion"], "v2 amended conclusion");

        // ArchGuardrail add -> list(compact/full) -> lock -> agent tamper blocked
        let gr = call_mcp_jsonrpc(
            &store,
            28,
            "guardrail",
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
            "guardrail",
            json!({ "action": "list", "project": pid }),
        );
        assert_eq!(gr_list["total_count"], 1);
        assert_eq!(gr_list["stale_count"], 0);
        assert!(gr_list["card_markdown"].as_str().unwrap().contains("docs/spec.md#Spec"));

        // AI cannot self-lock guardrails via MCP; only Human can promote to human_locked
        assert!(dispatch_tool(
            &store,
            "guardrail",
            &json!({ "action": "lock", "project": pid, "guardrail_id": gr_id })
        )
        .is_err());
        let gr_locked = store
            .set_guardrail_origin(&pid, &gr_id, GuardrailOrigin::HumanLocked, ChangeActor::Human)
            .unwrap();
        assert_eq!(gr_locked.origin, GuardrailOrigin::HumanLocked);
        assert!(dispatch_tool(
            &store,
            "guardrail",
            &json!({ "action": "delete", "project": pid, "guardrail_id": gr_id })
        )
        .is_err());

        // AI can add a new superseding guardrail referencing the human_locked rule
        let gr_v2 = call_mcp_jsonrpc(
            &store,
            301,
            "guardrail",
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
        assert!(gr_v2_id.starts_with("gr-"));

        // Removed `retire` action is rejected cleanly via MCP
        assert!(dispatch_tool(
            &store,
            "guardrail",
            &json!({
                "action": "retire",
                "project": pid,
                "guardrail_id": gr_id,
                "retire_kind": "migrated",
                "reason": "Legacy retire removed"
            })
        )
        .is_err());

        // Read-only sync_preview works via MCP without writing any IDE files to disk;
        // human_locked guardrails stay compiled.
        let sync_prev = call_mcp_jsonrpc(
            &store,
            304,
            "guardrail",
            json!({ "action": "sync_preview", "project": pid }),
        );
        assert_eq!(sync_prev["config"]["enabled"], false);
        assert_eq!(sync_prev["skipped_stale_locked"].as_array().unwrap().len(), 0);
        assert_eq!(sync_prev["compiled_guardrail_count"], 1);

        // Read-only audit via MCP runs cleanly on non-Git demo workspace without crashing
        let audit_res = call_mcp_jsonrpc(
            &store,
            305,
            "guardrail",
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
            "review",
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
            "review",
            json!({ "action": "list", "project": pid, "lifecycle": "plan" }),
        );
        assert_eq!(plan_list["total"], 1);
        assert_eq!(plan_list["reviews"][0]["id"], plan_id);

        let bound_todo = call_mcp_jsonrpc(
            &store,
            33,
            "todo",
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
            "todo",
            json!({ "action": "get", "project": pid, "todo_id": bound_tid }),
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
            "todo",
            json!({ "action": "get", "project": pid, "todo_id": bound_tid, "include_spec": false }),
        );
        assert_eq!(handoff_no_spec["linked_review_body_omitted"], true);
        assert!(handoff_no_spec["linked_review"].get("conclusion").is_none());

        let done_res = call_mcp_jsonrpc(
            &store,
            36,
            "todo",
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
            "review",
            json!({
                "action": "update",
                "project": pid,
                "review_id": plan_id,
                "lifecycle": "final",
                "conclusion": "### Solution\nShipped and verified"
            }),
        );
        assert_eq!(promoted["lifecycle"], "final");

        // Project Hygiene Doctor via MCP: inject orphan metadata, verify doctor + auto-attach on audit & git(status) + purge_orphans
        call_mcp_jsonrpc(
            &store,
            38,
            "canvas",
            json!({
                "action": "set_aliases",
                "project": pid,
                "entries": [{ "node_path": "docs/deleted_legacy.md", "alias": "历史死别名" }]
            }),
        );
        let doc_before = call_mcp_jsonrpc(
            &store,
            39,
            "project",
            json!({ "action": "doctor", "project": pid }),
        );
        assert_eq!(doc_before["root_exists"], true);
        assert!(doc_before["summary"]["orphan_metadata_count"].as_u64().unwrap() >= 1);
        assert!(doc_before["summary"]["auto_cleanable_count"].as_u64().unwrap() >= 1);

        let audit_with_hygiene = call_mcp_jsonrpc(
            &store,
            40,
            "guardrail",
            json!({ "action": "audit", "project": pid }),
        );
        assert!(audit_with_hygiene["hygiene"]["summary"]["orphan_metadata_count"].as_u64().unwrap() >= 1);

        let git_with_hygiene = call_mcp_jsonrpc(
            &store,
            41,
            "git",
            json!({ "action": "status", "project": pid }),
        );
        assert!(git_with_hygiene["hygiene"]["summary"]["orphan_metadata_count"].as_u64().unwrap() >= 1);

        let purged = call_mcp_jsonrpc(
            &store,
            42,
            "project",
            json!({ "action": "purge_orphans", "project": pid }),
        );
        assert!(purged["purged_count"].as_u64().unwrap() >= 1);
        assert_eq!(purged["purged_by_field"]["node_aliases"], 1);
        assert!(purged["remaining_issues"].is_u64());

        let doc_after = call_mcp_jsonrpc(
            &store,
            43,
            "project",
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
            "todo",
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
            "todo",
            &json!({ "action": "list_claimable", "project": pid, "tag": "mission" }),
        )
        .unwrap();
        assert_eq!(claimable["total_claimable"], 1);
        assert_eq!(claimable["claimable"][0]["id"], mtid);

        // Claim with explicit worktree_branch (no agent_label) -> inferred label becomes "ClaudeCode@feat/isolated"
        let claimed = dispatch_tool_with_session(
            &store,
            &mut session_a,
            "todo",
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
            "todo",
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
            "todo",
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
            "vein",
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

        let list_compact = call_mcp_jsonrpc(
            &store,
            502,
            "vein",
            json!({ "action": "list", "project": pid }),
        );
        assert_eq!(list_compact["total_count"], 1);
        assert_eq!(list_compact["stale_count"], 0);
        let compact_item = &list_compact["items"][0];
        assert_eq!(compact_item["id"], vein_id);
        assert_eq!(compact_item["freshness"], "fresh");
        assert_eq!(compact_item["total_nodes"], 3);
        assert_eq!(compact_item["pin_to_ide_rules"], true);
        assert!(compact_item["l1_line"]
            .as_str()
            .unwrap()
            .contains("docs/arch.md"));
        assert!(compact_item.get("spine").is_none());

        // 4-level deep nested bilateral vein roundtrip with L2 side + color
        let deep_vein = call_mcp_jsonrpc(
            &store,
            504,
            "vein",
            json!({
                "action": "add",
                "project": pid,
                "title": "Deep Bilateral Chain",
                "layout": "bilateral",
                "color": "#8b5cf6",
                "spine": [
                    {
                        "path": "docs/arch.md",
                        "side": "upstream",
                        "branches": [
                            {
                                "path": "docs/campaign_plan.md",
                                "side": "downstream",
                                "relation": "plans",
                                "branches": [
                                    {
                                        "path": "src/core/engine.rs",
                                        "relation": "implements",
                                        "branches": [
                                            { "path": "src/core/api.rs", "relation": "exposes" }
                                        ]
                                    }
                                ]
                            }
                        ]
                    }
                ]
            }),
        );
        let deep_id = deep_vein["id"].as_str().unwrap().to_string();
        assert_eq!(deep_vein["layout"], "bilateral");
        assert_eq!(deep_vein["color"], "#8b5cf6");
        assert_eq!(
            deep_vein["spine"][0]["branches"][0]["branches"][0]["branches"][0]["path"],
            "src/core/api.rs"
        );
        call_mcp_jsonrpc(
            &store,
            505,
            "vein",
            json!({ "action": "delete", "project": pid, "vein_id": deep_id }),
        );

        let list_full = call_mcp_jsonrpc(
            &store,
            503,
            "vein",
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
            "vein",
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
            "vein",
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
            "vein",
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

        // Causal veins have no independent lock surface
        assert!(dispatch_tool(
            &store,
            "vein",
            &json!({ "action": "lock", "project": pid, "vein_id": vein_id })
        )
        .is_err());
        assert!(dispatch_tool(
            &store,
            "vein",
            &json!({ "action": "unlock", "project": pid, "vein_id": vein_id })
        )
        .is_err());

        // Vein can be deleted cleanly by AI
        let temp_vein = call_mcp_jsonrpc(
            &store,
            508,
            "vein",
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
            "vein",
            json!({ "action": "delete", "project": pid, "vein_id": temp_vein_id }),
        );
        assert_eq!(del_res["ok"], true);

        // 2. manage_todo related_docs add/update + get_todo automatically inlining veins_card & matched_vein_ids
        let stage = call_mcp_jsonrpc(
            &store,
            510,
            "stage",
            json!({ "action": "add", "project": pid, "name": "Campaign Phase 1" }),
        );
        let stage_id = stage["id"].as_str().unwrap().to_string();

        // Add doc<->code links: one temporary planning link (should recommend mute) and one temporary task link (should recommend delete)
        let plan_link = call_mcp_jsonrpc(
            &store,
            511,
            "canvas",
            json!({
                "action": "upsert_link",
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
            "canvas",
            json!({
                "action": "upsert_link",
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
            "canvas",
            json!({ "action": "upsert_node", "project": pid, "node_path": "docs/arch.md", "stage_id": stage_id }),
        );

        let todo_with_docs = call_mcp_jsonrpc(
            &store,
            514,
            "todo",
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

        // todo(get) automatically inlines veins_card and matched_vein_ids
        let handoff = call_mcp_jsonrpc(
            &store,
            515,
            "todo",
            json!({ "action": "get", "project": pid, "todo_id": tid }),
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
            "todo",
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
            "todo",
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
            "todo",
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
            "stage",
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
            "vein",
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
            "git",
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
                "params": { "name": "project", "arguments": { "action": "list" } }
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

        // 2. Cold-start SOP triggers on unorganized project for BOTH project(get) and project(scan)
        // Default (English baseline) emits English 4-Step SOP; switching project alias_language to zh-CN emits Chinese SOP.
        let gp_cold = call_mcp_jsonrpc(&store, 702, "project", json!({ "action": "get", "project": pid }));
        assert_eq!(gp_cold["mode"], "compact");
        assert!(gp_cold["cold_start_canvas_sop"]
            .as_str()
            .unwrap_or("")
            .contains("4-Step Vein Map Organization SOP"));
        let scan_cold = call_mcp_jsonrpc(&store, 703, "project", json!({ "action": "scan", "project": pid }));
        assert!(scan_cold["cold_start_canvas_sop"]
            .as_str()
            .unwrap_or("")
            .contains("4-Step Vein Map Organization SOP"));

        let set_lang = call_mcp_jsonrpc(
            &store,
            704,
            "project",
            json!({ "action": "set_settings", "project": pid, "alias_language": "zh-CN" }),
        );
        assert_eq!(set_lang["alias_language"], "zh-CN");
        let gp_cold_zh = call_mcp_jsonrpc(&store, 705, "project", json!({ "action": "get", "project": pid }));
        assert!(gp_cold_zh["cold_start_canvas_sop"]
            .as_str()
            .unwrap_or("")
            .contains("4 步 SOP"));
        let clear_lang = call_mcp_jsonrpc(
            &store,
            706,
            "project",
            json!({ "action": "set_settings", "project": pid, "alias_language": "" }),
        );
        assert!(clear_lang["alias_language"].is_null());

        // 3. Seed 22 reviews, 2 active + 1 done todo, aliases/notes/orders/stage_links/vein -> test compact vs full
        for i in 1..=22 {
            call_mcp_jsonrpc(
                &store,
                710 + i,
                "review",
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
            "todo",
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
            "todo",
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
            "todo",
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
            "canvas",
            json!({
                "action": "set_aliases",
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
            "canvas",
            json!({ "action": "upsert_node", "project": pid, "node_path": "src/core/engine.rs", "note": "核心引擎" }),
        );
        let vein_val = call_mcp_jsonrpc(
            &store,
            745,
            "vein",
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

        // Cold-start SOP is now suppressed in both project(get) and project(scan)
        let gp_compact = call_mcp_jsonrpc(&store, 746, "project", json!({ "action": "get", "project": pid }));
        assert_eq!(gp_compact["mode"], "compact");
        assert!(gp_compact.get("cold_start_canvas_sop").is_none());
        let scan_org = call_mcp_jsonrpc(&store, 747, "project", json!({ "action": "scan", "project": pid }));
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
            "project",
            json!({ "action": "get", "project": pid, "mode": "full" }),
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
            "project",
            json!({ "action": "get", "project": pid, "reviews_limit": 0 }),
        );
        assert_eq!(gp_all_rev["reviews"].as_array().unwrap().len(), 22);
        assert_eq!(gp_all_rev["reviews_truncated"], false);

        // Invalid mode strictly errors
        assert!(dispatch_tool(
            &store,
            "project",
            &json!({ "action": "get", "project": pid, "mode": "brief" })
        )
        .is_err());
        assert!(dispatch_tool(
            &store,
            "project",
            &json!({ "action": "get", "project": pid, "mode": "" })
        )
        .is_err());

        // 4. get_todo & claim 4-condition guardrail dedup (NEVER touches veins_card / matched_vein_ids)
        let gr = call_mcp_jsonrpc(
            &store,
            750,
            "guardrail",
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
            "todo",
            &json!({ "action": "get", "project": pid, "todo_id": tid_active }),
        )
        .unwrap();
        assert_eq!(handoff_dedup["guardrails_deduped"], true);
        assert_eq!(
            handoff_dedup["guardrails_card"],
            "guardrails: 1/1 matched, all fresh (synced in CLAUDE.md; call guardrail(action=\"list\") if full text needed)"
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
            "todo",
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
            "todo",
            &json!({ "action": "release", "project": pid, "todo_id": tid_active }),
        )
        .unwrap();

        // Cursor / Orca / unknown hosts MUST fall back to full guardrails_card
        for sess in [&mut cursor_session, &mut orca_session, &mut unknown_session] {
            let h = dispatch_tool_with_session(
                &store,
                sess,
                "todo",
                &json!({ "action": "get", "project": pid, "todo_id": tid_active }),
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
            "todo",
            &json!({ "action": "get", "project": pid, "todo_id": tid_active }),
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
            "todo",
            &json!({ "action": "get", "project": pid, "todo_id": tid_active }),
        )
        .unwrap();
        assert!(h_deleted.get("guardrails_deduped").is_none());
        assert!(!claude_file.exists());

        // Restore CLAUDE.md -> dedup works again
        std::fs::write(&claude_file, &saved_claude).unwrap();
        let h_restored = dispatch_tool_with_session(
            &store,
            &mut claude_session,
            "todo",
            &json!({ "action": "get", "project": pid, "todo_id": tid_active }),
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
            "todo",
            &json!({ "action": "get", "project": pid, "todo_id": tid_active }),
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
                "todo",
                &json!({ "action": "get", "project": pid, "todo_id": tid_active })
            )
            .unwrap()["guardrails_deduped"],
            true
        );

        // Uncompiled pending (ai_discovered) guardrail with include_pending=false -> fallback
        let gr_pending = call_mcp_jsonrpc(
            &store,
            754,
            "guardrail",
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
            "todo",
            &json!({ "action": "get", "project": pid, "todo_id": tid_active }),
        )
        .unwrap();
        assert!(h_pending.get("guardrails_deduped").is_none());
        call_mcp_jsonrpc(
            &store,
            755,
            "guardrail",
            json!({ "action": "delete", "project": pid, "guardrail_id": gr_pending_id }),
        );

        // Stale guardrail on disk (rename symbol inside engine.rs) -> fallback
        std::fs::write(repo.join("src/core/engine.rs"), "pub fn renamed_fn() {}\n").unwrap();
        let h_stale = dispatch_tool_with_session(
            &store,
            &mut claude_session,
            "todo",
            &json!({ "action": "get", "project": pid, "todo_id": tid_active }),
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
            "todo",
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
            "todo",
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
            "todo",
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
            "todo",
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
            "vein",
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
            "vein",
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
            "vein",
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
            "vein",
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
            "vein",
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
            "vein",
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
            "vein",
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
            "vein",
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
        use ambervein_core::{
            TodoEvidenceItem, TodoEvidenceKind, TodoPriority, TodoReviewExtensions, TodoReviewPin,
            TodoVerificationItem, VerificationStatus,
        };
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
            "vein",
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

        // 1. Ordinary todo has ZERO extra tokens on todo(get) (open_review_pins_count omitted, empty vecs omitted)
        let plain_todo = dispatch_tool(
            &store,
            "todo",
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
            "todo",
            &json!({
                "action": "get",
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

        // 2. Add rich todo via Core/CLI/UI surface (3 workbench arrays trimmed from MCP schema, preserved in Core/CLI/UI)
        let rich_todo = store
            .add_todo_extended(
                &proj.id,
                "Review Workbench Todo".to_string(),
                Some("src/core.rs".to_string()),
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
                    verification_matrix: Some(vec![
                        TodoVerificationItem {
                            id: String::new(),
                            scenario: "Happy path".to_string(),
                            expected: "Returns 200 OK".to_string(),
                            command: Some("cargo test --workspace".to_string()),
                            status: VerificationStatus::Pass,
                            note: None,
                        },
                        TodoVerificationItem {
                            id: String::new(),
                            scenario: "Traversal guard".to_string(),
                            expected: "Rejects ../ paths".to_string(),
                            command: None,
                            status: VerificationStatus::Pending,
                            note: None,
                        },
                    ]),
                    review_pins: Some(vec![
                        TodoReviewPin {
                            id: String::new(),
                            target: "src\\pins_target.rs:L10-L22".to_string(),
                            comment: "Check null boundary here".to_string(),
                            vein_id: Some(vein_id.clone()),
                            guardrail_id: None,
                            resolved: false,
                            created_at: String::new(),
                            resolved_at: None,
                        },
                        TodoReviewPin {
                            id: String::new(),
                            target: "src/core.rs#process".to_string(),
                            comment: "Add doc comment".to_string(),
                            vein_id: None,
                            guardrail_id: None,
                            resolved: false,
                            created_at: String::new(),
                            resolved_at: None,
                        },
                    ]),
                    evidences: Some(vec![
                        TodoEvidenceItem {
                            id: String::new(),
                            path: "artifacts\\shot.png".to_string(),
                            kind: TodoEvidenceKind::Image,
                            label: Some("UI screenshot".to_string()),
                            created_at: String::new(),
                        },
                        TodoEvidenceItem {
                            id: String::new(),
                            path: "artifacts/run.log".to_string(),
                            kind: TodoEvidenceKind::Log,
                            label: None,
                            created_at: String::new(),
                        },
                    ]),
                    resolve_pin_ids: None,
                },
            )
            .unwrap();
        let todo_id = rich_todo.id.clone();
        let pin1_id = rich_todo.review_pins[0].id.clone();
        let pin2_id = rich_todo.review_pins[1].id.clone();

        // 3. Updating status/context via slimmed MCP `todo(update)` preserves existing pins, matrix, and evidences!
        let after_ctx_update = dispatch_tool(
            &store,
            "todo",
            &json!({
                "action": "update",
                "project": proj.id,
                "todo_id": todo_id,
                "status": "review",
                "context": "共识：保留人工审查钉"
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

        // 4. todo(get) returns open_review_pins_count=2, includes open pin paths in veins_card matching, and lists open pins in resume_prompt
        let handoff = dispatch_tool(
            &store,
            "todo",
            &json!({
                "action": "get",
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

        // 5. resolve_pin_ids via MCP resolves ONLY the target pin and sets resolved_at without touching other pins
        let after_resolve = dispatch_tool(
            &store,
            "todo",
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
        let handoff_after_resolve = dispatch_tool(
            &store,
            "todo",
            &json!({
                "action": "get",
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
            "todo",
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
            "todo",
            &json!({
                "action": "get",
                "project": proj.id,
                "todo_id": todo_id
            }),
        )
        .unwrap();
        assert!(handoff_all_resolved.get("open_review_pins_count").is_none());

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
            .find(|t| t["name"] == "guardrail")
            .unwrap();
        let actions = gr_tool["inputSchema"]["properties"]["action"]["enum"]
            .as_array()
            .unwrap();
        assert!(actions.iter().any(|a| a == "discover"));

        let res = dispatch_tool(
            &store,
            "guardrail",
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
    fn mcp_node_meta_and_aliases_update_canvas_overlay_freely() {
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

        // Three-locks-to-one: canvas metadata, triage, finals, and convergence milestones work via `canvas`
        let meta_res = dispatch_tool(
            &store,
            "canvas",
            &json!({
                "action": "upsert_node",
                "project": proj.id,
                "node_path": "src/core.rs",
                "note": "canvas note",
                "color": "#6366f1",
                "triage": "keep",
                "version_final_group_key": "core_spec"
            }),
        )
        .unwrap();
        assert_eq!(meta_res["ok"], true);
        let alias_res = dispatch_tool(
            &store,
            "canvas",
            &json!({
                "action": "set_aliases",
                "project": proj.id,
                "entries": [{ "node_path": "src/core.rs", "alias": "Core Engine" }]
            }),
        )
        .unwrap();
        assert_eq!(alias_res["updated"], 1);
        // Bare `aliases` legacy map is rejected
        assert!(dispatch_tool(
            &store,
            "canvas",
            &json!({ "action": "set_aliases", "project": proj.id, "aliases": { "src/core.rs": "Legacy" } })
        )
        .is_err());

        // Virtual converge milestone node: idempotent upsert + link convergence + delete_node
        let node_res = dispatch_tool(
            &store,
            "canvas",
            &json!({
                "action": "upsert_node",
                "project": proj.id,
                "name": "milestone_v2",
                "display_name": "V2 Release Gate",
                "role": "converge",
                "color": "#f59e0b",
                "note": "Ship 8-tool MCP"
            }),
        )
        .unwrap();
        assert_eq!(node_res["ok"], true);
        assert_eq!(node_res["node"]["id"], "milestone_v2");
        let node_idemp = dispatch_tool(
            &store,
            "canvas",
            &json!({
                "action": "upsert_node",
                "project": proj.id,
                "name": "milestone_v2",
                "role": "converge",
                "note": "Updated milestone note"
            }),
        )
        .unwrap();
        assert_eq!(node_idemp["ok"], true);
        assert!(node_idemp.get("node").is_none());

        let conv_link = dispatch_tool(
            &store,
            "canvas",
            &json!({
                "action": "upsert_link",
                "project": proj.id,
                "from_path": "src/core.rs",
                "to_path": "milestone_v2",
                "label": "delivers",
                "kind": "converge",
                "flow_state": "active"
            }),
        )
        .unwrap();
        let conv_link_id = conv_link["id"].as_str().unwrap().to_string();
        let conv_link_done = dispatch_tool(
            &store,
            "canvas",
            &json!({
                "action": "upsert_link",
                "project": proj.id,
                "link_id": conv_link_id,
                "flow_state": "done"
            }),
        )
        .unwrap();
        assert_eq!(conv_link_done["flow_state"], "done");

        // Retired canvas actions (move / reorder) are strictly rejected
        for dead in ["move", "reorder"] {
            assert!(dispatch_tool(
                &store,
                "canvas",
                &json!({ "action": dead, "project": proj.id })
            )
            .is_err());
        }

        let live_proj = store.get_project(&proj.id).unwrap();
        assert_eq!(
            live_proj.node_notes.get("src/core.rs").map(String::as_str),
            Some("canvas note")
        );
        assert_eq!(
            live_proj.node_notes.get("milestone_v2").map(String::as_str),
            Some("Updated milestone note")
        );
        assert_eq!(
            live_proj.version_finals.get("core_spec").map(String::as_str),
            Some("src/core.rs")
        );

        let _ = dispatch_tool(
            &store,
            "canvas",
            &json!({ "action": "delete_node", "project": proj.id, "node_path": "milestone_v2" }),
        )
        .unwrap();
        assert!(!store
            .get_project(&proj.id)
            .unwrap()
            .virtual_nodes
            .iter()
            .any(|v| v.id == "milestone_v2"));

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
            r#"{"jsonrpc":"2.0","method":"tools/call","params":{"name":"project","arguments":{"action":"list"}}}"#,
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
            "todo",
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
            "todo",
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
            r#"{"jsonrpc":"2.0","id":23,"method":"tools/call","params":{"name":"project","arguments":[1,2,3]}}"#,
            r#"{"jsonrpc":"2.0","id":24,"method":"tools/call","params":{"name":"project","arguments":"not_obj"}}"#,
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

        // 1. Empty store project(list) returns []
        let empty_list = parse_rpc_ok_payload(&rpc_call_tool(
            &store,
            &mut session,
            json!(1),
            "project",
            json!({ "action": "list" }),
        ));
        assert_eq!(empty_list, json!([]));

        // 2. project: create, set_settings, doctor, purge_orphans; retired hidden actions strictly rejected (0 hidden actions)
        let created = parse_rpc_ok_payload(&rpc_call_tool(
            &store,
            &mut session,
            json!(3),
            "project",
            json!({
                "action": "create",
                "name": "RpcE2E",
                "root_path": repo.to_string_lossy().to_string(),
                "template_id": "software_dev"
            }),
        ));
        let pid = created["id"].as_str().unwrap().to_string();

        // Zero hidden actions: retired actions must all error cleanly
        for hidden_action in [
            "list_templates",
            "update_fields",
            "reorder",
            "set_git_sync",
            "export_csv",
            "unknown_action",
        ] {
            assert_eq!(
                rpc_call_tool(
                    &store,
                    &mut session,
                    json!(10),
                    "project",
                    json!({ "action": hidden_action, "project": pid })
                )["result"]["isError"],
                true,
                "retired/unknown project action '{}' must be rejected",
                hidden_action
            );
        }

        // doctor & purge_orphans
        let _doc = parse_rpc_ok_payload(&rpc_call_tool(
            &store,
            &mut session,
            json!(12),
            "project",
            json!({ "action": "doctor", "project": pid }),
        ));
        let _purged = parse_rpc_ok_payload(&rpc_call_tool(
            &store,
            &mut session,
            json!(13),
            "project",
            json!({ "action": "purge_orphans", "project": pid }),
        ));

        // 3. project(get) mode & missing project boundaries
        for bad_mode in [json!("verbose"), json!(123)] {
            assert_eq!(
                rpc_call_tool(
                    &store,
                    &mut session,
                    json!(16),
                    "project",
                    json!({ "action": "get", "project": pid, "mode": bad_mode })
                )["result"]["isError"],
                true
            );
        }
        assert_eq!(
            rpc_call_tool(
                &store,
                &mut session,
                json!(17),
                "project",
                json!({ "action": "get", "project": "no_such_proj" })
            )["result"]["isError"],
            true
        );

        // 4. project(read_file) handles CJK/space path and rejects traversal
        let prev = parse_rpc_ok_payload(&rpc_call_tool(
            &store,
            &mut session,
            json!(18),
            "project",
            json!({ "action": "read_file", "project": pid, "path": "中文 目录/说明 文档.md" }),
        ));
        assert_eq!(prev["kind"], "markdown");
        assert!(prev["content"].as_str().unwrap().contains("核心逻辑"));
        assert_eq!(
            rpc_call_tool(
                &store,
                &mut session,
                json!(19),
                "project",
                json!({ "action": "read_file", "project": pid, "path": "../escape.txt" })
            )["result"]["isError"],
            true
        );

        // 5. manage_guardrails full JSON-RPC boundary suite (type errors, lock guard, retire, audit non-git)
        assert_eq!(
            rpc_call_tool(
                &store,
                &mut session,
                json!(20),
                "guardrail",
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
            "guardrail",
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
                "guardrail",
                json!({ "action": "list", "project": pid, "format": "xml" })
            )["result"]["isError"],
            true
        );
        // AI cannot self-lock via MCP; Human locks guardrail -> agent update, delete, and removed retire action are all blocked
        assert_eq!(
            rpc_call_tool(
                &store,
                &mut session,
                json!(23),
                "guardrail",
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
                "guardrail",
                json!({ "action": "update", "project": pid, "guardrail_id": gr_id, "title": "Tamper" })
            )["result"]["isError"],
            true
        );
        assert_eq!(
            rpc_call_tool(
                &store,
                &mut session,
                json!(25),
                "guardrail",
                json!({ "action": "delete", "project": pid, "guardrail_id": gr_id })
            )["result"]["isError"],
            true
        );
        assert_eq!(
            rpc_call_tool(
                &store,
                &mut session,
                json!(26),
                "guardrail",
                json!({
                    "action": "retire",
                    "project": pid,
                    "guardrail_id": gr_id,
                    "retire_kind": "removed",
                    "reason": "test"
                })
            )["result"]["isError"],
            true
        );

        // Audit on non-git repo returns clean non-git report
        let audit_res = parse_rpc_ok_payload(&rpc_call_tool(
            &store,
            &mut session,
            json!(28),
            "guardrail",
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
                    "stage",
                    json!({ "action": "add", "project": pid, "name": "BadStage", "progress": bad_prog })
                )["result"]["isError"],
                true
            );
        }
        let st = parse_rpc_ok_payload(&rpc_call_tool(
            &store,
            &mut session,
            json!(30),
            "stage",
            json!({ "action": "add", "project": pid, "name": "BoundaryStage", "progress": 100 }),
        ));
        assert_eq!(st["progress"], 100);

        // 7. inspect_git on non-git repo degrades gracefully
        let git_status = parse_rpc_ok_payload(&rpc_call_tool(
            &store,
            &mut session,
            json!(31),
            "git",
            json!({ "project": pid, "action": "status" }),
        ));
        assert_eq!(git_status["is_git_repo"], false);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn mcp_schema_wire_budget_8_tools_and_portable_guard() {
        let tools = tool_definitions();
        let arr = tools.as_array().expect("tool_definitions must be an array");
        assert_eq!(
            arr.len(),
            schema::MCP_TOOL_COUNT_FROZEN,
            "MCP tool count is frozen at 8"
        );

        let wire = serde_json::to_string(&tools).expect("serialize tool_definitions");
        assert!(
            wire.len() <= schema::MCP_SCHEMA_MAX_WIRE_BYTES,
            "MCP schema wire size {} exceeded hard Step-3 cap of {} bytes",
            wire.len(),
            schema::MCP_SCHEMA_MAX_WIRE_BYTES
        );

        // Verify all 8 tools declare explicit boolean MCP ToolAnnotations (4 standard hints)
        for t in arr {
            let name = t["name"].as_str().unwrap();
            let ann = t["annotations"]
                .as_object()
                .unwrap_or_else(|| panic!("tool '{}' missing annotations object", name));
            for hint in [
                "readOnlyHint",
                "destructiveHint",
                "idempotentHint",
                "openWorldHint",
            ] {
                assert!(
                    ann.get(hint).and_then(|v| v.as_bool()).is_some(),
                    "tool '{}' missing boolean annotation '{}'",
                    name,
                    hint
                );
            }
            assert_eq!(
                ann["openWorldHint"], false,
                "AmberVein tool '{}' is offline-only and must set openWorldHint=false",
                name
            );
            match name {
                "git" => {
                    assert_eq!(ann["readOnlyHint"], true);
                    assert_eq!(ann["destructiveHint"], false);
                    assert_eq!(ann["idempotentHint"], true);
                }
                "review" | "stage" => {
                    assert_eq!(ann["readOnlyHint"], false);
                    assert_eq!(ann["destructiveHint"], false);
                    assert_eq!(ann["idempotentHint"], false);
                }
                _ => {
                    assert_eq!(ann["readOnlyHint"], false);
                    assert_eq!(ann["destructiveHint"], true);
                    assert_eq!(ann["idempotentHint"], false);
                }
            }
        }

        // Verify exact advertised action enums across all 8 tools
        let expect_actions = |tool_name: &str, expected: &[&str]| {
            let t = arr
                .iter()
                .find(|t| t["name"] == tool_name)
                .unwrap_or_else(|| panic!("tool '{}' must exist", tool_name));
            let actual: Vec<&str> = t["inputSchema"]["properties"]["action"]["enum"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|v| v.as_str())
                .collect();
            assert_eq!(actual, expected, "action mismatch on tool '{}'", tool_name);
        };
        expect_actions(
            "project",
            &[
                "list",
                "get",
                "create",
                "set_settings",
                "scan",
                "read_file",
                "doctor",
                "purge_orphans",
            ],
        );
        expect_actions(
            "vein",
            &["list", "get", "add", "update", "delete", "match", "impact"],
        );
        expect_actions(
            "guardrail",
            &[
                "list",
                "add",
                "update",
                "delete",
                "propose",
                "list_proposals",
                "sync_preview",
                "audit",
                "discover",
            ],
        );
        expect_actions("git", &["status", "file_diff", "log", "commit_diff"]);
        expect_actions(
            "todo",
            &[
                "get",
                "add",
                "update",
                "delete",
                "list_claimable",
                "claim",
                "release",
            ],
        );
        expect_actions("review", &["list", "get", "add", "update"]);
        expect_actions(
            "canvas",
            &[
                "set_aliases",
                "upsert_node",
                "delete_node",
                "upsert_link",
                "delete_link",
                "pin_view",
            ],
        );
        expect_actions("stage", &["add", "update"]);

        // Verify vein retains all 5 layouts, color, and 4+ level typed spine nesting
        let vein_props = &arr.iter().find(|t| t["name"] == "vein").unwrap()["inputSchema"]["properties"];
        let layouts: Vec<&str> = vein_props["layout"]["enum"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        assert_eq!(
            layouts,
            vec![
                "logic",
                "bilateral",
                "vertical_axis",
                "horizontal_axis",
                "fishbone"
            ]
        );
        assert!(vein_props.get("color").is_some());
        let l1 = &vein_props["spine"]["items"];
        let l2 = &l1["properties"]["branches"]["items"];
        let l3 = &l2["properties"]["branches"]["items"];
        let l4 = &l3["properties"]["branches"]["items"];
        let l5 = &l4["properties"]["branches"]["items"];
        for (idx, level) in [l1, l2, l3, l4, l5].iter().enumerate() {
            assert_eq!(
                level["type"],
                "object",
                "spine level {} must be typed object",
                idx + 1
            );
            assert!(
                level["properties"]["path"]["type"] == "string",
                "spine level {} must type path as string",
                idx + 1
            );
        }
        assert!(l2["properties"].get("side").is_some());

        // Verify preserved key parameters across tools
        let todo_props = &arr.iter().find(|t| t["name"] == "todo").unwrap()["inputSchema"]["properties"];
        assert!(todo_props.get("allow_path_conflict").is_some());
        assert!(todo_props.get("verification_matrix").is_none());
        assert!(todo_props.get("review_pins").is_none());
        assert!(todo_props.get("evidences").is_none());
        assert!(todo_props.get("start_date").is_none());
        assert!(todo_props.get("due_date").is_none());
        let review_props = &arr.iter().find(|t| t["name"] == "review").unwrap()["inputSchema"]["properties"];
        assert!(review_props.get("participants").is_some());
        let gr_props = &arr.iter().find(|t| t["name"] == "guardrail").unwrap()["inputSchema"]["properties"];
        assert!(gr_props.get("supersedes").is_some());

        // Guard: strictly ZERO bare `{"type":"object"}` without `properties` anywhere in schema
        fn collect_bare_objects(v: &Value, path: &str, out: &mut Vec<String>) {
            match v {
                Value::Object(map) => {
                    if map.get("type").and_then(|t| t.as_str()) == Some("object")
                        && !map.contains_key("properties")
                    {
                        out.push(path.to_string());
                    }
                    for (k, child) in map {
                        let next = format!("{}.{}", path, k);
                        collect_bare_objects(child, &next, out);
                    }
                }
                Value::Array(items) => {
                    for (idx, child) in items.iter().enumerate() {
                        let next = format!("{}[{}]", path, idx);
                        collect_bare_objects(child, &next, out);
                    }
                }
                _ => {}
            }
        }
        let mut bare_objs = Vec::new();
        for tool in arr {
            let name = tool["name"].as_str().unwrap_or("unknown");
            collect_bare_objects(&tool["inputSchema"], name, &mut bare_objs);
        }
        assert_eq!(
            bare_objs.len(),
            0,
            "Zero bare object schemas allowed; found: {:?}",
            bare_objs
        );
    }

    #[test]
    fn mcp_production_code_never_references_human_lock_surfaces() {
        fn collect_mcp_prod_rs(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).expect("read src/mcp dir") {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    collect_mcp_prod_rs(&path, out);
                } else if path.extension().and_then(|s| s.to_str()) == Some("rs") {
                    let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
                    if name == "tests.rs" || name.ends_with("_test.rs") {
                        continue;
                    }
                    out.push(path);
                }
            }
        }

        let mcp_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src")
            .join("mcp");
        let mut prod_files = Vec::new();
        collect_mcp_prod_rs(&mcp_dir, &mut prod_files);
        assert!(
            prod_files.len() >= 4,
            "Expected >= 4 MCP production modules, found {}",
            prod_files.len()
        );

        const FORBIDDEN: &[&str] = &[
            // Human-only lock / seal surfaces
            "ChangeActor::Human",
            "HumanApprovalSeal",
            "set_guardrail_origin",
            "resolve_guardrail_collision",
            "approve_guardrail_proposal",
            "reject_guardrail_proposal",
            // Human-only IDE disk sync / uninstall (gr-07656f3b)
            "sync_ide_guardrails",
            "uninstall_ide_guardrails",
            "apply_ide_sync",
            "uninstall_ide_sync",
            // Human-only guardrail batch purge
            "purge_stale_guardrails",
            // Destructive Git / disk write operations
            "revert_git_tracked_file",
            "restore_git_checkpoint",
            "commit_git_staged",
            // Human-default canvas convenience wrappers (must always call `*_for_actor(..., ChangeActor::Agent)`)
            "set_node_note(",
            "set_node_stage(",
            "mark_version_final(",
            "set_node_alias(",
            "set_node_aliases_batch(",
            "set_node_color(",
            "set_node_triage(",
            "set_node_role(",
            "add_node_link(",
            "update_node_link(",
        ];

        for path in &prod_files {
            let raw = std::fs::read_to_string(path)
                .unwrap_or_else(|e| panic!("failed to read {}: {}", path.display(), e));
            let cleaned = ambervein_core::source_lex::strip_comments_only(
                ambervein_core::source_lex::SourceLang::Rust,
                &raw,
                true,
            );
            for forbidden in FORBIDDEN {
                assert!(
                    !cleaned.contains(forbidden),
                    "MCP production module {} must NEVER reference human-only/destructive surface `{}`",
                    path.display(),
                    forbidden
                );
            }
        }
    }

    #[test]
    fn mcp_manage_vein_match_eliminates_double_serialization_and_enforces_max_chars() {
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!("ambervein_mcp_vein_compact_{}", ts));
        let repo = base.join("repo");
        std::fs::create_dir_all(repo.join("src")).unwrap();
        std::fs::write(repo.join("src/a.rs"), "pub fn entry_a() {}\n").unwrap();
        std::fs::write(repo.join("src/b.rs"), "pub fn sink_b() {}\n").unwrap();

        let store = ProjectStore::open(base.join("store.json")).unwrap();
        let proj = store
            .create_project(
                "VeinCompactDemo".to_string(),
                repo.to_string_lossy().to_string(),
                "software_dev".to_string(),
                String::new(),
            )
            .unwrap();

        dispatch_tool(
            &store,
            "vein",
            &json!({
                "action": "add",
                "project": proj.id,
                "title": "Compact Match Flow",
                "layout": "logic",
                "rationale": "Verify compact match omits duplicated per-item card_markdown.",
                "spine": [
                    { "path": "src/a.rs#entry_a", "relation": "entry" },
                    { "path": "src/b.rs#sink_b", "relation": "writes" }
                ]
            }),
        )
        .unwrap();

        // Default compact mode omits per-item card_markdown and caps top-level card_markdown
        let compact = dispatch_tool(
            &store,
            "vein",
            &json!({
                "action": "match",
                "project": proj.id,
                "path": "src/a.rs",
                "max_chars": 100
            }),
        )
        .unwrap();
        assert!(compact["card_markdown"].as_str().unwrap().chars().count() <= 100);
        let first_match = &compact["matches"].as_array().unwrap()[0];
        assert!(
            first_match.get("card_markdown").is_none(),
            "compact match must omit duplicated per-item card_markdown: {:?}",
            first_match
        );

        // Explicit full mode retains per-item card_markdown, also bounded by max_chars
        let full = dispatch_tool(
            &store,
            "vein",
            &json!({
                "action": "match",
                "project": proj.id,
                "path": "src/a.rs",
                "format": "full",
                "max_chars": 90
            }),
        )
        .unwrap();
        let full_first = &full["matches"].as_array().unwrap()[0];
        let item_card = full_first["card_markdown"].as_str().unwrap();
        assert!(!item_card.is_empty());
        assert!(item_card.chars().count() <= 90);

        // Both compact and full `manage_vein(match)` expose identical single-source `slice_hash`
        let compact_hash = compact["neural_slice"]["slice_hash"]
            .as_str()
            .expect("compact match must include neural_slice.slice_hash");
        let full_hash = full["neural_slice"]["slice_hash"]
            .as_str()
            .expect("full match must include neural_slice.slice_hash");
        assert!(!compact_hash.is_empty());
        assert_eq!(compact_hash, full_hash);
        assert!(compact["neural_slice"]["telegram_preview"]
            .as_str()
            .unwrap()
            .starts_with("@AV-SLICE v1 seed=src/a.rs hash="));

        // `manage_guardrails(discover, format="compact")` strictly strips `ai_bootstrap_prompt`
        let disc_compact = dispatch_tool(
            &store,
            "guardrail",
            &json!({
                "action": "discover",
                "project": proj.id,
                "format": "compact"
            }),
        )
        .unwrap();
        assert!(
            disc_compact.get("ai_bootstrap_prompt").is_none(),
            "discover(compact) must strip ai_bootstrap_prompt: {:?}",
            disc_compact
        );
        let disc_full = dispatch_tool(
            &store,
            "guardrail",
            &json!({
                "action": "discover",
                "project": proj.id,
                "format": "full"
            }),
        )
        .unwrap();
        assert!(disc_full["ai_bootstrap_prompt"]
            .as_str()
            .is_some_and(|s| !s.is_empty()));

        // `todo(action="get")` writes `<512B` cross-process MCP seed stamp under `runtime_cache_dir()`
        let todo_val = dispatch_tool(
            &store,
            "todo",
            &json!({
                "action": "add",
                "project": proj.id,
                "title": "Seed stamp test",
                "node_path": "src/a.rs"
            }),
        )
        .unwrap();
        let todo_id = todo_val["id"].as_str().unwrap();
        let _ = dispatch_tool(
            &store,
            "todo",
            &json!({ "action": "get", "project": proj.id, "todo_id": todo_id }),
        )
        .unwrap();
        let stamp_path = ambervein_core::mcp_seed_stamp_path(&repo, &proj.id, None);
        assert!(stamp_path.is_file(), "get_todo must write mcp-seed stamp");
        assert!(
            std::fs::metadata(&stamp_path).unwrap().len() < 512,
            "mcp-seed stamp must stay strictly < 512 bytes"
        );
        let _ = std::fs::remove_file(&stamp_path);
        let _ = std::fs::remove_file(format!("{}.lock", stamp_path.display()));

        // `manage_todo(claim)` with explicit `worktree_branch` writes stamp under that branch fp
        let wt_todo = dispatch_tool(
            &store,
            "todo",
            &json!({
                "action": "add",
                "project": proj.id,
                "title": "WT Claim Seed",
                "node_path": "src/a.rs",
                "dispatch_mode": "open_for_ai"
            }),
        )
        .unwrap();
        let wt_todo_id = wt_todo["id"].as_str().unwrap();
        let _ = dispatch_tool(
            &store,
            "todo",
            &json!({
                "action": "claim",
                "project": proj.id,
                "todo_id": wt_todo_id,
                "worktree_branch": "feat/wt-agent-1"
            }),
        )
        .unwrap();
        let wt_stamp_path =
            ambervein_core::mcp_seed_stamp_path(&repo, &proj.id, Some("feat/wt-agent-1"));
        assert!(
            wt_stamp_path.is_file(),
            "claim with worktree_branch must stamp under that branch"
        );
        let _ = std::fs::remove_file(&wt_stamp_path);
        let _ = std::fs::remove_file(format!("{}.lock", wt_stamp_path.display()));

        // Verify byte-identical `slice_hash` between MCP `manage_vein(match)` and direct `project_neural_slice`
        let proj_live = store.get_project(&proj.id).unwrap();
        let mut direct_opts = ambervein_core::NeuralSliceOptions::new("src/a.rs", ambervein_core::SliceToolMode::Auto);
        direct_opts.apply_silence_gate = false;
        let direct_slice = ambervein_core::project_neural_slice(
            &ambervein_core::NeuralTruthView::from_project(&proj_live),
            None,
            None,
            &direct_opts,
        );
        assert_eq!(compact_hash, direct_slice.slice_hash);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn mcp_guardrail_proposal_inbox_and_human_privilege_boundary() {
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!("ambervein_mcp_gr_inbox_{}", ts));
        let repo = base.join("repo");
        std::fs::create_dir_all(repo.join("src")).unwrap();
        std::fs::write(repo.join("src/engine.rs"), "pub fn run_engine() {}\n").unwrap();
        let store = ProjectStore::open(base.join("store.json")).unwrap();
        let proj = store
            .create_project(
                "Inbox MCP".to_string(),
                repo.to_string_lossy().to_string(),
                "software_dev".to_string(),
                String::new(),
            )
            .unwrap();
        let pid = proj.id.clone();

        // 1. Agent proposes guardrail -> queued as grp-* in sidecar, NOT in arch_guardrails
        let proposed = call_mcp_jsonrpc(
            &store,
            901,
            "guardrail",
            json!({
                "action": "propose",
                "project": pid,
                "title": "Engine Single Entry",
                "why_it_matters": "Prevents bypassing state invariants",
                "path": "src/engine.rs",
                "symbols": ["run_engine"],
                "when_to_use": "Executing core engine steps",
                "anti_pattern": "Never mutate state directly outside run_engine",
                "forbidden_patterns": ["UNSAFE_ENGINE_BYPASS"]
            }),
        );
        let prop_id = proposed["id"].as_str().unwrap().to_string();
        assert!(prop_id.starts_with("grp-"));
        assert_eq!(proposed["status"], "pending");

        // 2. guardrail(list) embeds pending_proposal_count == 1 without adding to arch_guardrails
        let listed = call_mcp_jsonrpc(
            &store,
            902,
            "guardrail",
            json!({ "action": "list", "project": pid }),
        );
        assert_eq!(listed["total_count"], 0);
        assert_eq!(listed["pending_proposal_count"], 1);

        // 3. guardrail(list_proposals) returns the pending proposal
        let props_res = call_mcp_jsonrpc(
            &store,
            903,
            "guardrail",
            json!({ "action": "list_proposals", "project": pid }),
        );
        assert_eq!(props_res["count"], 1);
        assert_eq!(props_res["items"][0]["id"], prop_id);

        // 4. MCP strictly blocks human-only approve / reject / resolve_collision / lock
        for blocked in ["approve", "reject", "resolve_collision", "lock"] {
            assert!(
                dispatch_tool(
                    &store,
                    "guardrail",
                    &json!({ "action": blocked, "project": pid, "guardrail_id": prop_id })
                )
                .is_err(),
                "MCP must block human-only action '{}'",
                blocked
            );
        }

        // 5. Human approval promotes proposal directly into human_locked and resets pending count
        let (approved_prop, locked_gr) = store
            .approve_guardrail_proposal(&pid, &prop_id, None, ChangeActor::Human)
            .unwrap();
        assert_eq!(
            approved_prop.approved_guardrail_id.as_deref(),
            Some(locked_gr.id.as_str())
        );
        assert_eq!(locked_gr.origin, ambervein_core::GuardrailOrigin::HumanLocked);

        let listed_after = call_mcp_jsonrpc(
            &store,
            904,
            "guardrail",
            json!({ "action": "list", "project": pid }),
        );
        assert_eq!(listed_after["total_count"], 1);
        assert_eq!(listed_after["pending_proposal_count"], 0);

        // 6. guardrail(action="audit") surfaces unconfirmed_draft_count only when > 0, and invalid action lists all schema actions
        let added_draft = call_mcp_jsonrpc(
            &store,
            905,
            "guardrail",
            json!({
                "action": "add",
                "project": pid,
                "title": "Draft Engine Rule",
                "why_it_matters": "Draft awaiting human lock",
                "path": "src/engine.rs",
                "when_to_use": "Touching engine",
                "anti_pattern": "Do not bypass engine"
            }),
        );
        let draft_id = added_draft["id"].as_str().unwrap().to_string();

        let audit_with_draft = call_mcp_jsonrpc(
            &store,
            906,
            "guardrail",
            json!({ "action": "audit", "project": pid }),
        );
        assert_eq!(audit_with_draft["unconfirmed_draft_count"], 1);

        store
            .set_guardrail_origin(
                &pid,
                &draft_id,
                ambervein_core::GuardrailOrigin::HumanLocked,
                ChangeActor::Human,
            )
            .unwrap();
        let audit_after_lock = call_mcp_jsonrpc(
            &store,
            907,
            "guardrail",
            json!({ "action": "audit", "project": pid }),
        );
        assert!(
            audit_after_lock.get("unconfirmed_draft_count").is_none(),
            "unconfirmed_draft_count must be omitted when 0, got: {}",
            audit_after_lock
        );

        let invalid_err = dispatch_tool(
            &store,
            "guardrail",
            &json!({ "action": "bogus_action", "project": pid }),
        )
        .unwrap_err()
        .to_string();
        assert!(
            invalid_err.contains("propose") && invalid_err.contains("list_proposals"),
            "Invalid guardrail action error must list propose and list_proposals, got: {}",
            invalid_err
        );

        if let Some(parent) =
            ambervein_core::guardrail_inbox_path(&store.get_project(&pid).unwrap()).parent()
        {
            let _ = std::fs::remove_dir_all(parent);
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn mcp_todo_update_replaces_clears_and_validates_tags() {
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!("ambervein_mcp_todo_tags_{}", ts));
        let repo = base.join("repo");
        std::fs::create_dir_all(&repo).unwrap();

        let store = ProjectStore::open(base.join("store.json")).unwrap();
        let proj = store
            .create_project(
                "Todo Tags QA".to_string(),
                repo.to_string_lossy().to_string(),
                "software_dev".to_string(),
                String::new(),
            )
            .unwrap();

        let created = dispatch_tool(
            &store,
            "todo",
            &json!({
                "action": "add",
                "project": proj.id,
                "title": "Initial todo",
                "tags": ["v1.0.1", "old"]
            }),
        )
        .unwrap();
        let tid = created["id"].as_str().unwrap().to_string();
        assert_eq!(created["tags"], json!(["v1.0.1", "old"]));

        // Omitting `tags` preserves existing tags
        let unchanged = dispatch_tool(
            &store,
            "todo",
            &json!({
                "action": "update",
                "project": proj.id,
                "todo_id": tid,
                "title": "Renamed todo"
            }),
        )
        .unwrap();
        assert_eq!(unchanged["tags"], json!(["v1.0.1", "old"]));

        // Passing `tags` replaces, trims, drops empty, and deduplicates
        let replaced = dispatch_tool(
            &store,
            "todo",
            &json!({
                "action": "update",
                "project": proj.id,
                "todo_id": tid,
                "tags": [" v1.1.0 ", "benchmark", "v1.1.0", "  "]
            }),
        )
        .unwrap();
        assert_eq!(replaced["tags"], json!(["v1.1.0", "benchmark"]));

        // Passing empty array clears tags
        let cleared = dispatch_tool(
            &store,
            "todo",
            &json!({
                "action": "update",
                "project": proj.id,
                "todo_id": tid,
                "tags": []
            }),
        )
        .unwrap();
        assert_eq!(cleared["tags"], json!([]));

        // Non-array or non-string element returns an explicit error
        assert!(dispatch_tool(
            &store,
            "todo",
            &json!({
                "action": "update",
                "project": proj.id,
                "todo_id": tid,
                "tags": "not-an-array"
            })
        )
        .is_err());
        assert!(dispatch_tool(
            &store,
            "todo",
            &json!({
                "action": "update",
                "project": proj.id,
                "todo_id": tid,
                "tags": ["ok", 123]
            })
        )
        .is_err());

        let _ = std::fs::remove_dir_all(&base);
    }
