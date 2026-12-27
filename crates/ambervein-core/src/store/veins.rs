use super::{find_mut, ProjectStore, StoreError};
use crate::models::{
    AddCausalVeinInput, CausalVein, CausalVeinMatchResult, CausalVeinStatusView,
    CausalVeinsEvaluation, ChangeActor, ImpactRadiusReport, UpdateCausalVeinInput,
};
use crate::veins::{
    compute_impact_radius, evaluate_causal_vein, evaluate_project_causal_veins,
    match_veins_for_path, validate_and_normalize_vein_structure,
};
use chrono::Utc;
use uuid::Uuid;

impl ProjectStore {
    /// Evaluate all `CausalVein`s for a project with zero-token Rust path freshness checks.
    pub fn list_causal_veins(&self, project_id: &str) -> Result<CausalVeinsEvaluation, StoreError> {
        let project = self.get_project(project_id)?;
        Ok(evaluate_project_causal_veins(&project))
    }

    /// Evaluate and return a single `CausalVein` by ID (including its L1 line and `[STALE]` paths).
    pub fn get_causal_vein(
        &self,
        project_id: &str,
        vein_id: &str,
    ) -> Result<CausalVeinStatusView, StoreError> {
        let project = self.get_project(project_id)?;
        let vein = project
            .causal_veins
            .iter()
            .find(|v| v.id == vein_id)
            .ok_or_else(|| StoreError::ItemNotFound(vein_id.to_string()))?;
        Ok(evaluate_causal_vein(&project, vein))
    }

    /// Pure-in-memory fast lookup of `CausalVein`s matching a relative or project-rooted absolute path.
    /// Zero `scan_project_tree` and zero `git` subprocess calls.
    pub fn match_causal_veins(
        &self,
        project_id: &str,
        rel_path: &str,
    ) -> Result<CausalVeinMatchResult, StoreError> {
        let project = self.get_project(project_id)?;
        Ok(match_veins_for_path(&project, rel_path))
    }

    /// Pure-in-memory deterministic 1-2 hop downstream impact radius computation over
    /// `causal_veins` and non-converge `node_links`. Zero `git`, zero disk scan.
    pub fn compute_impact_radius(
        &self,
        project_id: &str,
        seed_paths: &[String],
        max_hops: u8,
    ) -> Result<ImpactRadiusReport, StoreError> {
        let project = self.get_project(project_id)?;
        let seed_refs: Vec<&str> = seed_paths.iter().map(String::as_str).collect();
        Ok(compute_impact_radius(&project, &seed_refs, max_hops))
    }

    pub fn add_causal_vein(
        &self,
        project_id: &str,
        input: AddCausalVeinInput,
        actor: ChangeActor,
    ) -> Result<CausalVein, StoreError> {
        let title = input.title.trim().to_string();
        if title.is_empty() {
            return Err(StoreError::RuleViolation(
                "CausalVein `title` cannot be empty".to_string(),
            ));
        }
        let title_alias = input
            .title_alias
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let rationale = input.rationale.trim().to_string();
        let rationale_alias = input
            .rationale_alias
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let (spine, cross_links) =
            validate_and_normalize_vein_structure(&input.spine, &input.cross_links)
                .map_err(StoreError::RuleViolation)?;
        let color = input
            .color
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let target_id = p.id.clone();

        let now = Utc::now().to_rfc3339();
        let vein = CausalVein {
            id: format!("vein-{}", &Uuid::new_v4().to_string()[..8]),
            title,
            title_alias,
            rationale,
            rationale_alias,
            layout: input.layout,
            perspective: input.perspective,
            spine,
            cross_links,
            color,
            pin_to_ide_rules: input.pin_to_ide_rules,
            human_locked: actor == ChangeActor::Human,
            created_at: now.clone(),
            updated_at: now.clone(),
        };
        p.causal_veins.push(vein.clone());
        p.updated_at = now;
        let should_auto_sync = p.ide_sync.enabled && !p.ide_sync.targets.is_empty();
        self.persist_for_project(&mut guard, &target_id)?;
        drop(guard);
        if should_auto_sync {
            self.try_auto_resync_ide(&target_id);
        }
        Ok(vein)
    }

    pub fn update_causal_vein(
        &self,
        project_id: &str,
        vein_id: &str,
        patch: UpdateCausalVeinInput,
        actor: ChangeActor,
    ) -> Result<CausalVein, StoreError> {
        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let target_id = p.id.clone();

        let vein = p
            .causal_veins
            .iter_mut()
            .find(|v| v.id == vein_id)
            .ok_or_else(|| StoreError::ItemNotFound(vein_id.to_string()))?;

        if vein.human_locked && actor == ChangeActor::Agent {
            return Err(StoreError::RuleViolation(format!(
                "CausalVein '{}' is human_locked and cannot be modified by AI",
                vein_id
            )));
        }

        if let Some(title) = patch.title {
            let trimmed = title.trim().to_string();
            if trimmed.is_empty() {
                return Err(StoreError::RuleViolation(
                    "CausalVein `title` cannot be empty".to_string(),
                ));
            }
            vein.title = trimmed;
        }
        if let Some(title_alias_opt) = patch.title_alias {
            vein.title_alias = title_alias_opt
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
        }
        if let Some(rationale) = patch.rationale {
            vein.rationale = rationale.trim().to_string();
        }
        if let Some(rationale_alias_opt) = patch.rationale_alias {
            vein.rationale_alias = rationale_alias_opt
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
        }
        if let Some(layout) = patch.layout {
            vein.layout = layout;
        }
        if let Some(perspective_opt) = patch.perspective {
            vein.perspective = perspective_opt;
        }
        if patch.spine.is_some() || patch.cross_links.is_some() {
            let next_spine = patch.spine.as_deref().unwrap_or(&vein.spine);
            let next_links = patch.cross_links.as_deref().unwrap_or(&vein.cross_links);
            let (clean_spine, clean_links) =
                validate_and_normalize_vein_structure(next_spine, next_links)
                    .map_err(StoreError::RuleViolation)?;
            vein.spine = clean_spine;
            vein.cross_links = clean_links;
        }
        if let Some(color_opt) = patch.color {
            vein.color = color_opt
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
        }
        if let Some(pin) = patch.pin_to_ide_rules {
            vein.pin_to_ide_rules = pin;
        }

        let now = Utc::now().to_rfc3339();
        vein.updated_at = now.clone();
        let updated = vein.clone();
        p.updated_at = now;
        let should_auto_sync = p.ide_sync.enabled && !p.ide_sync.targets.is_empty();
        self.persist_for_project(&mut guard, &target_id)?;
        drop(guard);
        if should_auto_sync {
            self.try_auto_resync_ide(&target_id);
        }
        Ok(updated)
    }

    pub fn set_causal_vein_lock(
        &self,
        project_id: &str,
        vein_id: &str,
        locked: bool,
        actor: ChangeActor,
    ) -> Result<CausalVein, StoreError> {
        if actor == ChangeActor::Agent {
            return Err(StoreError::RuleViolation(format!(
                "CausalVein '{}' lock state can only be changed by Human (via Desktop UI or CLI); AI agents cannot lock or unlock veins",
                vein_id
            )));
        }

        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let target_id = p.id.clone();

        let vein = p
            .causal_veins
            .iter_mut()
            .find(|v| v.id == vein_id)
            .ok_or_else(|| StoreError::ItemNotFound(vein_id.to_string()))?;

        vein.human_locked = locked;
        let now = Utc::now().to_rfc3339();
        vein.updated_at = now.clone();
        let updated = vein.clone();
        p.updated_at = now;
        self.persist_for_project(&mut guard, &target_id)?;
        Ok(updated)
    }

    pub fn delete_causal_vein(
        &self,
        project_id: &str,
        vein_id: &str,
        actor: ChangeActor,
    ) -> Result<(), StoreError> {
        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let target_id = p.id.clone();

        let pos = p
            .causal_veins
            .iter()
            .position(|v| v.id == vein_id)
            .ok_or_else(|| StoreError::ItemNotFound(vein_id.to_string()))?;

        if p.causal_veins[pos].human_locked && actor == ChangeActor::Agent {
            return Err(StoreError::RuleViolation(format!(
                "CausalVein '{}' is human_locked and cannot be deleted by AI",
                vein_id
            )));
        }

        p.causal_veins.remove(pos);
        p.updated_at = Utc::now().to_rfc3339();
        let should_auto_sync = p.ide_sync.enabled && !p.ide_sync.targets.is_empty();
        self.persist_for_project(&mut guard, &target_id)?;
        drop(guard);
        if should_auto_sync {
            self.try_auto_resync_ide(&target_id);
        }
        Ok(())
    }
}
