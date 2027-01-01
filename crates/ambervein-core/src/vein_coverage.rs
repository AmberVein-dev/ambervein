//! Deterministic "catch-new" (`抓生`) CausalVein coverage advisor.
//!
//! Zero-token, zero-LLM, strictly non-blocking passive reminders emitted in:
//! 1. `guardrail(audit)` compact `advisory_slot` (`<= 2` items, `<= 150` canonical tokens, `passive: true`),
//! 2. `GuardrailAuditReport.unmapped_vein_candidates` consumed by the frontend collapsible blue bar (`#38bdf8`).
//!
//! Anti-noise invariant:
//! - NEVER fires on ordinary single-file edits or test/doc/config/metadata files.
//! - ONLY fires when:
//!   - (a) a brand-new standalone 2nd-level core module directory (depth >= 2, zero vein coverage)
//!     adds `>= 2` production files OR a module entrypoint (`mod.rs`/`index.ts`/`__init__.py`/etc.), OR
//!   - (b) an uncovered high-churn/large production file (`pain_fix_90d >= 2 || pain_revert_90d >= 1 || degree >= 8`
//!     in SWR neural cache, or `>= 120` changed lines in this diff) is modified while the project already
//!     maintains `CausalVein`s.

use crate::aliases::is_chinese_locale;
use crate::doc_l0::is_ignored_drift_change_path;
use crate::git_ops::{GitAuditFileChange, GitFileKind};
use crate::guardrails::rust_facade_owns_submodule;
use crate::models::{
    CausalVeinNode, Project, UnmappedVeinCandidate, UnmappedVeinReason,
};
use crate::neural::{neural_path_key, read_hist_cache_with_swr_for_root, read_wt_cache_for_root};
use crate::runtime_paths::{AdvisoryItem, AdvisorySlot};
use crate::scanner::{normalize_rel, rel_is_within};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

const HIGH_CHURN_DIFF_LINES: usize = 120;
const HIGH_CHURN_PAIN_FIX_MIN: u8 = 2;
const HIGH_CHURN_DEGREE_MIN: u16 = 8;
const MAX_UNMAPPED_CANDIDATES: usize = 5;

const PROD_CODE_EXTS: [&str; 18] = [
    "rs", "ts", "tsx", "js", "jsx", "mjs", "cjs", "py", "go", "java", "kt", "swift", "cs", "c",
    "cc", "cpp", "rb", "php",
];

const MODULE_ENTRY_NAMES: [&str; 8] = [
    "mod.rs",
    "lib.rs",
    "main.rs",
    "index.ts",
    "index.tsx",
    "index.js",
    "index.jsx",
    "__init__.py",
];

fn is_prod_source_path(norm: &str) -> bool {
    if norm.is_empty() || is_ignored_drift_change_path(norm) {
        return false;
    }
    let lower = norm.to_ascii_lowercase();
    for seg in lower.split('/') {
        if matches!(
            seg,
            "target"
                | "dist"
                | "build"
                | "node_modules"
                | ".agents"
                | ".cursor"
                | ".github"
                | "tests"
                | "test"
                | "__tests__"
                | "fixtures"
                | "mocks"
                | "benchmarks"
                | "benches"
                | "overnight_reports"
        ) {
            return false;
        }
    }
    let fname = lower.rsplit('/').next().unwrap_or(&lower);
    if fname.ends_with(".d.ts")
        || fname.ends_with(".min.js")
        || fname.contains(".test.")
        || fname.contains(".spec.")
        || fname.ends_with("_test.rs")
        || fname.ends_with("_test.go")
        || fname.ends_with("_test.py")
        || fname.starts_with("test_")
    {
        return false;
    }
    let Some((_, ext)) = fname.rsplit_once('.') else {
        return false;
    };
    PROD_CODE_EXTS.contains(&ext)
}

fn collect_all_vein_paths(project: &Project) -> Vec<String> {
    fn walk(node: &CausalVeinNode, out: &mut Vec<String>) {
        let norm = normalize_rel(&node.path);
        if !norm.is_empty() {
            out.push(norm);
        }
        for child in &node.branches {
            walk(child, out);
        }
    }
    let mut out = Vec::new();
    for vein in &project.causal_veins {
        for n in &vein.spine {
            walk(n, &mut out);
        }
        for cl in &vein.cross_links {
            let f = normalize_rel(&cl.from_path);
            let t = normalize_rel(&cl.to_path);
            if !f.is_empty() {
                out.push(f);
            }
            if !t.is_empty() {
                out.push(t);
            }
        }
    }
    out
}

fn is_path_covered_by_veins(path: &str, vein_paths: &[String]) -> bool {
    vein_paths
        .iter()
        .any(|vp| rel_is_within(path, vp) || rust_facade_owns_submodule(vp, path))
}

fn dir_has_any_vein_coverage(dir: &str, vein_paths: &[String]) -> bool {
    vein_paths
        .iter()
        .any(|vp| rel_is_within(vp, dir) || rel_is_within(dir, vp))
}

fn load_cached_churn_map(project: &Project) -> HashMap<String, (u8, u8, u16)> {
    let mut map: HashMap<String, (u8, u8, u16)> = HashMap::new();
    let root = Path::new(&project.root_path);
    if !root.is_dir() {
        return map;
    }
    if let Some(hist) = read_hist_cache_with_swr_for_root(root) {
        for node in hist.cache.nodes {
            let entry = map.entry(node.path_key).or_insert((0, 0, 0));
            entry.0 = entry.0.max(node.pain_fix_90d);
            entry.1 = entry.1.max(node.pain_revert_90d);
            entry.2 = entry.2.max(node.degree);
        }
    }
    if let Some(wt) = read_wt_cache_for_root(root) {
        for node in wt.nodes {
            let entry = map.entry(node.path_key).or_insert((0, 0, 0));
            entry.2 = entry.2.max(node.degree);
        }
    }
    map
}

/// Detect newly introduced standalone 2nd-level core modules or high-churn uncovered production
/// files that are completely outside all `CausalVein`s.
pub fn detect_unmapped_vein_candidates(
    project: &Project,
    changes: &[GitAuditFileChange],
) -> Vec<UnmappedVeinCandidate> {
    if changes.is_empty() {
        return Vec::new();
    }

    let vein_paths = collect_all_vein_paths(project);
    let mut uncovered_changes: Vec<(&GitAuditFileChange, String, usize)> = Vec::new();
    for c in changes {
        if c.kind == GitFileKind::Deleted {
            continue;
        }
        let norm = normalize_rel(&c.path);
        if !is_prod_source_path(&norm) {
            continue;
        }
        if is_path_covered_by_veins(&norm, &vein_paths) {
            continue;
        }
        let lines = c.added_lines.len().saturating_add(c.deleted_line_count);
        uncovered_changes.push((c, norm, lines));
    }

    if uncovered_changes.is_empty() {
        return Vec::new();
    }

    // 1) Detect brand-new standalone 2nd-level core module directories (parent_dir contains `/`)
    let mut new_dir_groups: BTreeMap<String, (String, usize, usize, bool)> = BTreeMap::new();
    for (c, norm, lines) in &uncovered_changes {
        let is_new_file = matches!(
            c.kind,
            GitFileKind::Added | GitFileKind::Untracked | GitFileKind::Renamed
        );
        if !is_new_file {
            continue;
        }
        let Some((parent_dir, fname)) = norm.rsplit_once('/') else {
            continue;
        };
        // Require at least 2nd-level directory (e.g. `src/billing`, `crates/core/src/bace`)
        if !parent_dir.contains('/') {
            continue;
        }
        if dir_has_any_vein_coverage(parent_dir, &vein_paths) {
            continue;
        }
        let has_entry = MODULE_ENTRY_NAMES
            .iter()
            .any(|e| fname.eq_ignore_ascii_case(e));
        let key = neural_path_key(parent_dir);
        let entry = new_dir_groups
            .entry(key)
            .or_insert_with(|| (parent_dir.to_string(), 0, 0, false));
        entry.1 += 1;
        entry.2 = entry.2.saturating_add(*lines);
        entry.3 |= has_entry;
    }

    let mut candidates: Vec<UnmappedVeinCandidate> = Vec::new();
    let mut covered_by_new_module: HashSet<String> = HashSet::new();

    for (dir_key, (dir_path, file_count, changed_lines, has_entry)) in new_dir_groups {
        if file_count >= 2 || has_entry {
            covered_by_new_module.insert(dir_key);
            candidates.push(UnmappedVeinCandidate {
                path: dir_path,
                reason: UnmappedVeinReason::NewCoreModule,
                file_count,
                changed_lines,
            });
        }
    }

    // 2) Detect high-churn or heavy-diff uncovered production files (only when project uses veins)
    if !project.causal_veins.is_empty() {
        let churn_map = load_cached_churn_map(project);
        for (_c, norm, lines) in &uncovered_changes {
            if let Some((parent_dir, _)) = norm.rsplit_once('/') {
                if covered_by_new_module.contains(&neural_path_key(parent_dir)) {
                    continue;
                }
            }
            let key = neural_path_key(norm);
            let (pain_fix, pain_revert, degree) = churn_map.get(&key).copied().unwrap_or((0, 0, 0));
            let is_high_churn = pain_fix >= HIGH_CHURN_PAIN_FIX_MIN
                || pain_revert >= 1
                || degree >= HIGH_CHURN_DEGREE_MIN
                || *lines >= HIGH_CHURN_DIFF_LINES;
            if is_high_churn {
                candidates.push(UnmappedVeinCandidate {
                    path: norm.clone(),
                    reason: UnmappedVeinReason::HighChurnProdFile,
                    file_count: 1,
                    changed_lines: *lines,
                });
            }
        }
    }

    candidates.sort_by(|a, b| {
        a.reason
            .cmp(&b.reason)
            .then_with(|| b.changed_lines.cmp(&a.changed_lines))
            .then_with(|| a.path.cmp(&b.path))
    });
    candidates.truncate(MAX_UNMAPPED_CANDIDATES);
    candidates
}

/// Build the strictly bounded passive `AdvisorySlot` (`<= 2` items, `<= 150` canonical tokens,
/// `passive: true`) for `guardrail(action="audit")`.
pub fn build_audit_advisory_slot(
    project: &Project,
    candidates: &[UnmappedVeinCandidate],
) -> Option<AdvisorySlot> {
    if candidates.is_empty() {
        return None;
    }
    let sample: Vec<&str> = candidates.iter().take(2).map(|c| c.path.as_str()).collect();
    let extra = candidates.len().saturating_sub(sample.len());
    let list_str = if extra > 0 {
        format!("{} (+{})", sample.join(", "), extra)
    } else {
        sample.join(", ")
    };

    let message = if is_chinese_locale(project.alias_language.as_deref()) {
        format!(
            "发现未入因果脉络的新核心模块/高频文件：{}。交差前可按需调 vein(action=\"update\"|\"add\") 同步挂载。",
            list_str
        )
    } else {
        format!(
            "Uncovered core module(s)/high-churn file(s) outside all CausalVeins: {}. Consider syncing via vein(action=\"update\"|\"add\") before handoff.",
            list_str
        )
    };

    AdvisorySlot::arbitrate(vec![AdvisoryItem {
        code: "uncovered_vein_module".to_string(),
        message,
        priority: 10,
    }])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{CausalVein, IdeSyncConfig, VeinLayout};
    use crate::runtime_paths::{ADVISORY_MAX_CANONICAL_TOKENS, ADVISORY_MAX_ITEMS};
    use std::path::Path;
    use uuid::Uuid;

    fn mk_project(root: &Path, alias_lang: Option<&str>) -> Project {
        Project {
            id: "cov_test".to_string(),
            name: "CovTest".to_string(),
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
            arch_guardrails: vec![],
            causal_veins: vec![CausalVein {
                id: "vein-existing".to_string(),
                title: "Core Flow".to_string(),
                title_alias: None,
                rationale: String::new(),
                rationale_alias: None,
                layout: VeinLayout::Logic,
                perspective: None,
                spine: vec![CausalVeinNode {
                    id: None,
                    path: "src/core/engine.rs".to_string(),
                    symbol: None,
                    label: None,
                    relation: None,
                    relation_alias: None,
                    note: None,
                    note_alias: None,
                    side: None,
                    branches: vec![],
                }],
                cross_links: vec![],
                color: None,
                pin_to_ide_rules: true,
                created_at: "2026-01-01T00:00:00Z".to_string(),
                updated_at: "2026-01-01T00:00:00Z".to_string(),
            }],
            guardrail_changelog: vec![],
            ide_sync: IdeSyncConfig::default(),
            alias_language: alias_lang.map(String::from),
            git_sync_enabled: false,
        }
    }

    #[test]
    fn catches_new_core_modules_and_high_churn_files_without_spamming_single_or_test_files() {
        let tmp = std::env::temp_dir().join(format!("ambervein_vein_cov_{}", Uuid::new_v4()));
        std::fs::create_dir_all(&tmp).unwrap();
        let p = mk_project(&tmp, None);

        // 1) Ordinary small single file + test files + docs + metadata -> ZERO noise
        let noisy = vec![
            GitAuditFileChange {
                path: "src/utils/helper.ts".to_string(),
                old_path: None,
                kind: GitFileKind::Added,
                added_lines: vec![(1, "export const x = 1;".to_string()); 15],
                deleted_line_count: 0,
            },
            GitAuditFileChange {
                path: "src/billing/engine.test.ts".to_string(),
                old_path: None,
                kind: GitFileKind::Added,
                added_lines: vec![(1, "test('ok', () => {});".to_string()); 200],
                deleted_line_count: 0,
            },
            GitAuditFileChange {
                path: ".ambervein/todos.json".to_string(),
                old_path: None,
                kind: GitFileKind::Modified,
                added_lines: vec![(1, "{}".to_string()); 300],
                deleted_line_count: 0,
            },
        ];
        assert!(detect_unmapped_vein_candidates(&p, &noisy).is_empty());

        // 2) Brand-new 2nd-level core module (`src/billing/index.ts`) + heavy uncovered file (`src/auth/session.rs`, 150 lines)
        let real = vec![
            GitAuditFileChange {
                path: "src/billing/index.ts".to_string(),
                old_path: None,
                kind: GitFileKind::Added,
                added_lines: vec![(1, "export const bill = () => {};".to_string()); 20],
                deleted_line_count: 0,
            },
            GitAuditFileChange {
                path: "src/auth/session.rs".to_string(),
                old_path: None,
                kind: GitFileKind::Modified,
                added_lines: vec![(1, "pub fn verify() {}".to_string()); 150],
                deleted_line_count: 0,
            },
            // Covered file in existing vein -> never flagged
            GitAuditFileChange {
                path: "src/core/engine.rs".to_string(),
                old_path: None,
                kind: GitFileKind::Modified,
                added_lines: vec![(1, "pub fn run() {}".to_string()); 200],
                deleted_line_count: 0,
            },
        ];
        let cands = detect_unmapped_vein_candidates(&p, &real);
        assert_eq!(cands.len(), 2);
        assert_eq!(cands[0].path, "src/billing");
        assert_eq!(cands[0].reason, UnmappedVeinReason::NewCoreModule);
        assert_eq!(cands[1].path, "src/auth/session.rs");
        assert_eq!(cands[1].reason, UnmappedVeinReason::HighChurnProdFile);

        // 3) Verify bounded passive AdvisorySlot contract in both English and Chinese
        let slot_en = build_audit_advisory_slot(&p, &cands).expect("advisory slot expected");
        assert!(slot_en.passive);
        assert!(slot_en.items.len() <= ADVISORY_MAX_ITEMS);
        assert!(slot_en.estimated_tokens <= ADVISORY_MAX_CANONICAL_TOKENS);
        assert!(
            slot_en.items[0].message.is_ascii(),
            "English advisory must not leak CJK characters: {}",
            slot_en.items[0].message
        );

        let p_zh = mk_project(&tmp, Some("zh-CN"));
        let slot_zh = build_audit_advisory_slot(&p_zh, &cands).expect("zh advisory slot expected");
        assert!(slot_zh.passive);
        assert!(slot_zh.estimated_tokens <= ADVISORY_MAX_CANONICAL_TOKENS);
        assert!(slot_zh.items[0].message.contains("因果脉络"));

        // 4) Integration check with `audit_project_guardrails` on real git repo: non-blocking & emits advisory_slot
        use crate::git_ops::test_run_git_helper as run_git;
        use crate::guardrails_audit::audit_project_guardrails;
        use crate::models::GuardrailAuditTarget;
        std::fs::create_dir_all(tmp.join("src/core")).unwrap();
        std::fs::write(tmp.join("src/core/engine.rs"), "pub fn run() {}\n").unwrap();
        run_git(&tmp, &["init", "-q"]);
        run_git(&tmp, &["config", "user.email", "test@example.com"]);
        run_git(&tmp, &["config", "user.name", "Test"]);
        run_git(&tmp, &["add", "."]);
        run_git(&tmp, &["commit", "-q", "-m", "init"]);

        std::fs::create_dir_all(tmp.join("src/billing")).unwrap();
        std::fs::write(
            tmp.join("src/billing/mod.rs"),
            "pub fn charge() {}\n",
        )
        .unwrap();
        let report = audit_project_guardrails(&p, GuardrailAuditTarget::Workspace, None).unwrap();
        assert!(report.summary.passed);
        assert_eq!(report.summary.blocking_count, 0);
        assert_eq!(report.unmapped_vein_candidates.len(), 1);
        assert_eq!(report.unmapped_vein_candidates[0].path, "src/billing");
        let slot = report.advisory_slot.expect("audit must attach passive advisory_slot");
        assert!(slot.passive);
        assert!(slot.items.len() <= ADVISORY_MAX_ITEMS);
        assert!(slot.estimated_tokens <= ADVISORY_MAX_CANONICAL_TOKENS);

        // 5) Boundary cases:
        // - `>= 2` normal files without entry file triggers NewCoreModule (and heavy file inside it isn't double-reported)
        // - 1st-level `src/mod.rs` does NOT trigger NewCoreModule
        // - `rust_facade_owns_submodule` (`src/core/engine.rs` owns `src/core/engine/sub.rs`) suppresses false positive
        // - `benches/` ignored
        // - Empty `causal_veins` does NOT trigger HighChurnProdFile
        let boundary = vec![
            GitAuditFileChange {
                path: "src/payments/a.rs".to_string(),
                old_path: None,
                kind: GitFileKind::Added,
                added_lines: vec![(1, "pub fn a() {}".to_string()); 140],
                deleted_line_count: 0,
            },
            GitAuditFileChange {
                path: "src/payments/b.rs".to_string(),
                old_path: None,
                kind: GitFileKind::Added,
                added_lines: vec![(1, "pub fn b() {}".to_string()); 10],
                deleted_line_count: 0,
            },
            GitAuditFileChange {
                path: "src/mod.rs".to_string(),
                old_path: None,
                kind: GitFileKind::Added,
                added_lines: vec![(1, "pub mod x;".to_string()); 5],
                deleted_line_count: 0,
            },
            GitAuditFileChange {
                path: "src/core/engine/sub.rs".to_string(),
                old_path: None,
                kind: GitFileKind::Added,
                added_lines: vec![(1, "pub fn sub() {}".to_string()); 150],
                deleted_line_count: 0,
            },
            GitAuditFileChange {
                path: "benches/perf.rs".to_string(),
                old_path: None,
                kind: GitFileKind::Added,
                added_lines: vec![(1, "fn bench() {}".to_string()); 200],
                deleted_line_count: 0,
            },
        ];
        let b_cands = detect_unmapped_vein_candidates(&p, &boundary);
        assert_eq!(b_cands.len(), 1, "Expected only src/payments once: {:?}", b_cands);
        assert_eq!(b_cands[0].path, "src/payments");
        assert_eq!(b_cands[0].reason, UnmappedVeinReason::NewCoreModule);
        assert_eq!(b_cands[0].file_count, 2);

        let mut p_empty = mk_project(&tmp, None);
        p_empty.causal_veins.clear();
        let heavy_only = vec![GitAuditFileChange {
            path: "src/auth/session.rs".to_string(),
            old_path: None,
            kind: GitFileKind::Modified,
            added_lines: vec![(1, "pub fn verify() {}".to_string()); 150],
            deleted_line_count: 0,
        }];
        assert!(detect_unmapped_vein_candidates(&p_empty, &heavy_only).is_empty());

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
