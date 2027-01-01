use super::fs_safety::{
    ide_sync_lock_path, is_non_symlink_regular_file, normalize_ide_sync_config,
    resolve_git_info_exclude, safe_target_path, scope_to_cursor_slug, stable_fingerprint_hex,
    vein_id_to_cursor_slug, write_file_atomic,
};
use super::markdown::{
    evaluate_project_logic_links, extract_managed_block_hash, strip_managed_markdown_block,
    upsert_exclude_block, upsert_managed_markdown_block,
};
use super::render::{
    build_compact_diff, build_cursor_body, build_markdown_body, list_existing_managed_cursor_files,
    wrap_cursor_mdc, wrap_cursor_vein_mdc, wrap_managed_block,
};
use super::{
    PlannedFileOp, AGENTS_RULES_PATH, CURSOR_FILE_EXT, CURSOR_FILE_PREFIX, CURSOR_RULES_DIR,
    CURSOR_VEIN_FILE_PREFIX, EXCLUDE_BLOCK_START, MANAGED_BLOCK_END, MANAGED_BLOCK_START_PREFIX,
};
use crate::guardrails::evaluate_project_guardrails;
use crate::models::{
    CausalVeinStatusView, GuardrailFreshness, GuardrailOrigin, GuardrailStatusView, IdeGitMode,
    IdeSyncConfig, IdeSyncFileAction, IdeSyncFilePlan, IdeSyncPreview, IdeSyncResult,
    IdeSyncSkippedItem, IdeSyncTarget, IdeUninstallResult, Project, VeinFreshness,
};
use crate::storage_lock::FileLockGuard;
use crate::veins::{
    collect_vein_covered_pairs, collect_vein_cursor_globs, evaluate_project_causal_veins,
    format_vein_detail_card, path_key,
};
use chrono::Utc;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::path::Path;

/// Core planner shared by both read-only preview and atomic apply.
fn build_sync_plan_internal(
    project: &Project,
    raw_config: &IdeSyncConfig,
) -> Result<(IdeSyncPreview, Vec<PlannedFileOp>), String> {
    let config = normalize_ide_sync_config(raw_config.clone());
    let root = Path::new(&project.root_path);
    if !root.is_dir() {
        return Err(format!(
            "Project root directory does not exist: {}",
            project.root_path
        ));
    }

    let eval = evaluate_project_guardrails(project, None, None);
    let synced_date = Utc::now().format("%Y-%m-%d").to_string();

    let mut active: Vec<&GuardrailStatusView> = Vec::new();
    let mut skipped_pending_count = 0usize;
    let mut skipped_stale_locked: Vec<IdeSyncSkippedItem> = Vec::new();

    for item in &eval.items {
        let is_locked = item.guardrail.origin == GuardrailOrigin::HumanLocked;
        let is_stale = item.freshness == GuardrailFreshness::Stale;

        if is_stale {
            if is_locked {
                let reason = item
                    .stale_reason
                    .clone()
                    .unwrap_or_else(|| "Physical anchor stale".to_string());
                skipped_stale_locked.push(IdeSyncSkippedItem {
                    id: item.guardrail.id.clone(),
                    title: item.guardrail.title.clone(),
                    path: item.guardrail.path.clone(),
                    reason,
                });
            }
            continue;
        }

        if !is_locked && !config.include_pending {
            skipped_pending_count += 1;
            continue;
        }

        active.push(item);
    }

    let (mut active_logic_links, broken_logic_links) = if config.include_logic_map {
        evaluate_project_logic_links(project)
    } else {
        (Vec::new(), Vec::new())
    };

    let mut compiled_vein_l1_lines: Vec<String> = Vec::new();
    let mut compiled_vein_count = 0usize;
    let mut skipped_stale_veins: Vec<IdeSyncSkippedItem> = Vec::new();
    let mut vein_covered_pairs: HashSet<(String, String)> = HashSet::new();
    let evaluated_vein_items: Vec<CausalVeinStatusView> = if config.include_logic_map {
        let vein_eval = evaluate_project_causal_veins(project);
        for item in &vein_eval.items {
            if !item.vein.pin_to_ide_rules {
                continue;
            }
            if item.freshness == VeinFreshness::Stale {
                let stale_joined = item.stale_paths.join(", ");
                let sym_joined = item.stale_symbols.join(", ");
                let reason = match (stale_joined.is_empty(), sym_joined.is_empty()) {
                    (false, false) => format!(
                        "Stale vein paths omitted: {}; stale symbols: {}",
                        stale_joined, sym_joined
                    ),
                    (false, true) => {
                        if item.l1_line.is_none() {
                            format!("All vein paths are stale: {}", stale_joined)
                        } else {
                            format!("Stale vein paths omitted: {}", stale_joined)
                        }
                    }
                    (true, false) => format!("Stale vein symbols: {}", sym_joined),
                    (true, true) => "Causal vein has no valid nodes".to_string(),
                };
                skipped_stale_veins.push(IdeSyncSkippedItem {
                    id: item.vein.id.clone(),
                    title: item.vein.title.clone(),
                    path: item
                        .stale_paths
                        .first()
                        .or_else(|| item.stale_symbols.first())
                        .cloned()
                        .or_else(|| item.vein.spine.first().map(|n| n.path.clone()))
                        .unwrap_or_default(),
                    reason,
                });
            }
            if let Some(line) = &item.l1_line {
                compiled_vein_l1_lines.push(line.clone());
                compiled_vein_count += 1;
                vein_covered_pairs.extend(collect_vein_covered_pairs(&item.vein));
            }
        }
        vein_eval.items
    } else {
        Vec::new()
    };

    if !compiled_vein_l1_lines.is_empty() && !vein_covered_pairs.is_empty() {
        active_logic_links.retain(|lnk| {
            !vein_covered_pairs.contains(&(path_key(&lnk.from_path), path_key(&lnk.to_path)))
        });
    }

    let global_body = build_markdown_body(
        project,
        &active,
        &compiled_vein_l1_lines,
        &active_logic_links,
    );

    let mut ops: Vec<PlannedFileOp> = Vec::new();
    let mut exclude_patterns: BTreeSet<String> = BTreeSet::new();
    let mut vein_mdc_digest_parts: Vec<String> = Vec::new();

    // 1. Cursor target: one `.cursor/rules/ambervein-guardrails-<slug>.mdc` per scope (+ global)
    //    plus L2 `.cursor/rules/ambervein-vein-<slug>.mdc` per `CausalVein` with live disk globs
    let cursor_enabled = config.targets.contains(&IdeSyncTarget::Cursor);
    let existing_cursor_files = list_existing_managed_cursor_files(root);
    let mut planned_cursor_paths: BTreeSet<String> = BTreeSet::new();

    if cursor_enabled {
        let mut by_scope: BTreeMap<Option<String>, Vec<&GuardrailStatusView>> = BTreeMap::new();
        for v in &active {
            by_scope.entry(v.guardrail.scope.clone()).or_default().push(*v);
        }
        if !compiled_vein_l1_lines.is_empty() || !active_logic_links.is_empty() {
            by_scope.entry(None).or_default();
        }
        if !by_scope.is_empty() {
            exclude_patterns.insert(format!("{}/{}*{}", CURSOR_RULES_DIR, CURSOR_FILE_PREFIX, CURSOR_FILE_EXT));
        }
        for (scope, scoped_views) in by_scope {
            let slug = scope_to_cursor_slug(scope.as_deref());
            let rel_path = format!("{}/{}{}{}", CURSOR_RULES_DIR, CURSOR_FILE_PREFIX, slug, CURSOR_FILE_EXT);
            planned_cursor_paths.insert(rel_path.clone());

            let body = build_cursor_body(
                project,
                scope.as_deref(),
                &scoped_views,
                &compiled_vein_l1_lines,
                &active_logic_links,
            );
            let hash = stable_fingerprint_hex(&body);
            let full_path = safe_target_path(root, &rel_path)?;
            let existing = fs::read_to_string(&full_path).ok();

            let (action, next_content) = match existing.as_deref() {
                // Never overwrite a non-empty hand-authored `.mdc` file lacking AmberVein's marker
                Some(raw)
                    if !raw.trim().is_empty() && !raw.contains(MANAGED_BLOCK_START_PREFIX) =>
                {
                    (IdeSyncFileAction::Unchanged, Some(raw.to_string()))
                }
                Some(raw) if extract_managed_block_hash(raw).as_deref() == Some(hash.as_str()) => {
                    (IdeSyncFileAction::Unchanged, Some(raw.to_string()))
                }
                Some(_) => (
                    IdeSyncFileAction::Update,
                    Some(wrap_cursor_mdc(&project.name, scope.as_deref(), &body, &hash, &synced_date)),
                ),
                None => (
                    IdeSyncFileAction::Create,
                    Some(wrap_cursor_mdc(&project.name, scope.as_deref(), &body, &hash, &synced_date)),
                ),
            };

            ops.push(PlannedFileOp {
                relative_path: rel_path,
                target_label: "Cursor (.mdc)".to_string(),
                action,
                managed_block_only: false,
                guardrail_count: scoped_views.len(),
                existing_content: existing,
                next_content,
                is_git_exclude: false,
            });
        }

        if config.include_logic_map && !evaluated_vein_items.is_empty() {
            let mut l2_veins: Vec<&CausalVeinStatusView> = evaluated_vein_items.iter().collect();
            l2_veins.sort_by(|a, b| a.vein.id.cmp(&b.vein.id));

            let mut any_vein_mdc = false;
            for item in l2_veins {
                let globs = collect_vein_cursor_globs(project, &item.vein);
                if globs.is_empty() {
                    continue;
                }
                any_vein_mdc = true;
                let slug = vein_id_to_cursor_slug(&item.vein.id);
                let rel_path = format!(
                    "{}/{}{}{}",
                    CURSOR_RULES_DIR, CURSOR_VEIN_FILE_PREFIX, slug, CURSOR_FILE_EXT
                );
                planned_cursor_paths.insert(rel_path.clone());

                let body = format_vein_detail_card(project, &item.vein);
                let hash = stable_fingerprint_hex(&format!("{}|globs={}", body, globs.join("\n")));
                vein_mdc_digest_parts.push(format!("{}={}", rel_path, hash));

                let full_path = safe_target_path(root, &rel_path)?;
                let existing = fs::read_to_string(&full_path).ok();

                let (action, next_content) = match existing.as_deref() {
                    Some(raw)
                        if !raw.trim().is_empty() && !raw.contains(MANAGED_BLOCK_START_PREFIX) =>
                    {
                        (IdeSyncFileAction::Unchanged, Some(raw.to_string()))
                    }
                    Some(raw)
                        if extract_managed_block_hash(raw).as_deref() == Some(hash.as_str()) =>
                    {
                        (IdeSyncFileAction::Unchanged, Some(raw.to_string()))
                    }
                    Some(_) => (
                        IdeSyncFileAction::Update,
                        Some(wrap_cursor_vein_mdc(
                            &item.vein,
                            &globs,
                            &body,
                            &hash,
                            &synced_date,
                        )),
                    ),
                    None => (
                        IdeSyncFileAction::Create,
                        Some(wrap_cursor_vein_mdc(
                            &item.vein,
                            &globs,
                            &body,
                            &hash,
                            &synced_date,
                        )),
                    ),
                };

                ops.push(PlannedFileOp {
                    relative_path: rel_path,
                    target_label: "Cursor Vein (.mdc)".to_string(),
                    action,
                    managed_block_only: false,
                    guardrail_count: 0,
                    existing_content: existing,
                    next_content,
                    is_git_exclude: false,
                });
            }

            if any_vein_mdc {
                exclude_patterns.insert(format!(
                    "{}/{}*{}",
                    CURSOR_RULES_DIR, CURSOR_VEIN_FILE_PREFIX, CURSOR_FILE_EXT
                ));
            }
        }
    }

    let overall_fingerprint = if vein_mdc_digest_parts.is_empty() {
        stable_fingerprint_hex(&format!(
            "{}|targets={:?}|include_pending={}|include_logic_map={}|git_mode={:?}",
            global_body,
            config.targets,
            config.include_pending,
            config.include_logic_map,
            config.git_mode
        ))
    } else {
        let vein_mdc_digest = stable_fingerprint_hex(&vein_mdc_digest_parts.join("\n"));
        stable_fingerprint_hex(&format!(
            "{}|veins_l2={}|targets={:?}|include_pending={}|include_logic_map={}|git_mode={:?}",
            global_body,
            vein_mdc_digest,
            config.targets,
            config.include_pending,
            config.include_logic_map,
            config.git_mode
        ))
    };

    // Clean up any orphan managed Cursor `.mdc` files (e.g. scope/vein removed or all stale)
    let cursor_vein_prefix = format!("{}/{}", CURSOR_RULES_DIR, CURSOR_VEIN_FILE_PREFIX);
    for orphan in existing_cursor_files {
        if !planned_cursor_paths.contains(&orphan) {
            let full_path = safe_target_path(root, &orphan)?;
            let existing = fs::read_to_string(&full_path).ok();
            let target_label = if orphan.starts_with(&cursor_vein_prefix) {
                "Cursor Vein (.mdc)"
            } else {
                "Cursor (.mdc)"
            };
            ops.push(PlannedFileOp {
                relative_path: orphan,
                target_label: target_label.to_string(),
                action: IdeSyncFileAction::Delete,
                managed_block_only: false,
                guardrail_count: 0,
                existing_content: existing,
                next_content: None,
                is_git_exclude: false,
            });
        }
    }

    // 2. Markdown host targets
    let md_targets: &[(IdeSyncTarget, &str, &str, bool)] = &[
        (IdeSyncTarget::ClaudeMd, "CLAUDE.md", "Claude Code (CLAUDE.md)", true),
        (IdeSyncTarget::AgentsMd, "AGENTS.md", "Codex / AGENTS.md", true),
        (IdeSyncTarget::GeminiMd, "GEMINI.md", "Gemini (GEMINI.md)", true),
        (
            IdeSyncTarget::AgentsRules,
            AGENTS_RULES_PATH,
            "Antigravity (.agents/rules)",
            true,
        ),
    ];

    let md_hash = stable_fingerprint_hex(&global_body);
    let md_block = wrap_managed_block(&global_body, &md_hash, &synced_date);

    for &(target_kind, rel_path, label, managed_block_only) in md_targets {
        if !config.targets.contains(&target_kind) {
            continue;
        }
        exclude_patterns.insert(rel_path.to_string());
        let full_path = safe_target_path(root, rel_path)?;
        let existing = fs::read_to_string(&full_path).ok();

        let (action, next_content) = match existing.as_deref() {
            Some(raw) if extract_managed_block_hash(raw).as_deref() == Some(md_hash.as_str()) => {
                (IdeSyncFileAction::Unchanged, Some(raw.to_string()))
            }
            Some(raw) => {
                let updated = if managed_block_only {
                    upsert_managed_markdown_block(Some(raw), &md_block)
                } else {
                    format!("{}\n", md_block)
                };
                if updated == raw {
                    (IdeSyncFileAction::Unchanged, Some(raw.to_string()))
                } else {
                    (IdeSyncFileAction::Update, Some(updated))
                }
            }
            None => (IdeSyncFileAction::Create, Some(format!("{}\n", md_block))),
        };

        ops.push(PlannedFileOp {
            relative_path: rel_path.to_string(),
            target_label: label.to_string(),
            action,
            managed_block_only,
            guardrail_count: active.len(),
            existing_content: existing,
            next_content,
            is_git_exclude: false,
        });
    }

    // 3. Git exclude governance (`.git/info/exclude`)
    if let Some(exclude_path) = resolve_git_info_exclude(root) {
        let existing = fs::read_to_string(&exclude_path).ok();
        let desired_patterns: Vec<String> = if config.git_mode == IdeGitMode::LocalExclude {
            exclude_patterns.into_iter().collect()
        } else {
            Vec::new()
        };
        let next = upsert_exclude_block(existing.as_deref(), &desired_patterns);
        let existing_str = existing.as_deref().unwrap_or("");
        let needs_change = next != existing_str;

        if needs_change || (config.git_mode == IdeGitMode::LocalExclude && !desired_patterns.is_empty()) {
            let action = if !needs_change {
                IdeSyncFileAction::Unchanged
            } else if existing.is_none() {
                IdeSyncFileAction::Create
            } else {
                IdeSyncFileAction::Update
            };
            ops.push(PlannedFileOp {
                relative_path: ".git/info/exclude".to_string(),
                target_label: "Git 本地忽略 (.git/info/exclude)".to_string(),
                action,
                managed_block_only: true,
                guardrail_count: 0,
                existing_content: existing,
                next_content: Some(next),
                is_git_exclude: true,
            });
        }
    }

    let has_changes = ops.iter().any(|op| op.action != IdeSyncFileAction::Unchanged);
    let files: Vec<IdeSyncFilePlan> = ops
        .iter()
        .map(|op| IdeSyncFilePlan {
            relative_path: op.relative_path.clone(),
            target_label: op.target_label.clone(),
            action: op.action,
            managed_block_only: op.managed_block_only,
            guardrail_count: op.guardrail_count,
            diff_preview: build_compact_diff(
                &op.relative_path,
                op.existing_content.as_deref(),
                op.next_content.as_deref(),
            ),
            content_preview: op.next_content.clone(),
        })
        .collect();

    let preview = IdeSyncPreview {
        project_id: project.id.clone(),
        project_name: project.name.clone(),
        config,
        compiled_guardrail_count: active.len(),
        compiled_logic_link_count: active_logic_links.len(),
        compiled_vein_count,
        skipped_pending_count,
        skipped_stale_locked,
        skipped_stale_veins,
        broken_logic_links,
        fingerprint: overall_fingerprint,
        has_changes,
        files,
    };

    Ok((preview, ops))
}

/// Compact summary returned when a host's auto-loaded global IDE rules file already carries
/// an up-to-date, verified copy of all matched guardrails for the current task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuardrailDedupSummary {
    pub target: IdeSyncTarget,
    pub target_path: &'static str,
    pub matched_count: usize,
    pub total_count: usize,
    pub compact_line: String,
}

/// Strictly map an MCP `clientInfo.name` to a host whose compiled AmberVein global rules file
/// is auto-loaded at session start. Uses exact allowlist matching only (never substring matching)
/// so proxies/hubs/per-glob hosts (Cursor `.mdc`, Orca, Claude Desktop, VS Code/Copilot, etc.)
/// safely fall back to full `guardrails_card` injection.
pub fn map_mcp_client_to_global_sync_target(
    client_name: Option<&str>,
) -> Option<(IdeSyncTarget, &'static str)> {
    let normalized = client_name?.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "claude-code" | "claude code" | "claudecode" => {
            Some((IdeSyncTarget::ClaudeMd, "CLAUDE.md"))
        }
        "codex" | "codex-cli" | "openai-codex" | "codex-mcp-client" => {
            Some((IdeSyncTarget::AgentsMd, "AGENTS.md"))
        }
        "antigravity" | "antigravity-client" | "google-antigravity" => {
            Some((IdeSyncTarget::AgentsRules, AGENTS_RULES_PATH))
        }
        "gemini-cli" => Some((IdeSyncTarget::GeminiMd, "GEMINI.md")),
        _ => None,
    }
}

/// Verify that a Markdown file's managed block still contains both start/end markers and
/// that its body hashes cleanly to the recorded `hash=<hex>` (catching silent body tampering
/// or truncation while tolerating CRLF line endings and user prose outside the managed block).
fn managed_block_body_intact(raw: &str) -> bool {
    let Some(expected_hash) = extract_managed_block_hash(raw) else {
        return false;
    };
    let Some(start_idx) = raw.find(MANAGED_BLOCK_START_PREFIX) else {
        return false;
    };
    let after_start = &raw[start_idx..];
    let Some(tag_end_rel) = after_start.find("-->") else {
        return false;
    };
    let after_tag = &after_start[tag_end_rel + 3..];
    let body_start = after_tag
        .strip_prefix("\r\n")
        .or_else(|| after_tag.strip_prefix('\n'))
        .unwrap_or(after_tag);
    let Some(end_rel) = body_start.find(MANAGED_BLOCK_END) else {
        return false;
    };
    let inner = &body_start[..end_rel];
    let inner = inner
        .strip_suffix("\r\n")
        .or_else(|| inner.strip_suffix('\n'))
        .unwrap_or(inner);
    let normalized = inner.replace("\r\n", "\n");
    stable_fingerprint_hex(normalized.trim_end()) == expected_hash
}

/// Pure read-only, zero-error 4-condition guardrail deduplication check for MCP handoffs
/// (`todo(action="get")` and `todo(action="claim")`). Returns `Some(GuardrailDedupSummary)` ONLY
/// when all 4 strict safety gates hold (IDE sync enabled + host allowlisted & configured +
/// all matched guardrails fresh and compiled — where unlocked `ai_discovered` rules require
/// `include_pending` — + preview fingerprint & on-disk target rule file
/// intact/unchanged). Any missing root, drift, tamper, or I/O failure returns `None`.
pub fn resolve_synced_guardrail_dedup(
    project: &Project,
    client_name: Option<&str>,
    node_path: Option<&str>,
) -> Option<GuardrailDedupSummary> {
    // 1. IDE sync must be enabled with a non-empty last_fingerprint
    if !project.ide_sync.enabled {
        return None;
    }
    let last_fp = project
        .ide_sync
        .last_fingerprint
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())?;

    // 2. Host must be on the exact global-rule allowlist AND enabled in project.ide_sync.targets
    let (target, target_rel_path) = map_mcp_client_to_global_sync_target(client_name)?;
    if !project.ide_sync.targets.contains(&target) {
        return None;
    }

    // 3. All matched guardrails must be non-empty, Fresh, and compiled into IDE rules.
    let gr_eval = evaluate_project_guardrails(project, node_path, None);
    if gr_eval.matched_count == 0 {
        return None;
    }
    let all_covered_and_fresh = gr_eval.items.iter().all(|item| {
        item.freshness == GuardrailFreshness::Fresh
            && (item.guardrail.origin == GuardrailOrigin::HumanLocked
                || project.ide_sync.include_pending)
    });
    if !all_covered_and_fresh {
        return None;
    }

    // 4. Read-only preview fingerprint matches last_fingerprint AND target file on disk is Unchanged & intact
    let Ok(preview) = preview_ide_sync(project, None) else {
        return None;
    };
    if preview.fingerprint != last_fp {
        return None;
    }
    let target_file_intact = preview.files.iter().any(|f| {
        f.relative_path == target_rel_path
            && f.action == IdeSyncFileAction::Unchanged
            && f.content_preview
                .as_deref()
                .is_some_and(managed_block_body_intact)
    });
    if !target_file_intact {
        return None;
    }

    let compact_line = format!(
        "guardrails: {}/{} matched, all fresh (synced in {}; call guardrail(action=\"list\") if full text needed)",
        gr_eval.matched_count, gr_eval.total_count, target_rel_path
    );
    Some(GuardrailDedupSummary {
        target,
        target_path: target_rel_path,
        matched_count: gr_eval.matched_count,
        total_count: gr_eval.total_count,
        compact_line,
    })
}

/// Pure read-only preview: computes exact target paths, status, skipped `[STALE]` warnings, and diffs
/// without touching any file on disk.
pub fn preview_ide_sync(
    project: &Project,
    config_override: Option<&IdeSyncConfig>,
) -> Result<IdeSyncPreview, String> {
    let cfg = config_override.unwrap_or(&project.ide_sync);
    let (preview, _ops) = build_sync_plan_internal(project, cfg)?;
    Ok(preview)
}

/// Execute idempotent Compile-to-IDE sync to disk (ONLY call after explicit user opt-in).
pub fn apply_ide_sync(
    project: &Project,
    config: &IdeSyncConfig,
) -> Result<IdeSyncResult, String> {
    if !config.enabled {
        return Err(
            "Compile-to-IDE sync is disabled (config.enabled = false); refusing to write files to disk."
                .to_string(),
        );
    }
    let root = Path::new(&project.root_path);
    let canonical_root = fs::canonicalize(root)
        .map_err(|e| format!("Project root unavailable ({}): {}", root.display(), e))?;
    let _ide_lock = FileLockGuard::lock_exclusive(&ide_sync_lock_path(&canonical_root))
        .map_err(|e| format!("Failed to acquire IDE sync lock: {}", e))?;

    let (preview, ops) = build_sync_plan_internal(project, config)?;

    let mut written_count = 0usize;
    let mut unchanged_count = 0usize;
    let mut deleted_count = 0usize;
    let mut touched_files = Vec::new();

    for op in ops {
        match op.action {
            IdeSyncFileAction::Unchanged => {
                unchanged_count += 1;
            }
            IdeSyncFileAction::Delete => {
                let target = safe_target_path(root, &op.relative_path)?;
                if is_non_symlink_regular_file(&target) {
                    fs::remove_file(&target)
                        .map_err(|e| format!("Failed to remove '{}': {}", op.relative_path, e))?;
                    deleted_count += 1;
                    touched_files.push(op.relative_path);
                }
            }
            IdeSyncFileAction::Create | IdeSyncFileAction::Update => {
                let target = if op.is_git_exclude {
                    resolve_git_info_exclude(root).ok_or_else(|| {
                        "Unable to resolve .git/info/exclude inside project".to_string()
                    })?
                } else {
                    safe_target_path(root, &op.relative_path)?
                };
                let content = op.next_content.unwrap_or_default();
                write_file_atomic(&target, &content)
                    .map_err(|e| format!("Failed to write '{}': {}", op.relative_path, e))?;
                written_count += 1;
                touched_files.push(op.relative_path);
            }
        }
    }

    let mut updated_config = preview.config;
    updated_config.last_synced_at = Some(Utc::now().to_rfc3339());
    updated_config.last_fingerprint = Some(preview.fingerprint.clone());

    Ok(IdeSyncResult {
        project_id: project.id.clone(),
        config: updated_config,
        fingerprint: preview.fingerprint,
        compiled_guardrail_count: preview.compiled_guardrail_count,
        compiled_logic_link_count: preview.compiled_logic_link_count,
        compiled_vein_count: preview.compiled_vein_count,
        written_count,
        unchanged_count,
        deleted_count,
        skipped_stale_locked: preview.skipped_stale_locked,
        skipped_stale_veins: preview.skipped_stale_veins,
        broken_logic_links: preview.broken_logic_links,
        touched_files,
    })
}

/// Zero-residue uninstall: removes all AmberVein-managed IDE rule files/blocks and cleans `.git/info/exclude`,
/// while strictly preserving user-authored rules outside AmberVein markers.
pub fn uninstall_ide_sync(project: &Project) -> Result<IdeUninstallResult, String> {
    let root = Path::new(&project.root_path);
    if !root.is_dir() {
        return Err(format!(
            "Project root directory does not exist: {}",
            project.root_path
        ));
    }
    let canonical_root = fs::canonicalize(root)
        .map_err(|e| format!("Project root unavailable ({}): {}", root.display(), e))?;
    let _ide_lock = FileLockGuard::lock_exclusive(&ide_sync_lock_path(&canonical_root))
        .map_err(|e| format!("Failed to acquire IDE sync lock: {}", e))?;

    let mut removed_files = Vec::new();
    let mut cleaned_files = Vec::new();

    // 1. Remove all managed Cursor `.mdc` files
    for rel in list_existing_managed_cursor_files(root) {
        let target = safe_target_path(root, &rel)?;
        if is_non_symlink_regular_file(&target) {
            fs::remove_file(&target)
                .map_err(|e| format!("Failed to remove '{}': {}", rel, e))?;
            removed_files.push(rel);
        }
    }

    // 2. Strip managed blocks from shared Markdown host files (including `.agents/rules/ambervein-guardrails.md`),
    //    deleting a file ONLY if removing the managed block leaves nothing else.
    for rel in [AGENTS_RULES_PATH, "CLAUDE.md", "AGENTS.md", "GEMINI.md"] {
        let Ok(target) = safe_target_path(root, rel) else {
            continue;
        };
        if !is_non_symlink_regular_file(&target) {
            continue;
        }
        let Ok(raw) = fs::read_to_string(&target) else {
            continue;
        };
        match strip_managed_markdown_block(&raw) {
            None => {}
            Some(None) => {
                fs::remove_file(&target)
                    .map_err(|e| format!("Failed to remove '{}': {}", rel, e))?;
                removed_files.push(rel.to_string());
            }
            Some(Some(remaining)) => {
                write_file_atomic(&target, &remaining)
                    .map_err(|e| format!("Failed to clean '{}': {}", rel, e))?;
                cleaned_files.push(rel.to_string());
            }
        }
    }

    // 3. Clean managed block in `.git/info/exclude` if present
    let mut git_exclude_cleaned = false;
    if let Some(exclude_path) = resolve_git_info_exclude(root) {
        if is_non_symlink_regular_file(&exclude_path) {
            if let Ok(raw) = fs::read_to_string(&exclude_path) {
                if raw.contains(EXCLUDE_BLOCK_START) {
                    let cleaned = upsert_exclude_block(Some(&raw), &[]);
                    if cleaned != raw {
                        write_file_atomic(&exclude_path, &cleaned)
                            .map_err(|e| format!("Failed to clean .git/info/exclude: {}", e))?;
                        git_exclude_cleaned = true;
                    }
                }
            }
        }
    }

    Ok(IdeUninstallResult {
        project_id: project.id.clone(),
        removed_files,
        cleaned_files,
        git_exclude_cleaned,
    })
}
