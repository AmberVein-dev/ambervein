use super::doc_drift::is_doc_like_node;
use super::hooks::format_hook_cli_prefix;
use super::*;
use crate::git_ops::{GitAuditFileChange, GitFileKind};
use crate::models::{
    CausalVeinNode, DocDriftTriggerKind, Project, ReviewLifecycle, TodoStatus,
};
use std::path::Path;
use crate::models::{
    ArchGuardrail, GuardrailOrigin, IdeSyncConfig, NodeLink, ReviewDecision, ReviewRecord,
    TodoItem, TodoPriority, VirtualNode,
};
use std::collections::HashMap;
use std::fs;
use uuid::Uuid;

pub(super) fn mk_test_project(root: &Path) -> Project {
    Project {
        id: "hygiene_demo".to_string(),
        name: "HygieneDemo".to_string(),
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

#[test]
fn audits_orphans_broken_links_stale_guardrails_and_purges_respecting_locks() {
    let tmp = std::env::temp_dir().join(format!("ambervein_hygiene_{}", Uuid::new_v4()));
    fs::create_dir_all(tmp.join("src")).unwrap();
    fs::write(tmp.join("src/live.rs"), "pub fn alive() {}\n").unwrap();

    let mut p = mk_test_project(&tmp);
    // Live entries (must survive)
    p.node_notes
        .insert("src/live.rs".to_string(), "正常备注".to_string());
    p.virtual_nodes.push(VirtualNode {
        id: "virtual_plan".to_string(),
        parent_path: String::new(),
        name: "virtual_plan".to_string(),
        display_name: Some("规划虚拟节点".to_string()),
        is_dir: false,
        role: None,
        created_at: "2026-01-01T00:00:00Z".to_string(),
    });
    p.node_notes
        .insert("virtual_plan".to_string(), "虚拟节点备注应保留".to_string());

    // Dead unlocked entries (must be detected AND purged)
    p.node_notes
        .insert("crates/app-core/old.rs".to_string(), "旧改名残留".to_string());
    p.node_aliases
        .insert("crates/app-server".to_string(), "旧服务端别名".to_string());
    p.node_stage_links
        .insert("crates/app-cli".to_string(), "stage-1".to_string());
    p.node_orders.insert(
        String::new(),
        vec!["src/live.rs".to_string(), "crates/ghost.rs".to_string()],
    );

    // Broken logic link
    p.node_links.push(NodeLink {
        id: "lnk-broken".to_string(),
        from_path: "src/live.rs".to_string(),
        to_path: "src/removed.rs".to_string(),
        label: "断链".to_string(),
        note: None,
        color: None,
        from_port: None,
        to_port: None,
        kind: None,
        flow_state: None,
        sync_watch: None,
        created_at: "2026-01-01T00:00:00Z".to_string(),
    });

    // Stale guardrail
    p.arch_guardrails.push(ArchGuardrail {
        id: "gr-stale".to_string(),
        title: "过期规则".to_string(),
        why_it_matters: "test".to_string(),
        path: "src/deleted_engine.rs".to_string(),
        symbols: vec!["run".to_string()],
        scope: None,
        when_to_use: "test".to_string(),
        anti_pattern: "test".to_string(),
        forbidden_patterns: vec![],
        origin: GuardrailOrigin::HumanLocked,
        supersedes: vec![],
        created_at: "2026-01-01T00:00:00Z".to_string(),
        updated_at: "2026-01-01T00:00:00Z".to_string(),
    });

    // Active todo with stale path + Done todo with stale path (done should NOT nag)
    p.todos.push(TodoItem {
        id: "todo-active".to_string(),
        title: "进行中任务".to_string(),
        node_path: Some("src/gone.rs".to_string()),
        stage_id: None,
        status: TodoStatus::InProgress,
        priority: TodoPriority::Medium,
        assignee: "AI".to_string(),
        start_date: None,
        due_date: None,
        tags: vec![],
        context: None,
        review_id: None,
        commit_hash: None,
        dispatch_mode: None,
        claimed_by: None,
        claimed_at: None,
        worktree_branch: None,
        related_docs: vec![],
        verification_matrix: vec![],
        review_pins: vec![],
        evidences: vec![],
        created_at: "2026-01-01T00:00:00Z".to_string(),
        updated_at: "2026-01-01T00:00:00Z".to_string(),
    });
    p.todos.push(TodoItem {
        id: "todo-done".to_string(),
        title: "已完成历史任务".to_string(),
        node_path: Some("src/ancient.rs".to_string()),
        stage_id: None,
        status: TodoStatus::Done,
        priority: TodoPriority::Low,
        assignee: "AI".to_string(),
        start_date: None,
        due_date: None,
        tags: vec![],
        context: None,
        review_id: Some("rev-orphan-plan".to_string()),
        commit_hash: None,
        dispatch_mode: None,
        claimed_by: None,
        claimed_at: None,
        worktree_branch: None,
        related_docs: vec![],
        verification_matrix: vec![],
        review_pins: vec![],
        evidences: vec![],
        created_at: "2026-01-01T00:00:00Z".to_string(),
        updated_at: "2026-01-01T00:00:00Z".to_string(),
    });

    // Unpromoted plan bound to an already-done todo
    p.reviews.push(ReviewRecord {
        id: "rev-orphan-plan".to_string(),
        stage_id: None,
        node_path: Some("src/live.rs".to_string()),
        title: "忘晋升的活方案".to_string(),
        category: None,
        tags: vec![],
        participants: vec![],
        conclusion: "plan".to_string(),
        decision: ReviewDecision::Approved,
        lifecycle: ReviewLifecycle::Plan,
        commit_hash: None,
        created_at: "2026-01-01T00:00:00Z".to_string(),
        updated_at: None,
    });

    let report = audit_project_hygiene(&p);
    assert!(report.root_exists);
    assert_eq!(report.summary.orphan_metadata_count, 4);
    assert_eq!(report.summary.auto_cleanable_count, 4);
    assert_eq!(report.summary.broken_link_count, 1);
    assert_eq!(report.summary.stale_guardrail_count, 1);
    assert_eq!(report.summary.stale_todo_count, 1);
    assert_eq!(report.summary.orphan_plan_count, 1);

    let purged = purge_orphan_metadata(&mut p).unwrap();
    assert_eq!(purged.purged_count, 4);
    assert!(p.node_notes.contains_key("src/live.rs"));
    assert!(p.node_notes.contains_key("virtual_plan"));
    assert!(!p.node_notes.contains_key("crates/app-core/old.rs"));
    assert!(!p.node_aliases.contains_key("crates/app-server"));
    assert!(!p.node_stage_links.contains_key("crates/app-cli"));
    assert_eq!(p.node_orders.get("").unwrap(), &vec!["src/live.rs".to_string()]);
    assert_eq!(purged.remaining_issues, 4); // broken link + stale gr + stale todo + orphan plan

    let hook = render_pre_commit_hook_template("AmberVein", "ambervein-cli");
    assert!(hook.contains("guardrail audit"));
    assert!(hook.contains("project doctor"));
    assert!(hook.contains("AMBERVEIN_STRICT_HYGIENE"));

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn doc_drift_radar_detects_structural_changes_filters_noise_and_respects_sync_watch() {
    let tmp = std::env::temp_dir().join(format!("ambervein_docdrift_{}", Uuid::new_v4()));
    fs::create_dir_all(tmp.join("docs")).unwrap();
    fs::create_dir_all(tmp.join("crates/core/src")).unwrap();
    fs::create_dir_all(tmp.join("web/src")).unwrap();

    fs::write(tmp.join("docs/design.md"), "# Core Design\n").unwrap();
    fs::write(tmp.join("docs/ui_spec.md"), "# UI Spec\n").unwrap();
    fs::write(tmp.join("docs/muted_spec.md"), "# Muted\n").unwrap();
    fs::write(tmp.join("spec.json"), "{}\n").unwrap();
    fs::write(tmp.join("crates/core/src/engine.rs"), "pub fn run() {}\n").unwrap();
    fs::write(tmp.join("web/src/app.tsx"), "export const App = () => null;\n").unwrap();

    let mut p = mk_test_project(&tmp);
    p.node_aliases
        .insert("docs/design.md".to_string(), "核心设计文档".to_string());
    p.arch_guardrails.push(ArchGuardrail {
        id: "gr-eng".to_string(),
        title: "核心引擎契约".to_string(),
        why_it_matters: "test".to_string(),
        path: "crates/core/src/engine.rs".to_string(),
        symbols: vec!["run".to_string()],
        scope: None,
        when_to_use: "test".to_string(),
        anti_pattern: "test".to_string(),
        forbidden_patterns: vec![],
        origin: GuardrailOrigin::HumanLocked,
        supersedes: vec![],
        created_at: "2026-01-01T00:00:00Z".to_string(),
        updated_at: "2026-01-01T00:00:00Z".to_string(),
    });

    // 1) Auto-watch forward: doc -> code dir
    p.node_links.push(NodeLink {
        id: "lnk-design".to_string(),
        from_path: "docs/design.md".to_string(),
        to_path: "crates/core".to_string(),
        label: "指导实现".to_string(),
        note: None,
        color: None,
        from_port: None,
        to_port: None,
        kind: None,
        flow_state: None,
        sync_watch: None,
        created_at: "2026-01-01T00:00:00Z".to_string(),
    });
    // 2) Auto-watch reverse: code -> doc (e.g. "依据")
    p.node_links.push(NodeLink {
        id: "lnk-ui".to_string(),
        from_path: "web/src".to_string(),
        to_path: "docs/ui_spec.md".to_string(),
        label: "依据".to_string(),
        note: None,
        color: None,
        from_port: None,
        to_port: None,
        kind: None,
        flow_state: None,
        sync_watch: None,
        created_at: "2026-01-01T00:00:00Z".to_string(),
    });
    // 3) Explicitly muted doc -> code link (`sync_watch: Some(false)`)
    p.node_links.push(NodeLink {
        id: "lnk-muted".to_string(),
        from_path: "docs/muted_spec.md".to_string(),
        to_path: "crates/core".to_string(),
        label: "参考".to_string(),
        note: None,
        color: None,
        from_port: None,
        to_port: None,
        kind: None,
        flow_state: None,
        sync_watch: Some(false),
        created_at: "2026-01-01T00:00:00Z".to_string(),
    });
    // 4) Explicitly forced non-doc link (`sync_watch: Some(true)`)
    p.node_links.push(NodeLink {
        id: "lnk-force".to_string(),
        from_path: "spec.json".to_string(),
        to_path: "crates/core".to_string(),
        label: "强监控契约".to_string(),
        note: None,
        color: None,
        from_port: None,
        to_port: None,
        kind: None,
        flow_state: None,
        sync_watch: Some(true),
        created_at: "2026-01-01T00:00:00Z".to_string(),
    });
    // 5) Code-to-code link without sync_watch (must never fire)
    p.node_links.push(NodeLink {
        id: "lnk-code2code".to_string(),
        from_path: "crates/core".to_string(),
        to_path: "web/src".to_string(),
        label: "驱动".to_string(),
        note: None,
        color: None,
        from_port: None,
        to_port: None,
        kind: None,
        flow_state: None,
        sync_watch: None,
        created_at: "2026-01-01T00:00:00Z".to_string(),
    });

    // Case A: Minor bug fix (< 40 lines, no add/delete, no locked guardrail) -> ZERO advisories
    let minor_changes = vec![GitAuditFileChange {
        path: "web/src/app.tsx".to_string(),
        old_path: None,
        kind: GitFileKind::Modified,
        added_lines: vec![(1, "fix".to_string()); 5],
        deleted_line_count: 3,
    }];
    assert!(detect_doc_drift(&p, &minor_changes).is_empty());

    // Case B: Structural changes (new file + guardrail touch + >=40 lines on web/src)
    let structural_changes = vec![
        GitAuditFileChange {
            path: "crates/core/src/engine.rs".to_string(),
            old_path: None,
            kind: GitFileKind::Modified,
            added_lines: vec![(2, "changed".to_string()); 4],
            deleted_line_count: 1,
        },
        GitAuditFileChange {
            path: "crates/core/src/new_mod.rs".to_string(),
            old_path: None,
            kind: GitFileKind::Added,
            added_lines: vec![(1, "pub fn x() {}".to_string()); 10],
            deleted_line_count: 0,
        },
        GitAuditFileChange {
            path: "web/src/app.tsx".to_string(),
            old_path: None,
            kind: GitFileKind::Modified,
            added_lines: vec![(1, "line".to_string()); 25],
            deleted_line_count: 20, // 25 + 20 = 45 >= 40
        },
    ];
    let advisories = detect_doc_drift(&p, &structural_changes);
    assert_eq!(advisories.len(), 3, "lnk-design, lnk-ui, lnk-force (muted & code2code skipped)");

    let adv_design = advisories.iter().find(|a| a.link_id == "lnk-design").unwrap();
    assert_eq!(adv_design.doc_path, "docs/design.md");
    assert_eq!(adv_design.doc_alias.as_deref(), Some("核心设计文档"));
    assert!(adv_design.triggers.contains(&DocDriftTriggerKind::StructuralFileChange));
    assert!(adv_design.triggers.contains(&DocDriftTriggerKind::GuardrailAnchorTouched));
    assert!(!adv_design.explicit_watch);
    assert!(adv_design.message.contains("never silently rewrite specs/docs"));

    let adv_ui = advisories.iter().find(|a| a.link_id == "lnk-ui").unwrap();
    assert_eq!(adv_ui.doc_path, "docs/ui_spec.md");
    assert_eq!(adv_ui.code_anchor, "web/src");
    assert_eq!(adv_ui.triggers, vec![DocDriftTriggerKind::DiffThresholdExceeded]);
    assert_eq!(adv_ui.total_changed_lines, 45);

    let adv_force = advisories.iter().find(|a| a.link_id == "lnk-force").unwrap();
    assert_eq!(adv_force.doc_path, "spec.json");
    assert!(adv_force.explicit_watch);

    // Case C: Updating `docs/design.md` in the same changeset suppresses `lnk-design` only
    let mut synced_changes = structural_changes;
    synced_changes.push(GitAuditFileChange {
        path: "docs/design.md".to_string(),
        old_path: None,
        kind: GitFileKind::Modified,
        added_lines: vec![(2, "## Updated".to_string())],
        deleted_line_count: 0,
    });
    let after_sync = detect_doc_drift(&p, &synced_changes);
    assert!(!after_sync.iter().any(|a| a.link_id == "lnk-design"));
    assert!(after_sync.iter().any(|a| a.link_id == "lnk-ui"));
    assert!(after_sync.iter().any(|a| a.link_id == "lnk-force"));

    // Verify `NodeLink.sync_watch` round-trips cleanly through `.ambervein/canvas.json`
    crate::git_store::save_project_to_git_store(&p).unwrap();
    let reloaded = crate::git_store::load_project_from_git_store(&tmp).unwrap();
    let r_design = reloaded.node_links.iter().find(|l| l.id == "lnk-design").unwrap();
    let r_muted = reloaded.node_links.iter().find(|l| l.id == "lnk-muted").unwrap();
    let r_force = reloaded.node_links.iter().find(|l| l.id == "lnk-force").unwrap();
    assert_eq!(r_design.sync_watch, None);
    assert_eq!(r_muted.sync_watch, Some(false));
    assert_eq!(r_force.sync_watch, Some(true));

    // Verify `.csv` design/balance tables are auto-detected as doc-like nodes
    assert!(is_doc_like_node(&p, "tables/weapons.csv"));
    assert!(!is_doc_like_node(&p, "crates/core/src/engine.rs"));

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn renders_valid_and_shell_safe_guardrail_hook_templates() {
    let tmp = std::env::temp_dir().join(format!("ambervein_hooks_{}", Uuid::new_v4()));
    let mut p = mk_test_project(&tmp);
    p.name = "My \"Quoted\" $PROJ `cmd` \\ Name\nLine2".to_string();

    let tpls = render_guardrail_hook_templates(&p);
    assert_eq!(tpls.project_name, p.name);
    assert_eq!(tpls.pre_commit_path_hint, ".git/hooks/pre-commit");
    assert_eq!(tpls.claude_settings_path_hint, ".claude/settings.local.json");
    assert!(tpls.pre_commit_script.contains("guardrail audit"));

    // Verify pre_commit_script safely escapes quotes, $, backticks, backslashes, and newlines
    let project_line = tpls
        .pre_commit_script
        .lines()
        .find(|l| l.starts_with("AMBERVEIN_PROJECT="))
        .expect("pre_commit_script must contain AMBERVEIN_PROJECT assignment");
    assert_eq!(
        project_line,
        "AMBERVEIN_PROJECT=\"My \\\"Quoted\\\" \\$PROJ \\`cmd\\` \\\\ Name Line2\""
    );
    let bin_hook = render_pre_commit_hook_template_with_store(
        "Demo",
        "/tmp/amber}bin$x`q\"w\nline2",
        Some("/tmp/s}tore$y`z\"k\nline2.json"),
    );
    // Must use POSIX conditional assignment (never `${VAR:-...}` with `\}` which breaks bash/dash)
    assert!(bin_hook.contains("if [ -z \"${AMBERVEIN_BIN:-}\" ]; then\n  AMBERVEIN_BIN=\"/tmp/amber}bin\\$x\\`q\\\"w line2\"\nfi"));
    assert!(bin_hook.contains("if [ -z \"${AMBERVEIN_STORE_PATH:-}\" ]; then\n  AMBERVEIN_STORE_PATH=\"/tmp/s}tore\\$y\\`z\\\"k line2.json\"\nfi"));
    assert!(!bin_hook.contains("\\}"));

    let parsed: serde_json::Value = serde_json::from_str(&tpls.claude_post_tool_use_json)
        .expect("claude_post_tool_use_json must be valid JSON");
    let entry = &parsed["hooks"]["PostToolUse"][0];
    assert_eq!(entry["matcher"].as_str(), Some("Edit|Write|MultiEdit"));
    let cmd = entry["hooks"][0]["command"]
        .as_str()
        .expect("hook command must be a string");
    assert!(cmd.starts_with("ambervein-cli guardrail audit \""));
    assert!(cmd.ends_with("\" --fail-on high"));
    assert!(cmd.contains("\\\"Quoted\\\""));
    assert!(cmd.contains("\\$PROJ"));
    assert!(cmd.contains("\\`cmd\\`"));
    assert!(cmd.contains("\\\\ Name Line2"));
    assert!(!cmd.contains('\n'));
}

#[test]
fn renders_valid_and_shell_safe_claude_pre_tool_use_hook_template() {
    let tmp = std::env::temp_dir().join(format!("ambervein_prehook_{}", Uuid::new_v4()));
    let mut p = mk_test_project(&tmp);
    p.name = "My \"Quoted\" $PROJ `cmd` \\ Name\nLine2".to_string();

    let tpls = render_guardrail_hook_templates(&p);
    let parsed: serde_json::Value = serde_json::from_str(&tpls.claude_pre_tool_use_json)
        .expect("claude_pre_tool_use_json must be valid JSON");
    let entry = &parsed["hooks"]["PreToolUse"][0];
    assert_eq!(
        entry["matcher"].as_str(),
        Some("Read|Edit|Write|MultiEdit")
    );
    assert_eq!(entry["hooks"][0]["type"].as_str(), Some("command"));
    let cmd = entry["hooks"][0]["command"]
        .as_str()
        .expect("PreToolUse hook command must be a string");

    assert!(cmd.starts_with("ambervein-cli vein match \""));
    assert!(cmd.contains("--hook-stdin"));
    assert!(cmd.contains("--max-chars 2400"));
    assert!(!cmd.contains("jq"));
    assert!(cmd.contains("\\\"Quoted\\\""));
    assert!(cmd.contains("\\$PROJ"));
    assert!(cmd.contains("\\`cmd\\`"));
    assert!(cmd.contains("\\\\ Name Line2"));
    assert!(!cmd.contains('\n'));

    // Verify runtime-injected hook templates embed normalized CLI + store paths when cli_exists=true
    let rt = render_guardrail_hook_templates_with_runtime(
        &p,
        r"C:\Program Files\AmberVein\ambervein-cli.exe",
        true,
        Some(r"C:\AmberData\ambervein_store.json"),
    );
    assert_eq!(rt.cli_binary_exists, Some(true));
    assert!(rt.pre_commit_script.contains(
        "if [ -z \"${AMBERVEIN_BIN:-}\" ]; then\n  AMBERVEIN_BIN=\"C:/Program Files/AmberVein/ambervein-cli.exe\"\nfi"
    ));
    assert!(rt.pre_commit_script.contains(
        "if [ -z \"${AMBERVEIN_STORE_PATH:-}\" ]; then\n  AMBERVEIN_STORE_PATH=\"C:/AmberData/ambervein_store.json\"\nfi"
    ));
    assert!(rt.pre_commit_script.contains("export AMBERVEIN_STORE_PATH"));
    let rt_pre: serde_json::Value = serde_json::from_str(&rt.claude_pre_tool_use_json).unwrap();
    let rt_pre_cmd = rt_pre["hooks"]["PreToolUse"][0]["hooks"][0]["command"]
        .as_str()
        .unwrap();
    assert!(rt_pre_cmd.starts_with(
        "\"C:/Program Files/AmberVein/ambervein-cli.exe\" --store \"C:/AmberData/ambervein_store.json\" vein match \""
    ));
    assert!(rt_pre_cmd.ends_with("\" --hook-stdin --max-chars 2400"));
    let rt_post: serde_json::Value =
        serde_json::from_str(&rt.claude_post_tool_use_json).unwrap();
    let rt_post_cmd = rt_post["hooks"]["PostToolUse"][0]["hooks"][0]["command"]
        .as_str()
        .unwrap();
    assert!(rt_post_cmd.starts_with(
        "\"C:/Program Files/AmberVein/ambervein-cli.exe\" --store \"C:/AmberData/ambervein_store.json\" guardrail audit \""
    ));
    assert!(rt_post_cmd.ends_with("\" --fail-on high"));

    // Verify cli_exists=false and bare "ambervein-cli.exe" fall back cleanly to bare "ambervein-cli"
    let missing = render_guardrail_hook_templates_with_runtime(
        &p,
        "ambervein-cli.exe",
        false,
        Some(r"C:\AmberData\ambervein_store.json"),
    );
    assert_eq!(missing.cli_binary_exists, Some(false));
    assert!(missing.pre_commit_script.contains("AMBERVEIN_BIN=\"ambervein-cli\""));
    let missing_pre: serde_json::Value =
        serde_json::from_str(&missing.claude_pre_tool_use_json).unwrap();
    let missing_pre_cmd = missing_pre["hooks"]["PreToolUse"][0]["hooks"][0]["command"]
        .as_str()
        .unwrap();
    assert!(missing_pre_cmd.starts_with(
        "ambervein-cli --store \"C:/AmberData/ambervein_store.json\" vein match \""
    ));
    assert_eq!(
        format_hook_cli_prefix("ambervein-cli.exe", true, None),
        "ambervein-cli"
    );
    assert_eq!(format_hook_cli_prefix("", true, None), "ambervein-cli");

    // Verify universal bilingual agent_hook_prompt embeds both commands & localized labels
    assert!(rt.agent_hook_prompt.contains("--hook-stdin --max-chars 2400"));
    assert!(rt.agent_hook_prompt.contains("guardrail audit"));
    assert!(rt.agent_hook_prompt.contains("Data file path"));
    let rt_zh = render_guardrail_hook_templates_with_runtime_and_locale(
        &p,
        r"C:\Program Files\AmberVein\ambervein-cli.exe",
        true,
        Some(r"C:\AmberData\ambervein_store.json"),
        Some("zh-CN"),
    );
    assert!(rt_zh.agent_hook_prompt.contains("数据文件路径"));
    assert!(rt_zh.agent_hook_prompt.contains("--hook-stdin --max-chars 2400"));
    assert!(rt_zh.agent_hook_prompt.contains("guardrail audit"));
}

pub(super) fn mk_test_vein_node(path: &str, branches: Vec<CausalVeinNode>) -> CausalVeinNode {
    CausalVeinNode {
        id: None,
        path: path.to_string(),
        symbol: None,
        label: None,
        relation: None,
        relation_alias: None,
        note: None,
        note_alias: None,
        side: None,
        branches,
    }
}

pub(super) fn mk_test_link(
    id: &str,
    from: &str,
    to: &str,
    label: &str,
    note: Option<&str>,
    sync_watch: Option<bool>,
) -> NodeLink {
    NodeLink {
        id: id.to_string(),
        from_path: from.to_string(),
        to_path: to.to_string(),
        label: label.to_string(),
        note: note.map(String::from),
        color: None,
        from_port: None,
        to_port: None,
        kind: None,
        flow_state: None,
        sync_watch,
        created_at: "2026-01-01T00:00:00Z".to_string(),
    }
}

pub(super) fn mk_test_todo(
    id: &str,
    title: &str,
    status: TodoStatus,
    node_path: Option<&str>,
    stage_id: Option<&str>,
    related_docs: Vec<&str>,
) -> TodoItem {
    TodoItem {
        id: id.to_string(),
        title: title.to_string(),
        node_path: node_path.map(String::from),
        stage_id: stage_id.map(String::from),
        status,
        priority: TodoPriority::Medium,
        assignee: "AI".to_string(),
        start_date: None,
        due_date: None,
        tags: vec![],
        context: None,
        review_id: None,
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
