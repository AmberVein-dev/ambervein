//! Sidecar guardrail proposal inbox (`guardrail_inbox.json`, immutable `grp-*` IDs).
//!
//! Storage isolation invariant:
//! - When `project.git_sync_enabled` is true: `<project.root_path>/.ambervein/guardrail_inbox.json`
//! - Otherwise: `<runtime_state_dir()>/sidecars/<project.id>/guardrail_inbox.json`
//!
//! Privilege boundary:
//! - Agents may ONLY call `propose_guardrail` and `list_guardrail_proposals`.
//! - `approve_guardrail_proposal` and `reject_guardrail_proposal` are strictly gated by
//!   `HumanApprovalSeal` and never exposed to MCP.

use super::guardrails::clean_guardrail_symbols;
use super::{find_mut, HumanApprovalSeal, ProjectStore, StoreError};
use crate::guardrails_audit::validate_forbidden_patterns;
use crate::models::{
    AddGuardrailInput, ArchGuardrail, ChangeActor, GuardrailOrigin, GuardrailProposal,
    GuardrailProposalStatus, GuardrailProposalsFile, Project, UpdateGuardrailInput,
};
use crate::runtime_paths::runtime_state_dir;
use crate::scanner::validate_rel_path;
use crate::storage_lock::{companion_lock_path, FileLockGuard};
use chrono::Utc;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
use uuid::Uuid;

const INBOX_LOCK_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_PROPOSALS_HISTORY: usize = 100;

/// Resolve the sidecar `guardrail_inbox.json` path for a project.
pub fn guardrail_inbox_path(project: &Project) -> PathBuf {
    if project.git_sync_enabled {
        PathBuf::from(&project.root_path)
            .join(".ambervein")
            .join("guardrail_inbox.json")
    } else {
        let safe_id: String = project
            .id
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        runtime_state_dir()
            .join("sidecars")
            .join(safe_id)
            .join("guardrail_inbox.json")
    }
}

fn read_inbox_file_unlocked(path: &Path) -> Result<GuardrailProposalsFile, StoreError> {
    if !path.exists() {
        return Ok(GuardrailProposalsFile::default());
    }
    let raw = fs::read_to_string(path)?;
    if raw.trim().is_empty() {
        return Ok(GuardrailProposalsFile::default());
    }
    let parsed: GuardrailProposalsFile = serde_json::from_str(&raw)?;
    Ok(parsed)
}

fn write_inbox_file_atomic(path: &Path, data: &GuardrailProposalsFile) -> Result<(), StoreError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(data)?;
    let tmp_name = format!(
        ".guardrail_inbox.{}.tmp",
        &Uuid::new_v4().to_string()[..8]
    );
    let tmp_path = path.with_file_name(tmp_name);
    fs::write(&tmp_path, json)?;
    if let Err(err) = fs::rename(&tmp_path, path) {
        // Windows fallback when destination already exists
        if path.exists() {
            let _ = fs::remove_file(path);
            fs::rename(&tmp_path, path)?;
        } else {
            let _ = fs::remove_file(&tmp_path);
            return Err(StoreError::Io(err));
        }
    }
    Ok(())
}

impl ProjectStore {
    /// Count currently pending proposals in the sidecar without creating any file on disk.
    pub(crate) fn count_pending_guardrail_proposals(&self, project: &Project) -> usize {
        let path = guardrail_inbox_path(project);
        let Ok(file) = read_inbox_file_unlocked(&path) else {
            return 0;
        };
        file.proposals
            .iter()
            .filter(|p| p.status == GuardrailProposalStatus::Pending)
            .count()
    }

    /// List guardrail proposals from the project's sidecar inbox. Pure read-only.
    pub fn list_guardrail_proposals(
        &self,
        project_id: &str,
        include_decided: bool,
    ) -> Result<Vec<GuardrailProposal>, StoreError> {
        let project = self.get_project(project_id)?;
        let path = guardrail_inbox_path(&project);
        let file = read_inbox_file_unlocked(&path)?;
        let mut items: Vec<GuardrailProposal> = file
            .proposals
            .into_iter()
            .filter(|p| include_decided || p.status == GuardrailProposalStatus::Pending)
            .collect();
        // Pending first, newest first within each group
        items.sort_by(|a, b| {
            let a_pending = a.status == GuardrailProposalStatus::Pending;
            let b_pending = b.status == GuardrailProposalStatus::Pending;
            b_pending
                .cmp(&a_pending)
                .then_with(|| b.created_at.cmp(&a.created_at))
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(items)
    }

    /// Queue a candidate architectural guardrail proposal in the sidecar inbox (`grp-*`).
    /// Never mutates `arch_guardrails` and never triggers IDE rule writes.
    pub fn propose_guardrail(
        &self,
        project_id: &str,
        input: AddGuardrailInput,
        actor: ChangeActor,
        proposed_by: Option<String>,
    ) -> Result<GuardrailProposal, StoreError> {
        let title = input.title.trim().to_string();
        let why_it_matters = input.why_it_matters.trim().to_string();
        let when_to_use = input.when_to_use.trim().to_string();
        let anti_pattern = input.anti_pattern.trim().to_string();
        if title.is_empty() {
            return Err(StoreError::RuleViolation("提案标题（title）不能为空".to_string()));
        }
        if why_it_matters.is_empty() {
            return Err(StoreError::RuleViolation(
                "提案事故说明（why_it_matters）不能为空".to_string(),
            ));
        }
        if when_to_use.is_empty() {
            return Err(StoreError::RuleViolation(
                "提案触发场景（when_to_use）不能为空".to_string(),
            ));
        }
        if anti_pattern.is_empty() {
            return Err(StoreError::RuleViolation(
                "提案禁区说明（anti_pattern）不能为空".to_string(),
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

        let project = self.get_project(project_id)?;
        let inbox_path = guardrail_inbox_path(&project);
        if let Some(parent) = inbox_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let _lock = FileLockGuard::lock_exclusive_with_timeout(
            &companion_lock_path(&inbox_path),
            INBOX_LOCK_TIMEOUT,
        )
        .map_err(|e| StoreError::RuleViolation(format!("无法获取提案池锁: {}", e)))?;

        let mut file = read_inbox_file_unlocked(&inbox_path)?;
        let now = Utc::now().to_rfc3339();
        let proposer = proposed_by
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                Some(match actor {
                    ChangeActor::Human => "human".to_string(),
                    ChangeActor::Agent => "ai-agent".to_string(),
                })
            });

        let proposal = GuardrailProposal {
            id: format!("grp-{}", &Uuid::new_v4().to_string()[..8]),
            status: GuardrailProposalStatus::Pending,
            title,
            why_it_matters,
            path: norm_path,
            symbols,
            scope: norm_scope,
            when_to_use,
            anti_pattern,
            forbidden_patterns,
            supersedes,
            proposed_by: proposer,
            created_at: now,
            decided_at: None,
            approved_guardrail_id: None,
            decision_note: None,
        };

        file.proposals.push(proposal.clone());
        prune_decided_proposals(&mut file.proposals);
        write_inbox_file_atomic(&inbox_path, &file)?;
        Ok(proposal)
    }

    /// Approve a pending guardrail proposal and promote it directly into `human_locked`.
    /// Strictly restricted to `ChangeActor::Human` (`HumanApprovalSeal`).
    pub fn approve_guardrail_proposal(
        &self,
        project_id: &str,
        proposal_id: &str,
        overrides: Option<UpdateGuardrailInput>,
        actor: ChangeActor,
    ) -> Result<(GuardrailProposal, ArchGuardrail), StoreError> {
        let _seal = HumanApprovalSeal::from_actor(
            actor,
            &format!("Approving guardrail proposal [{}]", proposal_id),
        )?;

        let project_snapshot = self.get_project(project_id)?;
        let inbox_path = guardrail_inbox_path(&project_snapshot);
        if let Some(parent) = inbox_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let _inbox_lock = FileLockGuard::lock_exclusive_with_timeout(
            &companion_lock_path(&inbox_path),
            INBOX_LOCK_TIMEOUT,
        )
        .map_err(|e| StoreError::RuleViolation(format!("无法获取提案池锁: {}", e)))?;

        let mut file = read_inbox_file_unlocked(&inbox_path)?;
        let idx = file
            .proposals
            .iter()
            .position(|p| p.id == proposal_id)
            .ok_or_else(|| StoreError::ItemNotFound(proposal_id.to_string()))?;

        if file.proposals[idx].status != GuardrailProposalStatus::Pending {
            return Err(StoreError::RuleViolation(format!(
                "提案 [{}] 已处理（当前状态 {:?}），无法重复审批",
                proposal_id, file.proposals[idx].status
            )));
        }

        let base = file.proposals[idx].clone();
        let ov = overrides.unwrap_or_default();

        let title = ov.title.unwrap_or(base.title).trim().to_string();
        let why_it_matters = ov
            .why_it_matters
            .unwrap_or(base.why_it_matters)
            .trim()
            .to_string();
        let when_to_use = ov
            .when_to_use
            .unwrap_or(base.when_to_use)
            .trim()
            .to_string();
        let anti_pattern = ov
            .anti_pattern
            .unwrap_or(base.anti_pattern)
            .trim()
            .to_string();
        if title.is_empty()
            || why_it_matters.is_empty()
            || when_to_use.is_empty()
            || anti_pattern.is_empty()
        {
            return Err(StoreError::RuleViolation(
                "审批后的护栏标题、事故说明、触发场景与禁区说明均不能为空".to_string(),
            ));
        }

        let raw_path = ov.path.unwrap_or(base.path);
        let norm_path = validate_rel_path(&raw_path).map_err(|e| {
            StoreError::RuleViolation(format!("护栏锚点路径无效（{}）：{}", raw_path, e))
        })?;
        let raw_scope = match ov.scope {
            Some(s) => s,
            None => base.scope,
        };
        let norm_scope = match raw_scope {
            Some(ref s) if !s.trim().is_empty() => Some(validate_rel_path(s).map_err(|e| {
                StoreError::RuleViolation(format!("作用域路径无效（{}）：{}", s, e))
            })?),
            _ => None,
        };
        let symbols = clean_guardrail_symbols(ov.symbols.unwrap_or(base.symbols));
        let forbidden_patterns =
            validate_forbidden_patterns(ov.forbidden_patterns.unwrap_or(base.forbidden_patterns))?;
        let supersedes = clean_guardrail_symbols(ov.supersedes.unwrap_or(base.supersedes));

        let now = Utc::now().to_rfc3339();
        let new_guardrail = ArchGuardrail {
            id: format!("gr-{}", &Uuid::new_v4().to_string()[..8]),
            title: title.clone(),
            why_it_matters: why_it_matters.clone(),
            path: norm_path.clone(),
            symbols: symbols.clone(),
            scope: norm_scope.clone(),
            when_to_use: when_to_use.clone(),
            anti_pattern: anti_pattern.clone(),
            forbidden_patterns: forbidden_patterns.clone(),
            origin: GuardrailOrigin::HumanLocked,
            supersedes: supersedes.clone(),
            created_at: now.clone(),
            updated_at: now.clone(),
        };

        // Persist project store first so a failed store write never marks proposal approved.
        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let target_id = p.id.clone();
        p.arch_guardrails.push(new_guardrail.clone());
        p.updated_at = now.clone();
        let should_auto_sync = p.ide_sync.enabled && !p.ide_sync.targets.is_empty();
        self.persist_for_project_by_id(&mut guard, &target_id)?;
        drop(guard);

        let item = &mut file.proposals[idx];
        item.title = title;
        item.why_it_matters = why_it_matters;
        item.path = norm_path;
        item.symbols = symbols;
        item.scope = norm_scope;
        item.when_to_use = when_to_use;
        item.anti_pattern = anti_pattern;
        item.forbidden_patterns = forbidden_patterns;
        item.supersedes = supersedes;
        item.status = GuardrailProposalStatus::Approved;
        item.decided_at = Some(now);
        item.approved_guardrail_id = Some(new_guardrail.id.clone());
        let updated_proposal = item.clone();
        prune_decided_proposals(&mut file.proposals);
        write_inbox_file_atomic(&inbox_path, &file)?;

        if should_auto_sync {
            self.try_auto_resync_ide(&target_id);
        }

        Ok((updated_proposal, new_guardrail))
    }

    /// Reject a pending guardrail proposal. Strictly restricted to `ChangeActor::Human`.
    pub fn reject_guardrail_proposal(
        &self,
        project_id: &str,
        proposal_id: &str,
        note: Option<String>,
        actor: ChangeActor,
    ) -> Result<GuardrailProposal, StoreError> {
        let _seal = HumanApprovalSeal::from_actor(
            actor,
            &format!("Rejecting guardrail proposal [{}]", proposal_id),
        )?;

        let project = self.get_project(project_id)?;
        let inbox_path = guardrail_inbox_path(&project);
        if let Some(parent) = inbox_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let _lock = FileLockGuard::lock_exclusive_with_timeout(
            &companion_lock_path(&inbox_path),
            INBOX_LOCK_TIMEOUT,
        )
        .map_err(|e| StoreError::RuleViolation(format!("无法获取提案池锁: {}", e)))?;

        let mut file = read_inbox_file_unlocked(&inbox_path)?;
        let item = file
            .proposals
            .iter_mut()
            .find(|p| p.id == proposal_id)
            .ok_or_else(|| StoreError::ItemNotFound(proposal_id.to_string()))?;

        if item.status != GuardrailProposalStatus::Pending {
            return Err(StoreError::RuleViolation(format!(
                "提案 [{}] 已处理（当前状态 {:?}），无法重复拒绝",
                proposal_id, item.status
            )));
        }

        item.status = GuardrailProposalStatus::Rejected;
        item.decided_at = Some(Utc::now().to_rfc3339());
        item.decision_note = note.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        let updated = item.clone();
        prune_decided_proposals(&mut file.proposals);
        write_inbox_file_atomic(&inbox_path, &file)?;
        Ok(updated)
    }
}

fn prune_decided_proposals(proposals: &mut Vec<GuardrailProposal>) {
    if proposals.len() <= MAX_PROPOSALS_HISTORY {
        return;
    }
    let mut pending: Vec<GuardrailProposal> = Vec::new();
    let mut decided: Vec<GuardrailProposal> = Vec::new();
    for p in proposals.drain(..) {
        if p.status == GuardrailProposalStatus::Pending {
            pending.push(p);
        } else {
            decided.push(p);
        }
    }
    let keep_decided = MAX_PROPOSALS_HISTORY.saturating_sub(pending.len());
    if decided.len() > keep_decided {
        let drain_count = decided.len() - keep_decided;
        decided.drain(0..drain_count);
    }
    proposals.extend(pending);
    proposals.extend(decided);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git_ops::test_run_git_helper;
    use crate::models::{
        GuardrailCollisionAction, ResolveGuardrailCollisionInput,
    };

    fn sample_input(path: &str, symbols: Vec<&str>) -> AddGuardrailInput {
        AddGuardrailInput {
            title: "Core Engine Invariant".to_string(),
            why_it_matters: "Protects critical invariants".to_string(),
            path: path.to_string(),
            symbols: symbols.into_iter().map(String::from).collect(),
            scope: None,
            when_to_use: "Whenever touching core engine".to_string(),
            anti_pattern: "Never bypass core engine".to_string(),
            forbidden_patterns: vec!["FORBIDDEN_RAW_CALL".to_string()],
            supersedes: vec![],
        }
    }

    #[test]
    fn guardrail_proposal_inbox_sidecar_and_human_approval_lifecycle() {
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp = std::env::temp_dir().join(format!("ambervein_gr_inbox_test_{}", ts));
        let repo = tmp.join("repo");
        fs::create_dir_all(repo.join("src")).unwrap();
        fs::write(repo.join("src/core.rs"), "pub fn core_entry() {}\n").unwrap();

        let store = ProjectStore::open(tmp.join("store.json")).unwrap();
        let proj = store
            .create_project(
                "Inbox Unit".to_string(),
                repo.to_string_lossy().to_string(),
                "software_dev".to_string(),
                String::new(),
            )
            .unwrap();
        let pid = proj.id.clone();

        // Reading empty inbox never creates sidecar files
        assert!(store.list_guardrail_proposals(&pid, true).unwrap().is_empty());
        let sidecar = guardrail_inbox_path(&store.get_project(&pid).unwrap());
        assert!(!sidecar.exists());
        // Default non-git-sync project routes to OS-isolated runtime_state_dir/sidecars/<id>/guardrail_inbox.json
        assert!(
            sidecar.to_string_lossy().contains("sidecars")
                && sidecar.file_name().and_then(|s| s.to_str()) == Some("guardrail_inbox.json")
        );

        // Switching git_sync_enabled=true routes directly to <repo>/.ambervein/guardrail_inbox.json
        let mut git_synced_proj = store.get_project(&pid).unwrap();
        git_synced_proj.git_sync_enabled = true;
        let git_sidecar = guardrail_inbox_path(&git_synced_proj);
        assert!(
            git_sidecar.ends_with(".ambervein\\guardrail_inbox.json")
                || git_sidecar.ends_with(".ambervein/guardrail_inbox.json")
        );

        // Agent proposes -> stored in sidecar with version == 1, count reflected in GuardrailsEvaluation
        let p1 = store
            .propose_guardrail(&pid, sample_input("src/core.rs", vec!["core_entry"]), ChangeActor::Agent, None)
            .unwrap();
        assert!(p1.id.starts_with("grp-"));
        let raw_sidecar: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&sidecar).unwrap()).unwrap();
        assert_eq!(raw_sidecar["version"], 1);
        assert_eq!(store.list_guardrails(&pid, None, None).unwrap().pending_proposal_count, 1);

        // Agent cannot approve or reject
        assert!(store
            .approve_guardrail_proposal(&pid, &p1.id, None, ChangeActor::Agent)
            .is_err());
        assert!(store
            .reject_guardrail_proposal(&pid, &p1.id, Some("no".into()), ChangeActor::Agent)
            .is_err());

        // Human approves with title override -> promotes directly into human_locked
        let (approved, gr) = store
            .approve_guardrail_proposal(
                &pid,
                &p1.id,
                Some(UpdateGuardrailInput {
                    title: Some("Verified Engine Invariant".to_string()),
                    ..Default::default()
                }),
                ChangeActor::Human,
            )
            .unwrap();
        assert_eq!(approved.status, GuardrailProposalStatus::Approved);
        assert_eq!(gr.origin, GuardrailOrigin::HumanLocked);
        assert_eq!(gr.title, "Verified Engine Invariant");
        assert_eq!(store.list_guardrails(&pid, None, None).unwrap().pending_proposal_count, 0);

        // Double approve fails
        assert!(store
            .approve_guardrail_proposal(&pid, &p1.id, None, ChangeActor::Human)
            .is_err());

        // Propose second & reject by Human
        let p2 = store
            .propose_guardrail(&pid, sample_input("src/core.rs", vec!["core_entry"]), ChangeActor::Agent, None)
            .unwrap();
        let rejected = store
            .reject_guardrail_proposal(&pid, &p2.id, Some("Not needed".into()), ChangeActor::Human)
            .unwrap();
        assert_eq!(rejected.status, GuardrailProposalStatus::Rejected);
        assert_eq!(rejected.decision_note.as_deref(), Some("Not needed"));
        assert!(store.list_guardrail_proposals(&pid, false).unwrap().is_empty());
        assert_eq!(store.list_guardrail_proposals(&pid, true).unwrap().len(), 2);

        if let Some(parent) = sidecar.parent() {
            let _ = fs::remove_dir_all(parent);
        }
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn suggest_symbols_code_window_and_resolve_collision_enforce_anti_shell_safety() {
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp = std::env::temp_dir().join(format!("ambervein_gr_collision_test_{}", ts));
        let repo = tmp.join("repo");
        fs::create_dir_all(repo.join("src")).unwrap();
        fs::write(
            repo.join("src/engine.rs"),
            "pub use crate::sub::{ReExportedFlow};\npub fn legacy_run() {}\npub fn stable_helper() {}\n",
        )
        .unwrap();

        test_run_git_helper(&repo, &["init"]);
        test_run_git_helper(&repo, &["config", "user.email", "test@example.com"]);
        test_run_git_helper(&repo, &["config", "user.name", "Test"]);
        test_run_git_helper(&repo, &["add", "."]);
        test_run_git_helper(&repo, &["commit", "-m", "init"]);

        let store = ProjectStore::open(tmp.join("store.json")).unwrap();
        let proj = store
            .create_project(
                "Collision Unit".to_string(),
                repo.to_string_lossy().to_string(),
                "software_dev".to_string(),
                String::new(),
            )
            .unwrap();
        let pid = proj.id.clone();

        let (gr, _) = store
            .add_guardrail(
                &pid,
                sample_input("src/engine.rs", vec!["legacy_run"]),
                ChangeActor::Human,
            )
            .unwrap();

        // Simulate human-directed refactor renaming `legacy_run` -> `v2_pipeline_run`
        fs::write(
            repo.join("src/engine.rs"),
            "pub use crate::sub::{ReExportedFlow};\npub fn v2_pipeline_run() {}\npub fn stable_helper() {}\n",
        )
        .unwrap();

        // 1. suggest_guardrail_symbols ranks Diff `+` symbol first and includes `pub use`
        let sug = store.suggest_guardrail_symbols(&pid, "src/engine.rs").unwrap();
        assert!(sug.file_exists);
        assert_eq!(sug.suggestions[0].symbol, "v2_pipeline_run");
        assert!(sug.suggestions[0].from_diff);
        assert!(sug.suggestions.iter().any(|s| s.symbol == "ReExportedFlow"));

        // 2. read_guardrail_code_window highlights matching line
        let win = store
            .read_guardrail_code_window(&pid, "src/engine.rs", &["v2_pipeline_run".into()], Some(12))
            .unwrap();
        assert!(win.file_exists);
        assert!(win.lines.iter().any(|l| l.highlighted && l.text.contains("v2_pipeline_run")));

        // 3. Agent is strictly blocked from resolve_guardrail_collision
        assert!(store
            .resolve_guardrail_collision(
                &pid,
                &gr.id,
                ResolveGuardrailCollisionInput {
                    action: GuardrailCollisionAction::UpdateAnchor,
                    new_path: None,
                    new_symbols: Some(vec!["v2_pipeline_run".to_string()]),
                    new_title: None,
                    note: None,
                },
                ChangeActor::Agent,
            )
            .is_err());

        // 4. Anti-shell guard rejects empty symbols or non-existent symbols
        assert!(store
            .resolve_guardrail_collision(
                &pid,
                &gr.id,
                ResolveGuardrailCollisionInput {
                    action: GuardrailCollisionAction::UpdateAnchor,
                    new_path: None,
                    new_symbols: Some(vec![]),
                    new_title: None,
                    note: None,
                },
                ChangeActor::Human,
            )
            .is_err());
        assert!(store
            .resolve_guardrail_collision(
                &pid,
                &gr.id,
                ResolveGuardrailCollisionInput {
                    action: GuardrailCollisionAction::UpdateAnchor,
                    new_path: None,
                    new_symbols: Some(vec!["phantom_symbol".to_string()]),
                    new_title: None,
                    note: None,
                },
                ChangeActor::Human,
            )
            .is_err());

        // 5. Valid human collision resolution updates symbols while preserving L2 forbidden_patterns!
        let res = store
            .resolve_guardrail_collision(
                &pid,
                &gr.id,
                ResolveGuardrailCollisionInput {
                    action: GuardrailCollisionAction::UpdateAnchor,
                    new_path: None,
                    new_symbols: Some(vec!["v2_pipeline_run".to_string()]),
                    new_title: None,
                    note: Some("Intentional rename".to_string()),
                },
                ChangeActor::Human,
            )
            .unwrap();
        let updated = res.guardrail.unwrap();
        assert_eq!(updated.symbols, vec!["v2_pipeline_run"]);
        assert_eq!(updated.forbidden_patterns, vec!["FORBIDDEN_RAW_CALL"]);

        // 6. DeleteGuardrail resolves deleted-anchor case atomically
        let del = store
            .resolve_guardrail_collision(
                &pid,
                &gr.id,
                ResolveGuardrailCollisionInput {
                    action: GuardrailCollisionAction::DeleteGuardrail,
                    new_path: None,
                    new_symbols: None,
                    new_title: None,
                    note: None,
                },
                ChangeActor::Human,
            )
            .unwrap();
        assert_eq!(del.deleted_guardrail_id.as_deref(), Some(gr.id.as_str()));
        assert_eq!(store.get_project(&pid).unwrap().arch_guardrails.len(), 0);

        // 7. P0-1 & P0-2 regressions: UTF-8 `export type  { ... /* 中 */ }` never panics,
        //    and empty `suggestions`/`lines` serialize as explicit JSON arrays `[]`
        let cjk_ts_lines = vec![
            "export type  { AlphaExport, /* 中文注释 */ BetaExport as GammaAlias }".to_string(),
            "export { DeltaExport }".to_string(),
        ];
        let extracted = crate::neural::extract_exported_symbols_from_lines(&cjk_ts_lines, "ts");
        assert!(extracted.contains(&"AlphaExport".to_string()));
        assert!(extracted.contains(&"GammaAlias".to_string()));
        assert!(extracted.contains(&"DeltaExport".to_string()));

        let missing_sug = store.suggest_guardrail_symbols(&pid, "src/missing.rs").unwrap();
        let sug_json = serde_json::to_value(&missing_sug).unwrap();
        assert_eq!(sug_json["suggestions"], serde_json::json!([]));
        let missing_win = store
            .read_guardrail_code_window(&pid, "src/missing.rs", &[], Some(12))
            .unwrap();
        let win_json = serde_json::to_value(&missing_win).unwrap();
        assert_eq!(win_json["lines"], serde_json::json!([]));

        let _ = fs::remove_dir_all(&tmp);
    }
}
