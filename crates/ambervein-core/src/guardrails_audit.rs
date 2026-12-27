use crate::git_ops::{
    collect_git_audit_changes_detailed, read_git_blob_text_for_symbol_check, GitAuditCollection,
    GitFileKind,
};
use crate::guardrails::{evaluate_guardrail, guardrail_matches_scope, symbol_exists_in_text};
use crate::hygiene::detect_doc_drift;
use crate::models::{
    ArchGuardrail, GuardrailAuditFinding, GuardrailAuditLevel, GuardrailAuditReport,
    GuardrailAuditSeverity, GuardrailAuditSummary, GuardrailAuditTarget, GuardrailFreshness,
    GuardrailOrigin, Project, TodoStatus,
};
use crate::scanner::{normalize_rel, rel_eq};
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

fn should_skip_self_anchor_for_l2(project: &Project, guardrail: &ArchGuardrail, file_path: &str) -> bool {
    // When a guardrail is anchored to a specific file (e.g. `git_ops.rs` forbidding raw `Command::new("git")`
    // elsewhere, or `api.ts` forbidding raw `fetch('/api/` elsewhere), that anchor file itself legitimately
    // contains the encapsulated implementation. Directory-anchored guardrails still audit files inside the dir.
    if !rel_eq(&guardrail.path, file_path) {
        return false;
    }
    let abs = std::path::Path::new(&project.root_path).join(normalize_rel(&guardrail.path));
    abs.is_file() || !guardrail.symbols.is_empty()
}

/// Pre-compiled L2 forbidden-pattern matcher scoped to a single file.
/// Reuses the exact same regex compilation, scope routing, and self-anchor exemption
/// rules as `audit_project_guardrails`.
pub(crate) struct CompiledFileL2Matcher<'a> {
    rules: Vec<(&'a ArchGuardrail, Vec<CompiledPattern>)>,
}

impl<'a> CompiledFileL2Matcher<'a> {
    pub(crate) fn for_file(project: &'a Project, file_path: &str) -> Self {
        let mut rules = Vec::new();
        for g in &project.arch_guardrails {
            if g.retire_proposal.is_some() || g.forbidden_patterns.is_empty() {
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
        Self { rules }
    }

    /// Match a single added line against every applicable guardrail.
    /// Returns at most one matched pattern per guardrail for this line.
    pub(crate) fn match_added_line(&self, line_text: &str) -> Vec<(&'a ArchGuardrail, String)> {
        let mut hits = Vec::new();
        for (g, patterns) in &self.rules {
            for pat in patterns {
                if pat.is_match(line_text) {
                    hits.push((*g, pat.raw().to_string()));
                    break;
                }
            }
        }
        hits
    }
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
    let audited_at = Utc::now().to_rfc3339();
    let effective_target = if commit_hash.is_some() {
        GuardrailAuditTarget::Commit
    } else {
        target
    };
    let staged_only = effective_target == GuardrailAuditTarget::Staged;

    let GitAuditCollection {
        is_git_repo,
        changes,
        diff_truncated,
    } = collect_git_audit_changes_detailed(project, staged_only, commit_hash)?;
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
            diff_truncated: false,
            audited_at,
        });
    }

    let scanned_file_count = changes.len();
    let mut findings: Vec<GuardrailAuditFinding> = Vec::new();

    // Map changed file paths for fast lookup
    let changed_by_path: Vec<(&str, &GitFileKind)> = changes
        .iter()
        .map(|c| (c.path.as_str(), &c.kind))
        .collect();

    // Active (non-retiring) guardrails
    let active_guardrails: Vec<&ArchGuardrail> = project
        .arch_guardrails
        .iter()
        .filter(|g| g.retire_proposal.is_none())
        .collect();

    // Track (guardrail_id, file_path) already flagged as L1 so L3 doesn't duplicate the same file
    let mut l1_flagged: HashSet<(String, String)> = HashSet::new();

    // --- L1 (Critical) & L3 (Warning): Human-locked anchor integrity & touch alerts ---
    for g in &active_guardrails {
        if g.origin != GuardrailOrigin::HumanLocked {
            continue;
        }
        let matching_change = changed_by_path
            .iter()
            .find(|(p, _)| rel_eq(p, &g.path))
            .copied();

        if let Some((changed_path, kind)) = matching_change {
            if *kind == GitFileKind::Deleted {
                l1_flagged.insert((g.id.clone(), changed_path.to_string()));
                findings.push(GuardrailAuditFinding {
                    level: GuardrailAuditLevel::L1SymbolBroken,
                    severity: GuardrailAuditSeverity::Critical,
                    guardrail_id: g.id.clone(),
                    guardrail_title: g.title.clone(),
                    file_path: changed_path.to_string(),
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
                    l1_flagged.insert((g.id.clone(), changed_path.to_string()));
                    findings.push(GuardrailAuditFinding {
                        level: GuardrailAuditLevel::L1SymbolBroken,
                        severity: GuardrailAuditSeverity::Critical,
                        guardrail_id: g.id.clone(),
                        guardrail_title: g.title.clone(),
                        file_path: changed_path.to_string(),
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
                            .filter(|sym| !symbol_exists_in_text(&text, sym))
                            .map(String::as_str)
                            .collect();
                        if !missing.is_empty() {
                            l1_flagged.insert((g.id.clone(), changed_path.to_string()));
                            findings.push(GuardrailAuditFinding {
                                level: GuardrailAuditLevel::L1SymbolBroken,
                                severity: GuardrailAuditSeverity::Critical,
                                guardrail_id: g.id.clone(),
                                guardrail_title: g.title.clone(),
                                file_path: changed_path.to_string(),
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
                        l1_flagged.insert((g.id.clone(), changed_path.to_string()));
                        findings.push(GuardrailAuditFinding {
                            level: GuardrailAuditLevel::L1SymbolBroken,
                            severity: GuardrailAuditSeverity::Critical,
                            guardrail_id: g.id.clone(),
                            guardrail_title: g.title.clone(),
                            file_path: changed_path.to_string(),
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
    }

    // --- L2 (High): Scan Git Diff added lines (`+`) against `forbidden_patterns` ---
    let mut compiled_by_gr: HashMap<&str, Vec<CompiledPattern>> = HashMap::new();
    for g in &active_guardrails {
        if g.forbidden_patterns.is_empty() {
            continue;
        }
        let mut compiled = Vec::new();
        for pat in &g.forbidden_patterns {
            if let Ok(cp) = CompiledPattern::compile(pat) {
                compiled.push(cp);
            }
        }
        if !compiled.is_empty() {
            compiled_by_gr.insert(g.id.as_str(), compiled);
        }
    }

    if !compiled_by_gr.is_empty() {
        for change in &changes {
            if change.added_lines.is_empty() {
                continue;
            }
            for g in &active_guardrails {
                let Some(patterns) = compiled_by_gr.get(g.id.as_str()) else {
                    continue;
                };
                if !guardrail_matches_scope(g, Some(&change.path)) {
                    continue;
                }
                if should_skip_self_anchor_for_l2(project, g, &change.path) {
                    continue;
                }

                let mut hits_for_rule = 0usize;
                for (line_no, line_text) in &change.added_lines {
                    for pat in patterns {
                        if pat.is_match(line_text) {
                            hits_for_rule += 1;
                            findings.push(GuardrailAuditFinding {
                                level: GuardrailAuditLevel::L2ForbiddenPattern,
                                severity: GuardrailAuditSeverity::High,
                                guardrail_id: g.id.clone(),
                                guardrail_title: g.title.clone(),
                                file_path: change.path.clone(),
                                line_number: Some(*line_no),
                                matched_pattern: Some(pat.raw().to_string()),
                                line_snippet: Some(truncate_snippet(line_text)),
                                message: format!(
                                    "Added line matches forbidden pattern `{}` (guardrail `{}`: {}).",
                                    pat.raw(),
                                    g.id,
                                    g.title
                                ),
                            });
                            break;
                        }
                    }
                    if hits_for_rule >= MAX_FINDINGS_PER_RULE_PER_FILE {
                        break;
                    }
                }
            }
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
                    retire_proposal: None,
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
                    retire_proposal: None,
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
                retire_proposal: None,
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
            retire_proposal: None,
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
    fn compiled_file_l2_matcher_respects_scope_retire_self_anchor_and_single_hit_per_rule() {
        use crate::models::{GuardrailRetireKind, GuardrailRetireProposal};

        let tmp = std::env::temp_dir().join(format!("ambervein_l2_matcher_{}", Uuid::new_v4()));
        fs::create_dir_all(tmp.join("src")).unwrap();
        fs::write(tmp.join("src/anchor.rs"), "pub fn safe() {}\n").unwrap();
        fs::write(tmp.join("src/caller.rs"), "pub fn call() {}\n").unwrap();

        let g_file_anchor = make_guardrail(
            "gr-file",
            "src/anchor.rs",
            vec!["safe"],
            Some("src"),
            vec!["RAW_CALL", "re:RAW_\\w+", "re:[bad_regex"],
            GuardrailOrigin::HumanLocked,
        );
        let mut g_retiring = make_guardrail(
            "gr-retire",
            "src/old.rs",
            vec![],
            Some("src"),
            vec!["RAW_CALL"],
            GuardrailOrigin::HumanLocked,
        );
        g_retiring.retire_proposal = Some(GuardrailRetireProposal {
            kind: GuardrailRetireKind::Removed,
            target_path: None,
            replaced_by: None,
            reason: "deprecated".to_string(),
            proposed_at: "2026-01-01T00:00:00Z".to_string(),
        });
        let g_dir_anchor = make_guardrail(
            "gr-dir",
            "src",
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
            vec![g_file_anchor, g_retiring, g_dir_anchor, g_other_scope],
            vec![],
        );

        // Anchor file itself is exempt from `gr-file`, but still audited by directory-anchored `gr-dir`
        let anchor_matcher = CompiledFileL2Matcher::for_file(&proj, "src/anchor.rs");
        let anchor_hits = anchor_matcher.match_added_line("let _ = RAW_CALL();");
        assert_eq!(anchor_hits.len(), 1);
        assert_eq!(anchor_hits[0].0.id, "gr-dir");

        // Regular caller file hits BOTH `gr-file` (at most 1 pattern hit per guardrail per line) and `gr-dir`
        let caller_matcher = CompiledFileL2Matcher::for_file(&proj, "src/caller.rs");
        let caller_hits = caller_matcher.match_added_line("let _ = RAW_CALL();");
        let ids: Vec<&str> = caller_hits.iter().map(|(g, _)| g.id.as_str()).collect();
        assert_eq!(ids, vec!["gr-file", "gr-dir"]);
        assert_eq!(caller_hits[0].1, "RAW_CALL");

        // Clean line returns no hits
        assert!(caller_matcher.match_added_line("let ok = 42;").is_empty());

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

        // ai_discovered L2 forbidden_patterns STILL enforce blocking High findings
        assert_eq!(report.summary.high, 1);
        let l2 = report
            .findings
            .iter()
            .find(|f| f.level == GuardrailAuditLevel::L2ForbiddenPattern)
            .unwrap();
        assert_eq!(l2.guardrail_id, "gr-ai");
        assert_eq!(l2.file_path, "src/caller.rs");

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
    fn audit_retiring_guardrail_is_excluded_from_all_levels() {
        use crate::models::{GuardrailRetireKind, GuardrailRetireProposal};

        let tmp = std::env::temp_dir().join(format!("ambervein_audit_retire_{}", Uuid::new_v4()));
        fs::create_dir_all(tmp.join("src")).unwrap();
        fs::write(tmp.join("src/legacy.rs"), "pub fn old_api() {}\n").unwrap();
        fs::write(tmp.join("src/use_it.rs"), "pub fn f() {}\n").unwrap();

        run_git_test(&tmp, &["init"]);
        run_git_test(&tmp, &["add", "."]);
        run_git_test(&tmp, &["commit", "-m", "init"]);

        let mut gr = make_guardrail(
            "gr-retiring",
            "src/legacy.rs",
            vec!["old_api"],
            Some("src"),
            vec!["BANNED_TOKEN"],
            GuardrailOrigin::HumanLocked,
        );
        gr.retire_proposal = Some(GuardrailRetireProposal {
            kind: GuardrailRetireKind::Migrated,
            target_path: Some("src/v2.rs".to_string()),
            replaced_by: None,
            reason: "Migrated to v2".to_string(),
            proposed_at: "2026-01-01T00:00:00Z".to_string(),
        });

        let proj = make_base_project(
            &tmp,
            vec![gr],
            vec![make_todo("td-1", Some("docs/a.md"), TodoStatus::InProgress)],
        );

        // Delete anchor + add banned token -> retiring guardrail must produce ZERO findings
        fs::remove_file(tmp.join("src/legacy.rs")).unwrap();
        fs::write(tmp.join("src/use_it.rs"), "pub fn f() { BANNED_TOKEN; }\n").unwrap();

        let report = audit_project_guardrails(&proj, GuardrailAuditTarget::Workspace, None).unwrap();
        assert!(report.summary.passed);
        assert_eq!(report.summary.total, 0);
        assert!(report.findings.is_empty());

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
}
