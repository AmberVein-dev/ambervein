use super::{find_mut, ProjectStore, StoreError};
use crate::models::{BusinessStage, StageStatus};
use chrono::Utc;
use uuid::Uuid;

impl ProjectStore {
    #[allow(clippy::too_many_arguments)]
    pub fn upsert_stage(
        &self,
        project_id: &str,
        stage_id: Option<String>,
        name: Option<String>,
        status: Option<StageStatus>,
        owner: Option<String>,
        progress: Option<u8>,
        start_date: Option<Option<String>>,
        due_date: Option<Option<String>>,
        color: Option<String>,
    ) -> Result<BusinessStage, StoreError> {
        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let result = if let Some(sid) = stage_id {
            let st = p
                .stages
                .iter_mut()
                .find(|s| s.id == sid)
                .ok_or_else(|| StoreError::ItemNotFound(sid.clone()))?;
            if let Some(n) = name {
                st.name = n;
            }
            if let Some(s) = status {
                st.status = s;
            }
            if let Some(o) = owner {
                st.owner = o;
            }
            if let Some(pr) = progress {
                st.progress = pr.min(100);
            }
            if let Some(sd) = start_date {
                st.start_date = sd;
            }
            if let Some(dd) = due_date {
                st.due_date = dd;
            }
            if let Some(c) = color {
                st.color = c;
            }
            st.clone()
        } else {
            let order = p.stages.iter().map(|s| s.order).max().unwrap_or(0) + 1;
            let st = BusinessStage {
                id: format!("stage-{}", &Uuid::new_v4().to_string()[..8]),
                name: name.unwrap_or_else(|| format!("{:02} 新阶段", order)),
                order,
                status: status.unwrap_or(StageStatus::NotStarted),
                owner: owner.unwrap_or_else(|| "待分配".to_string()),
                start_date: start_date.flatten(),
                due_date: due_date.flatten(),
                progress: progress.unwrap_or(0).min(100),
                color: color.unwrap_or_else(|| "#6366f1".to_string()),
                deliverables: Vec::new(),
            };
            p.stages.push(st.clone());
            st
        };
        p.updated_at = Utc::now().to_rfc3339();
        let persisted_project_id = p.id.clone();
        self.persist_for_project_by_id(&mut guard, &persisted_project_id)?;
        Ok(result)
    }

    pub fn delete_stage(&self, project_id: &str, stage_id: &str) -> Result<(), StoreError> {
        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let before = p.stages.len();
        p.stages.retain(|s| s.id != stage_id);
        if p.stages.len() == before {
            return Err(StoreError::ItemNotFound(stage_id.to_string()));
        }
        p.node_stage_links.retain(|_, sid| sid != stage_id);
        for todo in &mut p.todos {
            if todo.stage_id.as_deref() == Some(stage_id) {
                todo.stage_id = None;
            }
        }
        for rev in &mut p.reviews {
            if rev.stage_id.as_deref() == Some(stage_id) {
                rev.stage_id = None;
            }
        }
        p.updated_at = Utc::now().to_rfc3339();
        let persisted_project_id = p.id.clone();
        self.persist_for_project_by_id(&mut guard, &persisted_project_id)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::models::TodoPriority;
    use crate::store::ProjectStore;
    use std::fs;

    #[test]
    fn delete_stage_removes_stage_and_clears_dangling_references() {
        let tmp = std::env::temp_dir().join(format!(
            "ambervein_stage_del_{}",
            uuid::Uuid::new_v4()
        ));
        let repo = tmp.join("repo");
        fs::create_dir_all(&repo).unwrap();
        let store = ProjectStore::open(tmp.join("store.json")).unwrap();
        let project = store
            .create_project(
                "StageTest".into(),
                repo.to_string_lossy().into(),
                "software_dev".into(),
                String::new(),
            )
            .unwrap();
        let stage = store
            .upsert_stage(
                &project.id,
                None,
                Some("Temp Stage".into()),
                None,
                Some("QA".into()),
                Some(20),
                None,
                None,
                None,
            )
            .unwrap();
        let todo = store
            .add_todo(
                &project.id,
                "Linked Todo".into(),
                None,
                Some(stage.id.clone()),
                TodoPriority::Medium,
                "QA".into(),
                None,
                None,
                Vec::new(),
                None,
                None,
                None,
                None,
            )
            .unwrap();
        store
            .set_node_stage(&project.id, "README.md", Some(stage.id.clone()))
            .unwrap();

        store.delete_stage(&project.id, &stage.id).unwrap();

        let reloaded = store.get_project(&project.id).unwrap();
        assert!(!reloaded.stages.iter().any(|s| s.id == stage.id));
        assert!(!reloaded.node_stage_links.contains_key("README.md"));
        let reloaded_todo = reloaded.todos.iter().find(|t| t.id == todo.id).unwrap();
        assert_eq!(reloaded_todo.stage_id, None);
        assert!(store.delete_stage(&project.id, &stage.id).is_err());

        let _ = fs::remove_dir_all(&tmp);
    }
}
