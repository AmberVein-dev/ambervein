//! End-to-end contract tests for the compiled `ambervein-cli` binary.
//!
//! Spawns real `ambervein-cli` subprocesses against isolated temporary stores, state dirs, and
//! cache dirs, verifying exit codes, JSON schemas, `doctor` physical `issues` vs `advisories`
//! separation, `guardrail audit` blocking codes, `vein match`, `git status`, and the 8-tool MCP
//! stdio JSON-RPC wire budget (`<= 10,500 B`, `bare_objs == 0`, 0 hidden actions).

use serde_json::Value;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_TMP_ID: AtomicU64 = AtomicU64::new(1);

struct TestEnv {
    base: PathBuf,
    repo: PathBuf,
    store: PathBuf,
    state_dir: PathBuf,
    cache_dir: PathBuf,
}

impl TestEnv {
    fn new(tag: &str) -> Self {
        let seq = NEXT_TMP_ID.fetch_add(1, Ordering::Relaxed);
        let base = std::env::temp_dir().join(format!(
            "ambervein_cli_contract_{}_{}_{}",
            tag,
            std::process::id(),
            seq
        ));
        let repo = base.join("repo");
        let store = base.join("store").join("ambervein_store.json");
        let state_dir = base.join("state");
        let cache_dir = base.join("cache");
        fs::create_dir_all(&repo).unwrap();
        fs::create_dir_all(store.parent().unwrap()).unwrap();
        fs::create_dir_all(&state_dir).unwrap();
        fs::create_dir_all(&cache_dir).unwrap();
        Self {
            base,
            repo,
            store,
            state_dir,
            cache_dir,
        }
    }

    fn cli(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_ambervein-cli"))
            .arg("--store")
            .arg(&self.store)
            .args(args)
            .env("AMBERVEIN_STORE_PATH", &self.store)
            .env("AMBERVEIN_STATE_DIR", &self.state_dir)
            .env("AMBERVEIN_CACHE_DIR", &self.cache_dir)
            .env("AMBERVEIN_DISABLE_HOOK_DETACHED_REBUILD", "1")
            .output()
            .expect("spawn ambervein-cli")
    }

    fn cli_json(&self, args: &[&str]) -> (i32, Value) {
        let mut full = vec!["--json"];
        full.extend_from_slice(args);
        let out = self.cli(&full);
        let code = out.status.code().unwrap_or(-1);
        let stdout = String::from_utf8_lossy(&out.stdout).to_string();
        let stderr = String::from_utf8_lossy(&out.stderr).to_string();
        let val: Value = serde_json::from_str(stdout.trim()).unwrap_or_else(|e| {
            panic!(
                "CLI JSON parse failed (code={}, err={})\nstdout:\n{}\nstderr:\n{}",
                code, e, stdout, stderr
            )
        });
        (code, val)
    }

    fn git(&self, args: &[&str]) {
        let out = Command::new("git")
            .current_dir(&self.repo)
            .args([
                "-c",
                "core.fsmonitor=false",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=",
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
            ])
            .args(args)
            .output()
            .expect("run git");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

impl Drop for TestEnv {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

fn count_bare_objects(v: &Value) -> usize {
    match v {
        Value::Object(map) => {
            let is_bare = map.get("type").and_then(Value::as_str) == Some("object")
                && !map.contains_key("properties");
            let self_hit = usize::from(is_bare);
            self_hit + map.values().map(count_bare_objects).sum::<usize>()
        }
        Value::Array(arr) => arr.iter().map(count_bare_objects).sum(),
        _ => 0,
    }
}

#[test]
fn cli_contract_project_doctor_exit_codes_and_advisory_isolation() {
    let env = TestEnv::new("doctor");
    fs::create_dir_all(env.repo.join("src")).unwrap();
    fs::write(env.repo.join("src/main.rs"), "pub fn main() {}\n").unwrap();
    for i in 0..7 {
        fs::write(
            env.repo.join(format!("src/mod_{}.rs", i)),
            "pub fn run() {}\n",
        )
        .unwrap();
    }

    let repo_str = env.repo.to_string_lossy().to_string();
    let (code, created) = env.cli_json(&[
        "project",
        "create",
        "--name",
        "DoctorDemo",
        "--root",
        &repo_str,
    ]);
    assert_eq!(code, 0);
    assert_eq!(created["name"], "DoctorDemo");

    let (list_code, listed) = env.cli_json(&["project", "list"]);
    assert_eq!(list_code, 0);
    assert_eq!(listed.as_array().unwrap().len(), 1);

    // 1. Clean project -> doctor --fail-on-issues exits 0 with 5 token budget checks
    let (doc_code, doc) = env.cli_json(&["project", "doctor", "DoctorDemo", "--fail-on-issues"]);
    assert_eq!(doc_code, 0);
    assert_eq!(doc["summary"]["total_issues"], 0);
    assert_eq!(doc["token_budget"]["checks"].as_array().unwrap().len(), 5);
    assert_eq!(doc["token_budget"]["total_budget"], 4000);
    assert_eq!(doc["token_budget"]["vein_budget"], 1500);
    assert_eq!(doc["token_budget"]["link_budget"], 1000);

    // 2. Advisory-only (TokenBudgetExceeded on link_l1_bucket) MUST still exit 0 on --fail-on-issues
    let cjk_note = "跨层契约校验说明：".repeat(14); // 126 chars <= 140 cap (~189 tok each)
    for i in 0..7 {
        let to_p = format!("src/mod_{}.rs", i);
        let (lc, _) = env.cli_json(&[
            "link",
            "add",
            "DoctorDemo",
            "src/main.rs",
            &to_p,
            "--label",
            "sync",
            "--note",
            &cjk_note,
        ]);
        assert_eq!(lc, 0);
    }
    let (adv_code, adv_doc) =
        env.cli_json(&["project", "doctor", "DoctorDemo", "--fail-on-issues"]);
    assert_eq!(
        adv_code, 0,
        "advisories must never fail pre-commit (--fail-on-issues)"
    );
    assert_eq!(adv_doc["summary"]["total_issues"], 0);
    assert!(adv_doc["summary"]["total_advisories"].as_u64().unwrap_or(0) >= 1);
    assert!(adv_doc["advisories"]
        .as_array()
        .unwrap()
        .iter()
        .any(|a| a["category"] == "token_budget_exceeded" && a["severity"] == "advisory"));

    // 3. Real orphan metadata -> doctor --fail-on-issues exits 2; purge-orphans restores exit 0
    let (nc, _) = env.cli_json(&[
        "node",
        "note",
        "DoctorDemo",
        "src/mod_6.rs",
        "temporary note",
    ]);
    assert_eq!(nc, 0);
    fs::remove_file(env.repo.join("src/mod_6.rs")).unwrap();

    let (fail_code, fail_doc) =
        env.cli_json(&["project", "doctor", "DoctorDemo", "--fail-on-issues"]);
    assert_eq!(fail_code, 2);
    assert!(fail_doc["summary"]["total_issues"].as_u64().unwrap() >= 1);

    let (purge_code, purge_res) = env.cli_json(&["project", "purge-orphans", "DoctorDemo"]);
    assert_eq!(purge_code, 0);
    assert!(purge_res["purged_count"].as_u64().unwrap() >= 1);

    // Also remove the now-broken link so total_issues returns to 0
    let (_, proj) = env.cli_json(&["project", "get", "DoctorDemo"]);
    let broken_link_id = proj["node_links"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["to_path"] == "src/mod_6.rs")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let (dl_code, _) = env.cli_json(&["link", "delete", "DoctorDemo", &broken_link_id]);
    assert_eq!(dl_code, 0);

    let (clean_again, _) = env.cli_json(&["project", "doctor", "DoctorDemo", "--fail-on-issues"]);
    assert_eq!(clean_again, 0);
}

#[test]
fn cli_contract_guardrail_audit_vein_match_and_git_status() {
    let env = TestEnv::new("audit_vein_git");
    fs::create_dir_all(env.repo.join("src")).unwrap();
    fs::write(
        env.repo.join("src/channel.rs"),
        "pub fn safe_exec() { /* encapsulated */ }\n",
    )
    .unwrap();
    fs::write(env.repo.join("src/caller.rs"), "pub fn call_ok() {}\n").unwrap();
    env.git(&["init"]);
    env.git(&["add", "."]);
    env.git(&["commit", "-m", "initial commit"]);

    let repo_str = env.repo.to_string_lossy().to_string();
    let (c, _) = env.cli_json(&[
        "project",
        "create",
        "--name",
        "AuditDemo",
        "--root",
        &repo_str,
    ]);
    assert_eq!(c, 0);

    // Add human_locked guardrail via CLI
    let (gc, gr) = env.cli_json(&[
        "guardrail",
        "add",
        "AuditDemo",
        "--title",
        "Safe Channel",
        "--why",
        "Prevent raw bypass",
        "--path",
        "src/channel.rs",
        "--symbol",
        "safe_exec",
        "--when",
        "exec",
        "--anti",
        "Never call RAW_BYPASS_CMD directly",
        "--forbidden-pattern",
        "RAW_BYPASS_CMD",
    ]);
    assert_eq!(gc, 0);
    assert_eq!(gr["origin"], "human_locked");

    // Clean audit -> exit 0
    let (ac_clean, rep_clean) = env.cli_json(&["guardrail", "audit", "AuditDemo", "--fail-on", "high"]);
    assert_eq!(ac_clean, 0);
    assert_eq!(rep_clean["summary"]["passed"], true);

    // Add CausalVein and verify `vein list` + `vein match` JSON contract
    let spine_json = r#"[{"path":"src/channel.rs","symbol":"safe_exec","label":"Channel"},{"path":"src/caller.rs","symbol":"call_ok","label":"Caller"}]"#;
    let (vc, vein) = env.cli_json(&[
        "vein",
        "add",
        "AuditDemo",
        "--title",
        "Exec Pipeline",
        "--layout",
        "logic",
        "--spine-json",
        spine_json,
    ]);
    assert_eq!(vc, 0);
    assert_eq!(vein["title"], "Exec Pipeline");

    let (vl, vlist) = env.cli_json(&["vein", "list", "AuditDemo"]);
    assert_eq!(vl, 0);
    assert_eq!(vlist["total_count"], 1);

    let (vm, vmatch) = env.cli_json(&["vein", "match", "AuditDemo", "--path", "src/caller.rs"]);
    assert_eq!(vm, 0);
    assert_eq!(vmatch["matched_count"], 1);
    assert!(vmatch["card_markdown"]
        .as_str()
        .unwrap()
        .contains("Exec Pipeline"));

    // Introduce staged L2 violation -> `git status` sees dirty file & `guardrail audit --staged --fail-on high` exits 2
    fs::write(
        env.repo.join("src/caller.rs"),
        "pub fn call_ok() { let _ = RAW_BYPASS_CMD(); }\n",
    )
    .unwrap();
    env.git(&["add", "src/caller.rs"]);

    let (gs, status) = env.cli_json(&["git", "status", "AuditDemo"]);
    assert_eq!(gs, 0);
    assert_eq!(status["is_git_repo"], true);
    assert!(status["files"]
        .as_array()
        .unwrap()
        .iter()
        .any(|f| f["path"] == "src/caller.rs"));

    let (ac_fail, rep_fail) =
        env.cli_json(&["guardrail", "audit", "AuditDemo", "--staged", "--fail-on", "high"]);
    assert_eq!(ac_fail, 2);
    assert_eq!(rep_fail["summary"]["passed"], false);
    assert_eq!(rep_fail["summary"]["high"], 1);
    assert_eq!(rep_fail["findings"][0]["level"], "l2_forbidden_pattern");
}

#[test]
fn cli_contract_mcp_stdio_8_tools_wire_budget_and_live_calls() {
    let env = TestEnv::new("mcp_stdio");
    fs::create_dir_all(env.repo.join("src")).unwrap();
    fs::write(env.repo.join("src/lib.rs"), "pub fn ping() {}\n").unwrap();
    env.git(&["init"]);
    env.git(&["add", "."]);
    env.git(&["commit", "-m", "init"]);

    let repo_str = env.repo.to_string_lossy().to_string();
    let (c, _) = env.cli_json(&[
        "project",
        "create",
        "--name",
        "McpDemo",
        "--root",
        &repo_str,
    ]);
    assert_eq!(c, 0);

    let mut child = Command::new(env!("CARGO_BIN_EXE_ambervein-cli"))
        .arg("--store")
        .arg(&env.store)
        .arg("mcp")
        .env("AMBERVEIN_STORE_PATH", &env.store)
        .env("AMBERVEIN_STATE_DIR", &env.state_dir)
        .env("AMBERVEIN_CACHE_DIR", &env.cache_dir)
        .env("AMBERVEIN_DISABLE_HOOK_DETACHED_REBUILD", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn ambervein-cli mcp");

    let requests = [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"contract-test","version":"1.0"}}}"#,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized","params":{}}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}"#,
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"project","arguments":{"action":"doctor","project":"McpDemo"}}}"#,
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"git","arguments":{"action":"status","project":"McpDemo"}}}"#,
        r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"project","arguments":{"action":"export_csv","project":"McpDemo"}}}"#,
        r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"project","arguments":{"action":"reorder","project":"McpDemo"}}}"#,
    ];
    {
        let stdin = child.stdin.as_mut().expect("child stdin");
        for req in requests {
            writeln!(stdin, "{}", req).unwrap();
        }
        stdin.flush().unwrap();
    }
    drop(child.stdin.take());

    let output = child.wait_with_output().expect("wait mcp child");
    assert!(
        output.status.success(),
        "mcp process failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let lines: Vec<Value> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).expect("valid json-rpc response line"))
        .collect();
    assert_eq!(lines.len(), 6, "expected 6 responses (ids 1..6)");

    // Verify 8-tool MCP contract, exact tool names, wire budget <= 10,500 B, and bare_objs == 0
    let tools_resp = lines.iter().find(|r| r["id"] == 2).unwrap();
    let tools = tools_resp["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 8, "MCP must expose strictly 8 tools");
    let mut tool_names: Vec<&str> = tools
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    tool_names.sort_unstable();
    assert_eq!(
        tool_names,
        vec!["canvas", "git", "guardrail", "project", "review", "stage", "todo", "vein"]
    );
    let wire_bytes = serde_json::to_vec(tools).unwrap().len();
    assert!(
        wire_bytes <= 10_500,
        "MCP tool_definitions exceeded 10,500 B budget: {} B",
        wire_bytes
    );
    let bare_objs: usize = tools.iter().map(count_bare_objects).sum();
    assert_eq!(bare_objs, 0, "MCP schema must contain 0 bare objects");

    // Verify retired/hidden actions are rejected over stdio (`0 hidden actions`)
    for retired_id in [5, 6] {
        let resp = lines.iter().find(|r| r["id"] == retired_id).unwrap();
        assert_eq!(
            resp["result"]["isError"],
            Value::Bool(true),
            "retired/hidden action request id={} must be rejected with isError=true",
            retired_id
        );
    }

    // Verify `project(action="doctor")` and `git(action="status")` live responses
    let doctor_resp = lines.iter().find(|r| r["id"] == 3).unwrap();
    let doctor_text = doctor_resp["result"]["content"][0]["text"].as_str().unwrap();
    let doctor_json: Value = serde_json::from_str(doctor_text).unwrap();
    assert_eq!(doctor_json["summary"]["total_issues"], 0);
    assert_eq!(
        doctor_json["token_budget"]["checks"].as_array().unwrap().len(),
        5
    );

    let git_resp = lines.iter().find(|r| r["id"] == 4).unwrap();
    let git_text = git_resp["result"]["content"][0]["text"].as_str().unwrap();
    let git_json: Value = serde_json::from_str(git_text).unwrap();
    assert_eq!(git_json["is_git_repo"], true);
    assert!(Path::new(&env.store).is_file());
}

#[test]
fn cli_contract_stop_hook_silent_when_clean_alerts_on_issues_and_guards_loops() {
    let env = TestEnv::new("stop_hook");
    env.git(&["init", "-q"]);
    env.git(&["config", "user.email", "contract@ambervein.local"]);
    env.git(&["config", "user.name", "Contract Tester"]);
    fs::create_dir_all(env.repo.join("src")).unwrap();
    fs::create_dir_all(env.repo.join("docs")).unwrap();
    fs::write(
        env.repo.join("src/engine.rs"),
        "pub fn safe_entry() -> i32 { 1 }\n",
    )
    .unwrap();
    fs::write(
        env.repo.join("docs/spec.md"),
        "# Engine Spec\nDefines `safe_entry` contract.\n",
    )
    .unwrap();
    env.git(&["add", "."]);
    env.git(&["commit", "-q", "-m", "init"]);

    let created = env.cli(&[
        "project",
        "create",
        "--name",
        "StopHookDemo",
        "--root",
        env.repo.to_str().unwrap(),
    ]);
    assert_eq!(created.status.code(), Some(0));

    let added = env.cli(&[
        "guardrail",
        "add",
        "StopHookDemo",
        "--title",
        "Safe Engine",
        "--why",
        "Protect engine entry",
        "--path",
        "src/engine.rs",
        "--symbol",
        "safe_entry",
        "--when",
        "Touching engine",
        "--anti",
        "Do not call unsafe_bypass()",
        "--forbidden-pattern",
        "unsafe_bypass(",
    ]);
    assert_eq!(added.status.code(), Some(0));

    // 1. All clear -> strictly 0 bytes output, exit 0
    let clean = env.cli(&["guardrail", "audit", "StopHookDemo", "--stop-hook"]);
    assert_eq!(clean.status.code(), Some(0));
    assert!(
        clean.stdout.is_empty(),
        "Stop hook must emit 0 bytes when all clear, got: {:?}",
        String::from_utf8_lossy(&clean.stdout)
    );

    // 2. Introduce L2 violation -> emits concise 1-line heads-up in EN and ZH, still exits 0
    fs::write(
        env.repo.join("src/caller.rs"),
        "pub fn bad() { unsafe_bypass(); }\n",
    )
    .unwrap();
    let en_out = env.cli(&[
        "guardrail",
        "audit",
        "StopHookDemo",
        "--stop-hook",
        "--locale",
        "en",
    ]);
    assert_eq!(en_out.status.code(), Some(0));
    let en_text = String::from_utf8_lossy(&en_out.stdout);
    assert!(
        en_text.contains("[AmberVein] Heads-up:") && en_text.contains("blocking"),
        "Expected English heads-up, got: {}",
        en_text
    );
    assert_eq!(en_text.lines().count(), 1);

    let zh_out = env.cli(&[
        "guardrail",
        "audit",
        "StopHookDemo",
        "--stop-hook",
        "--locale",
        "zh-CN",
    ]);
    assert_eq!(zh_out.status.code(), Some(0));
    let zh_text = String::from_utf8_lossy(&zh_out.stdout);
    assert!(
        zh_text.contains("[橙脉 AmberVein] 提醒：") && zh_text.contains("撞线"),
        "Expected Chinese heads-up, got: {}",
        zh_text
    );
    assert_eq!(zh_text.lines().count(), 1);

    // 3. Re-entrant Stop hook (`stop_hook_active: true`) -> strictly 0 bytes output to prevent loops
    let mut child = Command::new(env!("CARGO_BIN_EXE_ambervein-cli"))
        .arg("--store")
        .arg(&env.store)
        .args(["guardrail", "audit", "StopHookDemo", "--stop-hook"])
        .env("AMBERVEIN_STORE_PATH", &env.store)
        .env("AMBERVEIN_STATE_DIR", &env.state_dir)
        .env("AMBERVEIN_CACHE_DIR", &env.cache_dir)
        .env("AMBERVEIN_DISABLE_HOOK_DETACHED_REBUILD", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn stop-hook child");
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(br#"{"stop_hook_active": true}"#)
        .unwrap();
    let loop_out = child.wait_with_output().expect("wait stop-hook child");
    assert_eq!(loop_out.status.code(), Some(0));
    assert!(
        loop_out.stdout.is_empty(),
        "stop_hook_active=true must emit 0 bytes to prevent infinite loop, got: {:?}",
        String::from_utf8_lossy(&loop_out.stdout)
    );

    // 4. Clean violation, then add an unlocked AI draft + unmapped core module + doc drift -> stop-hook surfaces all
    fs::remove_file(env.repo.join("src/caller.rs")).unwrap();
    let (dc, draft_val) = env.cli_json(&[
        "guardrail",
        "add",
        "StopHookDemo",
        "--title",
        "Draft Rule",
        "--why",
        "Keep storage atomic",
        "--path",
        "src/engine.rs",
        "--when",
        "Editing engine",
        "--anti",
        "Do not bypass",
        "--ai",
    ]);
    assert_eq!(dc, 0);
    let draft_id = draft_val["id"].as_str().unwrap().to_string();

    let (lnk_c, _) = env.cli_json(&[
        "link",
        "add",
        "StopHookDemo",
        "docs/spec.md",
        "src/engine.rs",
        "--label",
        "engine_contract",
        "--sync-watch",
        "watch",
    ]);
    assert_eq!(lnk_c, 0);

    // Touch locked anchor file `src/engine.rs` (triggers L3 + doc_drift_advisories) and add unmapped core module
    fs::write(
        env.repo.join("src/engine.rs"),
        "pub fn safe_entry() -> i32 { 2 }\n",
    )
    .unwrap();
    fs::create_dir_all(env.repo.join("src/billing")).unwrap();
    fs::write(
        env.repo.join("src/billing/mod.rs"),
        "pub fn charge() -> bool { true }\n",
    )
    .unwrap();

    let draft_en = env.cli(&[
        "guardrail",
        "audit",
        "StopHookDemo",
        "--stop-hook",
        "--locale",
        "en",
    ]);
    assert_eq!(draft_en.status.code(), Some(0));
    let draft_en_text = String::from_utf8_lossy(&draft_en.stdout);
    assert!(
        draft_en_text.contains("unlocked protection draft")
            && draft_en_text.contains("potential doc drift")
            && draft_en_text.contains("unmapped core module"),
        "Expected unlocked draft + doc drift + unmapped core module reminder, got: {}",
        draft_en_text
    );
    assert_eq!(draft_en_text.lines().count(), 1);

    let draft_zh = env.cli(&[
        "guardrail",
        "audit",
        "StopHookDemo",
        "--stop-hook",
        "--locale",
        "zh-CN",
    ]);
    assert_eq!(draft_zh.status.code(), Some(0));
    let draft_zh_text = String::from_utf8_lossy(&draft_zh.stdout);
    assert!(
        draft_zh_text.contains("待锁定保护草案")
            && draft_zh_text.contains("关联文档可能过期")
            && draft_zh_text.contains("尚未入功能链路"),
        "Expected Chinese unlocked draft + doc drift + unmapped module reminder, got: {}",
        draft_zh_text
    );
    assert_eq!(draft_zh_text.lines().count(), 1);

    // 5. Lock the draft and restore clean working tree -> stop-hook returns strictly to 0 bytes
    let lock_res = env.cli(&["guardrail", "lock", "StopHookDemo", &draft_id]);
    assert_eq!(lock_res.status.code(), Some(0));
    fs::write(
        env.repo.join("src/engine.rs"),
        "pub fn safe_entry() -> i32 { 1 }\n",
    )
    .unwrap();
    fs::remove_dir_all(env.repo.join("src/billing")).unwrap();

    let clean_final = env.cli(&["guardrail", "audit", "StopHookDemo", "--stop-hook"]);
    assert_eq!(clean_final.status.code(), Some(0));
    assert!(
        clean_final.stdout.is_empty(),
        "Stop hook must return to 0 bytes after resolving all issues, got: {:?}",
        String::from_utf8_lossy(&clean_final.stdout)
    );
}

#[test]
fn cli_contract_cold_start_empty_lists_always_serialize_items_and_flag_needs_cold_start() {
    let env = TestEnv::new("cold_start_dto");
    fs::create_dir_all(env.repo.join("src")).unwrap();
    fs::write(env.repo.join("src/app.rs"), "pub fn start() {}\n").unwrap();
    let repo_str = env.repo.to_string_lossy().to_string();

    let (cc, _) = env.cli_json(&[
        "project",
        "create",
        "--name",
        "EmptyRepo",
        "--root",
        &repo_str,
    ]);
    assert_eq!(cc, 0);

    // 1. project list flags needs_cold_start=true on 0-guardrail & 0-vein project
    let (lc, listed) = env.cli_json(&["project", "list"]);
    assert_eq!(lc, 0);
    assert_eq!(listed[0]["needs_cold_start"], true);

    // 2. Empty GuardrailsEvaluation & CausalVeinsEvaluation MUST serialize explicit "items": []
    let (gc, gr_eval) = env.cli_json(&["guardrail", "list", "EmptyRepo"]);
    assert_eq!(gc, 0);
    assert!(
        gr_eval.get("items").and_then(|v| v.as_array()).is_some(),
        "GuardrailsEvaluation must always include items array, got: {}",
        gr_eval
    );
    assert_eq!(gr_eval["items"].as_array().unwrap().len(), 0);

    let (vc, vein_eval) = env.cli_json(&["vein", "list", "EmptyRepo"]);
    assert_eq!(vc, 0);
    assert!(
        vein_eval.get("items").and_then(|v| v.as_array()).is_some(),
        "CausalVeinsEvaluation must always include items array, got: {}",
        vein_eval
    );
    assert_eq!(vein_eval["items"].as_array().unwrap().len(), 0);

    // 3. Once a guardrail is added, needs_cold_start is omitted from project list (0 bytes on mature repos)
    let (ac, _) = env.cli_json(&[
        "guardrail",
        "add",
        "EmptyRepo",
        "--title",
        "App Entry",
        "--why",
        "Protect entrypoint",
        "--path",
        "src/app.rs",
        "--when",
        "Editing app",
        "--anti",
        "Do not remove start",
    ]);
    assert_eq!(ac, 0);

    let (lc2, listed2) = env.cli_json(&["project", "list"]);
    assert_eq!(lc2, 0);
    assert!(
        listed2[0].get("needs_cold_start").is_none(),
        "needs_cold_start should be omitted once organized, got: {}",
        listed2[0]
    );

    // 4. Adding a vein alone (with 0 guardrails) also clears needs_cold_start
    let (cc2, _) = env.cli_json(&[
        "project",
        "create",
        "--name",
        "EmptyVeinOnly",
        "--root",
        &repo_str,
    ]);
    assert_eq!(cc2, 0);
    let (_, before_vein) = env.cli_json(&["project", "list"]);
    let vein_proj_before = before_vein
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "EmptyVeinOnly")
        .unwrap();
    assert_eq!(vein_proj_before["needs_cold_start"], true);

    let (va, _) = env.cli_json(&[
        "vein",
        "add",
        "EmptyVeinOnly",
        "--title",
        "App Boot",
        "--layout",
        "logic",
        "--spine-json",
        r#"[{"path":"src/app.rs","symbol":"start"}]"#,
    ]);
    assert_eq!(va, 0);

    let (_, after_vein) = env.cli_json(&["project", "list"]);
    let vein_proj_after = after_vein
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "EmptyVeinOnly")
        .unwrap();
    assert!(
        vein_proj_after.get("needs_cold_start").is_none(),
        "needs_cold_start should be omitted once a vein exists, got: {}",
        vein_proj_after
    );
}

#[test]
fn cli_stop_hook_never_hangs_on_unclosed_piped_stdin() {
    use std::io::Write;
    use std::time::{Duration, Instant};

    let env = TestEnv::new("stop_hook_pipe");
    let repo_dir = env.repo.clone();
    fs::create_dir_all(repo_dir.join("src")).unwrap();
    fs::write(repo_dir.join("src/core.rs"), "pub fn core_run() {}\n").unwrap();
    let repo_str = repo_dir.to_string_lossy().to_string();

    let (cc, _) = env.cli_json(&[
        "project",
        "create",
        "--name",
        "StopPipeRepo",
        "--root",
        &repo_str,
    ]);
    assert_eq!(cc, 0);

    // Add an AI-discovered (unconfirmed) guardrail so --stop-hook emits a reminder when active
    let (ac, _) = env.cli_json(&[
        "guardrail",
        "add",
        "StopPipeRepo",
        "--title",
        "Core Entry",
        "--why",
        "Protect core entry",
        "--path",
        "src/core.rs",
        "--when",
        "Editing core",
        "--anti",
        "Do not remove core_run",
        "--ai",
    ]);
    assert_eq!(ac, 0);

    // Case 1: Unclosed empty piped stdin — must NOT hang and must still emit reminder
    let start = Instant::now();
    let mut child = Command::new(env!("CARGO_BIN_EXE_ambervein-cli"))
        .arg("--store")
        .arg(&env.store)
        .args([
            "guardrail",
            "audit",
            "StopPipeRepo",
            "--stop-hook",
            "--locale",
            "en",
        ])
        .env("AMBERVEIN_STORE_PATH", &env.store)
        .env("AMBERVEIN_STATE_DIR", &env.state_dir)
        .env("AMBERVEIN_CACHE_DIR", &env.cache_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn stop-hook child");
    // Keep stdin open intentionally while waiting for the child to finish
    let _held_stdin = child.stdin.take();
    let deadline = Instant::now() + Duration::from_secs(3);
    let status = loop {
        if let Some(st) = child.try_wait().expect("try_wait") {
            break st;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            panic!("--stop-hook hung on unclosed empty piped stdin!");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    drop(_held_stdin);
    let out = child.wait_with_output().expect("collect output");
    assert!(status.success(), "exit status: {:?}", status);
    assert!(
        start.elapsed() < Duration::from_secs(3),
        "elapsed: {:?}",
        start.elapsed()
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("unlocked protection draft"),
        "expected unlocked protection draft reminder, got: {:?}",
        stdout
    );

    // Case 2: Unclosed piped stdin carrying {"stop_hook_active": true} — must return immediately with 0 bytes
    let mut child2 = Command::new(env!("CARGO_BIN_EXE_ambervein-cli"))
        .arg("--store")
        .arg(&env.store)
        .args([
            "guardrail",
            "audit",
            "StopPipeRepo",
            "--stop-hook",
            "--locale",
            "en",
        ])
        .env("AMBERVEIN_STORE_PATH", &env.store)
        .env("AMBERVEIN_STATE_DIR", &env.state_dir)
        .env("AMBERVEIN_CACHE_DIR", &env.cache_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn stop-hook child 2");
    let mut held_stdin2 = child2.stdin.take().unwrap();
    held_stdin2
        .write_all(b"{\"stop_hook_active\":true}\n")
        .unwrap();
    held_stdin2.flush().unwrap();
    let deadline2 = Instant::now() + Duration::from_secs(3);
    let status2 = loop {
        if let Some(st) = child2.try_wait().expect("try_wait 2") {
            break st;
        }
        if Instant::now() >= deadline2 {
            let _ = child2.kill();
            panic!("--stop-hook hung on unclosed JSON piped stdin!");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    drop(held_stdin2);
    let out2 = child2.wait_with_output().expect("collect output 2");
    assert!(status2.success(), "exit status 2: {:?}", status2);
    assert!(
        out2.stdout.is_empty(),
        "stop_hook_active:true must emit 0 bytes, got: {:?}",
        String::from_utf8_lossy(&out2.stdout)
    );
}
