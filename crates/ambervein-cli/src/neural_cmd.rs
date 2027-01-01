use crate::parsers::print_out;
use ambervein_core::{
    build_and_store_neural_caches, build_git_history_index, build_repo_file_index,
    load_slim_meta_from_ambervein_dir, normalize_target_path_fast, project_neural_slice,
    read_hist_cache_with_swr_for_root, read_wt_cache_for_root, refresh_hook_fast_mirrors,
    storage_lock::FileLockGuard, truncate_vein_card, write_hist_cache, write_wt_cache,
    CausalVeinMatchResult, NeuralSliceOptions, NeuralTruthView, ProjectStore, SliceLens,
    SliceToolMode,
};
use anyhow::{bail, Result};
use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};

pub(crate) fn resolve_match_project_and_path(
    project: Option<&str>,
    path_flag: Option<&str>,
    path_pos: Option<&str>,
    has_repo: bool,
) -> (Option<String>, Option<String>) {
    let clean = |opt: Option<&str>| {
        opt.map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
    };
    let explicit_path = clean(path_flag).or_else(|| clean(path_pos));
    let raw_proj = clean(project);
    if has_repo && explicit_path.is_none() {
        // `ambervein-cli vein match --explain --repo . src/lib.rs` places positional path in `project`
        (None, raw_proj)
    } else {
        (raw_proj, explicit_path)
    }
}

pub(crate) fn run_neural_build(
    store_path: &Path,
    project: Option<&str>,
    repo: Option<&Path>,
    json_mode: bool,
) -> Result<()> {
    let started = std::time::Instant::now();
    let (root_path, ignore_patterns, proj_label, proj_opt) = match (project, repo) {
        (Some(proj_ref), Some(repo_dir)) => {
            // Explicit `--repo` ALWAYS governs the target working tree root (critical for multi-worktree
            // Hook detached rebuilds), while `<project>` optionally supplies custom `ignore_patterns`.
            let p = repo_dir.to_path_buf();
            if !p.is_dir() {
                bail!("Repository directory does not exist: {}", p.display());
            }
            if let Ok(proj) = ProjectStore::open_readonly_for_project(store_path, proj_ref) {
                refresh_hook_fast_mirrors(store_path, &proj);
                (
                    p,
                    proj.ignore_patterns.clone(),
                    proj.name.clone(),
                    Some(proj),
                )
            } else {
                let slim = load_slim_meta_from_ambervein_dir(&p);
                let label = slim
                    .as_ref()
                    .map(|s| s.project_name.clone())
                    .unwrap_or_else(|| p.to_string_lossy().to_string());
                (
                    p,
                    ambervein_core::scanner::default_ignore_patterns(),
                    label,
                    None,
                )
            }
        }
        (None, Some(repo_dir)) => {
            let p = repo_dir.to_path_buf();
            if !p.is_dir() {
                bail!("Repository directory does not exist: {}", p.display());
            }
            let slim = load_slim_meta_from_ambervein_dir(&p);
            let label = slim
                .as_ref()
                .map(|s| s.project_name.clone())
                .unwrap_or_else(|| p.to_string_lossy().to_string());
            (
                p,
                ambervein_core::scanner::default_ignore_patterns(),
                label,
                None,
            )
        }
        (Some(proj_ref), None) => {
            let proj = ProjectStore::open_readonly_for_project(store_path, proj_ref)?;
            refresh_hook_fast_mirrors(store_path, &proj);
            (
                PathBuf::from(&proj.root_path),
                proj.ignore_patterns.clone(),
                proj.name.clone(),
                Some(proj),
            )
        }
        (None, None) => {
            bail!("Pass either <project> or --repo <PATH> to `ambervein-cli neural build`");
        }
    };

    let (wt, hist, wt_path, hist_path) =
        build_and_store_neural_caches(&root_path, &ignore_patterns)?;
    let elapsed_ms = started.elapsed().as_millis();

    let wt_edges: usize = wt.adj.iter().map(Vec::len).sum();
    let hist_nodes = hist.as_ref().map(|h| h.nodes.len()).unwrap_or(0);
    let hist_edges: usize = hist
        .as_ref()
        .map(|h| h.adj.iter().map(Vec::len).sum())
        .unwrap_or(0);
    let pain_hotspots = hist
        .as_ref()
        .map(|h| {
            h.nodes
                .iter()
                .filter(|n| {
                    n.node_kind == ambervein_core::NODE_KIND_PROD
                        && (n.pain_fix_90d >= 3 || n.pain_revert_90d >= 1)
                })
                .count()
        })
        .unwrap_or(0);

    let report = serde_json::json!({
        "project": proj_label,
        "project_id": proj_opt.as_ref().map(|p| p.id.as_str()),
        "root_path": root_path.to_string_lossy(),
        "elapsed_ms": elapsed_ms,
        "wt_cache_path": wt_path.to_string_lossy(),
        "wt_nodes": wt.nodes.len(),
        "wt_edges": wt_edges,
        "wt_truncated": wt.truncated,
        "hist_cache_path": hist_path.as_ref().map(|p| p.to_string_lossy().to_string()),
        "hist_head_oid": hist.as_ref().map(|h| h.head_oid.as_str()),
        "hist_is_shallow": hist.as_ref().map(|h| h.is_shallow).unwrap_or(false),
        "hist_commits_scanned": hist.as_ref().map(|h| h.commits_scanned).unwrap_or(0),
        "hist_nodes": hist_nodes,
        "hist_edges": hist_edges,
        "pain_hotspots": pain_hotspots,
    });

    if json_mode {
        print_out(&report, true)?;
    } else {
        println!(
            "[AmberVein Neural Build] {} ({} ms)\n  WT  : {} nodes, {} edges (truncated={}) -> {}\n  HIST: {} nodes, {} edges, {} pain hotspots (commits={}) -> {}",
            proj_label,
            elapsed_ms,
            wt.nodes.len(),
            wt_edges,
            wt.truncated,
            wt_path.display(),
            hist_nodes,
            hist_edges,
            pain_hotspots,
            hist.as_ref().map(|h| h.commits_scanned).unwrap_or(0),
            hist_path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "(non-git / no HEAD)".to_string()),
        );
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn run_vein_match_explain(
    store_path: &Path,
    project: Option<&str>,
    repo: Option<&Path>,
    raw_target: &str,
    tool_mode: SliceToolMode,
    active_lens: SliceLens,
    cos_min_bp: u16,
    json_mode: bool,
) -> Result<()> {
    let started = std::time::Instant::now();
    let (root_path, slim_opt, ignore_patterns) = if let Some(repo_dir) = repo {
        if !repo_dir.is_dir() {
            bail!("Repository directory does not exist: {}", repo_dir.display());
        }
        let slim = load_slim_meta_from_ambervein_dir(repo_dir);
        (
            repo_dir.to_path_buf(),
            slim,
            ambervein_core::scanner::default_ignore_patterns(),
        )
    } else if let Some(proj_ref) = project {
        let proj = ProjectStore::open_readonly_for_project(store_path, proj_ref)?;
        let root = PathBuf::from(&proj.root_path);
        let ignore = proj.ignore_patterns.clone();
        (root, Some(ambervein_core::SlimProjectMeta::from_project(&proj)), ignore)
    } else {
        // Default to current working directory in zero-ledger `--explain` mode
        let cwd = std::env::current_dir()?;
        let slim = load_slim_meta_from_ambervein_dir(&cwd);
        (cwd, slim, ambervein_core::scanner::default_ignore_patterns())
    };

    let seed_norm = normalize_target_path_fast(&root_path, raw_target);
    if seed_norm.is_empty() {
        bail!(
            "Target path '{}' could not be resolved inside repository '{}'",
            raw_target,
            root_path.display()
        );
    }

    let (wt_cache, wt_source) = match read_wt_cache_for_root(&root_path) {
        Some(c) => (Some(c), "cache"),
        None => match build_repo_file_index(&root_path, &ignore_patterns) {
            Ok(c) => {
                let _ = write_wt_cache(&root_path, &c);
                (Some(c), "live_built")
            }
            Err(_) => (None, "unavailable"),
        },
    };
    let (hist_cache, hist_source, hist_stale_head) = match read_hist_cache_with_swr_for_root(&root_path)
    {
        Some(r) if !r.stale_head => (Some(r.cache), "cache", false),
        fallback => match build_git_history_index(&root_path) {
            Ok(Some(c)) => {
                if let Some(probe) = ambervein_core::git_ops::probe_git_dirs(&root_path) {
                    let _ = write_hist_cache(&probe.common_dir, &c);
                }
                (Some(c), "live_built", false)
            }
            _ => match fallback {
                Some(r) => (Some(r.cache), "cache_stale_head", true),
                None => (None, "unavailable", false),
            },
        },
    };

    let truth = match slim_opt.as_ref() {
        Some(s) => NeuralTruthView::from_slim(s),
        None => NeuralTruthView::empty(),
    };

    let mut opts = NeuralSliceOptions::new(&seed_norm, tool_mode);
    opts.active_lens = active_lens;
    opts.cos_min_bp = cos_min_bp;
    opts.apply_silence_gate = true;
    opts.hist_stale_head = hist_stale_head;
    let slice = project_neural_slice(&truth, wt_cache.as_ref(), hist_cache.as_ref(), &opts);
    let elapsed_ms = started.elapsed().as_millis();

    let payload = serde_json::json!({
        "repo_root": root_path.to_string_lossy(),
        "zero_ledger": repo.is_some() && slim_opt.is_none(),
        "has_ambervein_truth": slim_opt.is_some(),
        "wt_source": wt_source,
        "hist_source": hist_source,
        "hist_stale_head": hist_stale_head,
        "cos_min_bp": cos_min_bp,
        "elapsed_ms": elapsed_ms,
        "slice": slice,
    });

    if json_mode {
        print_out(&payload, true)?;
    } else {
        let lens_display = if active_lens == SliceLens::Auto && slice.active_lens != SliceLens::Auto {
            format!("auto->{}", slice.active_lens.as_str())
        } else {
            slice.active_lens.as_str().to_string()
        };
        println!(
            "[AmberVein Explain] seed={} | mode={:?} | lens={} | coverage={:?} | cos_min_bp={} | {}ms",
            slice.seed_path,
            slice.tool_mode,
            lens_display,
            slice.coverage,
            cos_min_bp,
            elapsed_ms
        );
        println!(
            "  Sources : truth={} | wt={} | hist={}{}",
            if slim_opt.is_some() { "live(.ambervein/store)" } else { "zero-ledger(empty)" },
            wt_source,
            hist_source,
            if hist_stale_head { " (stale_head)" } else { "" }
        );
        println!(
            "  Gate    : silent={} (direct_LAW={}, VEIN={}, cross_dir_SYNAPSE={}, focused_PAIN={})",
            slice.silence_gate.silent,
            slice.silence_gate.direct_anchor_law_count,
            slice.silence_gate.vein_count,
            slice.silence_gate.cross_dir_synapse_count,
            slice.silence_gate.focused_pain_count
        );
        println!(
            "  Budget  : {}/{} canonical tok | slice_hash={}",
            slice.estimated_tokens,
            slice.token_budget,
            if slice.slice_hash.is_empty() { "(silent)" } else { &slice.slice_hash }
        );
        if slice.telegram_preview.is_empty() {
            println!("  Output  : <SILENT 0 B / 0 tok>");
        } else {
            println!("--- @AV-SLICE v1 ---\n{}", slice.telegram_preview);
        }
    }
    Ok(())
}


/// Pure-in-memory fast lookup of Causal Veins covering `target_path` with optional dual-key
/// namespaced session dedup (`vein:<id>` + `pulse:<path_key>`) and `max_chars` truncation.
/// Strictly zero directory scan and zero git subprocess calls.
#[cfg(test)]
pub(crate) fn execute_vein_match(
    store: &ProjectStore,
    project: &str,
    target_path: &str,
    seen_file: Option<&Path>,
    max_chars: usize,
) -> Result<CausalVeinMatchResult> {
    let proj = store.get_project(project)?;
    execute_vein_match_for_project(&proj, target_path, seen_file, max_chars)
}

pub(crate) fn execute_vein_match_for_project(
    project: &ambervein_core::Project,
    target_path: &str,
    seen_file: Option<&Path>,
    max_chars: usize,
) -> Result<CausalVeinMatchResult> {
    let mut result = ambervein_core::match_veins_for_path(project, target_path);
    if let Some(seen_path) = seen_file {
        if let Some(parent) = seen_path.parent() {
            if !parent.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        // Serialize concurrent Read/Edit hook invocations sharing the same session seen-file.
        let lock_path = PathBuf::from(format!("{}.lock", seen_path.display()));
        let _seen_lock = FileLockGuard::lock_exclusive(&lock_path).ok();

        let mut seen_vein_ids: HashSet<String> = HashSet::new();
        let mut needs_leading_newline = false;
        if let Ok(raw) = std::fs::read_to_string(seen_path) {
            needs_leading_newline = !raw.is_empty() && !raw.ends_with('\n');
            for line in raw.lines() {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if let Some(vid) = trimmed.strip_prefix("vein:") {
                    seen_vein_ids.insert(vid.to_string());
                } else if trimmed.starts_with("pulse:") || trimmed.starts_with("f:") || trimmed.starts_with("r:") {
                    // Other dual-key namespaces never suppress vein detail cards
                    continue;
                } else {
                    // Backwards-compatible legacy bare `<vein_id>` entry
                    seen_vein_ids.insert(trimmed.to_string());
                }
            }
        }
        if !seen_vein_ids.is_empty() {
            result
                .matches
                .retain(|item| !seen_vein_ids.contains(&item.vein_id));
        }
        result.matched_count = result.matches.len();
        result.card_markdown = if result.matches.is_empty() {
            String::new()
        } else {
            let mut sections = vec![format!(
                "[AmberVein Causal Veins L2 ({} matched for `{}`)]",
                result.matches.len(),
                result.query_path
            )];
            for item in &result.matches {
                sections.push(item.card_markdown.clone());
            }
            sections.join("\n\n")
        };
        if !result.matches.is_empty() {
            if let Ok(mut file) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(seen_path)
            {
                if needs_leading_newline {
                    let _ = writeln!(file);
                }
                for item in &result.matches {
                    let _ = writeln!(file, "vein:{}", item.vein_id);
                }
            }
        }
    }
    if !result.card_markdown.is_empty() {
        result.card_markdown = truncate_vein_card(&result.card_markdown, max_chars);
    }
    Ok(result)
}

