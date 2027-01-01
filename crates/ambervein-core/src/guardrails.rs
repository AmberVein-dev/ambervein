use crate::git_ops::{collect_git_audit_changes, inspect_git_workspace, GitFileKind};
use crate::models::{
    ArchGuardrail, GuardrailCodeLine, GuardrailCodeWindow, GuardrailFreshness, GuardrailStatusView,
    GuardrailSymbolSuggestions, GuardrailsEvaluation, Project, SuggestedGuardrailSymbol,
    GUARDRAIL_SOFT_LIMIT,
};
use crate::neural::{extract_all_exported_symbols_for_ext, extract_exported_symbols_from_lines};
use crate::scanner::{
    normalize_rel, rel_is_within, resolve_node_path, validate_rel_path, ScanError,
};
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;

/// Upper bound when scanning a source/doc file for symbol freshness (4 MiB).
const MAX_GUARDRAIL_SCAN_BYTES: u64 = 4 * 1024 * 1024;
const BINARY_PROBE_BYTES: usize = 8192;

enum SymbolFileReadError {
    Open(std::io::Error),
    Read(std::io::Error),
    Binary,
}

fn read_text_file_for_symbol_check_raw(path: &Path) -> Result<String, SymbolFileReadError> {
    let mut file = File::open(path).map_err(SymbolFileReadError::Open)?;
    let mut bytes = Vec::new();
    file.by_ref()
        .take(MAX_GUARDRAIL_SCAN_BYTES)
        .read_to_end(&mut bytes)
        .map_err(SymbolFileReadError::Read)?;

    let probe_len = bytes.len().min(BINARY_PROBE_BYTES);
    if bytes[..probe_len].contains(&0) {
        return Err(SymbolFileReadError::Binary);
    }

    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Safely read a bounded UTF-8/lossy text file (up to 4 MiB) for zero-token symbol checks,
/// rejecting binary files containing NUL bytes in the initial probe window.
pub(crate) fn read_text_file_for_symbol_check(path: &Path) -> Result<String, String> {
    read_text_file_for_symbol_check_raw(path).map_err(|err| match err {
        SymbolFileReadError::Open(e) => format!("Failed to open file: {}", e),
        SymbolFileReadError::Read(e) => format!("Failed to read file: {}", e),
        SymbolFileReadError::Binary => {
            "Binary file cannot be scanned for text symbols".to_string()
        }
    })
}

/// Determine whether a guardrail matches an optional scope/node_path query.
/// - `target_scope == None`: includes all guardrails in the project.
/// - `target_scope == Some(q)`: always includes global guardrails (`guardrail.scope == None`),
///   plus scoped guardrails whose scope contains `q` (e.g. `q = "packages/billing/src/engine.ts"`,
///   `scope = "packages/billing"`) OR is nested inside `q` (e.g. `q = "packages"`).
pub fn guardrail_matches_scope(guardrail: &ArchGuardrail, target_scope: Option<&str>) -> bool {
    let Some(raw_target) = target_scope else {
        return true;
    };
    let target = normalize_rel(raw_target);
    if target.is_empty() {
        return true;
    }
    let Some(raw_scope) = guardrail.scope.as_deref() else {
        // Global guardrail always applies
        return true;
    };
    let scope = normalize_rel(raw_scope);
    if scope.is_empty() {
        return true;
    }
    rel_is_within(&target, &scope) || rel_is_within(&scope, &target)
}

/// Rust-only companion submodule ownership check (`foo.rs` owns `foo/**/*.rs`).
///
/// Strictly restricted to `.rs` facade files and `.rs` submodule files so TS/JS/Python
/// file anchors never receive directory-wide L2 exemptions or misattributed ownership.
/// Uses ASCII byte suffix comparisons before slicing `&str` to guarantee UTF-8 safety.
pub(crate) fn rust_facade_owns_submodule(anchor_path: &str, candidate_path: &str) -> bool {
    let anchor_norm = normalize_rel(anchor_path);
    let cand_norm = normalize_rel(candidate_path);
    if anchor_norm.len() > 3
        && anchor_norm.as_bytes()[anchor_norm.len() - 3..].eq_ignore_ascii_case(b".rs")
        && cand_norm.len() > 3
        && cand_norm.as_bytes()[cand_norm.len() - 3..].eq_ignore_ascii_case(b".rs")
    {
        let stem = &anchor_norm[..anchor_norm.len() - 3];
        rel_is_within(&cand_norm, stem)
    } else {
        false
    }
}

/// Optional case-insensitive keyword filter across human & mechanical fields.
pub fn guardrail_matches_keyword(guardrail: &ArchGuardrail, keyword: Option<&str>) -> bool {
    let Some(raw_kw) = keyword else {
        return true;
    };
    let kw = raw_kw.trim().to_ascii_lowercase();
    if kw.is_empty() {
        return true;
    }
    let contains = |s: &str| s.to_ascii_lowercase().contains(&kw);
    contains(&guardrail.id)
        || contains(&guardrail.title)
        || contains(&guardrail.why_it_matters)
        || contains(&guardrail.path)
        || contains(&guardrail.when_to_use)
        || contains(&guardrail.anti_pattern)
        || guardrail.scope.as_deref().is_some_and(contains)
        || guardrail.symbols.iter().any(|sym| contains(sym))
        || guardrail.supersedes.iter().any(|id| contains(id))
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$'
}

/// Zero-AST symbol presence verification:
/// - Pure code identifiers (`[A-Za-z0-9_$]+`) require identifier boundaries so short names like
///   `api` or `open` do not false-match inside `capital` or `reopen`.
/// - Non-identifier anchors (e.g. Chinese Markdown headings `视觉规范`, dotted keys `entity.id`,
///   CLI flags `--sync`) use exact substring match.
pub fn symbol_exists_in_text(text: &str, symbol: &str) -> bool {
    let sym = symbol.trim();
    if sym.is_empty() {
        return true;
    }
    let is_pure_ident = sym.bytes().all(is_ident_byte);
    if !is_pure_ident {
        return text.contains(sym);
    }

    let haystack = text.as_bytes();
    let needle = sym.as_bytes();
    if needle.len() > haystack.len() {
        return false;
    }

    let mut offset = 0usize;
    while let Some(pos) = text[offset..].find(sym) {
        let start = offset + pos;
        let end = start + needle.len();
        let left_ok = start == 0 || !is_ident_byte(haystack[start - 1]);
        let right_ok = end == haystack.len() || !is_ident_byte(haystack[end]);
        if left_ok && right_ok {
            return true;
        }
        offset = start + 1;
        while offset < text.len() && !text.is_char_boundary(offset) {
            offset += 1;
        }
    }
    false
}

/// Path-aware zero-AST symbol presence verification:
/// - For supported source files (`.rs`, `.ts`/`.tsx`/`.js`, `.py`, C-like) with pure identifier
///   symbols, strips comments, string literals, and (on non-test Rust files) `#[cfg(test)]`
///   blocks via `source_lex` so deleted symbols left in comments or strings never pass as Fresh.
/// - For non-code documents (`.md`, `.toml`, `.json`, `.yaml`) or non-identifier anchors
///   (Chinese headings, `--sync`, `entity.id`), delegates directly to `symbol_exists_in_text`.
pub fn symbol_exists_in_source(path: &str, text: &str, symbol: &str) -> bool {
    let sym = symbol.trim();
    if sym.is_empty() {
        return true;
    }
    let is_pure_ident = sym.bytes().all(is_ident_byte);
    if !is_pure_ident {
        return symbol_exists_in_text(text, sym);
    }
    let Some(lang) = crate::source_lex::detect_source_lang(path) else {
        return symbol_exists_in_text(text, sym);
    };
    let skip_rust_cfg_test = !crate::source_lex::is_test_file_path(path);
    let cleaned = crate::source_lex::strip_comments_and_strings(lang, text, skip_rust_cfg_test);
    symbol_exists_in_text(&cleaned, sym)
}

/// Zero-token Rust freshness check for a single guardrail against local disk files.
/// Strictly routes through `scanner::validate_rel_path` + `scanner::resolve_node_path`.
pub fn evaluate_guardrail(project: &Project, guardrail: &ArchGuardrail) -> GuardrailStatusView {
    let norm = match validate_rel_path(&guardrail.path) {
        Ok(p) => p,
        Err(reason) => {
            return GuardrailStatusView {
                guardrail: guardrail.clone(),
                freshness: GuardrailFreshness::Stale,
                stale_reason: Some(format!("无效锚点路径: {}", reason)),
                missing_symbols: Vec::new(),
            };
        }
    };

    let canonical = match resolve_node_path(project, &norm) {
        Ok(p) => p,
        Err(ScanError::OutsideRoot) => {
            return GuardrailStatusView {
                guardrail: guardrail.clone(),
                freshness: GuardrailFreshness::Stale,
                stale_reason: Some("锚点路径越界或指向项目根目录之外".to_string()),
                missing_symbols: Vec::new(),
            };
        }
        Err(ScanError::RootMissing(_)) => {
            return GuardrailStatusView {
                guardrail: guardrail.clone(),
                freshness: GuardrailFreshness::Stale,
                stale_reason: Some("项目根目录不存在".to_string()),
                missing_symbols: Vec::new(),
            };
        }
        Err(ScanError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => {
            return GuardrailStatusView {
                guardrail: guardrail.clone(),
                freshness: GuardrailFreshness::Stale,
                stale_reason: Some(format!("锚点路径不存在: {}", norm)),
                missing_symbols: Vec::new(),
            };
        }
        Err(ScanError::Io(e)) => {
            return GuardrailStatusView {
                guardrail: guardrail.clone(),
                freshness: GuardrailFreshness::Stale,
                stale_reason: Some(format!("无法访问锚点路径: {}", e)),
                missing_symbols: Vec::new(),
            };
        }
    };

    // Non-code / directory / asset-spec guardrails with empty `symbols` only require path existence
    if guardrail.symbols.is_empty() {
        return GuardrailStatusView {
            guardrail: guardrail.clone(),
            freshness: GuardrailFreshness::Fresh,
            stale_reason: None,
            missing_symbols: Vec::new(),
        };
    }

    let meta = match fs::metadata(&canonical) {
        Ok(m) => m,
        Err(e) => {
            return GuardrailStatusView {
                guardrail: guardrail.clone(),
                freshness: GuardrailFreshness::Stale,
                stale_reason: Some(format!("读取锚点元数据失败: {}", e)),
                missing_symbols: Vec::new(),
            };
        }
    };

    if !meta.is_file() {
        return GuardrailStatusView {
            guardrail: guardrail.clone(),
            freshness: GuardrailFreshness::Stale,
            stale_reason: Some("锚点为目录但声明了代码符号，请清空 symbols 或改为具体文件路径".to_string()),
            missing_symbols: guardrail.symbols.clone(),
        };
    }

    let text = match read_text_file_for_symbol_check_raw(&canonical) {
        Ok(t) => t,
        Err(SymbolFileReadError::Open(e)) => {
            return GuardrailStatusView {
                guardrail: guardrail.clone(),
                freshness: GuardrailFreshness::Stale,
                stale_reason: Some(format!("打开锚点文件失败: {}", e)),
                missing_symbols: Vec::new(),
            };
        }
        Err(SymbolFileReadError::Read(e)) => {
            return GuardrailStatusView {
                guardrail: guardrail.clone(),
                freshness: GuardrailFreshness::Stale,
                stale_reason: Some(format!("读取锚点文件失败: {}", e)),
                missing_symbols: Vec::new(),
            };
        }
        Err(SymbolFileReadError::Binary) => {
            return GuardrailStatusView {
                guardrail: guardrail.clone(),
                freshness: GuardrailFreshness::Stale,
                stale_reason: Some("锚点文件为二进制文件，无法校验文本符号".to_string()),
                missing_symbols: guardrail.symbols.clone(),
            };
        }
    };
    let missing: Vec<String> = guardrail
        .symbols
        .iter()
        .filter(|sym| !symbol_exists_in_source(&norm, &text, sym))
        .cloned()
        .collect();

    if missing.is_empty() {
        GuardrailStatusView {
            guardrail: guardrail.clone(),
            freshness: GuardrailFreshness::Fresh,
            stale_reason: None,
            missing_symbols: Vec::new(),
        }
    } else {
        GuardrailStatusView {
            guardrail: guardrail.clone(),
            freshness: GuardrailFreshness::Stale,
            stale_reason: Some(format!("缺失符号: {}", missing.join(", "))),
            missing_symbols: missing,
        }
    }
}

/// Format one guardrail into a single ultra-compact guardrail card line.
pub fn format_guardrail_line(view: &GuardrailStatusView) -> String {
    format_guardrail_line_with_locale(view, true)
}

fn format_en_io_reason(prefix: &str, detail: &str) -> String {
    let trimmed = detail.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)) {
        prefix.to_string()
    } else {
        format!("{}: {}", prefix, trimmed)
    }
}

fn localize_stale_reason_en(view: &GuardrailStatusView) -> String {
    match view.stale_reason.as_deref() {
        Some("项目根目录不存在") => "Project root missing".to_string(),
        Some("锚点路径越界或指向项目根目录之外") => {
            "Anchor path escapes project root".to_string()
        }
        Some(r) if r.starts_with("无效锚点路径:") => {
            format_en_io_reason("Invalid anchor path", r.trim_start_matches("无效锚点路径:"))
        }
        Some(r) if r.starts_with("锚点路径不存在:") => {
            format!(
                "Anchor path missing: {}",
                r.trim_start_matches("锚点路径不存在:").trim()
            )
        }
        Some(r) if r.starts_with("无法访问锚点路径:") => format_en_io_reason(
            "Cannot access anchor path",
            r.trim_start_matches("无法访问锚点路径:"),
        ),
        Some(r) if r.starts_with("读取锚点元数据失败:") => format_en_io_reason(
            "Failed to read anchor metadata",
            r.trim_start_matches("读取锚点元数据失败:"),
        ),
        Some(r) if r.starts_with("锚点为目录但声明了代码符号") => {
            "Anchor is a directory but declares symbols".to_string()
        }
        Some(r) if r.starts_with("打开锚点文件失败:") => format_en_io_reason(
            "Failed to open anchor file",
            r.trim_start_matches("打开锚点文件失败:"),
        ),
        Some(r) if r.starts_with("读取锚点文件失败:") => format_en_io_reason(
            "Failed to read anchor file",
            r.trim_start_matches("读取锚点文件失败:"),
        ),
        Some(r) if r.starts_with("锚点文件为二进制文件") => {
            "Anchor file is binary; cannot verify symbols".to_string()
        }
        Some(r) if r.starts_with("缺失符号:") || r.starts_with("缺失符号：") => {
            format!(
                "Missing symbols: {}",
                r.trim_start_matches("缺失符号:")
                    .trim_start_matches("缺失符号：")
                    .trim()
            )
        }
        Some(r) if !r.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)) => r.to_string(),
        _ if !view.missing_symbols.is_empty() => {
            format!("Missing symbols: {}", view.missing_symbols.join(", "))
        }
        _ => "Needs verification".to_string(),
    }
}

/// Locale-aware variant of `format_guardrail_line`.
pub fn format_guardrail_line_with_locale(view: &GuardrailStatusView, zh: bool) -> String {
    let g = &view.guardrail;
    let sym_suffix = if g.symbols.is_empty() {
        String::new()
    } else {
        format!("#{}", g.symbols.join(","))
    };
    let clean_anti = g
        .anti_pattern
        .trim()
        .trim_start_matches('⛔')
        .trim_start_matches([':', '：', ' ']);
    let status_prefix = if view.freshness == GuardrailFreshness::Stale {
        let reason = if zh {
            view.stale_reason.as_deref().unwrap_or("需校验").to_string()
        } else {
            localize_stale_reason_en(view)
        };
        format!("[STALE: {}] ", reason)
    } else {
        String::new()
    };
    if zh {
        format!(
            "- {}{}{sym}：{}，⛔{}",
            status_prefix,
            g.path,
            g.title.trim(),
            clean_anti,
            sym = sym_suffix
        )
    } else {
        format!(
            "- {}{}{sym}: {}, ⛔ {}",
            status_prefix,
            g.path,
            g.title.trim(),
            clean_anti,
            sym = sym_suffix
        )
    }
}

/// Format an evaluated list of guardrails into a ready-to-inject compact guardrail card.
pub fn format_guardrails_card(
    project_name: &str,
    views: &[GuardrailStatusView],
    total_count: usize,
) -> String {
    format_guardrails_card_with_locale(project_name, views, total_count, true)
}

/// Locale-aware variant of `format_guardrails_card`.
pub fn format_guardrails_card_with_locale(
    project_name: &str,
    views: &[GuardrailStatusView],
    total_count: usize,
    zh: bool,
) -> String {
    if views.is_empty() {
        return String::new();
    }
    let stale_count = views
        .iter()
        .filter(|v| v.freshness == GuardrailFreshness::Stale)
        .count();

    let mut lines = Vec::with_capacity(views.len() + 2);
    if zh {
        let count_badge = if views.len() == total_count {
            format!("{}条", total_count)
        } else {
            format!("命中{}/共{}条", views.len(), total_count)
        };
        let status_badge = if stale_count == 0 {
            "·fresh".to_string()
        } else {
            format!("·含{}条STALE", stale_count)
        };
        lines.push(format!(
            "[{} 核心架构护栏 ({}{})] 固化区严守红线禁降级，未保护探索区可大胆重构不叠补丁：",
            project_name, count_badge, status_badge
        ));
    } else {
        let count_badge = if views.len() == total_count {
            format!("{}", total_count)
        } else {
            format!("{}/{}", views.len(), total_count)
        };
        let status_badge = if stale_count == 0 {
            " · fresh".to_string()
        } else {
            format!(" · {} STALE", stale_count)
        };
        lines.push(format!(
            "[{} Core Architecture Guardrails ({}{})] Strictly honor locked guardrails (no downgrades/bypasses); refactor unprotected exploration areas freely:",
            project_name, count_badge, status_badge
        ));
    }
    for v in views {
        lines.push(format_guardrail_line_with_locale(v, zh));
    }
    if views.len() < total_count {
        if zh {
            lines.push(format!(
                "（另有 {} 条其他作用域护栏，按需调用 guardrail(action=\"list\") 查看）",
                total_count - views.len()
            ));
        } else {
            lines.push(format!(
                "({} more guardrails in other scopes; call guardrail(action=\"list\") as needed)",
                total_count - views.len()
            ));
        }
    }
    lines.join("\n")
}

/// Evaluate all (or scope/keyword-filtered) guardrails for a project with zero-token freshness checks.
pub fn evaluate_project_guardrails(
    project: &Project,
    scope: Option<&str>,
    keyword: Option<&str>,
) -> GuardrailsEvaluation {
    let total_count = project.arch_guardrails.len();
    let mut views: Vec<GuardrailStatusView> = project
        .arch_guardrails
        .iter()
        .filter(|g| guardrail_matches_scope(g, scope) && guardrail_matches_keyword(g, keyword))
        .map(|g| evaluate_guardrail(project, g))
        .collect();

    // Deterministic order: global guardrails first, then scoped by scope/path/id
    views.sort_by(|a, b| {
        let a_scoped = a.guardrail.scope.is_some();
        let b_scoped = b.guardrail.scope.is_some();
        a_scoped
            .cmp(&b_scoped)
            .then_with(|| a.guardrail.scope.cmp(&b.guardrail.scope))
            .then_with(|| a.guardrail.path.cmp(&b.guardrail.path))
            .then_with(|| a.guardrail.id.cmp(&b.guardrail.id))
    });

    let matched_count = views.len();
    let stale_count = views
        .iter()
        .filter(|v| v.freshness == GuardrailFreshness::Stale)
        .count();
    let expired_count = stale_count;
    let zh = project
        .alias_language
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|l| crate::is_chinese_locale(Some(l)))
        .unwrap_or(true);
    let card_markdown =
        format_guardrails_card_with_locale(&project.name, &views, total_count, zh);

    GuardrailsEvaluation {
        project_id: project.id.clone(),
        project_name: project.name.clone(),
        total_count,
        matched_count,
        stale_count,
        expired_count,
        pending_proposal_count: 0,
        soft_limit: GUARDRAIL_SOFT_LIMIT,
        over_soft_limit: total_count > GUARDRAIL_SOFT_LIMIT,
        card_markdown,
        items: views,
        changelog: project.guardrail_changelog.clone(),
        ide_sync: project.ide_sync.clone(),
    }
}

/// Suggest top-5 replacement symbols for an anchor file during 1-click L1 collision repair.
///
/// Ranking contract:
/// 1. Detects Git workspace rename (`old_path == anchor_path`) and transparently follows the new path.
/// 2. Ranks exported symbols found in workspace Git Diff `+` lines first (`from_diff = true`).
/// 3. Fills up to 5 with file-level exported symbols (including Rust `pub use` and JS/TS `export { ... }`).
/// 4. Verifies every returned symbol via `symbol_exists_in_source` to prevent phantom suggestions.
pub fn suggest_guardrail_symbols(project: &Project, anchor_path: &str) -> GuardrailSymbolSuggestions {
    const MAX_SUGGESTIONS: usize = 5;
    let norm_anchor = normalize_rel(anchor_path);
    if norm_anchor.is_empty() || validate_rel_path(&norm_anchor).is_err() {
        return GuardrailSymbolSuggestions {
            anchor_path: norm_anchor.clone(),
            effective_path: norm_anchor,
            detected_renamed_path: None,
            file_exists: false,
            suggestions: Vec::new(),
        };
    }

    let git_snap = inspect_git_workspace(project);
    let detected_renamed_path = if git_snap.is_git_repo {
        git_snap.files.iter().find_map(|f| {
            if f.kind == GitFileKind::Renamed
                && f.old_path.as_deref().map(normalize_rel).as_deref() == Some(norm_anchor.as_str())
            {
                Some(normalize_rel(&f.path))
            } else {
                None
            }
        })
    } else {
        None
    };

    let effective_path = detected_renamed_path
        .clone()
        .unwrap_or_else(|| norm_anchor.clone());

    let abs = match resolve_node_path(project, &effective_path) {
        Ok(p) if p.is_file() => p,
        _ => {
            return GuardrailSymbolSuggestions {
                anchor_path: norm_anchor,
                effective_path,
                detected_renamed_path,
                file_exists: false,
                suggestions: Vec::new(),
            };
        }
    };

    let raw_content = match read_text_file_for_symbol_check(&abs) {
        Ok(text) => text,
        Err(_) => {
            return GuardrailSymbolSuggestions {
                anchor_path: norm_anchor,
                effective_path,
                detected_renamed_path,
                file_exists: true,
                suggestions: Vec::new(),
            };
        }
    };

    let ext = Path::new(&effective_path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    let mut suggestions: Vec<SuggestedGuardrailSymbol> = Vec::with_capacity(MAX_SUGGESTIONS);
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();

    if git_snap.is_git_repo {
        if let Ok((_, changes)) = collect_git_audit_changes(project, false, None) {
            if let Some(ch) = changes
                .iter()
                .find(|c| normalize_rel(&c.path) == effective_path)
            {
                let added_lines: Vec<String> =
                    ch.added_lines.iter().map(|(_, line)| line.clone()).collect();
                for sym in extract_exported_symbols_from_lines(&added_lines, &ext) {
                    if suggestions.len() >= MAX_SUGGESTIONS {
                        break;
                    }
                    if symbol_exists_in_source(&effective_path, &raw_content, &sym)
                        && seen.insert(sym.clone())
                    {
                        suggestions.push(SuggestedGuardrailSymbol {
                            symbol: sym,
                            from_diff: true,
                        });
                    }
                }
            }
        }
    }

    if suggestions.len() < MAX_SUGGESTIONS {
        for sym in extract_all_exported_symbols_for_ext(&effective_path, &raw_content, &ext) {
            if suggestions.len() >= MAX_SUGGESTIONS {
                break;
            }
            if seen.insert(sym.clone()) {
                suggestions.push(SuggestedGuardrailSymbol {
                    symbol: sym,
                    from_diff: false,
                });
            }
        }
    }

    GuardrailSymbolSuggestions {
        anchor_path: norm_anchor,
        effective_path,
        detected_renamed_path,
        file_exists: true,
        suggestions,
    }
}

/// Read a bounded ~12-line code preview window centered on an anchor file's first bound symbol
/// (used by the Focus Deck approval card without transferring full file buffers).
pub fn read_guardrail_code_window(
    project: &Project,
    rel_path: &str,
    symbols: &[String],
    max_lines: usize,
) -> GuardrailCodeWindow {
    let norm = normalize_rel(rel_path);
    let window_len = max_lines.clamp(4, 24);
    let abs = match resolve_node_path(project, &norm) {
        Ok(p) if p.is_file() => p,
        _ => {
            return GuardrailCodeWindow {
                path: norm,
                file_exists: false,
                total_lines: 0,
                anchor_line: 1,
                lines: Vec::new(),
            };
        }
    };
    let text = match read_text_file_for_symbol_check(&abs) {
        Ok(t) => t,
        Err(_) => {
            return GuardrailCodeWindow {
                path: norm,
                file_exists: true,
                total_lines: 0,
                anchor_line: 1,
                lines: Vec::new(),
            };
        }
    };

    let all_lines: Vec<&str> = text.lines().collect();
    let total_lines = all_lines.len();
    if total_lines == 0 {
        return GuardrailCodeWindow {
            path: norm,
            file_exists: true,
            total_lines: 0,
            anchor_line: 1,
            lines: Vec::new(),
        };
    }

    let clean_syms: Vec<&str> = symbols
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();

    let anchor_idx = if clean_syms.is_empty() {
        0
    } else {
        all_lines
            .iter()
            .position(|line| clean_syms.iter().any(|sym| symbol_exists_in_text(line, sym)))
            .unwrap_or(0)
    };

    let start_idx = anchor_idx.saturating_sub(3);
    let end_idx = (start_idx + window_len).min(total_lines);
    let adjusted_start = end_idx.saturating_sub(window_len);

    let lines = all_lines[adjusted_start..end_idx]
        .iter()
        .enumerate()
        .map(|(offset, text)| {
            let line_no = adjusted_start + offset + 1;
            let highlighted = !clean_syms.is_empty()
                && clean_syms.iter().any(|sym| symbol_exists_in_text(text, sym));
            GuardrailCodeLine {
                line_no,
                text: (*text).to_string(),
                highlighted,
            }
        })
        .collect();

    GuardrailCodeWindow {
        path: norm,
        file_exists: true,
        total_lines,
        anchor_line: anchor_idx + 1,
        lines,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::GuardrailOrigin;
    use std::collections::HashMap;
    use uuid::Uuid;

    fn sample_project(root: &std::path::Path, guardrails: Vec<ArchGuardrail>) -> Project {
        Project {
            id: "demo".to_string(),
            name: "Demo".to_string(),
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
            arch_guardrails: guardrails,
            causal_veins: vec![],
            guardrail_changelog: vec![],
            ide_sync: Default::default(),
            alias_language: None,
            git_sync_enabled: false,
        }
    }

    fn mk_guardrail(id: &str, path: &str, symbols: Vec<&str>, scope: Option<&str>) -> ArchGuardrail {
        ArchGuardrail {
            id: id.to_string(),
            title: "测试能力".to_string(),
            why_it_matters: "否则会踩坑".to_string(),
            path: path.to_string(),
            symbols: symbols.into_iter().map(String::from).collect(),
            scope: scope.map(String::from),
            when_to_use: "画布连线".to_string(),
            anti_pattern: "禁手写贝塞尔".to_string(),
            forbidden_patterns: vec![],
            origin: GuardrailOrigin::AiDiscovered,
            supersedes: vec![],
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        }
    }

    #[test]
    fn symbol_matching_respects_identifier_boundaries_and_non_ascii() {
        let code = "export function api() {}\nconst capital = 1;\n## 视觉规范\n";
        assert!(symbol_exists_in_text(code, "api"));
        assert!(!symbol_exists_in_text("const capital = 1;", "api"));
        assert!(symbol_exists_in_text(code, "视觉规范"));
        assert!(!symbol_exists_in_text(code, "不存在的标题"));
    }

    #[test]
    fn evaluates_fresh_stale_directory_and_scope_routing() {
        let tmp = std::env::temp_dir().join(format!("ambervein_gr_{}", Uuid::new_v4()));
        fs::create_dir_all(tmp.join("games/01_dice/src")).unwrap();
        fs::create_dir_all(tmp.join("archive")).unwrap();
        fs::write(
            tmp.join("games/01_dice/src/engine.js"),
            "function previewStrike() { return 1; }\nfunction invertPieceValue(v) { return v; }\n",
        )
        .unwrap();

        let g_fresh = mk_guardrail(
            "gr-1",
            "games/01_dice/src/engine.js",
            vec!["previewStrike", "invertPieceValue"],
            Some("games/01_dice"),
        );
        let g_stale_sym = mk_guardrail(
            "gr-2",
            "games/01_dice/src/engine.js",
            vec!["previewStrike", "deletedHelper"],
            Some("games/01_dice"),
        );
        let g_dir_global = mk_guardrail("gr-3", "archive", vec![], None);
        let g_other_scope = mk_guardrail(
            "gr-4",
            "games/02_other/missing.js",
            vec!["foo"],
            Some("games/02_other"),
        );

        let proj = sample_project(&tmp, vec![g_fresh, g_stale_sym, g_dir_global, g_other_scope]);

        // Scoped to games/01_dice/src/engine.js -> pulls global (gr-3) + 01_dice (gr-1, gr-2), excludes 02_other (gr-4)
        let eval = evaluate_project_guardrails(&proj, Some("games/01_dice/src/engine.js"), None);
        assert_eq!(eval.total_count, 4);
        assert_eq!(eval.matched_count, 3);
        assert_eq!(eval.stale_count, 1);

        let by_id: HashMap<&str, &GuardrailStatusView> = eval
            .items
            .iter()
            .map(|v| (v.guardrail.id.as_str(), v))
            .collect();
        assert_eq!(by_id["gr-1"].freshness, GuardrailFreshness::Fresh);
        assert_eq!(by_id["gr-3"].freshness, GuardrailFreshness::Fresh);
        assert_eq!(by_id["gr-2"].freshness, GuardrailFreshness::Stale);
        assert_eq!(by_id["gr-2"].missing_symbols, vec!["deletedHelper"]);
        assert!(eval.card_markdown.contains("[STALE: 缺失符号: deletedHelper]"));
        assert!(eval.card_markdown.contains("核心架构护栏"));
        assert!(eval.card_markdown.contains("另有 1 条其他作用域护栏"));
        assert_eq!(eval.expired_count, 1);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn symbol_exists_in_text_boundary_cases() {
        // Empty / whitespace symbol always returns true
        assert!(symbol_exists_in_text("", ""));
        assert!(symbol_exists_in_text("abc", "   "));
        // Needle longer than haystack
        assert!(!symbol_exists_in_text("ab", "abcdef"));
        // Start and end of text boundaries
        assert!(symbol_exists_in_text("api", "api"));
        assert!(symbol_exists_in_text("api()", "api"));
        assert!(symbol_exists_in_text("call(api)", "api"));
        // Adjacent identifier chars (digits, _, $) must NOT false-match
        assert!(!symbol_exists_in_text("const api2 = 1; const _api = 2; const api$ = 3;", "api"));
        // Partial match earlier in text followed by valid boundary match later
        assert!(symbol_exists_in_text("const capital = 1;\nfn api() {}", "api"));
        // Identifiers containing $ and _
        assert!(symbol_exists_in_text("const $store_v1 = {};", "$store_v1"));
        assert!(!symbol_exists_in_text("const $store_v10 = {};", "$store_v1"));
        // Non-identifier symbols (flags, dotted keys, unicode) use exact substring
        assert!(symbol_exists_in_text("cli --sync-now flag", "--sync"));
        assert!(symbol_exists_in_text("const k = entity.id;", "entity.id"));
        // Multibyte UTF-8 text before/around partial ASCII match must not panic on char boundary
        let utf8_text = "中文前缀capital测试与api调用";
        assert!(!symbol_exists_in_text("中文前缀capital测试", "api"));
        assert!(symbol_exists_in_text(utf8_text, "api"));
    }

    #[test]
    fn symbol_exists_in_source_rejects_comment_string_and_cfg_test_ghosts() {
        let rs_code = r#"
// removed_fn used to live here
/* also removed_block_fn */
pub fn active_fn() {
    let _msg = "removed_str_fn";
}
#[cfg(test)]
mod tests {
    fn test_only_fn() {}
}
"#;
        assert!(symbol_exists_in_source("src/core.rs", rs_code, "active_fn"));
        assert!(!symbol_exists_in_source("src/core.rs", rs_code, "removed_fn"));
        assert!(!symbol_exists_in_source("src/core.rs", rs_code, "removed_block_fn"));
        assert!(!symbol_exists_in_source("src/core.rs", rs_code, "removed_str_fn"));
        assert!(!symbol_exists_in_source("src/core.rs", rs_code, "test_only_fn"));

        // Non-code Markdown docs and non-identifier anchors remain untouched
        let md_doc = "## 视觉规范\nUse `--sync` with `entity.id`.\n";
        assert!(symbol_exists_in_source("docs/spec.md", md_doc, "视觉规范"));
        assert!(symbol_exists_in_source("docs/spec.md", md_doc, "--sync"));
        assert!(symbol_exists_in_source("docs/spec.md", md_doc, "entity.id"));
    }

    #[test]
    fn guardrail_matches_scope_handles_global_nested_normalized_and_sibling_prefix() {
        let global = mk_guardrail("gr-g", "src/lib.rs", vec![], None);
        let empty_scope = mk_guardrail("gr-e", "src/lib.rs", vec![], Some("  "));
        let web_scope = mk_guardrail("gr-w", "web/src/api.ts", vec![], Some("web/src"));

        // Global / empty scope always matches
        assert!(guardrail_matches_scope(&global, None));
        assert!(guardrail_matches_scope(&global, Some("crates/core/src/lib.rs")));
        assert!(guardrail_matches_scope(&empty_scope, Some("anything")));

        // None or empty target matches everything
        assert!(guardrail_matches_scope(&web_scope, None));
        assert!(guardrail_matches_scope(&web_scope, Some("")));
        assert!(guardrail_matches_scope(&web_scope, Some("///")));

        // Exact, descendant, parent, and backslash/dot-slash normalized paths match
        assert!(guardrail_matches_scope(&web_scope, Some("web/src")));
        assert!(guardrail_matches_scope(&web_scope, Some("./web\\src\\api.ts")));
        assert!(guardrail_matches_scope(&web_scope, Some("web")));

        // Sibling prefix (`web/src2` or `web2`) must NOT false-match `web/src`
        assert!(!guardrail_matches_scope(&web_scope, Some("web/src2/api.ts")));
        assert!(!guardrail_matches_scope(&web_scope, Some("web2/src/api.ts")));
        assert!(!guardrail_matches_scope(&web_scope, Some("crates/core")));
    }

    #[test]
    fn guardrail_matches_keyword_searches_all_fields_case_insensitively() {
        let mut g = mk_guardrail("gr-kw1", "crates/core/store.rs", vec!["ProjectStore"], Some("crates"));
        g.title = "Atomic Persistence".to_string();
        g.why_it_matters = "Prevents JSON corruption".to_string();
        g.when_to_use = "Storage writes".to_string();
        g.anti_pattern = "Raw std::fs::write".to_string();
        g.supersedes = vec!["gr-old99".to_string()];

        assert!(guardrail_matches_keyword(&g, None));
        assert!(guardrail_matches_keyword(&g, Some("   ")));
        for kw in [
            "GR-KW1",
            "atomic",
            "CORRUPTION",
            "store.rs",
            "storage",
            "STD::FS::WRITE",
            "CRATES",
            "projectstore",
            "GR-OLD99",
        ] {
            assert!(
                guardrail_matches_keyword(&g, Some(kw)),
                "expected keyword '{}' to match",
                kw
            );
        }
        assert!(!guardrail_matches_keyword(&g, Some("nonexistent_token")));
    }

    #[test]
    fn rust_facade_owns_submodule_is_strictly_rust_only_and_utf8_safe() {
        assert!(rust_facade_owns_submodule(
            "crates/ambervein-core/src/git_ops.rs",
            "crates/ambervein-core/src/git_ops/workspace.rs"
        ));
        assert!(rust_facade_owns_submodule(
            "crates/ambervein-core/src/store.rs",
            "crates/ambervein-core/src/store/nested/mod.rs"
        ));
        assert!(!rust_facade_owns_submodule(
            "crates/ambervein-core/src/git_ops.rs",
            "crates/ambervein-core/src/git_ops.rs"
        ));
        // Non-Rust files MUST NEVER get directory-wide exemption
        assert!(!rust_facade_owns_submodule("web/src/api.ts", "web/src/api/sub.ts"));
        assert!(!rust_facade_owns_submodule("py/auth.py", "py/auth/sub.py"));
        // Multibyte UTF-8 paths must never panic
        assert!(!rust_facade_owns_submodule("docs/核.c", "docs/核/a.rs"));
    }

    #[test]
    fn evaluate_guardrail_handles_invalid_paths_dirs_binary_and_non_utf8_files() {
        let tmp = std::env::temp_dir().join(format!("ambervein_gr_eval_{}", Uuid::new_v4()));
        fs::create_dir_all(tmp.join("src")).unwrap();
        fs::write(tmp.join("src/bin.dat"), b"\x89PNG\r\n\x1a\n\x00\x00\x00IHDRpub fn hidden()").unwrap();
        fs::write(tmp.join("src/latin1.txt"), b"header \xff\xfe pub fn valid_sym() {}\n").unwrap();

        let proj = sample_project(&tmp, vec![]);

        // 1. Invalid / traversal / empty paths -> Stale
        for bad in ["", "../outside.rs", "/etc/passwd", "C:\\Windows\\win.ini"] {
            let g = mk_guardrail("gr-bad", bad, vec![], None);
            let view = evaluate_guardrail(&proj, &g);
            assert_eq!(view.freshness, GuardrailFreshness::Stale, "bad path '{}'", bad);
            assert!(view.stale_reason.as_deref().unwrap().contains("无效锚点路径"));
        }

        // 2. Missing anchor file -> Stale
        let g_missing = mk_guardrail("gr-miss", "src/does_not_exist.rs", vec!["foo"], None);
        let v_missing = evaluate_guardrail(&proj, &g_missing);
        assert_eq!(v_missing.freshness, GuardrailFreshness::Stale);
        assert!(v_missing.stale_reason.as_deref().unwrap().contains("不存在"));

        // 3. Directory with empty symbols -> Fresh; directory with non-empty symbols -> Stale
        let g_dir_ok = mk_guardrail("gr-dir-ok", "src", vec![], None);
        assert_eq!(evaluate_guardrail(&proj, &g_dir_ok).freshness, GuardrailFreshness::Fresh);

        let g_dir_syms = mk_guardrail("gr-dir-sym", "src", vec!["foo", "bar"], None);
        let v_dir_syms = evaluate_guardrail(&proj, &g_dir_syms);
        assert_eq!(v_dir_syms.freshness, GuardrailFreshness::Stale);
        assert_eq!(v_dir_syms.missing_symbols, vec!["foo", "bar"]);

        // 4. Binary file with NUL byte -> Stale (cannot scan symbols)
        let g_bin = mk_guardrail("gr-bin", "src/bin.dat", vec!["hidden"], None);
        let v_bin = evaluate_guardrail(&proj, &g_bin);
        assert_eq!(v_bin.freshness, GuardrailFreshness::Stale);
        assert!(v_bin.stale_reason.as_deref().unwrap().contains("二进制"));
        assert_eq!(v_bin.missing_symbols, vec!["hidden"]);

        // 5. Non-UTF8 text without NUL bytes -> lossy read still verifies ASCII symbols
        let g_latin = mk_guardrail("gr-latin", "src/latin1.txt", vec!["valid_sym"], None);
        assert_eq!(evaluate_guardrail(&proj, &g_latin).freshness, GuardrailFreshness::Fresh);

        // 6. Missing project root -> Stale
        let missing_root = tmp.join("no_such_root");
        let proj_missing_root = sample_project(&missing_root, vec![]);
        let v_root = evaluate_guardrail(&proj_missing_root, &g_dir_ok);
        assert_eq!(v_root.freshness, GuardrailFreshness::Stale);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn format_card_stale_badges_anti_pattern_strip_sorting_and_soft_limit() {
        let tmp = std::env::temp_dir().join(format!("ambervein_gr_fmt_{}", Uuid::new_v4()));
        fs::create_dir_all(tmp.join("src")).unwrap();
        fs::write(tmp.join("src/ok.rs"), "pub fn ok_sym() {}\n").unwrap();

        // Empty views -> empty card
        assert_eq!(format_guardrails_card("Demo", &[], 0), "");

        // Test anti_pattern leading `⛔：` strip
        let mut g_ok = mk_guardrail("gr-a", "src/ok.rs", vec!["ok_sym"], None);
        g_ok.anti_pattern = "⛔： 不要裸写".to_string();
        let line_ok = format_guardrail_line(&GuardrailStatusView {
            guardrail: g_ok.clone(),
            freshness: GuardrailFreshness::Fresh,
            stale_reason: None,
            missing_symbols: vec![],
        });
        assert!(line_ok.contains("⛔不要裸写"));
        assert!(!line_ok.contains("⛔⛔"));

        let g_stale = mk_guardrail("gr-b", "src/missing.rs", vec!["gone"], Some("src"));

        let proj = sample_project(&tmp, vec![g_stale, g_ok]);
        let eval = evaluate_project_guardrails(&proj, None, None);
        // Global guardrail (`gr-a`, scope=None) sorts before scoped guardrail (`gr-b`, scope=Some("src"))
        assert_eq!(eval.items[0].guardrail.id, "gr-a");
        assert_eq!(eval.items[1].guardrail.id, "gr-b");
        assert_eq!(eval.stale_count, 1);
        assert_eq!(eval.expired_count, 1);
        assert!(eval.card_markdown.contains("含1条STALE"));
        assert!(!eval.over_soft_limit);

        // Soft limit boundary: GUARDRAIL_SOFT_LIMIT + 1 triggers over_soft_limit
        let many: Vec<ArchGuardrail> = (0..=GUARDRAIL_SOFT_LIMIT)
            .map(|i| mk_guardrail(&format!("gr-{:02}", i), "src/ok.rs", vec![], None))
            .collect();
        let proj_over = sample_project(&tmp, many);
        let eval_over = evaluate_project_guardrails(&proj_over, None, None);
        assert!(eval_over.over_soft_limit);
        assert_eq!(eval_over.total_count, GUARDRAIL_SOFT_LIMIT + 1);

        // Explicit English alias_language produces a pure-English card with localized STALE reasons
        let mut proj_en = sample_project(
            &tmp,
            vec![
                mk_guardrail("gr-en-1", "src/ok.rs", vec!["ok_sym"], None),
                mk_guardrail("gr-en-2", "src/missing.rs", vec!["gone"], Some("src")),
                mk_guardrail("gr-en-3", "src/ok.rs", vec!["missing_fn"], Some("src")),
            ],
        );
        proj_en.alias_language = Some("en".to_string());
        proj_en.arch_guardrails[0].title = "Engine Gateway".to_string();
        proj_en.arch_guardrails[0].anti_pattern = "Do not bypass ok_sym".to_string();
        proj_en.arch_guardrails[1].title = "Removed Module".to_string();
        proj_en.arch_guardrails[1].anti_pattern = "Do not import missing".to_string();
        proj_en.arch_guardrails[2].title = "Missing Export".to_string();
        proj_en.arch_guardrails[2].anti_pattern = "Keep missing_fn exported".to_string();
        let eval_en = evaluate_project_guardrails(&proj_en, None, None);
        assert!(eval_en
            .card_markdown
            .contains("Core Architecture Guardrails (3 · 2 STALE)"));
        assert!(eval_en
            .card_markdown
            .contains("[STALE: Anchor path missing: src/missing.rs]"));
        assert!(eval_en
            .card_markdown
            .contains("[STALE: Missing symbols: missing_fn]"));
        assert!(!eval_en
            .card_markdown
            .chars()
            .any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)));

        // Cover invalid-path, path-escape, CJK Windows OS error sanitization, and blank alias_language fallback
        let invalid_view = GuardrailStatusView {
            guardrail: mk_guardrail("gr-inv", "../outside.rs", vec![], None),
            freshness: GuardrailFreshness::Stale,
            stale_reason: Some("无效锚点路径: path traversal not allowed".to_string()),
            missing_symbols: vec![],
        };
        assert_eq!(
            localize_stale_reason_en(&invalid_view),
            "Invalid anchor path: path traversal not allowed"
        );
        let escape_view = GuardrailStatusView {
            guardrail: mk_guardrail("gr-esc", "src/link.rs", vec![], None),
            freshness: GuardrailFreshness::Stale,
            stale_reason: Some("锚点路径越界或指向项目根目录之外".to_string()),
            missing_symbols: vec![],
        };
        assert_eq!(
            localize_stale_reason_en(&escape_view),
            "Anchor path escapes project root"
        );
        let cjk_os_err_view = GuardrailStatusView {
            guardrail: mk_guardrail("gr-io", "src/locked.rs", vec![], None),
            freshness: GuardrailFreshness::Stale,
            stale_reason: Some("打开锚点文件失败: 系统找不到指定的文件。 (os error 2)".to_string()),
            missing_symbols: vec![],
        };
        assert_eq!(
            localize_stale_reason_en(&cjk_os_err_view),
            "Failed to open anchor file"
        );

        let mut proj_blank_lang = sample_project(
            &tmp,
            vec![mk_guardrail("gr-blank", "src/ok.rs", vec!["ok_sym"], None)],
        );
        proj_blank_lang.alias_language = Some("   ".to_string());
        let eval_blank = evaluate_project_guardrails(&proj_blank_lang, None, None);
        assert!(eval_blank.card_markdown.contains("核心架构护栏"));

        let _ = fs::remove_dir_all(&tmp);
    }
}
