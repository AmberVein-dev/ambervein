use super::tests::{mk_test_link, mk_test_project, mk_test_todo, mk_test_vein_node};
use super::*;
use crate::git_ops::{GitAuditFileChange, GitFileKind};
use crate::models::{
    ArchGuardrail, CausalVein, CausalVeinNode, DocDriftSource, DocDriftTriggerKind,
    GuardrailOrigin, HygieneCategory, LinkKind, LinkReviewRecommendation, TodoStatus, VeinSide,
};
use std::fs;
use uuid::Uuid;

#[test]
fn audit_project_hygiene_detects_stale_veins_stale_related_docs_and_noisy_links() {
    use crate::models::VeinLayout;

    let tmp = std::env::temp_dir().join(format!("ambervein_hygiene_p2_{}", Uuid::new_v4()));
    fs::create_dir_all(tmp.join("docs")).unwrap();
    fs::create_dir_all(tmp.join("crates/small")).unwrap();
    fs::create_dir_all(tmp.join("crates/big_mod")).unwrap();

    fs::write(tmp.join("README.md"), "# Root\n").unwrap();
    fs::write(tmp.join("docs/arch.md"), "# Arch\n").unwrap();
    fs::write(tmp.join("crates/small/mod.rs"), "pub fn ok() {}\n").unwrap();
    for i in 0..30 {
        fs::write(
            tmp.join(format!("crates/big_mod/f{}.rs", i)),
            format!("pub fn f{}() {{}}\n", i),
        )
        .unwrap();
    }

    let mut p = mk_test_project(&tmp);

    // Live vein (clean) + stale vein (missing doc)
    p.causal_veins.push(CausalVein {
        id: "vein-live".to_string(),
        title: "Live Vein".to_string(),
        title_alias: None,
        rationale: String::new(),
        rationale_alias: None,
        layout: VeinLayout::Logic,
        perspective: None,
        spine: vec![
            mk_test_vein_node("docs/arch.md", vec![]),
            mk_test_vein_node("crates/small/mod.rs", vec![]),
        ],
        cross_links: vec![],
        color: None,
        pin_to_ide_rules: true,
        created_at: "2026-01-01T00:00:00Z".to_string(),
        updated_at: "2026-01-01T00:00:00Z".to_string(),
    });
    p.causal_veins.push(CausalVein {
        id: "vein-stale".to_string(),
        title: "Stale Vein".to_string(),
        title_alias: None,
        rationale: String::new(),
        rationale_alias: None,
        layout: VeinLayout::Logic,
        perspective: None,
        spine: vec![
            mk_test_vein_node("docs/deleted_spec.md", vec![]),
            mk_test_vein_node("crates/small/mod.rs", vec![]),
        ],
        cross_links: vec![],
        color: None,
        pin_to_ide_rules: true,
        created_at: "2026-01-01T00:00:00Z".to_string(),
        updated_at: "2026-01-01T00:00:00Z".to_string(),
    });

    // Active todo with 1 live + 1 dead related_doc; Done todo with dead related_doc (ignored)
    p.todos.push(mk_test_todo(
        "todo-act",
        "Active",
        TodoStatus::InProgress,
        Some("crates/small/mod.rs"),
        None,
        vec!["docs/arch.md", "docs/missing_related.md"],
    ));
    p.todos.push(mk_test_todo(
        "todo-fin",
        "Finished",
        TodoStatus::Done,
        Some("crates/small/mod.rs"),
        None,
        vec!["docs/old_missing.md"],
    ));

    // 4 noisy links + 4 clean/exempt links
    p.node_links.push(mk_test_link("lnk-noisy-root", "docs/arch.md", "", "root", None, None));
    p.node_links.push(mk_test_link("lnk-noisy-top", "docs/arch.md", "crates", "top", None, None));
    p.node_links.push(mk_test_link("lnk-noisy-30", "docs/arch.md", "crates/big_mod", "big", None, None));
    p.node_links.push(mk_test_link("lnk-noisy-readme", "README.md", "crates/small", "rm", None, None));
    // Exempt: already muted, specific file, small nested dir, converge
    p.node_links.push(mk_test_link("lnk-muted-top", "docs/arch.md", "crates", "muted", None, Some(false)));
    p.node_links.push(mk_test_link("lnk-clean-file", "docs/arch.md", "crates/small/mod.rs", "file", None, None));
    p.node_links.push(mk_test_link("lnk-clean-dir", "docs/arch.md", "crates/small", "small", None, None));
    let mut conv = mk_test_link("lnk-conv-top", "docs/arch.md", "crates", "conv", None, None);
    conv.kind = Some(LinkKind::Converge);
    p.node_links.push(conv);

    let report = audit_project_hygiene(&p);
    assert_eq!(report.summary.stale_vein_count, 1);
    assert_eq!(report.summary.stale_todo_count, 1);
    assert_eq!(report.summary.noisy_link_count, 4);
    assert_eq!(report.summary.total_issues, 6);

    let stale_vein = report
        .issues
        .iter()
        .find(|i| i.category == HygieneCategory::StaleCausalVein)
        .expect("Must report StaleCausalVein");
    assert_eq!(stale_vein.path, "docs/deleted_spec.md");
    assert_eq!(stale_vein.label.as_deref(), Some("Stale Vein (vein-stale)"));
    assert!(!stale_vein.auto_cleanable);

    let stale_doc = report
        .issues
        .iter()
        .find(|i| i.category == HygieneCategory::StaleTodoRelatedDoc)
        .expect("Must report StaleTodoRelatedDoc");
    assert_eq!(stale_doc.path, "docs/missing_related.md");
    assert!(!stale_doc.auto_cleanable);

    let noisy_issues: Vec<_> = report
        .issues
        .iter()
        .filter(|i| i.category == HygieneCategory::NoisyLogicLink)
        .collect();
    assert_eq!(noisy_issues.len(), 4);
    assert!(noisy_issues
        .iter()
        .all(|i| !i.auto_cleanable && i.recommended_action == Some(LinkReviewRecommendation::Mute)));

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn bilateral_upstream_wing_propagates_to_nested_branches_and_doctor_scans_beyond_24_links() {
    use crate::models::VeinLayout;

    let tmp = std::env::temp_dir().join(format!("ambervein_bilateral_24_{}", Uuid::new_v4()));
    fs::create_dir_all(tmp.join("docs")).unwrap();
    fs::create_dir_all(tmp.join("crates/core")).unwrap();
    fs::write(tmp.join("docs/schema_spec.md"), "# Schema Spec\n\nCovers `crates/core/schema.rs`.\n").unwrap();
    fs::write(tmp.join("docs/storage_spec.md"), "# Storage Spec\n\nCovers `crates/core/schema.rs`.\n").unwrap();
    fs::write(tmp.join("crates/core/schema.rs"), "pub struct S;\n").unwrap();
    fs::write(tmp.join("crates/core/models.rs"), "pub struct M;\n").unwrap();
    fs::write(tmp.join("crates/core/server.rs"), "pub fn serve() {}\n").unwrap();

    let mut p = mk_test_project(&tmp);
    // Bilateral vein: center `models.rs` with upstream wing `schema.rs` (side=Upstream) -> grandchild `docs/schema_spec.md` (side=None, inherits Upstream!),
    // sibling upstream doc `docs/storage_spec.md` (side=Upstream), and downstream wing `server.rs` (side=Downstream)
    p.causal_veins.push(CausalVein {
        id: "vein-bilat".to_string(),
        title: "Bilateral Hub".to_string(),
        title_alias: None,
        rationale: String::new(),
        rationale_alias: None,
        layout: VeinLayout::Bilateral,
        perspective: None,
        spine: vec![CausalVeinNode {
            id: None,
            path: "crates/core/models.rs".to_string(),
            symbol: None,
            label: None,
            relation: None,
            relation_alias: None,
            note: None,
            note_alias: None,
            side: None,
            branches: vec![
                CausalVeinNode {
                    id: None,
                    path: "crates/core/schema.rs".to_string(),
                    symbol: None,
                    label: None,
                    relation: Some("persists".to_string()),
                    relation_alias: None,
                    note: None,
                    note_alias: None,
                    side: Some(VeinSide::Upstream),
                    branches: vec![mk_test_vein_node("docs/schema_spec.md", vec![])],
                },
                CausalVeinNode {
                    id: None,
                    path: "docs/storage_spec.md".to_string(),
                    symbol: None,
                    label: None,
                    relation: Some("specifies".to_string()),
                    relation_alias: None,
                    note: None,
                    note_alias: None,
                    side: Some(VeinSide::Upstream),
                    branches: vec![],
                },
                CausalVeinNode {
                    id: None,
                    path: "crates/core/server.rs".to_string(),
                    symbol: None,
                    label: None,
                    relation: Some("serves".to_string()),
                    relation_alias: None,
                    note: None,
                    note_alias: None,
                    side: Some(VeinSide::Downstream),
                    branches: vec![],
                },
            ],
        }],
        cross_links: vec![],
        color: None,
        pin_to_ide_rules: true,
        created_at: "2026-01-01T00:00:00Z".to_string(),
        updated_at: "2026-01-01T00:00:00Z".to_string(),
    });

    // 1) Downstream-only change (center `models.rs` and upstream untouched) must NOT falsely penetrate to upstream docs!
    let downstream_only = vec![GitAuditFileChange {
        path: "crates/core/server.rs".to_string(),
        old_path: None,
        kind: GitFileKind::Modified,
        added_lines: vec![(1, "pub fn serve() {}".to_string()); 45],
        deleted_line_count: 0,
    }];
    let advs_down = detect_doc_drift(&p, &downstream_only);
    assert!(
        !advs_down.iter().any(|a| a.doc_path == "docs/schema_spec.md" || a.doc_path == "docs/storage_spec.md"),
        "Downstream-only change in bilateral vein must not penetrate untouched center hub into upstream wing"
    );

    // 2) Upstream code sibling change (`schema.rs`) propagates to BOTH nested `docs/schema_spec.md` AND sibling upstream `docs/storage_spec.md`
    let upstream_change = vec![GitAuditFileChange {
        path: "crates/core/schema.rs".to_string(),
        old_path: None,
        kind: GitFileKind::Modified,
        added_lines: vec![(1, "pub struct S2;".to_string()); 45],
        deleted_line_count: 0,
    }];
    let advs_up = detect_doc_drift(&p, &upstream_change);
    let schema_adv = advs_up
        .iter()
        .find(|a| a.doc_path == "docs/schema_spec.md" && a.source == DocDriftSource::CausalVein)
        .expect("Upstream code change must propagate to nested upstream doc");
    assert!(!schema_adv.section_coords.is_empty());
    assert_eq!(schema_adv.section_coords[0].doc_path, "docs/schema_spec.md");
    assert!(advs_up
        .iter()
        .any(|a| a.doc_path == "docs/storage_spec.md" && a.source == DocDriftSource::CausalVein));

    // 3) Center hub (`models.rs`) change propagates to upstream docs
    let center_change = vec![GitAuditFileChange {
        path: "crates/core/models.rs".to_string(),
        old_path: None,
        kind: GitFileKind::Modified,
        added_lines: vec![(1, "pub struct M2;".to_string()); 45],
        deleted_line_count: 0,
    }];
    let advs_center = detect_doc_drift(&p, &center_change);
    assert!(advs_center
        .iter()
        .any(|a| a.doc_path == "docs/schema_spec.md" && a.source == DocDriftSource::CausalVein));

    // 4) Muting `docs/schema_spec.md` via NodeLink(sync_watch=Some(false)) suppresses CausalVein drift too (PR-05 Bug #3 fix)
    p.node_links.push(mk_test_link(
        "lnk-mute-schema-spec",
        "docs/schema_spec.md",
        "crates/core/schema.rs",
        "muted",
        None,
        Some(false),
    ));
    let advs_muted = detect_doc_drift(&p, &upstream_change);
    assert!(
        !advs_muted.iter().any(|a| a.doc_path == "docs/schema_spec.md"),
        "Muted doc must be suppressed in CausalVein drift as well"
    );
    p.node_links.pop();

    // Verify doctor catches NoisyLogicLink even when placed AFTER 25 clean links (> MAX_COMPILED_LOGIC_LINKS = 24)
    for i in 0..26 {
        p.node_links.push(mk_test_link(
            &format!("lnk-clean-{:02}", i),
            "crates/core/models.rs",
            "crates/core/server.rs",
            "code",
            None,
            None,
        ));
    }
    p.node_links.push(mk_test_link(
        "lnk-zzz-noisy-27",
        "docs/schema_spec.md",
        "crates",
        "coarse",
        None,
        None,
    ));
    let report = audit_project_hygiene(&p);
    assert_eq!(report.summary.noisy_link_count, 1);
    assert!(report
        .issues
        .iter()
        .any(|i| i.category == HygieneCategory::NoisyLogicLink
            && i.label.as_deref().unwrap_or("").contains("lnk-zzz-noisy-27")));

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn rust_facade_submodule_triggers_guardrail_touch_in_doc_drift() {
    let tmp = std::env::temp_dir().join(format!("ambervein_facade_drift_{}", Uuid::new_v4()));
    fs::create_dir_all(tmp.join("docs")).unwrap();
    fs::create_dir_all(tmp.join("crates/core/src/git_ops")).unwrap();
    fs::write(tmp.join("docs/git_spec.md"), "# Git Spec\n").unwrap();
    fs::write(tmp.join("crates/core/src/git_ops.rs"), "mod workspace;\n").unwrap();
    fs::write(
        tmp.join("crates/core/src/git_ops/workspace.rs"),
        "pub fn inspect() {}\n",
    )
    .unwrap();

    let mut p = mk_test_project(&tmp);
    p.arch_guardrails.push(ArchGuardrail {
        id: "gr-git".to_string(),
        title: "Git Facade".to_string(),
        why_it_matters: "test".to_string(),
        path: "crates/core/src/git_ops.rs".to_string(),
        symbols: vec!["inspect".to_string()],
        scope: Some("crates".to_string()),
        when_to_use: "git".to_string(),
        anti_pattern: "no raw git".to_string(),
        forbidden_patterns: vec![],
        origin: GuardrailOrigin::HumanLocked,
        supersedes: vec![],
        created_at: "2026-01-01T00:00:00Z".to_string(),
        updated_at: "2026-01-01T00:00:00Z".to_string(),
    });
    p.node_links.push(mk_test_link(
        "lnk-git-doc",
        "docs/git_spec.md",
        "crates/core",
        "guides",
        None,
        None,
    ));

    // Tiny 2-line edit inside Rust companion submodule `git_ops/workspace.rs`
    // must be recognized as touching the locked facade guardrail `git_ops.rs`.
    let changes = vec![GitAuditFileChange {
        path: "crates/core/src/git_ops/workspace.rs".to_string(),
        old_path: None,
        kind: GitFileKind::Modified,
        added_lines: vec![(1, "pub fn inspect() { let _ = 1; }".to_string())],
        deleted_line_count: 1,
    }];
    let advs = detect_doc_drift(&p, &changes);
    let hit = advs
        .iter()
        .find(|a| a.link_id == "lnk-git-doc")
        .expect("companion submodule edit must trigger guardrail anchor touch");
    assert!(hit
        .triggers
        .contains(&DocDriftTriggerKind::GuardrailAnchorTouched));

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn audit_project_doc_drift_with_snapshot_matches_full_audit() {
    let tmp = std::env::temp_dir().join(format!("ambervein_drift_snap_{}", Uuid::new_v4()));
    fs::create_dir_all(tmp.join("src")).unwrap();
    fs::create_dir_all(tmp.join("docs")).unwrap();
    fs::write(tmp.join("docs/spec.md"), "# Spec\n").unwrap();
    fs::write(tmp.join("src/app.rs"), "pub fn init() {}\n").unwrap();

    crate::git_ops::test_run_git_helper(&tmp, &["init"]);
    crate::git_ops::test_run_git_helper(&tmp, &["add", "."]);
    crate::git_ops::test_run_git_helper(&tmp, &["commit", "-m", "initial"]);

    // Add a new file under `src/` so doc-drift fires via FileAdded
    fs::write(tmp.join("src/extra.rs"), "pub fn extra() {}\n").unwrap();

    let mut p = mk_test_project(&tmp);
    p.node_links.push(mk_test_link(
        "lnk-doc",
        "docs/spec.md",
        "src",
        "spec",
        None,
        None,
    ));

    let (snap, ctx) = crate::git_ops::inspect_git_workspace_with_context(&p);
    let via_snap = audit_project_doc_drift_with_snapshot(&p, &snap, ctx.as_ref()).unwrap();
    let via_full = audit_project_doc_drift(&p, false, None).unwrap();
    assert_eq!(via_snap.len(), 1);
    assert_eq!(via_snap.len(), via_full.len());
    assert_eq!(via_snap[0].doc_path, via_full[0].doc_path);
    assert_eq!(via_snap[0].triggers, via_full[0].triggers);

    let _ = fs::remove_dir_all(&tmp);
}
