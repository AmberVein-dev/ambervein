use super::fs_safety::{resolve_git_info_exclude, safe_target_path};
use super::tests::{mk_gr, mk_project, mk_vein_node};
use super::*;
use crate::models::{
    GuardrailOrigin, IdeGitMode, IdeSyncConfig, IdeSyncFileAction, IdeSyncTarget,
};
use std::fs;
use uuid::Uuid;

#[test]
fn compiles_cursor_vein_l2_mdc_idempotently_with_orphans_exclude_fingerprint_and_unmarked_safety() {
    use crate::models::{CausalVein, VeinLayout};

    let tmp = std::env::temp_dir().join(format!("ambervein_vein_l2_{}", Uuid::new_v4()));
    fs::create_dir_all(tmp.join("docs")).unwrap();
    fs::create_dir_all(tmp.join("crates/core/src")).unwrap();
    fs::create_dir_all(tmp.join("web/src")).unwrap();
    fs::create_dir_all(tmp.join(".git/info")).unwrap();
    fs::create_dir_all(tmp.join(".cursor/rules")).unwrap();
    fs::write(tmp.join("docs/spec.md"), "# Spec\n").unwrap();
    fs::write(tmp.join("crates/core/src/engine.rs"), "pub fn run() {}\n").unwrap();
    fs::write(tmp.join("web/src/panel.tsx"), "export const P = () => null;\n").unwrap();

    // User-authored unmarked file starting with `ambervein-vein-` WITHOUT `MANAGED_BLOCK_START_PREFIX`
    let custom_unmarked_path = tmp.join(".cursor/rules/ambervein-vein-custom.mdc");
    let custom_unmarked_content =
        "---\ndescription: Hand-written custom rule\nalwaysApply: false\n---\n\nKeep this untouched forever.\n";
    fs::write(&custom_unmarked_path, custom_unmarked_content).unwrap();

    let mut proj = mk_project(&tmp, vec![]);
    proj.causal_veins = vec![CausalVein {
        id: "vein-11223344".to_string(),
        title: "Core Flow --- Multi\nLine Title".to_string(),
        title_alias: None,
        rationale: "Initial L2 rationale.".to_string(),
        rationale_alias: None,
        layout: VeinLayout::Logic,
        perspective: None,
        spine: vec![
            mk_vein_node("docs/spec.md", None, Some("Spec entry"), vec![]),
            mk_vein_node(
                "crates/core/src/engine.rs",
                Some("implements"),
                Some("Core engine"),
                vec![mk_vein_node(
                    "web/src",
                    Some("renders"),
                    Some("Deep branch detail v1"),
                    vec![],
                )],
            ),
        ],
        cross_links: vec![],
        color: None,
        pin_to_ide_rules: true,
        created_at: "2026-01-01T00:00:00Z".to_string(),
        updated_at: "2026-01-01T00:00:00Z".to_string(),
    }];

    // 1. Defense-in-depth: ide_sync.enabled == false refuses disk writes even with veins present
    let disabled_cfg = IdeSyncConfig {
        enabled: false,
        targets: vec![IdeSyncTarget::Cursor, IdeSyncTarget::ClaudeMd],
        include_pending: false,
        include_logic_map: true,
        git_mode: IdeGitMode::LocalExclude,
        last_synced_at: None,
        last_fingerprint: None,
    };
    assert!(apply_ide_sync(&proj, &disabled_cfg).is_err());
    assert!(!tmp.join(".cursor/rules/ambervein-vein-11223344.mdc").exists());
    assert!(!tmp.join("CLAUDE.md").exists());

    // 2. Apply with Cursor enabled generates L2 vein `.mdc` + global `.mdc` + `.git/info/exclude`
    let cfg = IdeSyncConfig {
        enabled: true,
        targets: vec![IdeSyncTarget::Cursor],
        include_pending: false,
        include_logic_map: true,
        git_mode: IdeGitMode::LocalExclude,
        last_synced_at: None,
        last_fingerprint: None,
    };
    let res1 = apply_ide_sync(&proj, &cfg).unwrap();
    assert_eq!(res1.compiled_vein_count, 1);
    assert_eq!(res1.written_count, 3); // global .mdc + vein .mdc + .git/info/exclude
    assert_eq!(res1.deleted_count, 0);

    let vein_mdc_path = tmp.join(".cursor/rules/ambervein-vein-11223344.mdc");
    let vein_mdc = fs::read_to_string(&vein_mdc_path).unwrap();
    let desc_line = vein_mdc
        .lines()
        .find(|l| l.starts_with("description:"))
        .unwrap();
    assert_eq!(
        desc_line,
        "description: AmberVein Causal Vein [vein-11223344] — Core Flow — Multi Line Title (logic)"
    );
    assert!(!desc_line.contains("---"));
    assert!(vein_mdc.contains("globs:\n"));
    assert!(vein_mdc.contains("  - \"crates/core/src/engine.rs\""));
    assert!(vein_mdc.contains("  - \"docs/spec.md\""));
    assert!(vein_mdc.contains("  - \"web/src/**\""));
    assert!(vein_mdc.contains("alwaysApply: false"));
    assert!(vein_mdc.contains(MANAGED_BLOCK_START_PREFIX));
    assert!(vein_mdc.contains("Initial L2 rationale."));
    assert!(vein_mdc.contains("Deep branch detail v1"));

    let exclude = fs::read_to_string(tmp.join(".git/info/exclude")).unwrap();
    assert!(exclude.contains(".cursor/rules/ambervein-vein-*.mdc"));
    assert!(exclude.contains(".cursor/rules/ambervein-guardrails-*.mdc"));

    // Unmarked custom file untouched!
    assert_eq!(
        fs::read_to_string(&custom_unmarked_path).unwrap(),
        custom_unmarked_content
    );

    // 3. Idempotent 2nd apply: 0 writes, 0 deletes
    let res2 = apply_ide_sync(&proj, &cfg).unwrap();
    assert_eq!(res2.written_count, 0);
    assert_eq!(res2.deleted_count, 0);
    assert_eq!(res2.unchanged_count, 3);
    assert_eq!(res2.fingerprint, res1.fingerprint);

    // 4. L2-only change (rationale + branch note) updates overall fingerprint & rewrites vein `.mdc`
    proj.causal_veins[0].rationale = "Updated L2 rationale.".to_string();
    proj.causal_veins[0].spine[1].branches[0].note = Some("Deep branch detail v2".to_string());
    let prev_l2_edit = preview_ide_sync(&proj, Some(&cfg)).unwrap();
    assert_ne!(prev_l2_edit.fingerprint, res1.fingerprint);
    let res3 = apply_ide_sync(&proj, &cfg).unwrap();
    assert_eq!(res3.fingerprint, prev_l2_edit.fingerprint);
    assert_eq!(res3.written_count, 1); // ONLY vein `.mdc` updated!
    let vein_mdc_v2 = fs::read_to_string(&vein_mdc_path).unwrap();
    assert!(vein_mdc_v2.contains("Updated L2 rationale."));
    assert!(vein_mdc_v2.contains("Deep branch detail v2"));

    // 5. Removing vein deletes orphan `.cursor/rules/ambervein-vein-11223344.mdc`, cleans exclude,
    //    and NEVER touches unmarked `.cursor/rules/ambervein-vein-custom.mdc`
    let saved_vein = proj.causal_veins.pop().unwrap();
    let res_orphan = apply_ide_sync(&proj, &cfg).unwrap();
    assert_eq!(res_orphan.compiled_vein_count, 0);
    assert_eq!(res_orphan.deleted_count, 2); // orphan global .mdc + orphan vein .mdc
    assert!(!vein_mdc_path.exists());
    assert!(!tmp.join(".cursor/rules/ambervein-guardrails-global.mdc").exists());
    let exclude_after_orphan = fs::read_to_string(tmp.join(".git/info/exclude")).unwrap();
    assert!(!exclude_after_orphan.contains(".cursor/rules/ambervein-vein-*.mdc"));
    assert_eq!(
        fs::read_to_string(&custom_unmarked_path).unwrap(),
        custom_unmarked_content
    );

    // 6. Re-add vein, apply, then zero-residue uninstall -> removes managed vein `.mdc`,
    //    cleans `.git/info/exclude`, and STILL leaves unmarked `.cursor/rules/ambervein-vein-custom.mdc` untouched!
    proj.causal_veins.push(saved_vein);
    apply_ide_sync(&proj, &cfg).unwrap();
    assert!(vein_mdc_path.is_file());

    let uninst = uninstall_ide_sync(&proj).unwrap();
    assert!(uninst
        .removed_files
        .contains(&".cursor/rules/ambervein-vein-11223344.mdc".to_string()));
    assert!(uninst
        .removed_files
        .contains(&".cursor/rules/ambervein-guardrails-global.mdc".to_string()));
    assert!(!uninst
        .removed_files
        .contains(&".cursor/rules/ambervein-vein-custom.mdc".to_string()));
    assert!(uninst.git_exclude_cleaned);
    assert!(!vein_mdc_path.exists());
    assert_eq!(
        fs::read_to_string(&custom_unmarked_path).unwrap(),
        custom_unmarked_content
    );
    let exclude_final = fs::read_to_string(tmp.join(".git/info/exclude")).unwrap();
    assert!(!exclude_final.contains(EXCLUDE_BLOCK_START));

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn refuses_to_overwrite_or_delete_unmarked_cursor_guardrails_mdc() {
    let tmp = std::env::temp_dir().join(format!("ambervein_unmarked_gr_mdc_{}", Uuid::new_v4()));
    fs::create_dir_all(tmp.join("crates/core")).unwrap();
    fs::create_dir_all(tmp.join(".cursor/rules")).unwrap();
    fs::write(tmp.join("crates/core/store.rs"), "pub struct ProjectStore;\n").unwrap();

    let unmarked_path = tmp.join(".cursor/rules/ambervein-guardrails-global.mdc");
    let hand_written = "---\ndescription: User Custom Global Rule\nalwaysApply: true\n---\n\n# Do NOT overwrite me\n";
    fs::write(&unmarked_path, hand_written).unwrap();

    let proj = mk_project(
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
        targets: vec![IdeSyncTarget::Cursor],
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
        .find(|f| f.relative_path == ".cursor/rules/ambervein-guardrails-global.mdc")
        .unwrap();
    assert_eq!(plan.action, IdeSyncFileAction::Unchanged);

    let applied = apply_ide_sync(&proj, &cfg).unwrap();
    assert_eq!(applied.written_count, 0);
    assert_eq!(fs::read_to_string(&unmarked_path).unwrap(), hand_written);

    let uninst = uninstall_ide_sync(&proj).unwrap();
    assert!(uninst.removed_files.is_empty());
    assert_eq!(fs::read_to_string(&unmarked_path).unwrap(), hand_written);

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn map_mcp_client_strictly_matches_exact_global_host_allowlist() {
    // Allowed hosts (case + whitespace insensitive)
    for name in ["claude-code", "Claude Code", "  ClaudeCode  ", "CLAUDE-CODE"] {
        assert_eq!(
            map_mcp_client_to_global_sync_target(Some(name)),
            Some((IdeSyncTarget::ClaudeMd, "CLAUDE.md"))
        );
    }
    for name in ["codex", "codex-cli", "openai-codex", "Codex-MCP-Client"] {
        assert_eq!(
            map_mcp_client_to_global_sync_target(Some(name)),
            Some((IdeSyncTarget::AgentsMd, "AGENTS.md"))
        );
    }
    for name in ["antigravity", "antigravity-client", "Google-Antigravity"] {
        assert_eq!(
            map_mcp_client_to_global_sync_target(Some(name)),
            Some((IdeSyncTarget::AgentsRules, AGENTS_RULES_PATH))
        );
    }
    assert_eq!(
        map_mcp_client_to_global_sync_target(Some("  Gemini-CLI ")),
        Some((IdeSyncTarget::GeminiMd, "GEMINI.md"))
    );

    // Strictly rejected hosts (no substring matching, no per-glob/proxy/desktop hosts)
    for rejected in [
        None,
        Some(""),
        Some("   "),
        Some("cursor"),
        Some("Cursor"),
        Some("orca"),
        Some("orca-hub"),
        Some("mcp-proxy"),
        Some("claude-desktop"),
        Some("claude"),
        Some("my-claude-code-proxy"),
        Some("vscode"),
        Some("github-copilot"),
        Some("gemini"),
        Some("unknown-agent"),
    ] {
        assert_eq!(
            map_mcp_client_to_global_sync_target(rejected),
            None,
            "client {:?} must NOT match global dedup allowlist",
            rejected
        );
    }
}

#[test]
fn resolve_synced_guardrail_dedup_enforces_all_four_gates_read_only() {
    let tmp = std::env::temp_dir().join(format!("ambervein_dedup_test_{}", Uuid::new_v4()));
    fs::create_dir_all(tmp.join("crates/core")).unwrap();
    fs::create_dir_all(tmp.join("web/src")).unwrap();
    fs::write(tmp.join("crates/core/store.rs"), "pub struct ProjectStore;\n").unwrap();
    fs::write(tmp.join("web/src/api.ts"), "export const api = {};\n").unwrap();

    let g_global = mk_gr(
        "gr-1",
        "crates/core/store.rs",
        vec!["ProjectStore"],
        None,
        GuardrailOrigin::HumanLocked,
    );
    let g_web = mk_gr(
        "gr-2",
        "web/src/api.ts",
        vec!["api"],
        Some("web"),
        GuardrailOrigin::HumanLocked,
    );

    let mut proj = mk_project(&tmp, vec![g_global.clone(), g_web.clone()]);

    // Gate 1: disabled ide_sync -> None
    assert!(resolve_synced_guardrail_dedup(&proj, Some("claude-code"), None).is_none());

    // Enable all 4 global targets + Cursor and run apply_ide_sync
    let cfg = IdeSyncConfig {
        enabled: true,
        targets: vec![
            IdeSyncTarget::ClaudeMd,
            IdeSyncTarget::AgentsMd,
            IdeSyncTarget::AgentsRules,
            IdeSyncTarget::GeminiMd,
            IdeSyncTarget::Cursor,
        ],
        include_pending: false,
        include_logic_map: true,
        git_mode: IdeGitMode::LocalExclude,
        last_synced_at: None,
        last_fingerprint: None,
    };
    let sync_res = apply_ide_sync(&proj, &cfg).unwrap();
    proj.ide_sync = sync_res.config.clone();

    // Happy paths across all 4 allowed hosts (scoped & global)
    let d_claude =
        resolve_synced_guardrail_dedup(&proj, Some("  Claude Code "), Some("crates/core/store.rs"))
            .expect("claude-code should dedup");
    assert_eq!(d_claude.target, IdeSyncTarget::ClaudeMd);
    assert_eq!(d_claude.target_path, "CLAUDE.md");
    assert_eq!(d_claude.matched_count, 1);
    assert_eq!(d_claude.total_count, 2);
    assert_eq!(
        d_claude.compact_line,
        "guardrails: 1/2 matched, all fresh (synced in CLAUDE.md; call guardrail(action=\"list\") if full text needed)"
    );

    let d_codex = resolve_synced_guardrail_dedup(&proj, Some("codex-cli"), Some("web/src/api.ts"))
        .expect("codex-cli should dedup");
    assert_eq!(d_codex.target, IdeSyncTarget::AgentsMd);
    assert_eq!(d_codex.target_path, "AGENTS.md");
    assert_eq!(d_codex.matched_count, 2);
    assert_eq!(d_codex.total_count, 2);

    let d_agy = resolve_synced_guardrail_dedup(&proj, Some("Antigravity"), None)
        .expect("antigravity should dedup");
    assert_eq!(d_agy.target, IdeSyncTarget::AgentsRules);
    assert_eq!(d_agy.target_path, AGENTS_RULES_PATH);

    let d_gem = resolve_synced_guardrail_dedup(&proj, Some("gemini-cli"), None)
        .expect("gemini-cli should dedup");
    assert_eq!(d_gem.target, IdeSyncTarget::GeminiMd);
    assert_eq!(d_gem.target_path, "GEMINI.md");

    // Rejected hosts even when Cursor is synced
    for rejected in [Some("cursor"), Some("orca"), Some("claude-desktop"), Some(""), None] {
        assert!(
            resolve_synced_guardrail_dedup(&proj, rejected, None).is_none(),
            "host {:?} must fall back to full card",
            rejected
        );
    }

    // Target mismatch (ClaudeMd removed from targets) -> None
    let mut mismatch_proj = proj.clone();
    mismatch_proj.ide_sync.targets = vec![IdeSyncTarget::AgentsMd];
    assert!(resolve_synced_guardrail_dedup(&mismatch_proj, Some("claude-code"), None).is_none());

    // Fingerprint drift -> None
    let mut drifted = proj.clone();
    drifted.ide_sync.last_fingerprint = Some("0000000000000000".to_string());
    assert!(resolve_synced_guardrail_dedup(&drifted, Some("claude-code"), None).is_none());

    // Missing last_fingerprint -> None
    let mut no_fp = proj.clone();
    no_fp.ide_sync.last_fingerprint = Some("   ".to_string());
    assert!(resolve_synced_guardrail_dedup(&no_fp, Some("claude-code"), None).is_none());

    // Uncompiled ai_discovered guardrail: include_pending=false -> None; include_pending=true + synced -> Some
    let mut pending_proj = proj.clone();
    pending_proj.arch_guardrails.push(mk_gr(
        "gr-pending",
        "crates/core/store.rs",
        vec!["ProjectStore"],
        None,
        GuardrailOrigin::AiDiscovered,
    ));
    let res_pending_off = apply_ide_sync(&pending_proj, &pending_proj.ide_sync).unwrap();
    pending_proj.ide_sync = res_pending_off.config;
    assert!(
        resolve_synced_guardrail_dedup(&pending_proj, Some("claude-code"), None).is_none(),
        "uncompiled ai_discovered guardrail must prevent dedup when include_pending=false"
    );
    let mut cfg_pending_on = pending_proj.ide_sync.clone();
    cfg_pending_on.include_pending = true;
    let res_pending_on = apply_ide_sync(&pending_proj, &cfg_pending_on).unwrap();
    pending_proj.ide_sync = res_pending_on.config;
    assert!(
        resolve_synced_guardrail_dedup(&pending_proj, Some("claude-code"), None).is_some(),
        "compiled ai_discovered guardrail should allow dedup when include_pending=true"
    );

    // Re-apply baseline proj so disk matches proj.ide_sync again
    let res_restore = apply_ide_sync(&proj, &cfg).unwrap();
    proj.ide_sync = res_restore.config;
    assert!(resolve_synced_guardrail_dedup(&proj, Some("claude-code"), None).is_some());

    // Stale guardrail on matched scope -> None
    let mut stale_proj = proj.clone();
    stale_proj.arch_guardrails[0].symbols = vec!["NonExistentSymbol".to_string()];
    assert!(resolve_synced_guardrail_dedup(&stale_proj, Some("claude-code"), None).is_none());

    // Tampered rule file on disk (silent body edit keeping hash header intact!) -> None
    let claude_path = tmp.join("CLAUDE.md");
    let original_claude = fs::read_to_string(&claude_path).unwrap();

    // CRLF (`\r\n`) managed block surrounded by user prose BEFORE and AFTER still passes dedup
    let crlf_with_prose = format!(
        "# Top Team Notes\r\n\r\n{}\r\n\r\n## Bottom Team Notes\r\n",
        original_claude.trim().replace('\n', "\r\n")
    );
    fs::write(&claude_path, &crlf_with_prose).unwrap();
    assert!(
        resolve_synced_guardrail_dedup(&proj, Some("claude-code"), None).is_some(),
        "CRLF managed block surrounded by user prose must still pass dedup"
    );

    // Stripped end marker (`<!-- ambervein:guardrails:end -->`) fails closed -> None
    let stripped_end = original_claude.replace(MANAGED_BLOCK_END, "");
    fs::write(&claude_path, &stripped_end).unwrap();
    assert!(
        resolve_synced_guardrail_dedup(&proj, Some("claude-code"), None).is_none(),
        "stripped managed block end marker must fail closed"
    );

    let tampered_body = original_claude.replace("ProjectStore", "TamperedStore");
    fs::write(&claude_path, &tampered_body).unwrap();
    assert!(
        resolve_synced_guardrail_dedup(&proj, Some("claude-code"), None).is_none(),
        "body tamper inside managed block must prevent dedup"
    );
    // Tampered rule file on disk (header replaced) -> None
    fs::write(&claude_path, "# Hand-replaced content without guardrails\n").unwrap();
    assert!(resolve_synced_guardrail_dedup(&proj, Some("claude-code"), None).is_none());

    // Deleted rule file on disk -> None (and read-only: must NOT recreate the file!)
    fs::remove_file(&claude_path).unwrap();
    assert!(resolve_synced_guardrail_dedup(&proj, Some("claude-code"), None).is_none());
    assert!(!claude_path.exists(), "dedup check must never write to disk");

    // Missing root_path -> None without error/panic
    let mut missing_root = proj.clone();
    missing_root.root_path = tmp
        .join("definitely_missing_root_dir")
        .to_string_lossy()
        .to_string();
    assert!(resolve_synced_guardrail_dedup(&missing_root, Some("codex"), None).is_none());

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn resolve_git_info_exclude_rejects_arbitrary_gitdir_and_commondir() {
    let base = std::env::temp_dir().join(format!("ambervein_gitdir_sec_{}", Uuid::new_v4()));
    let outside = base.join("outside_victim");
    let malicious_repo = base.join("malicious_repo");
    fs::create_dir_all(&outside).unwrap();
    fs::create_dir_all(&malicious_repo).unwrap();

    // 1. Malicious `.git` file pointing `gitdir:` to an arbitrary outside directory
    fs::write(
        malicious_repo.join(".git"),
        format!("gitdir: {}\n", outside.display()),
    )
    .unwrap();
    assert!(
        resolve_git_info_exclude(&malicious_repo).is_none(),
        "arbitrary gitdir outside project must be rejected"
    );

    // 2. Fake worktree dir with malicious `commondir` escaping to non-git directory
    let fake_wt = base.join("fake_wt");
    let fake_gitdir = base.join("fake_gitdir");
    fs::create_dir_all(&fake_wt).unwrap();
    fs::create_dir_all(&fake_gitdir).unwrap();
    fs::write(fake_wt.join(".git"), format!("gitdir: {}\n", fake_gitdir.display())).unwrap();
    fs::write(fake_gitdir.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::write(
        fake_gitdir.join("gitdir"),
        format!("{}\n", fake_wt.join(".git").display()),
    )
    .unwrap();
    fs::write(fake_gitdir.join("commondir"), "../outside_victim\n").unwrap();
    assert!(
        resolve_git_info_exclude(&fake_wt).is_none(),
        "commondir pointing to non-git directory must be rejected"
    );

    // 3. Genuine linked worktree (with back-pointer + HEAD + objects/ in commondir) is accepted
    let main_git = base.join("main_repo/.git");
    let real_wt_gitdir = main_git.join("worktrees/wt1");
    let real_wt = base.join("real_wt");
    fs::create_dir_all(main_git.join("objects")).unwrap();
    fs::create_dir_all(main_git.join("info")).unwrap();
    fs::create_dir_all(&real_wt_gitdir).unwrap();
    fs::create_dir_all(&real_wt).unwrap();
    fs::write(main_git.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::write(real_wt_gitdir.join("HEAD"), "ref: refs/heads/feat\n").unwrap();
    fs::write(
        real_wt_gitdir.join("gitdir"),
        format!("{}\n", real_wt.join(".git").display()),
    )
    .unwrap();
    fs::write(real_wt_gitdir.join("commondir"), "../..\n").unwrap();
    fs::write(
        real_wt.join(".git"),
        format!("gitdir: {}\n", real_wt_gitdir.display()),
    )
    .unwrap();
    let resolved = resolve_git_info_exclude(&real_wt)
        .expect("genuine linked worktree must resolve to commondir info/exclude");
    assert_eq!(
        resolved,
        fs::canonicalize(&main_git).unwrap().join("info").join("exclude")
    );

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn safe_target_path_rejects_dangling_symlink_escape() {
    let base = std::env::temp_dir().join(format!("ambervein_symlink_sec_{}", Uuid::new_v4()));
    let repo = base.join("repo");
    fs::create_dir_all(&repo).unwrap();
    let outside_missing = base.join("should_not_be_created.txt");
    let link_path = repo.join("CLAUDE.md");

    #[cfg(unix)]
    let symlink_res = std::os::unix::fs::symlink(&outside_missing, &link_path);
    #[cfg(windows)]
    let symlink_res = std::os::windows::fs::symlink_file(&outside_missing, &link_path);

    if symlink_res.is_ok() {
        let err = safe_target_path(&repo, "CLAUDE.md")
            .expect_err("dangling symlink target must be rejected");
        assert!(
            err.contains("symlink"),
            "expected symlink rejection message, got: {}",
            err
        );
        assert!(!outside_missing.exists());
    }

    // On Windows, also verify NTFS directory junction escape (works without admin privilege)
    #[cfg(windows)]
    {
        let outside_dir = base.join("outside_junction_target");
        fs::create_dir_all(&outside_dir).unwrap();
        let junction_dir = repo.join(".cursor");
        let status = std::process::Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                &junction_dir.to_string_lossy(),
                &outside_dir.to_string_lossy(),
            ])
            .status();
        if status.is_ok_and(|s| s.success()) {
            // Remove target so junction becomes dangling too!
            let _ = fs::remove_dir(&outside_dir);
            let err = safe_target_path(&repo, ".cursor/rules/ambervein.mdc")
                .expect_err("dangling NTFS junction parent must be rejected");
            assert!(err.contains("symlink"), "got: {}", err);
            let _ = fs::remove_dir(&junction_dir);
        }
    }

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn resolve_git_info_exclude_rejects_commondir_escape_to_external_repo() {
    let base = std::env::temp_dir().join(format!("ambervein_commondir_sec_{}", Uuid::new_v4()));
    let victim = base.join("victim_repo");
    let victim_git = victim.join(".git");
    fs::create_dir_all(victim_git.join("objects")).unwrap();
    fs::create_dir_all(victim_git.join("info")).unwrap();
    fs::write(victim_git.join("HEAD"), "ref: refs/heads/main\n").unwrap();

    let attacker = base.join("attacker_repo");
    let fake_gitdir = attacker.join("fake_gitdir");
    fs::create_dir_all(&fake_gitdir).unwrap();
    // Attacker points `.git` to an in-repo directory, then uses `commondir` to point at victim's real `.git`
    fs::write(attacker.join(".git"), "gitdir: ./fake_gitdir\n").unwrap();
    fs::write(
        fake_gitdir.join("commondir"),
        format!("{}\n", victim_git.to_string_lossy()),
    )
    .unwrap();

    assert!(
        resolve_git_info_exclude(&attacker).is_none(),
        "in-repo fake gitdir must not escape to an unrelated external repo via commondir"
    );

    // Genuine linked worktree layout: `<victim_git>/worktrees/wt1` has `gitdir` back-pointer
    // and `commondir` pointing to `../..` (`victim_git`, an ancestor of `worktrees/wt1`)
    let wt_root = base.join("linked_wt");
    fs::create_dir_all(&wt_root).unwrap();
    let wt_gitdir = victim_git.join("worktrees").join("wt1");
    fs::create_dir_all(&wt_gitdir).unwrap();
    fs::write(
        wt_root.join(".git"),
        format!("gitdir: {}\n", wt_gitdir.to_string_lossy()),
    )
    .unwrap();
    fs::write(
        wt_gitdir.join("gitdir"),
        format!("{}\n", wt_root.join(".git").to_string_lossy()),
    )
    .unwrap();
    fs::write(wt_gitdir.join("commondir"), "../..\n").unwrap();

    let resolved = resolve_git_info_exclude(&wt_root)
        .expect("genuine linked worktree commondir must still resolve");
    assert_eq!(
        resolved,
        fs::canonicalize(&victim_git).unwrap().join("info").join("exclude")
    );

    let _ = fs::remove_dir_all(&base);
}
