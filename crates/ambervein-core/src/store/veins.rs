use super::{find_mut, ProjectStore, StoreError};
use crate::bace::{prune_vein_anchors, refresh_vein_anchors};
use crate::models::{
    AddCausalVeinInput, BatchVeinMatchResponse, CausalVein, CausalVeinMatchResult,
    CausalVeinStatusView, CausalVeinsEvaluation, ChangeActor, ImpactRadiusReport,
    NeuralSliceResponse, UpdateCausalVeinInput,
};
use crate::neural::{
    neural_cache_needs_rebuild, neural_path_key, project_neural_slice,
    read_hist_cache_with_swr_for_root, read_wt_cache_for_root,
    spawn_debounced_neural_rebuild_thread, NeuralSliceOptions, NeuralTruthView, SliceLens,
    SliceToolMode, NEURAL_REBUILD_COOLDOWN_SECS,
};
use crate::scanner::normalize_rel;
use crate::veins::{
    compute_impact_radius, evaluate_causal_vein, evaluate_project_causal_veins,
    match_veins_for_path, match_veins_for_paths, normalize_query_path_for_project,
    path_overlaps_vein_node, validate_and_normalize_vein_structure,
};
use chrono::Utc;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use uuid::Uuid;

const HUB_FOLD_DEGREE_THRESHOLD: usize = 12;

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

    /// Read-only AI X-Ray slice endpoint reusing `project_neural_slice` + SWR `wt`/`hist` caches.
    /// Guarantees byte-identical `slice_hash` with CLI/MCP while never blocking the UI on rebuilds.
    pub fn get_neural_slice(
        &self,
        project_id: &str,
        seed_path: &str,
        tool_mode: SliceToolMode,
        lens: SliceLens,
    ) -> Result<NeuralSliceResponse, StoreError> {
        let project = self.get_project(project_id)?;
        let root = Path::new(&project.root_path);
        let wt = read_wt_cache_for_root(root);
        let hist_read = read_hist_cache_with_swr_for_root(root);
        if neural_cache_needs_rebuild(root, wt.is_some(), hist_read.as_ref()) {
            let ignore = project.ignore_patterns.clone();
            let _ = spawn_debounced_neural_rebuild_thread(
                root.to_path_buf(),
                ignore,
                NEURAL_REBUILD_COOLDOWN_SECS,
            );
        }

        let has_wt_cache = wt.is_some();
        let has_hist_cache = hist_read.is_some();
        let hist_is_stale = hist_read.as_ref().is_some_and(|h| h.stale_head);
        let hist_ref = hist_read.as_ref().map(|h| &h.cache);

        let normalized_seed = normalize_query_path_for_project(&project, seed_path);
        let mut opts = NeuralSliceOptions::new(normalized_seed, tool_mode);
        opts.active_lens = lens;
        opts.apply_silence_gate = false;
        opts.hist_stale_head = hist_is_stale;

        let truth = NeuralTruthView::from_project(&project);
        let slice = project_neural_slice(&truth, wt.as_ref(), hist_ref, &opts);

        let mut degree_lookup: HashMap<String, usize> = HashMap::new();
        if let Some(ref w) = wt {
            for n in &w.nodes {
                degree_lookup.insert(n.path_key.clone(), n.degree as usize);
            }
        }
        if let Some(h) = hist_ref {
            for n in &h.nodes {
                degree_lookup
                    .entry(n.path_key.clone())
                    .and_modify(|d| *d = (*d).max(n.degree as usize))
                    .or_insert(n.degree as usize);
            }
        }

        let mut node_degrees: HashMap<String, usize> = HashMap::new();
        let mut collect_deg = |raw: &str| {
            let norm = normalize_rel(raw);
            if norm.is_empty() || node_degrees.contains_key(&norm) || node_degrees.len() >= 64 {
                return;
            }
            if let Some(&deg) = degree_lookup.get(&neural_path_key(&norm)) {
                node_degrees.insert(norm, deg);
            }
        };
        collect_deg(&slice.seed_path);
        for s in &slice.synapses {
            collect_deg(&s.path);
            if let Some(ref b) = s.bridge_path {
                collect_deg(b);
            }
        }
        for l in &slice.laws {
            collect_deg(&l.path);
        }
        for p in &slice.pains {
            collect_deg(&p.path);
        }

        Ok(NeuralSliceResponse {
            slice,
            has_wt_cache,
            has_hist_cache,
            hist_is_stale,
            node_degrees,
        })
    }

    /// Batch CausalVein story matching for workspace dirty paths + hub degrees from `wt` cache.
    pub fn match_causal_veins_batch(
        &self,
        project_id: &str,
        paths: &[String],
    ) -> Result<BatchVeinMatchResponse, StoreError> {
        let project = self.get_project(project_id)?;
        let clean_paths: Vec<String> = {
            let mut seen = HashSet::new();
            let mut out = Vec::new();
            for raw in paths {
                let norm = normalize_rel(raw);
                if !norm.is_empty() && seen.insert(norm.clone()) {
                    out.push(norm);
                }
            }
            out
        };

        let clean_refs: Vec<&str> = clean_paths.iter().map(String::as_str).collect();
        let matched = match_veins_for_paths(&project, &clean_refs);
        let mut matched_paths_by_vein: HashMap<String, Vec<String>> = HashMap::new();
        let mut mapped_path_set: HashSet<String> = HashSet::new();

        // Pure in-memory grouping against the exact returned `matched.matches` (zero repeated
        // disk I/O and strictly consistent with `matched_veins` even when >6 veins exist).
        for mv in &matched.matches {
            let mut hit_dirty: Vec<String> = Vec::new();
            for dirty in &clean_paths {
                let overlapped = mv
                    .matched_paths
                    .iter()
                    .any(|vp| path_overlaps_vein_node(dirty, vp).0);
                if overlapped {
                    mapped_path_set.insert(dirty.clone());
                    hit_dirty.push(dirty.clone());
                }
            }
            if !hit_dirty.is_empty() {
                matched_paths_by_vein.insert(mv.vein_id.clone(), hit_dirty);
            }
        }

        let unmapped_paths: Vec<String> = clean_paths
            .iter()
            .filter(|p| !mapped_path_set.contains(*p))
            .cloned()
            .collect();

        let mut node_degrees: HashMap<String, usize> = HashMap::new();
        let root = Path::new(&project.root_path);
        if let Some(wt) = read_wt_cache_for_root(root) {
            let wt_deg: HashMap<&str, usize> = wt
                .nodes
                .iter()
                .map(|n| (n.path_key.as_str(), n.degree as usize))
                .collect();
            for p in &clean_paths {
                if let Some(&deg) = wt_deg.get(neural_path_key(p).as_str()) {
                    node_degrees.insert(p.clone(), deg);
                }
            }
        }

        Ok(BatchVeinMatchResponse {
            matched_veins: matched.matches,
            matched_paths_by_vein,
            unmapped_paths,
            node_degrees,
            hub_threshold: HUB_FOLD_DEGREE_THRESHOLD,
        })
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
            created_at: now.clone(),
            updated_at: now.clone(),
        };
        p.causal_veins.push(vein.clone());
        p.updated_at = now;
        let project_snapshot = p.clone();
        let should_auto_sync =
            actor != ChangeActor::Agent && p.ide_sync.enabled && !p.ide_sync.targets.is_empty();
        self.persist_for_project_by_id(&mut guard, &target_id)?;
        drop(guard);
        let _ = refresh_vein_anchors(&project_snapshot, &vein);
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
        let project_snapshot = p.clone();
        let should_auto_sync =
            actor != ChangeActor::Agent && p.ide_sync.enabled && !p.ide_sync.targets.is_empty();
        self.persist_for_project_by_id(&mut guard, &target_id)?;
        drop(guard);
        let _ = refresh_vein_anchors(&project_snapshot, &updated);
        if should_auto_sync {
            self.try_auto_resync_ide(&target_id);
        }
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

        p.causal_veins.remove(pos);
        p.updated_at = Utc::now().to_rfc3339();
        let project_snapshot = p.clone();
        let should_auto_sync =
            actor != ChangeActor::Agent && p.ide_sync.enabled && !p.ide_sync.targets.is_empty();
        self.persist_for_project_by_id(&mut guard, &target_id)?;
        drop(guard);
        let _ = prune_vein_anchors(&project_snapshot, vein_id);
        if should_auto_sync {
            self.try_auto_resync_ide(&target_id);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{CausalVeinNode, VeinLayout};
    use std::fs;

    #[test]
    fn get_neural_slice_batch_match_and_path_only_vein_metrics_work() {
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp = std::env::temp_dir().join(format!("ambervein_step4b_vein_{}", ts));
        let repo = tmp.join("repo");
        fs::create_dir_all(repo.join("src")).unwrap();
        fs::create_dir_all(repo.join("docs")).unwrap();
        fs::write(repo.join("docs/spec.md"), "# Spec\n").unwrap();
        fs::write(repo.join("src/verified.rs"), "pub fn core_flow() {}\n").unwrap();
        fs::write(repo.join("src/path_only.rs"), "pub fn helper_only() {}\n").unwrap();
        fs::write(repo.join("src/explore.rs"), "pub fn free_work() {}\n").unwrap();

        let store = ProjectStore::open(tmp.join("store.json")).unwrap();
        let proj = store
            .create_project(
                "Step4B".to_string(),
                repo.to_string_lossy().to_string(),
                "software_dev".to_string(),
                String::new(),
            )
            .unwrap();
        let pid = proj.id.clone();

        let vein = store
            .add_causal_vein(
                &pid,
                AddCausalVeinInput {
                    title: "Core Flow".to_string(),
                    title_alias: Some("核心链路".to_string()),
                    rationale: "Spec drives verified and path_only".to_string(),
                    rationale_alias: None,
                    layout: VeinLayout::Logic,
                    perspective: None,
                    spine: vec![
                        CausalVeinNode {
                            id: None,
                            path: "docs/spec.md".to_string(),
                            symbol: None,
                            label: Some("Spec".to_string()),
                            relation: None,
                            relation_alias: None,
                            note: None,
                            note_alias: None,
                            side: None,
                            branches: vec![],
                        },
                        CausalVeinNode {
                            id: None,
                            path: "src/verified.rs".to_string(),
                            symbol: Some("core_flow".to_string()),
                            label: Some("Verified Step".to_string()),
                            relation: Some("implements".to_string()),
                            relation_alias: None,
                            note: None,
                            note_alias: None,
                            side: None,
                            branches: vec![],
                        },
                        CausalVeinNode {
                            id: None,
                            path: "src/path_only.rs".to_string(),
                            symbol: None,
                            label: Some("PathOnly Step".to_string()),
                            relation: Some("calls".to_string()),
                            relation_alias: None,
                            note: None,
                            note_alias: None,
                            side: None,
                            branches: vec![],
                        },
                    ],
                    cross_links: vec![],
                    color: None,
                    pin_to_ide_rules: true,
                },
                ChangeActor::Human,
            )
            .unwrap();

        // 1. Anti-fake-green vein metadata: doc is ignored, verified.rs counts as verified_symbol, path_only.rs counts as path_only
        let status = store.get_causal_vein(&pid, &vein.id).unwrap();
        assert_eq!(status.verified_symbol_count, 1);
        assert_eq!(status.path_only_node_count, 1);
        assert_eq!(status.path_only_paths, vec!["src/path_only.rs".to_string()]);
        let status_json = serde_json::to_value(&status).unwrap();
        assert!(status_json["path_only_paths"].is_array());

        // 2. match_causal_veins_batch separates matched veins from unmapped exploration paths
        let batch = store
            .match_causal_veins_batch(
                &pid,
                &[
                    "src/verified.rs".to_string(),
                    "src/explore.rs".to_string(),
                ],
            )
            .unwrap();
        assert_eq!(batch.matched_veins.len(), 1);
        assert_eq!(batch.matched_veins[0].vein_id, vein.id);
        assert_eq!(
            batch.matched_paths_by_vein.get(&vein.id).cloned().unwrap_or_default(),
            vec!["src/verified.rs".to_string()]
        );
        assert_eq!(batch.unmapped_paths, vec!["src/explore.rs".to_string()]);
        assert_eq!(batch.hub_threshold, HUB_FOLD_DEGREE_THRESHOLD);

        // 3. get_neural_slice yields byte-identical `slice_hash` to direct `project_neural_slice`
        let resp = store
            .get_neural_slice(&pid, "src/verified.rs", SliceToolMode::Auto, SliceLens::Auto)
            .unwrap();
        let proj_live = store.get_project(&pid).unwrap();
        let mut direct_opts = NeuralSliceOptions::new("src/verified.rs", SliceToolMode::Auto);
        direct_opts.apply_silence_gate = false;
        let direct = project_neural_slice(
            &NeuralTruthView::from_project(&proj_live),
            None,
            None,
            &direct_opts,
        );
        assert_eq!(resp.slice.slice_hash, direct.slice_hash);

        // 4. Explicit lens selection propagates cleanly and preserves byte-identical `slice_hash`
        let risk_resp = store
            .get_neural_slice(&pid, "src/verified.rs", SliceToolMode::Auto, SliceLens::Risk)
            .unwrap();
        assert_eq!(risk_resp.slice.active_lens, SliceLens::Risk);
        assert_eq!(risk_resp.slice.coverage, crate::neural::SliceCoverage::InVein);
        let mut direct_risk_opts = NeuralSliceOptions::new("src/verified.rs", SliceToolMode::Auto);
        direct_risk_opts.active_lens = SliceLens::Risk;
        direct_risk_opts.apply_silence_gate = false;
        let direct_risk = project_neural_slice(
            &NeuralTruthView::from_project(&proj_live),
            None,
            None,
            &direct_risk_opts,
        );
        assert_eq!(risk_resp.slice.slice_hash, direct_risk.slice_hash);
        assert!(!risk_resp.slice.slice_hash.is_empty());

        let _ = fs::remove_dir_all(&tmp);
    }
}
