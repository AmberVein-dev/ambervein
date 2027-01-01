//! Minimal read-only `doctor` (`<= 150 LOC` production): 0 disk writes, 0 git calls,
//! <= 3 deterministic facts, 5 canonical token budget checks, and physical `advisories` rail.
use crate::aliases::is_chinese_locale;
use crate::guardrails::rust_facade_owns_submodule;
use crate::guardrails_compiler::format_compiled_logic_line;
use crate::models::{
    ArchGuardrail, CausalVeinNode, CausalVeinsEvaluation, DoctorFactItem, DoctorFactKind,
    DoctorTokenBudgetReport, GuardrailFreshness, GuardrailOrigin, GuardrailsEvaluation,
    HygieneCategory, HygieneIssue, HygieneSeverity, NodeLink, Project, TokenBudgetCheck, VeinFreshness,
};
use crate::neural::{neural_path_key, read_hist_cache_with_swr_for_root, read_wt_cache_for_root, NODE_KIND_PROD};
use crate::runtime_paths::estimate_tokens_canonical;
use crate::scanner::{normalize_rel, rel_is_within, resolve_node_path, validate_rel_path};
use crate::veins::{collect_vein_covered_pairs, format_vein_detail_card, path_key};
use std::{collections::{BTreeSet, HashMap, HashSet}, fs::File, io::Read, path::Path};

pub const DOCTOR_BUDGET_TOTAL_TOK: usize = 4_000;
pub const DOCTOR_BUDGET_VEIN_TOK: usize = 1_500;
pub const DOCTOR_BUDGET_LINK_TOK: usize = 1_000;
pub const DOCTOR_BUDGET_GUARDRAIL_TOK: usize = 1_500;
pub const DOCTOR_MAX_FACTS: usize = 3;
pub const DOCTOR_BLOATED_FILE_LINES: usize = 1_000;
const MAX_LINE_SCAN_BYTES: usize = 4 * 1024 * 1024;

pub struct DoctorLiteOutput {
    pub doctor_facts: Vec<DoctorFactItem>,
    pub token_budget: DoctorTokenBudgetReport,
    pub advisories: Vec<HygieneIssue>,
}
fn adv(category: HygieneCategory, path: String, label: Option<String>, reason: String) -> HygieneIssue {
    HygieneIssue { category, severity: HygieneSeverity::Advisory, path, label, reason, auto_cleanable: false, recommended_action: None }
}
fn is_channel_rule(g: &ArchGuardrail) -> bool {
    let hay = format!("{} {} {}", g.title, g.anti_pattern, g.why_it_matters).to_lowercase();
    ["channel", "wrapper", "only entry", "single entry", "command::new", "fetch(", "window.confirm",
     "通道", "唯一入口", "禁裸调", "禁裸起", "禁直调"].iter().any(|k| hay.contains(k))
}
fn exceeds_line_cap(project: &Project, rel_path: &str, cap: usize) -> bool {
    let Some(abs) = validate_rel_path(rel_path).ok().and_then(|v| resolve_node_path(project, &v).ok()) else { return false };
    let Ok(mut f) = File::open(&abs) else { return false };
    let (mut buf, mut total, mut lines, mut first, mut last_nl) = ([0u8; 8192], 0usize, 0usize, true, true);
    while total < MAX_LINE_SCAN_BYTES {
        let Ok(n) = f.read(&mut buf) else { return false };
        if n == 0 { break; }
        let chunk = &buf[..n.min(MAX_LINE_SCAN_BYTES - total)];
        if first && chunk.contains(&0) { return false; }
        first = false; total += chunk.len();
        lines += chunk.iter().filter(|&&b| b == b'\n').count();
        last_nl = *chunk.last().unwrap_or(&b'\n') == b'\n';
        if lines > cap { return true; }
    }
    lines + usize::from(total > 0 && !last_nl) > cap
}
fn evaluate_token_budget(project: &Project, gr_card: &str, vein_eval: &CausalVeinsEvaluation, fresh_links: &[NodeLink]) -> DoctorTokenBudgetReport {
    let gr_tok = estimate_tokens_canonical(gr_card);
    let (mut vein_lines, mut covered): (Vec<&str>, HashSet<(String, String)>) = (Vec::new(), HashSet::new());
    for it in vein_eval.items.iter().filter(|it| it.vein.pin_to_ide_rules) {
        if let Some(l) = it.l1_line.as_deref() { vein_lines.push(l); covered.extend(collect_vein_covered_pairs(&it.vein)); }
    }
    let vein_tok = estimate_tokens_canonical(&vein_lines.join("\n"));
    let link_l1 = fresh_links.iter()
        .filter(|l| vein_lines.is_empty() || !covered.contains(&(path_key(&l.from_path), path_key(&l.to_path))))
        .map(|l| format_compiled_logic_line(project, l)).collect::<Vec<_>>().join("\n");
    let link_tok = estimate_tokens_canonical(&link_l1);
    let max_vein_tok = project.causal_veins.iter().map(|v| estimate_tokens_canonical(&format_vein_detail_card(project, v))).max().unwrap_or(0);
    let checks: Vec<TokenBudgetCheck> = [
        ("total_ide_context", gr_tok + vein_tok + link_tok, DOCTOR_BUDGET_TOTAL_TOK),
        ("vein_l1_bucket", vein_tok, DOCTOR_BUDGET_VEIN_TOK),
        ("link_l1_bucket", link_tok, DOCTOR_BUDGET_LINK_TOK),
        ("guardrail_l1_bucket", gr_tok, DOCTOR_BUDGET_GUARDRAIL_TOK),
        ("max_single_vein_card", max_vein_tok, DOCTOR_BUDGET_VEIN_TOK),
    ].into_iter().map(|(id, actual_tokens, budget_tokens)| TokenBudgetCheck {
        id: id.to_string(), actual_tokens, budget_tokens, exceeded: actual_tokens > budget_tokens,
    }).collect();
    let exceeded_count = checks.iter().filter(|c| c.exceeded).count();
    DoctorTokenBudgetReport { total_budget: DOCTOR_BUDGET_TOTAL_TOK, vein_budget: DOCTOR_BUDGET_VEIN_TOK, link_budget: DOCTOR_BUDGET_LINK_TOK, exceeded_count, checks }
}

/// Pure read-only doctor evaluation: zero disk writes, zero git calls.
pub fn evaluate_doctor_lite(project: &Project, gr_eval: &GuardrailsEvaluation, vein_eval: &CausalVeinsEvaluation, fresh_links: &[NodeLink]) -> DoctorLiteOutput {
    let zh = is_chinese_locale(project.alias_language.as_deref());
    let (mut facts, mut advisories, mut phys_stale) = (Vec::new(), Vec::new(), BTreeSet::new());
    for it in gr_eval.items.iter().filter(|it| it.freshness == GuardrailFreshness::Stale) {
        if it.missing_symbols.is_empty() { phys_stale.insert(normalize_rel(&it.guardrail.path)); } else {
            let r = if zh { format!("符号外挂待审校（Advisory/L3）：缺失 {}", it.missing_symbols.join(", ")) } else { format!("Symbol anchor drift (Advisory/L3): missing {}", it.missing_symbols.join(", ")) };
            advisories.push(adv(HygieneCategory::SymbolDriftAdvisory, it.guardrail.path.clone(), Some(format!("{} ({})", it.guardrail.title, it.guardrail.id)), r));
        }
    }
    for it in vein_eval.items.iter().filter(|it| it.freshness == VeinFreshness::Stale) {
        phys_stale.extend(it.stale_paths.iter().map(|p| normalize_rel(p)));
        if !it.stale_symbols.is_empty() {
            let r = if zh { format!("脉络符号外挂待审校（Advisory/L3）：{}", it.stale_symbols.join(", ")) } else { format!("CausalVein symbol drift (Advisory/L3): {}", it.stale_symbols.join(", ")) };
            advisories.push(adv(HygieneCategory::SymbolDriftAdvisory, it.stale_symbols.join(", "), Some(format!("{} ({})", it.vein.title, it.vein.id)), r));
        }
    }
    if !phys_stale.is_empty() {
        let (count, samples): (usize, Vec<String>) = (phys_stale.len(), phys_stale.into_iter().take(3).collect());
        let message = if zh { format!("存在 {} 处物理失效路径 [STALE]（如 {}）", count, samples.join(", ")) } else { format!("{} physically missing/hidden [STALE] anchor(s) (e.g. {})", count, samples.join(", ")) };
        facts.push(DoctorFactItem { kind: DoctorFactKind::PhysicalStale, count, sample_paths: samples, message });
    }
    let missing_l2: Vec<String> = project.arch_guardrails.iter()
        .filter(|g| g.origin == GuardrailOrigin::HumanLocked && g.forbidden_patterns.is_empty() && is_channel_rule(g))
        .map(|g| format!("{} ({})", g.path, g.id)).collect();
    if !missing_l2.is_empty() {
        let (count, samples): (usize, Vec<String>) = (missing_l2.len(), missing_l2.into_iter().take(3).collect());
        let message = if zh { format!("{} 条封装通道类固化护栏缺 L2 禁区正则（{}）", count, samples.join(", ")) } else { format!("{} channel-class locked guardrail(s) lack L2 patterns ({})", count, samples.join(", ")) };
        facts.push(DoctorFactItem { kind: DoctorFactKind::ChannelMissingL2, count, sample_paths: samples, message });
    }
    if let Some(wt) = read_wt_cache_for_root(Path::new(&project.root_path)) {
        fn walk(n: &CausalVeinNode, out: &mut Vec<String>) { let p = normalize_rel(&n.path); if !p.is_empty() { out.push(p); } for b in &n.branches { walk(b, out); } }
        let mut anchors: Vec<String> = project.arch_guardrails.iter().map(|g| normalize_rel(&g.path)).filter(|p| !p.is_empty()).collect();
        for v in &project.causal_veins {
            for n in &v.spine { walk(n, &mut anchors); }
            for cl in &v.cross_links { for raw in [&cl.from_path, &cl.to_path] { let p = normalize_rel(raw); if !p.is_empty() { anchors.push(p); } } }
        }
        let hist: HashMap<String, (u8, u8)> = read_hist_cache_with_swr_for_root(Path::new(&project.root_path))
            .map(|h| h.cache.nodes.into_iter().map(|n| (n.path_key, (n.pain_fix_90d, n.pain_revert_90d))).collect()).unwrap_or_default();
        let (mut hubs, mut hot) = (Vec::new(), Vec::new());
        for n in wt.nodes.iter().filter(|n| n.node_kind == NODE_KIND_PROD) {
            let norm = normalize_rel(n.rel_path());
            if n.degree >= 8 && !anchors.iter().any(|a| rel_is_within(&norm, a) || rust_facade_owns_submodule(a, &norm)) { hubs.push((n.degree, norm.clone())); }
            let (fix, rev) = hist.get(&neural_path_key(&norm)).copied().unwrap_or((0, 0));
            if fix >= 2 || rev >= 1 || n.degree >= 8 { hot.push((fix.saturating_add(rev), n.degree, norm)); }
        }
        hubs.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        if !hubs.is_empty() {
            let samples: Vec<String> = hubs.iter().take(3).map(|(d, p)| format!("{} (deg={})", p, d)).collect();
            let message = if zh { format!("{} 个核心生产枢纽未被护栏或脉络覆盖（{}）", hubs.len(), samples.join(", ")) } else { format!("{} uncovered core production hub(s) ({})", hubs.len(), samples.join(", ")) };
            facts.push(DoctorFactItem { kind: DoctorFactKind::UncoveredCoreHub, count: hubs.len(), sample_paths: samples, message });
        }
        hot.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)).then_with(|| a.2.cmp(&b.2)));
        for (_, _, rel) in hot.into_iter().take(8) {
            if advisories.iter().filter(|a| a.category == HygieneCategory::BloatedHotFile).count() >= 3 { break; }
            if exceeds_line_cap(project, &rel, DOCTOR_BLOATED_FILE_LINES) {
                let r = if zh { format!("高频生产文件超过 {} 行，建议择机拆分", DOCTOR_BLOATED_FILE_LINES) } else { format!("High-churn production file exceeds {} lines; consider splitting", DOCTOR_BLOATED_FILE_LINES) };
                advisories.push(adv(HygieneCategory::BloatedHotFile, rel, None, r));
            }
        }
    }
    let token_budget = evaluate_token_budget(project, &gr_eval.card_markdown, vein_eval, fresh_links);
    for c in token_budget.checks.iter().filter(|c| c.exceeded) {
        let r = if zh { format!("Token 预算 `{}` 为 {} tok，超上限 {} tok（Advisory）", c.id, c.actual_tokens, c.budget_tokens) } else { format!("Token budget `{}` is {} tok, exceeding {} tok (Advisory)", c.id, c.actual_tokens, c.budget_tokens) };
        advisories.push(adv(HygieneCategory::TokenBudgetExceeded, c.id.clone(), Some(format!("{}/{} tok", c.actual_tokens, c.budget_tokens)), r));
    }
    facts.truncate(DOCTOR_MAX_FACTS);
    DoctorLiteOutput { doctor_facts: facts, token_budget, advisories }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hygiene::audit_project_hygiene;
    use crate::models::{CausalVein, IdeSyncConfig, VeinLayout, VeinPerspective};
    use crate::neural::{write_wt_cache, NeuralWtCache, SliceNode};
    use crate::storage_lock::companion_lock_path;
    use std::collections::HashMap;
    use std::fs;
    use uuid::Uuid;

    fn mk_project(root: &Path, lang: Option<&str>) -> Project {
        Project {
            id: "doc_lite_test".to_string(),
            name: "DocLiteTest".to_string(),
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
            arch_guardrails: vec![],
            guardrail_changelog: vec![],
            causal_veins: vec![],
            ide_sync: IdeSyncConfig::default(),
            alias_language: lang.map(String::from),
            git_sync_enabled: false,
            sub_canvases: vec![],
        }
    }

    fn mk_link(id: &str, from: &str, to: &str, note: Option<String>) -> NodeLink {
        NodeLink {
            id: id.to_string(),
            from_path: from.to_string(),
            to_path: to.to_string(),
            label: "sync".to_string(),
            note,
            color: None,
            from_port: None,
            to_port: None,
            kind: None,
            flow_state: None,
            sync_watch: None,
            created_at: "2026-01-01T00:00:00Z".to_string(),
        }
    }

    #[test]
    fn doctor_lite_separates_advisories_checks_5_token_budgets_and_never_writes_disk() {
        let tmp = std::env::temp_dir().join(format!("ambervein_doclite_{}", Uuid::new_v4()));
        fs::create_dir_all(tmp.join("src")).unwrap();
        fs::write(tmp.join("src/live.rs"), "pub fn ok_fn() {}\n").unwrap();
        let bloated = (0..1050).map(|i| format!("pub const L{}: usize = {};\n", i, i)).collect::<String>();
        fs::write(tmp.join("src/hub.rs"), bloated).unwrap();
        for i in 0..7 {
            fs::write(tmp.join(format!("src/mod_{}.rs", i)), "pub fn m() {}\n").unwrap();
        }

        let mut p = mk_project(&tmp, Some("en"));
        // 1. Channel-class locked guardrail missing L2 -> Fact #2
        p.arch_guardrails.push(ArchGuardrail {
            id: "gr-chan".to_string(),
            title: "Unified Git Channel".to_string(),
            why_it_matters: "All git commands must use wrapper".to_string(),
            path: "src/live.rs".to_string(),
            symbols: vec!["ok_fn".to_string()],
            scope: None,
            when_to_use: "git".to_string(),
            anti_pattern: "Never call Command::new directly".to_string(),
            forbidden_patterns: vec![],
            origin: GuardrailOrigin::HumanLocked,
            supersedes: vec![],
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        });
        // 2. Pure semantic guardrail with "禁绕过" must NOT false-positive as ChannelMissingL2
        p.arch_guardrails.push(ArchGuardrail {
            id: "gr-sem".to_string(),
            title: "Converge Pulse State".to_string(),
            why_it_matters: "Preserve pulse throttling".to_string(),
            path: "src/mod_0.rs".to_string(),
            symbols: vec!["m".to_string()],
            scope: None,
            when_to_use: "pulse".to_string(),
            anti_pattern: "禁绕过脉冲限流全线齐闪".to_string(),
            forbidden_patterns: vec![],
            origin: GuardrailOrigin::HumanLocked,
            supersedes: vec![],
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        });
        // 3. Add 7 distinct NodeLinks with realistic <=130-char CJK notes (~200 tok each => ~1400 tok > 1000)
        // verifying truncation-aware real budget breach without false-positive single-note bloat.
        let realistic_cjk_note = "跨层契约校验说明：".repeat(14); // 126 CJK chars <= 140 cap (~189 tok)
        for i in 0..7 {
            p.node_links.push(mk_link(
                &format!("lnk-{}", i),
                "src/live.rs",
                &format!("src/mod_{}.rs", i),
                Some(realistic_cjk_note.clone()),
            ));
        }

        // Seed SWR wt cache in runtime_cache_dir and clean up both cache and lock file at test end
        let wt = NeuralWtCache {
            version: 1,
            truncated: false,
            built_at_unix: 1,
            nodes: vec![SliceNode {
                path_key: neural_path_key("src/hub.rs"),
                display_path: Some("src/hub.rs".to_string()),
                node_kind: NODE_KIND_PROD,
                degree: 12,
                pain_fix_90d: 0,
                pain_revert_90d: 0,
                last_fix_title: None,
                top_symbols: vec![],
                line_count: 1050,
                exported_symbol_count: 0,
                git_commit_count: 0,
            }],
            adj: vec![vec![]],
        };
        let wt_path = write_wt_cache(&tmp, &wt).expect("write wt cache");

        let report = audit_project_hygiene(&p);
        assert_eq!(report.summary.total_issues, 0);
        assert!(report.issues.is_empty());
        assert!(report.summary.total_advisories >= 2);
        assert!(report.advisories.iter().all(|a| a.severity == HygieneSeverity::Advisory));
        assert!(report.advisories.iter().any(|a| a.category == HygieneCategory::TokenBudgetExceeded && a.path == "link_l1_bucket"));
        assert!(report.advisories.iter().any(|a| a.category == HygieneCategory::BloatedHotFile && a.path == "src/hub.rs"));

        let tb = report.token_budget.as_ref().expect("token_budget present");
        assert_eq!(tb.checks.len(), 5);
        assert_eq!((tb.total_budget, tb.vein_budget, tb.link_budget), (4_000, 1_500, 1_000));
        assert!(tb.exceeded_count >= 1);

        // ChannelMissingL2 must flag ONLY gr-chan, NOT semantic gr-sem
        let chan = report.doctor_facts.iter().find(|f| f.kind == DoctorFactKind::ChannelMissingL2).unwrap();
        assert_eq!(chan.count, 1);
        assert!(chan.sample_paths[0].contains("gr-chan"));

        assert!(report.doctor_facts.len() <= DOCTOR_MAX_FACTS);
        assert!(report.doctor_facts.iter().any(|f| f.kind == DoctorFactKind::UncoveredCoreHub));
        for f in &report.doctor_facts {
            assert!(!f.message.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c)), "English fact leaked CJK: {}", f.message);
        }
        for a in &report.advisories {
            assert!(!a.reason.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c)), "English advisory leaked CJK: {}", a.reason);
        }
        assert!(!tmp.join(".ambervein").exists());

        // Single huge note >140 chars must be truncated to 140 chars (no false-positive >1,000 tok)
        p.node_links = vec![mk_link("lnk-trunc", "src/live.rs", "src/hub.rs", Some("说明".repeat(600)))];
        let rep_trunc = audit_project_hygiene(&p);
        let link_chk = rep_trunc.token_budget.unwrap().checks.into_iter().find(|c| c.id == "link_l1_bucket").unwrap();
        assert!(!link_chk.exceeded, "Single truncated note should not exceed 1,000 tok, got {}", link_chk.actual_tokens);

        // Pinned vein covering (src/live.rs, src/hub.rs) must deduplicate that link from link_l1_bucket
        p.causal_veins.push(CausalVein {
            id: "vein-cov".to_string(),
            title: "Covered Flow".to_string(),
            title_alias: None,
            rationale: String::new(),
            rationale_alias: None,
            perspective: Some(VeinPerspective::Flow),
            layout: VeinLayout::Logic,
            spine: vec![
                CausalVeinNode { id: None, path: "src/live.rs".to_string(), symbol: None, label: None, relation: None, relation_alias: None, note: None, note_alias: None, side: None, branches: vec![] },
                CausalVeinNode { id: None, path: "src/hub.rs".to_string(), symbol: None, label: None, relation: None, relation_alias: None, note: None, note_alias: None, side: None, branches: vec![] },
            ],
            cross_links: vec![],
            color: None,
            pin_to_ide_rules: true,
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        });
        let rep_dedup = audit_project_hygiene(&p);
        let link_chk_dedup = rep_dedup.token_budget.unwrap().checks.into_iter().find(|c| c.id == "link_l1_bucket").unwrap();
        assert_eq!(link_chk_dedup.actual_tokens, 0);

        let _ = fs::remove_file(&wt_path);
        let _ = fs::remove_file(companion_lock_path(&wt_path));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn doctor_lite_dedups_phys_stale_routes_vein_and_gr_symbol_drift_and_handles_line_cap_edges() {
        let tmp = std::env::temp_dir().join(format!("ambervein_doclite_sym_{}", Uuid::new_v4()));
        fs::create_dir_all(tmp.join("src")).unwrap();
        fs::write(tmp.join("src/live.rs"), "pub fn renamed_fn() {}\n").unwrap();
        fs::write(tmp.join("src/exact_1000.rs"), (0..1000).map(|i| format!("// {}\n", i)).collect::<String>()).unwrap();
        fs::write(tmp.join("src/over_1001.rs"), (0..1001).map(|i| format!("// {}\n", i)).collect::<String>()).unwrap();
        // Non-UTF-8 text file >1000 lines must still be detected; binary file with NUL must return false
        let mut non_utf8 = Vec::new();
        for _ in 0..1005 { non_utf8.extend_from_slice(b"let x = \"\xFF\";\n"); }
        fs::write(tmp.join("src/non_utf8.rs"), non_utf8).unwrap();
        let mut bin = vec![0u8, 1, 2, 3];
        bin.extend(std::iter::repeat_n(b'\n', 1200));
        fs::write(tmp.join("src/binary.bin"), bin).unwrap();

        let mut p = mk_project(&tmp, Some("zh-CN"));
        assert!(!exceeds_line_cap(&p, "src/exact_1000.rs", 1000));
        assert!(exceeds_line_cap(&p, "src/over_1001.rs", 1000));
        assert!(exceeds_line_cap(&p, "src/non_utf8.rs", 1000));
        assert!(!exceeds_line_cap(&p, "src/binary.bin", 1000));
        assert!(!exceeds_line_cap(&p, "src", 1000));

        // Guardrail with missing symbol -> SymbolDriftAdvisory; second guardrail on same gone file -> deduped PhysicalStale
        p.arch_guardrails.push(ArchGuardrail {
            id: "gr-sym".to_string(),
            title: "核心引擎".to_string(),
            why_it_matters: "核心契约".to_string(),
            path: "src/live.rs".to_string(),
            symbols: vec!["missing_sym".to_string()],
            scope: None,
            when_to_use: "core".to_string(),
            anti_pattern: "不要破坏核心契约".to_string(),
            forbidden_patterns: vec![],
            origin: GuardrailOrigin::HumanLocked,
            supersedes: vec![],
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        });
        p.arch_guardrails.push(ArchGuardrail {
            id: "gr-gone".to_string(),
            title: "消失锚点".to_string(),
            why_it_matters: "已删".to_string(),
            path: "src/gone.rs".to_string(),
            symbols: vec![],
            scope: None,
            when_to_use: "x".to_string(),
            anti_pattern: "x".to_string(),
            forbidden_patterns: vec![],
            origin: GuardrailOrigin::HumanLocked,
            supersedes: vec![],
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        });
        // Vein references BOTH the same `src/gone.rs` AND a missing symbol on `src/live.rs`
        p.causal_veins.push(CausalVein {
            id: "vein-phys-sym".to_string(),
            title: "缺失脉络".to_string(),
            title_alias: None,
            rationale: String::new(),
            rationale_alias: None,
            perspective: Some(VeinPerspective::Flow),
            layout: VeinLayout::Logic,
            spine: vec![
                CausalVeinNode { id: Some("n1".to_string()), path: "src/gone.rs".to_string(), symbol: None, label: Some("gone".to_string()), relation: None, relation_alias: None, note: None, note_alias: None, side: None, branches: vec![] },
                CausalVeinNode { id: Some("n2".to_string()), path: "src/live.rs".to_string(), symbol: Some("ghost_fn".to_string()), label: Some("live".to_string()), relation: None, relation_alias: None, note: None, note_alias: None, side: None, branches: vec![] },
            ],
            cross_links: vec![],
            color: None,
            pin_to_ide_rules: true,
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        });

        // No wt cache seeded -> graceful degradation (no UncoveredCoreHub)
        let report_zh = audit_project_hygiene(&p);
        let phys = report_zh.doctor_facts.iter().find(|f| f.kind == DoctorFactKind::PhysicalStale).expect("physical stale fact");
        assert_eq!(phys.count, 1, "duplicate src/gone.rs must be deduplicated");
        assert_eq!(phys.sample_paths, vec!["src/gone.rs".to_string()]);
        assert!(phys.message.contains("物理失效路径"));
        assert!(!report_zh.doctor_facts.iter().any(|f| f.kind == DoctorFactKind::UncoveredCoreHub));
        assert!(report_zh.advisories.iter().any(|a| a.category == HygieneCategory::SymbolDriftAdvisory && a.path == "src/live.rs"));
        assert!(report_zh.advisories.iter().any(|a| a.category == HygieneCategory::SymbolDriftAdvisory && a.path.contains("ghost_fn")));

        // English mode produces 0 CJK in PhysicalStale and SymbolDriftAdvisory
        p.alias_language = Some("en".to_string());
        let report_en = audit_project_hygiene(&p);
        for f in &report_en.doctor_facts {
            assert!(!f.message.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c)), "EN fact leaked CJK: {}", f.message);
        }
        for a in &report_en.advisories {
            assert!(!a.reason.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c)), "EN advisory leaked CJK: {}", a.reason);
        }

        let _ = fs::remove_dir_all(&tmp);
    }
}
