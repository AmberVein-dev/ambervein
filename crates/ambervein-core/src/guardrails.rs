use crate::models::{
    ArchGuardrail, GuardrailFreshness, GuardrailRetireKind, GuardrailStatusView,
    GuardrailsEvaluation, Project, GUARDRAIL_SOFT_LIMIT,
};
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
        || guardrail.retire_proposal.as_ref().is_some_and(|p| {
            contains(&p.reason)
                || p.target_path.as_deref().is_some_and(contains)
                || p.replaced_by.as_deref().is_some_and(contains)
        })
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
        .filter(|sym| !symbol_exists_in_text(&text, sym))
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
    let mut prefixes = Vec::new();
    if view.freshness == GuardrailFreshness::Stale {
        let reason = view.stale_reason.as_deref().unwrap_or("需校验");
        prefixes.push(format!("[STALE: {}]", reason));
    }
    if let Some(prop) = &g.retire_proposal {
        let dest = match prop.kind {
            GuardrailRetireKind::Migrated => {
                let mut parts = Vec::new();
                if let Some(tp) = prop.target_path.as_deref() {
                    parts.push(format!("→ {}", tp));
                }
                if let Some(rb) = prop.replaced_by.as_deref() {
                    parts.push(format!("by {}", rb));
                }
                if parts.is_empty() {
                    "migrated".to_string()
                } else {
                    format!("migrated {}", parts.join(" "))
                }
            }
            GuardrailRetireKind::Removed => "removed".to_string(),
        };
        prefixes.push(format!("[RETIRE({}): {}]", dest, prop.reason.trim()));
    }
    let status_prefix = if prefixes.is_empty() {
        String::new()
    } else {
        format!("{} ", prefixes.join(" "))
    };
    format!(
        "- {}{}{sym}：{}，⛔{}",
        status_prefix,
        g.path,
        g.title.trim(),
        clean_anti,
        sym = sym_suffix
    )
}

/// Format an evaluated list of guardrails into a ready-to-inject compact guardrail card.
pub fn format_guardrails_card(
    project_name: &str,
    views: &[GuardrailStatusView],
    total_count: usize,
) -> String {
    if views.is_empty() {
        return String::new();
    }
    let stale_count = views
        .iter()
        .filter(|v| v.freshness == GuardrailFreshness::Stale)
        .count();
    let retire_pending_count = views
        .iter()
        .filter(|v| v.guardrail.retire_proposal.is_some())
        .count();
    let count_badge = if views.len() == total_count {
        format!("{}条", total_count)
    } else {
        format!("命中{}/共{}条", views.len(), total_count)
    };
    let status_badge = match (stale_count, retire_pending_count) {
        (0, 0) => "·fresh".to_string(),
        (s, 0) => format!("·含{}条STALE", s),
        (0, r) => format!("·含{}条待退役", r),
        (s, r) => format!("·含{}条STALE/{}条待退役", s, r),
    };

    let mut lines = Vec::with_capacity(views.len() + 2);
    lines.push(format!(
        "[{} 核心架构护栏 ({}{})] 动手前先核对，禁止降级重写：",
        project_name, count_badge, status_badge
    ));
    for v in views {
        lines.push(format_guardrail_line(v));
    }
    if views.len() < total_count {
        lines.push(format!(
            "（另有 {} 条其他作用域护栏，按需调用 manage_guardrails(action=\"list\") 查看）",
            total_count - views.len()
        ));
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
    let retire_pending_count = views
        .iter()
        .filter(|v| v.guardrail.retire_proposal.is_some())
        .count();
    let expired_count = views
        .iter()
        .filter(|v| v.freshness == GuardrailFreshness::Stale || v.guardrail.retire_proposal.is_some())
        .count();
    let card_markdown = format_guardrails_card(&project.name, &views, total_count);

    GuardrailsEvaluation {
        project_id: project.id.clone(),
        project_name: project.name.clone(),
        total_count,
        matched_count,
        stale_count,
        retire_pending_count,
        expired_count,
        soft_limit: GUARDRAIL_SOFT_LIMIT,
        over_soft_limit: total_count > GUARDRAIL_SOFT_LIMIT,
        card_markdown,
        items: views,
        changelog: project.guardrail_changelog.clone(),
        ide_sync: project.ide_sync.clone(),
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
            retire_proposal: None,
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
        assert_eq!(eval.retire_pending_count, 0);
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
        use crate::models::GuardrailRetireProposal;

        let mut g = mk_guardrail("gr-kw1", "crates/core/store.rs", vec!["ProjectStore"], Some("crates"));
        g.title = "Atomic Persistence".to_string();
        g.why_it_matters = "Prevents JSON corruption".to_string();
        g.when_to_use = "Storage writes".to_string();
        g.anti_pattern = "Raw std::fs::write".to_string();
        g.supersedes = vec!["gr-old99".to_string()];
        g.retire_proposal = Some(GuardrailRetireProposal {
            kind: GuardrailRetireKind::Migrated,
            target_path: Some("crates/core/v2_store.rs".to_string()),
            replaced_by: Some("gr-new42".to_string()),
            reason: "Consolidated engine".to_string(),
            proposed_at: "2026-01-01T00:00:00Z".to_string(),
        });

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
            "consolidated",
            "v2_store",
            "gr-new42",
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
    fn format_card_retire_badges_anti_pattern_strip_sorting_and_soft_limit() {
        use crate::models::GuardrailRetireProposal;

        let tmp = std::env::temp_dir().join(format!("ambervein_gr_fmt_{}", Uuid::new_v4()));
        fs::create_dir_all(tmp.join("src")).unwrap();
        fs::write(tmp.join("src/ok.rs"), "pub fn ok_sym() {}\n").unwrap();

        // Empty views -> empty card
        assert_eq!(format_guardrails_card("Demo", &[], 0), "");

        // Test anti_pattern leading `⛔：` strip and all retire_proposal variants
        let mut g_mig_both = mk_guardrail("gr-a", "src/ok.rs", vec!["ok_sym"], None);
        g_mig_both.anti_pattern = "⛔： 不要裸写".to_string();
        g_mig_both.retire_proposal = Some(GuardrailRetireProposal {
            kind: GuardrailRetireKind::Migrated,
            target_path: Some("src/v2.rs".to_string()),
            replaced_by: Some("gr-v2".to_string()),
            reason: "Moved to v2".to_string(),
            proposed_at: "2026-01-01T00:00:00Z".to_string(),
        });
        let line_both = format_guardrail_line(&GuardrailStatusView {
            guardrail: g_mig_both.clone(),
            freshness: GuardrailFreshness::Fresh,
            stale_reason: None,
            missing_symbols: vec![],
        });
        assert!(line_both.contains("[RETIRE(migrated → src/v2.rs by gr-v2): Moved to v2]"));
        assert!(line_both.contains("⛔不要裸写"));
        assert!(!line_both.contains("⛔⛔"));

        let mut g_rem_stale = mk_guardrail("gr-b", "src/missing.rs", vec!["gone"], Some("src"));
        g_rem_stale.retire_proposal = Some(GuardrailRetireProposal {
            kind: GuardrailRetireKind::Removed,
            target_path: None,
            replaced_by: None,
            reason: "Dropped feature".to_string(),
            proposed_at: "2026-01-01T00:00:00Z".to_string(),
        });

        let proj = sample_project(&tmp, vec![g_rem_stale, g_mig_both]);
        let eval = evaluate_project_guardrails(&proj, None, None);
        // Global guardrail (`gr-a`, scope=None) sorts before scoped guardrail (`gr-b`, scope=Some("src"))
        assert_eq!(eval.items[0].guardrail.id, "gr-a");
        assert_eq!(eval.items[1].guardrail.id, "gr-b");
        assert_eq!(eval.stale_count, 1);
        assert_eq!(eval.retire_pending_count, 2);
        // Union: both items are retiring (and gr-b is also stale) -> expired_count == 2 (not 3!)
        assert_eq!(eval.expired_count, 2);
        assert!(eval.card_markdown.contains("含1条STALE/2条待退役"));
        assert!(!eval.over_soft_limit);

        // Soft limit boundary: GUARDRAIL_SOFT_LIMIT + 1 triggers over_soft_limit
        let many: Vec<ArchGuardrail> = (0..=GUARDRAIL_SOFT_LIMIT)
            .map(|i| mk_guardrail(&format!("gr-{:02}", i), "src/ok.rs", vec![], None))
            .collect();
        let proj_over = sample_project(&tmp, many);
        let eval_over = evaluate_project_guardrails(&proj_over, None, None);
        assert!(eval_over.over_soft_limit);
        assert_eq!(eval_over.total_count, GUARDRAIL_SOFT_LIMIT + 1);

        let _ = fs::remove_dir_all(&tmp);
    }
}
