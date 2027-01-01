use crate::cli_args::{GuardrailAction, VeinAction};
use crate::parsers::{parse_vein_layout, parse_vein_perspective, print_out};
use ambervein_core::{
    evaluate_causal_vein, evaluate_project_guardrails, format_vein_detail_card, is_chinese_locale,
    AddCausalVeinInput, AddGuardrailInput, CausalVeinCrossLink, CausalVeinNode, ChangeActor,
    GuardrailAuditLevel, GuardrailAuditSeverity, GuardrailAuditTarget, GuardrailOrigin, IdeGitMode,
    IdeSyncConfig, IdeSyncTarget, ProjectStore, UpdateCausalVeinInput, UpdateGuardrailInput,
    VeinFreshness,
};
use anyhow::{bail, Result};
use std::io::{IsTerminal, Read};

pub(crate) fn run_guardrail(
    store: &ProjectStore,
    action: GuardrailAction,
    json: bool,
) -> Result<()> {
    match action {
        GuardrailAction::List {
            project,
            scope,
            keyword,
            card,
        } => {
            let eval = store.list_guardrails(&project, scope.as_deref(), keyword.as_deref())?;
            if card && !json {
                println!("{}", eval.card_markdown);
            } else {
                print_out(&eval, json)?;
            }
        }
        GuardrailAction::Add {
            project,
            title,
            why,
            path,
            symbols,
            scope,
            when,
            anti,
            forbidden_patterns,
            supersedes,
            ai,
        } => {
            let actor = if ai {
                ChangeActor::Agent
            } else {
                ChangeActor::Human
            };
            let (item, warning) = store.add_guardrail(
                &project,
                AddGuardrailInput {
                    title,
                    why_it_matters: why,
                    path,
                    symbols,
                    scope,
                    when_to_use: when,
                    anti_pattern: anti,
                    forbidden_patterns,
                    supersedes,
                },
                actor,
            )?;
            let mut val = serde_json::to_value(item)?;
            if let (Some(warn), Some(obj)) = (warning, val.as_object_mut()) {
                obj.insert("warning".to_string(), serde_json::json!(warn));
            }
            print_out(&val, json)?;
        }
        GuardrailAction::Update {
            project,
            guardrail_id,
            title,
            why,
            path,
            symbols,
            scope,
            when,
            anti,
            forbidden_patterns,
            supersedes,
        } => {
            let parsed_scope = scope.map(|s| if s.trim().is_empty() { None } else { Some(s) });
            let updated = store.update_guardrail(
                &project,
                &guardrail_id,
                UpdateGuardrailInput {
                    title,
                    why_it_matters: why,
                    path,
                    symbols,
                    scope: parsed_scope,
                    when_to_use: when,
                    anti_pattern: anti,
                    forbidden_patterns,
                    supersedes,
                },
                ChangeActor::Human,
            )?;
            print_out(&updated, json)?;
        }
        GuardrailAction::PurgeStale { project } => {
            let res = store.purge_stale_guardrails(&project, ChangeActor::Human)?;
            print_out(&res, json)?;
        }
        GuardrailAction::Sync {
            project,
            targets,
            git_mode,
            include_pending,
            no_logic_map,
            with_logic_map,
            dry_run,
        } => {
            let existing = store.get_project(&project)?.ide_sync;
            let parsed_targets = if targets.is_empty() {
                existing.targets.clone()
            } else {
                let mut out = Vec::with_capacity(targets.len());
                for raw in targets {
                    let t = IdeSyncTarget::parse_opt(&raw).ok_or_else(|| {
                anyhow::anyhow!(
                    "Invalid IDE target '{}' (expected: cursor | claude_md | agents_md | gemini_md | agents_rules)",
                    raw
                )
            })?;
                    out.push(t);
                }
                out
            };
            let parsed_git_mode = match git_mode {
                Some(raw) => IdeGitMode::parse_opt(&raw).ok_or_else(|| {
                    anyhow::anyhow!(
                        "Invalid git_mode '{}' (expected: local_exclude | team_shared)",
                        raw
                    )
                })?,
                None => existing.git_mode,
            };
            let cfg = IdeSyncConfig {
                enabled: true,
                targets: parsed_targets,
                include_pending: include_pending || existing.include_pending,
                include_logic_map: if no_logic_map {
                    false
                } else if with_logic_map {
                    true
                } else {
                    existing.include_logic_map
                },
                git_mode: parsed_git_mode,
                last_synced_at: existing.last_synced_at,
                last_fingerprint: existing.last_fingerprint,
            };
            if dry_run {
                let preview = store.preview_ide_guardrails_sync(&project, Some(cfg))?;
                print_out(&preview, json)?;
            } else {
                let res = store.sync_ide_guardrails(&project, Some(cfg), ChangeActor::Human)?;
                print_out(&res, json)?;
            }
        }
        GuardrailAction::UninstallSync { project } => {
            let res = store.uninstall_ide_guardrails(&project, ChangeActor::Human)?;
            print_out(&res, json)?;
        }
        GuardrailAction::Audit {
            project,
            staged,
            commit,
            fail_on,
            stop_hook,
            locale,
        } => {
            if stop_hook {
                run_guardrail_stop_hook(store, &project, locale.as_deref());
                return Ok(());
            }
            let threshold = match fail_on {
                Some(raw) => Some(GuardrailAuditSeverity::parse_opt(&raw).ok_or_else(|| {
                    anyhow::anyhow!(
                        "Invalid --fail-on '{}' (expected: critical | high | warning | info)",
                        raw
                    )
                })?),
                None => None,
            };
            let target = if commit.is_some() {
                GuardrailAuditTarget::Commit
            } else if staged {
                GuardrailAuditTarget::Staged
            } else {
                GuardrailAuditTarget::Workspace
            };
            let report = store.audit_guardrails(&project, target, commit.as_deref())?;
            print_out(&report, json)?;
            if let Some(min_sev) = threshold {
                if report.findings.iter().any(|f| f.severity >= min_sev) {
                    std::process::exit(2);
                }
            }
        }
        GuardrailAction::Discover {
            project,
            limit,
            include_guarded,
            locale,
        } => {
            let report = store.discover_guardrail_candidates(
                &project,
                Some(limit),
                include_guarded,
                locale.as_deref(),
            )?;
            print_out(&report, json)?;
        }
        GuardrailAction::Delete {
            project,
            guardrail_id,
        } => {
            store.delete_guardrail(&project, &guardrail_id, ChangeActor::Human)?;
            print_out(&serde_json::json!({"ok": true}), json)?;
        }
        GuardrailAction::Lock {
            project,
            guardrail_id,
        } => {
            let updated = store.set_guardrail_origin(
                &project,
                &guardrail_id,
                GuardrailOrigin::HumanLocked,
                ChangeActor::Human,
            )?;
            print_out(&updated, json)?;
        }
        GuardrailAction::Unlock {
            project,
            guardrail_id,
        } => {
            let updated = store.set_guardrail_origin(
                &project,
                &guardrail_id,
                GuardrailOrigin::AiDiscovered,
                ChangeActor::Human,
            )?;
            print_out(&updated, json)?;
        }
        GuardrailAction::Proposals { project, all } => {
            let items = store.list_guardrail_proposals(&project, all)?;
            print_out(
                &serde_json::json!({ "count": items.len(), "items": items }),
                json,
            )?;
        }
        GuardrailAction::Approve {
            project,
            proposal_id,
            title,
            symbols,
            forbidden_patterns,
        } => {
            let overrides = if title.is_some() || symbols.is_some() || forbidden_patterns.is_some()
            {
                Some(UpdateGuardrailInput {
                    title,
                    symbols,
                    forbidden_patterns,
                    ..Default::default()
                })
            } else {
                None
            };
            let (proposal, guardrail) = store.approve_guardrail_proposal(
                &project,
                &proposal_id,
                overrides,
                ChangeActor::Human,
            )?;
            print_out(
                &serde_json::json!({ "proposal": proposal, "guardrail": guardrail }),
                json,
            )?;
        }
        GuardrailAction::Reject {
            project,
            proposal_id,
            note,
        } => {
            let proposal = store.reject_guardrail_proposal(
                &project,
                &proposal_id,
                note,
                ChangeActor::Human,
            )?;
            print_out(&proposal, json)?;
        }
    }
    Ok(())
}

pub(crate) fn run_vein(store: &ProjectStore, action: VeinAction, json: bool) -> Result<()> {
    match action {
        VeinAction::List {
            project,
            perspective,
        } => {
            let filter_p = perspective
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(parse_vein_perspective)
                .transpose()?;
            let mut eval = store.list_causal_veins(&project)?;
            if let Some(p) = filter_p {
                eval.items.retain(|v| v.vein.perspective == Some(p));
                eval.total_count = eval.items.len();
                eval.stale_count = eval
                    .items
                    .iter()
                    .filter(|v| v.freshness == VeinFreshness::Stale)
                    .count();
            }
            print_out(&eval, json)?;
        }
        VeinAction::Get { project, vein_id } => {
            let proj = store.get_project(&project)?;
            let vein = proj
                .causal_veins
                .iter()
                .find(|v| v.id == vein_id)
                .ok_or_else(|| anyhow::anyhow!("CausalVein not found: {}", vein_id))?;
            let view = evaluate_causal_vein(&proj, vein);
            let card_markdown = format_vein_detail_card(&proj, vein);
            let mut val = serde_json::to_value(view)?;
            if let Some(obj) = val.as_object_mut() {
                obj.insert(
                    "card_markdown".to_string(),
                    serde_json::json!(card_markdown),
                );
            }
            print_out(&val, json)?;
        }
        VeinAction::Add {
            project,
            title,
            title_alias,
            layout,
            perspective,
            rationale,
            rationale_alias,
            spine_json,
            cross_links_json,
            color,
            unpinned,
            ai,
        } => {
            let parsed_layout = parse_vein_layout(&layout)?;
            let parsed_perspective = perspective
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(parse_vein_perspective)
                .transpose()?;
            let spine: Vec<CausalVeinNode> = serde_json::from_str(&spine_json)
                .map_err(|e| anyhow::anyhow!("Invalid --spine-json: {}", e))?;
            let cross_links: Vec<CausalVeinCrossLink> = match cross_links_json {
                Some(raw) if !raw.trim().is_empty() => serde_json::from_str(&raw)
                    .map_err(|e| anyhow::anyhow!("Invalid --cross-links-json: {}", e))?,
                _ => Vec::new(),
            };
            let actor = if ai {
                ChangeActor::Agent
            } else {
                ChangeActor::Human
            };
            let vein = store.add_causal_vein(
                &project,
                AddCausalVeinInput {
                    title,
                    title_alias,
                    rationale,
                    rationale_alias,
                    layout: parsed_layout,
                    perspective: parsed_perspective,
                    spine,
                    cross_links,
                    color,
                    pin_to_ide_rules: !unpinned,
                },
                actor,
            )?;
            print_out(&vein, json)?;
        }
        VeinAction::Update {
            project,
            vein_id,
            title,
            title_alias,
            clear_title_alias,
            layout,
            perspective,
            clear_perspective,
            rationale,
            rationale_alias,
            clear_rationale_alias,
            spine_json,
            cross_links_json,
            color,
            clear_color,
            pin,
            unpin,
            ai,
        } => {
            if pin && unpin {
                bail!("Cannot pass both --pin and --unpin");
            }
            let parsed_layout = layout.as_deref().map(parse_vein_layout).transpose()?;
            let perspective_opt = if clear_perspective {
                Some(None)
            } else if let Some(raw) = perspective {
                let t = raw.trim();
                if t.is_empty() {
                    Some(None)
                } else {
                    Some(Some(parse_vein_perspective(t)?))
                }
            } else {
                None
            };
            let spine: Option<Vec<CausalVeinNode>> = match spine_json {
                Some(raw) => Some(
                    serde_json::from_str(&raw)
                        .map_err(|e| anyhow::anyhow!("Invalid --spine-json: {}", e))?,
                ),
                None => None,
            };
            let cross_links: Option<Vec<CausalVeinCrossLink>> = match cross_links_json {
                Some(raw) => Some(
                    serde_json::from_str(&raw)
                        .map_err(|e| anyhow::anyhow!("Invalid --cross-links-json: {}", e))?,
                ),
                None => None,
            };
            let color_opt = if clear_color {
                Some(None)
            } else {
                color.map(|c| {
                    let t = c.trim().to_string();
                    if t.is_empty() {
                        None
                    } else {
                        Some(t)
                    }
                })
            };
            let title_alias_opt = if clear_title_alias {
                Some(None)
            } else {
                title_alias.map(|s| {
                    let t = s.trim().to_string();
                    if t.is_empty() {
                        None
                    } else {
                        Some(t)
                    }
                })
            };
            let rationale_alias_opt = if clear_rationale_alias {
                Some(None)
            } else {
                rationale_alias.map(|s| {
                    let t = s.trim().to_string();
                    if t.is_empty() {
                        None
                    } else {
                        Some(t)
                    }
                })
            };
            let pin_to_ide_rules = if pin {
                Some(true)
            } else if unpin {
                Some(false)
            } else {
                None
            };
            let actor = if ai {
                ChangeActor::Agent
            } else {
                ChangeActor::Human
            };
            let updated = store.update_causal_vein(
                &project,
                &vein_id,
                UpdateCausalVeinInput {
                    title,
                    title_alias: title_alias_opt,
                    rationale,
                    rationale_alias: rationale_alias_opt,
                    layout: parsed_layout,
                    perspective: perspective_opt,
                    spine,
                    cross_links,
                    color: color_opt,
                    pin_to_ide_rules,
                },
                actor,
            )?;
            print_out(&updated, json)?;
        }
        VeinAction::Delete {
            project,
            vein_id,
            ai,
        } => {
            let actor = if ai {
                ChangeActor::Agent
            } else {
                ChangeActor::Human
            };
            store.delete_causal_vein(&project, &vein_id, actor)?;
            print_out(&serde_json::json!({ "ok": true }), json)?;
        }
        VeinAction::Match { .. } => {
            unreachable!("VeinAction::Match is handled on the lock-free fast path in main()")
        }
        VeinAction::Impact {
            project,
            paths,
            max_hops,
        } => {
            let report = store.compute_impact_radius(&project, &paths, max_hops)?;
            print_out(&report, json)?;
        }
    }
    Ok(())
}

/// Read bounded stdin (up to 64 KiB) without blocking forever when an external host or shell
/// leaves stdin attached to an open pipe without writing EOF.
/// - Returns `None` immediately on an interactive TTY (`0ms`).
/// - Returns as soon as EOF is reached OR a complete JSON value has been received (even if the
///   host has not closed stdin yet).
/// - Times out cleanly after `timeout` so `--stop-hook` never hangs.
fn read_bounded_stdin_with_timeout(timeout: std::time::Duration) -> Option<String> {
    if std::io::stdin().is_terminal() {
        return None;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut stdin = std::io::stdin();
        let mut acc = Vec::new();
        let mut chunk = [0u8; 4096];
        while acc.len() < 64 * 1024 {
            let max_read = (64 * 1024 - acc.len()).min(chunk.len());
            match stdin.read(&mut chunk[..max_read]) {
                Ok(0) => break,
                Ok(n) => {
                    acc.extend_from_slice(&chunk[..n]);
                    if let Ok(s) = std::str::from_utf8(&acc) {
                        let trimmed = s.trim_start_matches('\u{feff}').trim();
                        if !trimmed.is_empty()
                            && serde_json::from_str::<serde_json::Value>(trimmed).is_ok()
                        {
                            break;
                        }
                    }
                }
                Err(_) => break,
            }
        }
        let _ = tx.send(String::from_utf8_lossy(&acc).into_owned());
    });
    rx.recv_timeout(timeout).ok()
}

/// Silent end-of-turn Stop Hook handler (`guardrail audit <project> --stop-hook`):
/// - Fail-open (always returns silently on missing project/non-git/I/O errors).
/// - Reads bounded stdin JSON (when piped, with a short timeout so an unclosed pipe never hangs)
///   and exits immediately if `stop_hook_active == true` to prevent infinite Stop-hook loops in
///   Claude Code / compatible hosts.
/// - Emits **0 bytes** when everything is clear; emits a single concise reminder line only when
///   there are blocking L1/L2 violations, L3 anchor touches, stale protections, pending AI proposals,
///   unlocked drafts, doc drift advisories, or unmapped core modules.
fn run_guardrail_stop_hook(store: &ProjectStore, project: &str, locale: Option<&str>) {
    if let Some(buf) = read_bounded_stdin_with_timeout(std::time::Duration::from_millis(80)) {
        let trimmed = buf.trim_start_matches('\u{feff}').trim();
        if !trimmed.is_empty() {
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) {
                if val
                    .get("stop_hook_active")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false)
                {
                    return;
                }
            }
        }
    }

    let Ok(proj) = store.get_project(project) else {
        return;
    };
    let zh = is_chinese_locale(locale.or(proj.alias_language.as_deref()));

    let mut blocking_count = 0usize;
    let mut l3_count = 0usize;
    let mut doc_drift_count = 0usize;
    let mut unmapped_vein_count = 0usize;
    if let Ok(report) = store.audit_guardrails(project, GuardrailAuditTarget::Workspace, None) {
        blocking_count = report.summary.blocking_count;
        l3_count = report
            .findings
            .iter()
            .filter(|f| f.level == GuardrailAuditLevel::L3CoreAnchorTouched)
            .count();
        doc_drift_count = report.doc_drift_advisories.len();
        unmapped_vein_count = report.unmapped_vein_candidates.len();
    }
    let gr_eval = evaluate_project_guardrails(&proj, None, None);
    let stale_count = gr_eval.stale_count;
    let unconfirmed_draft_count = gr_eval
        .items
        .iter()
        .filter(|i| i.guardrail.origin == GuardrailOrigin::AiDiscovered)
        .count();
    let pending_proposals = store
        .list_guardrail_proposals(project, false)
        .map(|items| items.len())
        .unwrap_or(0);

    if blocking_count == 0
        && l3_count == 0
        && stale_count == 0
        && pending_proposals == 0
        && unconfirmed_draft_count == 0
        && doc_drift_count == 0
        && unmapped_vein_count == 0
    {
        return;
    }

    let mut parts: Vec<String> = Vec::new();
    if zh {
        if blocking_count > 0 {
            parts.push(format!("{} 项核心保护撞线（L1/L2）", blocking_count));
        }
        if l3_count > 0 {
            parts.push(format!("{} 处触及已锁定核心文件（L3 复核）", l3_count));
        }
        if stale_count > 0 {
            parts.push(format!("{} 条核心保护已失效", stale_count));
        }
        if pending_proposals > 0 {
            parts.push(format!("{} 条待确认 AI 保护建议", pending_proposals));
        }
        if unconfirmed_draft_count > 0 {
            parts.push(format!("{} 条待锁定保护草案", unconfirmed_draft_count));
        }
        if doc_drift_count > 0 {
            parts.push(format!("{} 处关联文档可能过期", doc_drift_count));
        }
        if unmapped_vein_count > 0 {
            parts.push(format!("{} 个新核心模块尚未入功能链路", unmapped_vein_count));
        }
        println!(
            "[橙脉 AmberVein] 提醒：当前存在{}。请在回复末尾用 1 句话告知用户处理。",
            parts.join("、")
        );
    } else {
        if blocking_count > 0 {
            parts.push(format!(
                "{} blocking protection violation(s) (L1/L2)",
                blocking_count
            ));
        }
        if l3_count > 0 {
            parts.push(format!(
                "{} locked core file touch(es) (L3 review)",
                l3_count
            ));
        }
        if stale_count > 0 {
            parts.push(format!("{} stale protection(s)", stale_count));
        }
        if pending_proposals > 0 {
            parts.push(format!(
                "{} pending AI protection proposal(s)",
                pending_proposals
            ));
        }
        if unconfirmed_draft_count > 0 {
            parts.push(format!(
                "{} unlocked protection draft(s)",
                unconfirmed_draft_count
            ));
        }
        if doc_drift_count > 0 {
            parts.push(format!("{} potential doc drift(s)", doc_drift_count));
        }
        if unmapped_vein_count > 0 {
            parts.push(format!(
                "{} unmapped core module(s) outside feature flows",
                unmapped_vein_count
            ));
        }
        println!(
            "[AmberVein] Heads-up: {}. Mention this in 1 sentence at the end of your reply.",
            parts.join(", ")
        );
    }
}
