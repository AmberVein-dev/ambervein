use super::*;
use crate::models::{
    IdeGitMode, IdeSyncConfig, IdeSyncFileAction, IdeSyncTarget, Project,
};
use std::fs;
use std::path::Path;
use crate::models::{ArchGuardrail, GuardrailOrigin};
use std::collections::HashMap;
use uuid::Uuid;

pub(super) fn mk_project(root: &Path, guardrails: Vec<ArchGuardrail>) -> Project {
    Project {
        id: "demo".to_string(),
        name: "DemoProj".to_string(),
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
        arch_guardrails: guardrails,
        causal_veins: vec![],
        guardrail_changelog: vec![],
        ide_sync: IdeSyncConfig::default(),
        alias_language: None,
        git_sync_enabled: false,
    }
}

pub(super) fn mk_gr(
    id: &str,
    path: &str,
    symbols: Vec<&str>,
    scope: Option<&str>,
    origin: GuardrailOrigin,
) -> ArchGuardrail {
    ArchGuardrail {
        id: id.to_string(),
        title: format!("规则 {}", id),
        why_it_matters: "防止绕过核心引擎".to_string(),
        path: path.to_string(),
        symbols: symbols.into_iter().map(String::from).collect(),
        scope: scope.map(String::from),
        when_to_use: "开发改动".to_string(),
        anti_pattern: "禁直接绕过核心封装".to_string(),
        forbidden_patterns: vec![],
        origin,
        supersedes: vec![],
        created_at: "2026-01-01T00:00:00Z".to_string(),
        updated_at: "2026-01-01T00:00:00Z".to_string(),
    }
}

#[test]
fn compiles_cursor_mdc_and_markdown_idempotently_with_freshness_gate_and_clean_uninstall() {
    let tmp = std::env::temp_dir().join(format!("ambervein_ide_sync_{}", Uuid::new_v4()));
    fs::create_dir_all(tmp.join("crates/core")).unwrap();
    fs::create_dir_all(tmp.join("web/src")).unwrap();
    fs::create_dir_all(tmp.join(".git/info")).unwrap();
    fs::write(tmp.join("crates/core/store.rs"), "pub struct ProjectStore;\n").unwrap();
    fs::write(tmp.join("web/src/api.ts"), "export const api = {};\n").unwrap();
    fs::write(
        tmp.join("CLAUDE.md"),
        "# Team Hand-Written Rules\n\nAlways write tests.\n",
    )
    .unwrap();

    let g_global = mk_gr(
        "gr-1",
        "crates/core/store.rs",
        vec!["ProjectStore"],
        None,
        GuardrailOrigin::HumanLocked,
    );
    let g_scoped = mk_gr(
        "gr-2",
        "web/src/api.ts",
        vec!["api"],
        Some("web"),
        GuardrailOrigin::HumanLocked,
    );
    let g_pending = mk_gr(
        "gr-3",
        "web/src/api.ts",
        vec!["api"],
        Some("web"),
        GuardrailOrigin::AiDiscovered,
    );
    let g_stale_locked = mk_gr(
        "gr-4",
        "crates/core/deleted.rs",
        vec!["missingFn"],
        None,
        GuardrailOrigin::HumanLocked,
    );

    let proj = mk_project(&tmp, vec![g_global, g_scoped, g_pending, g_stale_locked]);
    let cfg = IdeSyncConfig {
        enabled: true,
        targets: vec![
            IdeSyncTarget::Cursor,
            IdeSyncTarget::ClaudeMd,
            IdeSyncTarget::AgentsRules,
        ],
        include_pending: false,
        include_logic_map: true,
        git_mode: IdeGitMode::LocalExclude,
        last_synced_at: None,
        last_fingerprint: None,
    };

    // 1. Preview does NOT write to disk and accurately gates pending & stale locked rules
    let preview = preview_ide_sync(&proj, Some(&cfg)).unwrap();
    assert_eq!(preview.compiled_guardrail_count, 2);
    assert_eq!(preview.skipped_pending_count, 1);
    assert_eq!(preview.skipped_stale_locked.len(), 1);
    assert_eq!(preview.skipped_stale_locked[0].id, "gr-4");
    assert!(preview.has_changes);
    assert!(!tmp.join(".cursor/rules/ambervein-guardrails-global.mdc").exists());

    // 2. Apply writes Cursor global + web .mdc, updates CLAUDE.md preserving prose, writes .agents/rules, updates .git/info/exclude
    let res = apply_ide_sync(&proj, &cfg).unwrap();
    assert_eq!(res.compiled_guardrail_count, 2);
    assert_eq!(res.written_count, 5);
    assert_eq!(res.deleted_count, 0);

    let cursor_global =
        fs::read_to_string(tmp.join(".cursor/rules/ambervein-guardrails-global.mdc")).unwrap();
    assert!(cursor_global.contains("alwaysApply: true"));
    assert!(cursor_global.contains("ProjectStore"));
    assert!(!cursor_global.contains("missingFn"));

    let cursor_web =
        fs::read_to_string(tmp.join(".cursor/rules/ambervein-guardrails-web.mdc")).unwrap();
    assert!(cursor_web.contains("\"web/**\""));
    assert!(cursor_web.contains("web/src/api.ts#api"));

    let claude_md = fs::read_to_string(tmp.join("CLAUDE.md")).unwrap();
    assert!(claude_md.contains("# Team Hand-Written Rules"));
    assert!(claude_md.contains("Always write tests."));
    assert!(claude_md.contains(MANAGED_BLOCK_START_PREFIX));

    let exclude = fs::read_to_string(tmp.join(".git/info/exclude")).unwrap();
    assert!(exclude.contains(EXCLUDE_BLOCK_START));
    assert!(exclude.contains("CLAUDE.md"));
    assert!(exclude.contains(".cursor/rules/ambervein-guardrails-*.mdc"));

    // 3. Re-running apply with unchanged guardrails is 100% idempotent (0 writes, 5 unchanged)
    let res2 = apply_ide_sync(&proj, &cfg).unwrap();
    assert_eq!(res2.written_count, 0);
    assert_eq!(res2.unchanged_count, 5);

    // 4. Uninstall cleanly removes managed files & strips CLAUDE.md block without touching user prose
    let uninst = uninstall_ide_sync(&proj).unwrap();
    assert_eq!(uninst.removed_files.len(), 3); // 2 cursor .mdc + .agents/rules/ambervein-guardrails.md
    assert_eq!(uninst.cleaned_files, vec!["CLAUDE.md"]);
    assert!(uninst.git_exclude_cleaned);
    assert!(!tmp.join(".cursor/rules/ambervein-guardrails-global.mdc").exists());
    assert!(!tmp.join(AGENTS_RULES_PATH).exists());

    let claude_after = fs::read_to_string(tmp.join("CLAUDE.md")).unwrap();
    assert_eq!(
        claude_after.trim(),
        "# Team Hand-Written Rules\n\nAlways write tests."
    );
    let exclude_after = fs::read_to_string(tmp.join(".git/info/exclude")).unwrap();
    assert!(!exclude_after.contains(EXCLUDE_BLOCK_START));

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn compiles_verified_logic_map_filters_broken_and_converge_links_and_respects_toggle() {
    use crate::models::{LinkKind, NodeLink, NodeRole, VirtualNode};

    let tmp = std::env::temp_dir().join(format!("ambervein_logic_map_{}", Uuid::new_v4()));
    fs::create_dir_all(tmp.join("crates/core")).unwrap();
    fs::create_dir_all(tmp.join("web/src")).unwrap();
    fs::write(tmp.join("crates/core/store.rs"), "pub struct ProjectStore;\n").unwrap();
    fs::write(tmp.join("web/src/api.ts"), "export const api = {};\n").unwrap();
    fs::write(tmp.join("web/src/hidden.ts"), "export const hidden = 1;\n").unwrap();

    let mut proj = mk_project(
        &tmp,
        vec![mk_gr(
            "gr-scoped",
            "web/src/api.ts",
            vec!["api"],
            Some("web"),
            GuardrailOrigin::HumanLocked,
        )],
    );
    proj.node_aliases
        .insert("web/src/api.ts".to_string(), "前端唯一通道".to_string());
    proj.node_aliases
        .insert("crates/core/store.rs".to_string(), "核心存储".to_string());
    proj.hidden_nodes.push("web/src/hidden.ts".to_string());
    proj.virtual_nodes.push(VirtualNode {
        id: "milestone_v1".to_string(),
        parent_path: String::new(),
        name: "milestone_v1".to_string(),
        display_name: Some("v1 发版".to_string()),
        is_dir: false,
        role: Some(NodeRole::Converge),
        created_at: "2026-01-01T00:00:00Z".to_string(),
    });
    proj.virtual_nodes.push(VirtualNode {
        id: "virtual_spec".to_string(),
        parent_path: String::new(),
        name: "virtual_spec".to_string(),
        display_name: Some("虚拟架构规格".to_string()),
        is_dir: false,
        role: None,
        created_at: "2026-01-01T00:00:00Z".to_string(),
    });
    proj.node_links = vec![
        // 1. Fresh disk-to-disk logic link with alias + multiline note
        NodeLink {
            id: "lnk-fresh".to_string(),
            from_path: "web/src/api.ts".to_string(),
            to_path: "crates/core/store.rs".to_string(),
            label: "双端桥接".to_string(),
            note: Some("桌面端走 IPC\n网页端走 HTTP".to_string()),
            color: None,
            from_port: None,
            to_port: None,
            kind: None,
            flow_state: None,
            sync_watch: None,
            created_at: "2026-01-01T00:00:00Z".to_string(),
        },
        // 2. Fresh virtual-to-disk logic link (non-converge virtual node is valid)
        NodeLink {
            id: "lnk-virtual".to_string(),
            from_path: "virtual_spec".to_string(),
            to_path: "web/src/api.ts".to_string(),
            label: "指导实现".to_string(),
            note: None,
            color: None,
            from_port: None,
            to_port: None,
            kind: Some(LinkKind::Logic),
            flow_state: None,
            sync_watch: None,
            created_at: "2026-01-01T00:00:00Z".to_string(),
        },
        // 3. Broken: missing disk path
        NodeLink {
            id: "lnk-missing".to_string(),
            from_path: "crates/app-server/main.rs".to_string(),
            to_path: "crates/core/store.rs".to_string(),
            label: "已删除路径".to_string(),
            note: None,
            color: None,
            from_port: None,
            to_port: None,
            kind: None,
            flow_state: None,
            sync_watch: None,
            created_at: "2026-01-01T00:00:00Z".to_string(),
        },
        // 4. Broken: hidden node
        NodeLink {
            id: "lnk-hidden".to_string(),
            from_path: "web/src/hidden.ts".to_string(),
            to_path: "web/src/api.ts".to_string(),
            label: "已隐藏节点".to_string(),
            note: None,
            color: None,
            from_port: None,
            to_port: None,
            kind: None,
            flow_state: None,
            sync_watch: None,
            created_at: "2026-01-01T00:00:00Z".to_string(),
        },
        // 5. Converge milestone link -> MUST be excluded from Logic Map and NOT flagged broken
        NodeLink {
            id: "lnk-converge".to_string(),
            from_path: "web/src/api.ts".to_string(),
            to_path: "milestone_v1".to_string(),
            label: "收束交付".to_string(),
            note: None,
            color: None,
            from_port: None,
            to_port: None,
            kind: Some(LinkKind::Converge),
            flow_state: None,
            sync_watch: None,
            created_at: "2026-01-01T00:00:00Z".to_string(),
        },
    ];

    // Evaluate freshness directly
    let (fresh, broken) = evaluate_project_logic_links(&proj);
    assert_eq!(fresh.len(), 2);
    assert_eq!(broken.len(), 2);
    assert!(broken
        .iter()
        .any(|b| b.id == "lnk-missing" && b.reason.contains("Source '") && b.reason.contains("does not exist on disk")));
    assert!(broken
        .iter()
        .any(|b| b.id == "lnk-hidden" && b.reason.contains("Source '") && b.reason.contains("logically hidden")));

    // Verify empty link label falls back to English "related" and pending guardrail uses "[Pending Review] "
    let mut unlabeled = proj.clone();
    unlabeled.node_links.push(NodeLink {
        id: "lnk-unlabeled".to_string(),
        from_path: "crates/core/store.rs".to_string(),
        to_path: "web/src/api.ts".to_string(),
        label: "   ".to_string(),
        note: None,
        color: None,
        from_port: None,
        to_port: None,
        kind: None,
        flow_state: None,
        sync_watch: None,
        created_at: "2026-01-01T00:00:00Z".to_string(),
    });
    unlabeled.arch_guardrails.push(mk_gr(
        "gr-pending",
        "crates/core/store.rs",
        vec![],
        None,
        GuardrailOrigin::AiDiscovered,
    ));
    let preview_pending = preview_ide_sync(
        &unlabeled,
        Some(&IdeSyncConfig {
            enabled: true,
            targets: vec![IdeSyncTarget::AgentsRules],
            include_pending: true,
            include_logic_map: true,
            git_mode: IdeGitMode::LocalExclude,
            last_synced_at: None,
            last_fingerprint: None,
        }),
    )
    .unwrap();
    let rules_preview = preview_pending
        .files
        .iter()
        .find(|f| f.relative_path == AGENTS_RULES_PATH)
        .expect("agents rules preview must exist");
    let preview_text = rules_preview.content_preview.as_deref().unwrap_or("");
    assert!(preview_text.contains("--[related]-->"));
    assert!(preview_text.contains("[Pending Review] "));
    assert!(!preview_text.contains("[AI待确认]"));

    // Apply with Cursor (note: only scoped guardrail exists, yet global .mdc MUST be generated for Logic Map!)
    let cfg = IdeSyncConfig {
        enabled: true,
        targets: vec![IdeSyncTarget::Cursor, IdeSyncTarget::AgentsRules],
        include_pending: false,
        include_logic_map: true,
        git_mode: IdeGitMode::LocalExclude,
        last_synced_at: None,
        last_fingerprint: None,
    };
    let res = apply_ide_sync(&proj, &cfg).unwrap();
    assert_eq!(res.compiled_guardrail_count, 1);
    assert_eq!(res.compiled_logic_link_count, 2);
    assert_eq!(res.broken_logic_links.len(), 2);

    let rules_md = fs::read_to_string(tmp.join(AGENTS_RULES_PATH)).unwrap();
    assert!(rules_md.contains("### Core Logic Map"));
    assert!(rules_md.contains("`web/src/api.ts` (前端唯一通道) --[双端桥接]--> `crates/core/store.rs` (核心存储)：桌面端走 IPC 网页端走 HTTP"));
    assert!(rules_md.contains("`virtual_spec` --[指导实现]--> `web/src/api.ts` (前端唯一通道)"));
    assert!(!rules_md.contains("app-server"));
    assert!(!rules_md.contains("hidden.ts"));
    assert!(!rules_md.contains("milestone_v1"));

    let cursor_global =
        fs::read_to_string(tmp.join(".cursor/rules/ambervein-guardrails-global.mdc")).unwrap();
    assert!(cursor_global.contains("alwaysApply: true"));
    assert!(cursor_global.contains("### Core Logic Map"));

    // Toggling include_logic_map=false omits Logic Map and cleans orphan global .mdc
    let cfg_off = IdeSyncConfig {
        include_logic_map: false,
        ..cfg
    };
    let res_off = apply_ide_sync(&proj, &cfg_off).unwrap();
    assert_eq!(res_off.compiled_logic_link_count, 0);
    assert!(res_off.broken_logic_links.is_empty());
    assert!(!tmp.join(".cursor/rules/ambervein-guardrails-global.mdc").exists());
    let rules_off = fs::read_to_string(tmp.join(AGENTS_RULES_PATH)).unwrap();
    assert!(!rules_off.contains("### Core Logic Map"));

    // Legacy IdeSyncConfig JSON without `include_logic_map` defaults to true & is_default() matches
    let legacy: IdeSyncConfig = serde_json::from_str(r#"{"enabled":false}"#).unwrap();
    assert!(legacy.include_logic_map);
    assert!(legacy.is_default());

    // Defense-in-depth: apply_ide_sync MUST refuse disk writes when config.enabled == false
    let disabled_cfg = IdeSyncConfig {
        enabled: false,
        ..cfg_off
    };
    assert!(apply_ide_sync(&proj, &disabled_cfg).is_err());

    let _ = fs::remove_dir_all(&tmp);
}

pub(super) fn mk_vein_node(
    path: &str,
    relation: Option<&str>,
    note: Option<&str>,
    branches: Vec<crate::models::CausalVeinNode>,
) -> crate::models::CausalVeinNode {
    crate::models::CausalVeinNode {
        id: None,
        path: path.to_string(),
        symbol: None,
        label: None,
        relation: relation.map(String::from),
        relation_alias: None,
        note: note.map(String::from),
        note_alias: None,
        side: None,
        branches,
    }
}

#[test]
fn agents_rules_non_destructive_updates_and_safe_uninstall() {
    let tmp = std::env::temp_dir().join(format!("ambervein_agents_rules_{}", Uuid::new_v4()));
    fs::create_dir_all(tmp.join("crates/core")).unwrap();
    fs::create_dir_all(tmp.join(".agents/rules")).unwrap();
    fs::write(tmp.join("crates/core/store.rs"), "pub struct ProjectStore;\n").unwrap();
    fs::write(tmp.join("crates/core/extra.rs"), "pub fn extra_fn() {}\n").unwrap();

    let rules_path = tmp.join(AGENTS_RULES_PATH);

    // Case A: User prose ABOVE and BELOW an existing managed block survives repeated updates with changed hashes
    let initial_content = format!(
        "# My Top Custom Rules\n\nNever drop user prose above.\n\n{} hash=deadbeef00000000 synced=2025-01-01 -->\nold generated content\n{}\n\n## Bottom Team Notes\n\nNever drop user prose below.\n",
        MANAGED_BLOCK_START_PREFIX, MANAGED_BLOCK_END
    );
    fs::write(&rules_path, &initial_content).unwrap();

    let mut proj = mk_project(
        &tmp,
        vec![mk_gr(
            "gr-1",
            "crates/core/store.rs",
            vec!["ProjectStore"],
            None,
            GuardrailOrigin::HumanLocked,
        )],
    );
    let cfg = IdeSyncConfig {
        enabled: true,
        targets: vec![IdeSyncTarget::AgentsRules],
        include_pending: false,
        include_logic_map: true,
        git_mode: IdeGitMode::LocalExclude,
        last_synced_at: None,
        last_fingerprint: None,
    };

    let preview = preview_ide_sync(&proj, Some(&cfg)).unwrap();
    let plan = preview
        .files
        .iter()
        .find(|f| f.relative_path == AGENTS_RULES_PATH)
        .unwrap();
    assert!(plan.managed_block_only);
    assert_eq!(plan.action, IdeSyncFileAction::Update);

    // First sync replaces ONLY the managed block
    let res1 = apply_ide_sync(&proj, &cfg).unwrap();
    assert_eq!(res1.written_count, 1);
    let after1 = fs::read_to_string(&rules_path).unwrap();
    assert!(after1.contains("# My Top Custom Rules\n\nNever drop user prose above."));
    assert!(after1.contains("## Bottom Team Notes\n\nNever drop user prose below."));
    assert!(after1.contains("ProjectStore"));
    assert!(!after1.contains("old generated content"));

    // Second sync with a NEW guardrail (hash changes) STILL preserves top and bottom user prose
    proj.arch_guardrails.push(mk_gr(
        "gr-2",
        "crates/core/extra.rs",
        vec!["extra_fn"],
        None,
        GuardrailOrigin::HumanLocked,
    ));
    let res2 = apply_ide_sync(&proj, &cfg).unwrap();
    assert_eq!(res2.written_count, 1);
    assert_ne!(res2.fingerprint, res1.fingerprint);
    let after2 = fs::read_to_string(&rules_path).unwrap();
    assert!(after2.contains("# My Top Custom Rules\n\nNever drop user prose above."));
    assert!(after2.contains("## Bottom Team Notes\n\nNever drop user prose below."));
    assert!(after2.contains("ProjectStore"));
    assert!(after2.contains("extra_fn"));

    // Third sync unchanged is idempotent (0 writes)
    let res3 = apply_ide_sync(&proj, &cfg).unwrap();
    assert_eq!(res3.written_count, 0);
    assert_eq!(res3.unchanged_count, 1);

    // Uninstall strips ONLY managed block -> cleaned_files contains AGENTS_RULES_PATH, prose preserved
    let uninst1 = uninstall_ide_sync(&proj).unwrap();
    assert!(uninst1.cleaned_files.contains(&AGENTS_RULES_PATH.to_string()));
    assert!(!uninst1.removed_files.contains(&AGENTS_RULES_PATH.to_string()));
    assert!(rules_path.is_file());
    let cleaned = fs::read_to_string(&rules_path).unwrap();
    assert!(!cleaned.contains(MANAGED_BLOCK_START_PREFIX));
    assert!(!cleaned.contains(MANAGED_BLOCK_END));
    assert!(cleaned.contains("# My Top Custom Rules\n\nNever drop user prose above."));
    assert!(cleaned.contains("## Bottom Team Notes\n\nNever drop user prose below."));

    // Case B: Unmarked AGENTS_RULES_PATH (no AmberVein marker) is NEVER modified or deleted on uninstall
    let unmarked = "# Pure Hand-Authored Antigravity Rules\n\nDo not touch me.\n";
    fs::write(&rules_path, unmarked).unwrap();
    let uninst2 = uninstall_ide_sync(&proj).unwrap();
    assert!(uninst2.removed_files.is_empty());
    assert!(uninst2.cleaned_files.is_empty());
    assert_eq!(fs::read_to_string(&rules_path).unwrap(), unmarked);

    // Case C: File created purely by AmberVein (no user prose) IS deleted on uninstall
    fs::remove_file(&rules_path).unwrap();
    let res_fresh = apply_ide_sync(&proj, &cfg).unwrap();
    assert_eq!(res_fresh.written_count, 1);
    let uninst3 = uninstall_ide_sync(&proj).unwrap();
    assert_eq!(uninst3.removed_files, vec![AGENTS_RULES_PATH]);
    assert!(uninst3.cleaned_files.is_empty());
    assert!(!rules_path.exists());

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn compiles_causal_veins_l1_hot_index_hybrid_dedup_and_unpinned_l2() {
    use crate::models::{CausalVein, NodeLink, VeinLayout};

    let tmp = std::env::temp_dir().join(format!("ambervein_vein_l1_{}", Uuid::new_v4()));
    fs::create_dir_all(tmp.join("docs")).unwrap();
    fs::create_dir_all(tmp.join("crates/core")).unwrap();
    fs::create_dir_all(tmp.join("web/src")).unwrap();
    fs::write(tmp.join("docs/spec.md"), "# Spec\n").unwrap();
    fs::write(tmp.join("crates/core/engine.rs"), "pub fn run() {}\n").unwrap();
    fs::write(tmp.join("crates/core/helper.rs"), "pub fn help() {}\n").unwrap();
    fs::write(tmp.join("web/src/ui.tsx"), "export const Ui = () => null;\n").unwrap();
    fs::write(tmp.join("web/src/extra.tsx"), "export const Extra = () => null;\n").unwrap();

    // Note: intentionally 0 global guardrails (only a scoped guardrail) to prove Cursor global .mdc
    // is still generated whenever compiled L1 veins are non-empty.
    let mut proj = mk_project(
        &tmp,
        vec![mk_gr(
            "gr-web",
            "web/src/ui.tsx",
            vec!["Ui"],
            Some("web"),
            GuardrailOrigin::HumanLocked,
        )],
    );

    proj.causal_veins = vec![
        // 1. Pinned fresh vein
        CausalVein {
            id: "vein-pinned01".to_string(),
            title: "Spec To UI Flow".to_string(),
            title_alias: None,
            rationale: "Core pipeline from spec to UI.".to_string(),
            rationale_alias: None,
            layout: VeinLayout::Logic,
            perspective: None,
            spine: vec![
                mk_vein_node("docs/spec.md", None, None, vec![]),
                mk_vein_node(
                    "crates/core/engine.rs",
                    Some("implements"),
                    None,
                    vec![mk_vein_node("crates/core/helper.rs", Some("uses"), None, vec![])],
                ),
                mk_vein_node("web/src/ui.tsx", Some("renders"), None, vec![]),
            ],
            cross_links: vec![],
            color: None,
            pin_to_ide_rules: true,
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        },
        // 2. Pinned partially stale vein -> reported in skipped_stale_veins, live nodes still compiled into L1
        CausalVein {
            id: "vein-partial2".to_string(),
            title: "Partial Stale Flow".to_string(),
            title_alias: None,
            rationale: "One node deleted.".to_string(),
            rationale_alias: None,
            layout: VeinLayout::HorizontalAxis,
            perspective: None,
            spine: vec![
                mk_vein_node("crates/core/engine.rs", None, None, vec![]),
                mk_vein_node("crates/core/deleted_node.rs", Some("missing"), None, vec![]),
                mk_vein_node("web/src/ui.tsx", Some("feeds"), None, vec![]),
            ],
            cross_links: vec![],
            color: None,
            pin_to_ide_rules: true,
            created_at: "2026-01-02T00:00:00Z".to_string(),
            updated_at: "2026-01-02T00:00:00Z".to_string(),
        },
        // 3. Pinned completely stale vein -> reported in skipped_stale_veins, omitted from L1 & L2
        CausalVein {
            id: "vein-dead0003".to_string(),
            title: "All Stale Vein".to_string(),
            title_alias: None,
            rationale: "Completely gone.".to_string(),
            rationale_alias: None,
            layout: VeinLayout::Fishbone,
            perspective: None,
            spine: vec![mk_vein_node("crates/core/gone.rs", None, None, vec![])],
            cross_links: vec![],
            color: None,
            pin_to_ide_rules: true,
            created_at: "2026-01-03T00:00:00Z".to_string(),
            updated_at: "2026-01-03T00:00:00Z".to_string(),
        },
        // 4. Unpinned vein (pin_to_ide_rules = false) -> excluded from L1, STILL gets L2 Cursor .mdc!
        CausalVein {
            id: "vein-unpin004".to_string(),
            title: "Unpinned Auxiliary Flow".to_string(),
            title_alias: None,
            rationale: "Loaded on demand in Cursor.".to_string(),
            rationale_alias: None,
            layout: VeinLayout::Bilateral,
            perspective: None,
            spine: vec![
                mk_vein_node("crates/core/helper.rs", None, None, vec![]),
                mk_vein_node("web/src/extra.tsx", Some("feeds"), None, vec![]),
            ],
            cross_links: vec![],
            color: None,
            pin_to_ide_rules: false,
            created_at: "2026-01-04T00:00:00Z".to_string(),
            updated_at: "2026-01-04T00:00:00Z".to_string(),
        },
    ];

    proj.node_links = vec![
        // Covered by pinned `vein-pinned01` (`docs/spec.md` <-> `crates/core/engine.rs`) -> MUST be deduplicated
        NodeLink {
            id: "lnk-covered".to_string(),
            from_path: "docs/spec.md".to_string(),
            to_path: "crates/core/engine.rs".to_string(),
            label: "已被脉络覆盖".to_string(),
            note: None,
            color: None,
            from_port: None,
            to_port: None,
            kind: None,
            flow_state: None,
            sync_watch: None,
            created_at: "2026-01-01T00:00:00Z".to_string(),
        },
        // NOT covered by any compiled pinned vein (only in unpinned vein) -> MUST remain under Additional Logic Links
        NodeLink {
            id: "lnk-extra".to_string(),
            from_path: "crates/core/helper.rs".to_string(),
            to_path: "web/src/extra.tsx".to_string(),
            label: "补充连线".to_string(),
            note: Some("保留补充关系".to_string()),
            color: None,
            from_port: None,
            to_port: None,
            kind: None,
            flow_state: None,
            sync_watch: None,
            created_at: "2026-01-01T00:00:00Z".to_string(),
        },
    ];

    let cfg = IdeSyncConfig {
        enabled: true,
        targets: vec![
            IdeSyncTarget::Cursor,
            IdeSyncTarget::ClaudeMd,
            IdeSyncTarget::AgentsRules,
        ],
        include_pending: false,
        include_logic_map: true,
        git_mode: IdeGitMode::LocalExclude,
        last_synced_at: None,
        last_fingerprint: None,
    };

    let preview = preview_ide_sync(&proj, Some(&cfg)).unwrap();
    assert_eq!(preview.compiled_vein_count, 2);
    assert_eq!(preview.compiled_logic_link_count, 1);
    assert_eq!(preview.skipped_stale_veins.len(), 2);
    assert!(preview
        .skipped_stale_veins
        .iter()
        .any(|s| s.id == "vein-partial2" && s.reason.contains("crates/core/deleted_node.rs")));
    assert!(preview
        .skipped_stale_veins
        .iter()
        .any(|s| s.id == "vein-dead0003" && s.reason.contains("crates/core/gone.rs")));

    let res = apply_ide_sync(&proj, &cfg).unwrap();
    assert_eq!(res.compiled_vein_count, 2);
    assert_eq!(res.compiled_logic_link_count, 1);
    assert_eq!(res.skipped_stale_veins.len(), 2);

    // Verify CLAUDE.md, AGENTS_RULES_PATH, and Cursor global .mdc all carry L1 Hot Index + deduped Additional Logic Links
    for rel in [
        "CLAUDE.md",
        AGENTS_RULES_PATH,
        ".cursor/rules/ambervein-guardrails-global.mdc",
    ] {
        let content = fs::read_to_string(tmp.join(rel)).unwrap();
        assert!(
            content.contains("### Core Causal Veins (L1 Hot Index · Rust Verified)"),
            "missing L1 heading in {}",
            rel
        );
        assert!(
            content.contains(&format!(
                "vein(project=\"{}\", action=\"match\", path=\"<file>\")",
                proj.name
            )),
            "missing MCP L2 hint in {}",
            rel
        );
        assert!(
            content.contains(&format!(
                "ambervein-cli vein match \"{}\" --path <file>",
                proj.name
            )),
            "missing CLI L2 hint in {}",
            rel
        );
        assert!(content.contains("- [vein-pinned01] (logic) Spec To UI Flow:"));
        assert!(content.contains("- [vein-partial2] (horizontal_axis) Partial Stale Flow:"));
        assert!(!content.contains("deleted_node.rs"));
        assert!(!content.contains("vein-dead0003"));
        assert!(!content.contains("vein-unpin004"));
        assert!(content.contains("### Additional Logic Links (Rust Verified)"));
        assert!(content.contains("补充连线"));
        assert!(!content.contains("已被脉络覆盖"));
        assert!(!content.contains("### Core Logic Map (Cross-Layer Causal Chains · Rust Verified)"));
    }

    // Unpinned vein STILL gets its L2 Cursor globs `.mdc`!
    let unpinned_mdc = tmp.join(".cursor/rules/ambervein-vein-unpin004.mdc");
    assert!(unpinned_mdc.is_file());
    let unpinned_raw = fs::read_to_string(&unpinned_mdc).unwrap();
    assert!(unpinned_raw.contains("alwaysApply: false"));
    assert!(unpinned_raw.contains("\"crates/core/helper.rs\""));
    assert!(unpinned_raw.contains("\"web/src/extra.tsx\""));
    assert!(unpinned_raw.contains("Loaded on demand in Cursor."));

    // All-stale vein with 0 live disk globs gets NO `.mdc` file
    assert!(!tmp.join(".cursor/rules/ambervein-vein-dead0003.mdc").exists());

    let _ = fs::remove_dir_all(&tmp);
}

