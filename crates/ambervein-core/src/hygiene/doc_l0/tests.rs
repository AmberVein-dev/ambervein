use super::*;
use crate::git_ops::{GitAuditFileChange, GitFileKind};
use crate::guardrails_audit::audit_project_guardrails;
use crate::hygiene::audit_project_hygiene;
use crate::models::{
    DocL0Fact, DocL0FactKind, DocTruthTier, GuardrailAuditTarget, IdeSyncConfig, NodeLink, Project,
    ReviewDecision, ReviewLifecycle, ReviewRecord, TodoItem, TodoPriority, TodoStatus,
};
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use uuid::Uuid;

fn mk_project(root: &Path) -> Project {
    Project {
        id: "doc_l0_test".to_string(),
        name: "DocL0Test".to_string(),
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

fn mk_todo(
    id: &str,
    status: TodoStatus,
    context: Option<&str>,
    review_id: Option<&str>,
    commit: Option<&str>,
) -> TodoItem {
    TodoItem {
        id: id.to_string(),
        title: id.to_string(),
        node_path: None,
        stage_id: None,
        status,
        priority: TodoPriority::Medium,
        assignee: "AI".to_string(),
        start_date: None,
        due_date: None,
        tags: vec![],
        context: context.map(String::from),
        review_id: review_id.map(String::from),
        commit_hash: commit.map(String::from),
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
    }
}

#[test]
fn full_l0_detects_broken_paths_and_all_done_todos_while_filtering_noise() {
    let tmp = std::env::temp_dir().join(format!("ambervein_doc_l0_full_{}", Uuid::new_v4()));
    fs::create_dir_all(tmp.join("src")).unwrap();
    fs::create_dir_all(tmp.join("overnight_reports")).unwrap();
    fs::write(tmp.join("src/live.rs"), "pub fn ok() {}\n").unwrap();
    fs::write(
        tmp.join("overnight_reports/old.md"),
        "# Old\nBroken `src/ghost_archive.rs`\n",
    )
    .unwrap();
    fs::write(
        tmp.join("SPEC.md"),
        "> **核心诊断**：Historical preamble `src/preamble_old.rs` is ignored.\r\n\
         \r\n\
         # System Spec\r\n\
         \r\n\
         ## 1. Architecture\r\n\
         See [live](src/live.rs) and [missing](src/deleted.rs).\r\n\
         Inline example `[doc](src/inline_code_example.rs)` and `honojs/hono`, `keep/reject`, `tools/list`, `.agents/rules/ambervein-guardrails.md` are ignored.\r\n\
         Strong backtick ref `src/missing_mod.rs#run` is caught.\r\n\
         ```rust\r\n\
         # not a heading\r\n\
         // `src/in_fence_missing.rs`\r\n\
         // <!-- ambervein:doc-tier=archive -->\r\n\
         ```\r\n\
         Inline triple-backtick ```inline``` must not swallow lines.\r\n\
         \r\n\
         ## 2. Historical Background\r\n\
         Legacy path `src/historical_gone.rs` must be exempted.\r\n\
         \r\n\
         ## 3. Custom Archived Override\r\n\
         <!-- ambervein:doc-tier=archive -->\r\n\
         Archived override `src/archived_override.rs` must be exempted.\r\n\
         \r\n\
         ## 4. Roadmap Progress\r\n\
         - [ ] Finish core refactor (`TODO-11111111`)\r\n\
         - [x] Already checked (`todo-11111111`)\r\n\
         | Done | `todo-11111111` |\r\n\
         - [ ] Sub-id `todo-11111111-sub` must not match\r\n\
         - [ ] Mixed done+active (`todo-11111111`, `todo-22222222`)\r\n\
         - [ ] Conflicted C3 done todo (`todo-33333333`)\r\n\
         - [ ] Conflicted C2 done todo (`todo-44444444`)\r\n",
    )
    .unwrap();

    // Multi-heading managed guardrail block in CLAUDE.md must be completely skipped across headings!
    fs::write(
        tmp.join("CLAUDE.md"),
        "# Project Rules\n\
         <!-- ambervein:guardrails:start v1 -->\n\
         ## AmberVein Architecture Guardrails\n\
         - `src/managed_block_deleted.rs`\n\
         ### Core Causal Veins\n\
         - `src/managed_sub_heading_deleted.rs`\n\
         <!-- ambervein:guardrails:end -->\n\
         ## Hand-written Section\n\
         See `src/live.rs`.\n",
    )
    .unwrap();

    let mut p = mk_project(&tmp);
    p.todos
        .push(mk_todo("todo-11111111", TodoStatus::Done, None, None, None));
    p.todos.push(mk_todo(
        "todo-22222222",
        TodoStatus::InProgress,
        None,
        None,
        None,
    ));
    p.todos.push(mk_todo(
        "todo-33333333",
        TodoStatus::Done,
        Some("Follow-up tracked in todo-22222222"),
        None,
        None,
    ));
    p.todos.push(mk_todo(
        "todo-44444444",
        TodoStatus::Done,
        None,
        Some("rev-aaaa1111"),
        Some("abcdef1"),
    ));
    p.todos.push(mk_todo(
        "todo-55555555",
        TodoStatus::Todo,
        None,
        Some("rev-aaaa1111"),
        None,
    ));
    p.reviews.push(ReviewRecord {
        id: "rev-aaaa1111".to_string(),
        title: "Delivery".to_string(),
        category: Some("feat".to_string()),
        lifecycle: ReviewLifecycle::Final,
        decision: ReviewDecision::Approved,
        conclusion: "Delivered todo-44444444".to_string(),
        node_path: Some("SPEC.md".to_string()),
        stage_id: None,
        commit_hash: Some("abcdef123456".to_string()),
        participants: vec![],
        tags: vec![],
        created_at: "2026-01-01T00:00:00Z".to_string(),
        updated_at: Some("2026-01-01T00:00:00Z".to_string()),
    });

    let facts = collect_doc_l0_facts_full(&p);
    let broken: Vec<&DocL0Fact> = facts
        .iter()
        .filter(|f| f.kind == DocL0FactKind::BrokenPathRef)
        .collect();
    assert_eq!(
        broken.len(),
        2,
        "Expected exactly 2 broken path refs (managed blocks & overrides skipped): {:?}",
        broken
    );
    assert_eq!(broken[0].target, "src/deleted.rs");
    assert_eq!(broken[0].section.truth_tier, DocTruthTier::Normative);
    assert_eq!(broken[0].section.heading, "## 1. Architecture");
    assert_eq!(broken[1].target, "src/missing_mod.rs");

    let done_refs: Vec<&DocL0Fact> = facts
        .iter()
        .filter(|f| f.kind == DocL0FactKind::AllDoneTodoRef)
        .collect();
    assert_eq!(
        done_refs.len(),
        1,
        "Expected uppercase TODO-11111111 caught and table/checked/conflicted skipped: {:?}",
        done_refs
    );
    assert_eq!(done_refs[0].target, "todo-11111111");
    assert_eq!(done_refs[0].section.truth_tier, DocTruthTier::Progress);

    // Integration check: `audit_project_hygiene` attaches `doc_l0_facts` without polluting `summary.total_issues`
    let hygiene_report = audit_project_hygiene(&p);
    assert_eq!(hygiene_report.summary.total_issues, 0);
    assert_eq!(hygiene_report.doc_l0_facts.len(), 3);

    // Managed block headings must not appear in section_coords for CLAUDE.md
    let claude_coords = resolve_doc_section_coords(
        &p,
        "CLAUDE.md",
        &["src/managed_block_deleted.rs".to_string()],
        3,
    );
    assert!(claude_coords
        .iter()
        .all(|c| !c.heading.contains("AmberVein Architecture Guardrails")));

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn delta_l0_enforces_path_boundaries_relative_links_and_git_audit_integration() {
    let tmp = std::env::temp_dir().join(format!("ambervein_doc_l0_delta_{}", Uuid::new_v4()));
    fs::create_dir_all(tmp.join("src")).unwrap();
    fs::create_dir_all(tmp.join("docs")).unwrap();
    fs::write(tmp.join("src/new_engine.rs"), "pub fn run() {}\n").unwrap();
    fs::write(
        tmp.join("README.md"),
        "# Demo\n\
         ## Engine\n\
         Uses `web/src/api.ts`, `src/api.tsx`, and old untouched `src/ancient_missing.rs`.\n",
    )
    .unwrap();
    fs::write(
        tmp.join("docs/guide.md"),
        "# Guide\n\
         ## Core\n\
         See [Engine](../src/old_engine.rs#run).\n",
    )
    .unwrap();

    let mut p = mk_project(&tmp);
    p.node_links.push(NodeLink {
        id: "lnk-guide".to_string(),
        from_path: "docs/guide.md".to_string(),
        to_path: "src/new_engine.rs".to_string(),
        label: "spec".to_string(),
        note: None,
        color: None,
        from_port: None,
        to_port: None,
        kind: None,
        flow_state: None,
        sync_watch: None,
        created_at: "2026-01-01T00:00:00Z".to_string(),
    });

    // Metadata & Cursor vein self-compiled changes ignored (including Windows backslash/mixed case)
    assert!(is_ignored_drift_change_path(".AmberVein\\sub\\meta.json"));
    assert!(is_ignored_drift_change_path(
        ".cursor/rules/ambervein-vein-1234.mdc"
    ));
    let meta_only = vec![GitAuditFileChange {
        path: ".AmberVein\\veins.json".to_string(),
        old_path: None,
        kind: GitFileKind::Modified,
        added_lines: vec![(1, "{}".to_string())],
        deleted_line_count: 0,
    }];
    assert!(collect_doc_l0_facts_delta(&p, &meta_only).is_empty());

    // Deleting `src/api.ts` must NOT false-positive on `web/src/api.ts` or `src/api.tsx`
    // Renaming `src/old_engine.rs` -> `src/new_engine.rs` MUST catch `../src/old_engine.rs` in `docs/guide.md`
    let delta_changes = vec![
        GitAuditFileChange {
            path: "src/api.ts".to_string(),
            old_path: None,
            kind: GitFileKind::Deleted,
            added_lines: vec![],
            deleted_line_count: 5,
        },
        GitAuditFileChange {
            path: "src/new_engine.rs".to_string(),
            old_path: Some("src/old_engine.rs".to_string()),
            kind: GitFileKind::Renamed,
            added_lines: vec![],
            deleted_line_count: 0,
        },
    ];
    let facts = collect_doc_l0_facts_delta(&p, &delta_changes);
    assert_eq!(facts.len(), 1, "Unexpected delta facts: {:?}", facts);
    assert_eq!(facts[0].kind, DocL0FactKind::BrokenPathRef);
    assert_eq!(facts[0].section.doc_path, "docs/guide.md");
    assert_eq!(facts[0].target, "src/old_engine.rs");
    assert!(facts[0].detail.contains("src/new_engine.rs"));

    // Non-blocking audit integration on a real git repo
    use crate::git_ops::test_run_git_helper as run_git;
    run_git(&tmp, &["init", "-q"]);
    run_git(&tmp, &["config", "user.email", "test@example.com"]);
    run_git(&tmp, &["config", "user.name", "Test"]);
    fs::write(tmp.join("src/old_engine.rs"), "pub fn old() {}\n").unwrap();
    run_git(&tmp, &["add", "."]);
    run_git(&tmp, &["commit", "-q", "-m", "init"]);
    fs::remove_file(tmp.join("src/old_engine.rs")).unwrap();

    let audit_report = audit_project_guardrails(&p, GuardrailAuditTarget::Workspace, None).unwrap();
    assert!(audit_report.summary.passed);
    assert_eq!(audit_report.summary.blocking_count, 0);
    assert!(audit_report
        .doc_l0_facts
        .iter()
        .any(|f| f.kind == DocL0FactKind::BrokenPathRef && f.target == "src/old_engine.rs"));

    let _ = fs::remove_dir_all(&tmp);
}
