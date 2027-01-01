use super::tests::{mk_test_link, mk_test_project, mk_test_todo, mk_test_vein_node};
use super::*;
use crate::git_ops::{GitAuditFileChange, GitFileKind};
use crate::models::{
    ArchGuardrail, CausalVein, DocDriftSource, GuardrailOrigin, LinkKind, LinkReviewHint,
    LinkReviewRecommendation, TodoStatus,
};
use std::fs;
use uuid::Uuid;

#[test]
fn multi_source_doc_drift_stop_at_first_doc_cycles_active_todo_proximity_and_dedup() {
    use crate::models::{CausalVeinCrossLink, VeinLayout};

    let tmp = std::env::temp_dir().join(format!("ambervein_multidrift_{}", Uuid::new_v4()));
    fs::create_dir_all(tmp.join("docs")).unwrap();
    fs::create_dir_all(tmp.join("crates/core/src")).unwrap();
    fs::create_dir_all(tmp.join("crates/alpha/src")).unwrap();
    fs::create_dir_all(tmp.join("src")).unwrap();

    fs::write(tmp.join("README.md"), "# Root README\n").unwrap();
    fs::write(tmp.join("docs/vision.md"), "# Top Vision\n").unwrap();
    fs::write(tmp.join("docs/engine_spec.md"), "# Engine Spec\n").unwrap();
    fs::write(tmp.join("docs/todo_plan.md"), "# Active Todo Plan\n").unwrap();
    fs::write(tmp.join("docs/done_todo_plan.md"), "# Done Todo Plan\n").unwrap();
    fs::write(tmp.join("docs/alpha_mid.md"), "# Alpha Mid Spec\n").unwrap();
    fs::write(tmp.join("crates/core/README.md"), "# Core Subdir README\n").unwrap();
    fs::write(tmp.join("crates/core/DESIGN.md"), "# Muted Core Design\n").unwrap();
    fs::write(tmp.join("crates/core/src/engine.rs"), "pub fn run() {}\n").unwrap();
    fs::write(tmp.join("crates/core/src/worker.rs"), "pub fn work() {}\n").unwrap();
    fs::write(tmp.join("crates/alpha/README.md"), "# Alpha README\n").unwrap();
    fs::write(tmp.join("crates/alpha/src/mod_a.rs"), "pub fn a() {}\n").unwrap();
    fs::write(tmp.join("src/guarded.rs"), "pub fn guard() {}\n").unwrap();
    fs::write(tmp.join("src/new_top.rs"), "pub fn top() {}\n").unwrap();

    let mut p = mk_test_project(&tmp);

    // Mute `crates/core/DESIGN.md` via NodeLink sync_watch = Some(false)
    p.node_links.push(mk_test_link(
        "lnk-mute-design",
        "crates/core/DESIGN.md",
        "crates/core",
        "muted",
        None,
        Some(false),
    ));

    // CausalVein with Stop-at-First-Doc chain AND cycle in cross_links:
    // docs/vision.md -> docs/engine_spec.md -> crates/core/src/engine.rs
    // cross_links cycle: engine.rs <-> worker.rs
    p.causal_veins.push(CausalVein {
        id: "vein-core".to_string(),
        title: "Core Causal Chain".to_string(),
        title_alias: None,
        rationale: "Vision -> Spec -> Engine".to_string(),
        rationale_alias: None,
        layout: VeinLayout::Logic,
        perspective: None,
        spine: vec![
            mk_test_vein_node("docs/vision.md", vec![]),
            mk_test_vein_node("docs/engine_spec.md", vec![]),
            mk_test_vein_node("crates/core/src/engine.rs", vec![]),
        ],
        cross_links: vec![
            CausalVeinCrossLink {
                from_path: "crates/core/src/engine.rs".to_string(),
                to_path: "crates/core/src/worker.rs".to_string(),
                label: Some("delegates".to_string()),
                label_alias: None,
            },
            CausalVeinCrossLink {
                from_path: "crates/core/src/worker.rs".to_string(),
                to_path: "crates/core/src/engine.rs".to_string(),
                label: Some("callback cycle".to_string()),
                label_alias: None,
            },
        ],
        color: None,
        pin_to_ide_rules: true,
        created_at: "2026-01-01T00:00:00Z".to_string(),
        updated_at: "2026-01-01T00:00:00Z".to_string(),
    });

    // ActiveTodo + DoneTodo (auto-exit) + muted related_doc
    p.todos.push(mk_test_todo(
        "todo-active",
        "Implement worker",
        TodoStatus::InProgress,
        Some("crates/core"),
        None,
        vec!["docs/todo_plan.md", "crates/core/DESIGN.md"],
    ));
    p.todos.push(mk_test_todo(
        "todo-done",
        "Completed task",
        TodoStatus::Done,
        Some("crates/core"),
        None,
        vec!["docs/done_todo_plan.md"],
    ));

    // 1) Normal diff >= 40 lines on `worker.rs` (modify-only, no locked guardrail):
    // - CausalVein traverses cycle safely, hits `docs/engine_spec.md` and STOPS (NO `docs/vision.md`!)
    // - ActiveTodo emits `docs/todo_plan.md`, skips Done todo & muted `crates/core/DESIGN.md`
    // - ProximityDoc does NOT fire on plain modify-only edit
    let modify_changes = vec![GitAuditFileChange {
        path: "crates/core/src/worker.rs".to_string(),
        old_path: None,
        kind: GitFileKind::Modified,
        added_lines: vec![(1, "x".to_string()); 45],
        deleted_line_count: 0,
    }];
    let advs = detect_doc_drift(&p, &modify_changes);
    assert_eq!(advs.len(), 2);
    let vein_adv = advs
        .iter()
        .find(|a| a.doc_path == "docs/engine_spec.md")
        .expect("Stop-at-First-Doc must emit nearest spec doc");
    assert_eq!(vein_adv.source, DocDriftSource::CausalVein);
    assert_eq!(vein_adv.source_id.as_deref(), Some("vein-core"));
    assert!(!vein_adv.is_low_priority_reference);
    assert!(
        !advs.iter().any(|a| a.doc_path == "docs/vision.md"),
        "Stop-at-First-Doc must NOT spam top-level vision doc on normal diff"
    );
    let todo_adv = advs
        .iter()
        .find(|a| a.doc_path == "docs/todo_plan.md")
        .expect("ActiveTodo must emit related doc");
    assert_eq!(todo_adv.source, DocDriftSource::ActiveTodo);
    assert_eq!(todo_adv.link_id, "todo-active");
    assert!(!advs.iter().any(|a| a.doc_path == "docs/done_todo_plan.md"));
    assert!(!advs.iter().any(|a| a.doc_path == "crates/core/DESIGN.md"));
    assert!(!advs.iter().any(|a| a.doc_path == "crates/core/README.md"));

    // 2) Locked guardrail touch on `crates/core/src/engine.rs`:
    // - Primary `docs/engine_spec.md` (`is_low_priority_reference == false`)
    // - Folded root-doc reference `docs/vision.md` (`is_low_priority_reference == true`)
    // - ProximityDoc `crates/core/README.md` fires on locked guardrail touch; muted DESIGN.md still suppressed
    p.arch_guardrails.push(ArchGuardrail {
        id: "gr-core".to_string(),
        title: "Core Engine Lock".to_string(),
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
    let guardrail_changes = vec![GitAuditFileChange {
        path: "crates/core/src/engine.rs".to_string(),
        old_path: None,
        kind: GitFileKind::Modified,
        added_lines: vec![(1, "lock".to_string()); 3],
        deleted_line_count: 1,
    }];
    let advs_gr = detect_doc_drift(&p, &guardrail_changes);
    let root_ref = advs_gr
        .iter()
        .find(|a| a.doc_path == "docs/vision.md")
        .expect("Folded root-doc reference must fire on locked guardrail touch");
    assert_eq!(root_ref.source, DocDriftSource::CausalVein);
    assert!(root_ref.is_low_priority_reference);
    // Muting the folded root doc via NodeLink(sync_watch=Some(false)) suppresses the low-priority reference too
    p.node_links.push(mk_test_link(
        "lnk-mute-root-spec",
        "docs/vision.md",
        "crates/core/src/engine.rs",
        "mute-root",
        None,
        Some(false),
    ));
    let advs_gr_muted = detect_doc_drift(&p, &guardrail_changes);
    assert!(
        !advs_gr_muted
            .iter()
            .any(|a| a.doc_path == "docs/vision.md" && a.is_low_priority_reference),
        "Muted root doc must also suppress folded low-priority CausalVein reference"
    );
    p.node_links.pop();
    let prox_sub = advs_gr
        .iter()
        .find(|a| a.doc_path == "crates/core/README.md")
        .expect("Subdir ProximityDoc must fire on locked guardrail touch");
    assert_eq!(prox_sub.source, DocDriftSource::ProximityDoc);
    assert_eq!(prox_sub.link_id, "prox:crates/core/README.md");
    assert!(!advs_gr.iter().any(|a| a.doc_path == "crates/core/DESIGN.md"));

    // 3) ProximityDoc root README anti-spam vs subdir README:
    // Adding `src/new_top.rs` (1 dir below root, NO locked guardrail) must NOT trigger root `README.md`!
    let add_top = vec![GitAuditFileChange {
        path: "src/new_top.rs".to_string(),
        old_path: None,
        kind: GitFileKind::Added,
        added_lines: vec![(1, "pub fn top() {}".to_string())],
        deleted_line_count: 0,
    }];
    let advs_top = detect_doc_drift(&p, &add_top);
    assert!(
        !advs_top.iter().any(|a| a.doc_path.eq_ignore_ascii_case("README.md")),
        "Root README.md must NOT be spammed by normal file additions without locked guardrail"
    );
    // Touching a locked guardrail inside a subdirectory (1-hop `src/guarded.rs` or 2-hop `web/src/api.ts`)
    // must NOT spam root `README.md` via ProximityDoc (PR-05 Bug #2 fix).
    fs::create_dir_all(tmp.join("web/src")).unwrap();
    fs::write(tmp.join("web/src/api.ts"), "export const api = {};\n").unwrap();
    p.arch_guardrails.push(ArchGuardrail {
        id: "gr-top".to_string(),
        title: "Top Entry Lock".to_string(),
        why_it_matters: "test".to_string(),
        path: "src/guarded.rs".to_string(),
        symbols: vec!["guard".to_string()],
        scope: None,
        when_to_use: "test".to_string(),
        anti_pattern: "test".to_string(),
        forbidden_patterns: vec![],
        origin: GuardrailOrigin::HumanLocked,
        supersedes: vec![],
        created_at: "2026-01-01T00:00:00Z".to_string(),
        updated_at: "2026-01-01T00:00:00Z".to_string(),
    });
    p.arch_guardrails.push(ArchGuardrail {
        id: "gr-web-api".to_string(),
        title: "Web API Lock".to_string(),
        why_it_matters: "test".to_string(),
        path: "web/src/api.ts".to_string(),
        symbols: vec!["api".to_string()],
        scope: None,
        when_to_use: "test".to_string(),
        anti_pattern: "test".to_string(),
        forbidden_patterns: vec![],
        origin: GuardrailOrigin::HumanLocked,
        supersedes: vec![],
        created_at: "2026-01-01T00:00:00Z".to_string(),
        updated_at: "2026-01-01T00:00:00Z".to_string(),
    });
    let touch_top_guard = vec![
        GitAuditFileChange {
            path: "src/guarded.rs".to_string(),
            old_path: None,
            kind: GitFileKind::Modified,
            added_lines: vec![(1, "pub fn guard() { /* edited */ }".to_string())],
            deleted_line_count: 0,
        },
        GitAuditFileChange {
            path: "web/src/api.ts".to_string(),
            old_path: None,
            kind: GitFileKind::Modified,
            added_lines: vec![(1, "export const api = { v: 2 };".to_string())],
            deleted_line_count: 0,
        },
    ];
    let advs_root_readme = detect_doc_drift(&p, &touch_top_guard);
    assert!(
        !advs_root_readme
            .iter()
            .any(|a| a.doc_path.eq_ignore_ascii_case("README.md")
                && a.source == DocDriftSource::ProximityDoc),
        "Root README.md must NOT fire via 1-2 hop ProximityDoc on single-file guardrail edits"
    );
    // Touching a root-level (0-hop) locked guardrail DOES still trigger root `README.md`
    fs::write(tmp.join("root_entry.rs"), "pub fn entry() {}\n").unwrap();
    p.arch_guardrails.push(ArchGuardrail {
        id: "gr-root-entry".to_string(),
        title: "Root Entry".to_string(),
        why_it_matters: "test".to_string(),
        path: "root_entry.rs".to_string(),
        symbols: vec!["entry".to_string()],
        scope: None,
        when_to_use: "test".to_string(),
        anti_pattern: "test".to_string(),
        forbidden_patterns: vec![],
        origin: GuardrailOrigin::HumanLocked,
        supersedes: vec![],
        created_at: "2026-01-01T00:00:00Z".to_string(),
        updated_at: "2026-01-01T00:00:00Z".to_string(),
    });
    let touch_root_file = vec![GitAuditFileChange {
        path: "root_entry.rs".to_string(),
        old_path: None,
        kind: GitFileKind::Modified,
        added_lines: vec![(1, "pub fn entry() { /* updated */ }".to_string())],
        deleted_line_count: 0,
    }];
    let advs_root_0hop = detect_doc_drift(&p, &touch_root_file);
    assert!(advs_root_0hop
        .iter()
        .any(|a| a.doc_path.eq_ignore_ascii_case("README.md")
            && a.source == DocDriftSource::ProximityDoc));

    // `.ambervein/` metadata additions must NEVER trigger doc drift (PR-05 Bug #1 fix)
    fs::write(tmp.join("ARCHITECTURE.md"), "# Architecture\n").unwrap();
    let meta_changes = vec![GitAuditFileChange {
        path: ".ambervein/project.json".to_string(),
        old_path: None,
        kind: GitFileKind::Added,
        added_lines: vec![(1, "{}".to_string()); 60],
        deleted_line_count: 0,
    }];
    assert!(
        detect_doc_drift(&p, &meta_changes).is_empty(),
        ".ambervein/ metadata changes must be completely ignored by doc-drift radar"
    );

    // 4) Cross-layer 4-source priority dedup on `crates/alpha/README.md`:
    // Rank 0 (CausalVein primary) > Rank 1 (NodeLink) > Rank 2 (ActiveTodo) > Rank 3 (ProximityDoc) > Rank 4 (CausalVein folded)
    let alpha_change = vec![GitAuditFileChange {
        path: "crates/alpha/src/mod_a.rs".to_string(),
        old_path: None,
        kind: GitFileKind::Added,
        added_lines: vec![(1, "pub fn a() {}".to_string())],
        deleted_line_count: 0,
    }];
    p.arch_guardrails.push(ArchGuardrail {
        id: "gr-alpha".to_string(),
        title: "Alpha Lock".to_string(),
        why_it_matters: "test".to_string(),
        path: "crates/alpha/src/mod_a.rs".to_string(),
        symbols: vec!["a".to_string()],
        scope: None,
        when_to_use: "test".to_string(),
        anti_pattern: "test".to_string(),
        forbidden_patterns: vec![],
        origin: GuardrailOrigin::HumanLocked,
        supersedes: vec![],
        created_at: "2026-01-01T00:00:00Z".to_string(),
        updated_at: "2026-01-01T00:00:00Z".to_string(),
    });
    p.causal_veins.push(CausalVein {
        id: "vein-alpha-primary".to_string(),
        title: "Alpha Primary".to_string(),
        title_alias: None,
        rationale: String::new(),
        rationale_alias: None,
        layout: VeinLayout::Logic,
        perspective: None,
        spine: vec![
            mk_test_vein_node("crates/alpha/README.md", vec![]),
            mk_test_vein_node("crates/alpha/src/mod_a.rs", vec![]),
        ],
        cross_links: vec![],
        color: None,
        pin_to_ide_rules: true,
        created_at: "2026-01-01T00:00:00Z".to_string(),
        updated_at: "2026-01-01T00:00:00Z".to_string(),
    });
    p.node_links.push(mk_test_link(
        "lnk-alpha",
        "crates/alpha/README.md",
        "crates/alpha",
        "guides",
        None,
        None,
    ));
    p.todos.push(mk_test_todo(
        "todo-alpha",
        "Alpha work",
        TodoStatus::InProgress,
        Some("crates/alpha"),
        None,
        vec!["crates/alpha/README.md"],
    ));

    // All 4 present -> CausalVein primary (rank 0) wins
    let d0 = detect_doc_drift(&p, &alpha_change);
    let alpha_hits: Vec<_> = d0
        .iter()
        .filter(|a| a.doc_path == "crates/alpha/README.md")
        .collect();
    assert_eq!(alpha_hits.len(), 1);
    assert_eq!(alpha_hits[0].source, DocDriftSource::CausalVein);
    assert!(!alpha_hits[0].is_low_priority_reference);

    // Remove primary vein -> NodeLink (rank 1) wins
    p.causal_veins.retain(|v| v.id != "vein-alpha-primary");
    let d1 = detect_doc_drift(&p, &alpha_change);
    let w1 = d1
        .iter()
        .find(|a| a.doc_path == "crates/alpha/README.md")
        .unwrap();
    assert_eq!(w1.source, DocDriftSource::NodeLink);

    // Remove NodeLink -> ActiveTodo (rank 2) wins
    p.node_links.retain(|l| l.id != "lnk-alpha");
    let d2 = detect_doc_drift(&p, &alpha_change);
    let w2 = d2
        .iter()
        .find(|a| a.doc_path == "crates/alpha/README.md")
        .unwrap();
    assert_eq!(w2.source, DocDriftSource::ActiveTodo);

    // Complete ActiveTodo + add folded low-priority vein (`crates/alpha/README.md -> docs/alpha_mid.md -> crates/alpha/src/mod_a.rs`):
    // ProximityDoc (rank 3) MUST beat folded low-priority CausalVein (rank 4)!
    p.todos
        .iter_mut()
        .find(|t| t.id == "todo-alpha")
        .unwrap()
        .status = TodoStatus::Done;
    p.causal_veins.push(CausalVein {
        id: "vein-alpha-folded".to_string(),
        title: "Alpha Folded".to_string(),
        title_alias: None,
        rationale: String::new(),
        rationale_alias: None,
        layout: VeinLayout::Logic,
        perspective: None,
        spine: vec![
            mk_test_vein_node("crates/alpha/README.md", vec![]),
            mk_test_vein_node("docs/alpha_mid.md", vec![]),
            mk_test_vein_node("crates/alpha/src/mod_a.rs", vec![]),
        ],
        cross_links: vec![],
        color: None,
        pin_to_ide_rules: true,
        created_at: "2026-01-01T00:00:00Z".to_string(),
        updated_at: "2026-01-01T00:00:00Z".to_string(),
    });
    let d3 = detect_doc_drift(&p, &alpha_change);
    let w3 = d3
        .iter()
        .find(|a| a.doc_path == "crates/alpha/README.md")
        .unwrap();
    assert_eq!(w3.source, DocDriftSource::ProximityDoc);
    assert!(!w3.is_low_priority_reference);

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn phase_c_link_review_hints_for_todo_done_and_stage_done() {
    let tmp = std::env::temp_dir().join(format!("ambervein_phasec_{}", Uuid::new_v4()));
    fs::create_dir_all(tmp.join("docs/proposals")).unwrap();
    fs::create_dir_all(tmp.join("crates/core/src")).unwrap();
    fs::create_dir_all(tmp.join("crates/big_mod")).unwrap();
    fs::create_dir_all(tmp.join("web/src")).unwrap();

    fs::write(tmp.join("README.md"), "# Root\n").unwrap();
    fs::write(tmp.join("docs/arch.md"), "# Architecture\n").unwrap();
    fs::write(tmp.join("docs/hidden_spec.md"), "# Hidden\n").unwrap();
    fs::write(tmp.join("docs/proposals/phase1_plan.md"), "# Phase 1 Plan\n").unwrap();
    fs::write(tmp.join("crates/core/src/engine.rs"), "pub fn run() {}\n").unwrap();
    fs::write(tmp.join("web/src/app.tsx"), "export const App = () => null;\n").unwrap();
    for i in 0..30 {
        fs::write(
            tmp.join(format!("crates/big_mod/f{}.rs", i)),
            format!("pub fn f{}() {{}}\n", i),
        )
        .unwrap();
    }

    let mut p = mk_test_project(&tmp);
    p.hidden_nodes.push("docs/hidden_spec.md".to_string());

    p.node_links.push(mk_test_link(
        "lnk-dead",
        "docs/missing.md",
        "crates/core/src/engine.rs",
        "guides",
        None,
        None,
    ));
    p.node_links.push(mk_test_link(
        "lnk-hidden",
        "docs/hidden_spec.md",
        "crates/core/src/engine.rs",
        "guides",
        None,
        None,
    ));
    p.node_links.push(mk_test_link(
        "lnk-temp",
        "docs/arch.md",
        "crates/core/src/engine.rs",
        "待迁移 / WIP",
        None,
        None,
    ));
    p.node_links.push(mk_test_link(
        "lnk-coarse-top",
        "docs/arch.md",
        "crates",
        "guides",
        None,
        None,
    ));
    p.node_links.push(mk_test_link(
        "lnk-coarse-30",
        "docs/arch.md",
        "crates/big_mod",
        "guides",
        None,
        None,
    ));
    p.node_links.push(mk_test_link(
        "lnk-root-readme",
        "README.md",
        "crates/core",
        "overview",
        None,
        None,
    ));
    p.node_links.push(mk_test_link(
        "lnk-plan-doc",
        "docs/proposals/phase1_plan.md",
        "crates/core/src/engine.rs",
        "spec",
        None,
        None,
    ));
    p.node_links.push(mk_test_link(
        "lnk-stable",
        "docs/arch.md",
        "crates/core/src/engine.rs",
        "template spec", // "template" must NOT falsely trigger "temp" Delete!
        None,
        None,
    ));
    let mut converge_link = mk_test_link(
        "lnk-converge",
        "docs/arch.md",
        "crates/core/src/engine.rs",
        "milestone",
        None,
        None,
    );
    converge_link.kind = Some(LinkKind::Converge);
    p.node_links.push(converge_link);
    p.node_links.push(mk_test_link(
        "lnk-web",
        "docs/arch.md",
        "web/src/app.tsx",
        "ui spec",
        None,
        None,
    ));

    let links_before = p.node_links.len();
    let todo = mk_test_todo(
        "todo-core",
        "Finish core engine",
        TodoStatus::Done,
        Some("crates/core/src/engine.rs"),
        Some("stage-1"),
        vec![],
    );
    let todo_hints = evaluate_todo_done_link_hints(&p, &todo);
    assert_eq!(p.node_links.len(), links_before, "Must never mutate links");

    let find_rec = |hints: &[LinkReviewHint], id: &str| {
        hints
            .iter()
            .find(|h| h.link_id == id)
            .map(|h| h.recommended_action)
    };
    assert_eq!(find_rec(&todo_hints, "lnk-dead"), Some(LinkReviewRecommendation::Delete));
    assert_eq!(find_rec(&todo_hints, "lnk-hidden"), Some(LinkReviewRecommendation::Delete));
    assert_eq!(find_rec(&todo_hints, "lnk-temp"), Some(LinkReviewRecommendation::Delete));
    assert_eq!(find_rec(&todo_hints, "lnk-coarse-top"), Some(LinkReviewRecommendation::Mute));
    assert_eq!(find_rec(&todo_hints, "lnk-root-readme"), Some(LinkReviewRecommendation::Mute));
    assert_eq!(find_rec(&todo_hints, "lnk-plan-doc"), Some(LinkReviewRecommendation::Mute));
    assert_eq!(find_rec(&todo_hints, "lnk-stable"), Some(LinkReviewRecommendation::KeepAuto));
    assert_eq!(find_rec(&todo_hints, "lnk-converge"), None);
    assert_eq!(find_rec(&todo_hints, "lnk-web"), None);

    // Stage done check: binds `crates/big_mod` via `node_stage_links` and `web/src/app.tsx` via stage todo
    p.node_stage_links
        .insert("crates/big_mod".to_string(), "stage-2".to_string());
    p.todos.push(mk_test_todo(
        "todo-web",
        "Finish web UI",
        TodoStatus::Done,
        Some("web/src/app.tsx"),
        Some("stage-2"),
        vec![],
    ));
    let stage_hints = evaluate_stage_done_link_hints(&p, "stage-2");
    assert_eq!(find_rec(&stage_hints, "lnk-coarse-30"), Some(LinkReviewRecommendation::Mute));
    assert_eq!(find_rec(&stage_hints, "lnk-web"), Some(LinkReviewRecommendation::KeepAuto));
    assert_eq!(find_rec(&stage_hints, "lnk-stable"), None);

    let _ = fs::remove_dir_all(&tmp);
}

