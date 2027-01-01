use crate::hook_fast::{run_hook_neural_match, spawn_detached_neural_build_with_exe};
use crate::neural_cmd::{run_neural_build, run_vein_match_explain};
use ambervein_core::{
    project_neural_slice, read_wt_cache_for_root, write_hist_cache, NeuralSliceOptions,
    NeuralTruthView, ProjectStore, SliceLens, SliceToolMode, DEFAULT_COS_MIN_BP,
};
use std::io::Write;
use std::path::PathBuf;

#[test]
#[ignore = "Manual Windows Release real-process Hook latency benchmark (short-circuit <=6ms, first-touch <15ms P95, T4=0B)"]
fn bench_release_hook_latency() {
    use std::process::{Command, Stdio};
    use std::time::Instant;

    let exe = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("target")
        .join("release")
        .join(if cfg!(windows) {
            "ambervein-cli.exe"
        } else {
            "ambervein-cli"
        });
    assert!(
        exe.is_file(),
        "Build release binary first: `cargo build -p ambervein-cli --release --offline`"
    );

    let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..");
    let bench_dir = std::env::temp_dir().join(format!(
        "ambervein_hook_bench_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&bench_dir);
    let cache_dir = bench_dir.join("cache");
    let state_dir = bench_dir.join("state");
    std::fs::create_dir_all(&cache_dir).unwrap();
    std::fs::create_dir_all(&state_dir).unwrap();

    // Build caches once
    let build_st = Command::new(&exe)
        .args(["neural", "build", "AmberVein"])
        .current_dir(&repo)
        .env("AMBERVEIN_CACHE_DIR", &cache_dir)
        .env("AMBERVEIN_STATE_DIR", &state_dir)
        .status()
        .unwrap();
    assert!(build_st.success());

    let invoke = |stdin_json: &str| -> (f64, Vec<u8>) {
        let t0 = Instant::now();
        let mut child = Command::new(&exe)
            .args(["vein", "match", "AmberVein", "--hook-stdin"])
            .current_dir(&repo)
            .env("AMBERVEIN_CACHE_DIR", &cache_dir)
            .env("AMBERVEIN_STATE_DIR", &state_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        {
            let mut stdin = child.stdin.take().unwrap();
            stdin.write_all(stdin_json.as_bytes()).unwrap();
        }
        let out = child.wait_with_output().unwrap();
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        assert!(out.status.success());
        (ms, out.stdout)
    };

    // Warmup
    for _ in 0..5 {
        let _ = invoke(r#"{"session_id":"warm","tool_name":"Read","tool_input":{"file_path":"crates/ambervein-core/src/git_store.rs"}}"#);
    }

    // 1. Short-circuit (30 repeated Read calls on same session)
    let _ = invoke(r#"{"session_id":"sc_sess","tool_name":"Read","tool_input":{"file_path":"crates/ambervein-core/src/git_store.rs"}}"#);
    let mut sc_ms = Vec::with_capacity(30);
    let mut sc_bytes = 0usize;
    for _ in 0..30 {
        let (ms, out) = invoke(r#"{"session_id":"sc_sess","tool_name":"Read","tool_input":{"file_path":"crates/ambervein-core/src/git_store.rs"}}"#);
        sc_ms.push(ms);
        sc_bytes += out.len();
    }
    sc_ms.sort_by(|a, b| a.total_cmp(b));

    // 2. First-touch (30 distinct sessions -> Edit on git_store.rs)
    let mut ft_ms = Vec::with_capacity(30);
    let mut ft_sample = String::new();
    for i in 1..=30 {
        let payload = format!(
            r#"{{"session_id":"ft_{}","tool_name":"Edit","tool_input":{{"file_path":"crates/ambervein-core/src/git_store.rs"}}}}"#,
            i
        );
        let (ms, out) = invoke(&payload);
        if i == 1 {
            ft_sample = String::from_utf8_lossy(&out).to_string();
        }
        ft_ms.push(ms);
    }
    ft_ms.sort_by(|a, b| a.total_cmp(b));

    // 3. T4 real unrelated small file -> 0 B / 0 tok (verify path actually exists in repo!)
    let t4_rel = "web/src/components/kanban/kanbanSearch.ts";
    assert!(
        repo.join(t4_rel).is_file(),
        "T4 target file {} must exist in repository",
        t4_rel
    );
    let (t4_ms, t4_out) = invoke(&format!(
        r#"{{"session_id":"t4_sess","tool_name":"Edit","tool_input":{{"file_path":"{}"}}}}"#,
        t4_rel
    ));

    println!(
        "Rust-spawn Release Hook Benchmark (30 runs):\n  Short-circuit: min={:.2}ms P50={:.2}ms P95={:.2}ms out_bytes={}\n  First-touch  : min={:.2}ms P50={:.2}ms P95={:.2}ms\n  T4 kanbanSearch.ts: out_bytes={} ({:.2}ms)\nSample:\n{}",
        sc_ms[0],
        sc_ms[15],
        sc_ms[28],
        sc_bytes,
        ft_ms[0],
        ft_ms[15],
        ft_ms[28],
        t4_out.len(),
        t4_ms,
        ft_sample
    );
    assert_eq!(sc_bytes, 0, "short-circuit must emit 0 bytes");
    assert_eq!(t4_out.len(), 0, "T4 kanbanSearch.ts must be silent (0 bytes)");
    assert!(ft_sample.starts_with("@AV-SLICE v1 seed=crates/ambervein-core/src/git_store.rs"));

    let _ = std::fs::remove_dir_all(&bench_dir);
}

#[test]
fn explain_persists_caches_swr_hook_preserves_pain_and_detached_spawn_is_non_blocking() {
    use ambervein_core::{
        hist_cache_path, neural_rebuild_stamp_path, NeuralHistCache, SliceEdge, SliceNode,
        EDGE_CO_CHANGE, EDGE_CROSS_BOUNDARY, NODE_KIND_PROD,
    };

    let unique_tag = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp = std::env::temp_dir().join(format!(
        "ambervein_cli_swr_hook_{}_{}",
        std::process::id(),
        unique_tag
    ));
    let repo = tmp.join("repo");
    let git_dir = repo.join(".git");
    std::fs::create_dir_all(repo.join("src/a")).unwrap();
    std::fs::create_dir_all(repo.join("src/b")).unwrap();
    std::fs::create_dir_all(git_dir.join("objects")).unwrap();
    std::fs::write(repo.join("src/a/core.rs"), "pub fn core_api() {}\n").unwrap();
    std::fs::write(repo.join("src/b/peer.rs"), "pub fn peer_api() {}\n").unwrap();

    let head1 = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let head2 = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    std::fs::write(git_dir.join("HEAD"), format!("{}\n", head1)).unwrap();

    let store_path = tmp.join("store.json");
    let store = ProjectStore::open(&store_path).unwrap();
    let proj = store
        .create_project(
            "SwrDemo".to_string(),
            repo.to_string_lossy().to_string(),
            "software_dev".to_string(),
            String::new(),
        )
        .unwrap();

    // 1. `--explain` cold-start must persist `wt-*` cache to OS runtime_cache_dir (not discard it)
    assert!(read_wt_cache_for_root(&repo).is_none());
    run_vein_match_explain(
        &store_path,
        Some(&proj.name),
        None,
        "src/a/core.rs",
        SliceToolMode::Edit,
        SliceLens::Auto,
        DEFAULT_COS_MIN_BP,
        true,
    )
    .unwrap();
    assert!(
        read_wt_cache_for_root(&repo).is_some(),
        "vein match --explain must persist newly built wt cache"
    );
    // Verify explicit non-Auto lens runs cleanly via CLI `--explain` and matches `store.get_neural_slice` hash
    run_vein_match_explain(
        &store_path,
        Some(&proj.name),
        None,
        "src/a/core.rs",
        SliceToolMode::Auto,
        SliceLens::Risk,
        DEFAULT_COS_MIN_BP,
        true,
    )
    .unwrap();
    let store_risk_resp = store
        .get_neural_slice(&proj.id, "src/a/core.rs", SliceToolMode::Auto, SliceLens::Risk)
        .unwrap();
    let wt_for_cli = read_wt_cache_for_root(&repo);
    let mut cli_risk_opts = NeuralSliceOptions::new("src/a/core.rs", SliceToolMode::Auto);
    cli_risk_opts.active_lens = SliceLens::Risk;
    cli_risk_opts.apply_silence_gate = false;
    let cli_proj = store.get_project(&proj.id).unwrap();
    let cli_risk_slice = project_neural_slice(
        &NeuralTruthView::from_project(&cli_proj),
        wt_for_cli.as_ref(),
        None,
        &cli_risk_opts,
    );
    assert_eq!(store_risk_resp.slice.active_lens, SliceLens::Risk);
    assert_eq!(store_risk_resp.slice.slice_hash, cli_risk_slice.slice_hash);

    // 2. Seed `hist` cache for `head1`, then advance `.git/HEAD` to `head2` (simulating a normal commit):
    //    Hook hot path MUST still emit Co-change + PAIN via SWR (`stale_head == true`) without dropping them.
    let hist = NeuralHistCache {
        version: 1,
        head_oid: head1.to_string(),
        is_shallow: false,
        commits_scanned: 10,
        built_at_unix: 1_760_000_000,
        nodes: vec![
            SliceNode {
                path_key: "src/a/core.rs".to_string(),
                display_path: None,
                node_kind: NODE_KIND_PROD,
                degree: 1,
                pain_fix_90d: 4,
                pain_revert_90d: 1,
                last_fix_title: Some("fix lock race".to_string()),
                top_symbols: vec![],
                line_count: 10,
                exported_symbol_count: 1,
                git_commit_count: 4,
            },
            SliceNode {
                path_key: "src/b/peer.rs".to_string(),
                display_path: None,
                node_kind: NODE_KIND_PROD,
                degree: 1,
                pain_fix_90d: 0,
                pain_revert_90d: 0,
                last_fix_title: None,
                top_symbols: vec![],
                line_count: 10,
                exported_symbol_count: 1,
                git_commit_count: 4,
            },
        ],
        adj: vec![
            vec![SliceEdge {
                target: 1,
                kind_mask: EDGE_CO_CHANGE | EDGE_CROSS_BOUNDARY,
                co_cnt: 4,
                cos_bp: 9000,
            }],
            vec![SliceEdge {
                target: 0,
                kind_mask: EDGE_CO_CHANGE | EDGE_CROSS_BOUNDARY,
                co_cnt: 4,
                cos_bp: 9000,
            }],
        ],
    };
    let hist_path = write_hist_cache(&git_dir, &hist).unwrap();
    assert_eq!(hist_path, hist_cache_path(&git_dir, head1));

    // Advance HEAD to head2 without rebuilding hist cache
    std::fs::write(git_dir.join("HEAD"), format!("{}\n", head2)).unwrap();
    let seen_path = tmp.join("swr_hook.seen");
    let json_out = run_hook_neural_match(
        &store_path,
        &proj.name,
        "src/a/core.rs",
        "swr_sess",
        Some(&seen_path),
        SliceToolMode::Edit,
        DEFAULT_COS_MIN_BP,
        true,
    )
    .unwrap()
    .expect("hook must emit SWR slice after HEAD advance");
    let parsed: serde_json::Value = serde_json::from_str(&json_out).unwrap();
    assert_eq!(parsed["stale_head"], true);
    assert!(
        !parsed["pains"].as_array().unwrap().is_empty(),
        "hook SWR fallback must preserve 90d PAIN"
    );
    assert!(
        !parsed["synapses"].as_array().unwrap().is_empty(),
        "hook SWR fallback must preserve Co-change synapses"
    );

    // 3. Detached hook background spawn returns immediately (non-blocking) and debounces retries
    let stamp_path = neural_rebuild_stamp_path(&repo);
    let _ = std::fs::remove_file(&stamp_path);
    #[cfg(windows)]
    let fast_exe = PathBuf::from(
        std::env::var("ComSpec").unwrap_or_else(|_| "C:\\Windows\\System32\\cmd.exe".to_string()),
    );
    #[cfg(not(windows))]
    let fast_exe = if std::path::Path::new("/usr/bin/true").exists() {
        PathBuf::from("/usr/bin/true")
    } else {
        PathBuf::from("/bin/true")
    };

    let t0 = std::time::Instant::now();
    let spawned = spawn_detached_neural_build_with_exe(&fast_exe, &store_path, &proj.name, &repo, 30);
    let elapsed = t0.elapsed();
    assert!(spawned, "first detached rebuild trigger must win debounce slot and spawn");
    assert!(
        elapsed < std::time::Duration::from_millis(500),
        "detached spawn must return immediately without blocking (took {:?})",
        elapsed
    );
    assert!(
        !spawn_detached_neural_build_with_exe(&fast_exe, &store_path, &proj.name, &repo, 30),
        "immediate retry within cooldown must be suppressed by debounce stamp"
    );

    // 4. Multi-worktree P1-2 regression: `run_neural_build(Some(project), Some(worktree))`
    //    MUST honor `--repo <worktree>` instead of silently rebuilding only the primary repo root.
    let worktree = tmp.join("worktree_b");
    std::fs::create_dir_all(worktree.join("src")).unwrap();
    std::fs::write(worktree.join("src/wt_only.rs"), "pub fn wt_only() {}\n").unwrap();
    assert!(read_wt_cache_for_root(&worktree).is_none());
    run_neural_build(&store_path, Some(&proj.name), Some(&worktree), true).unwrap();
    let wt_cached = read_wt_cache_for_root(&worktree)
        .expect("run_neural_build with both <project> and --repo <worktree> must persist worktree wt cache");
    assert!(
        wt_cached.nodes.iter().any(|n| n.path_key == "src/wt_only.rs"),
        "worktree wt cache must index files from `--repo <worktree>`, not primary repo root"
    );

    // Cleanup
    let _ = std::fs::remove_file(&hist_path);
    let _ = std::fs::remove_file(&stamp_path);
    let _ = std::fs::remove_file(ambervein_core::neural::cache::wt_cache_path(&repo));
    let _ = std::fs::remove_file(ambervein_core::neural::cache::wt_cache_path(&worktree));
    let _ = std::fs::remove_dir_all(&tmp);
}
