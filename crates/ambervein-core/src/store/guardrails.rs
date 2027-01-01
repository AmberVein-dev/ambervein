use super::{find_mut, ProjectStore, StoreError};
use crate::guardrails::{
    evaluate_guardrail, evaluate_project_guardrails, read_guardrail_code_window,
    read_text_file_for_symbol_check, suggest_guardrail_symbols, symbol_exists_in_source,
};
use crate::guardrails_audit::{
    audit_project_guardrails, dry_run_forbidden_patterns, validate_forbidden_patterns,
};
use crate::guardrails_compiler::{
    apply_ide_sync, normalize_ide_sync_config, preview_ide_sync, uninstall_ide_sync,
};
use crate::guardrails_discover::{discover_guardrail_candidates, GuardrailDiscoverReport};
use crate::models::{
    AddGuardrailInput, ArchGuardrail, ChangeActor, GuardrailAuditReport, GuardrailAuditTarget,
    GuardrailChangeEntry, GuardrailCodeWindow, GuardrailCollisionAction, GuardrailFreshness,
    GuardrailOrigin, GuardrailPatternDryRunReport, GuardrailRetireKind, GuardrailSymbolSuggestions,
    GuardrailsEvaluation, IdeSyncConfig, IdeSyncPreview, IdeSyncResult, IdeUninstallResult,
    PurgeGuardrailsResult, ResolveGuardrailCollisionInput, ResolveGuardrailCollisionResult,
    UpdateGuardrailInput, GUARDRAIL_CHANGELOG_LIMIT, GUARDRAIL_SOFT_LIMIT,
};
use crate::scanner::{resolve_node_path, validate_rel_path};
use chrono::Utc;
use uuid::Uuid;

impl ProjectStore {
    /// Evaluate architectural guardrails for a project with zero-token Rust freshness checks
    /// (runs disk inspection strictly outside the store lock).
    pub fn list_guardrails(
        &self,
        project_id: &str,
        scope: Option<&str>,
        keyword: Option<&str>,
    ) -> Result<GuardrailsEvaluation, StoreError> {
        let project = self.get_project(project_id)?;
        let mut eval = evaluate_project_guardrails(&project, scope, keyword);
        eval.pending_proposal_count = self.count_pending_guardrail_proposals(&project);
        Ok(eval)
    }

    pub fn add_guardrail(
        &self,
        project_id: &str,
        input: AddGuardrailInput,
        actor: ChangeActor,
    ) -> Result<(ArchGuardrail, Option<String>), StoreError> {
        let title = input.title.trim().to_string();
        let why_it_matters = input.why_it_matters.trim().to_string();
        let when_to_use = input.when_to_use.trim().to_string();
        let anti_pattern = input.anti_pattern.trim().to_string();
        if title.is_empty() {
            return Err(StoreError::RuleViolation("护栏标题（title）不能为空".to_string()));
        }
        if why_it_matters.is_empty() {
            return Err(StoreError::RuleViolation(
                "护栏事故说明（why_it_matters）不能为空".to_string(),
            ));
        }
        if when_to_use.is_empty() {
            return Err(StoreError::RuleViolation(
                "触发场景（when_to_use）不能为空".to_string(),
            ));
        }
        if anti_pattern.is_empty() {
            return Err(StoreError::RuleViolation(
                "禁止写法/禁区（anti_pattern）不能为空".to_string(),
            ));
        }

        let norm_path = validate_rel_path(&input.path).map_err(|e| {
            StoreError::RuleViolation(format!("护栏锚点路径无效（{}）：{}", input.path, e))
        })?;
        let norm_scope = match input.scope {
            Some(ref s) if !s.trim().is_empty() => Some(validate_rel_path(s).map_err(|e| {
                StoreError::RuleViolation(format!("作用域路径无效（{}）：{}", s, e))
            })?),
            _ => None,
        };
        let symbols = clean_guardrail_symbols(input.symbols);
        let forbidden_patterns = validate_forbidden_patterns(input.forbidden_patterns)?;
        let supersedes = clean_guardrail_symbols(input.supersedes);

        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let target_id = p.id.clone();

        let now = Utc::now().to_rfc3339();
        let origin = match actor {
            ChangeActor::Human => GuardrailOrigin::HumanLocked,
            ChangeActor::Agent => GuardrailOrigin::AiDiscovered,
        };
        let item = ArchGuardrail {
            id: format!("gr-{}", &Uuid::new_v4().to_string()[..8]),
            title,
            why_it_matters,
            path: norm_path,
            symbols,
            scope: norm_scope,
            when_to_use,
            anti_pattern,
            forbidden_patterns,
            origin,
            supersedes,
            created_at: now.clone(),
            updated_at: now,
        };

        p.arch_guardrails.push(item.clone());
        let total = p.arch_guardrails.len();
        let warning = if total > GUARDRAIL_SOFT_LIMIT {
            Some(format!(
                "当前项目架构护栏已达 {} 条（建议上限 {} 条），请合并或淘汰低价值/过期条目以防上下文膨胀。",
                total, GUARDRAIL_SOFT_LIMIT
            ))
        } else {
            None
        };
        p.updated_at = Utc::now().to_rfc3339();
        let should_auto_sync =
            actor != ChangeActor::Agent && p.ide_sync.enabled && !p.ide_sync.targets.is_empty();
        self.persist_for_project_by_id(&mut guard, &target_id)?;
        drop(guard);
        if should_auto_sync {
            self.try_auto_resync_ide(&target_id);
        }
        Ok((item, warning))
    }

    pub fn update_guardrail(
        &self,
        project_id: &str,
        guardrail_id: &str,
        patch: UpdateGuardrailInput,
        actor: ChangeActor,
    ) -> Result<ArchGuardrail, StoreError> {
        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let target_id = p.id.clone();

        let item = p
            .arch_guardrails
            .iter_mut()
            .find(|g| g.id == guardrail_id)
            .ok_or_else(|| StoreError::ItemNotFound(guardrail_id.to_string()))?;

        if item.origin == GuardrailOrigin::HumanLocked && actor == ChangeActor::Agent {
            return Err(StoreError::RuleViolation(format!(
                "架构护栏 [{}] 已由人工锁定（human_locked），AI 不可擅自修改；如需变更请由人类在审批台或撞线确认中更新。",
                guardrail_id
            )));
        }

        if let Some(title) = patch.title {
            let t = title.trim().to_string();
            if t.is_empty() {
                return Err(StoreError::RuleViolation("护栏标题（title）不能为空".to_string()));
            }
            item.title = t;
        }
        if let Some(why) = patch.why_it_matters {
            let w = why.trim().to_string();
            if w.is_empty() {
                return Err(StoreError::RuleViolation(
                    "护栏事故说明（why_it_matters）不能为空".to_string(),
                ));
            }
            item.why_it_matters = w;
        }
        if let Some(path) = patch.path {
            let norm = validate_rel_path(&path).map_err(|e| {
                StoreError::RuleViolation(format!("护栏锚点路径无效（{}）：{}", path, e))
            })?;
            item.path = norm;
        }
        if let Some(symbols) = patch.symbols {
            item.symbols = clean_guardrail_symbols(symbols);
        }
        if let Some(scope_opt) = patch.scope {
            item.scope = match scope_opt {
                Some(s) if !s.trim().is_empty() => Some(validate_rel_path(&s).map_err(|e| {
                    StoreError::RuleViolation(format!("作用域路径无效（{}）：{}", s, e))
                })?),
                _ => None,
            };
        }
        if let Some(when_to_use) = patch.when_to_use {
            let w = when_to_use.trim().to_string();
            if w.is_empty() {
                return Err(StoreError::RuleViolation(
                    "触发场景（when_to_use）不能为空".to_string(),
                ));
            }
            item.when_to_use = w;
        }
        if let Some(anti) = patch.anti_pattern {
            let a = anti.trim().to_string();
            if a.is_empty() {
                return Err(StoreError::RuleViolation(
                    "禁止写法/禁区（anti_pattern）不能为空".to_string(),
                ));
            }
            item.anti_pattern = a;
        }
        if let Some(patterns) = patch.forbidden_patterns {
            item.forbidden_patterns = validate_forbidden_patterns(patterns)?;
        }
        if let Some(supersedes) = patch.supersedes {
            item.supersedes = clean_guardrail_symbols(supersedes);
        }

        let now = Utc::now().to_rfc3339();
        item.updated_at = now.clone();
        let updated = item.clone();
        p.updated_at = now;
        let should_auto_sync =
            actor != ChangeActor::Agent && p.ide_sync.enabled && !p.ide_sync.targets.is_empty();
        self.persist_for_project_by_id(&mut guard, &target_id)?;
        drop(guard);
        if should_auto_sync {
            self.try_auto_resync_ide(&target_id);
        }
        Ok(updated)
    }

    pub fn delete_guardrail(
        &self,
        project_id: &str,
        guardrail_id: &str,
        actor: ChangeActor,
    ) -> Result<(), StoreError> {
        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let target_id = p.id.clone();

        let idx = p
            .arch_guardrails
            .iter()
            .position(|g| g.id == guardrail_id)
            .ok_or_else(|| StoreError::ItemNotFound(guardrail_id.to_string()))?;

        if p.arch_guardrails[idx].origin == GuardrailOrigin::HumanLocked
            && actor == ChangeActor::Agent
        {
            return Err(StoreError::RuleViolation(format!(
                "架构护栏 [{}] 已由人工锁定（human_locked），AI 不可擅自删除；如需移除请交由人类确认。",
                guardrail_id
            )));
        }

        let now = Utc::now().to_rfc3339();
        let removed = p.arch_guardrails.remove(idx);
        let default_reason = match actor {
            ChangeActor::Human => "Removed via approval desk",
            ChangeActor::Agent => "Cleaned up unlocked guardrail by AI",
        };
        let entry = build_guardrail_change_entry(&removed, None, default_reason, &now);
        push_guardrail_changelog(&mut p.guardrail_changelog, vec![entry]);
        p.updated_at = now;
        let should_auto_sync =
            actor != ChangeActor::Agent && p.ide_sync.enabled && !p.ide_sync.targets.is_empty();
        self.persist_for_project_by_id(&mut guard, &target_id)?;
        drop(guard);
        if should_auto_sync {
            self.try_auto_resync_ide(&target_id);
        }
        Ok(())
    }

    /// Batch-purge all physically `STALE` guardrails,
    /// unlock-free regardless of `human_locked` status. Strictly restricted to `ChangeActor::Human`.
    pub fn purge_stale_guardrails(
        &self,
        project_id: &str,
        actor: ChangeActor,
    ) -> Result<PurgeGuardrailsResult, StoreError> {
        let _seal = super::HumanApprovalSeal::from_actor(
            actor,
            "Batch-purging expired guardrails",
        )?;

        // Pre-evaluate disk staleness outside the exclusive store lock (avoids holding global
        // lock across multi-MB source file reads).
        let snapshot = self.get_project(project_id)?;
        let mut pre_stale: std::collections::HashMap<String, (String, Vec<String>, Option<String>)> =
            std::collections::HashMap::new();
        for g in &snapshot.arch_guardrails {
            let status = evaluate_guardrail(&snapshot, g);
            if status.freshness == GuardrailFreshness::Stale {
                pre_stale.insert(
                    g.id.clone(),
                    (g.path.clone(), g.symbols.clone(), status.stale_reason),
                );
            }
        }

        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let target_id = p.id.clone();
        let now = Utc::now().to_rfc3339();

        let mut keep = Vec::with_capacity(p.arch_guardrails.len());
        let mut purged_ids = Vec::new();
        let mut changelog_entries = Vec::new();

        for g in &p.arch_guardrails {
            let stale_match = pre_stale.get(&g.id).filter(|(path, symbols, _)| {
                *path == g.path && *symbols == g.symbols
            });
            let is_physical_stale = stale_match.is_some();
            if is_physical_stale {
                purged_ids.push(g.id.clone());
                let reason = stale_match.and_then(|(_, _, r)| r.as_deref());
                let entry = build_guardrail_change_entry(
                    g,
                    reason,
                    "Expired guardrail purged",
                    &now,
                );
                changelog_entries.push(entry);
            } else {
                keep.push(g.clone());
            }
        }

        let purged_count = purged_ids.len();
        let should_auto_sync = purged_count > 0 && p.ide_sync.enabled && !p.ide_sync.targets.is_empty();
        if purged_count > 0 {
            p.arch_guardrails = keep;
            push_guardrail_changelog(&mut p.guardrail_changelog, changelog_entries.clone());
            p.updated_at = now;
            self.persist_for_project_by_id(&mut guard, &target_id)?;
        }
        drop(guard);
        if should_auto_sync {
            self.try_auto_resync_ide(&target_id);
        }

        Ok(PurgeGuardrailsResult {
            purged_count,
            purged_ids,
            changelog_entries,
        })
    }

    pub fn set_guardrail_origin(
        &self,
        project_id: &str,
        guardrail_id: &str,
        origin: GuardrailOrigin,
        actor: ChangeActor,
    ) -> Result<ArchGuardrail, StoreError> {
        let _seal = super::HumanApprovalSeal::from_actor(
            actor,
            &format!("Changing lock state of guardrail [{}]", guardrail_id),
        )?;
        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let target_id = p.id.clone();

        let item = p
            .arch_guardrails
            .iter_mut()
            .find(|g| g.id == guardrail_id)
            .ok_or_else(|| StoreError::ItemNotFound(guardrail_id.to_string()))?;

        let now = Utc::now().to_rfc3339();
        item.origin = origin;
        item.updated_at = now.clone();
        let updated = item.clone();
        p.updated_at = now;
        let should_auto_sync = p.ide_sync.enabled && !p.ide_sync.targets.is_empty();
        self.persist_for_project_by_id(&mut guard, &target_id)?;
        drop(guard);
        if should_auto_sync {
            self.try_auto_resync_ide(&target_id);
        }
        Ok(updated)
    }

    /// Read-only 4-level Git Diff audit against the project's Architecture Guardrails.
    /// Runs strictly outside the store lock.
    pub fn audit_guardrails(
        &self,
        project_id: &str,
        target: GuardrailAuditTarget,
        commit_hash: Option<&str>,
    ) -> Result<GuardrailAuditReport, StoreError> {
        let project = self.get_project(project_id)?;
        audit_project_guardrails(&project, target, commit_hash)
    }

    /// Read-only L2 pattern dry-run with `Anchor Self-Verified ✓` verification.
    /// Runs strictly outside the store lock.
    pub fn dry_run_guardrail_patterns(
        &self,
        project_id: &str,
        anchor_path: &str,
        scope: Option<&str>,
        patterns: &[String],
    ) -> Result<GuardrailPatternDryRunReport, StoreError> {
        let project = self.get_project(project_id)?;
        dry_run_forbidden_patterns(&project, anchor_path, scope, patterns)
    }

    /// Read-only ranked symbol suggestions for 1-click L1 collision repair
    /// (Git rename follow + Diff `+` exported symbols first -> file exports, top 5).
    pub fn suggest_guardrail_symbols(
        &self,
        project_id: &str,
        anchor_path: &str,
    ) -> Result<GuardrailSymbolSuggestions, StoreError> {
        let project = self.get_project(project_id)?;
        Ok(suggest_guardrail_symbols(&project, anchor_path))
    }

    /// Read-only bounded ~12-line code window around an anchor file's bound symbols
    /// for Focus Deck approval cards.
    pub fn read_guardrail_code_window(
        &self,
        project_id: &str,
        rel_path: &str,
        symbols: &[String],
        max_lines: Option<usize>,
    ) -> Result<GuardrailCodeWindow, StoreError> {
        let project = self.get_project(project_id)?;
        Ok(read_guardrail_code_window(
            &project,
            rel_path,
            symbols,
            max_lines.unwrap_or(12),
        ))
    }

    /// Atomic human-approved collision resolution ("是我让它改的 · 放行并自动更新保护" or remove).
    ///
    /// Security invariants:
    /// - Strictly gated by `HumanApprovalSeal` (never exposed to MCP / AI agents).
    /// - Zero `allowed_paths` backdoor and never strips existing L2 `forbidden_patterns`.
    /// - For `UpdateAnchor`, validates that the target path exists on disk and every bound symbol
    ///   resolves in source, preventing silent creation of empty/broken shell guardrails.
    pub fn resolve_guardrail_collision(
        &self,
        project_id: &str,
        guardrail_id: &str,
        input: ResolveGuardrailCollisionInput,
        actor: ChangeActor,
    ) -> Result<ResolveGuardrailCollisionResult, StoreError> {
        let _seal = super::HumanApprovalSeal::from_actor(
            actor,
            &format!("Resolving collision on guardrail [{}]", guardrail_id),
        )?;

        // Pre-validate disk targets outside the exclusive store lock.
        let snapshot = self.get_project(project_id)?;
        let existing = snapshot
            .arch_guardrails
            .iter()
            .find(|g| g.id == guardrail_id)
            .ok_or_else(|| StoreError::ItemNotFound(guardrail_id.to_string()))?
            .clone();

        let validated_update = match input.action {
            GuardrailCollisionAction::DeleteGuardrail => None,
            GuardrailCollisionAction::UpdateAnchor => {
                let target_path = match input.new_path {
                    Some(ref raw) if !raw.trim().is_empty() => {
                        validate_rel_path(raw).map_err(|e| {
                            StoreError::RuleViolation(format!(
                                "更新后的护栏路径无效（{}）：{}",
                                raw, e
                            ))
                        })?
                    }
                    _ => existing.path.clone(),
                };
                let abs = resolve_node_path(&snapshot, &target_path).map_err(|e| {
                    StoreError::RuleViolation(format!(
                        "更新后的护栏路径无法解析（{}）：{}",
                        target_path, e
                    ))
                })?;
                if !abs.exists() {
                    return Err(StoreError::RuleViolation(format!(
                        "目标路径 '{}' 在磁盘上不存在，无法自动更新保护；如文件已删除请改选删除该护栏。",
                        target_path
                    )));
                }
                let target_symbols = match input.new_symbols {
                    Some(raw) => clean_guardrail_symbols(raw),
                    None => existing.symbols.clone(),
                };
                if abs.is_file() {
                    if !existing.symbols.is_empty() && target_symbols.is_empty() {
                        return Err(StoreError::RuleViolation(
                            "为防止产生空壳护栏，文件级护栏更新时至少需保留 1 个有效符号锚点。"
                                .to_string(),
                        ));
                    }
                    if !target_symbols.is_empty() {
                        let content = read_text_file_for_symbol_check(&abs)
                            .map_err(StoreError::RuleViolation)?;
                        let missing: Vec<String> = target_symbols
                            .iter()
                            .filter(|s| !symbol_exists_in_source(&target_path, &content, s))
                            .cloned()
                            .collect();
                        if !missing.is_empty() {
                            return Err(StoreError::RuleViolation(format!(
                                "以下符号在 '{}' 中不存在，已阻止生成空壳护栏：{}",
                                target_path,
                                missing.join(", ")
                            )));
                        }
                    }
                }
                let target_title = match input.new_title {
                    Some(ref t) => {
                        let trimmed = t.trim().to_string();
                        if trimmed.is_empty() {
                            return Err(StoreError::RuleViolation(
                                "护栏标题（title）不能为空".to_string(),
                            ));
                        }
                        Some(trimmed)
                    }
                    None => None,
                };
                Some((target_path, target_symbols, target_title))
            }
        };

        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let target_id = p.id.clone();
        let now = Utc::now().to_rfc3339();
        let note_clean = input
            .note
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let result = match input.action {
            GuardrailCollisionAction::DeleteGuardrail => {
                let idx = p
                    .arch_guardrails
                    .iter()
                    .position(|g| g.id == guardrail_id)
                    .ok_or_else(|| StoreError::ItemNotFound(guardrail_id.to_string()))?;
                let removed = p.arch_guardrails.remove(idx);
                let entry = GuardrailChangeEntry {
                    id: removed.id.clone(),
                    title: removed.title.clone(),
                    old_path: removed.path.clone(),
                    action: GuardrailRetireKind::Removed,
                    target_path: None,
                    replaced_by: None,
                    reason: note_clean.unwrap_or_else(|| {
                        "Collision resolved: guardrail removed by human".to_string()
                    }),
                    archived_at: now.clone(),
                };
                push_guardrail_changelog(&mut p.guardrail_changelog, vec![entry]);
                ResolveGuardrailCollisionResult {
                    action: GuardrailCollisionAction::DeleteGuardrail,
                    guardrail: None,
                    deleted_guardrail_id: Some(removed.id),
                }
            }
            GuardrailCollisionAction::UpdateAnchor => {
                let (target_path, target_symbols, target_title) = validated_update.unwrap();
                let item = p
                    .arch_guardrails
                    .iter_mut()
                    .find(|g| g.id == guardrail_id)
                    .ok_or_else(|| StoreError::ItemNotFound(guardrail_id.to_string()))?;
                let old_path = item.path.clone();
                let old_title = item.title.clone();
                item.path = target_path.clone();
                item.symbols = target_symbols;
                if let Some(title) = target_title {
                    item.title = title;
                }
                item.origin = GuardrailOrigin::HumanLocked;
                item.updated_at = now.clone();
                let updated = item.clone();
                let entry = GuardrailChangeEntry {
                    id: updated.id.clone(),
                    title: old_title,
                    old_path,
                    action: GuardrailRetireKind::Migrated,
                    target_path: Some(target_path),
                    replaced_by: None,
                    reason: note_clean.unwrap_or_else(|| {
                        "Collision resolved: anchor updated by human".to_string()
                    }),
                    archived_at: now.clone(),
                };
                push_guardrail_changelog(&mut p.guardrail_changelog, vec![entry]);
                ResolveGuardrailCollisionResult {
                    action: GuardrailCollisionAction::UpdateAnchor,
                    guardrail: Some(updated),
                    deleted_guardrail_id: None,
                }
            }
        };

        p.updated_at = now;
        let should_auto_sync = p.ide_sync.enabled && !p.ide_sync.targets.is_empty();
        self.persist_for_project_by_id(&mut guard, &target_id)?;
        drop(guard);
        if should_auto_sync {
            self.try_auto_resync_ide(&target_id);
        }
        Ok(result)
    }

    /// Bounded read-only cold-start static pre-screener (V1.0-Lite) returning Top 8–12
    /// candidate core anchor files with suggested symbols and an AI bootstrap prompt.
    /// Runs strictly outside the store lock and never writes to disk or mutates the store.
    pub fn discover_guardrail_candidates(
        &self,
        project_id: &str,
        limit: Option<usize>,
        include_guarded: bool,
        locale: Option<&str>,
    ) -> Result<GuardrailDiscoverReport, StoreError> {
        let project = self.get_project(project_id)?;
        discover_guardrail_candidates(&project, limit, include_guarded, locale)
    }

    /// Pure read-only preview of Compile-to-IDE sync (zero disk writes).
    pub fn preview_ide_guardrails_sync(
        &self,
        project_id: &str,
        config_override: Option<IdeSyncConfig>,
    ) -> Result<IdeSyncPreview, StoreError> {
        let project = self.get_project(project_id)?;
        let cfg = config_override.map(normalize_ide_sync_config);
        preview_ide_sync(&project, cfg.as_ref()).map_err(StoreError::RuleViolation)
    }

    /// Explicitly configure and/or execute idempotent Compile-to-IDE sync to disk.
    /// Strictly restricted to `ChangeActor::Human` to enforce non-destructive opt-in authorization.
    pub fn sync_ide_guardrails(
        &self,
        project_id: &str,
        config_override: Option<IdeSyncConfig>,
        actor: ChangeActor,
    ) -> Result<IdeSyncResult, StoreError> {
        let _seal = super::HumanApprovalSeal::from_actor(
            actor,
            "Authorizing and writing Compile-to-IDE files",
        )?;

        let project = self.get_project(project_id)?;
        let mut effective = normalize_ide_sync_config(config_override.unwrap_or_else(|| project.ide_sync.clone()));
        if effective.enabled && effective.targets.is_empty() {
            return Err(StoreError::RuleViolation(
                "请至少勾选一个目标 IDE 宿主后再开启同步。".to_string(),
            ));
        }

        if !effective.enabled {
            let mut guard = self.lock_and_reload()?;
            let p = find_mut(&mut guard.projects, &project.id)?;
            let target_id = p.id.clone();
            effective.last_synced_at = p.ide_sync.last_synced_at.clone();
            effective.last_fingerprint = p.ide_sync.last_fingerprint.clone();
            p.ide_sync = effective.clone();
            p.updated_at = Utc::now().to_rfc3339();
            self.persist_for_project_by_id(&mut guard, &target_id)?;
            return Ok(IdeSyncResult {
                project_id: target_id,
                config: effective,
                fingerprint: String::new(),
                compiled_guardrail_count: 0,
                compiled_logic_link_count: 0,
                compiled_vein_count: 0,
                written_count: 0,
                unchanged_count: 0,
                deleted_count: 0,
                skipped_stale_locked: Vec::new(),
                skipped_stale_veins: Vec::new(),
                broken_logic_links: Vec::new(),
                touched_files: Vec::new(),
            });
        }

        let res = apply_ide_sync(&project, &effective).map_err(StoreError::RuleViolation)?;
        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, &project.id)?;
        let target_id = p.id.clone();
        p.ide_sync = res.config.clone();
        p.updated_at = Utc::now().to_rfc3339();
        self.persist_for_project_by_id(&mut guard, &target_id)?;
        Ok(res)
    }

    /// Zero-residue uninstall of all AmberVein-managed IDE rule files/blocks + `.git/info/exclude`,
    /// resetting `ide_sync.enabled = false`. Strictly restricted to `ChangeActor::Human`.
    pub fn uninstall_ide_guardrails(
        &self,
        project_id: &str,
        actor: ChangeActor,
    ) -> Result<IdeUninstallResult, StoreError> {
        let _seal = super::HumanApprovalSeal::from_actor(
            actor,
            "Uninstalling Compile-to-IDE files",
        )?;
        let project = self.get_project(project_id)?;
        let res = uninstall_ide_sync(&project).map_err(StoreError::RuleViolation)?;
        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, &project.id)?;
        let target_id = p.id.clone();
        p.ide_sync.enabled = false;
        p.ide_sync.last_synced_at = None;
        p.ide_sync.last_fingerprint = None;
        p.updated_at = Utc::now().to_rfc3339();
        self.persist_for_project_by_id(&mut guard, &target_id)?;
        Ok(res)
    }

    /// Best-effort incremental recompile when the user has already opted into IDE sync.
    /// Zero disk writes when compiled output fingerprint is unchanged.
    pub(super) fn try_auto_resync_ide(&self, project_id: &str) {
        let Ok(project) = self.get_project(project_id) else {
            return;
        };
        if !project.ide_sync.enabled || project.ide_sync.targets.is_empty() {
            return;
        }
        let Ok(res) = apply_ide_sync(&project, &project.ide_sync) else {
            return;
        };
        if res.written_count == 0 && res.deleted_count == 0 {
            return;
        }
        if let Ok(mut guard) = self.lock_and_reload() {
            if let Ok(p) = find_mut(&mut guard.projects, &project.id) {
                let target_id = p.id.clone();
                p.ide_sync.last_synced_at = res.config.last_synced_at;
                p.ide_sync.last_fingerprint = res.config.last_fingerprint;
                let _ = self.persist_for_project_by_id(&mut guard, &target_id);
            }
        }
    }
}

pub(super) fn clean_guardrail_symbols(raw: Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    for s in raw {
        let trimmed = s.trim();
        if !trimmed.is_empty() && !out.iter().any(|existing: &String| existing == trimmed) {
            out.push(trimmed.to_string());
        }
    }
    out
}

fn build_guardrail_change_entry(
    g: &ArchGuardrail,
    stale_reason: Option<&str>,
    fallback_reason: &str,
    archived_at: &str,
) -> GuardrailChangeEntry {
    GuardrailChangeEntry {
        id: g.id.clone(),
        title: g.title.clone(),
        old_path: g.path.clone(),
        action: GuardrailRetireKind::Removed,
        target_path: None,
        replaced_by: None,
        reason: stale_reason.unwrap_or(fallback_reason).to_string(),
        archived_at: archived_at.to_string(),
    }
}

fn push_guardrail_changelog(
    changelog: &mut Vec<GuardrailChangeEntry>,
    mut new_entries: Vec<GuardrailChangeEntry>,
) {
    if new_entries.is_empty() {
        return;
    }
    new_entries.append(changelog);
    new_entries.truncate(GUARDRAIL_CHANGELOG_LIMIT);
    *changelog = new_entries;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::IdeSyncTarget;
    use std::fs;

    fn sample_add_input(path: &str, symbols: Vec<&str>) -> AddGuardrailInput {
        AddGuardrailInput {
            title: "Core Engine".to_string(),
            why_it_matters: "Prevents regressions".to_string(),
            path: path.to_string(),
            symbols: symbols.into_iter().map(String::from).collect(),
            scope: Some("src".to_string()),
            when_to_use: "Whenever touching core".to_string(),
            anti_pattern: "Do not bypass".to_string(),
            forbidden_patterns: vec![],
            supersedes: vec![],
        }
    }

    fn setup_store() -> (std::path::PathBuf, std::path::PathBuf, ProjectStore, String) {
        let tmp = std::env::temp_dir().join(format!("ambervein_store_gr_{}", Uuid::new_v4()));
        let repo = tmp.join("repo");
        fs::create_dir_all(repo.join("src")).unwrap();
        fs::write(repo.join("src/core.rs"), "pub fn core_run() {}\n").unwrap();
        fs::write(repo.join("src/v2.rs"), "pub fn v2_run() {}\n").unwrap();
        let store = ProjectStore::open(tmp.join("store.json")).unwrap();
        let proj = store
            .create_project(
                "GuardrailStoreDemo".to_string(),
                repo.to_string_lossy().to_string(),
                "software_dev".to_string(),
                String::new(),
            )
            .unwrap();
        (tmp, repo, store, proj.id)
    }

    #[test]
    fn add_guardrail_validates_fields_dedups_symbols_assigns_origin_and_warns_over_soft_limit() {
        let (tmp, _repo, store, pid) = setup_store();

        // Empty required fields rejected
        let mut bad_title = sample_add_input("src/core.rs", vec!["core_run"]);
        bad_title.title = "   ".to_string();
        assert!(matches!(
            store.add_guardrail(&pid, bad_title, ChangeActor::Human),
            Err(StoreError::RuleViolation(_))
        ));

        let mut bad_why = sample_add_input("src/core.rs", vec![]);
        bad_why.why_it_matters = "".to_string();
        assert!(store.add_guardrail(&pid, bad_why, ChangeActor::Human).is_err());

        let mut bad_when = sample_add_input("src/core.rs", vec![]);
        bad_when.when_to_use = "  ".to_string();
        assert!(store.add_guardrail(&pid, bad_when, ChangeActor::Human).is_err());

        let mut bad_anti = sample_add_input("src/core.rs", vec![]);
        bad_anti.anti_pattern = "".to_string();
        assert!(store.add_guardrail(&pid, bad_anti, ChangeActor::Human).is_err());

        // Traversal path, traversal scope, bad regex rejected
        assert!(store
            .add_guardrail(&pid, sample_add_input("../escape.rs", vec![]), ChangeActor::Human)
            .is_err());
        let mut bad_scope = sample_add_input("src/core.rs", vec![]);
        bad_scope.scope = Some("../outside".to_string());
        assert!(store.add_guardrail(&pid, bad_scope, ChangeActor::Human).is_err());

        let mut bad_regex = sample_add_input("src/core.rs", vec![]);
        bad_regex.forbidden_patterns = vec!["re:[invalid".to_string()];
        assert!(store.add_guardrail(&pid, bad_regex, ChangeActor::Human).is_err());

        // Origin assignment + symbol/supersedes trimming & dedup + empty scope normalized to None
        let mut rich = sample_add_input("./src\\core.rs", vec![" core_run ", "", "core_run", "extra"]);
        rich.scope = Some("   ".to_string());
        rich.supersedes = vec![" gr-old ".to_string(), "gr-old".to_string(), "".to_string()];
        let (human_gr, warn1) = store.add_guardrail(&pid, rich, ChangeActor::Human).unwrap();
        assert_eq!(human_gr.origin, GuardrailOrigin::HumanLocked);
        assert_eq!(human_gr.path, "src/core.rs");
        assert_eq!(human_gr.scope, None);
        assert_eq!(human_gr.symbols, vec!["core_run", "extra"]);
        assert_eq!(human_gr.supersedes, vec!["gr-old"]);
        assert!(warn1.is_none());

        let (agent_gr, _) = store
            .add_guardrail(&pid, sample_add_input("src/v2.rs", vec!["v2_run"]), ChangeActor::Agent)
            .unwrap();
        assert_eq!(agent_gr.origin, GuardrailOrigin::AiDiscovered);

        // Fill up to GUARDRAIL_SOFT_LIMIT (no warning) then +1 (emits soft-limit warning)
        for i in 2..GUARDRAIL_SOFT_LIMIT {
            let mut inp = sample_add_input("src/core.rs", vec![]);
            inp.title = format!("Rule {}", i);
            let (_, w) = store.add_guardrail(&pid, inp, ChangeActor::Agent).unwrap();
            assert!(w.is_none(), "rule #{} should not warn yet", i + 1);
        }
        let mut over = sample_add_input("src/core.rs", vec![]);
        over.title = "Rule Over Limit".to_string();
        let (_, warn_over) = store.add_guardrail(&pid, over, ChangeActor::Agent).unwrap();
        assert!(warn_over.is_some());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn human_locked_guardrail_blocks_agent_mutations_unlock_and_delete() {
        let (tmp, _repo, store, pid) = setup_store();

        let (locked, _) = store
            .add_guardrail(&pid, sample_add_input("src/core.rs", vec!["core_run"]), ChangeActor::Human)
            .unwrap();
        let (unlocked, _) = store
            .add_guardrail(&pid, sample_add_input("src/v2.rs", vec!["v2_run"]), ChangeActor::Agent)
            .unwrap();

        // Agent cannot self-promote an unlocked guardrail to human_locked, nor update/delete/unlock a human_locked guardrail
        assert!(store
            .set_guardrail_origin(&pid, &unlocked.id, GuardrailOrigin::HumanLocked, ChangeActor::Agent)
            .is_err());
        assert!(store
            .update_guardrail(
                &pid,
                &locked.id,
                UpdateGuardrailInput {
                    title: Some("Hijacked".to_string()),
                    ..Default::default()
                },
                ChangeActor::Agent,
            )
            .is_err());
        assert!(store.delete_guardrail(&pid, &locked.id, ChangeActor::Agent).is_err());
        assert!(store
            .set_guardrail_origin(&pid, &locked.id, GuardrailOrigin::AiDiscovered, ChangeActor::Agent)
            .is_err());

        // Human CAN update, unlock, and delete human_locked guardrail
        let updated = store
            .update_guardrail(
                &pid,
                &locked.id,
                UpdateGuardrailInput {
                    title: Some("Updated By Human".to_string()),
                    scope: Some(None),
                    ..Default::default()
                },
                ChangeActor::Human,
            )
            .unwrap();
        assert_eq!(updated.title, "Updated By Human");
        assert_eq!(updated.scope, None);

        let unlocked_by_human = store
            .set_guardrail_origin(&pid, &locked.id, GuardrailOrigin::AiDiscovered, ChangeActor::Human)
            .unwrap();
        assert_eq!(unlocked_by_human.origin, GuardrailOrigin::AiDiscovered);

        // Agent CAN delete an ai_discovered guardrail
        store.delete_guardrail(&pid, &unlocked.id, ChangeActor::Agent).unwrap();

        // Missing guardrail ID returns ItemNotFound
        assert!(matches!(
            store.delete_guardrail(&pid, "gr-nonexistent", ChangeActor::Human),
            Err(StoreError::ItemNotFound(_))
        ));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn purge_stale_guardrails_restricts_agent_caps_changelog_and_blocks_agent_ide_sync() {
        let (tmp, _repo, store, pid) = setup_store();

        // 1 fresh locked, 1 stale locked (missing symbol)
        let (fresh, _) = store
            .add_guardrail(&pid, sample_add_input("src/core.rs", vec!["core_run"]), ChangeActor::Human)
            .unwrap();
        let (stale, _) = store
            .add_guardrail(&pid, sample_add_input("src/core.rs", vec!["deleted_sym"]), ChangeActor::Human)
            .unwrap();

        // Agent cannot batch-purge
        assert!(store.purge_stale_guardrails(&pid, ChangeActor::Agent).is_err());

        // Human batch-purge removes physical STALE (even when human_locked) while preserving fresh
        let purged = store.purge_stale_guardrails(&pid, ChangeActor::Human).unwrap();
        assert_eq!(purged.purged_count, 1);
        assert!(purged.purged_ids.contains(&stale.id));
        let proj = store.get_project(&pid).unwrap();
        assert_eq!(proj.arch_guardrails.len(), 1);
        assert_eq!(proj.arch_guardrails[0].id, fresh.id);
        assert_eq!(proj.guardrail_changelog.len(), 1);

        // Verify changelog hard cap at GUARDRAIL_CHANGELOG_LIMIT
        for i in 0..(GUARDRAIL_CHANGELOG_LIMIT + 5) {
            let mut inp = sample_add_input("src/core.rs", vec![]);
            inp.title = format!("Temp {}", i);
            let (g, _) = store.add_guardrail(&pid, inp, ChangeActor::Agent).unwrap();
            store.delete_guardrail(&pid, &g.id, ChangeActor::Agent).unwrap();
        }
        assert_eq!(
            store.get_project(&pid).unwrap().guardrail_changelog.len(),
            GUARDRAIL_CHANGELOG_LIMIT
        );

        // IDE sync & uninstall strictly reject Agent and reject enabled+empty targets
        let empty_cfg = IdeSyncConfig {
            enabled: true,
            targets: vec![],
            ..Default::default()
        };
        assert!(store.sync_ide_guardrails(&pid, Some(empty_cfg.clone()), ChangeActor::Agent).is_err());
        assert!(store.sync_ide_guardrails(&pid, Some(empty_cfg), ChangeActor::Human).is_err());
        assert!(store.uninstall_ide_guardrails(&pid, ChangeActor::Agent).is_err());

        // Disabling ide_sync via Human persists cleanly with zero disk writes
        let disabled_cfg = IdeSyncConfig {
            enabled: false,
            targets: vec![IdeSyncTarget::ClaudeMd],
            ..Default::default()
        };
        let res = store.sync_ide_guardrails(&pid, Some(disabled_cfg), ChangeActor::Human).unwrap();
        assert_eq!(res.written_count, 0);
        assert!(!res.config.enabled);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn agent_write_paths_never_wash_human_locked_ide_rules_or_bypass_defenses() {
        use crate::git_ops::{read_git_file_hunks, test_run_git_helper, GitAuditFileChange, GitFileKind};
        use crate::hygiene::detect_doc_drift;
        use crate::models::{
            DocDriftTriggerKind, GuardrailAuditLevel, IdeGitMode, LinkKind,
        };
        use crate::neural::{project_neural_slice, NeuralSliceOptions, NeuralTruthView, SliceToolMode};

        let (tmp, repo, store, pid) = setup_store();
        fs::create_dir_all(repo.join("docs")).unwrap();
        fs::write(repo.join("docs/arch.md"), "# Core Architecture\n").unwrap();
        let mut core_src = String::from("pub fn core_run() {}\n");
        for i in 0..20 {
            core_src.push_str(&format!("pub fn core_helper_{}() {{}}\n", i));
        }
        fs::write(repo.join("src/core.rs"), &core_src).unwrap();
        fs::write(
            repo.join("src/v2.rs"),
            "use crate::core::core_run;\npub fn v2_run() { core_run(); }\n",
        )
        .unwrap();

        test_run_git_helper(&repo, &["init"]);
        test_run_git_helper(&repo, &["config", "user.email", "test@example.com"]);
        test_run_git_helper(&repo, &["config", "user.name", "Test"]);
        test_run_git_helper(&repo, &["add", "."]);
        test_run_git_helper(&repo, &["commit", "-m", "init"]);

        store
            .add_node_link(
                &pid,
                "docs/arch.md",
                "src/core.rs",
                "documents".to_string(),
                None,
                None,
                None,
                None,
                Some(LinkKind::Logic),
                None,
                Some(true),
            )
            .unwrap();

        let mut locked_input = sample_add_input("src/core.rs", vec!["core_run"]);
        locked_input.forbidden_patterns = vec!["RAW_BYPASS_CALL".to_string()];
        let (locked, _) = store
            .add_guardrail(&pid, locked_input, ChangeActor::Human)
            .unwrap();
        assert_eq!(locked.origin, GuardrailOrigin::HumanLocked);

        // Human explicitly enables Compile-to-IDE sync to CLAUDE.md
        let sync_cfg = IdeSyncConfig {
            enabled: true,
            targets: vec![IdeSyncTarget::ClaudeMd],
            include_pending: false,
            include_logic_map: false,
            git_mode: IdeGitMode::LocalExclude,
            last_synced_at: None,
            last_fingerprint: None,
        };
        let initial_sync = store
            .sync_ide_guardrails(&pid, Some(sync_cfg), ChangeActor::Human)
            .unwrap();
        assert_eq!(initial_sync.compiled_guardrail_count, 1);
        let claude_path = repo.join("CLAUDE.md");
        let claude_before = fs::read_to_string(&claude_path).unwrap();
        assert!(claude_before.contains("src/core.rs#core_run"));
        let fp_before = store.get_project(&pid).unwrap().ide_sync.last_fingerprint.clone();

        // 1. Agent add_guardrail / delete_guardrail MUST NOT trigger try_auto_resync_ide
        let (draft_gr, _) = store
            .add_guardrail(&pid, sample_add_input("src/v2.rs", vec!["v2_run"]), ChangeActor::Agent)
            .unwrap();
        assert_eq!(fs::read_to_string(&claude_path).unwrap(), claude_before);
        assert_eq!(store.get_project(&pid).unwrap().ide_sync.last_fingerprint, fp_before);
        store.delete_guardrail(&pid, &draft_gr.id, ChangeActor::Agent).unwrap();
        assert_eq!(fs::read_to_string(&claude_path).unwrap(), claude_before);
        assert_eq!(store.get_project(&pid).unwrap().ide_sync.last_fingerprint, fp_before);

        // 2. Neural slice `[LAW|MUST]`, discover, hygiene & audit defenses remain active
        let proj_synced = store.get_project(&pid).unwrap();
        let truth = NeuralTruthView::from_project(&proj_synced);
        let slice = project_neural_slice(
            &truth,
            None,
            None,
            &NeuralSliceOptions::new("src/core.rs", SliceToolMode::Edit),
        );
        assert!(slice.laws.iter().any(|l| l.guardrail_id == locked.id));
        let disc_filtered = store
            .discover_guardrail_candidates(&pid, Some(12), false, Some("en"))
            .unwrap();
        assert!(!disc_filtered.candidates.iter().any(|c| c.path == "src/core.rs"));
        let drift = detect_doc_drift(
            &proj_synced,
            &[GitAuditFileChange {
                path: "src/core.rs".to_string(),
                old_path: None,
                kind: GitFileKind::Modified,
                added_lines: vec![(1, "// minor touch".to_string())],
                deleted_line_count: 0,
            }],
        );
        assert!(drift
            .iter()
            .any(|d| d.triggers.contains(&DocDriftTriggerKind::GuardrailAnchorTouched)));

        // 3. Break bound symbol + violate L2 -> audit & hunks enforce L1/L2, and Agent write paths STILL cannot wash CLAUDE.md
        let broken_core = core_src.replace("core_run", "core_renamed");
        fs::write(repo.join("src/core.rs"), broken_core).unwrap();
        fs::write(
            repo.join("src/v2.rs"),
            "pub fn v2_run() { let _ = RAW_BYPASS_CALL(); }\n",
        )
        .unwrap();

        let audit = store
            .audit_guardrails(&pid, GuardrailAuditTarget::Workspace, None)
            .unwrap();
        assert!(!audit.summary.passed);
        assert!(audit
            .findings
            .iter()
            .any(|f| f.level == GuardrailAuditLevel::L1SymbolBroken && f.guardrail_id == locked.id));
        assert!(audit
            .findings
            .iter()
            .any(|f| f.level == GuardrailAuditLevel::L2ForbiddenPattern && f.guardrail_id == locked.id));

        let v2_hunks = read_git_file_hunks(&proj_synced, "src/v2.rs").unwrap();
        assert!(v2_hunks.high_risk_hunk_count >= 1);

        let (draft_after_break, _) = store
            .add_guardrail(&pid, sample_add_input("src/v2.rs", vec!["v2_run"]), ChangeActor::Agent)
            .unwrap();
        store
            .delete_guardrail(&pid, &draft_after_break.id, ChangeActor::Agent)
            .unwrap();
        assert_eq!(fs::read_to_string(&claude_path).unwrap(), claude_before);
        assert_eq!(store.get_project(&pid).unwrap().ide_sync.last_fingerprint, fp_before);

        let _ = fs::remove_dir_all(&tmp);
    }
}
