use ambervein_core::{
    absolutize_store_path, append_seen_records, build_neural_seen_path,
    evaluate_pre_store_short_circuit, fast_resolve_root_for_hook, load_seen_state,
    neural_cache_needs_rebuild, neural_path_key, normalize_target_path_fast, project_neural_slice,
    read_hist_cache_with_swr_for_root, read_valid_mcp_seed_stamp, read_wt_cache_for_root,
    resolve_slim_project_meta_for_hook, try_acquire_neural_rebuild_slot, NeuralSliceOptions,
    NeuralTruthView, PreStoreDecision, ProjectStore, SliceToolMode, DEFAULT_COS_MIN_BP,
    NEURAL_REBUILD_COOLDOWN_SECS,
};
use anyhow::{bail, Result};
use std::path::{Path, PathBuf};

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct FastHookStdinArgs {
    pub(crate) store: Option<PathBuf>,
    pub(crate) json_mode: bool,
    pub(crate) seen_file: Option<PathBuf>,
    pub(crate) max_chars: usize,
    pub(crate) tool_mode: SliceToolMode,
    pub(crate) cos_min_bp: u16,
    pub(crate) project: String,
}

/// Strictly Clap-equivalent zero-Clap pre-parser for `vein match <PROJECT> --hook-stdin ...`.
/// Supports `--flag=value` syntax and falls back to `None` (full Clap validation) on any
/// subcommand flag placed before `vein match`, duplicate single-value flags, `-`-prefixed values,
/// `--help`/`--explain`/`--path`, or unknown options.
pub(crate) fn parse_fast_hook_stdin_args(args: &[String]) -> Option<FastHookStdinArgs> {
    if args.len() < 4 || !args.iter().any(|a| a == "--hook-stdin") {
        return None;
    }
    if args.iter().any(|a| {
        a == "--help"
            || a == "-h"
            || a == "--explain"
            || a == "--path"
            || a.starts_with("--path=")
            || a == "--repo"
            || a.starts_with("--repo=")
    }) {
        return None;
    }

    let mut store: Option<PathBuf> = None;
    let mut json_mode = false;
    let mut seen_file: Option<PathBuf> = None;
    let mut max_chars: Option<usize> = None;
    let mut tool_mode: Option<SliceToolMode> = None;
    let mut cos_min_bp: Option<u16> = None;
    let mut saw_hook_stdin = false;
    let mut positionals: Vec<String> = Vec::new();

    let take_val = |inline: Option<&str>, args: &[String], idx: &mut usize| -> Option<String> {
        if let Some(v) = inline {
            return Some(v.to_string());
        }
        *idx += 1;
        let v = args.get(*idx)?;
        if v.starts_with('-') {
            return None;
        }
        Some(v.clone())
    };

    let mut i = 0usize;
    while i < args.len() {
        let raw = args[i].as_str();
        if !raw.starts_with('-') {
            positionals.push(raw.to_string());
            i += 1;
            continue;
        }
        let in_match_subcmd =
            positionals.len() >= 2 && positionals[0] == "vein" && positionals[1] == "match";
        let (flag, inline_val) = match raw.split_once('=') {
            Some((f, v)) => (f, Some(v)),
            None => (raw, None),
        };
        match flag {
            "--store" => {
                if store.is_some() {
                    return None;
                }
                let val = take_val(inline_val, args, &mut i)?;
                store = Some(PathBuf::from(val));
            }
            "--json" => {
                if inline_val.is_some() || json_mode {
                    return None;
                }
                json_mode = true;
            }
            "--hook-stdin" => {
                if !in_match_subcmd || inline_val.is_some() || saw_hook_stdin {
                    return None;
                }
                saw_hook_stdin = true;
            }
            "--seen-file" => {
                if !in_match_subcmd || seen_file.is_some() {
                    return None;
                }
                let val = take_val(inline_val, args, &mut i)?;
                seen_file = Some(PathBuf::from(val));
            }
            "--max-chars" => {
                if !in_match_subcmd || max_chars.is_some() {
                    return None;
                }
                let val = take_val(inline_val, args, &mut i)?;
                max_chars = Some(val.parse::<usize>().ok()?);
            }
            "--tool-mode" => {
                if !in_match_subcmd || tool_mode.is_some() {
                    return None;
                }
                let val = take_val(inline_val, args, &mut i)?;
                tool_mode = Some(SliceToolMode::parse_opt(&val));
            }
            "--cos-min-bp" => {
                if !in_match_subcmd || cos_min_bp.is_some() {
                    return None;
                }
                let val = take_val(inline_val, args, &mut i)?;
                cos_min_bp = Some(val.parse::<u16>().ok()?);
            }
            _ => return None,
        }
        i += 1;
    }

    if !saw_hook_stdin || positionals.len() != 3 || positionals[0] != "vein" || positionals[1] != "match"
    {
        return None;
    }

    Some(FastHookStdinArgs {
        store,
        json_mode,
        seen_file,
        max_chars: max_chars.unwrap_or(2400),
        tool_mode: tool_mode.unwrap_or(SliceToolMode::Auto),
        cos_min_bp: cos_min_bp.unwrap_or(DEFAULT_COS_MIN_BP),
        project: positionals.remove(2),
    })
}

/// Zero-Clap ultra-fast pre-dispatch for `vein match <PROJECT> --hook-stdin ...` so hot
/// PreToolUse hooks bypass building Clap's full subcommand tree (`~0.8–1.5ms` saved per call).
/// Returns `Ok(true)` if handled, `Ok(false)` to fall through to normal `Cli::parse()`.
pub(crate) fn try_fast_hook_stdin_dispatch() -> Result<bool> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(parsed) = parse_fast_hook_stdin_args(&args) else {
        return Ok(false);
    };
    let store_path = parsed.store.unwrap_or_else(ProjectStore::default_store_path);

    const MAX_HOOK_STDIN_BYTES: u64 = 4 * 1024 * 1024;
    let mut raw_bytes = Vec::new();
    let mut limited = std::io::Read::take(std::io::stdin(), MAX_HOOK_STDIN_BYTES);
    let _ = std::io::Read::read_to_end(&mut limited, &mut raw_bytes);
    let raw_text = String::from_utf8_lossy(&raw_bytes);
    if let Some(output) = run_hook_stdin_match(
        &store_path,
        &parsed.project,
        &raw_text,
        parsed.seen_file.as_deref(),
        parsed.max_chars,
        parsed.tool_mode,
        parsed.cos_min_bp,
        parsed.json_mode,
    )? {
        println!("{}", output);
    }
    Ok(true)
}


pub(crate) fn infer_tool_mode_from_name(name: &str) -> SliceToolMode {
    let lower = name.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return SliceToolMode::Auto;
    }
    if lower.contains("edit")
        || lower.contains("write")
        || lower.contains("replace")
        || lower.contains("patch")
        || lower.contains("notebook")
        || lower.contains("create_file")
        || lower.contains("delete_file")
    {
        SliceToolMode::Edit
    } else if lower.contains("read")
        || lower.contains("view")
        || lower == "cat"
        || lower.contains("glob")
        || lower.contains("grep")
    {
        SliceToolMode::Read
    } else {
        SliceToolMode::Auto
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParsedHookPayload {
    pub(crate) target_path: String,
    pub(crate) session_id: String,
    pub(crate) tool_mode: SliceToolMode,
}

/// Parse AI Agent `PreToolUse` / `BeforeTool` hook stdin JSON without external tools (`jq` / `bash`).
/// Strips leading UTF-8 BOM (`\u{feff}`) emitted by Windows PowerShell pipes, extracts
/// `target_path`, `session_id` (ASCII alphanumeric/`_`/`-`, max 64 chars, fallback `"default"`),
/// and optional `tool_name` -> `SliceToolMode`.
pub(crate) fn parse_hook_stdin_payload_full(raw: &str) -> Option<ParsedHookPayload> {
    let trimmed = raw.trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        return None;
    }
    let val: serde_json::Value = serde_json::from_str(trimmed).ok()?;
    let pick = |ptr: &str| {
        val.pointer(ptr)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
    };
    const PATH_POINTERS: &[&str] = &[
        "/tool_input/file_path",
        "/tool_input/path",
        "/tool_input/target_file",
        "/tool_input/TargetFile",
        "/tool_input/Path",
        "/toolCall/args/Path",
        "/toolCall/args/path",
        "/toolCall/args/file_path",
        "/toolCall/args/TargetFile",
        "/toolCall/args/target_file",
        "/toolCall/args/AbsolutePath",
        "/input/file_path",
        "/input/path",
        "/input/target_file",
        "/arguments/file_path",
        "/arguments/path",
        "/file_path",
        "/path",
        "/target_file",
    ];
    let target_path = PATH_POINTERS.iter().find_map(|ptr| pick(ptr))?.to_string();

    const SESSION_POINTERS: &[&str] = &[
        "/session_id",
        "/sessionId",
        "/conversation_id",
        "/conversationId",
    ];
    let raw_sid = SESSION_POINTERS
        .iter()
        .find_map(|ptr| pick(ptr))
        .unwrap_or("default");
    let sanitized: String = raw_sid
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .take(64)
        .collect();
    let session_id = if sanitized.is_empty() {
        "default".to_string()
    } else {
        sanitized
    };

    const TOOL_NAME_POINTERS: &[&str] = &[
        "/tool_name",
        "/toolName",
        "/tool",
        "/toolCall/name",
        "/name",
    ];
    let tool_mode = TOOL_NAME_POINTERS
        .iter()
        .find_map(|ptr| pick(ptr))
        .map(infer_tool_mode_from_name)
        .unwrap_or(SliceToolMode::Auto);

    Some(ParsedHookPayload {
        target_path,
        session_id,
        tool_mode,
    })
}

#[cfg(test)]
pub(crate) fn parse_hook_stdin_payload(raw: &str) -> Option<(String, String)> {
    parse_hook_stdin_payload_full(raw).map(|p| (p.target_path, p.session_id))
}

#[cfg(test)]
pub(crate) fn build_default_hook_seen_path(store_path: &Path, project: &str, sanitized_sid: &str) -> PathBuf {
    let abs_store = absolutize_store_path(store_path);
    build_neural_seen_path(&abs_store, project, None, sanitized_sid)
}

/// Spawn a detached background `ambervein-cli neural build` child process without blocking
/// the `<15ms` Hook hot path.
///
/// Windows hard invariant: MUST set `CREATE_NO_WINDOW (0x0800_0000)` and redirect
/// `stdin`/`stdout`/`stderr` to `Stdio::null()` so the parent hook pipe NEVER hangs waiting
/// on inherited descriptors and never flashes a console window.
pub(crate) fn spawn_detached_neural_build_with_exe(
    exe: &Path,
    store_path: &Path,
    project: &str,
    root: &Path,
    cooldown_secs: u64,
) -> bool {
    if !try_acquire_neural_rebuild_slot(root, cooldown_secs) {
        return false;
    }
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("--store")
        .arg(store_path)
        .arg("neural")
        .arg("build")
        .arg(project)
        .arg("--repo")
        .arg(root)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.spawn().is_ok()
}

pub(crate) fn try_spawn_detached_neural_build(store_path: &Path, project: &str, root: &Path) -> bool {
    // Under unit tests `current_exe()` is the test harness binary, not `ambervein-cli`.
    if cfg!(test) || std::env::var_os("AMBERVEIN_DISABLE_HOOK_DETACHED_REBUILD").is_some() {
        return false;
    }
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    spawn_detached_neural_build_with_exe(
        &exe,
        store_path,
        project,
        root,
        NEURAL_REBUILD_COOLDOWN_SECS,
    )
}

/// Core `<15ms` Pre-Store Hook hot path shared by `--hook-stdin` and hook `--path`:
/// 1. Pre-Store sliding refractory short-circuit (`~5.5ms`, zero `.ambervein/` or store reads);
/// 2. Zero-ledger `.ambervein/` / `slim_meta.json` truth resolution (never calls `ProjectStore::open`);
/// 3. Fail-open reads of OS-isolated `wt` (5ms shared lock) and `hist` (0-lock SWR fallback) — NEVER rescans synchronously;
/// 4. Cross-process `mcp-seed` branch stamp absorption (absorbs VEIN/SYNAPSE, always keeps LAW/PAIN);
/// 5. Pure `project_neural_slice` -> Attention-Native Recency-Last `@AV-SLICE v1` + silence gate (`0 B`);
/// 6. Detached debounced background `neural build` spawn when cache is missing or `stale_head == true`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_hook_neural_match(
    store_path: &Path,
    project: &str,
    raw_target_path: &str,
    session_id: &str,
    seen_file: Option<&Path>,
    tool_mode: SliceToolMode,
    cos_min_bp: u16,
    json_mode: bool,
) -> Result<Option<String>> {
    let now_unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let abs_store = absolutize_store_path(store_path);

    // Phase 1: Ultra-fast `<0.05ms` root lookup + Pre-Store sliding refractory check
    let fast_root = fast_resolve_root_for_hook(store_path, project, raw_target_path);
    let default_seen;
    let effective_seen = match seen_file {
        Some(p) => p,
        None => {
            default_seen =
                build_neural_seen_path(&abs_store, project, fast_root.as_deref(), session_id);
            default_seen.as_path()
        }
    };

    let pre_rel = fast_root
        .as_deref()
        .map(|r| normalize_target_path_fast(r, raw_target_path))
        .unwrap_or_else(|| {
            if Path::new(raw_target_path).is_absolute() {
                String::new()
            } else {
                ambervein_core::scanner::normalize_rel(raw_target_path)
            }
        });
    let pre_rel_key = neural_path_key(&pre_rel);

    let mut seen_state = load_seen_state(effective_seen, session_id, now_unix);
    let mut pre_decision = PreStoreDecision::Proceed;
    if !pre_rel_key.is_empty() {
        pre_decision = evaluate_pre_store_short_circuit(
            &seen_state,
            &pre_rel_key,
            tool_mode,
            session_id,
            now_unix,
        );
        if pre_decision == PreStoreDecision::ShortCircuit {
            return Ok(None);
        }
    }

    // Phase 2: Lock-free lightweight surface truth resolution (never calls `ProjectStore::open`)
    let Some(slim) = resolve_slim_project_meta_for_hook(store_path, project, raw_target_path)
    else {
        if json_mode {
            bail!("Project '{}' not found", project);
        }
        return Ok(None);
    };

    let root = Path::new(&slim.root_path);
    let rel_path = normalize_target_path_fast(root, raw_target_path);
    if rel_path.is_empty() {
        return Ok(None);
    }
    let rel_key = neural_path_key(&rel_path);

    // If cold-start couldn't resolve root before Phase 2, re-check Pre-Store refractory now
    // (before touching `wt`/`hist` caches)
    let fallback_seen;
    let final_seen = if seen_file.is_some() || fast_root.is_some() {
        effective_seen
    } else {
        fallback_seen = build_neural_seen_path(&abs_store, project, Some(root), session_id);
        seen_state = load_seen_state(&fallback_seen, session_id, now_unix);
        fallback_seen.as_path()
    };

    if pre_rel_key.is_empty() || pre_rel_key != rel_key {
        pre_decision = evaluate_pre_store_short_circuit(
            &seen_state,
            &rel_key,
            tool_mode,
            session_id,
            now_unix,
        );
        if pre_decision == PreStoreDecision::ShortCircuit {
            return Ok(None);
        }
    }

    // Phase 3: Fail-open cache reads (0-lock SWR `hist`, 5ms shared-lock `wt`; Hook NEVER rescans synchronously)
    let wt_cache = read_wt_cache_for_root(root);
    let hist_read = read_hist_cache_with_swr_for_root(root);
    let hist_stale_head = hist_read.as_ref().is_some_and(|r| r.stale_head);
    let should_rebuild = neural_cache_needs_rebuild(root, wt_cache.is_some(), hist_read.as_ref());
    let hist_cache = hist_read.map(|r| r.cache);

    // Phase 4: Cross-process MCP seed stamp check (`<0.1ms`, 0 git subprocesses)
    let mut absorb_vein_and_synapse = false;
    let mut suppressed_veins = seen_state.active_veins.clone();
    if let Some(stamp) = read_valid_mcp_seed_stamp(root, &slim.project_id, now_unix) {
        for vid in &stamp.vein_ids {
            suppressed_veins.insert(vid.clone());
        }
        if stamp.todo_paths.iter().any(|tp| {
            !tp.is_empty()
                && (tp == &rel_key
                    || rel_key.starts_with(&format!("{}/", tp))
                    || tp.starts_with(&format!("{}/", rel_key)))
        }) {
            absorb_vein_and_synapse = true;
        }
    }

    // Phase 5: Pure single-source-of-truth `project_neural_slice -> NeuralSliceIR`
    let truth = NeuralTruthView::from_slim(&slim);
    let mut opts = NeuralSliceOptions::new(&rel_path, tool_mode);
    opts.is_hook_surface = true;
    opts.cos_min_bp = cos_min_bp;
    opts.suppressed_vein_ids = suppressed_veins;
    opts.absorb_vein_and_synapse = absorb_vein_and_synapse;
    opts.law_only_penetration = pre_decision == PreStoreDecision::EditDirectLawOnly;
    opts.apply_silence_gate = true;
    opts.hist_stale_head = hist_stale_head;

    let slice = project_neural_slice(&truth, wt_cache.as_ref(), hist_cache.as_ref(), &opts);

    // Phase 6: Append namespaced sliding-refractory records (`Read` NEVER writes `f:w:`)
    let mut records: Vec<String> = Vec::new();
    match tool_mode {
        SliceToolMode::Read => {
            records.push(format!("f:r:{}", rel_key));
            if !slice.telegram_preview.is_empty() {
                records.push(format!("r:emit:{}", rel_key));
            }
        }
        SliceToolMode::Edit => {
            if slice.silence_gate.direct_anchor_law_count > 0 {
                records.push(format!("f:w:law:{}", rel_key));
            } else {
                records.push(format!("f:w:{}", rel_key));
            }
        }
        SliceToolMode::Auto => {
            if slice.silence_gate.direct_anchor_law_count > 0 {
                records.push(format!("f:w:law:{}", rel_key));
            } else {
                records.push(format!("f:r:{}", rel_key));
            }
        }
    }
    for v in &slice.veins {
        records.push(format!("v:{}", v.vein_id));
    }
    append_seen_records(
        final_seen,
        seen_state.needs_leading_newline,
        now_unix,
        &records,
    );

    // Phase 7: Detached debounced background rebuild (zero blocking, Windows CREATE_NO_WINDOW + Stdio::null)
    if should_rebuild {
        let _ = try_spawn_detached_neural_build(store_path, project, root);
    }

    if json_mode {
        Ok(Some(serde_json::to_string_pretty(&slice)?))
    } else if !slice.telegram_preview.is_empty() {
        Ok(Some(slice.telegram_preview))
    } else {
        Ok(None)
    }
}

/// End-to-end `--hook-stdin` handler: parses stdin BEFORE opening any metadata/cache, runs the
/// `<15ms` Pre-Store short-circuit + `@AV-SLICE v1` hot path, and fails open in non-JSON mode.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_hook_stdin_match(
    store_path: &Path,
    project: &str,
    raw_stdin: &str,
    seen_file: Option<&Path>,
    _max_chars: usize,
    cli_tool_mode: SliceToolMode,
    cos_min_bp: u16,
    json_mode: bool,
) -> Result<Option<String>> {
    let Some(parsed) = parse_hook_stdin_payload_full(raw_stdin) else {
        if json_mode {
            bail!("Invalid or missing tool_input path in --hook-stdin JSON payload");
        }
        return Ok(None);
    };
    let effective_tool_mode = if cli_tool_mode != SliceToolMode::Auto {
        cli_tool_mode
    } else {
        parsed.tool_mode
    };
    match run_hook_neural_match(
        store_path,
        project,
        &parsed.target_path,
        &parsed.session_id,
        seen_file,
        effective_tool_mode,
        cos_min_bp,
        json_mode,
    ) {
        Ok(out) => Ok(out),
        Err(_) if !json_mode => Ok(None),
        Err(e) => Err(e),
    }
}
