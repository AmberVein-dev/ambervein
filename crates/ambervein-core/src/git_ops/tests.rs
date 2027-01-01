use super::cmd::{
    git_ref_exists, has_valid_head, is_path_in_index, normalize_rel_path, run_git_bounded,
    GIT_CMD_TIMEOUT,
};
use super::hunks::parse_unified_diff_hunks;
use super::workspace::{is_git_binary_diff, parse_name_status_z, parse_porcelain_v2_z};
use super::*;
use crate::models::{
    ArchGuardrail, GuardrailOrigin, LinkKind, NodeRole, Project, StageStatus, TodoStatus,
};
use chrono::Utc;
use std::collections::HashMap;
use std::fs::{self, File};
use std::path::Path;
use uuid::Uuid;

fn dummy_project(root: &Path, _locked: Vec<String>) -> Project {
    Project {
        id: "test".to_string(),
        name: "Test".to_string(),
        root_path: root.to_string_lossy().to_string(),
        template_id: "software_dev".to_string(),
        description: String::new(),
        created_at: Utc::now().to_rfc3339(),
        updated_at: Utc::now().to_rfc3339(),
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
        ide_sync: Default::default(),
        alias_language: None,
        git_sync_enabled: false,
    }
}

fn run_git(dir: &Path, args: &[&str]) {
    let mut cmd = make_git_cmd(dir);
    cmd.args(args);
    let out = run_git_bounded(cmd, GIT_CMD_TIMEOUT).unwrap();
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn parse_porcelain_v2_aggregates_dirs_and_statuses() {
    let sample = concat!(
        "# branch.oid 0123456789abcdef0123456789abcdef01234567\0",
        "# branch.head main\0",
        "# branch.upstream origin/main\0",
        "# branch.ab +2 -1\0",
        "1 .M N... 100644 100644 100644 aaa bbb crates/core/src/lib.rs\0",
        "? docs/设计 -> 草稿.md\0",
        "1 A. N... 000000 100644 100644 000000 ccc crates/core/src/git_ops.rs\0"
    );
    let mut numstats = HashMap::new();
    numstats.insert("crates/core/src/lib.rs".to_string(), (Some(10), Some(2)));

    let parsed = parse_porcelain_v2_z(sample, "", &numstats);

    assert_eq!(parsed.branch.as_deref(), Some("main"));
    assert_eq!(parsed.head_short.as_deref(), Some("0123456"));
    assert_eq!(parsed.ahead, 2);
    assert_eq!(parsed.behind, 1);
    assert_eq!(parsed.files.len(), 3);
    assert!(parsed.files[0].can_revert);
    assert_eq!(parsed.files[1].path, "docs/设计 -> 草稿.md");
    assert!(!parsed.files[1].can_revert);
    assert!(!parsed.files[2].can_revert); // newly staged A. not in HEAD
    assert_eq!(parsed.dir_counts.get("crates/core/src"), Some(&2));
    assert_eq!(parsed.dir_counts.get("crates/core"), Some(&2));
    assert_eq!(parsed.dir_counts.get("crates"), Some(&2));
    assert_eq!(parsed.dir_counts.get("docs"), Some(&1));
}

#[test]
fn parse_porcelain_v2_and_name_status_rename_copy_and_cross_prefix_boundaries() {
    // 1) Porcelain v2 `-z` with sub-project prefix `sub`:
    //    - Same-prefix rename: `sub/src/locked_a.rs` -> `sub/src/moved_b.rs` (preserves old_path)
    //    - Cross-prefix move-out: `sub/src/exported.rs` -> `other/exported.rs` (emits Deleted on `src/exported.rs`, old_path = None)
    //    - Cross-prefix move-in: `other/incoming.rs` -> `sub/src/incoming.rs` (old_path = None)
    //    - Copy record `2 C.`: `sub/src/orig.rs` -> `sub/src/copied.rs` (Added, old_path = None — never misreported as rename)
    let porcelain = concat!(
        "# branch.oid 0123456789abcdef0123456789abcdef01234567\0",
        "# branch.head main\0",
        "2 R. N... 100644 100644 100644 aaa bbb R100 sub/src/moved_b.rs\0sub/src/locked_a.rs\0",
        "2 R. N... 100644 100644 100644 aaa bbb R100 other/exported.rs\0sub/src/exported.rs\0",
        "2 R. N... 100644 100644 100644 aaa bbb R100 sub/src/incoming.rs\0other/incoming.rs\0",
        "2 C. N... 100644 100644 100644 aaa bbb C100 sub/src/copied.rs\0sub/src/orig.rs\0"
    );
    let numstats = HashMap::new();

    let parsed = parse_porcelain_v2_z(porcelain, "sub/", &numstats);
    assert_eq!(parsed.files.len(), 4);

    let same_prefix = parsed
        .files
        .iter()
        .find(|f| f.path == "src/moved_b.rs")
        .expect("same-prefix rename must be recorded");
    assert_eq!(same_prefix.kind, GitFileKind::Renamed);
    assert_eq!(same_prefix.old_path.as_deref(), Some("src/locked_a.rs"));

    let moved_out = parsed
        .files
        .iter()
        .find(|f| f.path == "src/exported.rs")
        .expect("cross-prefix move-out must emit Deleted on old local path");
    assert_eq!(moved_out.kind, GitFileKind::Deleted);
    assert_eq!(moved_out.old_path, None);

    let moved_in = parsed
        .files
        .iter()
        .find(|f| f.path == "src/incoming.rs")
        .expect("cross-prefix move-in must keep new local path");
    assert_eq!(moved_in.old_path, None);

    let copied = parsed
        .files
        .iter()
        .find(|f| f.path == "src/copied.rs")
        .expect("copy record must be recorded");
    assert_eq!(copied.kind, GitFileKind::Added);
    assert_eq!(copied.old_path, None);

    // 2) `git diff --name-status -z` with sub-project prefix `sub` (R100 old\0new\0, C100 old\0new\0)
    let name_status = concat!(
        "R100\0sub/src/a.rs\0sub/src/b.rs\0",
        "R100\0sub/src/gone.rs\0other/gone.rs\0",
        "R100\0other/arrived.rs\0sub/src/arrived.rs\0",
        "C100\0sub/src/base.rs\0sub/src/dup.rs\0"
    );
    let entries = parse_name_status_z(name_status, "sub/");
    assert_eq!(
        entries,
        vec![
            (
                "src/b.rs".to_string(),
                GitFileKind::Renamed,
                Some("src/a.rs".to_string())
            ),
            ("src/gone.rs".to_string(), GitFileKind::Deleted, None),
            ("src/arrived.rs".to_string(), GitFileKind::Added, None),
            ("src/dup.rs".to_string(), GitFileKind::Added, None),
        ]
    );
}

#[test]
fn normalize_rel_path_blocks_traversal_and_root() {
    assert_eq!(
        normalize_rel_path("web\\src\\App.tsx").unwrap(),
        "web/src/App.tsx"
    );
    assert!(normalize_rel_path("../secret.txt").is_err());
    assert!(normalize_rel_path("/etc/passwd").is_err());
    assert!(normalize_rel_path(".").is_err());
    assert!(normalize_rel_path("src/..").is_err());
}

#[test]
fn binary_diff_detection_does_not_false_positive_on_code_content() {
    let code_diff = concat!(
        "diff --git a/git_ops.rs b/git_ops.rs\n",
        "--- a/git_ops.rs\n",
        "+++ b/git_ops.rs\n",
        "@@ -1,2 +1,3 @@\n",
        " fn check() {\n",
        "+    let x = text.contains(\"Binary files \") && text.contains(\" differ\");\n",
        " }\n"
    );
    assert!(!is_git_binary_diff(code_diff));

    let real_bin_diff = "diff --git a/a.png b/a.png\nBinary files a/a.png and b/a.png differ\n";
    assert!(is_git_binary_diff(real_bin_diff));
}

#[test]
fn real_git_repo_edge_cases_unicode_spaces_git_rm_git_add_dir_and_subdir() {
    let tmp = std::env::temp_dir().join(format!("ambervein_gitops_{}", Uuid::new_v4()));
    fs::create_dir_all(tmp.join("subproj/src")).unwrap();

    // 1. Non-Git directory
    let non_git_proj = dummy_project(&tmp, vec![]);
    assert!(!inspect_git_workspace(&non_git_proj).is_git_repo);
    assert_eq!(detect_git_summary(&tmp), (None, 0));

    // 2. Empty Git repo (no HEAD yet) with staged file
    run_git(&tmp, &["init", "-b", "main"]);
    run_git(&tmp, &["config", "user.email", "test@ambervein.local"]);
    run_git(&tmp, &["config", "user.name", "AmberVein Test"]);

    fs::write(tmp.join("subproj/src/main.rs"), "fn main() { println!(\"v1\"); }\n").unwrap();
    fs::write(tmp.join("subproj/设计 稿.txt"), "初始内容\n").unwrap();
    run_git(&tmp, &["add", "subproj/src/main.rs"]);

    let empty_snap = inspect_git_workspace(&dummy_project(&tmp, vec![]));
    assert!(empty_snap.is_git_repo);
    assert_eq!(empty_snap.branch.as_deref(), Some("main"));
    assert!(empty_snap.head_short.is_none());
    let empty_summary = detect_git_summary(&tmp);
    assert_eq!(empty_summary.0.as_deref(), Some("main"));
    assert_eq!(empty_summary.1, 2);

    // Cannot revert when HEAD does not exist
    assert!(revert_git_tracked_file(&dummy_project(&tmp, vec![]), "subproj/src/main.rs").is_err());

    // Commit initial state including to_delete.rs
    fs::write(tmp.join("subproj/to_delete.rs"), "pub fn bye() {}\n").unwrap();
    run_git(&tmp, &["add", "."]);
    run_git(&tmp, &["commit", "-m", "init"]);

    // 3. Test modifications, Chinese+space filenames, git rm (D ), git add new (A ), untracked
    fs::write(tmp.join("subproj/src/main.rs"), "fn main() { println!(\"v2\"); }\n").unwrap();
    fs::write(tmp.join("subproj/设计 稿.txt"), "修改后内容\n").unwrap();
    fs::write(tmp.join("subproj/staged_new.rs"), "// brand new staged\n").unwrap();
    run_git(&tmp, &["add", "subproj/staged_new.rs"]);
    fs::write(tmp.join("subproj/untracked -- note (1).txt"), "untracked\n").unwrap();
    run_git(&tmp, &["rm", "subproj/to_delete.rs"]);

    // 4. Test subdirectory project (`subproj`) scopes paths cleanly!
    let sub_proj = dummy_project(
        &tmp.join("subproj"),
        vec!["src/main.rs".to_string(), "to_delete.rs".to_string()],
    );
    let snap = inspect_git_workspace(&sub_proj);
    assert!(snap.is_git_repo);
    assert_eq!(snap.files.len(), 5);

    // `detect_git_summary` matches `inspect_git_workspace` count
    let (sum_branch, sum_dirty) = detect_git_summary(&tmp.join("subproj"));
    assert_eq!(sum_branch.as_deref(), Some("main"));
    assert_eq!(sum_dirty, 5);

    // Staged deleted file (`git rm`) shows real diff against HEAD & CAN be safely reverted!
    let del_status = snap.files.iter().find(|f| f.path == "to_delete.rs").unwrap();
    assert_eq!(del_status.kind, GitFileKind::Deleted);
    assert!(del_status.can_revert);
    let del_diff = read_git_file_diff(&sub_proj, "to_delete.rs").unwrap();
    assert!(!del_diff.is_untracked);
    assert!(del_diff.diff_text.contains("-pub fn bye() {}"));
    revert_git_tracked_file(&sub_proj, "to_delete.rs").unwrap();
    assert!(tmp.join("subproj/to_delete.rs").is_file());

    // Newly staged file (`git add`) cannot be reverted (not in HEAD)
    let added_status = snap.files.iter().find(|f| f.path == "staged_new.rs").unwrap();
    assert!(!added_status.can_revert);
    assert!(revert_git_tracked_file(&sub_proj, "staged_new.rs").is_err());

    // Untracked file with spaces & parens is preserved intact & blocked from revert
    assert!(snap
        .files
        .iter()
        .any(|f| f.path == "untracked -- note (1).txt" && f.kind == GitFileKind::Untracked));
    assert!(revert_git_tracked_file(&sub_proj, "untracked -- note (1).txt").is_err());

    // Directory & glob / pathspec magic revert MUST be rejected!
    assert!(revert_git_tracked_file(&sub_proj, "src").is_err());
    assert!(revert_git_tracked_file(&sub_proj, "*.rs").is_err());
    assert!(revert_git_tracked_file(&sub_proj, ":(top)").is_err());

    // Chinese + space filename diff & safe revert works
    let cn_diff = read_git_file_diff(&sub_proj, "设计 稿.txt").unwrap();
    assert!(cn_diff.diff_text.contains("-初始内容"));
    assert!(cn_diff.diff_text.contains("+修改后内容"));
    revert_git_tracked_file(&sub_proj, "设计 稿.txt").unwrap();
    assert!(fs::read_to_string(tmp.join("subproj/设计 稿.txt"))
        .unwrap()
        .contains("初始内容"));

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn git_log_commit_diff_and_hash_validation() {
    assert!(validate_commit_hash("9c6fb00").is_ok());
    assert!(validate_commit_hash("0123456789abcdef0123456789abcdef01234567").is_ok());
    assert!(validate_commit_hash("--exec=evil").is_err());
    assert!(validate_commit_hash("abc").is_err());
    assert!(validate_commit_hash("zzzzzzz").is_err());

    let tmp = std::env::temp_dir().join(format!("ambervein_gitlog_{}", Uuid::new_v4()));
    fs::create_dir_all(tmp.join("src")).unwrap();

    let non_git = dummy_project(&tmp, vec![]);
    assert!(!read_git_log(&non_git, Some(10)).is_git_repo);
    assert!(read_head_commit_hash(&tmp).is_none());

    run_git(&tmp, &["init", "-b", "main"]);
    run_git(&tmp, &["config", "user.email", "test@ambervein.local"]);
    run_git(&tmp, &["config", "user.name", "AmberVein Test"]);

    // Empty repo (no commits)
    let empty_log = read_git_log(&non_git, Some(10));
    assert!(empty_log.is_git_repo);
    assert!(empty_log.commits.is_empty());

    fs::write(tmp.join("src/a.txt"), "hello\n").unwrap();
    run_git(&tmp, &["add", "."]);
    run_git(&tmp, &["commit", "-m", "feat: first commit"]);
    let h1 = read_head_commit_hash(&tmp).expect("HEAD after first commit");

    fs::write(tmp.join("src/a.txt"), "hello\nworld\n").unwrap();
    fs::write(tmp.join("src/b.txt"), "second\n").unwrap();
    run_git(&tmp, &["add", "."]);
    run_git(&tmp, &["commit", "-m", "feat: second commit"]);
    let h2 = read_head_commit_hash(&tmp).expect("HEAD after second commit");
    assert_ne!(h1, h2);

    let log = read_git_log(&non_git, Some(1));
    assert!(log.is_git_repo);
    assert_eq!(log.branch.as_deref(), Some("main"));
    assert_eq!(log.commits.len(), 1);
    assert!(log.has_more);
    assert_eq!(log.commits[0].hash, h2);
    assert_eq!(log.commits[0].subject, "feat: second commit");
    assert_eq!(log.commits[0].file_count, 2);

    let diff = read_git_commit_diff(&non_git, &h2[..7]).unwrap();
    assert_eq!(diff.hash, h2);
    assert_eq!(diff.files.len(), 2);
    assert!(diff.diff_text.contains("+world"));
    assert!(diff.diff_text.contains("+second"));

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn parse_multi_hunk_verifies_line_numbers_and_no_newline_meta() {
    let sample = concat!(
        "diff --git a/demo.rs b/demo.rs\n",
        "index 1111111..2222222 100644\n",
        "--- a/demo.rs\n",
        "+++ b/demo.rs\n",
        "@@ -1,3 +1,4 @@\n",
        " line1\n",
        "+inserted\n",
        " line2\n",
        " line3\n",
        "@@ -10,2 +11,2 @@\n",
        " tail_ctx\n",
        "-old_eof\n",
        "\\ No newline at end of file\n",
        "+new_eof\n",
        "\\ No newline at end of file\n"
    );
    let parsed = parse_unified_diff_hunks(sample);
    assert_eq!(parsed.hunks.len(), 2);

    let h0 = &parsed.hunks[0];
    assert!(h0.line_counts_verified);
    assert_eq!(h0.old_start, 1);
    assert_eq!(h0.old_count, 3);
    assert_eq!(h0.new_start, 1);
    assert_eq!(h0.new_count, 4);
    assert_eq!(h0.additions, 1);
    assert_eq!(h0.deletions, 0);
    assert_eq!(h0.lines[0].old_line, Some(1));
    assert_eq!(h0.lines[0].new_line, Some(1));
    assert_eq!(h0.lines[1].kind, DiffLineKind::Add);
    assert_eq!(h0.lines[1].old_line, None);
    assert_eq!(h0.lines[1].new_line, Some(2));
    assert_eq!(h0.lines[2].old_line, Some(2));
    assert_eq!(h0.lines[2].new_line, Some(3));

    let h1 = &parsed.hunks[1];
    assert!(h1.line_counts_verified, "Meta lines must NOT break line_counts_verified");
    assert_eq!(h1.lines.len(), 5);
    assert_eq!(h1.lines[0].old_line, Some(10));
    assert_eq!(h1.lines[0].new_line, Some(11));
    assert_eq!(h1.lines[1].kind, DiffLineKind::Del);
    assert_eq!(h1.lines[1].old_line, Some(11));
    assert_eq!(h1.lines[2].kind, DiffLineKind::Meta);
    assert_eq!(h1.lines[2].old_line, None);
    assert_eq!(h1.lines[2].new_line, None);
    assert_eq!(h1.lines[3].kind, DiffLineKind::Add);
    assert_eq!(h1.lines[3].new_line, Some(12));
    assert_eq!(h1.lines[4].kind, DiffLineKind::Meta);
}

#[test]
fn single_hunk_revert_stale_mixed_staged_and_subdir_unicode() {
    let tmp = std::env::temp_dir().join(format!("ambervein_hunks_{}", Uuid::new_v4()));
    fs::create_dir_all(tmp.join("subproj/src")).unwrap();
    run_git(&tmp, &["init", "-b", "main"]);
    run_git(&tmp, &["config", "user.email", "test@ambervein.local"]);
    run_git(&tmp, &["config", "user.name", "AmberVein Test"]);

    let mut base_lines: Vec<String> = (1..=24).map(|i| format!("line_{}", i)).collect();
    let initial_content = format!("{}\n", base_lines.join("\n"));
    fs::write(tmp.join("subproj/src/multi.rs"), &initial_content).unwrap();
    fs::write(tmp.join("subproj/设计 稿.txt"), &initial_content).unwrap();
    run_git(&tmp, &["add", "."]);
    run_git(&tmp, &["commit", "-m", "init"]);

    let sub_proj = dummy_project(&tmp.join("subproj"), vec![]);

    // 1. Multi-hunk unstaged edit: modify line 2 and line 22
    base_lines[1] = "line_2_CHANGED_A".to_string();
    base_lines[21] = "line_22_CHANGED_B".to_string();
    fs::write(
        tmp.join("subproj/src/multi.rs"),
        format!("{}\n", base_lines.join("\n")),
    )
    .unwrap();

    let hunks_before = read_git_file_hunks(&sub_proj, "src/multi.rs").unwrap();
    assert_eq!(hunks_before.total_hunks, 2);
    assert!(hunks_before.hunks[0].can_revert);
    assert!(hunks_before.hunks[1].can_revert);
    let first_id = hunks_before.hunks[0].hunk_id.clone();
    let second_id = hunks_before.hunks[1].hunk_id.clone();

    // Revert only the first hunk; second hunk must remain intact!
    let rev_res = revert_git_file_hunk(&sub_proj, "src/multi.rs", &first_id).unwrap();
    assert!(rev_res.reverted);
    let after_text = fs::read_to_string(tmp.join("subproj/src/multi.rs")).unwrap();
    assert!(after_text.lines().any(|l| l == "line_2"));
    assert!(!after_text.contains("line_2_CHANGED_A"));
    assert!(after_text.contains("line_22_CHANGED_B"));

    // 2. Stale hunk_id rejected safely after external edit
    assert!(
        revert_git_file_hunk(&sub_proj, "src/multi.rs", &first_id).is_err(),
        "already-reverted hunk_id must be rejected"
    );
    base_lines[1] = "line_2".to_string();
    base_lines[21] = "line_22_EXTERNAL_EDIT".to_string();
    fs::write(
        tmp.join("subproj/src/multi.rs"),
        format!("{}\n", base_lines.join("\n")),
    )
    .unwrap();
    assert!(
        revert_git_file_hunk(&sub_proj, "src/multi.rs", &second_id).is_err(),
        "stale hunk_id after external edit must be rejected"
    );

    // 3. Mixed staged + unstaged disables single-hunk revert
    run_git(&tmp, &["add", "subproj/src/multi.rs"]);
    base_lines[2] = "line_3_UNSTAGED".to_string();
    fs::write(
        tmp.join("subproj/src/multi.rs"),
        format!("{}\n", base_lines.join("\n")),
    )
    .unwrap();
    let mixed = read_git_file_hunks(&sub_proj, "src/multi.rs").unwrap();
    assert!(mixed.has_staged_changes);
    assert!(mixed.has_unstaged_changes);
    assert!(!mixed.hunks.is_empty());
    assert!(mixed.hunks.iter().all(|h| !h.can_revert));
    assert!(mixed
        .hunks
        .iter()
        .all(|h| h.revert_disabled_reason.as_deref().is_some_and(|r| r.contains("staged"))));
    assert!(revert_git_file_hunk(&sub_proj, "src/multi.rs", &mixed.hunks[0].hunk_id).is_err());

    // 4. Staged-only single-hunk revert (`--index`) reverts both index and working tree
    run_git(&tmp, &["add", "subproj/src/multi.rs"]);
    let staged_only = read_git_file_hunks(&sub_proj, "src/multi.rs").unwrap();
    assert!(staged_only.has_staged_changes);
    assert!(!staged_only.has_unstaged_changes);
    assert_eq!(staged_only.total_hunks, 2);
    assert!(staged_only.hunks[0].can_revert);
    let staged_h0 = staged_only.hunks[0].hunk_id.clone();
    revert_git_file_hunk(&sub_proj, "src/multi.rs", &staged_h0).unwrap();

    let after_staged_revert = read_git_file_hunks(&sub_proj, "src/multi.rs").unwrap();
    assert_eq!(after_staged_revert.total_hunks, 1, "only 1 staged hunk should remain");
    assert!(after_staged_revert.has_staged_changes);
    assert!(!after_staged_revert.has_unstaged_changes, "index and working tree must stay in sync");
    let disk_after_staged = fs::read_to_string(tmp.join("subproj/src/multi.rs")).unwrap();
    assert!(!disk_after_staged.contains("line_3_UNSTAGED"));
    assert!(disk_after_staged.contains("line_22_EXTERNAL_EDIT"));

    // 5. Subdirectory project + Chinese+space filename single-hunk revert
    let mut cn_lines: Vec<String> = (1..=24).map(|i| format!("line_{}", i)).collect();
    cn_lines[2] = "中文修改A".to_string();
    cn_lines[20] = "中文修改B".to_string();
    fs::write(
        tmp.join("subproj/设计 稿.txt"),
        format!("{}\n", cn_lines.join("\n")),
    )
    .unwrap();
    let cn_hunks = read_git_file_hunks(&sub_proj, "设计 稿.txt").unwrap();
    assert_eq!(cn_hunks.total_hunks, 2);
    assert!(cn_hunks.hunks[0].can_revert);
    revert_git_file_hunk(&sub_proj, "设计 稿.txt", &cn_hunks.hunks[0].hunk_id).unwrap();
    let cn_after = fs::read_to_string(tmp.join("subproj/设计 稿.txt")).unwrap();
    assert!(!cn_after.contains("中文修改A"));
    assert!(cn_after.contains("中文修改B"));

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn anti_overreaction_l3_file_advisory_and_precision_hunk_risks() {
    let tmp = std::env::temp_dir().join(format!("ambervein_l3_radar_{}", Uuid::new_v4()));
    fs::create_dir_all(tmp.join("src")).unwrap();
    run_git(&tmp, &["init", "-b", "main"]);
    run_git(&tmp, &["config", "user.email", "test@ambervein.local"]);
    run_git(&tmp, &["config", "user.name", "AmberVein Test"]);

    let mut lines: Vec<String> = vec![
        "// top section".to_string(),
        "pub fn helper_a() {}".to_string(),
    ];
    for i in 3..=12 {
        lines.push(format!("// filler {}", i));
    }
    lines.push("pub fn core_engine() { let _ = 1; }".to_string());
    for i in 14..=24 {
        lines.push(format!("// filler {}", i));
    }
    lines.push("pub fn helper_b() {}".to_string());
    fs::write(tmp.join("src/engine.rs"), format!("{}\n", lines.join("\n"))).unwrap();
    run_git(&tmp, &["add", "."]);
    run_git(&tmp, &["commit", "-m", "init"]);

    // Make 3 distinct hunks in the locked guardrail anchor file `src/engine.rs`:
    // Hunk 1 (ordinary): adds a normal comment near top -> MUST remain Low!
    // Hunk 2 (symbol-touched): modifies line containing bound symbol `core_engine` -> Warning!
    // Hunk 3 (L2 forbidden pattern): adds `window.alert("bad")` matched by a global guardrail -> High!
    lines[0] = "// top section updated harmlessly".to_string();
    lines[12] = "pub fn core_engine() { let _ = 2; }".to_string();
    lines[24] = "pub fn helper_b() { let _ = \"window.alert(\"; }".to_string();
    fs::write(tmp.join("src/engine.rs"), format!("{}\n", lines.join("\n"))).unwrap();

    let mut proj = dummy_project(&tmp, vec![]);
    proj.arch_guardrails = vec![
        ArchGuardrail {
            id: "gr-engine".to_string(),
            title: "Core Engine Contract".to_string(),
            why_it_matters: "Core state invariants".to_string(),
            path: "src/engine.rs".to_string(),
            symbols: vec!["core_engine".to_string()],
            scope: Some("src".to_string()),
            when_to_use: "Engine edits".to_string(),
            anti_pattern: "Do not break core_engine".to_string(),
            forbidden_patterns: vec![],
            origin: GuardrailOrigin::HumanLocked,
            supersedes: vec![],
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        },
        ArchGuardrail {
            id: "gr-no-alert".to_string(),
            title: "No Native Alert".to_string(),
            why_it_matters: "Use ConfirmDialog".to_string(),
            path: "src/ui.rs".to_string(),
            symbols: vec![],
            scope: Some("src".to_string()),
            when_to_use: "Dialogs".to_string(),
            anti_pattern: "Forbid window.alert".to_string(),
            forbidden_patterns: vec!["window.alert(".to_string()],
            origin: GuardrailOrigin::HumanLocked,
            supersedes: vec![],
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        },
    ];

    let diff = read_git_file_hunks(&proj, "src/engine.rs").unwrap();
    assert_eq!(diff.total_hunks, 3);
    assert!(
        diff.file_advisories
            .iter()
            .any(|a| a.kind == "l3_core_anchor" && a.guardrail_id.as_deref() == Some("gr-engine")),
        "L3 must be a non-blocking file advisory"
    );
    assert_eq!(diff.hunks[0].risk_level, DiffHunkRiskLevel::Low, "Ordinary hunk must stay Low");
    assert!(diff.hunks[0].risk_reasons.is_empty());

    assert_eq!(
        diff.hunks[1].risk_level,
        DiffHunkRiskLevel::Warning,
        "Symbol-touched hunk must be Warning"
    );
    assert!(diff.hunks[1]
        .risk_reasons
        .iter()
        .any(|r| r.kind == "guardrail_symbol_touched"));

    assert_eq!(
        diff.hunks[2].risk_level,
        DiffHunkRiskLevel::High,
        "L2 forbidden-pattern hunk must be High"
    );
    assert!(diff.hunks[2]
        .risk_reasons
        .iter()
        .any(|r| r.kind == "l2_forbidden_pattern" && r.line_number == Some(25)));

    assert_eq!(diff.high_risk_hunk_count, 1);
    assert_eq!(diff.warning_hunk_count, 1);

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn non_utf8_file_blocks_single_hunk_revert_without_corruption() {
    let tmp = std::env::temp_dir().join(format!("ambervein_gbk_{}", Uuid::new_v4()));
    fs::create_dir_all(&tmp).unwrap();
    run_git(&tmp, &["init", "-b", "main"]);
    run_git(&tmp, &["config", "user.email", "test@ambervein.local"]);
    run_git(&tmp, &["config", "user.name", "AmberVein Test"]);

    // GBK bytes for "你好" (\xc4\xe3\xba\xc3) — invalid UTF-8
    let initial_bytes: &[u8] = b"header\n\xc4\xe3\xba\xc3\nfooter\n";
    fs::write(tmp.join("legacy_gbk.txt"), initial_bytes).unwrap();
    run_git(&tmp, &["add", "."]);
    run_git(&tmp, &["commit", "-m", "init gbk"]);

    let modified_bytes: &[u8] = b"header\n\xc4\xe3\xba\xc3\xca\xc0\xbd\xe7\nfooter\n";
    fs::write(tmp.join("legacy_gbk.txt"), modified_bytes).unwrap();

    let proj = dummy_project(&tmp, vec![]);
    let diff = read_git_file_hunks(&proj, "legacy_gbk.txt").unwrap();
    assert!(!diff.is_binary);
    assert_eq!(diff.total_hunks, 1);
    assert!(!diff.hunks[0].can_revert, "Non-UTF-8 file must disable single-hunk revert");
    assert!(diff.hunks[0]
        .revert_disabled_reason
        .as_deref()
        .is_some_and(|r| r.contains("UTF-8")));

    let err = revert_git_file_hunk(&proj, "legacy_gbk.txt", &diff.hunks[0].hunk_id)
        .expect_err("Non-UTF-8 revert must return Err");
    assert!(err.to_string().contains("UTF-8"));

    // Verify raw bytes on disk were NOT corrupted
    let after_bytes = fs::read(tmp.join("legacy_gbk.txt")).unwrap();
    assert_eq!(after_bytes, modified_bytes);

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn git_rm_cached_detected_as_mixed_and_blocks_single_hunk_revert() {
    let tmp = std::env::temp_dir().join(format!("ambervein_rm_cached_{}", Uuid::new_v4()));
    fs::create_dir_all(&tmp).unwrap();
    run_git(&tmp, &["init", "-b", "main"]);
    run_git(&tmp, &["config", "user.email", "test@ambervein.local"]);
    run_git(&tmp, &["config", "user.name", "AmberVein Test"]);

    fs::write(tmp.join("keep_local.txt"), "line1\nline2\n").unwrap();
    run_git(&tmp, &["add", "."]);
    run_git(&tmp, &["commit", "-m", "init"]);

    // `git rm --cached` emits both `1 D.` and `? keep_local.txt` in porcelain v2
    run_git(&tmp, &["rm", "--cached", "keep_local.txt"]);

    let proj = dummy_project(&tmp, vec![]);
    let diff = read_git_file_hunks(&proj, "keep_local.txt").unwrap();
    assert!(diff.has_staged_changes, "staged deletion must be detected");
    assert!(diff.has_unstaged_changes, "untracked local copy must be detected as unstaged/mixed");
    assert!(!diff.hunks.is_empty());
    assert!(diff.hunks.iter().all(|h| !h.can_revert));
    assert!(revert_git_file_hunk(&proj, "keep_local.txt", &diff.hunks[0].hunk_id).is_err());

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn file_advisories_excludes_hidden_and_converge_role_links() {
    use crate::models::{NodeLink, VirtualNode};

    let tmp = std::env::temp_dir().join(format!("ambervein_adv_filter_{}", Uuid::new_v4()));
    fs::create_dir_all(tmp.join("src")).unwrap();
    run_git(&tmp, &["init", "-b", "main"]);
    run_git(&tmp, &["config", "user.email", "test@ambervein.local"]);
    run_git(&tmp, &["config", "user.name", "AmberVein Test"]);

    fs::write(tmp.join("src/core.rs"), "pub fn run() {}\n").unwrap();
    run_git(&tmp, &["add", "."]);
    run_git(&tmp, &["commit", "-m", "init"]);
    fs::write(tmp.join("src/core.rs"), "pub fn run() { let _ = 1; }\n").unwrap();

    let mut proj = dummy_project(&tmp, vec![]);
    proj.hidden_nodes = vec!["docs/hidden.md".to_string()];
    proj.node_roles
        .insert("docs/converge_target.md".to_string(), NodeRole::Converge);
    proj.virtual_nodes.push(VirtualNode {
        id: "v-conv".to_string(),
        parent_path: "".to_string(),
        name: "Milestone".to_string(),
        display_name: None,
        is_dir: false,
        role: Some(NodeRole::Converge),
        created_at: "2026-01-01T00:00:00Z".to_string(),
    });
    proj.node_links = vec![
        NodeLink {
            id: "lnk-active".to_string(),
            from_path: "docs/spec.md".to_string(),
            to_path: "src/core.rs".to_string(),
            label: "Active Spec".to_string(),
            note: None,
            color: None,
            from_port: None,
            to_port: None,
            kind: Some(LinkKind::Logic),
            flow_state: None,
            sync_watch: None,
            created_at: "2026-01-01T00:00:00Z".to_string(),
        },
        NodeLink {
            id: "lnk-hidden".to_string(),
            from_path: "docs/hidden.md".to_string(),
            to_path: "src/core.rs".to_string(),
            label: "Hidden Link".to_string(),
            note: None,
            color: None,
            from_port: None,
            to_port: None,
            kind: Some(LinkKind::Logic),
            flow_state: None,
            sync_watch: None,
            created_at: "2026-01-01T00:00:00Z".to_string(),
        },
        NodeLink {
            id: "lnk-conv-role".to_string(),
            from_path: "src/core.rs".to_string(),
            to_path: "docs/converge_target.md".to_string(),
            label: "Converge Role Link".to_string(),
            note: None,
            color: None,
            from_port: None,
            to_port: None,
            kind: None,
            flow_state: None,
            sync_watch: None,
            created_at: "2026-01-01T00:00:00Z".to_string(),
        },
        NodeLink {
            id: "lnk-conv-virtual".to_string(),
            from_path: "src/core.rs".to_string(),
            to_path: "v-conv".to_string(),
            label: "Virtual Converge Link".to_string(),
            note: None,
            color: None,
            from_port: None,
            to_port: None,
            kind: None,
            flow_state: None,
            sync_watch: None,
            created_at: "2026-01-01T00:00:00Z".to_string(),
        },
    ];

    let diff = read_git_file_hunks(&proj, "src/core.rs").unwrap();
    let link_ids: Vec<&str> = diff
        .file_advisories
        .iter()
        .filter_map(|a| a.link_id.as_deref())
        .collect();
    assert_eq!(
        link_ids,
        vec!["lnk-active"],
        "Hidden and converge-role links must be excluded from file_advisories"
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn large_file_scan_thresholds_lfs_cjk_readonly_and_monorepo_scope() {
    let tmp = std::env::temp_dir().join(format!("ambervein_large_{}", Uuid::new_v4()));
    fs::create_dir_all(tmp.join("subproj/美术")).unwrap();
    fs::create_dir_all(tmp.join("sibling")).unwrap();

    run_git(&tmp, &["init", "-b", "main"]);
    run_git(&tmp, &["config", "user.email", "test@ambervein.local"]);
    run_git(&tmp, &["config", "user.name", "AmberVein Test"]);

    fs::write(tmp.join("subproj/init.txt"), "init\n").unwrap();
    fs::write(tmp.join("sibling/keep.txt"), "sibling\n").unwrap();
    run_git(&tmp, &["add", "."]);
    run_git(&tmp, &["commit", "-m", "init"]);

    // Create files around custom threshold (1024 bytes) to test quickly:
    // - subproj/small.bin: 512 bytes (below threshold)
    // - subproj/美术/主视觉 终稿.psd: 2048 bytes (above threshold, unguarded)
    // - subproj/tracked_big.fbx: 4096 bytes (above threshold, tracked via .gitattributes LFS)
    // - sibling/huge_other.bin: 8192 bytes (outside monorepo subproj, must NOT be reported)
    fs::write(tmp.join("subproj/small.bin"), vec![1u8; 512]).unwrap();
    fs::write(tmp.join("subproj/美术/主视觉 终稿.psd"), vec![2u8; 2048]).unwrap();
    fs::write(tmp.join("subproj/tracked_big.fbx"), vec![3u8; 4096]).unwrap();
    fs::write(tmp.join("sibling/huge_other.bin"), vec![4u8; 8192]).unwrap();
    fs::write(
        tmp.join(".gitattributes"),
        "*.fbx filter=lfs diff=lfs merge=lfs -text\n",
    )
    .unwrap();

    let sub_proj = dummy_project(&tmp.join("subproj"), vec![]);
    let report = scan_git_large_files(&sub_proj, None, Some(1024)).unwrap();

    assert!(report.is_git_repo);
    assert_eq!(report.threshold_bytes, 1024);
    assert_eq!(report.warnings.len(), 2, "Only subproj files >= 1024 bytes should warn");
    assert_eq!(report.blocking_count, 1, "LFS-tracked .fbx must not count as blocking");

    let psd_warn = report
        .warnings
        .iter()
        .find(|w| w.path == "美术/主视觉 终稿.psd")
        .expect("CJK PSD file warning missing");
    assert_eq!(psd_warn.size_bytes, 2048);
    assert!(psd_warn.is_untracked);
    assert!(!psd_warn.is_lfs_tracked);
    assert_eq!(psd_warn.suggested_gitignore_rule, "*.psd");
    assert_eq!(psd_warn.suggested_lfs_pattern, "git lfs track \"*.psd\"");

    let fbx_warn = report
        .warnings
        .iter()
        .find(|w| w.path == "tracked_big.fbx")
        .expect("LFS FBX warning missing");
    assert!(fbx_warn.is_lfs_tracked);

    // Strictly read-only: must NOT create `.gitignore`
    assert!(!tmp.join(".gitignore").exists());
    assert!(!tmp.join("subproj/.gitignore").exists());

    // Scoped path scan (directory recursion + traversal rejection)
    let scoped = scan_git_large_files(&sub_proj, Some(&["美术".to_string()]), Some(1024)).unwrap();
    assert_eq!(scoped.warnings.len(), 1);
    assert_eq!(scoped.warnings[0].path, "美术/主视觉 终稿.psd");
    assert!(scan_git_large_files(&sub_proj, Some(&["../sibling".to_string()]), Some(1024)).is_err());

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn checkpoint_create_unborn_cjk_roundtrip_and_large_file_guard() {
    let tmp = std::env::temp_dir().join(format!("ambervein_cp_create_{}", Uuid::new_v4()));
    fs::create_dir_all(tmp.join("docs")).unwrap();

    run_git(&tmp, &["init", "-b", "main"]);
    run_git(&tmp, &["config", "user.email", "test@ambervein.local"]);
    run_git(&tmp, &["config", "user.name", "AmberVein Test"]);

    let proj = dummy_project(&tmp, vec![]);

    // 1. Unborn HEAD with include_uncommitted=false must return clear error
    fs::write(tmp.join("docs/story_v1.md"), "第一章初稿\n").unwrap();
    let err = create_git_checkpoint(
        &proj,
        CreateCheckpointReq {
            label: "初稿存档".to_string(),
            note: None,
            include_uncommitted: false,
            paths: None,
            source: None,
            group_key: None,
            relative_path: None,
            allow_large_files: false,
        },
    )
    .expect_err("unborn HEAD without include_uncommitted must fail");
    assert!(err.to_string().contains("unborn HEAD"));

    // 2. Unborn HEAD with include_uncommitted=true commits & creates annotated tag with CJK metadata
    let res1 = create_git_checkpoint(
        &proj,
        CreateCheckpointReq {
            label: "角色设定定稿".to_string(),
            note: Some("第一行说明\n第二行「引号」与中文".to_string()),
            include_uncommitted: true,
            paths: None,
            source: Some(CheckpointSource::VersionFinal),
            group_key: Some("docs/story".to_string()),
            relative_path: Some("docs/story_v1.md".to_string()),
            allow_large_files: false,
        },
    )
    .unwrap();
    assert!(res1.created);
    assert!(!res1.blocked_by_large_files);
    assert!(res1.committed_hash.is_some());
    let cp1 = res1.checkpoint.expect("cp1");
    assert!(cp1.tag_name.starts_with("ambervein/cp/"));

    // Verify lossless roundtrip via list_git_checkpoints
    let listed = list_git_checkpoints(&proj, Some(20)).unwrap();
    assert!(listed.is_git_repo);
    assert_eq!(listed.branch.as_deref(), Some("main"));
    assert!(!listed.has_uncommitted_changes);
    assert_eq!(listed.checkpoints.len(), 1);
    assert_eq!(listed.checkpoints[0].label, "角色设定定稿");
    assert_eq!(
        listed.checkpoints[0].note,
        "第一行说明\n第二行「引号」与中文"
    );
    assert_eq!(listed.checkpoints[0].source, CheckpointSource::VersionFinal);
    assert_eq!(listed.checkpoints[0].group_key.as_deref(), Some("docs/story"));
    assert_eq!(
        listed.checkpoints[0].relative_path.as_deref(),
        Some("docs/story_v1.md")
    );
    assert!(listed.checkpoints[0].is_head);

    // 3. Large file (>= 10 MB) blocks creation WITHOUT touching Git index
    let big_file = tmp.join("docs/raw_render.psd");
    let f = File::create(&big_file).unwrap();
    f.set_len(DEFAULT_LARGE_FILE_THRESHOLD_BYTES + 1024).unwrap();
    drop(f);

    let blocked = create_git_checkpoint(
        &proj,
        CreateCheckpointReq {
            label: "包含大文件测试".to_string(),
            note: None,
            include_uncommitted: true,
            paths: None,
            source: Some(CheckpointSource::Manual),
            group_key: None,
            relative_path: None,
            allow_large_files: false,
        },
    )
    .unwrap();
    assert!(!blocked.created);
    assert!(blocked.blocked_by_large_files);
    let rep = blocked.large_file_report.expect("large file report");
    assert_eq!(rep.blocking_count, 1);
    assert_eq!(rep.warnings[0].path, "docs/raw_render.psd");
    // Verify index was NOT touched
    assert!(!is_path_in_index(&tmp, "docs/raw_render.psd"));
    assert!(!tmp.join(".gitignore").exists());

    // 4. Explicit override allow_large_files=true succeeds
    let forced = create_git_checkpoint(
        &proj,
        CreateCheckpointReq {
            label: "强制包含大文件".to_string(),
            note: None,
            include_uncommitted: true,
            paths: None,
            source: Some(CheckpointSource::Manual),
            group_key: None,
            relative_path: None,
            allow_large_files: true,
        },
    )
    .unwrap();
    assert!(forced.created);
    assert!(!forced.blocked_by_large_files);

    // 5. Clean tree create with include_uncommitted=false tags current HEAD without new commit
    let clean_tag = create_git_checkpoint(
        &proj,
        CreateCheckpointReq {
            label: "仅记录当前状态".to_string(),
            note: None,
            include_uncommitted: false,
            paths: None,
            source: Some(CheckpointSource::Manual),
            group_key: None,
            relative_path: None,
            allow_large_files: false,
        },
    )
    .unwrap();
    assert!(clean_tag.created);
    assert!(clean_tag.committed_hash.is_none());

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn checkpoint_restore_workspace_file_backup_monorepo_and_delete_guard() {
    let tmp = std::env::temp_dir().join(format!("ambervein_cp_restore_{}", Uuid::new_v4()));
    fs::create_dir_all(tmp.join("src")).unwrap();

    run_git(&tmp, &["init", "-b", "main"]);
    run_git(&tmp, &["config", "user.email", "test@ambervein.local"]);
    run_git(&tmp, &["config", "user.name", "AmberVein Test"]);

    fs::write(tmp.join("src/a.txt"), "alpha v1\n").unwrap();
    fs::write(tmp.join("src/b.txt"), "beta v1\n").unwrap();
    run_git(&tmp, &["add", "."]);
    run_git(&tmp, &["commit", "-m", "v1"]);

    // Create a non-checkpoint tag `v1.0.0` to verify delete guard
    run_git(&tmp, &["tag", "-a", "v1.0.0", "-m", "release"]);

    let proj = dummy_project(&tmp, vec![]);
    let cp_v1 = create_git_checkpoint(
        &proj,
        CreateCheckpointReq {
            label: "V1 Baseline".to_string(),
            note: None,
            include_uncommitted: false,
            paths: None,
            source: Some(CheckpointSource::VersionFinal),
            group_key: Some("src/a".to_string()),
            relative_path: Some("src/a.txt".to_string()),
            allow_large_files: false,
        },
    )
    .unwrap()
    .checkpoint
    .unwrap();

    // Advance repo: modify a.txt, delete b.txt, add c.txt
    fs::write(tmp.join("src/a.txt"), "alpha v2\n").unwrap();
    fs::remove_file(tmp.join("src/b.txt")).unwrap();
    fs::write(tmp.join("src/c.txt"), "gamma v2\n").unwrap();
    run_git(&tmp, &["add", "-A"]);
    run_git(&tmp, &["commit", "-m", "v2"]);

    // Also create an uncommitted dirty edit
    fs::write(tmp.join("src/a.txt"), "alpha dirty wip\n").unwrap();

    // 1. Restore without backup_dirty_first refuses and leaves disk untouched
    let refused = restore_git_checkpoint(
        &proj,
        RestoreCheckpointReq {
            tag_name: cp_v1.tag_name.clone(),
            mode: CheckpointRestoreMode::Workspace,
            relative_path: None,
            backup_dirty_first: false,
            allow_large_files_in_backup: false,
        },
    )
    .unwrap();
    assert!(!refused.restored);
    assert!(refused.requires_clean_or_backup);
    assert_eq!(refused.dirty_file_count, 1);
    assert_eq!(
        fs::read_to_string(tmp.join("src/a.txt")).unwrap(),
        "alpha dirty wip\n"
    );

    // 2. Restore with backup_dirty_first=true creates AutoBackup + forward commit on main (no detached HEAD!)
    let restored = restore_git_checkpoint(
        &proj,
        RestoreCheckpointReq {
            tag_name: cp_v1.tag_name.clone(),
            mode: CheckpointRestoreMode::Workspace,
            relative_path: None,
            backup_dirty_first: true,
            allow_large_files_in_backup: false,
        },
    )
    .unwrap();
    assert!(restored.restored);
    assert!(!restored.already_at_checkpoint);
    let backup_cp = restored.backup_checkpoint.expect("auto backup checkpoint");
    assert_eq!(backup_cp.source, CheckpointSource::AutoBackup);

    // Branch must still be `main` (not detached)
    assert_eq!(read_current_branch_name(&tmp).as_deref(), Some("main"));
    // Disk state must match V1 exactly: a.txt=v1, b.txt restored, c.txt removed
    assert_eq!(
        fs::read_to_string(tmp.join("src/a.txt")).unwrap().replace("\r\n", "\n"),
        "alpha v1\n"
    );
    assert_eq!(
        fs::read_to_string(tmp.join("src/b.txt")).unwrap().replace("\r\n", "\n"),
        "beta v1\n"
    );
    assert!(!tmp.join("src/c.txt").exists());
    // Previous backup commit must be an ancestor of HEAD (forward history preserved!)
    let mut anc_cmd = make_git_cmd(&tmp);
    anc_cmd.args(["merge-base", "--is-ancestor", &backup_cp.commit_hash, "HEAD"]);
    assert!(run_git_bounded(anc_cmd, GIT_CMD_TIMEOUT).unwrap().status.success());

    // 3. Restoring same checkpoint again reports already_at_checkpoint=true
    let again = restore_git_checkpoint(
        &proj,
        RestoreCheckpointReq {
            tag_name: cp_v1.tag_name.clone(),
            mode: CheckpointRestoreMode::Workspace,
            relative_path: None,
            backup_dirty_first: false,
            allow_large_files_in_backup: false,
        },
    )
    .unwrap();
    assert!(again.restored);
    assert!(again.already_at_checkpoint);

    // 4. Single-file restore (`mode: File`) from backup_cp restores only src/a.txt uncommitted
    let head_before_file_restore = read_head_commit_hash(&tmp).unwrap();
    let file_res = restore_git_checkpoint(
        &proj,
        RestoreCheckpointReq {
            tag_name: backup_cp.tag_name.clone(),
            mode: CheckpointRestoreMode::File,
            relative_path: Some("src/a.txt".to_string()),
            backup_dirty_first: false,
            allow_large_files_in_backup: false,
        },
    )
    .unwrap();
    assert!(file_res.restored);
    assert_eq!(
        fs::read_to_string(tmp.join("src/a.txt")).unwrap().replace("\r\n", "\n"),
        "alpha dirty wip\n"
    );
    assert_eq!(
        read_head_commit_hash(&tmp).unwrap(),
        head_before_file_restore,
        "single-file restore must NOT auto-commit"
    );
    // Dirty single-file restore without backup refuses
    let file_refused = restore_git_checkpoint(
        &proj,
        RestoreCheckpointReq {
            tag_name: cp_v1.tag_name.clone(),
            mode: CheckpointRestoreMode::File,
            relative_path: Some("src/a.txt".to_string()),
            backup_dirty_first: false,
            allow_large_files_in_backup: false,
        },
    )
    .unwrap();
    assert!(!file_refused.restored);
    assert!(file_refused.requires_clean_or_backup);

    // 5. Delete guard: rejects `v1.0.0`, allows `ambervein/cp/...`
    assert!(delete_git_checkpoint(&proj, "v1.0.0").is_err());
    assert!(git_ref_exists(&tmp, "refs/tags/v1.0.0"));
    delete_git_checkpoint(&proj, &cp_v1.tag_name).unwrap();
    assert!(!git_ref_exists(&tmp, &format!("refs/tags/{}", cp_v1.tag_name)));

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn checkpoint_monorepo_subtree_restore_preserves_siblings() {
    let tmp = std::env::temp_dir().join(format!("ambervein_cp_mono_{}", Uuid::new_v4()));
    fs::create_dir_all(tmp.join("subproj")).unwrap();
    fs::create_dir_all(tmp.join("other")).unwrap();

    run_git(&tmp, &["init", "-b", "main"]);
    run_git(&tmp, &["config", "user.email", "test@ambervein.local"]);
    run_git(&tmp, &["config", "user.name", "AmberVein Test"]);

    fs::write(tmp.join("subproj/app.txt"), "sub v1\n").unwrap();
    fs::write(tmp.join("other/sibling.txt"), "sib v1\n").unwrap();
    run_git(&tmp, &["add", "."]);
    run_git(&tmp, &["commit", "-m", "init mono"]);

    let sub_proj = dummy_project(&tmp.join("subproj"), vec![]);
    let cp1 = create_git_checkpoint(
        &sub_proj,
        CreateCheckpointReq {
            label: "Subproj V1".to_string(),
            note: None,
            include_uncommitted: false,
            paths: None,
            source: Some(CheckpointSource::Manual),
            group_key: None,
            relative_path: None,
            allow_large_files: false,
        },
    )
    .unwrap()
    .checkpoint
    .unwrap();

    // Advance both subproj and sibling
    fs::write(tmp.join("subproj/app.txt"), "sub v2\n").unwrap();
    fs::write(tmp.join("subproj/extra.txt"), "extra\n").unwrap();
    fs::write(tmp.join("other/sibling.txt"), "sib v2\n").unwrap();
    run_git(&tmp, &["add", "."]);
    run_git(&tmp, &["commit", "-m", "v2 both"]);

    // Restore subproj to cp1 -> subproj reverts to v1, sibling MUST remain sib v2!
    let res = restore_git_checkpoint(
        &sub_proj,
        RestoreCheckpointReq {
            tag_name: cp1.tag_name,
            mode: CheckpointRestoreMode::Workspace,
            relative_path: None,
            backup_dirty_first: false,
            allow_large_files_in_backup: false,
        },
    )
    .unwrap();
    assert!(res.restored);
    assert_eq!(
        fs::read_to_string(tmp.join("subproj/app.txt")).unwrap().replace("\r\n", "\n"),
        "sub v1\n"
    );
    assert!(!tmp.join("subproj/extra.txt").exists());
    assert_eq!(
        fs::read_to_string(tmp.join("other/sibling.txt")).unwrap().replace("\r\n", "\n"),
        "sib v2\n",
        "Monorepo sibling directory must NOT be clobbered"
    );
    assert_eq!(read_current_branch_name(&tmp).as_deref(), Some("main"));

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn monorepo_restore_missing_subtree_and_ignored_file_collision_guards() {
    let tmp = std::env::temp_dir().join(format!("ambervein_cp_p0_{}", Uuid::new_v4()));
    fs::create_dir_all(tmp.join("other")).unwrap();

    run_git(&tmp, &["init", "-b", "main"]);
    run_git(&tmp, &["config", "user.email", "test@ambervein.local"]);
    run_git(&tmp, &["config", "user.name", "AmberVein Test"]);

    // Commit 1: only `other/init.txt` exists (`subproj` does NOT exist yet!)
    fs::write(tmp.join("other/init.txt"), "root init\n").unwrap();
    run_git(&tmp, &["add", "."]);
    run_git(&tmp, &["commit", "-m", "commit before subproj"]);

    let root_proj = dummy_project(&tmp, vec![]);
    let cp_before_subproj = create_git_checkpoint(
        &root_proj,
        CreateCheckpointReq {
            label: "Before Subproj".to_string(),
            note: None,
            include_uncommitted: false,
            paths: None,
            source: Some(CheckpointSource::Manual),
            group_key: None,
            relative_path: None,
            allow_large_files: false,
        },
    )
    .unwrap()
    .checkpoint
    .unwrap();

    // Commit 2: add `subproj/app.txt` and `subproj/secret.local`
    fs::create_dir_all(tmp.join("subproj")).unwrap();
    fs::write(tmp.join("subproj/app.txt"), "sub v1\n").unwrap();
    fs::write(tmp.join("subproj/secret.local"), "tracked secret v1\n").unwrap();
    run_git(&tmp, &["add", "."]);
    run_git(&tmp, &["commit", "-m", "add subproj"]);

    let sub_proj = dummy_project(&tmp.join("subproj"), vec![]);
    let cp_with_secret = create_git_checkpoint(
        &sub_proj,
        CreateCheckpointReq {
            label: "With Secret".to_string(),
            note: None,
            include_uncommitted: false,
            paths: None,
            source: Some(CheckpointSource::Manual),
            group_key: None,
            relative_path: None,
            allow_large_files: false,
        },
    )
    .unwrap()
    .checkpoint
    .unwrap();

    // (a) Restoring `cp_before_subproj` from `subproj` MUST return Err and NEVER wipe `subproj/`
    let head_before = read_head_commit_hash(&tmp).unwrap();
    let err = restore_git_checkpoint(
        &sub_proj,
        RestoreCheckpointReq {
            tag_name: cp_before_subproj.tag_name,
            mode: CheckpointRestoreMode::Workspace,
            relative_path: None,
            backup_dirty_first: false,
            allow_large_files_in_backup: false,
        },
    )
    .expect_err("Restoring checkpoint missing project subtree must fail");
    assert!(err.to_string().contains("does not contain project directory"));
    assert!(tmp.join("subproj/app.txt").is_file());
    assert_eq!(read_head_commit_hash(&tmp).unwrap(), head_before);

    // (b) Remove `subproj/secret.local` from Git, add `*.local` to `.gitignore`, commit,
    //     then place an untracked ignored `subproj/secret.local` on disk.
    run_git(&tmp, &["rm", "subproj/secret.local"]);
    fs::write(tmp.join(".gitignore"), "*.local\n").unwrap();
    run_git(&tmp, &["add", ".gitignore"]);
    run_git(&tmp, &["commit", "-m", "ignore local secrets"]);
    fs::write(tmp.join("subproj/secret.local"), "MY PRECIOUS IGNORED DATA\n").unwrap();

    let head_before_collide = read_head_commit_hash(&tmp).unwrap();
    let collide_err = restore_git_checkpoint(
        &sub_proj,
        RestoreCheckpointReq {
            tag_name: cp_with_secret.tag_name,
            mode: CheckpointRestoreMode::Workspace,
            relative_path: None,
            backup_dirty_first: false,
            allow_large_files_in_backup: false,
        },
    )
    .expect_err("Monorepo restore must refuse to clobber colliding ignored file");
    assert!(collide_err.to_string().contains("secret.local"));
    assert_eq!(
        fs::read_to_string(tmp.join("subproj/secret.local"))
            .unwrap()
            .replace("\r\n", "\n"),
        "MY PRECIOUS IGNORED DATA\n"
    );
    assert_eq!(read_head_commit_hash(&tmp).unwrap(), head_before_collide);

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn single_file_restore_blocks_ignored_file_and_directory_collisions() {
    let tmp = std::env::temp_dir().join(format!("ambervein_cp_p1_file_{}", Uuid::new_v4()));
    fs::create_dir_all(tmp.join("assets")).unwrap();

    run_git(&tmp, &["init", "-b", "main"]);
    run_git(&tmp, &["config", "user.email", "test@ambervein.local"]);
    run_git(&tmp, &["config", "user.name", "AmberVein Test"]);

    fs::write(tmp.join("assets/config.local"), "tracked v1\n").unwrap();
    fs::write(tmp.join("assets/doc.txt"), "doc v1\n").unwrap();
    run_git(&tmp, &["add", "."]);
    run_git(&tmp, &["commit", "-m", "v1"]);

    let proj = dummy_project(&tmp, vec![]);
    let cp1 = create_git_checkpoint(
        &proj,
        CreateCheckpointReq {
            label: "File Guard V1".to_string(),
            note: None,
            include_uncommitted: false,
            paths: None,
            source: Some(CheckpointSource::Manual),
            group_key: None,
            relative_path: None,
            allow_large_files: false,
        },
    )
    .unwrap()
    .checkpoint
    .unwrap();

    // 1. Remove `assets/config.local`, ignore `*.local`, create local ignored file on disk
    run_git(&tmp, &["rm", "assets/config.local"]);
    fs::write(tmp.join(".gitignore"), "*.local\n").unwrap();
    run_git(&tmp, &["add", ".gitignore"]);
    run_git(&tmp, &["commit", "-m", "remove and ignore config.local"]);
    fs::write(tmp.join("assets/config.local"), "DO NOT OVERWRITE\n").unwrap();

    let ign_err = restore_git_checkpoint(
        &proj,
        RestoreCheckpointReq {
            tag_name: cp1.tag_name.clone(),
            mode: CheckpointRestoreMode::File,
            relative_path: Some("assets/config.local".to_string()),
            backup_dirty_first: false,
            allow_large_files_in_backup: false,
        },
    )
    .expect_err("Single-file restore must refuse to overwrite ignored local file");
    assert!(ign_err.to_string().contains("git-ignored"));
    assert_eq!(
        fs::read_to_string(tmp.join("assets/config.local"))
            .unwrap()
            .replace("\r\n", "\n"),
        "DO NOT OVERWRITE\n"
    );

    // 2. Replace `assets/doc.txt` with a directory containing an untracked file
    run_git(&tmp, &["rm", "assets/doc.txt"]);
    run_git(&tmp, &["commit", "-m", "remove doc.txt"]);
    fs::create_dir_all(tmp.join("assets/doc.txt")).unwrap();
    fs::write(tmp.join("assets/doc.txt/nested.txt"), "keep me\n").unwrap();

    let dir_err = restore_git_checkpoint(
        &proj,
        RestoreCheckpointReq {
            tag_name: cp1.tag_name,
            mode: CheckpointRestoreMode::File,
            relative_path: Some("assets/doc.txt".to_string()),
            backup_dirty_first: false,
            allow_large_files_in_backup: false,
        },
    )
    .expect_err("Single-file restore must refuse when directory exists at target path");
    assert!(dir_err.to_string().contains("directory"));
    assert!(tmp.join("assets/doc.txt/nested.txt").is_file());

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn checkpoint_create_identity_precheck_unborn_scope_and_comment_char_roundtrip() {
    let tmp = std::env::temp_dir().join(format!("ambervein_cp_p1_meta_{}", Uuid::new_v4()));
    fs::create_dir_all(tmp.join("subproj")).unwrap();
    fs::create_dir_all(tmp.join("sibling")).unwrap();

    run_git(&tmp, &["init", "-b", "main"]);
    // Force empty identity locally to override any machine-global user.name / user.email
    run_git(&tmp, &["config", "user.name", ""]);
    run_git(&tmp, &["config", "user.email", ""]);

    fs::write(tmp.join("subproj/a.txt"), "hello\n").unwrap();
    let sub_proj = dummy_project(&tmp.join("subproj"), vec![]);

    // 1. Missing Git identity must fail BEFORE `git add`, leaving index clean!
    let id_err = create_git_checkpoint(
        &sub_proj,
        CreateCheckpointReq {
            label: "Should Fail No Identity".to_string(),
            note: None,
            include_uncommitted: true,
            paths: None,
            source: Some(CheckpointSource::Manual),
            group_key: None,
            relative_path: None,
            allow_large_files: false,
        },
    )
    .expect_err("Missing identity must fail upfront");
    assert!(id_err.to_string().contains("user.name"));
    assert!(
        !is_path_in_index(&tmp, "subproj/a.txt"),
        "Index must NOT be mutated when Git identity is missing"
    );

    // Configure identity now, stage an unrelated sibling file on unborn HEAD
    run_git(&tmp, &["config", "user.name", "AmberVein Test"]);
    run_git(&tmp, &["config", "user.email", "test@ambervein.local"]);
    fs::write(tmp.join("sibling/secret.txt"), "unrelated staged\n").unwrap();
    run_git(&tmp, &["add", "sibling/secret.txt"]);

    // 2. Unborn HEAD with unrelated staged sibling file must refuse before staging subproj!
    let scope_err = create_git_checkpoint(
        &sub_proj,
        CreateCheckpointReq {
            label: "Scoped Unborn".to_string(),
            note: None,
            include_uncommitted: true,
            paths: None,
            source: Some(CheckpointSource::Manual),
            group_key: None,
            relative_path: None,
            allow_large_files: false,
        },
    )
    .expect_err("Scoped checkpoint on unborn HEAD with unrelated staged file must fail");
    assert!(scope_err.to_string().contains("unrelated file"));
    assert!(!is_path_in_index(&tmp, "subproj/a.txt"));

    // 3. Test `--cleanup=verbatim` + `rfind` metadata parsing under `core.commentChar = -`
    run_git(&tmp, &["commit", "-m", "initial commit"]);
    run_git(&tmp, &["config", "core.commentChar", "-"]);

    let tricky_note = concat!(
        "# Heading line that must survive\n",
        "- Dash bullet line that would be stripped without verbatim\n",
        "---AMBERVEIN-CHECKPOINT-META-START---\n",
        "{\"version\":1,\"label\":\"SPOOFED\",\"note\":\"\",\"source\":\"manual\",\"created_at\":\"2000-01-01T00:00:00Z\"}\n",
        "---AMBERVEIN-CHECKPOINT-META-END---\n",
        "Real trailing line"
    );
    let created = create_git_checkpoint(
        &sub_proj,
        CreateCheckpointReq {
            label: "Verbatim Marker Test".to_string(),
            note: Some(tricky_note.to_string()),
            include_uncommitted: true,
            paths: None,
            source: Some(CheckpointSource::VersionFinal),
            group_key: Some("subproj/a".to_string()),
            relative_path: Some("a.txt".to_string()),
            allow_large_files: false,
        },
    )
    .unwrap();
    assert!(created.created);

    let listed = list_git_checkpoints(&sub_proj, Some(10)).unwrap();
    assert_eq!(listed.checkpoints.len(), 1);
    let cp = &listed.checkpoints[0];
    assert_eq!(cp.label, "Verbatim Marker Test", "Spoofed marker in note must NOT override real metadata");
    assert_eq!(cp.note, tricky_note);
    assert_eq!(cp.source, CheckpointSource::VersionFinal);
    assert_eq!(cp.group_key.as_deref(), Some("subproj/a"));
    assert_eq!(cp.relative_path.as_deref(), Some("a.txt"));

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn stage_unstage_handles_normal_unborn_and_deleted() {
    let tmp = std::env::temp_dir().join(format!("av_git_stage_{}", Uuid::new_v4()));
    fs::create_dir_all(tmp.join("src")).unwrap();
    run_git(&tmp, &["init"]);
    run_git(&tmp, &["config", "user.name", "Tester"]);
    run_git(&tmp, &["config", "user.email", "tester@example.com"]);

    let proj = dummy_project(&tmp, vec!["src/locked.rs".to_string()]);
    fs::write(tmp.join("src/locked.rs"), "pub fn a() {}\n").unwrap();
    fs::write(tmp.join("src/normal.rs"), "pub fn b() {}\n").unwrap();

    // 1. Unborn HEAD: stage & unstage cleanly
    let st1 = stage_git_paths(
        &proj,
        StageGitPathsReq {
            paths: vec!["src/locked.rs".to_string(), "src/normal.rs".to_string()],
            allow_large_files: false,
        },
    )
    .unwrap();
    assert!(st1.staged);
    assert!(!st1.blocked_by_large_files);
    let ws1 = st1.workspace.unwrap();
    assert!(ws1.files.iter().any(|f| f.path == "src/locked.rs" && f.staged));
    assert!(ws1.files.iter().any(|f| f.path == "src/normal.rs" && f.staged));

    let unst1 = unstage_git_paths(&proj, &["src/locked.rs".to_string()]).unwrap();
    assert!(!unst1.staged);
    let ws_un1 = unst1.workspace.unwrap();
    assert!(ws_un1
        .files
        .iter()
        .any(|f| f.path == "src/locked.rs" && !f.staged));
    assert!(ws_un1
        .files
        .iter()
        .any(|f| f.path == "src/normal.rs" && f.staged));

    // 2. Commit normal.rs, then modify and delete tracked file
    let c1 = commit_git_staged(
        &proj,
        CommitGitReq {
            message: "feat(src): initial commit\n\n- Line with # hash and 中文/日本語".to_string(),
            allow_large_files: false,
            bind_todo_ids: None,
            bind_review_ids: None,
        },
    )
    .unwrap();
    assert!(c1.committed);
    assert_eq!(c1.committed_files, vec!["src/normal.rs".to_string()]);
    assert_eq!(c1.subject.as_deref(), Some("feat(src): initial commit"));

    // Verify verbatim message preserved `#` line and CJK
    let log = read_git_node_log(&proj, "src/normal.rs", Some(5)).unwrap();
    assert_eq!(log.commits.len(), 1);
    assert!(log.commits[0].body.contains("# hash"));
    assert!(log.commits[0].body.contains("中文/日本語"));

    // Delete tracked file on disk and stage the deletion cleanly
    fs::remove_file(tmp.join("src/normal.rs")).unwrap();
    let st_del = stage_git_paths(
        &proj,
        StageGitPathsReq {
            paths: vec!["src/normal.rs".to_string()],
            allow_large_files: false,
        },
    )
    .unwrap();
    assert!(st_del.staged);
    let ws_del = st_del.workspace.unwrap();
    assert!(ws_del
        .files
        .iter()
        .any(|f| f.path == "src/normal.rs" && f.kind == GitFileKind::Deleted && f.staged));

    // Unstage deletion on normal HEAD
    let unst_del = unstage_git_paths(&proj, &["src/normal.rs".to_string()]).unwrap();
    let ws_undel = unst_del.workspace.unwrap();
    assert!(ws_undel
        .files
        .iter()
        .any(|f| f.path == "src/normal.rs" && f.kind == GitFileKind::Deleted && !f.staged));

    // Traversal path must be rejected
    assert!(stage_git_paths(
        &proj,
        StageGitPathsReq {
            paths: vec!["../outside.txt".to_string()],
            allow_large_files: false,
        }
    )
    .is_err());

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn stage_and_commit_block_large_files_without_touching_gitignore() {
    let tmp = std::env::temp_dir().join(format!("av_git_large_stage_{}", Uuid::new_v4()));
    fs::create_dir_all(tmp.join("assets")).unwrap();
    run_git(&tmp, &["init"]);
    run_git(&tmp, &["config", "user.name", "Tester"]);
    run_git(&tmp, &["config", "user.email", "tester@example.com"]);

    let proj = dummy_project(&tmp, vec![]);
    // Create 10.5 MB file
    let big = vec![0x42u8; (DEFAULT_LARGE_FILE_THRESHOLD_BYTES as usize) + 512 * 1024];
    fs::write(tmp.join("assets/huge.bin"), &big).unwrap();

    // 1. Stage blocked by large-file guard; index must remain clean and .gitignore untouched
    let blocked_stage = stage_git_paths(
        &proj,
        StageGitPathsReq {
            paths: vec!["assets/huge.bin".to_string()],
            allow_large_files: false,
        },
    )
    .unwrap();
    assert!(!blocked_stage.staged);
    assert!(blocked_stage.blocked_by_large_files);
    assert_eq!(
        blocked_stage.large_file_report.as_ref().unwrap().blocking_count,
        1
    );
    assert!(!is_path_in_index(&tmp, "assets/huge.bin"));
    assert!(!tmp.join(".gitignore").exists());

    // 2. Explicit override stages it
    let allowed_stage = stage_git_paths(
        &proj,
        StageGitPathsReq {
            paths: vec!["assets/huge.bin".to_string()],
            allow_large_files: true,
        },
    )
    .unwrap();
    assert!(allowed_stage.staged);
    assert!(is_path_in_index(&tmp, "assets/huge.bin"));

    // 3. Commit blocked by large-file guard unless allow_large_files == true
    let blocked_commit = commit_git_staged(
        &proj,
        CommitGitReq {
            message: "chore(assets): add huge binary".to_string(),
            allow_large_files: false,
            bind_todo_ids: None,
            bind_review_ids: None,
        },
    )
    .unwrap();
    assert!(!blocked_commit.committed);
    assert!(blocked_commit.blocked_by_large_files);
    assert!(!has_valid_head(&tmp));
    assert!(!tmp.join(".gitignore").exists());

    // 4. Commit with explicit override succeeds
    let ok_commit = commit_git_staged(
        &proj,
        CommitGitReq {
            message: "chore(assets): add huge binary".to_string(),
            allow_large_files: true,
            bind_todo_ids: None,
            bind_review_ids: None,
        },
    )
    .unwrap();
    assert!(ok_commit.committed);
    assert!(ok_commit.commit_hash.is_some());
    assert!(!tmp.join(".gitignore").exists());

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn commit_prechecks_identity_empty_staged_and_monorepo_unborn_isolation() {
    let tmp = std::env::temp_dir().join(format!("av_git_monorepo_commit_{}", Uuid::new_v4()));
    let sub = tmp.join("subproj");
    fs::create_dir_all(&sub).unwrap();
    run_git(&tmp, &["init"]);

    let sub_proj = dummy_project(&sub, vec![]);
    fs::write(tmp.join("sibling.txt"), "sibling").unwrap();
    fs::write(sub.join("app.rs"), "fn main() {}").unwrap();

    // 0. Missing Git identity must fail upfront before touching anything
    run_git(&tmp, &["config", "user.name", ""]);
    run_git(&tmp, &["config", "user.email", ""]);
    let id_err = commit_git_staged(
        &sub_proj,
        CommitGitReq {
            message: "feat: should fail without identity".to_string(),
            allow_large_files: false,
            bind_todo_ids: None,
            bind_review_ids: None,
        },
    )
    .expect_err("Missing identity must fail upfront");
    assert!(id_err.to_string().contains("user.name"));
    assert!(!is_path_in_index(&tmp, "subproj/app.rs"));

    // 1. No staged changes -> error (after identity configured)
    run_git(&tmp, &["config", "user.name", "Tester"]);
    run_git(&tmp, &["config", "user.email", "tester@example.com"]);
    let empty_err = commit_git_staged(
        &sub_proj,
        CommitGitReq {
            message: "feat: nothing staged".to_string(),
            allow_large_files: false,
            bind_todo_ids: None,
            bind_review_ids: None,
        },
    )
    .unwrap_err();
    assert!(empty_err.to_string().contains("No staged changes"));

    // 2. Monorepo unborn HEAD with sibling staged outside prefix -> refuse cleanly
    run_git(&tmp, &["add", "sibling.txt"]);
    let st = stage_git_paths(
        &sub_proj,
        StageGitPathsReq {
            paths: vec!["app.rs".to_string()],
            allow_large_files: false,
        },
    )
    .unwrap();
    assert!(st.staged);

    let unborn_err = commit_git_staged(
        &sub_proj,
        CommitGitReq {
            message: "feat(subproj): add app".to_string(),
            allow_large_files: false,
            bind_todo_ids: None,
            bind_review_ids: None,
        },
    )
    .unwrap_err();
    assert!(unborn_err.to_string().contains("sibling.txt"));
    assert!(!has_valid_head(&tmp));

    // 3. Unstage sibling, commit subproj cleanly, then check path-scoped node log on monorepo
    run_git(&tmp, &["rm", "--cached", "sibling.txt"]);
    let committed = commit_git_staged(
        &sub_proj,
        CommitGitReq {
            message: "feat(subproj): add app.rs".to_string(),
            allow_large_files: false,
            bind_todo_ids: None,
            bind_review_ids: None,
        },
    )
    .unwrap();
    assert!(committed.committed);
    assert_eq!(committed.committed_files, vec!["app.rs".to_string()]);

    // Commit sibling separately; subproj node log must NOT include sibling commit
    run_git(&tmp, &["add", "sibling.txt"]);
    run_git(&tmp, &["commit", "-m", "chore: sibling only"]);

    let node_log = read_git_node_log(&sub_proj, "app.rs", Some(10)).unwrap();
    assert_eq!(node_log.commits.len(), 1);
    assert_eq!(node_log.commits[0].subject, "feat(subproj): add app.rs");
    assert_eq!(node_log.commits[0].files, vec!["app.rs".to_string()]);

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn normal_head_monorepo_refuses_staged_sibling_and_never_commits_unstaged_edits() {
    let tmp = std::env::temp_dir().join(format!("av_git_p0_monorepo_{}", Uuid::new_v4()));
    let sub = tmp.join("subproj");
    fs::create_dir_all(&sub).unwrap();
    run_git(&tmp, &["init"]);
    run_git(&tmp, &["config", "user.name", "Tester"]);
    run_git(&tmp, &["config", "user.email", "tester@example.com"]);

    fs::write(tmp.join("sibling.txt"), "v1").unwrap();
    fs::write(sub.join("staged.rs"), "v1").unwrap();
    fs::write(sub.join("unstaged.rs"), "v1").unwrap();
    run_git(&tmp, &["add", "."]);
    run_git(&tmp, &["commit", "-m", "initial"]);

    let head_before = read_head_commit_hash(&tmp).unwrap();
    let sub_proj = dummy_project(&sub, vec![]);

    // Stage sibling outside prefix + stage one in-scope file + leave another in-scope file unstaged
    fs::write(tmp.join("sibling.txt"), "v2-sibling").unwrap();
    run_git(&tmp, &["add", "sibling.txt"]);
    fs::write(sub.join("staged.rs"), "v2-staged").unwrap();
    run_git(&tmp, &["add", "subproj/staged.rs"]);
    fs::write(sub.join("unstaged.rs"), "v2-unstaged").unwrap();

    let err = commit_git_staged(
        &sub_proj,
        CommitGitReq {
            message: "feat(subproj): should refuse due to sibling".to_string(),
            allow_large_files: false,
            bind_todo_ids: None,
            bind_review_ids: None,
        },
    )
    .expect_err("Normal-HEAD monorepo must refuse when sibling file outside prefix is staged");
    assert!(err.to_string().contains("sibling.txt"));

    // HEAD must remain unchanged and neither staged nor unstaged files were committed
    assert_eq!(read_head_commit_hash(&tmp).unwrap(), head_before);
    let ws = inspect_git_workspace(&sub_proj);
    assert!(ws.files.iter().any(|f| f.path == "staged.rs" && f.staged));
    assert!(ws.files.iter().any(|f| f.path == "unstaged.rs" && !f.staged && f.unstaged));

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn commit_large_file_guard_inspects_index_blobs_for_ad_md_and_mm_cases() {
    let tmp = std::env::temp_dir().join(format!("av_git_p1_idx_large_{}", Uuid::new_v4()));
    fs::create_dir_all(tmp.join("assets")).unwrap();
    run_git(&tmp, &["init"]);
    run_git(&tmp, &["config", "user.name", "Tester"]);
    run_git(&tmp, &["config", "user.email", "tester@example.com"]);

    fs::write(tmp.join("assets/doc.bin"), b"initial small").unwrap();
    run_git(&tmp, &["add", "."]);
    run_git(&tmp, &["commit", "-m", "initial"]);

    let proj = dummy_project(&tmp, vec![]);
    let big = vec![0x5Au8; (DEFAULT_LARGE_FILE_THRESHOLD_BYTES as usize) + 256 * 1024];

    // Case (a): AD — stage >=10MB new file, then delete it from working tree on disk!
    fs::write(tmp.join("assets/deleted_after_stage.bin"), &big).unwrap();
    run_git(&tmp, &["add", "assets/deleted_after_stage.bin"]);
    fs::remove_file(tmp.join("assets/deleted_after_stage.bin")).unwrap();

    let ad_blocked = commit_git_staged(
        &proj,
        CommitGitReq {
            message: "chore: AD large blob must block".to_string(),
            allow_large_files: false,
            bind_todo_ids: None,
            bind_review_ids: None,
        },
    )
    .unwrap();
    assert!(!ad_blocked.committed);
    assert!(ad_blocked.blocked_by_large_files);
    assert_eq!(
        ad_blocked.large_file_report.as_ref().unwrap().blocking_count,
        1
    );
    assert_eq!(
        ad_blocked.large_file_report.as_ref().unwrap().warnings[0].path,
        "assets/deleted_after_stage.bin"
    );
    assert!(!tmp.join(".gitignore").exists());

    // Unstage AD entry, then test MD (modify tracked file to >=10MB, stage, then delete on disk)
    run_git(&tmp, &["reset", "-q", "HEAD", "--", "assets/deleted_after_stage.bin"]);
    fs::write(tmp.join("assets/doc.bin"), &big).unwrap();
    run_git(&tmp, &["add", "assets/doc.bin"]);
    fs::remove_file(tmp.join("assets/doc.bin")).unwrap();

    let md_blocked = commit_git_staged(
        &proj,
        CommitGitReq {
            message: "chore: MD large blob must block".to_string(),
            allow_large_files: false,
            bind_todo_ids: None,
            bind_review_ids: None,
        },
    )
    .unwrap();
    assert!(!md_blocked.committed);
    assert!(md_blocked.blocked_by_large_files);
    assert_eq!(
        md_blocked.large_file_report.as_ref().unwrap().blocking_count,
        1
    );

    // Case (b): MM — stage 1KB change, then overwrite working tree with 15MB unstaged edit!
    run_git(&tmp, &["reset", "-q", "HEAD", "--", "assets/doc.bin"]);
    let small = vec![b'a'; 1024];
    fs::write(tmp.join("assets/doc.bin"), &small).unwrap();
    run_git(&tmp, &["add", "assets/doc.bin"]);
    let huge_unstaged = vec![0x77u8; (DEFAULT_LARGE_FILE_THRESHOLD_BYTES as usize) + 5 * 1024 * 1024];
    fs::write(tmp.join("assets/doc.bin"), &huge_unstaged).unwrap();

    let mm_ok = commit_git_staged(
        &proj,
        CommitGitReq {
            message: "feat(assets): commit small staged blob only".to_string(),
            allow_large_files: false,
            bind_todo_ids: None,
            bind_review_ids: None,
        },
    )
    .unwrap();
    assert!(
        mm_ok.committed,
        "MM small staged blob + large unstaged worktree file must NOT falsely block"
    );
    assert!(!mm_ok.blocked_by_large_files);
    // Verify working tree still has the unstaged 15MB modification
    let ws = inspect_git_workspace(&proj);
    assert!(ws.files.iter().any(|f| f.path == "assets/doc.bin" && !f.staged && f.unstaged));

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn stage_directory_ignores_clean_committed_large_files() {
    let tmp = std::env::temp_dir().join(format!("av_git_p1_dir_clean_large_{}", Uuid::new_v4()));
    fs::create_dir_all(tmp.join("folder")).unwrap();
    run_git(&tmp, &["init"]);
    run_git(&tmp, &["config", "user.name", "Tester"]);
    run_git(&tmp, &["config", "user.email", "tester@example.com"]);

    // Commit a >=10MB file and a small markdown file
    let big = vec![0x33u8; (DEFAULT_LARGE_FILE_THRESHOLD_BYTES as usize) + 256 * 1024];
    fs::write(tmp.join("folder/committed_big.bin"), &big).unwrap();
    fs::write(tmp.join("folder/notes.md"), "# v1\n").unwrap();
    run_git(&tmp, &["add", "."]);
    run_git(&tmp, &["commit", "-m", "initial with big file"]);

    // Now modify ONLY the 1KB markdown file inside the same folder
    fs::write(tmp.join("folder/notes.md"), "# v2 updated\n").unwrap();
    let proj = dummy_project(&tmp, vec![]);

    let res = stage_git_paths(
        &proj,
        StageGitPathsReq {
            paths: vec!["folder".to_string()],
            allow_large_files: false,
        },
    )
    .unwrap();
    assert!(
        res.staged,
        "Staging folder with only small dirty edit must NOT falsely block on clean committed large file"
    );
    assert!(!res.blocked_by_large_files);
    let ws = res.workspace.unwrap();
    assert!(ws.files.iter().any(|f| f.path == "folder/notes.md" && f.staged));

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn unstage_staged_rename_resets_both_old_and_new_paths() {
    let tmp = std::env::temp_dir().join(format!("av_git_p1_rename_unstage_{}", Uuid::new_v4()));
    fs::create_dir_all(&tmp).unwrap();
    run_git(&tmp, &["init"]);
    run_git(&tmp, &["config", "user.name", "Tester"]);
    run_git(&tmp, &["config", "user.email", "tester@example.com"]);

    fs::write(tmp.join("old.txt"), "hello rename world\nline 2\n").unwrap();
    run_git(&tmp, &["add", "."]);
    run_git(&tmp, &["commit", "-m", "initial"]);

    run_git(&tmp, &["mv", "old.txt", "new.txt"]);
    let proj = dummy_project(&tmp, vec![]);
    let before = inspect_git_workspace(&proj);
    assert!(before
        .files
        .iter()
        .any(|f| f.path == "new.txt" && f.kind == GitFileKind::Renamed && f.staged));

    // Unstage using only the destination path reported by status (`new.txt`)
    let res = unstage_git_paths(&proj, &["new.txt".to_string()]).unwrap();
    let after = res.workspace.unwrap();
    assert!(
        !after.files.iter().any(|f| f.staged),
        "Neither new.txt nor old.txt may remain staged after unstaging a rename: {:?}",
        after.files
    );
    assert!(after
        .files
        .iter()
        .any(|f| f.path == "old.txt" && f.kind == GitFileKind::Deleted && !f.staged));
    assert!(after
        .files
        .iter()
        .any(|f| f.path == "new.txt" && f.kind == GitFileKind::Untracked && !f.staged));

    let _ = fs::remove_dir_all(&tmp);
}

fn find_file_node<'a>(node: &'a crate::models::FileNode, rel: &str) -> Option<&'a crate::models::FileNode> {
    if node.relative_path == rel {
        return Some(node);
    }
    for ch in &node.children {
        if let Some(found) = find_file_node(ch, rel) {
            return Some(found);
        }
    }
    None
}

#[test]
fn time_machine_multi_commit_evolution_is_purely_read_only_and_accurate() {
    let tmp = std::env::temp_dir().join(format!("av_tm_evolve_{}", Uuid::new_v4()));
    fs::create_dir_all(tmp.join("docs")).unwrap();
    fs::create_dir_all(tmp.join("src")).unwrap();
    run_git(&tmp, &["init", "-b", "main"]);
    run_git(&tmp, &["config", "user.name", "TimeMachine Tester"]);
    run_git(&tmp, &["config", "user.email", "tm@ambervein.local"]);

    // Commit 1: early repo without `.ambervein/`, with versioned docs
    fs::write(tmp.join("docs/spec_v1.md"), "# Spec v1\n").unwrap();
    fs::write(tmp.join("docs/spec_v2.md"), "# Spec v2\n").unwrap();
    fs::write(tmp.join("src/engine.rs"), "pub fn v1() {}\n").unwrap();
    run_git(&tmp, &["add", "."]);
    run_git(&tmp, &["commit", "-m", "chore: initial docs and engine"]);
    let c1 = read_head_commit_hash(&tmp).unwrap();

    // Commit 2: introduce `.ambervein/` with 30% stage, alias, pinned final, node link, and a deleted-later file
    fs::write(tmp.join("src/legacy_only_c2.rs"), "pub fn legacy() {}\n").unwrap();
    let mut p2 = dummy_project(&tmp, vec![]);
    p2.name = "EvolutionProj".to_string();
    p2.stages.push(crate::models::BusinessStage {
        id: "stage-core".to_string(),
        name: "核心研发".to_string(),
        status: StageStatus::InProgress,
        owner: "Tester".to_string(),
        progress: 30,
        order: 0,
        start_date: None,
        due_date: None,
        color: "#f59e0b".to_string(),
        deliverables: vec![],
    });
    p2.node_aliases
        .insert("src/engine.rs".to_string(), "核心引擎".to_string());
    p2.node_stage_links
        .insert("src/engine.rs".to_string(), "stage-core".to_string());
    p2.version_finals
        .insert("docs::spec.md".to_string(), "docs/spec_v1.md".to_string());
    p2.node_links.push(crate::models::NodeLink {
        id: "lnk-1".to_string(),
        from_path: "docs/spec_v1.md".to_string(),
        to_path: "src/engine.rs".to_string(),
        label: "驱动".to_string(),
        note: None,
        color: Some("#f59e0b".to_string()),
        from_port: None,
        to_port: None,
        kind: None,
        flow_state: None,
        sync_watch: None,
        created_at: Utc::now().to_rfc3339(),
    });
    p2.todos.push(crate::models::TodoItem {
        id: "todo-1".to_string(),
        title: "Build core".to_string(),
        node_path: Some("src/engine.rs".to_string()),
        stage_id: Some("stage-core".to_string()),
        status: TodoStatus::Done,
        priority: crate::models::TodoPriority::High,
        assignee: "Tester".to_string(),
        start_date: None,
        due_date: None,
        tags: vec![],
        created_at: Utc::now().to_rfc3339(),
        updated_at: Utc::now().to_rfc3339(),
        context: None,
        commit_hash: None,
        review_id: None,
        dispatch_mode: Default::default(),
        claimed_by: None,
        claimed_at: None,
        worktree_branch: None,
        related_docs: vec![],
        verification_matrix: vec![],
        review_pins: vec![],
        evidences: vec![],
    });
    crate::git_store::save_project_to_git_store(&p2).unwrap();
    run_git(&tmp, &["add", "."]);
    run_git(&tmp, &["commit", "-m", "feat: add ambervein semantic layer"]);
    let c2 = read_head_commit_hash(&tmp).unwrap();

    // Create Step 5 checkpoint on Commit 2
    let cp_res = create_git_checkpoint(
        &p2,
        CreateCheckpointReq {
            label: "M1 Milestone".to_string(),
            note: Some("First semantic milestone".to_string()),
            include_uncommitted: false,
            paths: None,
            source: Some(CheckpointSource::Manual),
            group_key: None,
            relative_path: None,
            allow_large_files: false,
        },
    )
    .unwrap();
    assert!(cp_res.created);

    // Commit 3: delete legacy_only_c2.rs, add new file, update stage to 90%, rename alias
    fs::remove_file(tmp.join("src/legacy_only_c2.rs")).unwrap();
    fs::write(tmp.join("src/new_c3.rs"), "pub fn newer() {}\n").unwrap();
    let mut p3 = p2.clone();
    p3.stages[0].progress = 90;
    p3.node_aliases
        .insert("src/engine.rs".to_string(), "新一代引擎".to_string());
    crate::git_store::save_project_to_git_store(&p3).unwrap();
    run_git(&tmp, &["add", "-A"]);
    run_git(&tmp, &["commit", "-m", "feat: evolve to v3"]);
    let c3 = read_head_commit_hash(&tmp).unwrap();

    // Also leave an unstaged dirty edit on disk to prove Time Machine NEVER touches working tree!
    fs::write(tmp.join("src/engine.rs"), "// dirty working tree content\n").unwrap();
    let status_before_cmd = {
        let mut cmd = make_git_cmd(&tmp);
        cmd.args(["status", "--porcelain"]);
        run_git_bounded(cmd, GIT_CMD_TIMEOUT).unwrap().stdout
    };

    // Verify Time Machine Index (oldest -> newest)
    let idx = list_git_time_machine_frames(&p3, Some(60)).unwrap();
    assert!(idx.is_git_repo);
    assert_eq!(idx.total_loaded, 3);
    assert!(!idx.has_more);
    assert_eq!(idx.ambervein_frame_count, 2);
    assert_eq!(idx.checkpoint_frame_count, 1);
    assert_eq!(idx.frames[0].hash, c1);
    assert!(!idx.frames[0].has_ambervein_snapshot);
    assert!(!idx.frames[0].ambervein_changed);
    assert!(idx.frames[0].checkpoints.is_empty());

    assert_eq!(idx.frames[1].hash, c2);
    assert!(idx.frames[1].has_ambervein_snapshot);
    assert!(idx.frames[1].ambervein_changed);
    assert_eq!(idx.frames[1].checkpoints.len(), 1);
    assert_eq!(idx.frames[1].checkpoints[0].label, "M1 Milestone");

    assert_eq!(idx.frames[2].hash, c3);
    assert!(idx.frames[2].has_ambervein_snapshot);
    assert!(idx.frames[2].ambervein_changed);

    // Verify Commit 1 snapshot (no `.ambervein/`, auto version grouping)
    let snap1 = read_git_time_machine_snapshot(&p3, &c1, None).unwrap();
    assert!(!snap1.summary.has_ambervein_snapshot);
    assert!(snap1.summary.snapshot_warning.is_none());
    assert_eq!(snap1.summary.total_files, 3);
    assert_eq!(snap1.scan.version_groups.len(), 1);
    assert_eq!(
        snap1.scan.version_groups[0].final_path.as_deref(),
        Some("docs/spec_v2.md")
    );
    assert!(find_file_node(&snap1.scan.root, "src/legacy_only_c2.rs").is_none());

    // Verify Commit 2 snapshot (has deleted file, 30% stage, old alias, pinned spec_v1 final, link, checkpoint)
    let snap2 = read_git_time_machine_snapshot(&p3, &c2[..8], None).unwrap();
    assert_eq!(snap2.hash, c2);
    assert!(snap2.summary.has_ambervein_snapshot);
    assert_eq!(snap2.summary.avg_stage_progress, 30);
    assert_eq!(snap2.summary.aliased_node_count, 1);
    assert_eq!(snap2.summary.todo_done_count, 1);
    assert_eq!(snap2.summary.todo_total_count, 1);
    assert_eq!(snap2.checkpoints.len(), 1);
    assert_eq!(snap2.checkpoints[0].label, "M1 Milestone");
    assert!(find_file_node(&snap2.scan.root, "src/legacy_only_c2.rs").is_some());
    assert!(find_file_node(&snap2.scan.root, "src/new_c3.rs").is_none());
    let eng2 = find_file_node(&snap2.scan.root, "src/engine.rs").unwrap();
    assert_eq!(eng2.display_name.as_deref(), Some("核心引擎"));
    assert_eq!(eng2.stage_id.as_deref(), Some("stage-core"));
    assert_eq!(eng2.todo_done_count, 1);
    assert_eq!(snap2.scan.project.node_links.len(), 1);
    assert_eq!(
        snap2.scan.version_groups[0].final_path.as_deref(),
        Some("docs/spec_v1.md")
    );
    assert!(find_file_node(&snap2.scan.root, "docs/spec_v1.md").unwrap().is_final);

    // Verify Commit 3 snapshot (90% stage, renamed alias, new_c3 present, legacy_only_c2 gone)
    let snap3 = read_git_time_machine_snapshot(&p3, &c3, None).unwrap();
    assert_eq!(snap3.summary.avg_stage_progress, 90);
    assert!(find_file_node(&snap3.scan.root, "src/legacy_only_c2.rs").is_none());
    assert!(find_file_node(&snap3.scan.root, "src/new_c3.rs").is_some());
    assert_eq!(
        find_file_node(&snap3.scan.root, "src/engine.rs")
            .unwrap()
            .display_name
            .as_deref(),
        Some("新一代引擎")
    );

    // Verify disk & working tree are 100% untouched!
    let status_after_cmd = {
        let mut cmd = make_git_cmd(&tmp);
        cmd.args(["status", "--porcelain"]);
        run_git_bounded(cmd, GIT_CMD_TIMEOUT).unwrap().stdout
    };
    assert_eq!(status_before_cmd, status_after_cmd);
    assert_eq!(
        fs::read_to_string(tmp.join("src/engine.rs")).unwrap(),
        "// dirty working tree content\n"
    );
    assert!(!tmp.join("src/legacy_only_c2.rs").exists());

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn time_machine_monorepo_subdir_isolation_and_pre_subtree_commit() {
    let tmp = std::env::temp_dir().join(format!("av_tm_mono_{}", Uuid::new_v4()));
    fs::create_dir_all(tmp.join("sibling")).unwrap();
    run_git(&tmp, &["init", "-b", "main"]);
    run_git(&tmp, &["config", "user.name", "Mono Tester"]);
    run_git(&tmp, &["config", "user.email", "mono@ambervein.local"]);

    // Commit 1: only sibling exists (predates `subproj/`!)
    fs::write(tmp.join("sibling/root_only.txt"), "sibling v1\n").unwrap();
    run_git(&tmp, &["add", "."]);
    run_git(&tmp, &["commit", "-m", "chore: sibling before subproj"]);
    let c_pre = read_head_commit_hash(&tmp).unwrap();

    // Commit 2: introduce `subproj/` with its own `.ambervein/`
    let sub = tmp.join("subproj");
    fs::create_dir_all(sub.join("app")).unwrap();
    fs::write(sub.join("app/main.rs"), "fn main() {}\n").unwrap();
    let mut sub_proj = dummy_project(&sub, vec![]);
    sub_proj
        .node_aliases
        .insert("app/main.rs".to_string(), "子项目入口".to_string());
    crate::git_store::save_project_to_git_store(&sub_proj).unwrap();
    run_git(&tmp, &["add", "."]);
    run_git(&tmp, &["commit", "-m", "feat(subproj): create subproj"]);
    let c_sub = read_head_commit_hash(&tmp).unwrap();

    // Index scoped to `subproj` excludes sibling-only commit
    let idx = list_git_time_machine_frames(&sub_proj, Some(20)).unwrap();
    assert_eq!(idx.total_loaded, 1);
    assert_eq!(idx.frames[0].hash, c_sub);
    assert!(idx.frames[0].has_ambervein_snapshot);

    // Reading snapshot at pre-subtree commit succeeds cleanly with 0 files and no sibling leak
    let snap_pre = read_git_time_machine_snapshot(&sub_proj, &c_pre, None).unwrap();
    assert_eq!(snap_pre.summary.total_files, 0);
    assert!(!snap_pre.summary.has_ambervein_snapshot);
    assert!(find_file_node(&snap_pre.scan.root, "sibling/root_only.txt").is_none());

    // Reading snapshot at subproj commit isolates subtree and parses `.ambervein/`
    let snap_sub = read_git_time_machine_snapshot(&sub_proj, &c_sub, None).unwrap();
    assert!(snap_sub.summary.has_ambervein_snapshot);
    assert_eq!(snap_sub.summary.total_files, 1);
    assert!(find_file_node(&snap_sub.scan.root, "sibling/root_only.txt").is_none());
    assert_eq!(
        find_file_node(&snap_sub.scan.root, "app/main.rs")
            .unwrap()
            .display_name
            .as_deref(),
        Some("子项目入口")
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn time_machine_rejects_malicious_hash_and_falls_back_on_malformed_ambervein_json() {
    let tmp = std::env::temp_dir().join(format!("av_tm_safety_{}", Uuid::new_v4()));
    fs::create_dir_all(tmp.join(".ambervein")).unwrap();
    run_git(&tmp, &["init", "-b", "main"]);
    run_git(&tmp, &["config", "user.name", "Safety Tester"]);
    run_git(&tmp, &["config", "user.email", "safe@ambervein.local"]);

    fs::write(tmp.join("README.md"), "# Hello\n").unwrap();
    fs::write(tmp.join(".ambervein/project.json"), "{ invalid json !!!").unwrap();
    run_git(&tmp, &["add", "."]);
    run_git(&tmp, &["commit", "-m", "chore: broken ambervein json"]);
    let c1 = read_head_commit_hash(&tmp).unwrap();

    let proj = dummy_project(&tmp, vec![]);

    // Malicious / invalid commit hashes must be rejected
    assert!(read_git_time_machine_snapshot(&proj, "--all", None).is_err());
    assert!(read_git_time_machine_snapshot(&proj, "HEAD~1;rm -rf /", None).is_err());
    assert!(read_git_time_machine_snapshot(&proj, "deadbeefdeadbeef", None).is_err());

    // Malformed `.ambervein/project.json` gracefully falls back with `snapshot_warning`
    let snap = read_git_time_machine_snapshot(&proj, &c1, None).unwrap();
    assert!(!snap.summary.has_ambervein_snapshot);
    assert!(snap.summary.snapshot_warning.is_some());
    assert_eq!(snap.summary.total_files, 1);
    assert!(find_file_node(&snap.scan.root, "README.md").is_some());

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn time_machine_gracefully_loads_legacy_commit_without_veins_json() {
    let tmp = std::env::temp_dir().join(format!("av_tm_legacy_veins_{}", Uuid::new_v4()));
    fs::create_dir_all(tmp.join("src")).unwrap();
    run_git(&tmp, &["init", "-b", "main"]);
    run_git(&tmp, &["config", "user.name", "Legacy Tester"]);
    run_git(&tmp, &["config", "user.email", "legacy@ambervein.local"]);

    fs::write(tmp.join("src/main.rs"), "fn main() {}\n").unwrap();
    let mut legacy_proj = dummy_project(&tmp, vec![]);
    legacy_proj.git_sync_enabled = true;
    legacy_proj
        .node_aliases
        .insert("src/main.rs".to_string(), "入口".to_string());
    crate::git_store::save_project_to_git_store(&legacy_proj).unwrap();
    // Simulate a pre-C+ commit that has `.ambervein/` without `veins.json`
    let veins_file = tmp.join(".ambervein").join("veins.json");
    if veins_file.exists() {
        fs::remove_file(&veins_file).unwrap();
    }
    assert!(!veins_file.exists());
    run_git(&tmp, &["add", "."]);
    run_git(&tmp, &["commit", "-m", "chore: legacy store without veins.json"]);
    let c1 = read_head_commit_hash(&tmp).unwrap();

    let snap = read_git_time_machine_snapshot(&legacy_proj, &c1, None).unwrap();
    assert!(snap.summary.has_ambervein_snapshot);
    assert!(snap.summary.snapshot_warning.is_none());
    assert!(snap.scan.project.causal_veins.is_empty());
    assert_eq!(
        find_file_node(&snap.scan.root, "src/main.rs")
            .unwrap()
            .display_name
            .as_deref(),
        Some("入口")
    );

    let _ = fs::remove_dir_all(&tmp);
}
