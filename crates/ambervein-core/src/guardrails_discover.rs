use crate::aliases::is_chinese_locale;
use crate::git_ops::collect_git_file_churn;
use crate::guardrails::symbol_exists_in_text;
use crate::models::Project;
use crate::scanner::{normalize_rel, resolve_node_path, should_ignore, validate_rel_path};
use crate::store::StoreError;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;

/// Hard upper bounds to keep cold-start static discovery responsive on large repositories.
pub const DEFAULT_DISCOVER_LIMIT: usize = 10;
pub const MAX_DISCOVER_LIMIT: usize = 12;
const MAX_DISCOVER_DEPTH: usize = 8;
const MAX_DISCOVER_ENTRIES: usize = 6_000;
const MAX_DISCOVER_SOURCE_FILES: usize = 1_500;
const MAX_DISCOVER_FILE_BYTES: u64 = 128 * 1024;
const BINARY_PROBE_BYTES: usize = 4096;
const MAX_GIT_CHURN_COMMITS: usize = 200;
const MAX_SUGGESTED_SYMBOLS: usize = 3;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GuardrailCandidateAnchor {
    pub path: String,
    pub score: u32,
    pub reference_count: usize,
    pub git_commit_count: usize,
    pub exported_symbol_count: usize,
    pub line_count: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub suggested_symbols: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_scope: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub signals: Vec<String>,
    pub already_guarded: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub existing_guardrail_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuardrailDiscoverReport {
    pub project_id: String,
    pub project_name: String,
    pub is_git_repo: bool,
    pub scanned_file_count: usize,
    pub truncated: bool,
    pub existing_guardrail_count: usize,
    #[serde(default)]
    pub candidates: Vec<GuardrailCandidateAnchor>,
    pub ai_bootstrap_prompt: String,
    pub discovered_at: String,
}

#[derive(Debug)]
struct ScannedSourceFile {
    rel_path: String,
    ext: String,
    line_count: usize,
    exported_symbol_count: usize,
    suggested_symbols: Vec<String>,
    raw_imports: Vec<String>,
    rust_mod_decls: Vec<String>,
}

/// Bounded read-only static pre-screener (V1.0-Lite) that ranks Top 8–12 candidate core anchor
/// files using three zero-AST signals: cross-file import/reference fan-in, recent Git commit
/// churn, and exported entry symbols. Never writes to disk, never mutates the store, and never
/// fabricates fake guardrail prose drafts.
pub fn discover_guardrail_candidates(
    project: &Project,
    limit: Option<usize>,
    include_guarded: bool,
    locale: Option<&str>,
) -> Result<GuardrailDiscoverReport, StoreError> {
    let root = Path::new(&project.root_path);
    if !root.is_dir() {
        return Err(StoreError::RuleViolation(format!(
            "Project root directory does not exist: {}",
            project.root_path
        )));
    }

    let effective_limit = limit
        .unwrap_or(DEFAULT_DISCOVER_LIMIT)
        .clamp(1, MAX_DISCOVER_LIMIT);
    let effective_locale = locale.or(project.alias_language.as_deref());

    let mut source_paths: Vec<(String, String)> = Vec::new();
    let mut visited_entries: usize = 0;
    let mut truncated = false;
    collect_bounded_source_files(
        root,
        root,
        &project.ignore_patterns,
        0,
        &mut visited_entries,
        &mut source_paths,
        &mut truncated,
    );

    // Collect bounded Git churn once via controlled `git_ops` helper (graceful fallback on non-Git repos).
    let (is_git_repo, git_churn_raw) = collect_git_file_churn(root, MAX_GIT_CHURN_COMMITS);
    let mut git_churn_ci: HashMap<String, usize> = HashMap::with_capacity(git_churn_raw.len());
    for (p, count) in git_churn_raw {
        let key = path_lookup_key(&p);
        *git_churn_ci.entry(key).or_insert(0) += count;
    }

    // Read & statically inspect each bounded source file through `validate_rel_path` + `resolve_node_path`.
    let mut files: Vec<ScannedSourceFile> = Vec::with_capacity(source_paths.len());
    for (rel_path, ext) in &source_paths {
        let Ok(norm) = validate_rel_path(rel_path) else {
            continue;
        };
        let Ok(canonical) = resolve_node_path(project, &norm) else {
            continue;
        };
        let Ok(content) = read_bounded_text(&canonical) else {
            continue;
        };
        let line_count = content.lines().count();
        let (exported_symbol_count, suggested_symbols) = extract_entry_symbols(&content, ext);
        let (raw_imports, rust_mod_decls) = extract_imports_and_mods(&content, ext);
        files.push(ScannedSourceFile {
            rel_path: norm,
            ext: ext.clone(),
            line_count,
            exported_symbol_count,
            suggested_symbols,
            raw_imports,
            rust_mod_decls,
        });
    }

    let scanned_file_count = files.len();

    // Build lookup indexes for resolving relative imports / module paths to repository files.
    let mut exact_lookup: HashMap<String, usize> = HashMap::with_capacity(files.len());
    let mut stem_lookup: HashMap<String, Vec<usize>> = HashMap::new();
    let mut dir_index_lookup: HashMap<String, usize> = HashMap::new();

    for (idx, file) in files.iter().enumerate() {
        let key = path_lookup_key(&file.rel_path);
        exact_lookup.insert(key.clone(), idx);

        let no_ext = strip_extension(&key);
        stem_lookup.entry(no_ext.to_string()).or_default().push(idx);

        if let Some((dir, fname)) = key.rsplit_once('/') {
            let fstem = strip_extension(fname);
            if matches!(fstem, "index" | "mod" | "__init__" | "lib") {
                dir_index_lookup.entry(dir.to_string()).or_insert(idx);
            }
        }
    }

    // Compute deduplicated caller fan-in per file.
    let mut callers_by_target: Vec<HashSet<usize>> = vec![HashSet::new(); files.len()];
    for (caller_idx, file) in files.iter().enumerate() {
        let caller_dir = parent_dir(&file.rel_path);
        let caller_stem = file_stem(&file.rel_path);

        // Rust `mod foo;` declarations resolve sibling `foo.rs`, `foo/mod.rs`, or `<caller_stem>/foo.rs`
        for mod_name in &file.rust_mod_decls {
            let candidates = rust_mod_candidates(caller_dir, caller_stem, mod_name);
            for cand in candidates {
                if let Some(&target_idx) = exact_lookup.get(&path_lookup_key(&cand)) {
                    if target_idx != caller_idx {
                        callers_by_target[target_idx].insert(caller_idx);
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
                    callers_by_target[target_idx].insert(caller_idx);
                }
            }
        }
    }

    // Map existing guardrail anchors for annotation/filtering.
    let mut existing_by_path: HashMap<String, Vec<String>> = HashMap::new();
    for g in &project.arch_guardrails {
        if g.retire_proposal.is_some() {
            continue;
        }
        let key = path_lookup_key(&g.path);
        existing_by_path.entry(key).or_default().push(g.id.clone());
    }

    // Score & filter candidate anchors.
    let mut candidates: Vec<GuardrailCandidateAnchor> = Vec::new();
    for (idx, file) in files.iter().enumerate() {
        if is_test_or_noise_file(&file.rel_path) {
            continue;
        }
        let key = path_lookup_key(&file.rel_path);
        let existing_ids = existing_by_path.get(&key).cloned().unwrap_or_default();
        let already_guarded = !existing_ids.is_empty();
        if already_guarded && !include_guarded {
            continue;
        }

        let reference_count = callers_by_target[idx].len();
        let git_commit_count = git_churn_ci.get(&key).copied().unwrap_or(0);
        let exported_symbol_count = file.exported_symbol_count;

        // Require at least one meaningful structural signal (avoid tiny empty barrels/configs)
        if file.line_count < 15 && reference_count == 0 && git_commit_count == 0 {
            continue;
        }
        if reference_count == 0 && git_commit_count == 0 && exported_symbol_count == 0 {
            continue;
        }

        let score = compute_anchor_score(
            &file.rel_path,
            reference_count,
            git_commit_count,
            exported_symbol_count,
            file.line_count,
        );
        if score == 0 {
            continue;
        }

        let mut signals = Vec::new();
        if reference_count >= 2 {
            signals.push("high_fan_in".to_string());
        } else if reference_count == 1 {
            signals.push("referenced".to_string());
        }
        if git_commit_count >= 3 {
            signals.push("git_hotspot".to_string());
        } else if git_commit_count >= 1 {
            signals.push("git_active".to_string());
        }
        if !file.suggested_symbols.is_empty() {
            signals.push("entry_symbols".to_string());
        }
        if has_core_architecture_keyword(&file.rel_path) {
            signals.push("core_role".to_string());
        }

        candidates.push(GuardrailCandidateAnchor {
            path: file.rel_path.clone(),
            score,
            reference_count,
            git_commit_count,
            exported_symbol_count,
            line_count: file.line_count,
            suggested_symbols: file.suggested_symbols.clone(),
            suggested_scope: infer_suggested_scope(&file.rel_path),
            signals,
            already_guarded,
            existing_guardrail_ids: existing_ids,
        });
    }

    // Deterministic descending score ordering with stable tie-breakers.
    candidates.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| b.reference_count.cmp(&a.reference_count))
            .then_with(|| b.git_commit_count.cmp(&a.git_commit_count))
            .then_with(|| b.exported_symbol_count.cmp(&a.exported_symbol_count))
            .then_with(|| a.path.cmp(&b.path))
    });
    candidates.truncate(effective_limit);

    let ai_bootstrap_prompt =
        build_ai_bootstrap_prompt(project, &candidates, effective_locale);

    Ok(GuardrailDiscoverReport {
        project_id: project.id.clone(),
        project_name: project.name.clone(),
        is_git_repo,
        scanned_file_count,
        truncated,
        existing_guardrail_count: project.arch_guardrails.len(),
        candidates,
        ai_bootstrap_prompt,
        discovered_at: Utc::now().to_rfc3339(),
    })
}

fn collect_bounded_source_files(
    root: &Path,
    current: &Path,
    ignore_patterns: &[String],
    depth: usize,
    visited_entries: &mut usize,
    out: &mut Vec<(String, String)>,
    truncated: &mut bool,
) {
    if depth > MAX_DISCOVER_DEPTH
        || *visited_entries >= MAX_DISCOVER_ENTRIES
        || out.len() >= MAX_DISCOVER_SOURCE_FILES
    {
        *truncated = true;
        return;
    }

    let Ok(read_dir) = fs::read_dir(current) else {
        return;
    };
    let mut entries: Vec<(String, std::path::PathBuf, bool)> = Vec::new();
    for entry in read_dir.flatten() {
        *visited_entries += 1;
        if *visited_entries > MAX_DISCOVER_ENTRIES {
            *truncated = true;
            break;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if should_skip_dir_or_name(&name, ignore_patterns) {
            continue;
        }
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        // Never follow symlinks (prevents cycles and out-of-root escapes).
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() || ft.is_file() {
            entries.push((name, entry.path(), ft.is_dir()));
        }
    }

    // Deterministic traversal order (files and directories sorted by name).
    entries.sort_by(|a, b| a.0.cmp(&b.0));

    for (name, path, is_dir) in entries {
        if out.len() >= MAX_DISCOVER_SOURCE_FILES {
            *truncated = true;
            break;
        }
        if is_dir {
            if is_ignored_extra_dir(&name) {
                continue;
            }
            if depth < MAX_DISCOVER_DEPTH {
                collect_bounded_source_files(
                    root,
                    &path,
                    ignore_patterns,
                    depth + 1,
                    visited_entries,
                    out,
                    truncated,
                );
            } else {
                *truncated = true;
            }
        } else if let Some(ext) = source_extension(&name) {
            if let Ok(rel) = path.strip_prefix(root) {
                let rel_str = normalize_rel(&rel.to_string_lossy());
                if !rel_str.is_empty() {
                    out.push((rel_str, ext.to_string()));
                }
            }
        }
    }
}

fn should_skip_dir_or_name(name: &str, ignore_patterns: &[String]) -> bool {
    if name.eq_ignore_ascii_case(".git")
        || name.eq_ignore_ascii_case(".ambervein")
        || should_ignore(name, ignore_patterns)
    {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".min.js")
        || lower.ends_with(".min.mjs")
        || lower.ends_with(".bundle.js")
        || lower.ends_with(".d.ts")
        || lower.ends_with(".generated.ts")
        || lower.ends_with(".generated.rs")
}

fn is_ignored_extra_dir(name: &str) -> bool {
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
            | "fixtures"
            | "__snapshots__"
            | "__mocks__"
            | "node_modules_cache"
            | ".idea"
            | ".vscode"
            | "test"
            | "tests"
            | "__tests__"
            | "spec"
            | "specs"
            | "e2e"
            | "benches"
            | "benchmarks"
            | "examples"
    )
}

fn source_extension(file_name: &str) -> Option<&'static str> {
    let (_, raw_ext) = file_name.rsplit_once('.')?;
    match raw_ext.to_ascii_lowercase().as_str() {
        "rs" => Some("rs"),
        "ts" => Some("ts"),
        "tsx" => Some("tsx"),
        "js" => Some("js"),
        "jsx" => Some("jsx"),
        "mjs" => Some("mjs"),
        "cjs" => Some("cjs"),
        "py" => Some("py"),
        "go" => Some("go"),
        "java" => Some("java"),
        "kt" => Some("kt"),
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

fn is_test_or_noise_file(rel_path: &str) -> bool {
    let lower = rel_path.to_ascii_lowercase();
    for seg in lower.split('/') {
        if matches!(
            seg,
            "test" | "tests" | "__tests__" | "spec" | "specs" | "e2e" | "benches" | "benchmarks" | "examples"
        ) {
            return true;
        }
    }
    let fname = lower.rsplit('/').next().unwrap_or(&lower);
    fname.contains(".test.")
        || fname.contains(".spec.")
        || fname.ends_with("_test.rs")
        || fname.ends_with("_test.go")
        || fname.ends_with("_test.py")
        || fname.starts_with("test_")
        || fname == "tests.rs"
        || fname == "conftest.py"
        || fname == "vite.config.ts"
        || fname == "vite.config.js"
        || fname == "vitest.config.ts"
        || fname == "jest.config.ts"
        || fname == "jest.config.js"
        || fname == "eslint.config.js"
        || fname == "postcss.config.js"
        || fname == "tailwind.config.js"
        || fname == "tailwind.config.ts"
        || fname == "build.rs"
}

fn read_bounded_text(path: &Path) -> Result<String, std::io::Error> {
    let file = File::open(path)?;
    let mut bytes = Vec::new();
    file.take(MAX_DISCOVER_FILE_BYTES).read_to_end(&mut bytes)?;
    let probe = bytes.len().min(BINARY_PROBE_BYTES);
    if bytes[..probe].contains(&0) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "binary file",
        ));
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn extract_entry_symbols(content: &str, ext: &str) -> (usize, Vec<String>) {
    let mut all_symbols: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    for raw_line in content.lines() {
        let trimmed = raw_line.trim_start();
        // Stop scanning Rust inline unit test blocks (`#[cfg(test)] mod tests`)
        if ext == "rs" && trimmed.starts_with("#[cfg(test)]") {
            break;
        }
        if trimmed.is_empty()
            || trimmed.starts_with("//")
            || trimmed.starts_with("/*")
            || trimmed.starts_with('*')
            || trimmed.starts_with('#')
        {
            continue;
        }

        let extracted = match ext {
            "rs" => extract_rust_pub_symbol(trimmed),
            "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" => extract_js_ts_export_symbol(trimmed),
            "py" => {
                // Top-level only (unindented)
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
    // Pick up to 3 high-signal symbols verified by `symbol_exists_in_text` so pre-filled guardrails are immediately Fresh.
    let mut suggested: Vec<String> = Vec::with_capacity(MAX_SUGGESTED_SYMBOLS);
    for sym in all_symbols {
        if suggested.len() >= MAX_SUGGESTED_SYMBOLS {
            break;
        }
        if symbol_exists_in_text(content, &sym) {
            suggested.push(sym);
        }
    }
    (total, suggested)
}

fn extract_rust_pub_symbol(line: &str) -> Option<String> {
    let rest = line.strip_prefix("pub ")?;
    // Skip `pub(crate)` / `pub(super)` / `pub use` / `pub mod`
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
        "main" | "new" | "default" | "fmt" | "from" | "into" | "clone" | "drop" | "get" | "set" | "run" | "init" | "props"
    )
}

fn extract_imports_and_mods(content: &str, ext: &str) -> (Vec<String>, Vec<String>) {
    let mut imports: Vec<String> = Vec::new();
    let mut rust_mods: Vec<String> = Vec::new();

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with("//") || line.starts_with("/*") || line.starts_with('*') {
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
                if line.starts_with("#[cfg(test)]") {
                    break;
                }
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
            // Find `<crate_root>/src/<mod_seg>.rs` or `<crate_root>/src/<mod_seg>/mod.rs`
            let src_root = rust_src_root(caller_dir);
            for cand in [
                join_rel(src_root, &format!("{}.rs", mod_seg)),
                join_rel(src_root, &format!("{}/mod.rs", mod_seg)),
            ] {
                if let Some(&idx) = exact_lookup.get(&path_lookup_key(&cand)) {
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
                if let Some(&idx) = exact_lookup.get(&path_lookup_key(&cand)) {
                    return Some(idx);
                }
            }
            return None;
        }
        return None;
    }

    if caller_ext == "py" {
        // Relative Python import (`from .foo import ...` or `from ..bar import ...`)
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
            let key = path_lookup_key(&rel);
            if let Some(indices) = stem_lookup.get(&key) {
                return indices.first().copied();
            }
            if let Some(&idx) = dir_index_lookup.get(&key) {
                return Some(idx);
            }
            return None;
        }
        let slash_spec = spec.replace('.', "/");
        let key = path_lookup_key(&slash_spec);
        if let Some(indices) = stem_lookup.get(&key) {
            return indices.first().copied();
        }
        if let Some(&idx) = dir_index_lookup.get(&key) {
            return Some(idx);
        }
        return None;
    }

    // JS/TS/C/C++ relative path imports
    if spec.starts_with("./") || spec.starts_with("../") || caller_ext == "c" || caller_ext == "cpp" || caller_ext == "hpp" {
        let joined = resolve_relative_posix(caller_dir, spec)?;
        let key = path_lookup_key(&joined);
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
        // Handle TypeScript ESM `.js` import pointing to `.ts`/`.tsx` source file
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

fn parent_dir(rel_path: &str) -> &str {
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

fn path_lookup_key(path: &str) -> String {
    normalize_rel(path).to_ascii_lowercase()
}

fn has_core_architecture_keyword(rel_path: &str) -> bool {
    let lower = rel_path.to_ascii_lowercase();
    let stem = file_stem(&lower);
    const CORE_KEYWORDS: &[&str] = &[
        "store",
        "storage",
        "engine",
        "core",
        "router",
        "routing",
        "api",
        "auth",
        "security",
        "guard",
        "guardrail",
        "schema",
        "model",
        "models",
        "migration",
        "migrations",
        "lock",
        "sync",
        "compiler",
        "scanner",
        "protocol",
        "ipc",
        "mcp",
        "git_ops",
        "git_store",
        "layout",
        "state",
        "database",
        "db",
        "kernel",
        "runtime",
        "scheduler",
        "worker",
        "pipeline",
    ];
    CORE_KEYWORDS.iter().any(|kw| stem.contains(kw))
}

fn compute_anchor_score(
    rel_path: &str,
    reference_count: usize,
    git_commit_count: usize,
    exported_symbol_count: usize,
    line_count: usize,
) -> u32 {
    // 1. Cross-file reference fan-in (strongest architectural coupling signal, capped to avoid runaway).
    let ref_score = (reference_count.min(20) as u32) * 14;
    // 2. Recent Git commit churn (captures living hotspots).
    let git_score = (git_commit_count.min(20) as u32) * 8;
    // 3. Exported entry symbols (surface area signal).
    let sym_score = (exported_symbol_count.min(12) as u32) * 5;
    // 4. Substantial implementation bonus (avoid weighting tiny 20-line re-export files above core engines).
    let size_score = match line_count {
        0..=29 => 0,
        30..=99 => 6,
        100..=399 => 14,
        _ => 20,
    };
    // 5. Light architectural role boost (only amplifies files that already have real code signals).
    let role_bonus = if has_core_architecture_keyword(rel_path)
        && (reference_count > 0 || git_commit_count > 0 || exported_symbol_count >= 2)
    {
        15
    } else {
        0
    };

    ref_score + git_score + sym_score + size_score + role_bonus
}

fn infer_suggested_scope(rel_path: &str) -> Option<String> {
    let segs: Vec<&str> = rel_path.split('/').filter(|s| !s.is_empty()).collect();
    if segs.len() < 2 {
        return None;
    }
    let top = segs[0];
    // For monorepos (`packages/foo/...`, `apps/bar/...`, `services/baz/...`, `games/01_x/...`)
    if matches!(
        top.to_ascii_lowercase().as_str(),
        "packages" | "apps" | "services" | "games" | "modules" | "plugins"
    ) && segs.len() >= 3
    {
        return Some(format!("{}/{}", segs[0], segs[1]));
    }
    // Skip generic single-root `src` as a scope prefix (better left global)
    if top.eq_ignore_ascii_case("src") {
        return None;
    }
    Some(top.to_string())
}

fn build_ai_bootstrap_prompt(
    project: &Project,
    candidates: &[GuardrailCandidateAnchor],
    locale: Option<&str>,
) -> String {
    let zh = is_chinese_locale(locale);
    let mut candidate_lines = Vec::new();
    for (idx, c) in candidates.iter().enumerate() {
        let sym_part = if c.suggested_symbols.is_empty() {
            String::new()
        } else {
            format!("#{}", c.suggested_symbols.join(","))
        };
        let mut metrics = Vec::new();
        if c.reference_count > 0 {
            metrics.push(if zh {
                format!("引用 {}", c.reference_count)
            } else {
                format!("refs {}", c.reference_count)
            });
        }
        if c.git_commit_count > 0 {
            metrics.push(if zh {
                format!("Git热点 {}", c.git_commit_count)
            } else {
                format!("git {}", c.git_commit_count)
            });
        }
        if c.exported_symbol_count > 0 {
            metrics.push(if zh {
                format!("导出符号 {}", c.exported_symbol_count)
            } else {
                format!("exports {}", c.exported_symbol_count)
            });
        }
        let metric_text = if metrics.is_empty() {
            String::new()
        } else {
            format!(" ({})", metrics.join(" · "))
        };
        candidate_lines.push(format!(
            "{}. `{}{}`{}",
            idx + 1,
            c.path,
            sym_part,
            metric_text
        ));
    }

    let proj_lit =
        serde_json::to_string(&project.name).unwrap_or_else(|_| format!("\"{}\"", project.name));

    if zh {
        let list_block = if candidate_lines.is_empty() {
            "（静态初筛暂未命中高信号源码文件，请先结合 `scan_project` 识别核心引擎目录与关键入口。）"
                .to_string()
        } else {
            candidate_lines.join("\n")
        };
        format!(
            "请为橙脉 (AmberVein) 项目 {proj} 冷启动提炼 5–12 条高价值核心架构护栏（Architecture Guardrails）。\n\
             \n\
             ### 1. Rust 静态初筛候选核心锚点（按引用热度 / Git 热点 / 入口符号排序）\n\
             {list_block}\n\
             \n\
             ### 2. 执行要求（严禁编造假文案）\n\
             1. 请先真实阅读上述候选锚点源码（可结合 `manage_guardrails(project={proj}, action=\"discover\")` 与 `read_file_preview`），甄别真正具有高沉没成本的核心引擎、状态/持久化契约、安全/权限防线或跨端协议；\n\
             2. 跳过普通 UI 页面、样板 CRUD 或纯配置文件，只保留 5–12 条高信噪比护栏；\n\
             3. 确认后逐条调用 `manage_guardrails(project={proj}, action=\"add\", ...)` 入库，每条必须基于真实源码写清：`title`（10 秒看懂的能力人话名）、`why_it_matters`（AI 忘了会出什么真实事故）、`path`、`symbols`（1–3 个真实存在的核心符号）、`when_to_use`、`anti_pattern`（⛔ 禁止的降级/绕过写法）及可选 `forbidden_patterns`；\n\
             4. 新增护栏默认为 `ai_discovered` 待确认状态，入库后请向我汇报清单由我在护栏审校台确认锁定。",
            proj = proj_lit,
            list_block = list_block,
        )
    } else {
        let list_block = if candidate_lines.is_empty() {
            "(Static pre-screening found no high-signal source files yet; inspect the repository via `scan_project` first.)"
                .to_string()
        } else {
            candidate_lines.join("\n")
        };
        format!(
            "Please bootstrap 5–12 high-value Architecture Guardrails for the AmberVein project {proj}.\n\
             \n\
             ### 1. Rust Static Pre-Screener Candidate Anchors (ranked by import fan-in, Git churn & entry symbols)\n\
             {list_block}\n\
             \n\
             ### 2. Requirements (No Fabricated Boilerplate)\n\
             1. Read the actual source code of the candidate anchors above (you may also call `manage_guardrails(project={proj}, action=\"discover\")` and `read_file_preview`) to identify genuine high-sunk-cost core engines, storage/persistence contracts, security boundaries, or cross-end protocols;\n\
             2. Skip ordinary UI views, boilerplate CRUD, or trivial configs — keep total guardrails within 5–12 high-signal rules;\n\
             3. For each verified core anchor, call `manage_guardrails(project={proj}, action=\"add\", ...)` with accurate, source-grounded fields: `title`, `why_it_matters`, `path`, `symbols` (1–3 real symbols verified in the file), `when_to_use`, `anti_pattern`, and optional `forbidden_patterns`;\n\
             4. Leave newly registered guardrails as `ai_discovered` and present the summary so I can review and lock them in the Guardrails Desk.",
            proj = proj_lit,
            list_block = list_block,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git_ops::test_run_git_helper;
    use crate::models::{ArchGuardrail, GuardrailOrigin};
    use uuid::Uuid;

    fn sample_project(root: &Path, guardrails: Vec<ArchGuardrail>) -> Project {
        Project {
            id: "disc_demo".to_string(),
            name: "DiscoverDemo".to_string(),
            root_path: root.to_string_lossy().to_string(),
            template_id: "software_dev".to_string(),
            description: String::new(),
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
            ignore_patterns: crate::scanner::default_ignore_patterns(),
            stages: vec![],
            reviews: vec![],
            todos: vec![],
            version_finals: HashMap::new(),
            node_stage_links: HashMap::new(),
            node_notes: HashMap::new(),
            custom_fields: HashMap::new(),
            node_parent_overrides: HashMap::new(),
            node_orders: HashMap::new(),
            human_locked_nodes: vec![],
            change_notices: vec![],
            node_aliases: HashMap::new(),
            virtual_nodes: vec![],
            hidden_nodes: vec![],
            node_links: vec![],
            node_colors: HashMap::new(),
            node_triage: HashMap::new(),
            node_roles: HashMap::new(),
            sub_canvases: vec![],
            arch_guardrails: guardrails,
            causal_veins: vec![],
            guardrail_changelog: vec![],
            ide_sync: Default::default(),
            alias_language: None,
            git_sync_enabled: false,
        }
    }

    fn pad_lines(body: &str, min_lines: usize) -> String {
        let mut s = body.to_string();
        let cur = s.lines().count();
        for i in cur..min_lines {
            s.push_str(&format!("\n// padding line {}", i));
        }
        s
    }

    #[test]
    fn discovers_high_fan_in_core_anchors_filters_tests_and_verifies_symbols() {
        let tmp = std::env::temp_dir().join(format!("ambervein_disc_{}", Uuid::new_v4()));
        fs::create_dir_all(tmp.join("web/src/utils")).unwrap();
        fs::create_dir_all(tmp.join("web/src/components")).unwrap();
        fs::create_dir_all(tmp.join("web/tests")).unwrap();
        fs::create_dir_all(tmp.join("node_modules/pkg")).unwrap();

        fs::write(
            tmp.join("web/src/api.ts"),
            pad_lines(
                "export function isDesktopRuntime() { return false; }\nexport function buildProjectAssetUrl(id: string) { return id; }\nexport const apiClient = { ping: () => true };\n",
                50,
            ),
        )
        .unwrap();
        fs::write(
            tmp.join("web/src/utils/linkRouting.ts"),
            pad_lines(
                "export function buildLinkCurve() { return ''; }\nexport function resolveLinkPorts() { return []; }\n",
                45,
            ),
        )
        .unwrap();
        for i in 1..=4 {
            fs::write(
                tmp.join(format!("web/src/components/View{}.tsx", i)),
                pad_lines(
                    "import { apiClient } from '../api';\nimport { buildLinkCurve } from '../utils/linkRouting';\nexport function ViewItem() { return [apiClient, buildLinkCurve]; }\n",
                    35,
                ),
            )
            .unwrap();
        }
        // Test file & node_modules should be ignored from candidates
        fs::write(
            tmp.join("web/tests/api.test.ts"),
            pad_lines("import { apiClient } from '../src/api';\nexport function fakeTest() { return apiClient; }\n", 40),
        )
        .unwrap();
        fs::write(
            tmp.join("node_modules/pkg/index.js"),
            pad_lines("export function vendorThing() { return 1; }\n", 60),
        )
        .unwrap();

        let proj = sample_project(&tmp, vec![]);
        let report = discover_guardrail_candidates(&proj, Some(10), false, Some("en")).unwrap();

        assert!(!report.is_git_repo);
        assert!(!report.truncated);
        assert!(report.candidates.len() >= 2);
        // `web/src/api.ts` and `web/src/utils/linkRouting.ts` have fan-in >= 4 so they must rank at the top.
        let top2: Vec<&str> = report
            .candidates
            .iter()
            .take(2)
            .map(|c| c.path.as_str())
            .collect();
        assert!(top2.contains(&"web/src/api.ts"));
        assert!(top2.contains(&"web/src/utils/linkRouting.ts"));

        let api_cand = report
            .candidates
            .iter()
            .find(|c| c.path == "web/src/api.ts")
            .unwrap();
        assert!(api_cand.reference_count >= 4);
        assert!(api_cand
            .suggested_symbols
            .contains(&"isDesktopRuntime".to_string()));
        assert_eq!(api_cand.suggested_scope.as_deref(), Some("web"));
        assert!(!api_cand.already_guarded);

        // No tests or node_modules in candidates
        assert!(report
            .candidates
            .iter()
            .all(|c| !c.path.contains("tests/") && !c.path.contains("node_modules")));
        assert!(report.ai_bootstrap_prompt.contains("web/src/api.ts"));
        assert!(report.ai_bootstrap_prompt.contains("manage_guardrails"));

        // Chinese locale prompt works cleanly
        let zh_report =
            discover_guardrail_candidates(&proj, Some(10), false, Some("zh-CN")).unwrap();
        assert!(zh_report.ai_bootstrap_prompt.contains("冷启动提炼"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn incorporates_git_churn_and_respects_include_guarded_flag() {
        let tmp = std::env::temp_dir().join(format!("ambervein_disc_git_{}", Uuid::new_v4()));
        fs::create_dir_all(tmp.join("crates/core/src")).unwrap();
        test_run_git_helper(&tmp, &["init", "-b", "main"]);
        test_run_git_helper(&tmp, &["config", "commit.gpgsign", "false"]);

        fs::write(
            tmp.join("crates/core/src/lib.rs"),
            "pub mod store;\npub mod helper;\n",
        )
        .unwrap();
        fs::write(
            tmp.join("crates/core/src/helper.rs"),
            pad_lines("pub fn helper_func() -> usize { 1 }\n", 35),
        )
        .unwrap();
        fs::write(
            tmp.join("crates/core/src/store.rs"),
            pad_lines("pub struct ProjectStore;\npub fn persist_store() {}\n", 40),
        )
        .unwrap();
        test_run_git_helper(&tmp, &["add", "."]);
        test_run_git_helper(&tmp, &["commit", "-m", "init"]);

        // Touch store.rs across 3 more commits to create Git hotspot
        for i in 1..=3 {
            fs::write(
                tmp.join("crates/core/src/store.rs"),
                pad_lines(
                    &format!("pub struct ProjectStore;\npub fn persist_store() {{ /* rev {} */ }}\n", i),
                    40,
                ),
            )
            .unwrap();
            test_run_git_helper(&tmp, &["add", "crates/core/src/store.rs"]);
            test_run_git_helper(&tmp, &["commit", "-m", &format!("touch store {}", i)]);
        }

        let existing = ArchGuardrail {
            id: "gr-existing".to_string(),
            title: "Store Lock".to_string(),
            why_it_matters: "Prevents corruption".to_string(),
            path: "crates/core/src/store.rs".to_string(),
            symbols: vec!["ProjectStore".to_string()],
            scope: Some("crates".to_string()),
            when_to_use: "persistence".to_string(),
            anti_pattern: "raw fs".to_string(),
            forbidden_patterns: vec![],
            origin: GuardrailOrigin::HumanLocked,
            supersedes: vec![],
            retire_proposal: None,
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        };

        let proj_with_gr = sample_project(&tmp, vec![existing]);

        // Default include_guarded = false excludes already guarded `store.rs`
        let rep_filtered =
            discover_guardrail_candidates(&proj_with_gr, Some(8), false, Some("en")).unwrap();
        assert!(rep_filtered.is_git_repo);
        assert!(rep_filtered
            .candidates
            .iter()
            .all(|c| c.path != "crates/core/src/store.rs"));

        // include_guarded = true includes `store.rs` ranked #1 with git_commit_count >= 4 & already_guarded = true
        let rep_all =
            discover_guardrail_candidates(&proj_with_gr, Some(8), true, Some("en")).unwrap();
        let top = rep_all.candidates.first().unwrap();
        assert_eq!(top.path, "crates/core/src/store.rs");
        assert!(top.git_commit_count >= 4);
        assert!(top.already_guarded);
        assert_eq!(top.existing_guardrail_ids, vec!["gr-existing"]);
        assert!(top.suggested_symbols.contains(&"ProjectStore".to_string()));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn extract_entry_symbols_stops_at_rust_cfg_test_module() {
        let code = r#"
pub struct RealEngine;
pub fn run_engine() {}
pub enum EngineMode { Fast }
pub trait EngineHook {}

#[cfg(test)]
mod tests {
    pub struct TestOnlyMock;
    pub fn test_only_helper() {}
}
"#;
        let (count, symbols) = extract_entry_symbols(code, "rs");
        assert_eq!(count, 4);
        assert!(!symbols.iter().any(|s| s == "TestOnlyMock" || s == "test_only_helper"));
    }

    #[test]
    fn discover_rejects_missing_root_and_clamps_limit_bounds() {
        let missing = std::env::temp_dir().join(format!("ambervein_disc_missing_{}", Uuid::new_v4()));
        let proj_missing = sample_project(&missing, vec![]);
        let err = discover_guardrail_candidates(&proj_missing, None, false, Some("en")).unwrap_err();
        assert!(matches!(err, StoreError::RuleViolation(_)));

        // Create 15 distinct candidate files to verify clamping at 1 and MAX_DISCOVER_LIMIT
        let tmp = std::env::temp_dir().join(format!("ambervein_disc_clamp_{}", Uuid::new_v4()));
        fs::create_dir_all(tmp.join("src")).unwrap();
        for i in 0..15 {
            fs::write(
                tmp.join(format!("src/engine_{:02}.rs", i)),
                pad_lines(&format!("pub fn run_engine_{:02}() -> usize {{ {} }}\n", i, i), 35),
            )
            .unwrap();
        }
        let proj = sample_project(&tmp, vec![]);

        let rep_zero = discover_guardrail_candidates(&proj, Some(0), false, Some("en")).unwrap();
        assert_eq!(rep_zero.candidates.len(), 1, "limit=0 must clamp to 1");

        let rep_default = discover_guardrail_candidates(&proj, None, false, Some("en")).unwrap();
        assert_eq!(rep_default.candidates.len(), DEFAULT_DISCOVER_LIMIT);

        let rep_over = discover_guardrail_candidates(&proj, Some(999), false, Some("en")).unwrap();
        assert_eq!(rep_over.candidates.len(), MAX_DISCOVER_LIMIT);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn discover_extracts_multilanguage_symbols_and_skips_tests_private_and_meaningless() {
        // Rust: extracts pub fn/async/struct/enum/trait, skips pub(crate)/pub use/pub mod and stops at #[cfg(test)]
        let rs = r#"
pub use crate::foo::Bar;
pub mod inner;
pub(crate) fn internal_helper() {}
pub fn main() {}
pub fn new() {}
pub fn ab() {}
pub async fn sync_engine() {}
pub struct CoreRouter;
pub enum StoreState {}
pub trait LockProvider {}
#[cfg(test)]
mod tests {
    pub fn test_only_helper() {}
}
"#;
        let (rs_total, rs_sug) = extract_entry_symbols(rs, "rs");
        // BUG-02 fixed: `#[cfg(test)]` stops scanning before `#` comment skip so `test_only_helper` is excluded.
        assert_eq!(rs_total, 4);
        assert_eq!(rs_sug, vec!["sync_engine", "CoreRouter", "StoreState"]);
        assert!(!rs_sug.iter().any(|s| s == "test_only_helper"));

        // TypeScript: skips re-exported `export type ... from`, keeps functions/classes/const/interfaces
        let ts = r#"
export type Foo from './foo';
export default class CoreScheduler {}
export async function hydrateState() {}
export const routeTable = {};
export interface GuardrailContract {}
"#;
        let (ts_total, ts_sug) = extract_entry_symbols(ts, "ts");
        assert_eq!(ts_total, 4);
        assert_eq!(ts_sug, vec!["CoreScheduler", "hydrateState", "routeTable"]);

        // Python: top-level only, skips _private, test_*, indented methods
        let py = r#"
class PipelineEngine:
    def indented_method(self):
        pass
def _private_fn():
    pass
def test_something():
    pass
async def dispatch_job():
    pass
"#;
        let (py_total, py_sug) = extract_entry_symbols(py, "py");
        assert_eq!(py_total, 2);
        assert_eq!(py_sug, vec!["PipelineEngine", "dispatch_job"]);

        // Go: exported Uppercase only, skips lowercase and receiver methods
        let go = r#"
func main() {}
func helper() {}
func (s *Server) HandleReq() {}
func BuildRouter() {}
type StoreEngine struct {}
"#;
        let (go_total, go_sug) = extract_entry_symbols(go, "go");
        assert_eq!(go_total, 2);
        assert_eq!(go_sug, vec!["BuildRouter", "StoreEngine"]);

        // Java/C#: public class/interface/record
        let java = r#"
public final class AuthKernel {}
public interface TokenValidator {}
"#;
        let (java_total, java_sug) = extract_entry_symbols(java, "java");
        assert_eq!(java_total, 2);
        assert_eq!(java_sug, vec!["AuthKernel", "TokenValidator"]);
    }

    #[test]
    fn discover_resolves_rust_python_ts_esm_cpp_imports_and_handles_retiring_guardrail() {
        use crate::models::{GuardrailRetireKind, GuardrailRetireProposal};

        let tmp = std::env::temp_dir().join(format!("ambervein_disc_imp_{}", Uuid::new_v4()));
        fs::create_dir_all(tmp.join("packages/auth/src")).unwrap();
        fs::create_dir_all(tmp.join("pyapp/sub")).unwrap();
        fs::create_dir_all(tmp.join("native")).unwrap();
        fs::create_dir_all(tmp.join("crates/demo/src/sub")).unwrap();

        // TS ESM `.js` import pointing to `.ts` + directory index.ts + require() + dynamic import()
        fs::write(
            tmp.join("packages/auth/src/token.ts"),
            pad_lines("export function verifyToken() { return true; }\n", 35),
        )
        .unwrap();
        fs::write(
            tmp.join("packages/auth/src/index.ts"),
            pad_lines("export function authEntry() { return 1; }\n", 35),
        )
        .unwrap();
        fs::write(
            tmp.join("packages/auth/src/consumer.ts"),
            pad_lines(
                "import { verifyToken } from './token.js';\nconst idx = require('./');\nasync function lazy() { return import('./token'); }\nexport function consumeAuth() { return [verifyToken, idx, lazy]; }\n",
                35,
            ),
        )
        .unwrap();

        // Python relative & absolute imports
        fs::write(
            tmp.join("pyapp/core_db.py"),
            pad_lines("def open_database():\n    return None\n", 35),
        )
        .unwrap();
        fs::write(
            tmp.join("pyapp/sub/worker.py"),
            pad_lines("from ..core_db import open_database\ndef run_worker():\n    return open_database()\n", 35),
        )
        .unwrap();

        // C++ local header include
        fs::write(
            tmp.join("native/kernel.hpp"),
            pad_lines("// kernel header\n", 35),
        )
        .unwrap();
        fs::write(
            tmp.join("native/driver.cpp"),
            pad_lines("#include \"kernel.hpp\"\nint start() { return 0; }\n", 35),
        )
        .unwrap();

        // Rust crate:: and super:: imports
        fs::write(
            tmp.join("crates/demo/src/lib.rs"),
            pad_lines("pub mod state;\npub mod sub;\n", 35),
        )
        .unwrap();
        fs::write(
            tmp.join("crates/demo/src/state.rs"),
            pad_lines("pub struct GlobalState;\n", 35),
        )
        .unwrap();
        fs::write(
            tmp.join("crates/demo/src/sub/mod.rs"),
            pad_lines("use crate::state::GlobalState;\nuse super::state;\npub fn boot_sub() {}\n", 35),
        )
        .unwrap();

        // Binary, minified, and config noise files should all be skipped
        fs::write(tmp.join("packages/auth/src/corrupt.ts"), b"\x00\x01\x02binary").unwrap();
        fs::write(tmp.join("packages/auth/src/app.min.js"), pad_lines("export function x() {}", 40)).unwrap();
        fs::write(tmp.join("vite.config.ts"), pad_lines("export default {};", 40)).unwrap();
        fs::write(tmp.join("build.rs"), pad_lines("pub fn build_step() {}", 40)).unwrap();

        // A guardrail with `retire_proposal: Some(...)` must NOT mark `token.ts` as `already_guarded`
        let retiring_gr = ArchGuardrail {
            id: "gr-old-tok".to_string(),
            title: "Old Token".to_string(),
            why_it_matters: "Old".to_string(),
            path: "packages/auth/src/token.ts".to_string(),
            symbols: vec![],
            scope: Some("packages/auth".to_string()),
            when_to_use: "Auth".to_string(),
            anti_pattern: "None".to_string(),
            forbidden_patterns: vec![],
            origin: GuardrailOrigin::HumanLocked,
            supersedes: vec![],
            retire_proposal: Some(GuardrailRetireProposal {
                kind: GuardrailRetireKind::Removed,
                target_path: None,
                replaced_by: None,
                reason: "Retiring".to_string(),
                proposed_at: "2026-01-01T00:00:00Z".to_string(),
            }),
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        };

        let proj = sample_project(&tmp, vec![retiring_gr]);
        let report = discover_guardrail_candidates(&proj, Some(12), false, Some("en")).unwrap();

        let by_path: HashMap<&str, &GuardrailCandidateAnchor> = report
            .candidates
            .iter()
            .map(|c| (c.path.as_str(), c))
            .collect();

        let tok = by_path.get("packages/auth/src/token.ts").expect("token.ts should be discovered");
        assert!(!tok.already_guarded, "retiring guardrail must not suppress rediscovery");
        assert!(tok.reference_count >= 1);
        assert_eq!(tok.suggested_scope.as_deref(), Some("packages/auth"));

        let py_db = by_path.get("pyapp/core_db.py").expect("pyapp/core_db.py discovered");
        assert_eq!(py_db.reference_count, 1);

        let rs_state = by_path.get("crates/demo/src/state.rs").expect("state.rs discovered");
        assert!(rs_state.reference_count >= 2, "lib.rs mod + sub/mod.rs use crate::state");

        let cpp_hdr = by_path.get("native/kernel.hpp").expect("kernel.hpp discovered via #include");
        assert_eq!(cpp_hdr.reference_count, 1);

        assert!(!by_path.contains_key("packages/auth/src/corrupt.ts"));
        assert!(!by_path.contains_key("packages/auth/src/app.min.js"));
        assert!(!by_path.contains_key("vite.config.ts"));
        assert!(!by_path.contains_key("build.rs"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn discover_empty_repo_and_scope_inference_edge_cases() {
        assert_eq!(infer_suggested_scope("root_file.rs"), None);
        assert_eq!(infer_suggested_scope("src/engine.rs"), None);
        assert_eq!(infer_suggested_scope("packages/ui/src/btn.tsx"), Some("packages/ui".to_string()));
        assert_eq!(infer_suggested_scope("games/01_dice/src/sim.js"), Some("games/01_dice".to_string()));
        assert_eq!(infer_suggested_scope("crates/core/src/lib.rs"), Some("crates".to_string()));

        let tmp = std::env::temp_dir().join(format!("ambervein_disc_empty_{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();
        let proj = sample_project(&tmp, vec![]);

        let rep_en = discover_guardrail_candidates(&proj, None, false, Some("en")).unwrap();
        assert!(rep_en.candidates.is_empty());
        assert_eq!(rep_en.scanned_file_count, 0);
        assert!(rep_en.ai_bootstrap_prompt.contains("no high-signal source files"));

        let rep_zh = discover_guardrail_candidates(&proj, None, false, Some("zh-CN")).unwrap();
        assert!(rep_zh.ai_bootstrap_prompt.contains("暂未命中高信号源码文件"));

        let _ = fs::remove_dir_all(&tmp);
    }
}
