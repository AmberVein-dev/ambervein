use super::{find_mut, ProjectStore, StoreError};
use crate::guardrails::{evaluate_guardrail, evaluate_project_guardrails};
use crate::guardrails_audit::{audit_project_guardrails, validate_forbidden_patterns};
use crate::guardrails_compiler::{
    apply_ide_sync, normalize_ide_sync_config, preview_ide_sync, uninstall_ide_sync,
};
use crate::guardrails_discover::{discover_guardrail_candidates, GuardrailDiscoverReport};
use crate::models::{
    AddGuardrailInput, ArchGuardrail, ChangeActor, GuardrailAuditReport, GuardrailAuditTarget,
    GuardrailChangeEntry, GuardrailFreshness, GuardrailOrigin, GuardrailRetireKind,
    GuardrailRetireProposal, GuardrailsEvaluation, IdeSyncConfig, IdeSyncPreview, IdeSyncResult,
    IdeUninstallResult, ProposeGuardrailRetireInput, PurgeGuardrailsResult, UpdateGuardrailInput,
    GUARDRAIL_CHANGELOG_LIMIT, GUARDRAIL_SOFT_LIMIT,
};
use crate::scanner::validate_rel_path;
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
        Ok(evaluate_project_guardrails(&project, scope, keyword))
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
            retire_proposal: None,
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
        let should_auto_sync = p.ide_sync.enabled && !p.ide_sync.targets.is_empty();
        self.persist_for_project(&mut guard, &target_id)?;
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
                "架构护栏 [{}] 已由人工锁定（human_locked），AI 不可擅自修改；重构需退役请改用 retire 提案，或由人工在审批台编辑。",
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
        let should_auto_sync = p.ide_sync.enabled && !p.ide_sync.targets.is_empty();
        self.persist_for_project(&mut guard, &target_id)?;
        drop(guard);
        if should_auto_sync {
            self.try_auto_resync_ide(&target_id);
        }
        Ok(updated)
    }

    /// Attach a non-destructive semantic retirement proposal (`migrated` | `removed`) to a guardrail.
    /// Intentionally allowed for `ChangeActor::Agent` even on `human_locked` guardrails because it
    /// never alters the guardrail's body, symbols, or lock state — human approval/purge is still required.
    pub fn propose_guardrail_retire(
        &self,
        project_id: &str,
        guardrail_id: &str,
        input: ProposeGuardrailRetireInput,
        _actor: ChangeActor,
    ) -> Result<ArchGuardrail, StoreError> {
        let reason = input.reason.trim().to_string();
        if reason.is_empty() {
            return Err(StoreError::RuleViolation(
                "Retirement reason (`reason`) cannot be empty.".to_string(),
            ));
        }

        let target_path = match input.target_path {
            Some(ref p) if !p.trim().is_empty() => Some(validate_rel_path(p).map_err(|e| {
                StoreError::RuleViolation(format!("Invalid target_path ({}): {}", p, e))
            })?),
            _ => None,
        };
        let replaced_by = input
            .replaced_by
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        if input.kind == GuardrailRetireKind::Migrated
            && target_path.is_none()
            && replaced_by.is_none()
        {
            return Err(StoreError::RuleViolation(
                "For kind='migrated', provide at least `target_path` or `replaced_by`.".to_string(),
            ));
        }

        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let target_id = p.id.clone();

        let item = p
            .arch_guardrails
            .iter_mut()
            .find(|g| g.id == guardrail_id)
            .ok_or_else(|| StoreError::ItemNotFound(guardrail_id.to_string()))?;

        let now = Utc::now().to_rfc3339();
        item.retire_proposal = Some(GuardrailRetireProposal {
            kind: input.kind,
            target_path,
            replaced_by,
            reason,
            proposed_at: now.clone(),
        });
        item.updated_at = now.clone();
        let updated = item.clone();
        p.updated_at = now;
        let should_auto_sync = p.ide_sync.enabled && !p.ide_sync.targets.is_empty();
        self.persist_for_project(&mut guard, &target_id)?;
        drop(guard);
        if should_auto_sync {
            self.try_auto_resync_ide(&target_id);
        }
        Ok(updated)
    }

    /// Clear an existing semantic retirement proposal (e.g. human decides to keep the guardrail).
    pub fn dismiss_guardrail_retire(
        &self,
        project_id: &str,
        guardrail_id: &str,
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
                "架构护栏 [{}] 已由人工锁定（human_locked），AI 不可撤回或篡改人工审批状态。",
                guardrail_id
            )));
        }

        let now = Utc::now().to_rfc3339();
        item.retire_proposal = None;
        item.updated_at = now.clone();
        let updated = item.clone();
        p.updated_at = now;
        let should_auto_sync = p.ide_sync.enabled && !p.ide_sync.targets.is_empty();
        self.persist_for_project(&mut guard, &target_id)?;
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
                "架构护栏 [{}] 已由人工锁定（human_locked），AI 不可擅自删除；请改用 retire 提交退役提案。",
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
        let should_auto_sync = p.ide_sync.enabled && !p.ide_sync.targets.is_empty();
        self.persist_for_project(&mut guard, &target_id)?;
        drop(guard);
        if should_auto_sync {
            self.try_auto_resync_ide(&target_id);
        }
        Ok(())
    }

    /// Batch-purge all expired guardrails (physical `STALE` or AI semantic `retire_proposal`),
    /// unlock-free regardless of `human_locked` status. Strictly restricted to `ChangeActor::Human`.
    pub fn purge_stale_guardrails(
        &self,
        project_id: &str,
        actor: ChangeActor,
    ) -> Result<PurgeGuardrailsResult, StoreError> {
        if actor != ChangeActor::Human {
            return Err(StoreError::RuleViolation(
                "Only Human (approval desk / CLI) can batch-purge expired guardrails.".to_string(),
            ));
        }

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
            let has_retire_proposal = g.retire_proposal.is_some();
            if is_physical_stale || has_retire_proposal {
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
            self.persist_for_project(&mut guard, &target_id)?;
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
        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let target_id = p.id.clone();

        let item = p
            .arch_guardrails
            .iter_mut()
            .find(|g| g.id == guardrail_id)
            .ok_or_else(|| StoreError::ItemNotFound(guardrail_id.to_string()))?;

        if actor == ChangeActor::Agent {
            return Err(StoreError::RuleViolation(format!(
                "架构护栏 [{}] 仅允许人工通过桌面端或 CLI 锁定或解锁，AI 不可单方面变更锁定状态。",
                guardrail_id
            )));
        }

        let now = Utc::now().to_rfc3339();
        item.origin = origin;
        item.updated_at = now.clone();
        let updated = item.clone();
        p.updated_at = now;
        let should_auto_sync = p.ide_sync.enabled && !p.ide_sync.targets.is_empty();
        self.persist_for_project(&mut guard, &target_id)?;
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
        if actor != ChangeActor::Human {
            return Err(StoreError::RuleViolation(
                "Only Human (approval desk / CLI) can authorize and write Compile-to-IDE files."
                    .to_string(),
            ));
        }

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
            self.persist_for_project(&mut guard, &target_id)?;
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
        self.persist_for_project(&mut guard, &target_id)?;
        Ok(res)
    }

    /// Zero-residue uninstall of all AmberVein-managed IDE rule files/blocks + `.git/info/exclude`,
    /// resetting `ide_sync.enabled = false`. Strictly restricted to `ChangeActor::Human`.
    pub fn uninstall_ide_guardrails(
        &self,
        project_id: &str,
        actor: ChangeActor,
    ) -> Result<IdeUninstallResult, StoreError> {
        if actor != ChangeActor::Human {
            return Err(StoreError::RuleViolation(
                "Only Human (approval desk / CLI) can uninstall Compile-to-IDE files.".to_string(),
            ));
        }
        let project = self.get_project(project_id)?;
        let res = uninstall_ide_sync(&project).map_err(StoreError::RuleViolation)?;
        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, &project.id)?;
        let target_id = p.id.clone();
        p.ide_sync.enabled = false;
        p.ide_sync.last_synced_at = None;
        p.ide_sync.last_fingerprint = None;
        p.updated_at = Utc::now().to_rfc3339();
        self.persist_for_project(&mut guard, &target_id)?;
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
                let _ = self.persist_for_project(&mut guard, &target_id);
            }
        }
    }
}

fn clean_guardrail_symbols(raw: Vec<String>) -> Vec<String> {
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
    if let Some(prop) = &g.retire_proposal {
        GuardrailChangeEntry {
            id: g.id.clone(),
            title: g.title.clone(),
            old_path: g.path.clone(),
            action: prop.kind,
            target_path: prop.target_path.clone(),
            replaced_by: prop.replaced_by.clone(),
            reason: prop.reason.clone(),
            archived_at: archived_at.to_string(),
        }
    } else {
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
    fn human_locked_guardrail_blocks_agent_mutations_unlock_dismiss_and_delete_but_allows_retire() {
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

        // Agent CAN propose semantic retirement on a human_locked guardrail, with strict input validation
        assert!(store
            .propose_guardrail_retire(
                &pid,
                &locked.id,
                ProposeGuardrailRetireInput {
                    kind: GuardrailRetireKind::Removed,
                    target_path: None,
                    replaced_by: None,
                    reason: "   ".to_string(),
                },
                ChangeActor::Agent,
            )
            .is_err());
        assert!(store
            .propose_guardrail_retire(
                &pid,
                &locked.id,
                ProposeGuardrailRetireInput {
                    kind: GuardrailRetireKind::Migrated,
                    target_path: None,
                    replaced_by: None,
                    reason: "Missing destination".to_string(),
                },
                ChangeActor::Agent,
            )
            .is_err());
        assert!(store
            .propose_guardrail_retire(
                &pid,
                &locked.id,
                ProposeGuardrailRetireInput {
                    kind: GuardrailRetireKind::Migrated,
                    target_path: Some("../escape.rs".to_string()),
                    replaced_by: None,
                    reason: "Bad target".to_string(),
                },
                ChangeActor::Agent,
            )
            .is_err());

        let proposed = store
            .propose_guardrail_retire(
                &pid,
                &locked.id,
                ProposeGuardrailRetireInput {
                    kind: GuardrailRetireKind::Migrated,
                    target_path: Some("src/v2.rs".to_string()),
                    replaced_by: Some(unlocked.id.clone()),
                    reason: "Replaced by v2".to_string(),
                },
                ChangeActor::Agent,
            )
            .unwrap();
        assert_eq!(proposed.origin, GuardrailOrigin::HumanLocked);
        assert!(proposed.retire_proposal.is_some());

        // Agent CANNOT dismiss retire proposal on human_locked guardrail; Human CAN
        assert!(store
            .dismiss_guardrail_retire(&pid, &locked.id, ChangeActor::Agent)
            .is_err());
        let dismissed = store
            .dismiss_guardrail_retire(&pid, &locked.id, ChangeActor::Human)
            .unwrap();
        assert!(dismissed.retire_proposal.is_none());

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

        // Agent CAN update, propose+dismiss retire, and delete an ai_discovered guardrail
        store
            .propose_guardrail_retire(
                &pid,
                &unlocked.id,
                ProposeGuardrailRetireInput {
                    kind: GuardrailRetireKind::Removed,
                    target_path: None,
                    replaced_by: None,
                    reason: "No longer needed".to_string(),
                },
                ChangeActor::Agent,
            )
            .unwrap();
        let dismissed_ai = store
            .dismiss_guardrail_retire(&pid, &unlocked.id, ChangeActor::Agent)
            .unwrap();
        assert!(dismissed_ai.retire_proposal.is_none());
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

        // 1 fresh locked, 1 stale locked (missing symbol), 1 fresh locked with retire_proposal
        let (fresh, _) = store
            .add_guardrail(&pid, sample_add_input("src/core.rs", vec!["core_run"]), ChangeActor::Human)
            .unwrap();
        let (stale, _) = store
            .add_guardrail(&pid, sample_add_input("src/core.rs", vec!["deleted_sym"]), ChangeActor::Human)
            .unwrap();
        let (retiring, _) = store
            .add_guardrail(&pid, sample_add_input("src/v2.rs", vec!["v2_run"]), ChangeActor::Human)
            .unwrap();
        store
            .propose_guardrail_retire(
                &pid,
                &retiring.id,
                ProposeGuardrailRetireInput {
                    kind: GuardrailRetireKind::Removed,
                    target_path: None,
                    replaced_by: None,
                    reason: "Retire me".to_string(),
                },
                ChangeActor::Agent,
            )
            .unwrap();

        // Agent cannot batch-purge
        assert!(store.purge_stale_guardrails(&pid, ChangeActor::Agent).is_err());

        // Human batch-purge removes both stale & retiring (even when human_locked) while preserving fresh
        let purged = store.purge_stale_guardrails(&pid, ChangeActor::Human).unwrap();
        assert_eq!(purged.purged_count, 2);
        assert!(purged.purged_ids.contains(&stale.id));
        assert!(purged.purged_ids.contains(&retiring.id));
        let proj = store.get_project(&pid).unwrap();
        assert_eq!(proj.arch_guardrails.len(), 1);
        assert_eq!(proj.arch_guardrails[0].id, fresh.id);
        assert_eq!(proj.guardrail_changelog.len(), 2);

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
}
