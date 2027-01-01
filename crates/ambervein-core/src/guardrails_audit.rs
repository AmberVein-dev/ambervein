use crate::git_ops::{
    collect_git_audit_changes_detailed, collect_git_audit_changes_with_snapshot,
    read_git_blob_text_for_symbol_check, GitAuditCollection, GitFileKind, GitRepoContext,
    GitWorkspaceSnapshot,
};
use crate::guardrails::{
    evaluate_guardrail, guardrail_matches_scope, read_text_file_for_symbol_check,
    rust_facade_owns_submodule, symbol_exists_in_source,
};
use crate::doc_l0::collect_doc_l0_facts_delta;
use crate::hygiene::detect_doc_drift;
use crate::vein_coverage::{build_audit_advisory_slot, detect_unmapped_vein_candidates};
use crate::models::{
    ArchGuardrail, GuardrailAuditFinding, GuardrailAuditLevel, GuardrailAuditReport,
    GuardrailAuditSeverity, GuardrailAuditSummary, GuardrailAuditTarget, GuardrailFreshness,
    GuardrailOrigin, GuardrailPatternDryRunItem, GuardrailPatternDryRunMatch,
    GuardrailPatternDryRunReport, Project, TodoStatus,
};
use crate::neural::{build_repo_file_index, NODE_KIND_PROD};
use crate::scanner::{normalize_rel, rel_eq, resolve_node_path, validate_rel_path};
use crate::source_lex::{
    detect_source_lang, is_test_file_path, strip_comments_only, strip_line_comments_for_l2,
    SourceLang,
};
use crate::store::StoreError;
use chrono::Utc;
use regex::Regex;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

const MAX_FINDINGS_PER_RULE_PER_FILE: usize = 5;
const MAX_SNIPPET_CHARS: usize = 160;

enum CompiledPattern {
    Literal { raw: String },
    Regex { raw: String, regex: Regex },
}

impl CompiledPattern {
    fn compile(raw: &str) -> Result<Self, String> {
        let trimmed = raw.trim();
        if let Some(expr) = trimmed.strip_prefix("re:") {
            if expr.trim().is_empty() {
                return Err(format!("Empty regex pattern is not allowed: '{}'", trimmed));
            }
            let regex = Regex::new(expr)
                .map_err(|e| format!("Invalid regex pattern '{}': {}", trimmed, e))?;
            Ok(Self::Regex {
                raw: trimmed.to_string(),
                regex,
            })
        } else {
            Ok(Self::Literal {
                raw: trimmed.to_string(),
            })
        }
    }

    fn is_match(&self, line: &str) -> bool {
        match self {
            Self::Literal { raw } => line.contains(raw.as_str()),
            Self::Regex { regex, .. } => regex.is_match(line),
        }
    }

    fn raw(&self) -> &str {
        match self {
            Self::Literal { raw } | Self::Regex { raw, .. } => raw.as_str(),
        }
    }
}

/// Clean, deduplicate, and validate `forbidden_patterns` (literal strings or `re:<regex>`).
pub fn validate_forbidden_patterns(raw: Vec<String>) -> Result<Vec<String>, StoreError> {
    let mut out = Vec::new();
    for item in raw {
        let trimmed = item.trim();
        if trimmed.is_empty() {
            continue;
        }
        // Validate regex syntax eagerly when prefixed with `re:`
        CompiledPattern::compile(trimmed).map_err(StoreError::RuleViolation)?;
        if !out.iter().any(|existing: &String| existing == trimmed) {
            out.push(trimmed.to_string());
        }
    }
    Ok(out)
}

fn truncate_snippet(line: &str) -> String {
    let trimmed = line.trim();
    if trimmed.chars().count() <= MAX_SNIPPET_CHARS {
        trimmed.to_string()
    } else {
        let taken: String = trimmed.chars().take(MAX_SNIPPET_CHARS).collect();
        format!("{}…", taken)
    }
}

fn should_skip_self_anchor_for_l2(
    project: &Project,
    guardrail: &ArchGuardrail,
    file_path: &str,
) -> bool {
    // When a guardrail is anchored to a specific file (e.g. `git_ops.rs` forbidding raw `Command::new("git")`
    // elsewhere, or `api.ts` forbidding raw `fetch('/api/` elsewhere), that anchor file itself legitimately
    // contains the encapsulated implementation. Directory-anchored guardrails still audit files inside the dir.
    let anchor_norm = normalize_rel(&guardrail.path);
    let target_norm = normalize_rel(file_path);

    let is_self_file = rel_eq(&anchor_norm, &target_norm);
    // Rust-only companion submodule directory exemption via unified `rust_facade_owns_submodule`.
    let is_rust_companion_submod = rust_facade_owns_submodule(&anchor_norm, &target_norm);

    if !is_self_file && !is_rust_companion_submod {
        return false;
    }

    if !guardrail.symbols.is_empty() {
        return true;
    }
    validate_rel_path(&anchor_norm)
        .ok()
        .and_then(|rel| resolve_node_path(project, &rel).ok())
        .is_some_and(|p| p.is_file())
}

/// Pre-compiled L2 forbidden-pattern matcher scoped to a single file.
/// Enforces Human Sovereignty (only `GuardrailOrigin::HumanLocked` rules trigger blocking L2),
/// skips test files, strips single-line comments via `source_lex`, and applies file-anchor +
/// Rust companion submodule exemptions identically across `audit_project_guardrails` and hunks.
pub(crate) struct CompiledFileL2Matcher<'a> {
    lang: Option<SourceLang>,
    rules: Vec<(&'a ArchGuardrail, Vec<CompiledPattern>)>,
}

impl<'a> CompiledFileL2Matcher<'a> {
    pub(crate) fn for_file(project: &'a Project, file_path: &str) -> Self {
        let lang = detect_source_lang(file_path);
        // Test files legitimately exercise forbidden patterns as negative fixtures / unit tests.
        if is_test_file_path(file_path) {
            return Self {
                lang,
                rules: Vec::new(),
            };
        }
        let mut rules = Vec::new();
        for g in &project.arch_guardrails {
            if g.origin != GuardrailOrigin::HumanLocked
                || g.forbidden_patterns.is_empty()
            {
                continue;
            }
            if !guardrail_matches_scope(g, Some(file_path)) {
                continue;
            }
            if should_skip_self_anchor_for_l2(project, g, file_path) {
                continue;
            }
            let mut compiled = Vec::new();
            for pat in &g.forbidden_patterns {
                if let Ok(cp) = CompiledPattern::compile(pat) {
                    compiled.push(cp);
                }
            }
            if !compiled.is_empty() {
                rules.push((g, compiled));
            }
        }
        Self { lang, rules }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    /// Match a single added line against every applicable guardrail (after stripping comments).
    /// Returns at most one matched pattern per guardrail for this line.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn match_added_line(&self, line_text: &str) -> Vec<(&'a ArchGuardrail, String)> {
        self.match_added_line_with_prev(None, 0, line_text)
    }

    /// Match an added line — and, if the immediately preceding added line has `prev_no + 1 == line_no`,
    /// also scan the 2-line joined window (`<prev> <cur>`) to catch trivial newline-split L2 bypasses
    /// such as `Command::new(\n  "git"\n)`. Returns at most one matched pattern per guardrail.
    pub(crate) fn match_added_line_with_prev(
        &self,
        prev_added: Option<(usize, &str)>,
        line_no: usize,
        line_text: &str,
    ) -> Vec<(&'a ArchGuardrail, String)> {
        if self.rules.is_empty() {
            return Vec::new();
        }
        let clean_line = |raw: &str| -> String {
            match self.lang {
                Some(lang) => strip_line_comments_for_l2(lang, raw),
                None => raw.to_string(),
            }
        };
        let scan_cur = clean_line(line_text);
        if scan_cur.trim().is_empty() {
            return Vec::new();
        }
        let prev_and_joined: Option<(String, String)> = prev_added.and_then(|(prev_no, prev_text)| {
            if prev_no.checked_add(1) != Some(line_no) {
                return None;
            }
            let scan_prev = clean_line(prev_text);
            let prev_t = scan_prev.trim();
            if prev_t.is_empty() {
                None
            } else {
                let joined = format!("{} {}", prev_t, scan_cur.trim());
                Some((scan_prev, joined))
            }
        });

        let mut hits = Vec::new();
        for (g, patterns) in &self.rules {
            let mut matched_pat: Option<String> = None;
            for pat in patterns {
                if pat.is_match(&scan_cur) {
                    matched_pat = Some(pat.raw().to_string());
                    break;
                }
            }
            if matched_pat.is_none() {
                if let Some((ref scan_prev, ref joined)) = prev_and_joined {
                    for pat in patterns {
                        // Only fire on the 2-line joined window when neither line alone matched,
                        // preventing an already-reported hit on `prev` from bleeding onto `cur`.
                        if !pat.is_match(scan_prev) && pat.is_match(joined) {
                            matched_pat = Some(pat.raw().to_string());
                            break;
                        }
                    }
                }
            }
            if let Some(raw_pat) = matched_pat {
                hits.push((*g, raw_pat));
            }
        }
        hits
    }
}

/// Read-only L2 pattern dry-run validator with `Anchor Self-Verified ✓` checking.
///
/// - Uses `strip_comments_only(lang, src, true)` (stripping comments + Rust `#[cfg(test)]`)
///   and 2-line adjacent window matching.
/// - `anchor_self_verified`: true when the candidate pattern matches `>= 1` time inside the
///   anchor file itself (or its Rust companion submodules via `rust_facade_owns_submodule`),
///   catching typos in encapsulation-channel patterns before locking.
/// - Also scans non-test production files inside `scope` (excluding the anchor & its Rust
///   companion submodules) to surface pre-existing matches before arming L2.
pub fn dry_run_forbidden_patterns(
    project: &Project,
    anchor_path: &str,
    scope: Option<&str>,
    raw_patterns: &[String],
) -> Result<GuardrailPatternDryRunReport, StoreError> {
    let norm_anchor = validate_rel_path(anchor_path).map_err(|e| {
        StoreError::RuleViolation(format!("Invalid anchor path '{}': {}", anchor_path, e))
    })?;
    let norm_scope = match scope.map(str::trim).filter(|s| !s.is_empty()) {
        Some(sc) => Some(validate_rel_path(sc).map_err(|e| {
            StoreError::RuleViolation(format!("Invalid scope '{}': {}", sc, e))
        })?),
        None => None,
    };
    let cleaned = validate_forbidden_patterns(raw_patterns.to_vec())?;
    let compiled: Vec<CompiledPattern> = cleaned
        .iter()
        .map(|p| CompiledPattern::compile(p).map_err(StoreError::RuleViolation))
        .collect::<Result<Vec<_>, _>>()?;

    let root = std::path::Path::new(&project.root_path);
    let wt_index = build_repo_file_index(root, &project.ignore_patterns)?;
    let anchor_is_file = resolve_node_path(project, &norm_anchor)
        .ok()
        .is_some_and(|p| p.is_file());

    let mut items: Vec<GuardrailPatternDryRunItem> = compiled
        .iter()
        .map(|cp| GuardrailPatternDryRunItem {
            pattern: cp.raw().to_string(),
            anchor_self_verified: false,
            anchor_hit_count: 0,
            scope_hit_count: 0,
            scope_file_count: 0,
            sample_matches: Vec::new(),
        })
        .collect();

    let mut scanned_file_count = 0usize;
    let mut visited_files: HashSet<String> = HashSet::new();

    // Ensure anchor file itself is always checked even if excluded from BFS cap.
    let mut candidate_paths: Vec<String> = Vec::with_capacity(wt_index.nodes.len() + 1);
    if anchor_is_file {
        candidate_paths.push(norm_anchor.clone());
    }
    for node in &wt_index.nodes {
        if node.node_kind != NODE_KIND_PROD {
            continue;
        }
        let rel = normalize_rel(node.rel_path());
        if !rel.is_empty() && !is_test_file_path(&rel) {
            candidate_paths.push(rel);
        }
    }

    const MAX_DRY_RUN_SAMPLES: usize = 5;

    for rel in candidate_paths {
        let key = rel.to_ascii_lowercase();
        if !visited_files.insert(key) {
            continue;
        }
        let is_anchor_owned = anchor_is_file
            && (rel_eq(&norm_anchor, &rel) || rust_facade_owns_submodule(&norm_anchor, &rel));
        let in_scope = match norm_scope.as_deref() {
            Some(sc) => crate::scanner::rel_is_within(&rel, sc),
            None => true,
        };
        if !is_anchor_owned && !in_scope {
            continue;
        }
        let Ok(abs) = resolve_node_path(project, &rel) else {
            continue;
        };
        if !abs.is_file() {
            continue;
        }
        let Ok(raw_src) = read_text_file_for_symbol_check(&abs) else {
            continue;
        };
        scanned_file_count += 1;

        let cleaned_src = match detect_source_lang(&rel) {
            Some(lang) => strip_comments_only(lang, &raw_src, lang == SourceLang::Rust),
            None => raw_src.clone(),
        };
        let raw_lines: Vec<&str> = raw_src.lines().collect();
        let clean_lines: Vec<&str> = cleaned_src.lines().collect();

        let mut file_hit_flags = vec![false; compiled.len()];
        let mut prev_clean: Option<(usize, &str)> = None;

        for (idx, line_clean) in clean_lines.iter().enumerate() {
            let line_no = idx + 1;
            let trimmed_cur = line_clean.trim();
            if trimmed_cur.is_empty() {
                prev_clean = None;
                continue;
            }
            let joined_two = prev_clean.and_then(|(pno, ptxt)| {
                if pno + 1 == line_no {
                    Some(format!("{} {}", ptxt, trimmed_cur))
                } else {
                    None
                }
            });

            for (p_idx, cp) in compiled.iter().enumerate() {
                let single_hit = cp.is_match(line_clean);
                let prev_hit = prev_clean.is_some_and(|(_, ptxt)| cp.is_match(ptxt));
                let matched = single_hit
                    || (!prev_hit && joined_two.as_deref().is_some_and(|j| cp.is_match(j)));
                if !matched {
                    continue;
                }
                if is_anchor_owned {
                    items[p_idx].anchor_hit_count += 1;
                    items[p_idx].anchor_self_verified = true;
                } else {
                    items[p_idx].scope_hit_count += 1;
                    file_hit_flags[p_idx] = true;
                    if items[p_idx].sample_matches.len() < MAX_DRY_RUN_SAMPLES {
                        let snippet_src = raw_lines.get(idx).copied().unwrap_or(line_clean);
                        items[p_idx].sample_matches.push(GuardrailPatternDryRunMatch {
                            file_path: rel.clone(),
                            line_number: line_no,
                            line_snippet: truncate_snippet(snippet_src),
                        });
                    }
                }
            }
            prev_clean = Some((line_no, trimmed_cur));
        }

        for (p_idx, hit_file) in file_hit_flags.into_iter().enumerate() {
            if hit_file {
                items[p_idx].scope_file_count += 1;
            }
        }
    }

    Ok(GuardrailPatternDryRunReport {
        anchor_path: norm_anchor,
        scope: norm_scope,
        scanned_file_count,
        items,
    })
}

/// Run the 4-level Rust Architecture Guardrail audit over Git Diff changes:
/// - **L1 (Critical)**: Diff deletes a `human_locked` anchor file or breaks its bound `symbols`
/// - **L2 (High)**: Diff added lines (`+`) match a guardrail's `forbidden_patterns` (literal or `re:<regex>`)
/// - **L3 (Warning)**: Diff modifies a `human_locked` anchor file itself (semantic contract review alert)
/// - **L4 (Info)**: Diff touches a `human_locked` guardrail scope outside active `in_progress` todo scope(s)
pub fn audit_project_guardrails(
    project: &Project,
    target: GuardrailAuditTarget,
    commit_hash: Option<&str>,
) -> Result<GuardrailAuditReport, StoreError> {
    let effective_target = if commit_hash.is_some() {
        GuardrailAuditTarget::Commit
    } else {
        target
    };
    let staged_only = effective_target == GuardrailAuditTarget::Staged;
    let collection = collect_git_audit_changes_detailed(project, staged_only, commit_hash)?;
    audit_project_guardrails_from_collection(project, effective_target, commit_hash, collection)
}

/// Workspace guardrail audit reusing an already-captured `GitWorkspaceSnapshot` and optional
/// `GitRepoContext` (`8->4 git` optimization for `git(action="status")`).
pub fn audit_project_guardrails_with_snapshot(
    project: &Project,
    snap: &GitWorkspaceSnapshot,
    ctx: Option<&GitRepoContext>,
) -> Result<GuardrailAuditReport, StoreError> {
    let collection = collect_git_audit_changes_with_snapshot(project, snap, ctx)?;
    audit_project_guardrails_from_collection(
        project,
        GuardrailAuditTarget::Workspace,
        None,
        collection,
    )
}

fn audit_project_guardrails_from_collection(
    project: &Project,
    effective_target: GuardrailAuditTarget,
    commit_hash: Option<&str>,
    collection: GitAuditCollection,
) -> Result<GuardrailAuditReport, StoreError> {
    let audited_at = Utc::now().to_rfc3339();
    let GitAuditCollection {
        is_git_repo,
        changes,
        diff_truncated,
    } = collection;
    if !is_git_repo {
        return Ok(GuardrailAuditReport {
            project_id: project.id.clone(),
            project_name: project.name.clone(),
            is_git_repo: false,
            target: effective_target,
            commit_hash: commit_hash.map(String::from),
            scanned_file_count: 0,
            summary: GuardrailAuditSummary::default(),
            findings: Vec::new(),
            doc_drift_advisories: Vec::new(),
            doc_l0_facts: Vec::new(),
            unmapped_vein_candidates: Vec::new(),
            advisory_slot: None,
            diff_truncated: false,
            audited_at,
        });
    }

    let scanned_file_count = changes.len();
    let mut findings: Vec<GuardrailAuditFinding> = Vec::new();

    // Active guardrails: every registered guardrail is evaluated (`human_locked` rules drive L1/L2/L3/L4).
    let active_guardrails: Vec<&ArchGuardrail> = project.arch_guardrails.iter().collect();

    // --- L1 (Critical) & L3 (Warning): Human-locked anchor integrity & touch alerts ---
    for g in &active_guardrails {
        if g.origin != GuardrailOrigin::HumanLocked {
            continue;
        }

        // First check if a Git rename/move relocated this locked anchor (`old_path == g.path`)
        if let Some(renamed_change) = changes.iter().find(|c| {
            c.old_path
                .as_deref()
                .is_some_and(|old| rel_eq(old, &g.path))
        }) {
            findings.push(GuardrailAuditFinding {
                level: GuardrailAuditLevel::L1SymbolBroken,
                severity: GuardrailAuditSeverity::Critical,
                guardrail_id: g.id.clone(),
                guardrail_title: g.title.clone(),
                file_path: g.path.clone(),
                renamed_to: Some(renamed_change.path.clone()),
                line_number: None,
                matched_pattern: None,
                line_snippet: None,
                message: format!(
                    "Locked guardrail anchor '{}' was renamed/moved to '{}' (guardrail: {}).",
                    g.path, renamed_change.path, g.title
                ),
            });
            continue;
        }

        let matching_change = changes.iter().find(|c| rel_eq(&c.path, &g.path));

        if let Some(change) = matching_change {
            let changed_path = change.path.as_str();
            let kind = &change.kind;
            if *kind == GitFileKind::Deleted {
                findings.push(GuardrailAuditFinding {
                    level: GuardrailAuditLevel::L1SymbolBroken,
                    severity: GuardrailAuditSeverity::Critical,
                    guardrail_id: g.id.clone(),
                    guardrail_title: g.title.clone(),
                    file_path: changed_path.to_string(),
                    renamed_to: None,
                    line_number: None,
                    matched_pattern: None,
                    line_snippet: None,
                    message: format!(
                        "Locked guardrail anchor file '{}' was deleted (guardrail: {}).",
                        changed_path, g.title
                    ),
                });
                continue;
            }

            // Run zero-token symbol evaluation on the touched locked file against the target revision:
            // - Workspace: live file on disk via `evaluate_guardrail`
            // - Staged: staged index blob via `git show :<path>`
            // - Commit: target commit blob via `git show <commit>:<path>`
            let is_symbol_broken = if effective_target == GuardrailAuditTarget::Workspace {
                let eval = evaluate_guardrail(project, g);
                if eval.freshness == GuardrailFreshness::Stale {
                    findings.push(GuardrailAuditFinding {
                        level: GuardrailAuditLevel::L1SymbolBroken,
                        severity: GuardrailAuditSeverity::Critical,
                        guardrail_id: g.id.clone(),
                        guardrail_title: g.title.clone(),
                        file_path: changed_path.to_string(),
                        renamed_to: None,
                        line_number: None,
                        matched_pattern: None,
                        line_snippet: None,
                        message: format!(
                            "Locked guardrail anchor '{}' became STALE ({}).",
                            changed_path,
                            eval.stale_reason
                                .unwrap_or_else(|| "missing bound symbols".to_string())
                        ),
                    });
                    true
                } else {
                    false
                }
            } else if !g.symbols.is_empty() {
                match read_git_blob_text_for_symbol_check(project, &g.path, commit_hash) {
                    Some(Ok(text)) => {
                        let missing: Vec<&str> = g
                            .symbols
                            .iter()
                            .filter(|sym| !symbol_exists_in_source(&g.path, &text, sym))
                            .map(String::as_str)
                            .collect();
                        if !missing.is_empty() {
                            findings.push(GuardrailAuditFinding {
                                level: GuardrailAuditLevel::L1SymbolBroken,
                                severity: GuardrailAuditSeverity::Critical,
                                guardrail_id: g.id.clone(),
                                guardrail_title: g.title.clone(),
                                file_path: changed_path.to_string(),
                                renamed_to: None,
                                line_number: None,
                                matched_pattern: None,
                                line_snippet: None,
                                message: format!(
                                    "Locked guardrail anchor '{}' became STALE (missing bound symbol(s): {}).",
                                    changed_path,
                                    missing.join(", ")
                                ),
                            });
                            true
                        } else {
                            false
                        }
                    }
                    Some(Err(reason)) => {
                        findings.push(GuardrailAuditFinding {
                            level: GuardrailAuditLevel::L1SymbolBroken,
                            severity: GuardrailAuditSeverity::Critical,
                            guardrail_id: g.id.clone(),
                            guardrail_title: g.title.clone(),
                            file_path: changed_path.to_string(),
                            renamed_to: None,
                            line_number: None,
                            matched_pattern: None,
                            line_snippet: None,
                            message: format!(
                                "Locked guardrail anchor '{}' could not verify bound symbols ({}).",
                                changed_path, reason
                            ),
                        });
                        true
                    }
                    None => false,
                }
            } else {
                false
            };

            if !is_symbol_broken {
                findings.push(GuardrailAuditFinding {
                    level: GuardrailAuditLevel::L3CoreAnchorTouched,
                    severity: GuardrailAuditSeverity::Warning,
                    guardrail_id: g.id.clone(),
                    guardrail_title: g.title.clone(),
                    file_path: changed_path.to_string(),
                    renamed_to: None,
                    line_number: None,
                    matched_pattern: None,
                    line_snippet: None,
                    message: format!(
                        "Advisory (non-blocking L3): Modified human_locked guardrail anchor '{}' — normal for intentional extensions/refactors; verify contract '{}' is preserved (do NOT duplicate code elsewhere just to avoid L3).",
                        changed_path, g.title
                    ),
                });
            }
        }

        // Rust companion submodule L3 advisory: touching `foo/bar.rs` owned by locked facade `foo.rs`
        // emits a non-blocking L3 review notice (skipping test files).
        for sub_change in &changes {
            if is_test_file_path(&sub_change.path) {
                continue;
            }
            if rust_facade_owns_submodule(&g.path, &sub_change.path) {
                findings.push(GuardrailAuditFinding {
                    level: GuardrailAuditLevel::L3CoreAnchorTouched,
                    severity: GuardrailAuditSeverity::Warning,
                    guardrail_id: g.id.clone(),
                    guardrail_title: g.title.clone(),
                    file_path: sub_change.path.clone(),
                    renamed_to: None,
                    line_number: None,
                    matched_pattern: None,
                    line_snippet: None,
                    message: format!(
                        "Advisory (non-blocking L3): Modified companion submodule '{}' of locked Rust facade '{}' — verify contract '{}' is preserved.",
                        sub_change.path, g.path, g.title
                    ),
                });
            }
        }
    }

    // --- L2 (High): Scan Git Diff added lines (`+`) against `human_locked` `forbidden_patterns` ---
    // Routed through the unified `CompiledFileL2Matcher` (human_locked only, comment-stripped,
    // adjacent 2-line window scan, test-file exempt, self-anchor + Rust companion submodule exempt).
    for change in &changes {
        if change.added_lines.is_empty() {
            continue;
        }
        let matcher = CompiledFileL2Matcher::for_file(project, &change.path);
        if matcher.is_empty() {
            continue;
        }
        let mut hits_by_rule: HashMap<&str, usize> = HashMap::new();
        let mut prev_added: Option<(usize, &str)> = None;
        for (line_no, line_text) in &change.added_lines {
            for (g, raw_pat) in
                matcher.match_added_line_with_prev(prev_added, *line_no, line_text)
            {
                let count = hits_by_rule.entry(g.id.as_str()).or_insert(0);
                if *count >= MAX_FINDINGS_PER_RULE_PER_FILE {
                    continue;
                }
                *count += 1;
                findings.push(GuardrailAuditFinding {
                    level: GuardrailAuditLevel::L2ForbiddenPattern,
                    severity: GuardrailAuditSeverity::High,
                    guardrail_id: g.id.clone(),
                    guardrail_title: g.title.clone(),
                    file_path: change.path.clone(),
                    renamed_to: None,
                    line_number: Some(*line_no),
                    matched_pattern: Some(raw_pat.clone()),
                    line_snippet: Some(truncate_snippet(line_text)),
                    message: format!(
                        "Added line matches forbidden pattern `{}` (guardrail `{}`: {}).",
                        raw_pat, g.id, g.title
                    ),
                });
            }
            prev_added = Some((*line_no, line_text.as_str()));
        }
    }

    // --- L4 (Info): Cross-scope drift relative to active `in_progress` todos ---
    // Aggregated strictly per drifted scope (at most 1 advisory per scope) to avoid
    // N_files x M_guardrails Cartesian noise during multi-file work.
    let active_todo_paths: Vec<&str> = project
        .todos
        .iter()
        .filter(|t| t.status == TodoStatus::InProgress)
        .filter_map(|t| t.node_path.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();

    if !active_todo_paths.is_empty() {
        struct ScopeDriftBucket<'a> {
            files: BTreeSet<String>,
            guardrails: Vec<&'a ArchGuardrail>,
        }
        let mut drifted_scopes: BTreeMap<String, ScopeDriftBucket<'_>> = BTreeMap::new();

        for g in &active_guardrails {
            if g.origin != GuardrailOrigin::HumanLocked {
                continue;
            }
            let Some(scope) = g.scope.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
                continue; // Global guardrails are always in scope
            };
            let covered_by_active_todo = active_todo_paths
                .iter()
                .any(|tp| guardrail_matches_scope(g, Some(tp)));
            if covered_by_active_todo {
                continue;
            }
            for change in &changes {
                if guardrail_matches_scope(g, Some(&change.path)) {
                    let bucket = drifted_scopes
                        .entry(scope.to_string())
                        .or_insert_with(|| ScopeDriftBucket {
                            files: BTreeSet::new(),
                            guardrails: Vec::new(),
                        });
                    bucket.files.insert(change.path.clone());
                    if !bucket.guardrails.iter().any(|existing| existing.id == g.id) {
                        bucket.guardrails.push(g);
                    }
                }
            }
        }

        for (scope, bucket) in drifted_scopes {
            let Some(first_gr) = bucket.guardrails.first() else {
                continue;
            };
            let file_count = bucket.files.len();
            let sample_files: Vec<String> = bucket.files.iter().take(3).cloned().collect();
            let sample_text = if file_count > 3 {
                format!("{} (+{} more)", sample_files.join(", "), file_count - 3)
            } else {
                sample_files.join(", ")
            };
            findings.push(GuardrailAuditFinding {
                level: GuardrailAuditLevel::L4CrossScopeDrift,
                severity: GuardrailAuditSeverity::Info,
                guardrail_id: first_gr.id.clone(),
                guardrail_title: format!(
                    "scope '{}' ({} locked guardrail{})",
                    scope,
                    bucket.guardrails.len(),
                    if bucket.guardrails.len() == 1 { "" } else { "s" }
                ),
                file_path: sample_files.first().cloned().unwrap_or_else(|| scope.clone()),
                renamed_to: None,
                line_number: None,
                matched_pattern: None,
                line_snippet: None,
                message: format!(
                    "Advisory (non-blocking L4): {} changed file(s) ({}) touch locked scope '{}' outside active in_progress todo scope(s).",
                    file_count, sample_text, scope
                ),
            });
        }
    }

    // Deterministic ordering: Critical -> High -> Warning -> Info, then file/line/id
    findings.sort_by(|a, b| {
        b.severity
            .cmp(&a.severity)
            .then_with(|| a.file_path.cmp(&b.file_path))
            .then_with(|| a.line_number.cmp(&b.line_number))
            .then_with(|| a.guardrail_id.cmp(&b.guardrail_id))
    });

    let mut summary = GuardrailAuditSummary {
        total: findings.len(),
        ..Default::default()
    };
    for f in &findings {
        match f.severity {
            GuardrailAuditSeverity::Critical => summary.critical += 1,
            GuardrailAuditSeverity::High => summary.high += 1,
            GuardrailAuditSeverity::Warning => summary.warning += 1,
            GuardrailAuditSeverity::Info => summary.info += 1,
        }
    }
    summary.blocking_count = summary.critical + summary.high;
    summary.passed = summary.blocking_count == 0;

    let doc_drift_advisories = detect_doc_drift(project, &changes);
    let doc_l0_facts = collect_doc_l0_facts_delta(project, &changes);
    let unmapped_vein_candidates = detect_unmapped_vein_candidates(project, &changes);
    let advisory_slot = build_audit_advisory_slot(project, &unmapped_vein_candidates);

    Ok(GuardrailAuditReport {
        project_id: project.id.clone(),
        project_name: project.name.clone(),
        is_git_repo: true,
        target: effective_target,
        commit_hash: commit_hash.map(String::from),
        scanned_file_count,
        summary,
        findings,
        doc_drift_advisories,
        doc_l0_facts,
        unmapped_vein_candidates,
        advisory_slot,
        diff_truncated,
        audited_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git_ops::test_run_git_helper as run_git_test;
    use crate::models::{IdeSyncConfig, TodoItem, TodoPriority};
    use std::fs;
    use uuid::Uuid;

    #[test]
    fn four_level_guardrails_audit_detects_l1_l2_l3_l4_and_exempts_self_anchor() {
        let tmp = std::env::temp_dir().join(format!("ambervein_audit_{}", Uuid::new_v4()));
        fs::create_dir_all(tmp.join("crates/core")).unwrap();
        fs::create_dir_all(tmp.join("web/src")).unwrap();

        fs::write(
            tmp.join("crates/core/git_ops.rs"),
            "pub fn inspect_git() {\n    let _ = Command::new(\"git\");\n}\n",
        )
        .unwrap();
        fs::write(
            tmp.join("crates/core/other.rs"),
            "pub fn ok_helper() {}\n",
        )
        .unwrap();
        fs::write(
            tmp.join("web/src/api.ts"),
            "export function callBackendApi() { return fetch('/api/ping'); }\n",
        )
        .unwrap();
        fs::write(
            tmp.join("web/src/view.tsx"),
            "export const View = () => null;\n",
        )
        .unwrap();

        run_git_test(&tmp, &["init"]);
        run_git_test(&tmp, &["add", "."]);
        run_git_test(&tmp, &["commit", "-m", "initial"]);

        let proj = Project {
            id: "audit-demo".to_string(),
            name: "AuditDemo".to_string(),
            root_path: tmp.to_string_lossy().to_string(),
            template_id: "software_dev".to_string(),
            description: String::new(),
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
            ignore_patterns: vec![],
            stages: vec![],
            reviews: vec![],
            todos: vec![TodoItem {
                id: "td-1".to_string(),
                title: "Refactor web view".to_string(),
                node_path: Some("web/src/view.tsx".to_string()),
                stage_id: None,
                status: TodoStatus::InProgress,
                priority: TodoPriority::High,
                assignee: "AI".to_string(),
                start_date: None,
                due_date: None,
                tags: vec![],
                context: None,
                review_id: None,
                commit_hash: None,
                dispatch_mode: None,
                claimed_by: None,
                claimed_at: None,
                worktree_branch: None,
                related_docs: vec![],
                verification_matrix: vec![],
                review_pins: vec![],
                evidences: vec![],
                created_at: "2026-01-01T00:00:00Z".to_string(),
                updated_at: "2026-01-01T00:00:00Z".to_string(),
            }],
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
            arch_guardrails: vec![
                ArchGuardrail {
                    id: "gr-git".to_string(),
                    title: "受控 Git 封装".to_string(),
                    why_it_matters: "防止黑框和注入".to_string(),
                    path: "crates/core/git_ops.rs".to_string(),
                    symbols: vec!["inspect_git".to_string()],
                    scope: Some("crates".to_string()),
                    when_to_use: "Git 子进程".to_string(),
                    anti_pattern: "禁在其他模块裸起 Command::new(\"git\")".to_string(),
                    forbidden_patterns: vec!["Command::new(\"git\")".to_string()],
                    origin: GuardrailOrigin::HumanLocked,
                    supersedes: vec![],
                    created_at: "2026-01-01T00:00:00Z".to_string(),
                    updated_at: "2026-01-01T00:00:00Z".to_string(),
                },
                ArchGuardrail {
                    id: "gr-api".to_string(),
                    title: "统一 API 通道".to_string(),
                    why_it_matters: "桌面端会裂图失败".to_string(),
                    path: "web/src/api.ts".to_string(),
                    symbols: vec!["callBackendApi".to_string()],
                    scope: Some("web".to_string()),
                    when_to_use: "前后端请求".to_string(),
                    anti_pattern: "禁裸调 fetch('/api/')".to_string(),
                    forbidden_patterns: vec!["re:fetch\\(['\"]/api/".to_string()],
                    origin: GuardrailOrigin::HumanLocked,
                    supersedes: vec![],
                    created_at: "2026-01-01T00:00:00Z".to_string(),
                    updated_at: "2026-01-01T00:00:00Z".to_string(),
                },
            ],
            causal_veins: vec![],
            guardrail_changelog: vec![],
            ide_sync: IdeSyncConfig::default(),
            alias_language: None,
            git_sync_enabled: false,
        };

        // Introduce:
        // 1) L3 on `crates/core/git_ops.rs` (legitimate edit keeping `inspect_git`, self-exempt from L2)
        // 2) L2 + L4 on `crates/core/other.rs` (adds forbidden `Command::new("git")` AND crosses out of `web` todo scope!)
        // 3) L1 on `web/src/api.ts` (renames `api` -> `apiBroken` breaking bound symbol!)
        // 4) L2 (regex) on `web/src/view.tsx` (adds `fetch('/api/hack')`)
        fs::write(
            tmp.join("crates/core/git_ops.rs"),
            "pub fn inspect_git() {\n    let _ = Command::new(\"git\");\n    let _ = 1;\n}\n",
        )
        .unwrap();
        fs::write(
            tmp.join("crates/core/other.rs"),
            "pub fn ok_helper() {\n    let _ = Command::new(\"git\");\n}\n",
        )
        .unwrap();
        fs::write(
            tmp.join("web/src/api.ts"),
            "export function callBackendBroken() { return fetch('/api/ping'); }\n",
        )
        .unwrap();
        fs::write(
            tmp.join("web/src/view.tsx"),
            "export const View = () => fetch('/api/hack');\n",
        )
        .unwrap();

        let report = audit_project_guardrails(&proj, GuardrailAuditTarget::Workspace, None).unwrap();
        assert!(report.is_git_repo);
        assert!(!report.summary.passed);
        assert_eq!(report.summary.blocking_count, 3);
        assert_eq!(report.summary.critical, 1, "L1 broken symbol on api.ts");
        assert_eq!(report.summary.high, 2, "L2 literal on other.rs + L2 regex on view.tsx (git_ops.rs self-exempt)");
        assert_eq!(report.summary.warning, 1, "L3 anchor touched on git_ops.rs (api.ts escalated to L1)");
        // L4 aggregates both changed `crates/*` files into a single scope-level advisory (not N x M Cartesian noise)
        assert_eq!(report.summary.info, 1, "L4 aggregated to 1 advisory for drifted scope 'crates'");
        let l4 = report
            .findings
            .iter()
            .find(|f| f.level == GuardrailAuditLevel::L4CrossScopeDrift)
            .unwrap();
        assert!(l4.message.contains("2 changed file(s)"));
        assert!(l4.message.contains("non-blocking L4"));

        // Verify L3-only changes still report `passed == true` (non-blocking)
        run_git_test(&tmp, &["add", "crates/core/git_ops.rs"]);
        let l3_only = audit_project_guardrails(&proj, GuardrailAuditTarget::Staged, None).unwrap();
        assert!(l3_only.summary.passed, "L3/L4 advisories must NOT fail audit");
        assert_eq!(l3_only.summary.blocking_count, 0);
        assert_eq!(l3_only.summary.warning, 1);

        // Verify `--staged` mode isolates staged L2 violation
        run_git_test(&tmp, &["reset", "HEAD", "crates/core/git_ops.rs"]);
        run_git_test(&tmp, &["add", "web/src/view.tsx"]);
        let staged_report =
            audit_project_guardrails(&proj, GuardrailAuditTarget::Staged, None).unwrap();
        assert_eq!(staged_report.scanned_file_count, 1);
        assert!(!staged_report.summary.passed);
        assert_eq!(staged_report.summary.blocking_count, 1);
        assert_eq!(staged_report.summary.high, 1);
        assert_eq!(staged_report.summary.critical, 0);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn validate_forbidden_patterns_rejects_empty_regex() {
        assert!(validate_forbidden_patterns(vec!["re:".to_string()]).is_err());
        assert!(validate_forbidden_patterns(vec!["re:   ".to_string()]).is_err());
        assert!(CompiledPattern::compile("re:").is_err());
        assert!(CompiledPattern::compile("re:\t ").is_err());
        let ok = validate_forbidden_patterns(vec!["re:foo\\(".to_string(), "bar".to_string()]).unwrap();
        assert_eq!(ok, vec!["re:foo\\(", "bar"]);
    }

    #[test]
    fn staged_and_commit_audit_catch_l1_broken_bound_symbols() {
        let tmp = std::env::temp_dir().join(format!("ambervein_audit_staged_l1_{}", Uuid::new_v4()));
        fs::create_dir_all(tmp.join("src")).unwrap();
        run_git_test(&tmp, &["init"]);
        run_git_test(&tmp, &["config", "user.email", "test@ambervein.local"]);
        run_git_test(&tmp, &["config", "user.name", "Test"]);
        run_git_test(&tmp, &["config", "commit.gpgsign", "false"]);

        fs::write(tmp.join("src/anchor.rs"), "pub fn stable_api() -> usize { 1 }\n").unwrap();
        run_git_test(&tmp, &["add", "."]);
        run_git_test(&tmp, &["commit", "-m", "init"]);

        let proj = Project {
            id: "p-staged-l1".to_string(),
            name: "StagedL1Test".to_string(),
            root_path: tmp.to_string_lossy().to_string(),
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
            arch_guardrails: vec![ArchGuardrail {
                id: "gr-anchor".to_string(),
                title: "Core Anchor".to_string(),
                why_it_matters: "Stable public contract".to_string(),
                path: "src/anchor.rs".to_string(),
                symbols: vec!["stable_api".to_string()],
                scope: Some("src".to_string()),
                when_to_use: "API changes".to_string(),
                anti_pattern: "Do not remove stable_api".to_string(),
                forbidden_patterns: vec![],
                origin: GuardrailOrigin::HumanLocked,
                supersedes: vec![],
                created_at: "2026-01-01T00:00:00Z".to_string(),
                updated_at: "2026-01-01T00:00:00Z".to_string(),
            }],
            causal_veins: vec![],
            guardrail_changelog: vec![],
            ide_sync: IdeSyncConfig::default(),
            alias_language: None,
            git_sync_enabled: false,
        };

        // Rename bound symbol and stage it
        fs::write(tmp.join("src/anchor.rs"), "pub fn renamed_api() -> usize { 1 }\n").unwrap();
        run_git_test(&tmp, &["add", "src/anchor.rs"]);

        // Restore working tree copy without re-staging: Staged mode MUST inspect the index blob!
        fs::write(tmp.join("src/anchor.rs"), "pub fn stable_api() -> usize { 2 }\n").unwrap();

        let staged_report =
            audit_project_guardrails(&proj, GuardrailAuditTarget::Staged, None).unwrap();
        assert!(
            !staged_report.summary.passed,
            "staged audit must fail when bound symbol is missing from staged blob"
        );
        assert_eq!(staged_report.summary.critical, 1);
        assert_eq!(staged_report.summary.blocking_count, 1);
        assert_eq!(staged_report.findings[0].level, GuardrailAuditLevel::L1SymbolBroken);

        // Commit the staged broken change and verify Commit mode also catches L1SymbolBroken
        run_git_test(&tmp, &["commit", "-m", "break anchor"]);
        let head = crate::git_ops::read_head_commit_hash(&tmp).unwrap();
        let commit_report =
            audit_project_guardrails(&proj, GuardrailAuditTarget::Commit, Some(&head)).unwrap();
        assert!(
            !commit_report.summary.passed,
            "commit audit must fail when bound symbol is missing in commit blob"
        );
        assert_eq!(commit_report.summary.critical, 1);
        assert_eq!(commit_report.findings[0].level, GuardrailAuditLevel::L1SymbolBroken);
        assert!(!commit_report.diff_truncated);

        // Oversized untracked file (>512 KiB) triggers diff_truncated = true
        fs::write(tmp.join("src/huge_untracked.txt"), "x\n".repeat(300_000)).unwrap();
        let trunc_report =
            audit_project_guardrails(&proj, GuardrailAuditTarget::Workspace, None).unwrap();
        assert!(
            trunc_report.diff_truncated,
            "oversized untracked file must mark diff_truncated = true"
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    fn make_base_project(root: &std::path::Path, guardrails: Vec<ArchGuardrail>, todos: Vec<TodoItem>) -> Project {
        Project {
            id: "audit-unit".to_string(),
            name: "AuditUnit".to_string(),
            root_path: root.to_string_lossy().to_string(),
            template_id: "software_dev".to_string(),
            description: String::new(),
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
            ignore_patterns: vec![],
            stages: vec![],
            reviews: vec![],
            todos,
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
            ide_sync: IdeSyncConfig::default(),
            alias_language: None,
            git_sync_enabled: false,
        }
    }

    fn make_guardrail(
        id: &str,
        path: &str,
        symbols: Vec<&str>,
        scope: Option<&str>,
        forbidden_patterns: Vec<&str>,
        origin: GuardrailOrigin,
    ) -> ArchGuardrail {
        ArchGuardrail {
            id: id.to_string(),
            title: format!("Guardrail {}", id),
            why_it_matters: "Invariant".to_string(),
            path: path.to_string(),
            symbols: symbols.into_iter().map(String::from).collect(),
            scope: scope.map(String::from),
            when_to_use: "Always".to_string(),
            anti_pattern: "Do not bypass".to_string(),
            forbidden_patterns: forbidden_patterns.into_iter().map(String::from).collect(),
            origin,
            supersedes: vec![],
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        }
    }

    fn make_todo(id: &str, node_path: Option<&str>, status: TodoStatus) -> TodoItem {
        TodoItem {
            id: id.to_string(),
            title: format!("Todo {}", id),
            node_path: node_path.map(String::from),
            stage_id: None,
            status,
            priority: TodoPriority::Medium,
            assignee: "AI".to_string(),
            start_date: None,
            due_date: None,
            tags: vec![],
            context: None,
            review_id: None,
            commit_hash: None,
            dispatch_mode: None,
            claimed_by: None,
            claimed_at: None,
            worktree_branch: None,
            related_docs: vec![],
            verification_matrix: vec![],
            review_pins: vec![],
            evidences: vec![],
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        }
    }

    #[test]
    fn validate_forbidden_patterns_trims_deduplicates_skips_empty_and_rejects_bad_regex() {
        let cleaned = validate_forbidden_patterns(vec![
            "   ".to_string(),
            "".to_string(),
            "  Command::new(\"git\")  ".to_string(),
            "Command::new(\"git\")".to_string(),
            "re:fetch\\(['\"]/api/".to_string(),
            "  re:fetch\\(['\"]/api/ ".to_string(),
            "[literal]*(not_regex)+".to_string(),
        ])
        .unwrap();
        assert_eq!(
            cleaned,
            vec![
                "Command::new(\"git\")",
                "re:fetch\\(['\"]/api/",
                "[literal]*(not_regex)+",
            ]
        );

        let err = validate_forbidden_patterns(vec!["re:[unclosed(".to_string()]).unwrap_err();
        assert!(matches!(err, StoreError::RuleViolation(_)));
        assert!(err.to_string().contains("Invalid regex pattern"));

        // BUG-05 fixed: bare "re:" and whitespace-only regex are rejected as RuleViolation.
        let bare_re_err = validate_forbidden_patterns(vec!["re:".to_string()]).unwrap_err();
        assert!(matches!(bare_re_err, StoreError::RuleViolation(_)));
        let blank_re_err = validate_forbidden_patterns(vec!["re:   ".to_string()]).unwrap_err();
        assert!(matches!(blank_re_err, StoreError::RuleViolation(_)));
    }

    #[test]
    fn truncate_snippet_handles_ascii_and_multibyte_utf8_boundaries() {
        assert_eq!(truncate_snippet("   let x = 1;  "), "let x = 1;");

        let exact_160 = "a".repeat(MAX_SNIPPET_CHARS);
        assert_eq!(truncate_snippet(&exact_160), exact_160);

        let over_ascii = "b".repeat(MAX_SNIPPET_CHARS + 20);
        let truncated_ascii = truncate_snippet(&over_ascii);
        assert_eq!(truncated_ascii.chars().count(), MAX_SNIPPET_CHARS + 1);
        assert!(truncated_ascii.ends_with('…'));

        let over_cjk = "测".repeat(MAX_SNIPPET_CHARS + 10);
        let truncated_cjk = truncate_snippet(&over_cjk);
        assert_eq!(truncated_cjk.chars().count(), MAX_SNIPPET_CHARS + 1);
        assert!(truncated_cjk.ends_with('…'));
    }

    #[test]
    fn compiled_file_l2_matcher_respects_scope_self_anchor_2line_join_and_single_hit_per_rule() {
        let tmp = std::env::temp_dir().join(format!("ambervein_l2_matcher_{}", Uuid::new_v4()));
        fs::create_dir_all(tmp.join("src")).unwrap();
        fs::write(tmp.join("src/anchor.rs"), "pub fn safe() {}\n").unwrap();
        fs::write(tmp.join("src/caller.rs"), "pub fn call() {}\n").unwrap();

        let g_file_anchor = make_guardrail(
            "gr-file",
            "src/anchor.rs",
            vec!["safe"],
            Some("src"),
            vec!["RAW_CALL", "re:RAW_\\w+", "re:Command::new\\(\\s*\"git\"\\s*\\)", "re:[bad_regex"],
            GuardrailOrigin::HumanLocked,
        );
        let g_dir_anchor = make_guardrail(
            "gr-dir",
            "src",
            vec![],
            Some("src"),
            vec!["RAW_CALL"],
            GuardrailOrigin::HumanLocked,
        );
        let g_ai_draft = make_guardrail(
            "gr-ai-draft",
            "src/ai.rs",
            vec![],
            Some("src"),
            vec!["RAW_CALL"],
            GuardrailOrigin::AiDiscovered,
        );
        let g_other_scope = make_guardrail(
            "gr-other",
            "web/api.ts",
            vec![],
            Some("web"),
            vec!["RAW_CALL"],
            GuardrailOrigin::HumanLocked,
        );

        let proj = make_base_project(
            &tmp,
            vec![g_file_anchor, g_dir_anchor, g_ai_draft, g_other_scope],
            vec![],
        );

        // Anchor file itself is exempt from `gr-file`, still audited by directory-anchored `gr-dir`
        let anchor_matcher = CompiledFileL2Matcher::for_file(&proj, "src/anchor.rs");
        let anchor_hits = anchor_matcher.match_added_line("let _ = RAW_CALL();");
        let anchor_ids: Vec<&str> = anchor_hits.iter().map(|(g, _)| g.id.as_str()).collect();
        assert_eq!(anchor_ids, vec!["gr-dir"]);

        // Rust companion submodule `src/anchor/sub.rs` is exempt from `gr-file` (still hits `gr-dir`)
        let submod_matcher = CompiledFileL2Matcher::for_file(&proj, "src/anchor/sub.rs");
        let submod_hits = submod_matcher.match_added_line("let _ = RAW_CALL();");
        let submod_ids: Vec<&str> = submod_hits.iter().map(|(g, _)| g.id.as_str()).collect();
        assert_eq!(submod_ids, vec!["gr-dir"]);

        // TS file anchor MUST NOT exempt sibling directory `web/api/sub.ts`
        let ts_sub_matcher = CompiledFileL2Matcher::for_file(&proj, "web/api/sub.ts");
        let ts_sub_hits = ts_sub_matcher.match_added_line("const x = RAW_CALL();");
        assert_eq!(ts_sub_hits.len(), 1);
        assert_eq!(ts_sub_hits[0].0.id, "gr-other");

        // Regular caller file hits `gr-file` and `gr-dir`, NEVER unlocked `gr-ai-draft`
        let caller_matcher = CompiledFileL2Matcher::for_file(&proj, "src/caller.rs");
        let caller_hits = caller_matcher.match_added_line("let _ = RAW_CALL();");
        let ids: Vec<&str> = caller_hits.iter().map(|(g, _)| g.id.as_str()).collect();
        assert_eq!(ids, vec!["gr-file", "gr-dir"]);
        assert_eq!(caller_hits[0].1, "RAW_CALL");

        // Adjacent 2-line split bypass is caught (non-adjacent lines are NOT joined)
        let two_line_hits = caller_matcher.match_added_line_with_prev(
            Some((10, "    let _ = Command::new(")),
            11,
            "        \"git\")",
        );
        assert_eq!(two_line_hits.len(), 1);
        assert_eq!(two_line_hits[0].0.id, "gr-file");

        let non_adjacent = caller_matcher.match_added_line_with_prev(
            Some((10, "    let _ = Command::new(")),
            13,
            "        \"git\")",
        );
        assert!(non_adjacent.is_empty());

        // Comments mentioning forbidden patterns are ignored
        assert!(caller_matcher.match_added_line("// do not use RAW_CALL()").is_empty());
        assert!(caller_matcher.match_added_line("/* RAW_CALL() */").is_empty());

        // Test files are exempt from L2 blocking noise
        let test_matcher = CompiledFileL2Matcher::for_file(&proj, "src/tests.rs");
        assert!(test_matcher.match_added_line("let _ = RAW_CALL();").is_empty());

        // Clean line returns no hits
        assert!(caller_matcher.match_added_line("let ok = 42;").is_empty());

        // Non-ASCII filenames must NEVER panic
        for cjk_path in ["src/核.c", "src/说明.h", "src/草稿v1", "docs/中文a"] {
            let m = CompiledFileL2Matcher::for_file(&proj, cjk_path);
            let _ = m.match_added_line("let ok = 1;");
        }

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn audit_non_git_directory_returns_clean_non_git_report() {
        let tmp = std::env::temp_dir().join(format!("ambervein_nongit_audit_{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();
        let proj = make_base_project(&tmp, vec![], vec![]);

        let report = audit_project_guardrails(&proj, GuardrailAuditTarget::Workspace, None).unwrap();
        assert!(!report.is_git_repo);
        assert_eq!(report.target, GuardrailAuditTarget::Workspace);
        assert_eq!(report.scanned_file_count, 0);
        assert!(report.summary.passed);
        assert_eq!(report.summary.blocking_count, 0);
        assert!(report.findings.is_empty());
        assert!(report.doc_drift_advisories.is_empty());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn audit_l1_deleted_locked_anchor_and_ai_discovered_origin_boundaries() {
        let tmp = std::env::temp_dir().join(format!("ambervein_audit_del_{}", Uuid::new_v4()));
        fs::create_dir_all(tmp.join("src")).unwrap();
        fs::write(tmp.join("src/locked_core.rs"), "pub fn lock_fn() {}\n").unwrap();
        fs::write(tmp.join("src/ai_core.rs"), "pub fn ai_fn() {}\n").unwrap();
        fs::write(tmp.join("src/caller.rs"), "pub fn ok() {}\n").unwrap();

        run_git_test(&tmp, &["init"]);
        run_git_test(&tmp, &["add", "."]);
        run_git_test(&tmp, &["commit", "-m", "init"]);

        let proj = make_base_project(
            &tmp,
            vec![
                make_guardrail(
                    "gr-locked",
                    "src/locked_core.rs",
                    vec!["lock_fn"],
                    Some("src"),
                    vec![],
                    GuardrailOrigin::HumanLocked,
                ),
                make_guardrail(
                    "gr-ai",
                    "src/ai_core.rs",
                    vec!["ai_fn"],
                    Some("src"),
                    vec!["FORBIDDEN_AI_PAT"],
                    GuardrailOrigin::AiDiscovered,
                ),
            ],
            vec![make_todo("td-other", Some("docs/spec.md"), TodoStatus::InProgress)],
        );

        // Delete both anchors and violate ai_discovered L2 pattern in caller.rs
        fs::remove_file(tmp.join("src/locked_core.rs")).unwrap();
        fs::remove_file(tmp.join("src/ai_core.rs")).unwrap();
        fs::write(
            tmp.join("src/caller.rs"),
            "pub fn ok() { let _ = FORBIDDEN_AI_PAT; }\n",
        )
        .unwrap();

        let report = audit_project_guardrails(&proj, GuardrailAuditTarget::Workspace, None).unwrap();
        assert!(!report.summary.passed);
        // Only gr-locked produces L1 deletion (ai_discovered never triggers L1/L3/L4)
        assert_eq!(report.summary.critical, 1);
        let l1 = report
            .findings
            .iter()
            .find(|f| f.level == GuardrailAuditLevel::L1SymbolBroken)
            .unwrap();
        assert_eq!(l1.guardrail_id, "gr-locked");
        assert!(l1.message.contains("was deleted"));

        // ai_discovered L2 forbidden_patterns MUST NOT enforce blocking High findings
        // (Human Sovereignty: only human_locked guardrails trigger blocking L1/L2)
        assert_eq!(report.summary.high, 0);

        // No L3 for deleted locked anchor (already escalated to L1) and none for ai_discovered
        assert_eq!(report.summary.warning, 0);

        // Staged deletion also triggers L1 Critical
        run_git_test(&tmp, &["add", "-u", "src/locked_core.rs"]);
        let staged = audit_project_guardrails(&proj, GuardrailAuditTarget::Staged, None).unwrap();
        assert_eq!(staged.summary.critical, 1);
        assert!(!staged.summary.passed);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn audit_git_rename_of_locked_anchor_triggers_l1_across_workspace_staged_and_commit() {
        let tmp = std::env::temp_dir().join(format!("ambervein_audit_rename_{}", Uuid::new_v4()));
        fs::create_dir_all(tmp.join("src")).unwrap();
        fs::write(tmp.join("src/core_a.rs"), "pub fn critical_gate() -> usize { 42 }\n").unwrap();

        run_git_test(&tmp, &["init"]);
        run_git_test(&tmp, &["config", "user.email", "test@ambervein.local"]);
        run_git_test(&tmp, &["config", "user.name", "Test"]);
        run_git_test(&tmp, &["config", "commit.gpgsign", "false"]);
        run_git_test(&tmp, &["add", "."]);
        run_git_test(&tmp, &["commit", "-m", "init"]);

        let proj = make_base_project(
            &tmp,
            vec![make_guardrail(
                "gr-ren",
                "src/core_a.rs",
                vec!["critical_gate"],
                Some("src"),
                vec![],
                GuardrailOrigin::HumanLocked,
            )],
            vec![],
        );

        // `git mv` stages a rename (`2 R.` in porcelain v2, `R100` in name-status)
        run_git_test(&tmp, &["mv", "src/core_a.rs", "src/core_b.rs"]);

        let ws_rep = audit_project_guardrails(&proj, GuardrailAuditTarget::Workspace, None).unwrap();
        assert!(!ws_rep.summary.passed, "workspace audit MUST catch staged git mv on locked anchor");
        assert_eq!(ws_rep.summary.critical, 1);
        assert_eq!(ws_rep.findings[0].level, GuardrailAuditLevel::L1SymbolBroken);
        assert_eq!(ws_rep.findings[0].file_path, "src/core_a.rs");
        assert_eq!(ws_rep.findings[0].renamed_to.as_deref(), Some("src/core_b.rs"));

        let staged_rep = audit_project_guardrails(&proj, GuardrailAuditTarget::Staged, None).unwrap();
        assert!(!staged_rep.summary.passed, "staged audit MUST catch git mv on locked anchor");
        assert_eq!(staged_rep.summary.critical, 1);
        assert_eq!(staged_rep.findings[0].renamed_to.as_deref(), Some("src/core_b.rs"));

        run_git_test(&tmp, &["commit", "-m", "rename locked anchor"]);
        let head = crate::git_ops::read_head_commit_hash(&tmp).unwrap();
        let commit_rep =
            audit_project_guardrails(&proj, GuardrailAuditTarget::Commit, Some(&head)).unwrap();
        assert!(!commit_rep.summary.passed, "commit audit MUST catch git mv on locked anchor");
        assert_eq!(commit_rep.summary.critical, 1);
        assert_eq!(commit_rep.findings[0].renamed_to.as_deref(), Some("src/core_b.rs"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn audit_rust_companion_submodule_emits_l3_and_dry_run_verifies_self_anchor() {
        let tmp = std::env::temp_dir().join(format!("ambervein_audit_submod_{}", Uuid::new_v4()));
        fs::create_dir_all(tmp.join("src/git_ops")).unwrap();
        fs::write(tmp.join("src/git_ops.rs"), "pub mod cmd;\npub use cmd::run_git;\n").unwrap();
        fs::write(
            tmp.join("src/git_ops/cmd.rs"),
            "pub fn run_git() { let _ = Command::new(\"git\"); }\n",
        )
        .unwrap();
        fs::write(tmp.join("src/other.rs"), "pub fn helper() {}\n").unwrap();

        run_git_test(&tmp, &["init"]);
        run_git_test(&tmp, &["add", "."]);
        run_git_test(&tmp, &["commit", "-m", "init"]);

        let proj = make_base_project(
            &tmp,
            vec![make_guardrail(
                "gr-git-facade",
                "src/git_ops.rs",
                vec!["run_git"],
                Some("src"),
                vec!["re:Command::new\\(\\s*\"git\"\\s*\\)"],
                GuardrailOrigin::HumanLocked,
            )],
            vec![],
        );

        // 1. Dry-run verifies Anchor Self-Verified ✓ via Rust companion submodule `src/git_ops/cmd.rs`, with 0 scope hits
        let dry = dry_run_forbidden_patterns(
            &proj,
            "src/git_ops.rs",
            Some("src"),
            &[
                "re:Command::new\\(\\s*\"git\"\\s*\\)".to_string(),
                "NEVER_USED_TYPO".to_string(),
            ],
        )
        .unwrap();
        assert_eq!(dry.items.len(), 2);
        assert!(dry.items[0].anchor_self_verified);
        assert_eq!(dry.items[0].scope_hit_count, 0);
        assert!(!dry.items[1].anchor_self_verified);

        // 2. Modifying Rust companion submodule emits non-blocking L3 and stays exempt from L2
        fs::write(
            tmp.join("src/git_ops/cmd.rs"),
            "pub fn run_git() { let _ = Command::new(\"git\"); let _ = 1; }\n",
        )
        .unwrap();
        // 3. Multiline bypass in `src/other.rs` triggers blocking L2
        fs::write(
            tmp.join("src/other.rs"),
            "pub fn helper() {\n    let _ = Command::new(\n        \"git\");\n}\n",
        )
        .unwrap();

        let report = audit_project_guardrails(&proj, GuardrailAuditTarget::Workspace, None).unwrap();
        assert!(!report.summary.passed);
        assert_eq!(report.summary.high, 1, "2-line split bypass in src/other.rs must trigger L2");
        assert_eq!(report.summary.warning, 1, "Rust companion submodule edit must trigger L3");
        assert!(report.findings.iter().any(|f| {
            f.level == GuardrailAuditLevel::L3CoreAnchorTouched && f.file_path == "src/git_ops/cmd.rs"
        }));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn audit_l2_caps_findings_per_rule_per_file_at_five_and_truncates_long_snippets() {
        let tmp = std::env::temp_dir().join(format!("ambervein_audit_l2cap_{}", Uuid::new_v4()));
        fs::create_dir_all(tmp.join("src")).unwrap();
        fs::write(tmp.join("src/engine.rs"), "pub fn engine() {}\n").unwrap();
        fs::write(tmp.join("src/spam.rs"), "pub fn init() {}\n").unwrap();

        run_git_test(&tmp, &["init"]);
        run_git_test(&tmp, &["add", "."]);
        run_git_test(&tmp, &["commit", "-m", "init"]);

        let proj = make_base_project(
            &tmp,
            vec![make_guardrail(
                "gr-cap",
                "src/engine.rs",
                vec!["engine"],
                Some("src"),
                vec!["BAD_CALL"],
                GuardrailOrigin::HumanLocked,
            )],
            vec![],
        );

        let long_pad = "x".repeat(200);
        let mut spam_body = String::from("pub fn init() {\n");
        for i in 1..=8 {
            spam_body.push_str(&format!("    BAD_CALL(\"{}_{}\");\n", i, long_pad));
        }
        spam_body.push_str("}\n");
        fs::write(tmp.join("src/spam.rs"), spam_body).unwrap();

        let report = audit_project_guardrails(&proj, GuardrailAuditTarget::Workspace, None).unwrap();
        assert!(!report.summary.passed);
        assert_eq!(report.summary.high, MAX_FINDINGS_PER_RULE_PER_FILE);
        assert_eq!(report.findings.len(), MAX_FINDINGS_PER_RULE_PER_FILE);
        for (idx, f) in report.findings.iter().enumerate() {
            assert_eq!(f.level, GuardrailAuditLevel::L2ForbiddenPattern);
            assert_eq!(f.line_number, Some(idx + 2));
            let snippet = f.line_snippet.as_deref().unwrap();
            assert_eq!(snippet.chars().count(), MAX_SNIPPET_CHARS + 1);
            assert!(snippet.ends_with('…'));
        }

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn audit_l4_aggregation_sample_truncation_and_scope_coverage_rules() {
        let tmp = std::env::temp_dir().join(format!("ambervein_audit_l4_{}", Uuid::new_v4()));
        fs::create_dir_all(tmp.join("backend")).unwrap();
        fs::create_dir_all(tmp.join("frontend")).unwrap();
        fs::create_dir_all(tmp.join("shared")).unwrap();

        for i in 1..=5 {
            fs::write(tmp.join(format!("backend/f{}.rs", i)), "pub fn v0() {}\n").unwrap();
        }
        fs::write(tmp.join("frontend/app.ts"), "export const a = 1;\n").unwrap();
        fs::write(tmp.join("shared/global.rs"), "pub fn g() {}\n").unwrap();

        run_git_test(&tmp, &["init"]);
        run_git_test(&tmp, &["add", "."]);
        run_git_test(&tmp, &["commit", "-m", "init"]);

        // Two locked guardrails in `backend`, one in `frontend` (covered by active todo),
        // one global (`scope: None`, never drifts). Done/Todo tasks do NOT cover `backend`.
        let proj = make_base_project(
            &tmp,
            vec![
                make_guardrail(
                    "gr-be-1",
                    "backend/anchor1.rs",
                    vec![],
                    Some("backend"),
                    vec![],
                    GuardrailOrigin::HumanLocked,
                ),
                make_guardrail(
                    "gr-be-2",
                    "backend/anchor2.rs",
                    vec![],
                    Some("backend"),
                    vec![],
                    GuardrailOrigin::HumanLocked,
                ),
                make_guardrail(
                    "gr-fe",
                    "frontend/anchor.ts",
                    vec![],
                    Some("frontend"),
                    vec![],
                    GuardrailOrigin::HumanLocked,
                ),
                make_guardrail(
                    "gr-global",
                    "shared/anchor.rs",
                    vec![],
                    None,
                    vec![],
                    GuardrailOrigin::HumanLocked,
                ),
            ],
            vec![
                make_todo("td-fe", Some("frontend/app.ts"), TodoStatus::InProgress),
                make_todo("td-be-done", Some("backend/f1.rs"), TodoStatus::Done),
                make_todo("td-be-todo", Some("backend/f2.rs"), TodoStatus::Todo),
            ],
        );

        for i in 1..=5 {
            fs::write(tmp.join(format!("backend/f{}.rs", i)), "pub fn v1() {}\n").unwrap();
        }
        fs::write(tmp.join("frontend/app.ts"), "export const a = 2;\n").unwrap();
        fs::write(tmp.join("shared/global.rs"), "pub fn g() { let _ = 1; }\n").unwrap();

        let report = audit_project_guardrails(&proj, GuardrailAuditTarget::Workspace, None).unwrap();
        assert!(report.summary.passed);
        assert_eq!(report.summary.info, 1, "Only uncovered 'backend' scope should emit L4");
        let l4 = &report.findings[0];
        assert_eq!(l4.level, GuardrailAuditLevel::L4CrossScopeDrift);
        assert!(l4.guardrail_title.contains("2 locked guardrails"));
        assert!(l4.message.contains("5 changed file(s)"));
        assert!(l4.message.contains("(+2 more)"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn audit_commit_target_inspects_specific_commit_and_staged_symbol_behavior() {
        let tmp = std::env::temp_dir().join(format!("ambervein_audit_commit_{}", Uuid::new_v4()));
        fs::create_dir_all(tmp.join("src")).unwrap();
        fs::write(tmp.join("src/anchor.rs"), "pub fn stable_api() {}\n").unwrap();
        fs::write(tmp.join("src/caller.rs"), "pub fn ok() {}\n").unwrap();

        run_git_test(&tmp, &["init"]);
        run_git_test(&tmp, &["add", "."]);
        run_git_test(&tmp, &["commit", "-m", "initial"]);

        // Make a commit introducing L2 + L3 (touching anchor while keeping symbol + adding forbidden pattern)
        fs::write(
            tmp.join("src/anchor.rs"),
            "pub fn stable_api() { /* updated */ }\n",
        )
        .unwrap();
        fs::write(
            tmp.join("src/caller.rs"),
            "pub fn ok() { let _ = RAW_SECRET_BYPASS(); }\n",
        )
        .unwrap();
        run_git_test(&tmp, &["add", "."]);
        run_git_test(&tmp, &["commit", "-m", "introduce l2 and l3"]);

        let head_hash = crate::git_ops::read_head_commit_hash(&tmp).unwrap();

        let proj = make_base_project(
            &tmp,
            vec![make_guardrail(
                "gr-anchor",
                "src/anchor.rs",
                vec!["stable_api"],
                Some("src"),
                vec!["RAW_SECRET_BYPASS"],
                GuardrailOrigin::HumanLocked,
            )],
            vec![],
        );

        // Even with clean working tree and Workspace passed as target, `commit_hash: Some(...)` forces Commit target
        let commit_report =
            audit_project_guardrails(&proj, GuardrailAuditTarget::Workspace, Some(&head_hash))
                .unwrap();
        assert_eq!(commit_report.target, GuardrailAuditTarget::Commit);
        assert_eq!(commit_report.commit_hash.as_deref(), Some(head_hash.as_str()));
        assert!(!commit_report.summary.passed);
        assert_eq!(commit_report.summary.high, 1);
        assert_eq!(commit_report.summary.warning, 1);
        // Verify deterministic severity ordering: High precedes Warning
        assert_eq!(commit_report.findings[0].severity, GuardrailAuditSeverity::High);
        assert_eq!(commit_report.findings[1].severity, GuardrailAuditSeverity::Warning);

        // BUG-01 fixed: breaking a bound symbol and staging it fires blocking L1SymbolBroken in both Workspace and Staged modes.
        fs::write(tmp.join("src/anchor.rs"), "pub fn renamed_api() {}\n").unwrap();
        run_git_test(&tmp, &["add", "src/anchor.rs"]);
        let ws_rep = audit_project_guardrails(&proj, GuardrailAuditTarget::Workspace, None).unwrap();
        assert_eq!(ws_rep.summary.critical, 1);
        assert!(!ws_rep.summary.passed);
        let staged_rep = audit_project_guardrails(&proj, GuardrailAuditTarget::Staged, None).unwrap();
        assert!(!staged_rep.summary.passed);
        assert_eq!(staged_rep.summary.critical, 1);
        assert_eq!(staged_rep.summary.blocking_count, 1);
        assert_eq!(staged_rep.summary.warning, 0);
        assert_eq!(staged_rep.findings[0].level, GuardrailAuditLevel::L1SymbolBroken);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn audit_project_guardrails_with_snapshot_matches_workspace_audit() {
        let tmp = std::env::temp_dir().join(format!("ambervein_snap_audit_{}", Uuid::new_v4()));
        fs::create_dir_all(tmp.join("src")).unwrap();
        fs::write(tmp.join("src/anchor.rs"), "pub fn stable_api() {}\n").unwrap();
        fs::write(tmp.join("src/caller.rs"), "pub fn caller() {}\n").unwrap();

        run_git_test(&tmp, &["init"]);
        run_git_test(&tmp, &["add", "."]);
        run_git_test(&tmp, &["commit", "-m", "initial"]);

        // Introduce tracked L2 + L3 change plus untracked L2 change
        fs::write(tmp.join("src/anchor.rs"), "pub fn stable_api() { /* edited */ }\n").unwrap();
        fs::write(
            tmp.join("src/caller.rs"),
            "pub fn caller() { let _ = RAW_BYPASS_CALL(); }\n",
        )
        .unwrap();
        fs::write(
            tmp.join("src/new_untracked.rs"),
            "pub fn sneak() { let _ = RAW_BYPASS_CALL(); }\n",
        )
        .unwrap();

        let proj = make_base_project(
            &tmp,
            vec![make_guardrail(
                "gr-anchor",
                "src/anchor.rs",
                vec!["stable_api"],
                Some("src"),
                vec!["RAW_BYPASS_CALL"],
                GuardrailOrigin::HumanLocked,
            )],
            vec![],
        );

        let (snap, ctx) = crate::git_ops::inspect_git_workspace_with_context(&proj);
        assert!(snap.is_git_repo);
        assert!(ctx.is_some());

        let via_snap = audit_project_guardrails_with_snapshot(&proj, &snap, ctx.as_ref()).unwrap();
        let via_full = audit_project_guardrails(&proj, GuardrailAuditTarget::Workspace, None).unwrap();

        assert_eq!(via_snap.scanned_file_count, via_full.scanned_file_count);
        assert_eq!(via_snap.summary.blocking_count, via_full.summary.blocking_count);
        assert_eq!(via_snap.summary.high, via_full.summary.high);
        assert_eq!(via_snap.summary.warning, via_full.summary.warning);
        assert_eq!(via_snap.findings.len(), via_full.findings.len());
        assert_eq!(via_snap.diff_truncated, via_full.diff_truncated);
        for (a, b) in via_snap.findings.iter().zip(via_full.findings.iter()) {
            assert_eq!(a.level, b.level);
            assert_eq!(a.file_path, b.file_path);
            assert_eq!(a.matched_pattern, b.matched_pattern);
        }

        // Deletion / rename (L1) equivalence
        let _ = fs::remove_file(tmp.join("src/anchor.rs"));
        let (snap_del, ctx_del) = crate::git_ops::inspect_git_workspace_with_context(&proj);
        let del_snap = audit_project_guardrails_with_snapshot(&proj, &snap_del, ctx_del.as_ref()).unwrap();
        let del_full = audit_project_guardrails(&proj, GuardrailAuditTarget::Workspace, None).unwrap();
        assert_eq!(del_snap.summary.critical, 1);
        assert_eq!(del_snap.summary.critical, del_full.summary.critical);
        assert_eq!(del_snap.findings[0].level, GuardrailAuditLevel::L1SymbolBroken);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn audit_project_guardrails_with_snapshot_covers_unborn_untracked_monorepo_fallback_and_non_git() {
        // 1. Non-Git directory
        let non_git = std::env::temp_dir().join(format!("ambervein_nongit_snap_{}", Uuid::new_v4()));
        fs::create_dir_all(&non_git).unwrap();
        let proj_ng = make_base_project(&non_git, vec![], vec![]);
        let (snap_ng, ctx_ng) = crate::git_ops::inspect_git_workspace_with_context(&proj_ng);
        assert!(!snap_ng.is_git_repo && ctx_ng.is_none());
        let rep_ng = audit_project_guardrails_with_snapshot(&proj_ng, &snap_ng, None).unwrap();
        assert!(!rep_ng.is_git_repo && rep_ng.scanned_file_count == 0);
        let _ = fs::remove_dir_all(&non_git);

        // 2. Unborn HEAD (0 commits) + untracked-only fast path (0 `git diff` needed) + staged file
        let unborn = std::env::temp_dir().join(format!("ambervein_unborn_snap_{}", Uuid::new_v4()));
        fs::create_dir_all(unborn.join("src")).unwrap();
        run_git_test(&unborn, &["init"]);
        fs::write(unborn.join("src/new.rs"), "pub fn f() { let _ = RAW_BYPASS_CALL(); }\n").unwrap();
        let proj_u = make_base_project(
            &unborn,
            vec![make_guardrail(
                "gr-u",
                "src/anchor.rs",
                vec![],
                Some("src"),
                vec!["RAW_BYPASS_CALL"],
                GuardrailOrigin::HumanLocked,
            )],
            vec![],
        );
        let (snap_u, ctx_u) = crate::git_ops::inspect_git_workspace_with_context(&proj_u);
        assert!(snap_u.is_git_repo && snap_u.head_short.is_none());
        let u_snap = audit_project_guardrails_with_snapshot(&proj_u, &snap_u, ctx_u.as_ref()).unwrap();
        let u_full = audit_project_guardrails(&proj_u, GuardrailAuditTarget::Workspace, None).unwrap();
        assert_eq!(u_snap.summary.high, 1);
        assert_eq!(u_snap.summary.high, u_full.summary.high);
        // Stage the file while still unborn HEAD (tests `--cached` diff path)
        run_git_test(&unborn, &["add", "src/new.rs"]);
        let (snap_us, ctx_us) = crate::git_ops::inspect_git_workspace_with_context(&proj_u);
        let us_snap = audit_project_guardrails_with_snapshot(&proj_u, &snap_us, ctx_us.as_ref()).unwrap();
        let us_full = audit_project_guardrails(&proj_u, GuardrailAuditTarget::Workspace, None).unwrap();
        assert_eq!(us_snap.summary.high, 1);
        assert_eq!(us_snap.summary.high, us_full.summary.high);
        let _ = fs::remove_dir_all(&unborn);

        // 3. Monorepo subdirectory prefix + `ctx: None` fallback
        let mono = std::env::temp_dir().join(format!("ambervein_mono_snap_{}", Uuid::new_v4()));
        let sub = mono.join("apps/web");
        fs::create_dir_all(sub.join("src")).unwrap();
        fs::write(sub.join("src/api.ts"), "export const ok = 1;\n").unwrap();
        run_git_test(&mono, &["init"]);
        run_git_test(&mono, &["add", "."]);
        run_git_test(&mono, &["commit", "-m", "init mono"]);
        fs::write(sub.join("src/api.ts"), "export const ok = fetch('/api/raw');\n").unwrap();
        let proj_m = make_base_project(
            &sub,
            vec![make_guardrail(
                "gr-m",
                "src/client.ts",
                vec![],
                Some("src"),
                vec!["fetch('/api/"],
                GuardrailOrigin::HumanLocked,
            )],
            vec![],
        );
        let (snap_m, _ctx_m) = crate::git_ops::inspect_git_workspace_with_context(&proj_m);
        // Intentionally pass `ctx: None` to verify graceful fallback resolves monorepo prefix
        let m_snap = audit_project_guardrails_with_snapshot(&proj_m, &snap_m, None).unwrap();
        let m_full = audit_project_guardrails(&proj_m, GuardrailAuditTarget::Workspace, None).unwrap();
        assert_eq!(m_snap.summary.high, 1);
        assert_eq!(m_snap.summary.high, m_full.summary.high);
        let _ = fs::remove_dir_all(&mono);
    }
}
