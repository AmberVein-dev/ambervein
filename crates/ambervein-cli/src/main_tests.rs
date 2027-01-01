use crate::cli_args::Cli;
use crate::hook_fast::{
    build_default_hook_seen_path, parse_fast_hook_stdin_args, parse_hook_stdin_payload,
    parse_hook_stdin_payload_full, run_hook_neural_match, run_hook_stdin_match,
};
use crate::neural_cmd::execute_vein_match;
use crate::parsers::{format_todo_handoff_human, parse_cli_pin};
use ambervein_core::{
    absolutize_store_path, build_neural_seen_path, AddCausalVeinInput, AddGuardrailInput,
    CausalVeinNode, ChangeActor, ProjectStore, SliceToolMode, TodoEvidenceItem, TodoEvidenceKind,
    TodoPriority, TodoReviewExtensions, TodoVerificationItem, VeinLayout, VerificationStatus,
    DEFAULT_COS_MIN_BP,
};
use clap::Parser;

#[test]
fn vein_match_session_seen_file_dedup_and_max_chars_truncation() {
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let base = std::env::temp_dir().join(format!("ambervein_cli_vein_match_{}", ts));
    let repo = base.join("repo");
    std::fs::create_dir_all(repo.join("docs")).unwrap();
    std::fs::create_dir_all(repo.join("src")).unwrap();
    std::fs::write(repo.join("docs/spec.md"), "# Spec\n").unwrap();
    std::fs::write(repo.join("src/engine.rs"), "pub fn run() {}\n").unwrap();
    std::fs::write(repo.join("src/ui.rs"), "pub fn view() {}\n").unwrap();

    let store = ProjectStore::open(base.join("store.json")).unwrap();
    let proj = store
        .create_project(
            "VeinMatchCLI".to_string(),
            repo.to_string_lossy().to_string(),
            "software_dev".to_string(),
            String::new(),
        )
        .unwrap();

    let v1 = store
        .add_causal_vein(
            &proj.id,
            AddCausalVeinInput {
                title: "Spec To Engine Pipeline".to_string(),
                title_alias: None,
                rationale: "Detailed architectural rationale explaining why spec drives engine state transitions cleanly.".to_string(),
                rationale_alias: None,
                layout: VeinLayout::Logic,
                perspective: None,
                spine: vec![
                    CausalVeinNode {
                        id: None,
                        path: "docs/spec.md".to_string(),
                        symbol: None,
                        label: Some("Core Spec".to_string()),
                        relation: None,
                        relation_alias: None,
                        note: Some("Authoritative specification".to_string()),
                        note_alias: None,
                        side: None,
                        branches: vec![],
                    },
                    CausalVeinNode {
                        id: None,
                        path: "src/engine.rs".to_string(),
                        symbol: None,
                        label: Some("Engine".to_string()),
                        relation: Some("implements".to_string()),
                        relation_alias: None,
                        note: Some("Executes domain rules".to_string()),
                        note_alias: None,
                        side: None,
                        branches: vec![],
                    },
                ],
                cross_links: vec![],
                color: None,
                pin_to_ide_rules: true,
            },
            ChangeActor::Agent,
        )
        .unwrap();

    let v2 = store
        .add_causal_vein(
            &proj.id,
            AddCausalVeinInput {
                title: "Engine To UI Flow".to_string(),
                title_alias: None,
                rationale: "Connects engine output to UI rendering layer.".to_string(),
                rationale_alias: None,
                layout: VeinLayout::HorizontalAxis,
                perspective: None,
                spine: vec![
                    CausalVeinNode {
                        id: None,
                        path: "src/engine.rs".to_string(),
                        symbol: None,
                        label: None,
                        relation: None,
                        relation_alias: None,
                        note: None,
                        note_alias: None,
                        side: None,
                        branches: vec![],
                    },
                    CausalVeinNode {
                        id: None,
                        path: "src/ui.rs".to_string(),
                        symbol: None,
                        label: None,
                        relation: Some("renders".to_string()),
                        relation_alias: None,
                        note: None,
                        note_alias: None,
                        side: None,
                        branches: vec![],
                    },
                ],
                cross_links: vec![],
                color: None,
                pin_to_ide_rules: true,
            },
            ChangeActor::Agent,
        )
        .unwrap();

    let seen_file = base.join("nested").join("session.seen");

    // 1. First match on `docs/spec.md` matches v1 only and writes v1.id to seen_file
    let first =
        execute_vein_match(&store, &proj.id, "docs/spec.md", Some(&seen_file), 2400).unwrap();
    assert_eq!(first.matched_count, 1);
    assert_eq!(first.matches[0].vein_id, v1.id);
    assert!(first.card_markdown.contains(&v1.id));
    assert!(seen_file.is_file());

    // 2. Repeating match on `docs/spec.md` with same seen_file suppresses v1 completely (empty card)
    let repeat =
        execute_vein_match(&store, &proj.id, "docs/spec.md", Some(&seen_file), 2400).unwrap();
    assert_eq!(repeat.matched_count, 0);
    assert!(repeat.matches.is_empty());
    assert!(repeat.card_markdown.is_empty());

    // 3. Matching `src/engine.rs` (covered by both v1 and v2) filters out already-seen v1, returning only v2
    let second =
        execute_vein_match(&store, &proj.id, "src/engine.rs", Some(&seen_file), 2400).unwrap();
    assert_eq!(second.matched_count, 1);
    assert_eq!(second.matches[0].vein_id, v2.id);
    assert!(second.card_markdown.contains(&v2.id));
    assert!(!second.card_markdown.contains(&v1.id));

    // 4. Repeating match on `src/engine.rs` now returns 0 unseen matches
    let third =
        execute_vein_match(&store, &proj.id, "src/engine.rs", Some(&seen_file), 2400).unwrap();
    assert_eq!(third.matched_count, 0);
    assert!(third.card_markdown.is_empty());

    // 5. Without seen_file, `--max-chars` truncates card cleanly preserving UTF-8 boundaries
    let truncated = execute_vein_match(&store, &proj.id, "src/engine.rs", None, 90).unwrap();
    assert_eq!(truncated.matched_count, 2);
    assert!(truncated.card_markdown.chars().count() <= 90);
    assert!(truncated.card_markdown.ends_with("… (truncated)"));

    // 6. Verify clap parses vein match positional, --path, and todo --related-doc flags cleanly
    let parsed_match_flag = Cli::try_parse_from([
        "ambervein-cli",
        "vein",
        "match",
        "demo",
        "--path",
        "src/engine.rs",
        "--seen-file",
        "s.seen",
        "--max-chars",
        "500",
    ]);
    assert!(parsed_match_flag.is_ok());
    let parsed_match_pos =
        Cli::try_parse_from(["ambervein-cli", "vein", "match", "demo", "src/engine.rs"]);
    assert!(parsed_match_pos.is_ok());
    let parsed_match_hook = Cli::try_parse_from([
        "ambervein-cli",
        "vein",
        "match",
        "demo",
        "--hook-stdin",
        "--max-chars",
        "2400",
    ]);
    assert!(parsed_match_hook.is_ok());
    // `--hook-stdin` must reject conflicting explicit `--path`
    let parsed_match_conflict = Cli::try_parse_from([
        "ambervein-cli",
        "vein",
        "match",
        "demo",
        "--hook-stdin",
        "--path",
        "src/engine.rs",
    ]);
    assert!(parsed_match_conflict.is_err());

    // Verify zero-jq --hook-stdin JSON payload parsing, empty file_path fallback & session_id sanitization/truncation
    let (hp, sid) = parse_hook_stdin_payload(
        r#"{"session_id":"sess_01-ABC","tool_input":{"file_path":"src/engine.rs"}}"#,
    )
    .expect("valid PreToolUse payload must parse");
    assert_eq!(hp, "src/engine.rs");
    assert_eq!(sid, "sess_01-ABC");

    let (hp_fb, _) = parse_hook_stdin_payload(
        r#"{"session_id":"s2","tool_input":{"file_path":"   ","path":"docs/spec.md"}}"#,
    )
    .expect("blank file_path must fall back to tool_input.path");
    assert_eq!(hp_fb, "docs/spec.md");

    // Multi-host stdin JSON shapes (e.g. Gemini CLI / Cursor / Antigravity / generic)
    let (hp_alt, sid_alt) = parse_hook_stdin_payload(
        r#"{"conversationId":"conv_99","arguments":{"file_path":"src/engine.rs"}}"#,
    )
    .expect("arguments.file_path + conversationId must parse");
    assert_eq!(hp_alt, "src/engine.rs");
    assert_eq!(sid_alt, "conv_99");

    let (hp_top, sid_top) = parse_hook_stdin_payload(
        r#"{"sessionId":"s_top","target_file":"src/ui.tsx"}"#,
    )
    .expect("top-level target_file + sessionId must parse");
    assert_eq!(hp_top, "src/ui.tsx");
    assert_eq!(sid_top, "s_top");

    let long_sid = "a".repeat(90);
    let (_, sid_trunc) = parse_hook_stdin_payload(&format!(
        r#"{{"session_id":"{}","tool_input":{{"file_path":"src/engine.rs"}}}}"#,
        long_sid
    ))
    .expect("long session_id must truncate to 64 chars");
    assert_eq!(sid_trunc.len(), 64);

    let (hp2, sid2) = parse_hook_stdin_payload(
        r#"{"session_id":"../../etc/passwd!@#","tool_input":{"path":"docs/spec.md"}}"#,
    )
    .expect("fallback tool_input.path must parse");
    assert_eq!(hp2, "docs/spec.md");
    assert_eq!(sid2, "etcpasswd");
    assert!(!sid2.contains(".."));
    assert!(!sid2.contains('/'));

    let (_, sid_default) = parse_hook_stdin_payload(
        r#"{"session_id":"///...","tool_input":{"file_path":"src/engine.rs"}}"#,
    )
    .expect("empty sanitized sid must fall back to default");
    assert_eq!(sid_default, "default");
    assert!(parse_hook_stdin_payload(r#"{"tool_input":{}}"#).is_none());
    assert!(parse_hook_stdin_payload("not-json").is_none());

    // End-to-end verification of `run_hook_stdin_match` (stdin -> L2 output -> session dedup -> non-blocking error fallback)
    let e2e_store_path = store.store_path().to_path_buf();
    let e2e_sid = format!("e2e_{}", std::process::id());
    let e2e_seen = build_default_hook_seen_path(&e2e_store_path, &proj.name, &e2e_sid);
    let _ = std::fs::remove_file(&e2e_seen);
    let _ = std::fs::remove_file(format!("{}.lock", e2e_seen.display()));

    let e2e_payload = format!(
        r#"{{"session_id":"{}","tool_input":{{"file_path":"{}"}}}}"#,
        e2e_sid,
        repo.join("src/engine.rs")
            .to_string_lossy()
            .replace('\\', "\\\\")
    );

    // UTF-8 BOM prefix (Windows PowerShell pipe) and tool_name extraction
    let bom_payload = "\u{feff}{\"session_id\":\"bom_1\",\"tool_name\":\"Edit\",\"tool_input\":{\"file_path\":\"src/engine.rs\"}}";
    let bom_parsed = parse_hook_stdin_payload_full(bom_payload).expect("BOM payload must parse");
    assert_eq!(bom_parsed.target_path, "src/engine.rs");
    assert_eq!(bom_parsed.session_id, "bom_1");
    assert_eq!(bom_parsed.tool_mode, SliceToolMode::Edit);

    let first_out = run_hook_stdin_match(
        &e2e_store_path,
        &proj.name,
        &e2e_payload,
        None,
        2400,
        SliceToolMode::Auto,
        DEFAULT_COS_MIN_BP,
        false,
    )
    .expect("first --hook-stdin must succeed")
    .expect("first --hook-stdin must emit @AV-SLICE v1");
    assert!(first_out.starts_with("@AV-SLICE v1 seed=src/engine.rs hash="));
    assert!(first_out.contains(&v1.id));
    assert!(first_out.contains(&v2.id));

    let second_out = run_hook_stdin_match(
        &e2e_store_path,
        &proj.name,
        &e2e_payload,
        None,
        2400,
        SliceToolMode::Auto,
        DEFAULT_COS_MIN_BP,
        false,
    )
    .expect("second --hook-stdin must succeed");
    assert!(
        second_out.is_none(),
        "second --hook-stdin in same session must Pre-Store short-circuit to None"
    );

    // Read mode NEVER writes `f:w:`, so a subsequent Edit on the same file proceeds
    let rw_seen = base.join("rw.seen");
    let read_out = run_hook_neural_match(
        &e2e_store_path,
        &proj.name,
        "src/engine.rs",
        "sess_rw",
        Some(&rw_seen),
        SliceToolMode::Read,
        DEFAULT_COS_MIN_BP,
        false,
    )
    .unwrap();
    assert!(read_out.is_some());
    let read_repeat = run_hook_neural_match(
        &e2e_store_path,
        &proj.name,
        "src/engine.rs",
        "sess_rw",
        Some(&rw_seen),
        SliceToolMode::Read,
        DEFAULT_COS_MIN_BP,
        false,
    )
    .unwrap();
    assert!(read_repeat.is_none(), "repeat Read must short-circuit");

    // Add a direct-anchor guardrail on src/engine.rs WITHOUT manually refreshing mirrors:
    // ProjectStore::persist must automatically keep slim_meta.json fresh (P0-1 regression)!
    store
        .add_guardrail(
            &proj.id,
            AddGuardrailInput {
                title: "Engine Lock".to_string(),
                why_it_matters: "Core domain".to_string(),
                path: "src/engine.rs".to_string(),
                symbols: vec!["run".to_string()],
                scope: Some("src/engine".to_string()),
                when_to_use: "Engine edits".to_string(),
                anti_pattern: "No panic".to_string(),
                forbidden_patterns: vec!["panic!(".to_string()],
                supersedes: vec![],
            },
            ChangeActor::Human,
        )
        .unwrap();

    let edit_after_read = run_hook_neural_match(
        &e2e_store_path,
        &proj.name,
        "src/engine.rs",
        "sess_rw",
        Some(&rw_seen),
        SliceToolMode::Edit,
        DEFAULT_COS_MIN_BP,
        false,
    )
    .unwrap()
    .expect("Edit after Read must NOT be blocked by Read's f:r: entry");
    assert!(
        edit_after_read
            .lines()
            .last()
            .unwrap()
            .starts_with("[LAW|MUST]"),
        "Recency-Last must put [LAW|MUST] last, got:\n{}",
        edit_after_read
    );
    assert!(edit_after_read.contains("panic!("));

    // Verify zero-Clap fast parser equivalence (P1-6):
    // supports `--flag=value` & `--cos-min-bp`, rejects pre-subcommand flags, duplicates, and `-` values.
    let fast_ok = parse_fast_hook_stdin_args(&[
        "--store=/tmp/s.json".to_string(),
        "vein".to_string(),
        "match".to_string(),
        "demo".to_string(),
        "--hook-stdin".to_string(),
        "--tool-mode=edit".to_string(),
        "--cos-min-bp=5500".to_string(),
    ])
    .expect("valid --flag=value hook-stdin args must parse on fast path");
    assert_eq!(fast_ok.project, "demo");
    assert_eq!(fast_ok.tool_mode, SliceToolMode::Edit);
    assert_eq!(fast_ok.cos_min_bp, 5500);
    // Subcommand flag before `vein match` must fall back to Clap
    assert!(parse_fast_hook_stdin_args(&[
        "--tool-mode".to_string(),
        "edit".to_string(),
        "vein".to_string(),
        "match".to_string(),
        "demo".to_string(),
        "--hook-stdin".to_string(),
    ])
    .is_none());
    // Duplicate flags must fall back to Clap
    assert!(parse_fast_hook_stdin_args(&[
        "vein".to_string(),
        "match".to_string(),
        "demo".to_string(),
        "--hook-stdin".to_string(),
        "--tool-mode".to_string(),
        "read".to_string(),
        "--tool-mode".to_string(),
        "edit".to_string(),
    ])
    .is_none());
    // Flag-like value (`--seen-file --json`) must fall back to Clap
    assert!(parse_fast_hook_stdin_args(&[
        "vein".to_string(),
        "match".to_string(),
        "demo".to_string(),
        "--hook-stdin".to_string(),
        "--seen-file".to_string(),
        "--json".to_string(),
    ])
    .is_none());

    // Verify Clap parses `neural build` and zero-ledger `vein match --explain --repo`
    assert!(Cli::try_parse_from(["ambervein-cli", "neural", "build", "demo"]).is_ok());
    assert!(Cli::try_parse_from(["ambervein-cli", "neural", "build", "--repo", "."]).is_ok());
    assert!(Cli::try_parse_from([
        "ambervein-cli",
        "vein",
        "match",
        "--explain",
        "--repo",
        ".",
        "--path",
        "src/engine.rs",
        "--tool-mode",
        "edit",
        "--cos-min-bp",
        "5500",
    ])
    .is_ok());

    // Empty/invalid stdin returns None without opening store (and returns Err in --json mode)
    let corrupt_store = base.join("corrupt_store.json");
    std::fs::write(&corrupt_store, "{not valid json").unwrap();
    assert!(run_hook_stdin_match(
        &corrupt_store,
        &proj.name,
        "{}",
        None,
        2400,
        SliceToolMode::Auto,
        DEFAULT_COS_MIN_BP,
        false
    )
    .unwrap()
    .is_none());
    assert!(run_hook_stdin_match(
        &corrupt_store,
        &proj.name,
        "{}",
        None,
        2400,
        SliceToolMode::Auto,
        DEFAULT_COS_MIN_BP,
        true
    )
    .is_err());

    // Missing project and corrupt store must return Ok(None) silently in non-JSON mode
    assert!(run_hook_stdin_match(
        &e2e_store_path,
        "NonExistentProjectXYZ",
        &e2e_payload,
        None,
        2400,
        SliceToolMode::Auto,
        DEFAULT_COS_MIN_BP,
        false
    )
    .unwrap()
    .is_none());
    assert!(run_hook_stdin_match(
        &corrupt_store,
        &proj.name,
        &e2e_payload,
        None,
        2400,
        SliceToolMode::Auto,
        DEFAULT_COS_MIN_BP,
        false
    )
    .unwrap()
    .is_none());

    // Cleanup default temp seen file + lock created by e2e test
    let _ = std::fs::remove_file(&e2e_seen);
    let _ = std::fs::remove_file(format!("{}.lock", e2e_seen.display()));
    let e2e_seen_wt =
        build_neural_seen_path(&absolutize_store_path(&e2e_store_path), &proj.name, Some(&repo), &e2e_sid);
    let _ = std::fs::remove_file(&e2e_seen_wt);
    let _ = std::fs::remove_file(format!("{}.lock", e2e_seen_wt.display()));
    let parsed_todo_docs = Cli::try_parse_from([
        "ambervein-cli",
        "todo",
        "add",
        "demo",
        "--title",
        "WithDocs",
        "--related-doc",
        "docs/spec.md",
        "--related-doc",
        "README.md",
        "--pin",
        "src/engine.rs:L10::Check boundary",
        "--evidence",
        "artifacts/shot.png",
    ]);
    assert!(parsed_todo_docs.is_ok());

    let parsed_todo_update = Cli::try_parse_from([
        "ambervein-cli",
        "todo",
        "update",
        "demo",
        "todo-1",
        "--resolve-pin",
        "pin-12345678",
    ]);
    assert!(parsed_todo_update.is_ok());

    let parsed_discover = Cli::try_parse_from([
        "ambervein-cli",
        "guardrail",
        "discover",
        "demo",
        "--limit",
        "10",
        "--include-guarded",
        "--locale",
        "en",
    ]);
    assert!(parsed_discover.is_ok());

    let pin = parse_cli_pin("src/engine.rs:L10::Check boundary").unwrap();
    assert_eq!(pin.target, "src/engine.rs:L10");
    assert_eq!(pin.comment, "Check boundary");
    assert!(parse_cli_pin("missing-separator").is_err());

    let t = store
        .add_todo_extended(
            &proj.id,
            "Human Output Todo".to_string(),
            Some("src/engine.rs".to_string()),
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
                verification_matrix: Some(vec![TodoVerificationItem {
                    id: "ver-1".to_string(),
                    scenario: "Smoke".to_string(),
                    expected: "Passes".to_string(),
                    command: Some("cargo test".to_string()),
                    status: VerificationStatus::Pass,
                    note: None,
                }]),
                review_pins: Some(vec![pin]),
                evidences: Some(vec![TodoEvidenceItem {
                    id: "ev-1".to_string(),
                    path: "artifacts/shot.png".to_string(),
                    kind: TodoEvidenceKind::Other,
                    label: Some("Shot".to_string()),
                    created_at: String::new(),
                }]),
                resolve_pin_ids: None,
            },
        )
        .unwrap();
    let pkg = store.get_todo_handoff(&proj.id, &t.id).unwrap();
    let human = format_todo_handoff_human(&pkg);
    assert!(human.contains("Open Review Pins: 1 (total: 1)"));
    assert!(human.contains("Check boundary"));
    assert!(human.contains("Verification Matrix (1 total: 1 pass"));
    assert!(human.contains("artifacts/shot.png"));

    let _ = std::fs::remove_dir_all(&base);
}
