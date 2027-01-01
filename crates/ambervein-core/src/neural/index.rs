//! Offline static repository index (`RepoFileIndex` -> `NeuralWtCache`) and single-pass
//! zero-float `u128` Git behavioral mining (`NeuralHistCache`).
//!
//! Reuses `source_lex.rs` for comment/string/`#[cfg(test)]` stripping and `git_ops` for
//! controlled read-only Git subprocess execution (`GIT_OPTIONAL_LOCKS=0`, `-z`).

use super::{
    COCHANGE_MAX_FILES, COCHANGE_MIN_FILES, COS_SQ_BP_SCALE, EDGE_CO_CHANGE, EDGE_CROSS_BOUNDARY,
    EDGE_DOC_PAIR, EDGE_IMPORT_IN, EDGE_IMPORT_OUT, EDGE_TEST_PAIR, INDEX_MAX_DEPTH,
    INDEX_MAX_FILE_BYTES, INDEX_MAX_RAW_ENTRIES, INDEX_MAX_SOURCE_FILES, MIN_COCHANGE_COUNT,
    MIN_COS_SQ_BP, NEURAL_CACHE_FORMAT_VERSION, NEURAL_MAX_COMMITS, NEURAL_PAIN_WINDOW_DAYS,
    NODE_KIND_CONFIG, NODE_KIND_DOC, NODE_KIND_PROD, NODE_KIND_TEST, NeuralHistCache,
    NeuralWtCache, PAIN_MAX_COMMIT_FILES, SliceEdge, SliceNode,
};
use crate::git_ops::{collect_neural_git_history, read_git_head_fast};
use crate::guardrails::symbol_exists_in_source;
use crate::scanner::{normalize_rel, should_ignore, validate_rel_path};
use crate::source_lex::{detect_source_lang, is_test_file_path, strip_comments_only, SourceLang};
use crate::store::StoreError;
use chrono::Utc;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

const BINARY_PROBE_BYTES: usize = 4096;
const MAX_DOC_FILES: usize = 256;
const MAX_DOC_READ_BYTES: u64 = 32 * 1024;
const MAX_DOC_PAIR_LINKS_PER_DOC: usize = 12;
const MAX_SUGGESTED_SYMBOLS: usize = 3;
const MAX_FIX_TITLE_CHARS: usize = 32;

/// Platform-canonical path key matching `veins::path_key` and `scanner::rel_eq_normalized`.
pub fn neural_path_key(raw: &str) -> String {
    let norm = normalize_rel(raw);
    #[cfg(any(windows, target_os = "macos"))]
    {
        norm.to_lowercase()
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        norm
    }
}

fn is_symlink_or_reparse(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        meta.file_type().is_symlink()
            || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

/// Top-level directory segment (lowercased) for O(1) `CROSS_BOUNDARY` detection.
pub(crate) fn top_dir_segment(path_key: &str) -> &str {
    match path_key.split_once('/') {
        Some((top, _)) => top,
        None => "",
    }
}

/// Coarse language family for `CROSS_BOUNDARY` detection (e.g. Rust vs JS/TS vs Python vs Doc).
pub(crate) fn lang_family(path_key: &str) -> u8 {
    let ext = Path::new(path_key)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "rs" => 1,
        "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" => 2,
        "py" | "pyi" => 3,
        "go" => 4,
        "java" | "kt" | "kts" => 5,
        "cs" => 6,
        "c" | "h" | "cpp" | "cc" | "cxx" | "hpp" => 7,
        "swift" => 8,
        "php" => 9,
        "rb" => 10,
        "md" | "mdx" => 20,
        _ => 30,
    }
}

pub(crate) fn is_cross_boundary(a_key: &str, b_key: &str) -> bool {
    let top_a = top_dir_segment(a_key);
    let top_b = top_dir_segment(b_key);
    if top_a != top_b {
        return true;
    }
    lang_family(a_key) != lang_family(b_key)
}

pub(crate) fn is_different_parent_dir(a_key: &str, b_key: &str) -> bool {
    parent_dir(a_key) != parent_dir(b_key)
}

pub(crate) fn classify_node_kind(rel_path: &str) -> u8 {
    let lower = rel_path.to_ascii_lowercase();
    if lower.ends_with(".md") || lower.ends_with(".mdx") {
        return NODE_KIND_DOC;
    }
    if is_test_file_path(rel_path) {
        return NODE_KIND_TEST;
    }
    let fname = lower.rsplit('/').next().unwrap_or(&lower);
    if lower.ends_with(".toml")
        || lower.ends_with(".json")
        || lower.ends_with(".yaml")
        || lower.ends_with(".yml")
        || fname.contains(".config.")
        || fname == "build.rs"
    {
        return NODE_KIND_CONFIG;
    }
    NODE_KIND_PROD
}

/// Supported source extensions for `RepoFileIndex`.
pub fn source_extension(file_name: &str) -> Option<&'static str> {
    let (_, raw_ext) = file_name.rsplit_once('.')?;
    match raw_ext.to_ascii_lowercase().as_str() {
        "rs" => Some("rs"),
        "ts" => Some("ts"),
        "tsx" => Some("tsx"),
        "js" => Some("js"),
        "jsx" => Some("jsx"),
        "mjs" => Some("mjs"),
        "cjs" => Some("cjs"),
        "py" | "pyi" => Some("py"),
        "go" => Some("go"),
        "java" => Some("java"),
        "kt" | "kts" => Some("kt"),
        "cs" => Some("cs"),
        "cpp" | "cc" | "cxx" => Some("cpp"),
        "c" => Some("c"),
        "h" | "hpp" => Some("hpp"),
        "swift" => Some("swift"),
        "rb" => Some("rb"),
        "php" => Some("php"),
        _ => None,
    }
}

fn is_doc_file(file_name: &str) -> bool {
    let lower = file_name.to_ascii_lowercase();
    lower.ends_with(".md") || lower.ends_with(".mdx")
}

fn is_noise_source_file(file_name: &str) -> bool {
    let lower = file_name.to_ascii_lowercase();
    lower.ends_with(".min.js")
        || lower.ends_with(".min.mjs")
        || lower.ends_with(".bundle.js")
        || lower.ends_with(".d.ts")
        || lower.ends_with(".generated.ts")
        || lower.ends_with(".generated.rs")
}

fn is_ignored_dir_name(name: &str, ignore_patterns: &[String]) -> bool {
    if name.eq_ignore_ascii_case(".git")
        || name.eq_ignore_ascii_case(".ambervein")
        || should_ignore(name, ignore_patterns)
    {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "node_modules"
            | "target"
            | "dist"
            | "build"
            | "out"
            | ".next"
            | ".nuxt"
            | ".svelte-kit"
            | ".turbo"
            | ".cache"
            | ".parcel-cache"
            | ".vite"
            | ".venv"
            | "venv"
            | "__pycache__"
            | "vendor"
            | "third_party"
            | "coverage"
            | "generated"
            | "gen"
            | "__snapshots__"
            | "__mocks__"
            | "node_modules_cache"
            | ".idea"
            | ".vscode"
    )
}

/// Safe bounded text reader enforcing canonical root containment (`gr-56856e10`).
fn read_bounded_under_root(
    canon_root: &Path,
    rel_path: &str,
    max_bytes: u64,
) -> Option<String> {
    let norm = validate_rel_path(rel_path).ok()?;
    let joined = canon_root.join(&norm);
    let meta = fs::symlink_metadata(&joined).ok()?;
    if is_symlink_or_reparse(&meta) || !meta.is_file() {
        return None;
    }
    let canon_file = fs::canonicalize(&joined).ok()?;
    if !canon_file.starts_with(canon_root) {
        return None;
    }
    let file = File::open(&canon_file).ok()?;
    let mut bytes = Vec::new();
    file.take(max_bytes).read_to_end(&mut bytes).ok()?;
    let probe = bytes.len().min(BINARY_PROBE_BYTES);
    if bytes[..probe].contains(&0) {
        return None;
    }
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

struct ScannedEntry {
    rel_path: String,
    path_key: String,
    ext: String,
    node_kind: u8,
    line_count: u32,
    exported_symbol_count: u16,
    top_symbols: Vec<String>,
    raw_imports: Vec<String>,
    rust_mod_decls: Vec<String>,
}

/// Build the offline static `NeuralWtCache` (`RepoFileIndex`) using a single-queue BFS that
/// filters non-source extensions *before* counting the 1,500-file source budget (preventing
/// asset-heavy repos such as Unity `Assets/Scripts/` from starving scripts).
pub fn build_repo_file_index(
    root: &Path,
    ignore_patterns: &[String],
) -> Result<NeuralWtCache, StoreError> {
    if !root.is_dir() {
        return Err(StoreError::RuleViolation(format!(
            "Project root directory does not exist: {}",
            root.display()
        )));
    }
    let canon_root = fs::canonicalize(root).map_err(|e| {
        StoreError::RuleViolation(format!(
            "Failed to canonicalize project root {}: {}",
            root.display(),
            e
        ))
    })?;

    // Single-queue BFS: `(abs_dir, rel_dir, depth)`
    let mut queue: VecDeque<(PathBuf, String, usize)> = VecDeque::new();
    queue.push_back((canon_root.clone(), String::new(), 0));

    let mut raw_entries: usize = 0;
    let mut truncated = false;
    let mut source_candidates: Vec<(String, String)> = Vec::new();
    let mut doc_candidates: Vec<String> = Vec::new();

    while let Some((dir_abs, dir_rel, depth)) = queue.pop_front() {
        if raw_entries >= INDEX_MAX_RAW_ENTRIES {
            truncated = true;
            break;
        }
        if source_candidates.len() >= INDEX_MAX_SOURCE_FILES && doc_candidates.len() >= MAX_DOC_FILES
        {
            break;
        }
        let Ok(rd) = fs::read_dir(&dir_abs) else {
            continue;
        };
        let mut children: Vec<(String, PathBuf, bool)> = Vec::new();
        for entry in rd.flatten() {
            raw_entries += 1;
            if raw_entries > INDEX_MAX_RAW_ENTRIES {
                truncated = true;
                break;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if is_symlink_or_reparse(&meta) {
                continue;
            }
            if meta.is_dir() {
                if is_ignored_dir_name(&name, ignore_patterns) {
                    continue;
                }
                // Skip dev-mode `<repo>/data/` containing `ambervein_store.json` at depth 0
                if depth == 0
                    && name.eq_ignore_ascii_case("data")
                    && path.join("ambervein_store.json").is_file()
                {
                    continue;
                }
                children.push((name, path, true));
            } else if meta.is_file() {
                if should_ignore(&name, ignore_patterns) || is_noise_source_file(&name) {
                    continue;
                }
                children.push((name, path, false));
            }
        }
        // Deterministic ordering within every directory
        children.sort_by(|a, b| a.0.cmp(&b.0));

        for (name, path, is_dir) in children {
            let rel = if dir_rel.is_empty() {
                name.clone()
            } else {
                format!("{}/{}", dir_rel, name)
            };
            if is_dir {
                if depth < INDEX_MAX_DEPTH {
                    queue.push_back((path, rel, depth + 1));
                } else {
                    truncated = true;
                }
            } else if let Some(ext) = source_extension(&name) {
                if source_candidates.len() < INDEX_MAX_SOURCE_FILES {
                    source_candidates.push((rel, ext.to_string()));
                } else {
                    truncated = true;
                }
            } else if is_doc_file(&name) && doc_candidates.len() < MAX_DOC_FILES {
                doc_candidates.push(rel);
            }
        }
    }

    // Read and lex source files under canonical root containment
    let mut scanned: Vec<ScannedEntry> = Vec::with_capacity(source_candidates.len());
    for (rel_path, ext) in source_candidates {
        let Some(content) = read_bounded_under_root(&canon_root, &rel_path, INDEX_MAX_FILE_BYTES)
        else {
            continue;
        };
        let norm = normalize_rel(&rel_path);
        let pkey = neural_path_key(&norm);
        let node_kind = classify_node_kind(&norm);
        let line_count = content.lines().count().min(u32::MAX as usize) as u32;
        let skip_cfg_test = node_kind != NODE_KIND_TEST;

        let cleaned_owned;
        let lexed: &str = if let Some(lang) = detect_source_lang(&norm) {
            cleaned_owned = strip_comments_only(lang, &content, skip_cfg_test);
            &cleaned_owned
        } else {
            &content
        };

        let (exported_symbol_count, top_symbols) =
            extract_entry_symbols_from_lexed(&norm, &content, lexed, &ext);
        let (raw_imports, rust_mod_decls) = extract_imports_and_mods_from_lexed(lexed, &ext);

        scanned.push(ScannedEntry {
            rel_path: norm,
            path_key: pkey,
            ext,
            node_kind,
            line_count,
            exported_symbol_count: exported_symbol_count.min(u16::MAX as usize) as u16,
            top_symbols,
            raw_imports,
            rust_mod_decls,
        });
    }

    // Add doc nodes (after source nodes, sorted deterministically)
    let mut doc_contents: Vec<(usize, String)> = Vec::new();
    let mut all_nodes: Vec<SliceNode> = Vec::with_capacity(scanned.len() + doc_candidates.len());
    let mut exact_lookup: HashMap<String, usize> =
        HashMap::with_capacity(scanned.len() + doc_candidates.len());
    let mut stem_lookup: HashMap<String, Vec<usize>> = HashMap::new();
    let mut dir_index_lookup: HashMap<String, usize> = HashMap::new();
    let mut file_stem_to_prod: HashMap<String, Vec<usize>> = HashMap::new();

    for (idx, entry) in scanned.iter().enumerate() {
        let display_path = if entry.rel_path == entry.path_key {
            None
        } else {
            Some(entry.rel_path.clone())
        };
        all_nodes.push(SliceNode {
            path_key: entry.path_key.clone(),
            display_path,
            node_kind: entry.node_kind,
            degree: 0,
            pain_fix_90d: 0,
            pain_revert_90d: 0,
            last_fix_title: None,
            top_symbols: entry.top_symbols.clone(),
            line_count: entry.line_count,
            exported_symbol_count: entry.exported_symbol_count,
            git_commit_count: 0,
        });

        let ci_key = entry.rel_path.to_ascii_lowercase();
        exact_lookup.insert(ci_key.clone(), idx);

        let no_ext = strip_extension(&ci_key);
        stem_lookup.entry(no_ext.to_string()).or_default().push(idx);

        if let Some((dir, fname)) = ci_key.rsplit_once('/') {
            let fstem = strip_extension(fname);
            if matches!(fstem, "index" | "mod" | "__init__" | "lib") {
                dir_index_lookup.entry(dir.to_string()).or_insert(idx);
            }
        }
        if entry.node_kind == NODE_KIND_PROD {
            let bare_stem = file_stem(&ci_key).to_string();
            if !matches!(bare_stem.as_str(), "mod" | "lib" | "main" | "index" | "__init__") {
                file_stem_to_prod.entry(bare_stem).or_default().push(idx);
            }
        }
    }

    for doc_rel in doc_candidates {
        let norm = normalize_rel(&doc_rel);
        let pkey = neural_path_key(&norm);
        let ci_key = norm.to_ascii_lowercase();
        if exact_lookup.contains_key(&ci_key) {
            continue;
        }
        let Some(text) = read_bounded_under_root(&canon_root, &norm, MAX_DOC_READ_BYTES) else {
            continue;
        };
        let idx = all_nodes.len();
        let display_path = if norm == pkey { None } else { Some(norm) };
        all_nodes.push(SliceNode {
            path_key: pkey,
            display_path,
            node_kind: NODE_KIND_DOC,
            degree: 0,
            pain_fix_90d: 0,
            pain_revert_90d: 0,
            last_fix_title: None,
            top_symbols: Vec::new(),
            line_count: text.lines().count().min(u32::MAX as usize) as u32,
            exported_symbol_count: 0,
            git_commit_count: 0,
        });
        exact_lookup.insert(ci_key, idx);
        doc_contents.push((idx, text));
    }

    // Build merged edge bitmasks per directed pair `(src_idx, dst_idx) -> kind_mask`
    let n_nodes = all_nodes.len();
    let mut adj_maps: Vec<BTreeMap<u32, u8>> = vec![BTreeMap::new(); n_nodes];

    let add_edge = |adj: &mut [BTreeMap<u32, u8>],
                    nodes: &[SliceNode],
                    src: usize,
                    dst: usize,
                    bit: u8| {
        if src == dst {
            return;
        }
        let mut mask = bit;
        if is_cross_boundary(&nodes[src].path_key, &nodes[dst].path_key) {
            mask |= EDGE_CROSS_BOUNDARY;
        }
        *adj[src].entry(dst as u32).or_insert(0) |= mask;
    };

    // 1. Static imports (`IMPORT_OUT` on caller, `IMPORT_IN` on target)
    for (caller_idx, file) in scanned.iter().enumerate() {
        let caller_dir = parent_dir(&file.rel_path);
        let caller_stem = file_stem(&file.rel_path);

        for mod_name in &file.rust_mod_decls {
            for cand in rust_mod_candidates(caller_dir, caller_stem, mod_name) {
                if let Some(&target_idx) = exact_lookup.get(&cand.to_ascii_lowercase()) {
                    if target_idx != caller_idx {
                        add_edge(&mut adj_maps, &all_nodes, caller_idx, target_idx, EDGE_IMPORT_OUT);
                        add_edge(&mut adj_maps, &all_nodes, target_idx, caller_idx, EDGE_IMPORT_IN);
                    }
                    break;
                }
            }
        }

        for spec in &file.raw_imports {
            if let Some(target_idx) = resolve_import_target(
                spec,
                &file.ext,
                caller_dir,
                &exact_lookup,
                &stem_lookup,
                &dir_index_lookup,
            ) {
                if target_idx != caller_idx {
                    add_edge(&mut adj_maps, &all_nodes, caller_idx, target_idx, EDGE_IMPORT_OUT);
                    add_edge(&mut adj_maps, &all_nodes, target_idx, caller_idx, EDGE_IMPORT_IN);
                }
            }
        }
    }

    // 2. Companion test edges (`TEST_PAIR`)
    for (test_idx, file) in scanned.iter().enumerate() {
        if file.node_kind != NODE_KIND_TEST {
            continue;
        }
        let ci = file.rel_path.to_ascii_lowercase();
        let fname = ci.rsplit('/').next().unwrap_or(&ci);
        let dir = parent_dir(&ci);

        // Case A: `<dir>/tests.rs` pairs with `<dir>.rs` (e.g. `store/tests.rs` <-> `store.rs`)
        if fname == "tests.rs" && !dir.is_empty() {
            let parent_rs = format!("{}.rs", dir);
            if let Some(&prod_idx) = exact_lookup.get(&parent_rs) {
                if all_nodes[prod_idx].node_kind == NODE_KIND_PROD {
                    add_edge(&mut adj_maps, &all_nodes, prod_idx, test_idx, EDGE_TEST_PAIR);
                    add_edge(&mut adj_maps, &all_nodes, test_idx, prod_idx, EDGE_TEST_PAIR);
                    continue;
                }
            }
        }

        // Case B: Strip test naming conventions (`foo.test.ts`, `foo.spec.ts`, `foo_test.rs`, `test_foo.py`)
        if let Some(base_stem) = strip_test_affixes(fname) {
            if matches!(base_stem.as_str(), "mod" | "lib" | "main" | "index" | "app") {
                continue;
            }
            // Prefer same directory or parent of `__tests__` / `tests`
            let mut paired = false;
            let probe_dirs = [
                dir.to_string(),
                parent_dir(dir).to_string(),
            ];
            for pd in &probe_dirs {
                let prefix = if pd.is_empty() {
                    base_stem.clone()
                } else {
                    format!("{}/{}", pd, base_stem)
                };
                if let Some(cands) = stem_lookup.get(&prefix) {
                    for &prod_idx in cands {
                        if prod_idx != test_idx && all_nodes[prod_idx].node_kind == NODE_KIND_PROD {
                            add_edge(&mut adj_maps, &all_nodes, prod_idx, test_idx, EDGE_TEST_PAIR);
                            add_edge(&mut adj_maps, &all_nodes, test_idx, prod_idx, EDGE_TEST_PAIR);
                            paired = true;
                        }
                    }
                }
                if paired {
                    break;
                }
            }
            // Fallback: unique prod stem match across repo (at most 2 matches to avoid noisy collisions)
            if !paired {
                if let Some(cands) = file_stem_to_prod.get(&base_stem) {
                    if !cands.is_empty() && cands.len() <= 2 {
                        for &prod_idx in cands {
                            add_edge(&mut adj_maps, &all_nodes, prod_idx, test_idx, EDGE_TEST_PAIR);
                            add_edge(&mut adj_maps, &all_nodes, test_idx, prod_idx, EDGE_TEST_PAIR);
                        }
                    }
                }
            }
        }
    }

    // 3. Companion doc edges (`DOC_PAIR`): explicit source path mentions in `.md` files
    for (doc_idx, doc_text) in doc_contents {
        let mut linked: Vec<usize> = Vec::new();
        for token in extract_doc_path_mentions(&doc_text) {
            let norm = normalize_rel(&token).to_ascii_lowercase();
            if let Some(&prod_idx) = exact_lookup.get(&norm) {
                if prod_idx != doc_idx
                    && all_nodes[prod_idx].node_kind == NODE_KIND_PROD
                    && !linked.contains(&prod_idx)
                {
                    linked.push(prod_idx);
                    if linked.len() >= MAX_DOC_PAIR_LINKS_PER_DOC {
                        break;
                    }
                }
            }
        }
        for prod_idx in linked {
            add_edge(&mut adj_maps, &all_nodes, prod_idx, doc_idx, EDGE_DOC_PAIR);
            add_edge(&mut adj_maps, &all_nodes, doc_idx, prod_idx, EDGE_DOC_PAIR);
        }
    }

    // Finalize degrees (pre-truncation full degree) & deterministic CSR adjacency
    let mut adj: Vec<Vec<SliceEdge>> = Vec::with_capacity(n_nodes);
    for (i, map) in adj_maps.into_iter().enumerate() {
        all_nodes[i].degree = map.len().min(u16::MAX as usize) as u16;
        let edges: Vec<SliceEdge> = map
            .into_iter()
            .map(|(target, kind_mask)| SliceEdge {
                target,
                kind_mask,
                co_cnt: 0,
                cos_bp: 0,
            })
            .collect();
        adj.push(edges);
    }

    Ok(NeuralWtCache {
        version: NEURAL_CACHE_FORMAT_VERSION,
        truncated,
        built_at_unix: Utc::now().timestamp(),
        nodes: all_nodes,
        adj,
    })
}

/// Pure integer floor square root on `u128` (zero floating point, 100% deterministic across OS/CPU).
pub(crate) fn isqrt_u128(n: u128) -> u128 {
    if n < 2 {
        return n;
    }
    let mut x = 1u128 << ((128 - n.leading_zeros()).div_ceil(2));
    loop {
        let y = (x + n / x) >> 1;
        if y >= x {
            return x;
        }
        x = y;
    }
}

/// Classify commit subject for focused 90-day rework pain (`fix|hotfix|bugfix` or `revert`).
pub(crate) fn classify_pain_commit(subject: &str) -> (bool, bool) {
    let lower = subject.trim().to_ascii_lowercase();
    let has_prefix = |kw: &str| -> bool {
        if let Some(rest) = lower.strip_prefix(kw) {
            rest.is_empty() || !rest.as_bytes()[0].is_ascii_alphanumeric()
        } else {
            false
        }
    };
    let is_revert = has_prefix("revert");
    let is_fix = has_prefix("fix") || has_prefix("hotfix") || has_prefix("bugfix");
    (is_fix, is_revert)
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    let head: String = s.chars().take(max_chars.saturating_sub(1)).collect();
    format!("{}…", head.trim_end())
}

fn is_source_path_for_git_mining(rel_path: &str) -> bool {
    let norm = normalize_rel(rel_path);
    if norm.is_empty() {
        return false;
    }
    let lower = norm.to_ascii_lowercase();
    for (idx, seg) in lower.split('/').enumerate() {
        // NOTE: Never globally exclude `"data"` (layered repos keep real source under `src/data/`).
        // `<repo>/data/ambervein_store.json` is already excluded by `source_extension` / `detect_source_lang`.
        if matches!(
            seg,
            ".ambervein"
                | ".git"
                | "dist"
                | "node_modules"
                | "target"
                | "vendor"
                | "third_party"
        ) || (idx == 0 && seg == "build")
        {
            return false;
        }
    }
    let fname = lower.rsplit('/').next().unwrap_or(&lower);
    if matches!(
        fname,
        "cargo.lock" | "package-lock.json" | "pnpm-lock.yaml" | "yarn.lock"
    ) || is_noise_source_file(fname)
    {
        return false;
    }
    source_extension(fname).is_some()
}

/// Build the immutable Git-history derived cache (`NeuralHistCache`) from a single read-only
/// `git log` pass using strictly zero-float `u128` arithmetic.
/// Returns `Ok(None)` cleanly for non-Git repos or repos without a valid `HEAD`.
pub fn build_git_history_index(root: &Path) -> Result<Option<NeuralHistCache>, StoreError> {
    let Some(head_fast) = read_git_head_fast(root) else {
        return Ok(None);
    };
    let Some(head_oid) = head_fast.head_oid else {
        return Ok(None);
    };
    let (is_git, commits) = collect_neural_git_history(root, NEURAL_MAX_COMMITS);
    if !is_git {
        return Ok(None);
    }
    let now_unix = Utc::now().timestamp();
    Ok(Some(compute_git_history_from_commits(
        &head_oid,
        head_fast.is_shallow,
        &commits,
        now_unix,
    )))
}

/// Pure deterministic `u128` behavioral mining core (separated for unit testing without spawning git).
pub(crate) fn compute_git_history_from_commits(
    head_oid: &str,
    is_shallow: bool,
    commits: &[crate::git_ops::NeuralGitCommit],
    now_unix: i64,
) -> NeuralHistCache {
    let pain_cutoff = now_unix - NEURAL_PAIN_WINDOW_DAYS * 86_400;

    let mut display_by_key: BTreeMap<String, String> = BTreeMap::new();
    let mut total_commits_by_key: HashMap<String, u16> = HashMap::new();
    let mut focused_commits_by_key: HashMap<String, u32> = HashMap::new();
    let mut pair_co: HashMap<(String, String), u32> = HashMap::new();
    let mut pain_fix_90d: HashMap<String, u8> = HashMap::new();
    let mut pain_revert_90d: HashMap<String, u8> = HashMap::new();
    let mut last_fix_title: HashMap<String, String> = HashMap::new();

    for commit in commits {
        // Filter out non-source files BEFORE counting focused commit size
        let mut src_keys: BTreeSet<String> = BTreeSet::new();
        for f in &commit.files {
            if !is_source_path_for_git_mining(f) {
                continue;
            }
            let norm = normalize_rel(f);
            let pkey = neural_path_key(&norm);
            display_by_key.entry(pkey.clone()).or_insert(norm);
            src_keys.insert(pkey);
        }

        for k in &src_keys {
            let entry = total_commits_by_key.entry(k.clone()).or_insert(0);
            *entry = entry.saturating_add(1);
        }

        if src_keys.is_empty() || src_keys.len() > COCHANGE_MAX_FILES {
            continue;
        }

        let keys_vec: Vec<String> = src_keys.into_iter().collect();

        // 1. Co-change (2..=12 source files; keeps test files to capture prod-test companions)
        if keys_vec.len() >= COCHANGE_MIN_FILES {
            for k in &keys_vec {
                *focused_commits_by_key.entry(k.clone()).or_insert(0) += 1;
            }
            for i in 0..keys_vec.len() {
                for j in (i + 1)..keys_vec.len() {
                    let pair = (keys_vec[i].clone(), keys_vec[j].clone());
                    *pair_co.entry(pair).or_insert(0) += 1;
                }
            }
        }

        // 2. Focused 90-day non-test rework pain (1..=12 source files)
        if keys_vec.len() <= PAIN_MAX_COMMIT_FILES && commit.timestamp >= pain_cutoff {
            let (is_fix, is_revert) = classify_pain_commit(&commit.subject);
            if is_fix || is_revert {
                let short_title = truncate_chars(commit.subject.trim(), MAX_FIX_TITLE_CHARS);
                for k in &keys_vec {
                    if is_test_file_path(k) {
                        continue;
                    }
                    if is_fix {
                        let e = pain_fix_90d.entry(k.clone()).or_insert(0);
                        *e = e.saturating_add(1);
                    }
                    if is_revert {
                        let e = pain_revert_90d.entry(k.clone()).or_insert(0);
                        *e = e.saturating_add(1);
                    }
                    if !short_title.is_empty() {
                        last_fix_title.entry(k.clone()).or_insert_with(|| short_title.clone());
                    }
                }
            }
        }
    }

    // Build deterministic node table (sorted by path_key)
    let mut nodes: Vec<SliceNode> = Vec::with_capacity(display_by_key.len());
    let mut idx_by_key: HashMap<String, usize> = HashMap::with_capacity(display_by_key.len());
    for (pkey, orig_rel) in display_by_key {
        let idx = nodes.len();
        idx_by_key.insert(pkey.clone(), idx);
        let node_kind = classify_node_kind(&orig_rel);
        let display_path = if orig_rel == pkey {
            None
        } else {
            Some(orig_rel)
        };
        let pf = pain_fix_90d.get(&pkey).copied().unwrap_or(0);
        let pr = pain_revert_90d.get(&pkey).copied().unwrap_or(0);
        let title = if pf >= super::PAIN_MIN_FIX_90D as u8 || pr >= super::PAIN_MIN_REVERT_90D as u8
        {
            last_fix_title.remove(&pkey)
        } else {
            None
        };
        nodes.push(SliceNode {
            path_key: pkey.clone(),
            display_path,
            node_kind,
            degree: 0,
            pain_fix_90d: pf,
            pain_revert_90d: pr,
            last_fix_title: title,
            top_symbols: Vec::new(),
            line_count: 0,
            exported_symbol_count: 0,
            git_commit_count: total_commits_by_key.get(&pkey).copied().unwrap_or(0),
        });
    }

    // Build zero-float u128 co-change edges (`co >= 3 && 10_000 * co^2 >= 1_600 * a * b`)
    let mut adj: Vec<Vec<SliceEdge>> = vec![Vec::new(); nodes.len()];
    for ((ka, kb), co) in pair_co {
        if co < MIN_COCHANGE_COUNT {
            continue;
        }
        let cnt_a = focused_commits_by_key.get(&ka).copied().unwrap_or(0) as u128;
        let cnt_b = focused_commits_by_key.get(&kb).copied().unwrap_or(0) as u128;
        if cnt_a == 0 || cnt_b == 0 {
            continue;
        }
        let co_u = co as u128;
        let den = cnt_a * cnt_b;
        if COS_SQ_BP_SCALE * co_u * co_u < MIN_COS_SQ_BP * den {
            continue;
        }
        // cos_bp in 0..=10_000: floor(sqrt(10^8 * co^2 / (a * b)))
        let scaled_sq = (100_000_000u128 * co_u * co_u) / den;
        let cos_bp = isqrt_u128(scaled_sq).min(10_000) as u16;
        let co_u16 = co.min(u16::MAX as u32) as u16;

        let (Some(&ia), Some(&ib)) = (idx_by_key.get(&ka), idx_by_key.get(&kb)) else {
            continue;
        };
        let mut mask = EDGE_CO_CHANGE;
        if is_cross_boundary(&ka, &kb) {
            mask |= EDGE_CROSS_BOUNDARY;
        }
        if (nodes[ia].node_kind == NODE_KIND_PROD && nodes[ib].node_kind == NODE_KIND_TEST)
            || (nodes[ia].node_kind == NODE_KIND_TEST && nodes[ib].node_kind == NODE_KIND_PROD)
        {
            mask |= EDGE_TEST_PAIR;
        }
        adj[ia].push(SliceEdge {
            target: ib as u32,
            kind_mask: mask,
            co_cnt: co_u16,
            cos_bp,
        });
        adj[ib].push(SliceEdge {
            target: ia as u32,
            kind_mask: mask,
            co_cnt: co_u16,
            cos_bp,
        });
    }

    // Deterministic sort & pre-truncation full degree recording
    for (i, edges) in adj.iter_mut().enumerate() {
        edges.sort_by(|a, b| {
            b.co_cnt
                .cmp(&a.co_cnt)
                .then_with(|| b.cos_bp.cmp(&a.cos_bp))
                .then_with(|| a.target.cmp(&b.target))
        });
        nodes[i].degree = edges.len().min(u16::MAX as usize) as u16;
    }

    NeuralHistCache {
        version: NEURAL_CACHE_FORMAT_VERSION,
        head_oid: head_oid.to_ascii_lowercase(),
        is_shallow,
        commits_scanned: commits.len().min(u32::MAX as usize) as u32,
        built_at_unix: now_unix,
        nodes,
        adj,
    }
}

// ── Shared symbol & import extractors (reused by `guardrails_discover`) ──────────────

#[cfg(test)]
pub(crate) fn extract_entry_symbols_for_ext(content: &str, ext: &str) -> (usize, Vec<String>) {
    let fake_path = format!("file.{}", ext);
    let cleaned_owned;
    let lexed: &str = if let Some(lang) = detect_source_lang(&fake_path) {
        cleaned_owned = strip_comments_only(lang, content, lang == SourceLang::Rust);
        &cleaned_owned
    } else {
        content
    };
    extract_entry_symbols_from_lexed(&fake_path, content, lexed, ext)
}

/// Extract all exported/public entry symbols for an anchor file, including Rust `pub use`
/// re-exports and JS/TS `export { ... }` named export blocks. Every returned symbol is verified
/// against `symbol_exists_in_source` to prevent phantom suggestions.
pub(crate) fn extract_all_exported_symbols_for_ext(
    rel_path: &str,
    raw_content: &str,
    ext: &str,
) -> Vec<String> {
    let cleaned_owned;
    let lexed: &str = if let Some(lang) = detect_source_lang(rel_path) {
        cleaned_owned = strip_comments_only(lang, raw_content, lang == SourceLang::Rust);
        &cleaned_owned
    } else {
        raw_content
    };
    let lines: Vec<String> = lexed.lines().map(|l| l.to_string()).collect();
    let candidates = extract_exported_symbols_from_lines(&lines, ext);
    candidates
        .into_iter()
        .filter(|sym| symbol_exists_in_source(rel_path, raw_content, sym))
        .collect()
}

/// Extract exported/public symbol names from raw or lexed source lines (used both for full files
/// and for Git Diff `+` line prioritization). Includes Rust `pub use` re-exports and JS/TS
/// `export { ... }` named export lists.
pub(crate) fn extract_exported_symbols_from_lines(lines: &[String], ext: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut push_sym = |sym: String| {
        if is_meaningful_symbol(&sym) && seen.insert(sym.clone()) {
            out.push(sym);
        }
    };

    let joined_for_reexports = lines.join("\n");
    if ext == "rs" {
        for sym in extract_rust_pub_use_symbols(&joined_for_reexports) {
            push_sym(sym);
        }
    } else if matches!(ext, "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs") {
        for sym in extract_js_ts_named_exports(&joined_for_reexports) {
            push_sym(sym);
        }
    }

    for raw_line in lines {
        let trimmed = raw_line.trim_start();
        if trimmed.is_empty() {
            continue;
        }
        let extracted = match ext {
            "rs" => extract_rust_pub_symbol_extended(trimmed),
            "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" => extract_js_ts_export_symbol(trimmed),
            "py" => {
                if raw_line.starts_with(' ') || raw_line.starts_with('\t') {
                    None
                } else {
                    extract_python_symbol(trimmed)
                }
            }
            "go" => {
                if raw_line.starts_with(' ') || raw_line.starts_with('\t') {
                    None
                } else {
                    extract_go_exported_symbol(trimmed)
                }
            }
            "java" | "kt" | "cs" | "swift" | "php" => extract_oop_public_symbol(trimmed),
            _ => None,
        };
        if let Some(sym) = extracted {
            push_sym(sym);
        }
    }

    out
}

fn extract_entry_symbols_from_lexed(
    rel_path: &str,
    raw_content: &str,
    lexed: &str,
    ext: &str,
) -> (usize, Vec<String>) {
    let mut all_symbols: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    for raw_line in lexed.lines() {
        let trimmed = raw_line.trim_start();
        if trimmed.is_empty() {
            continue;
        }
        let extracted = match ext {
            "rs" => extract_rust_pub_symbol(trimmed),
            "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" => extract_js_ts_export_symbol(trimmed),
            "py" => {
                if raw_line.starts_with(' ') || raw_line.starts_with('\t') {
                    None
                } else {
                    extract_python_symbol(trimmed)
                }
            }
            "go" => {
                if raw_line.starts_with(' ') || raw_line.starts_with('\t') {
                    None
                } else {
                    extract_go_exported_symbol(trimmed)
                }
            }
            "java" | "kt" | "cs" | "swift" | "php" => extract_oop_public_symbol(trimmed),
            _ => None,
        };
        if let Some(sym) = extracted {
            if is_meaningful_symbol(&sym) && seen.insert(sym.clone()) {
                all_symbols.push(sym);
            }
        }
    }

    let total = all_symbols.len();
    let mut suggested: Vec<String> = Vec::with_capacity(MAX_SUGGESTED_SYMBOLS);
    for sym in all_symbols {
        if suggested.len() >= MAX_SUGGESTED_SYMBOLS {
            break;
        }
        if symbol_exists_in_source(rel_path, raw_content, &sym) {
            suggested.push(sym);
        }
    }
    (total, suggested)
}

fn extract_rust_pub_symbol(line: &str) -> Option<String> {
    let rest = line.strip_prefix("pub ")?;
    if rest.starts_with('(') || rest.starts_with("use ") || rest.starts_with("mod ") {
        return None;
    }
    for prefix in [
        "async fn ",
        "unsafe fn ",
        "const fn ",
        "fn ",
        "struct ",
        "enum ",
        "trait ",
    ] {
        if let Some(after) = rest.strip_prefix(prefix) {
            return take_identifier(after);
        }
    }
    None
}

fn extract_rust_pub_symbol_extended(line: &str) -> Option<String> {
    if let Some(sym) = extract_rust_pub_symbol(line) {
        return Some(sym);
    }
    let rest = line.strip_prefix("pub ")?;
    if rest.starts_with('(') || rest.starts_with("use ") || rest.starts_with("mod ") {
        return None;
    }
    for prefix in ["type ", "const ", "static "] {
        if let Some(after) = rest.strip_prefix(prefix) {
            return take_identifier(after);
        }
    }
    None
}

fn extract_rust_pub_use_symbols(src: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = src.as_bytes();
    let mut idx = 0usize;
    while let Some(pos) = src[idx..].find("pub use ") {
        let start = idx + pos + "pub use ".len();
        let line_ok = start == "pub use ".len()
            || matches!(bytes[idx + pos - 1], b'\n' | b'\r' | b' ' | b'\t' | b';');
        if !line_ok {
            idx = start;
            continue;
        }
        let Some(semi) = src[start..].find(';') else {
            break;
        };
        let stmt = &src[start..start + semi];
        parse_rust_use_items(stmt, &mut out);
        idx = start + semi + 1;
    }
    out
}

fn parse_rust_use_items(stmt: &str, out: &mut Vec<String>) {
    if let (Some(open), Some(close)) = (stmt.find('{'), stmt.rfind('}')) {
        if close > open {
            for part in stmt[open + 1..close].split(',') {
                let p = part.trim();
                if p.is_empty() || p == "self" || p == "*" || p.contains('{') {
                    continue;
                }
                let candidate = if let Some((_, alias)) = p.rsplit_once(" as ") {
                    alias.trim()
                } else {
                    p.rsplit("::").next().unwrap_or(p).trim()
                };
                if let Some(sym) = take_identifier(candidate) {
                    out.push(sym);
                }
            }
            return;
        }
    }
    let trimmed = stmt.trim();
    if trimmed.ends_with('*') {
        return;
    }
    let candidate = if let Some((_, alias)) = trimmed.rsplit_once(" as ") {
        alias.trim()
    } else {
        trimmed.rsplit("::").next().unwrap_or(trimmed).trim()
    };
    if let Some(sym) = take_identifier(candidate) {
        out.push(sym);
    }
}

fn extract_js_ts_named_exports(src: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut idx = 0usize;
    while let Some(pos) = src[idx..].find("export ") {
        let after = &src[idx + pos + "export ".len()..];
        let after = after.strip_prefix("type ").unwrap_or(after).trim_start();
        if let Some(rest) = after.strip_prefix('{') {
            if let Some(close) = rest.find('}') {
                for part in rest[..close].split(',') {
                    let p = part.trim();
                    let p = p.strip_prefix("type ").unwrap_or(p).trim();
                    if p.is_empty() {
                        continue;
                    }
                    let candidate = if let Some((_, alias)) = p.rsplit_once(" as ") {
                        alias.trim()
                    } else {
                        p
                    };
                    if candidate != "default" {
                        if let Some(sym) = take_identifier(candidate) {
                            out.push(sym);
                        }
                    }
                }
                let rest_start = src.len() - rest.len();
                idx = rest_start + close + 1;
                continue;
            }
        }
        idx = idx + pos + "export ".len();
    }
    out
}

fn extract_js_ts_export_symbol(line: &str) -> Option<String> {
    let rest = line.strip_prefix("export ")?;
    let rest = rest.strip_prefix("default ").unwrap_or(rest);
    if rest.starts_with("type ") && rest.contains(" from ") {
        return None;
    }
    for prefix in [
        "async function ",
        "function ",
        "class ",
        "abstract class ",
        "const ",
        "enum ",
        "interface ",
        "type ",
    ] {
        if let Some(after) = rest.strip_prefix(prefix) {
            return take_identifier(after);
        }
    }
    None
}

fn extract_python_symbol(line: &str) -> Option<String> {
    for prefix in ["async def ", "def ", "class "] {
        if let Some(after) = line.strip_prefix(prefix) {
            let sym = take_identifier(after)?;
            if !sym.starts_with('_') && !sym.starts_with("test_") {
                return Some(sym);
            }
        }
    }
    None
}

fn extract_go_exported_symbol(line: &str) -> Option<String> {
    if let Some(after) = line.strip_prefix("func ") {
        if after.starts_with('(') {
            return None;
        }
        let sym = take_identifier(after)?;
        if sym.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
            return Some(sym);
        }
    } else if let Some(after) = line.strip_prefix("type ") {
        let sym = take_identifier(after)?;
        if sym.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
            return Some(sym);
        }
    }
    None
}

fn extract_oop_public_symbol(line: &str) -> Option<String> {
    let rest = line.strip_prefix("public ")?;
    let rest = rest
        .strip_prefix("static ")
        .or_else(|| rest.strip_prefix("final "))
        .or_else(|| rest.strip_prefix("abstract "))
        .or_else(|| rest.strip_prefix("sealed "))
        .unwrap_or(rest);
    for prefix in ["class ", "interface ", "struct ", "enum ", "record ", "func "] {
        if let Some(after) = rest.strip_prefix(prefix) {
            return take_identifier(after);
        }
    }
    None
}

fn take_identifier(s: &str) -> Option<String> {
    let trimmed = s.trim_start();
    let mut out = String::new();
    for (i, ch) in trimmed.chars().enumerate() {
        let valid = if i == 0 {
            ch.is_ascii_alphabetic() || ch == '_' || ch == '$'
        } else {
            ch.is_ascii_alphanumeric() || ch == '_' || ch == '$'
        };
        if valid {
            out.push(ch);
        } else {
            break;
        }
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

fn is_meaningful_symbol(sym: &str) -> bool {
    if sym.len() < 3 || sym.len() > 64 {
        return false;
    }
    let lower = sym.to_ascii_lowercase();
    !matches!(
        lower.as_str(),
        "main"
            | "new"
            | "default"
            | "fmt"
            | "from"
            | "into"
            | "clone"
            | "drop"
            | "get"
            | "set"
            | "run"
            | "init"
            | "props"
    )
}

fn extract_imports_and_mods_from_lexed(lexed: &str, ext: &str) -> (Vec<String>, Vec<String>) {
    let mut imports: Vec<String> = Vec::new();
    let mut rust_mods: Vec<String> = Vec::new();

    for raw_line in lexed.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        match ext {
            "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" => {
                if line.starts_with("import ") || line.starts_with("export ") || line.contains(" from ") {
                    if let Some(idx) = line.find(" from ") {
                        if let Some(spec) = extract_quoted_string(&line[idx + 6..]) {
                            imports.push(spec);
                        }
                    } else if let Some(rest) = line.strip_prefix("import ") {
                        if let Some(spec) = extract_quoted_string(rest) {
                            imports.push(spec);
                        }
                    }
                }
                if let Some(idx) = line.find("require(") {
                    if let Some(spec) = extract_quoted_string(&line[idx + 8..]) {
                        imports.push(spec);
                    }
                }
                if let Some(idx) = line.find("import(") {
                    if let Some(spec) = extract_quoted_string(&line[idx + 7..]) {
                        imports.push(spec);
                    }
                }
            }
            "rs" => {
                if let Some(after_mod) = line
                    .strip_prefix("mod ")
                    .or_else(|| line.strip_prefix("pub mod "))
                    .or_else(|| line.strip_prefix("pub(crate) mod "))
                    .or_else(|| line.strip_prefix("pub(super) mod "))
                {
                    if let Some(semi) = after_mod.strip_suffix(';') {
                        if let Some(ident) = take_identifier(semi) {
                            rust_mods.push(ident);
                        }
                    }
                }
                if let Some(after_use) = line
                    .strip_prefix("use ")
                    .or_else(|| line.strip_prefix("pub use "))
                    .or_else(|| line.strip_prefix("pub(crate) use "))
                {
                    let clean = after_use.trim_end_matches(';').trim();
                    if let Some(rest) = clean.strip_prefix("crate::") {
                        if let Some(mod_seg) = take_identifier(rest) {
                            imports.push(format!("crate::{}", mod_seg));
                        }
                    } else if let Some(rest) = clean.strip_prefix("super::") {
                        if let Some(mod_seg) = take_identifier(rest) {
                            imports.push(format!("super::{}", mod_seg));
                        }
                    }
                }
            }
            "py" => {
                if let Some(rest) = line.strip_prefix("from ") {
                    if let Some((module, _)) = rest.split_once(" import ") {
                        let m = module.trim();
                        if !m.is_empty() {
                            imports.push(m.to_string());
                        }
                    }
                } else if let Some(rest) = line.strip_prefix("import ") {
                    for part in rest.split(',') {
                        let m = part.split_whitespace().next().unwrap_or("").trim();
                        if !m.is_empty() {
                            imports.push(m.to_string());
                        }
                    }
                }
            }
            "c" | "cpp" | "hpp" => {
                if let Some(rest) = line.strip_prefix("#include") {
                    let trimmed = rest.trim();
                    if let Some(inner) = trimmed.strip_prefix('"') {
                        if let Some((spec, _)) = inner.split_once('"') {
                            if !spec.is_empty() {
                                imports.push(spec.to_string());
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    (imports, rust_mods)
}

fn extract_quoted_string(s: &str) -> Option<String> {
    let trimmed = s.trim_start();
    let quote = trimmed.chars().next()?;
    if quote != '\'' && quote != '"' {
        return None;
    }
    let rest = &trimmed[1..];
    let (inner, _) = rest.split_once(quote)?;
    if inner.is_empty() {
        None
    } else {
        Some(inner.to_string())
    }
}

fn resolve_import_target(
    spec: &str,
    caller_ext: &str,
    caller_dir: &str,
    exact_lookup: &HashMap<String, usize>,
    stem_lookup: &HashMap<String, Vec<usize>>,
    dir_index_lookup: &HashMap<String, usize>,
) -> Option<usize> {
    if caller_ext == "rs" {
        if let Some(mod_seg) = spec.strip_prefix("crate::") {
            let src_root = rust_src_root(caller_dir);
            for cand in [
                join_rel(src_root, &format!("{}.rs", mod_seg)),
                join_rel(src_root, &format!("{}/mod.rs", mod_seg)),
            ] {
                if let Some(&idx) = exact_lookup.get(&cand.to_ascii_lowercase()) {
                    return Some(idx);
                }
            }
            return None;
        }
        if let Some(mod_seg) = spec.strip_prefix("super::") {
            let parent = parent_dir(caller_dir);
            for cand in [
                join_rel(caller_dir, &format!("{}.rs", mod_seg)),
                join_rel(parent, &format!("{}.rs", mod_seg)),
                join_rel(parent, &format!("{}/mod.rs", mod_seg)),
            ] {
                if let Some(&idx) = exact_lookup.get(&cand.to_ascii_lowercase()) {
                    return Some(idx);
                }
            }
            return None;
        }
        return None;
    }

    if caller_ext == "py" {
        if spec.starts_with('.') {
            let dots = spec.bytes().take_while(|&b| b == b'.').count();
            let rest = &spec[dots..];
            let mut base = caller_dir.to_string();
            for _ in 1..dots {
                base = parent_dir(&base).to_string();
            }
            let rel = if rest.is_empty() {
                base
            } else {
                join_rel(&base, &rest.replace('.', "/"))
            };
            let key = rel.to_ascii_lowercase();
            if let Some(indices) = stem_lookup.get(&key) {
                return indices.first().copied();
            }
            if let Some(&idx) = dir_index_lookup.get(&key) {
                return Some(idx);
            }
            return None;
        }
        let slash_spec = spec.replace('.', "/").to_ascii_lowercase();
        if let Some(indices) = stem_lookup.get(&slash_spec) {
            return indices.first().copied();
        }
        if let Some(&idx) = dir_index_lookup.get(&slash_spec) {
            return Some(idx);
        }
        return None;
    }

    if spec.starts_with("./")
        || spec.starts_with("../")
        || matches!(caller_ext, "c" | "cpp" | "hpp")
    {
        let joined = resolve_relative_posix(caller_dir, spec)?;
        let key = joined.to_ascii_lowercase();
        if let Some(&idx) = exact_lookup.get(&key) {
            return Some(idx);
        }
        let no_ext = strip_extension(&key);
        if let Some(indices) = stem_lookup.get(no_ext) {
            return indices.first().copied();
        }
        if let Some(&idx) = dir_index_lookup.get(&key) {
            return Some(idx);
        }
        if key.ends_with(".js") || key.ends_with(".jsx") || key.ends_with(".mjs") {
            let stem = strip_extension(&key);
            if let Some(indices) = stem_lookup.get(stem) {
                return indices.first().copied();
            }
        }
    }

    None
}

fn rust_mod_candidates(caller_dir: &str, caller_stem: &str, mod_name: &str) -> Vec<String> {
    let mut out = Vec::with_capacity(3);
    out.push(join_rel(caller_dir, &format!("{}.rs", mod_name)));
    out.push(join_rel(caller_dir, &format!("{}/mod.rs", mod_name)));
    if caller_stem != "mod" && caller_stem != "lib" && caller_stem != "main" {
        out.push(join_rel(
            caller_dir,
            &format!("{}/{}.rs", caller_stem, mod_name),
        ));
    }
    out
}

fn rust_src_root(caller_dir: &str) -> &str {
    if caller_dir == "src" || caller_dir.ends_with("/src") {
        return caller_dir;
    }
    if let Some(idx) = caller_dir.rfind("/src/") {
        return &caller_dir[..idx + 4];
    }
    if caller_dir.starts_with("src/") {
        return "src";
    }
    caller_dir
}

fn resolve_relative_posix(base_dir: &str, rel_spec: &str) -> Option<String> {
    let mut parts: Vec<&str> = if base_dir.is_empty() {
        Vec::new()
    } else {
        base_dir.split('/').filter(|s| !s.is_empty()).collect()
    };
    let normalized = rel_spec.replace('\\', "/");
    for seg in normalized.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            other => parts.push(other),
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

fn join_rel(dir: &str, tail: &str) -> String {
    if dir.is_empty() {
        tail.trim_start_matches('/').to_string()
    } else {
        format!("{}/{}", dir.trim_end_matches('/'), tail.trim_start_matches('/'))
    }
}

pub(crate) fn parent_dir(rel_path: &str) -> &str {
    match rel_path.rsplit_once('/') {
        Some((dir, _)) => dir,
        None => "",
    }
}

fn file_stem(rel_path: &str) -> &str {
    let fname = rel_path.rsplit('/').next().unwrap_or(rel_path);
    strip_extension(fname)
}

fn strip_extension(path: &str) -> &str {
    let slash_pos = path.rfind('/');
    let dot_pos = path.rfind('.');
    match (slash_pos, dot_pos) {
        (Some(s), Some(d)) if d > s + 1 => &path[..d],
        (None, Some(d)) if d > 0 => &path[..d],
        _ => path,
    }
}

fn strip_test_affixes(file_name_lower: &str) -> Option<String> {
    let stem = strip_extension(file_name_lower);
    if let Some(s) = stem.strip_suffix(".test").or_else(|| stem.strip_suffix(".spec")) {
        if !s.is_empty() {
            return Some(s.to_string());
        }
    }
    if let Some(s) = stem
        .strip_suffix("_tests")
        .or_else(|| stem.strip_suffix("_test"))
    {
        if !s.is_empty() {
            return Some(s.to_string());
        }
    }
    if let Some(s) = stem.strip_prefix("test_") {
        if !s.is_empty() {
            return Some(s.to_string());
        }
    }
    if !stem.is_empty() {
        return Some(stem.to_string());
    }
    None
}

/// Lightweight extraction of explicit source file path references inside Markdown documents
/// (matches backticked spans or whitespace/CJK-punctuation delimited tokens containing `/` and a known source ext).
fn extract_doc_path_mentions(doc: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for raw in doc.split(|c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '`' | '('
                    | ')'
                    | '['
                    | ']'
                    | '<'
                    | '>'
                    | '"'
                    | '\''
                    | ','
                    | ';'
                    | '，'
                    | '。'
                    | '、'
                    | '：'
                    | '；'
                    | '（'
                    | '）'
                    | '【'
                    | '】'
                    | '《'
                    | '》'
                    | '“'
                    | '”'
                    | '‘'
                    | '’'
            )
    }) {
        if !raw.contains('/') || raw.contains("://") {
            continue;
        }
        // Strip optional `#symbol` or `:L10-L20` suffix
        let trimmed = raw
            .split('#')
            .next()
            .unwrap_or(raw)
            .split(':')
            .next()
            .unwrap_or(raw)
            .trim_start_matches("./");
        if trimmed.is_empty() {
            continue;
        }
        let fname = trimmed.rsplit('/').next().unwrap_or(trimmed);
        if source_extension(fname).is_some() && seen.insert(trimmed.to_string()) {
            out.push(trimmed.to_string());
        }
    }
    out
}
