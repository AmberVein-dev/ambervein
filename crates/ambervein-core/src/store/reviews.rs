use super::{find_mut, ProjectStore, StoreError};
use crate::models::{ReviewDecision, ReviewLifecycle, ReviewRecord};
use crate::scanner::normalize_rel;
use chrono::Utc;
use std::collections::HashSet;
use std::path::Path;
use uuid::Uuid;

impl ProjectStore {
    #[allow(clippy::too_many_arguments)]
    pub fn add_review(
        &self,
        project_id: &str,
        title: String,
        stage_id: Option<String>,
        node_path: Option<String>,
        participants: Vec<String>,
        conclusion: String,
        decision: ReviewDecision,
        lifecycle: ReviewLifecycle,
        category: Option<String>,
        tags: Vec<String>,
        commit_hash: Option<String>,
    ) -> Result<ReviewRecord, StoreError> {
        let resolved_commit = match commit_hash {
            Some(raw) => {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    Some(crate::git_ops::validate_commit_hash(trimmed)?)
                }
            }
            // Pre-implementation plans (`plan`) must not auto-attach the previous unrelated HEAD commit.
            None if lifecycle == ReviewLifecycle::Plan => None,
            // Run `git rev-parse HEAD` outside the exclusive store lock to avoid blocking other threads.
            None => {
                let root_path = self.get_project(project_id)?.root_path;
                crate::git_ops::read_head_commit_hash(Path::new(&root_path))
            }
        };

        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let clean_cat = category
            .map(|c| c.trim().to_string())
            .filter(|c| !c.is_empty());
        let mut clean_tags: Vec<String> = Vec::new();
        for t in tags {
            let trimmed = t.trim().to_string();
            if !trimmed.is_empty() && !clean_tags.contains(&trimmed) {
                clean_tags.push(trimmed);
            }
        }
        let record = ReviewRecord {
            id: format!("rev-{}", &Uuid::new_v4().to_string()[..8]),
            stage_id,
            node_path: node_path.map(|s| normalize_rel(&s)),
            title,
            category: clean_cat,
            tags: clean_tags,
            participants,
            conclusion,
            decision,
            lifecycle,
            commit_hash: resolved_commit,
            created_at: Utc::now().to_rfc3339(),
            updated_at: None,
        };
        p.reviews.insert(0, record.clone());
        p.updated_at = Utc::now().to_rfc3339();
        let persisted_project_id = p.id.clone();
        self.persist_for_project_by_id(&mut guard, &persisted_project_id)?;
        Ok(record)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_review_meta(
        &self,
        project_id: &str,
        review_id: &str,
        category: Option<Option<String>>,
        tags: Option<Vec<String>>,
        commit_hash: Option<Option<String>>,
        title: Option<String>,
        conclusion: Option<String>,
        decision: Option<ReviewDecision>,
        lifecycle: Option<ReviewLifecycle>,
    ) -> Result<ReviewRecord, StoreError> {
        // Pre-fetch HEAD commit outside the exclusive store lock when promoting a Plan without explicit hash.
        let pre_fetched_head = if commit_hash.is_none() && lifecycle == Some(ReviewLifecycle::Final) {
            let snap = self.get_project(project_id)?;
            let needs_head = snap
                .reviews
                .iter()
                .find(|r| r.id == review_id)
                .is_some_and(|r| r.lifecycle == ReviewLifecycle::Plan && r.commit_hash.is_none());
            if needs_head {
                crate::git_ops::read_head_commit_hash(Path::new(&snap.root_path))
            } else {
                None
            }
        } else {
            None
        };

        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let r = p
            .reviews
            .iter_mut()
            .find(|r| r.id == review_id)
            .ok_or_else(|| StoreError::ItemNotFound(format!("Review {}", review_id)))?;
        let mut content_revised = false;
        let mut promoted_to_final = false;
        if let Some(new_title) = title {
            let trimmed = new_title.trim().to_string();
            if trimmed.is_empty() {
                return Err(StoreError::RuleViolation("评审标题不能为空".to_string()));
            }
            if r.title != trimmed {
                r.title = trimmed;
                content_revised = true;
            }
        }
        if let Some(new_conclusion) = conclusion {
            let trimmed = new_conclusion.trim().to_string();
            if trimmed.is_empty() {
                return Err(StoreError::RuleViolation("评审结论不能为空".to_string()));
            }
            if r.conclusion != trimmed {
                r.conclusion = trimmed;
                content_revised = true;
            }
        }
        if let Some(new_decision) = decision {
            if r.decision != new_decision {
                r.decision = new_decision;
                content_revised = true;
            }
        }
        if let Some(new_lifecycle) = lifecycle {
            if r.lifecycle != new_lifecycle {
                if r.lifecycle == ReviewLifecycle::Plan && new_lifecycle == ReviewLifecycle::Final {
                    promoted_to_final = true;
                }
                r.lifecycle = new_lifecycle;
                content_revised = true;
            }
        }
        if let Some(cat_opt) = category {
            r.category = cat_opt
                .map(|c| c.trim().to_string())
                .filter(|c| !c.is_empty());
        }
        if let Some(raw_tags) = tags {
            let mut clean_tags: Vec<String> = Vec::new();
            for t in raw_tags {
                let trimmed = t.trim().to_string();
                if !trimmed.is_empty() && !clean_tags.contains(&trimmed) {
                    clean_tags.push(trimmed);
                }
            }
            r.tags = clean_tags;
        }
        if let Some(hash_opt) = commit_hash {
            r.commit_hash = match hash_opt {
                Some(raw) if !raw.trim().is_empty() => {
                    Some(crate::git_ops::validate_commit_hash(&raw)?)
                }
                _ => None,
            };
        } else if promoted_to_final && r.commit_hash.is_none() {
            r.commit_hash = pre_fetched_head;
        }
        if content_revised {
            r.updated_at = Some(Utc::now().to_rfc3339());
        }
        let updated = r.clone();
        p.updated_at = Utc::now().to_rfc3339();
        let persisted_project_id = p.id.clone();
        self.persist_for_project_by_id(&mut guard, &persisted_project_id)?;
        Ok(updated)
    }

    /// Atomically bind a validated Git commit hash onto the specified todo and review IDs.
    /// Returns `(bound_todo_ids, bound_review_ids)` for IDs that existed in the project.
    pub fn bind_commit_hash_to_items(
        &self,
        project_id: &str,
        commit_hash: &str,
        todo_ids: &[String],
        review_ids: &[String],
    ) -> Result<(Vec<String>, Vec<String>), StoreError> {
        if todo_ids.is_empty() && review_ids.is_empty() {
            return Ok((Vec::new(), Vec::new()));
        }
        let clean_hash = crate::git_ops::validate_commit_hash(commit_hash)?;
        let todo_set: HashSet<&str> = todo_ids
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .collect();
        let review_set: HashSet<&str> = review_ids
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .collect();
        if todo_set.is_empty() && review_set.is_empty() {
            return Ok((Vec::new(), Vec::new()));
        }

        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let target_pid = p.id.clone();
        let now = Utc::now().to_rfc3339();

        let mut bound_todo_ids = Vec::new();
        for t in &mut p.todos {
            if todo_set.contains(t.id.as_str()) {
                t.commit_hash = Some(clean_hash.clone());
                t.updated_at = now.clone();
                bound_todo_ids.push(t.id.clone());
            }
        }

        let mut bound_review_ids = Vec::new();
        for r in &mut p.reviews {
            if review_set.contains(r.id.as_str()) {
                r.commit_hash = Some(clean_hash.clone());
                r.updated_at = Some(now.clone());
                bound_review_ids.push(r.id.clone());
            }
        }

        if !bound_todo_ids.is_empty() || !bound_review_ids.is_empty() {
            p.updated_at = now;
            self.persist_for_project_by_id(&mut guard, &target_pid)?;
        }

        Ok((bound_todo_ids, bound_review_ids))
    }
}
