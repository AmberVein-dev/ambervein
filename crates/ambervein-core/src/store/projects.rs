use super::{find_mut, ProjectStore, StoreError};
use crate::aliases::{is_chinese_locale, normalize_locale_tag};
use crate::git_store::{has_git_store, load_project_from_git_store, GIT_STORE_DIR};
use crate::hygiene::{audit_project_hygiene, purge_orphan_metadata};
use crate::models::{
    HygienePurgeResult, IdeSyncConfig, Project, ProjectHygieneReport, ProjectSummary, StageStatus,
    TodoPriority, TodoStatus,
};
use crate::scanner::default_ignore_patterns;
use crate::templates::{build_default_stages_for_locale, default_custom_fields_for_locale};
use chrono::Utc;
use std::fs;
use std::path::Path;
use uuid::Uuid;

impl ProjectStore {
    /// Fast in-memory snapshot of `(project_id, root_path)` for background watchers.
    /// Does not acquire cross-process file locks, spawn `git`, or traverse project directories.
    pub fn list_project_roots(&self) -> Vec<(String, String)> {
        let Ok(guard) = self.state.lock() else {
            return Vec::new();
        };
        guard
            .data
            .projects
            .iter()
            .map(|p| (p.id.clone(), p.root_path.clone()))
            .collect()
    }

    pub fn list_summaries(&self) -> Vec<ProjectSummary> {
        // Snapshot projects under lock, then release both Mutex and OS file lock BEFORE
        // performing disk walks (`find_playable_entry`) or spawning `git` subprocesses.
        let projects: Vec<Project> = {
            let guard = self.lock_and_reload_best_effort();
            guard.projects.clone()
        };

        projects
            .into_iter()
            .map(|p| {
                let stage_progress_avg = if p.stages.is_empty() {
                    0
                } else {
                    let sum: u32 = p.stages.iter().map(|s| s.progress as u32).sum();
                    (sum / p.stages.len() as u32) as u8
                };
                let playable_entry = if p.template_id == "game_develop" {
                    find_playable_entry(Path::new(&p.root_path))
                } else {
                    None
                };
                let (git_branch, git_dirty_count) =
                    crate::git_ops::detect_git_summary(Path::new(&p.root_path));

                ProjectSummary {
                    id: p.id,
                    name: p.name,
                    root_path: p.root_path,
                    template_id: p.template_id,
                    description: p.description,
                    alias_language: p.alias_language,
                    stage_count: p.stages.len(),
                    stage_progress_avg,
                    todo_count: p.todos.len(),
                    todo_done_count: p.todos.iter().filter(|t| t.status == TodoStatus::Done).count(),
                    review_count: p.reviews.len(),
                    pending_change_count: p.change_notices.len(),
                    playable_entry,
                    git_branch,
                    git_dirty_count,
                    git_sync_enabled: p.git_sync_enabled,
                    updated_at: p.updated_at,
                }
            })
            .collect()
    }

    pub fn get_project(&self, id_or_name: &str) -> Result<Project, StoreError> {
        let guard = self.lock_for_read()?;
        guard
            .projects
            .iter()
            .find(|p| p.id.eq_ignore_ascii_case(id_or_name) || p.name.eq_ignore_ascii_case(id_or_name))
            .cloned()
            .ok_or_else(|| StoreError::ProjectNotFound(id_or_name.to_string()))
    }

    /// Resolve a project strictly by its exact `id` (never by readable `name`).
    /// Used by protocol asset handlers (`ambervein://`) to prevent cross-project name enumeration.
    pub fn get_project_by_id(&self, id: &str) -> Result<Project, StoreError> {
        let guard = self.lock_for_read()?;
        guard
            .projects
            .iter()
            .find(|p| p.id == id)
            .cloned()
            .ok_or_else(|| StoreError::ProjectNotFound(id.to_string()))
    }

    /// Enable or disable Git-native `.ambervein/` collaborative storage for a project.
    /// - Enabling writes deterministic split JSON files under `<root_path>/.ambervein/`.
    /// - Disabling keeps the latest metadata in `ambervein_store.json` without deleting `.ambervein/` on disk.
    pub fn set_git_sync(&self, project_id: &str, enabled: bool) -> Result<Project, StoreError> {
        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        if enabled {
            let root = Path::new(&p.root_path);
            if !root.is_dir() {
                return Err(StoreError::RuleViolation(format!(
                    "Project root directory does not exist: {}",
                    p.root_path
                )));
            }
            if !p.ignore_patterns.iter().any(|pat| pat == GIT_STORE_DIR) {
                p.ignore_patterns.push(GIT_STORE_DIR.to_string());
            }
            p.git_sync_enabled = true;
            p.updated_at = Utc::now().to_rfc3339();
        } else {
            p.git_sync_enabled = false;
            p.updated_at = Utc::now().to_rfc3339();
            let id = p.id.clone();
            guard.git_sigs.remove(&id);
        }
        let updated = find_mut(&mut guard.projects, project_id)?.clone();
        self.persist_for_project(&mut guard, &updated.id)?;
        Ok(updated)
    }

    pub fn create_project(
        &self,
        name: String,
        root_path: String,
        template_id: String,
        description: String,
    ) -> Result<Project, StoreError> {
        self.create_project_with_options(name, root_path, template_id, description, None, None)
    }

    pub fn create_project_with_options(
        &self,
        name: String,
        root_path: String,
        template_id: String,
        description: String,
        locale: Option<&str>,
        alias_language: Option<String>,
    ) -> Result<Project, StoreError> {
        let trimmed_name = name.trim().to_string();
        let trimmed_root = root_path.trim().to_string();
        if trimmed_name.is_empty() {
            return Err(StoreError::RuleViolation("Project name cannot be empty".to_string()));
        }
        if trimmed_root.is_empty() || !Path::new(&trimmed_root).is_dir() {
            return Err(StoreError::RuleViolation(format!(
                "Project root path does not exist or is not a directory: {}",
                root_path
            )));
        }

        let normalized_alias_lang = normalize_locale_tag(alias_language.as_deref());
        let mut guard = self.lock_and_reload()?;

        // Auto-detect existing `.ambervein/` metadata when opening a Git-cloned repository
        let root_dir = Path::new(&trimmed_root);
        let project = if has_git_store(root_dir) {
            let mut imported = load_project_from_git_store(root_dir)?;
            if imported.name.trim().is_empty() {
                imported.name = trimmed_name;
            }
            if imported.alias_language.is_none() && normalized_alias_lang.is_some() {
                imported.alias_language = normalized_alias_lang;
            }
            if guard
                .projects
                .iter()
                .any(|existing| existing.id.eq_ignore_ascii_case(&imported.id))
            {
                imported.id = format!("{}_{}", imported.id, &Uuid::new_v4().to_string()[..6]);
            }
            imported.git_sync_enabled = true;
            imported
        } else {
            let now = Utc::now().to_rfc3339();
            let slug: String = trimmed_name
                .to_lowercase()
                .chars()
                .map(|c| if c.is_alphanumeric() { c } else { '_' })
                .collect();
            let id = if slug.is_empty() {
                Uuid::new_v4().to_string()
            } else {
                format!("{}_{}", slug, &Uuid::new_v4().to_string()[..6])
            };

            Project {
                id,
                name: trimmed_name,
                root_path: trimmed_root,
                template_id: template_id.clone(),
                description,
                created_at: now.clone(),
                updated_at: now,
                ignore_patterns: default_ignore_patterns(),
                stages: build_default_stages_for_locale(&template_id, locale),
                reviews: Vec::new(),
                todos: Vec::new(),
                version_finals: Default::default(),
                node_stage_links: Default::default(),
                node_notes: Default::default(),
                custom_fields: default_custom_fields_for_locale(&template_id, locale),
                node_parent_overrides: Default::default(),
                node_orders: Default::default(),
                human_locked_nodes: Vec::new(),
                change_notices: Vec::new(),
                node_aliases: Default::default(),
                virtual_nodes: Vec::new(),
                hidden_nodes: Vec::new(),
                node_links: Vec::new(),
                node_colors: Default::default(),
                node_triage: Default::default(),
                node_roles: Default::default(),
                sub_canvases: Vec::new(),
                arch_guardrails: Vec::new(),
                causal_veins: Vec::new(),
                guardrail_changelog: Vec::new(),
                ide_sync: IdeSyncConfig::default(),
                alias_language: normalized_alias_lang,
                git_sync_enabled: false,
            }
        };

        guard.projects.push(project.clone());
        self.persist_for_project(&mut guard, &project.id)?;
        Ok(project)
    }

    /// Update optional project-level settings (`alias_language` tri-state override).
    pub fn update_project_settings(
        &self,
        project_id: &str,
        alias_language: Option<Option<String>>,
    ) -> Result<Project, StoreError> {
        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        if let Some(opt_lang) = alias_language {
            p.alias_language = normalize_locale_tag(opt_lang.as_deref());
        }
        p.updated_at = Utc::now().to_rfc3339();
        let updated = p.clone();
        self.persist_for_project(&mut guard, &updated.id)?;
        Ok(updated)
    }

    pub fn update_project_fields(
        &self,
        project_id: &str,
        custom_fields: std::collections::HashMap<String, String>,
    ) -> Result<Project, StoreError> {
        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        p.custom_fields = custom_fields;
        p.updated_at = Utc::now().to_rfc3339();
        let updated = p.clone();
        self.persist_for_project(&mut guard, &updated.id)?;
        Ok(updated)
    }

    pub fn reorder_projects(&self, ordered_ids: Vec<String>) -> Result<(), StoreError> {
        let mut guard = self.lock_and_reload()?;
        let mut reordered = Vec::with_capacity(guard.projects.len());
        let mut remaining = std::mem::take(&mut guard.projects);
        for id in ordered_ids {
            if let Some(pos) = remaining.iter().position(|p| p.id == id) {
                reordered.push(remaining.remove(pos));
            }
        }
        reordered.extend(remaining);
        guard.projects = reordered;
        self.persist(&mut guard)?;
        Ok(())
    }

    pub fn export_ledger_csv(&self, project_id: &str) -> Result<String, StoreError> {
        self.export_ledger_csv_with_locale(project_id, Some("en"))
    }

    pub fn export_ledger_csv_with_locale(
        &self,
        project_id: &str,
        locale: Option<&str>,
    ) -> Result<String, StoreError> {
        let project = self.get_project(project_id)?;
        let zh = is_chinese_locale(locale);
        let esc = |s: &str| format!("\"{}\"", s.replace('"', "\"\""));
        let stage_status_label = |st: &StageStatus| match (zh, st) {
            (true, StageStatus::NotStarted) => "未开始",
            (true, StageStatus::InProgress) => "进行中",
            (true, StageStatus::Review) => "评审中",
            (true, StageStatus::Done) => "已完成",
            (true, StageStatus::Blocked) => "阻塞",
            (false, StageStatus::NotStarted) => "Not Started",
            (false, StageStatus::InProgress) => "In Progress",
            (false, StageStatus::Review) => "In Review",
            (false, StageStatus::Done) => "Done",
            (false, StageStatus::Blocked) => "Blocked",
        };
        let todo_status_label = |st: &TodoStatus| match (zh, st) {
            (true, TodoStatus::Todo) => "待办",
            (true, TodoStatus::InProgress) => "进行中",
            (true, TodoStatus::Review) => "评审中",
            (true, TodoStatus::Done) => "已完成",
            (false, TodoStatus::Todo) => "Todo",
            (false, TodoStatus::InProgress) => "In Progress",
            (false, TodoStatus::Review) => "In Review",
            (false, TodoStatus::Done) => "Done",
        };
        let todo_prio_label = |pr: &TodoPriority| match (zh, pr) {
            (true, TodoPriority::Low) => "低",
            (true, TodoPriority::Medium) => "中",
            (true, TodoPriority::High) => "高",
            (true, TodoPriority::Urgent) => "紧急",
            (false, TodoPriority::Low) => "Low",
            (false, TodoPriority::Medium) => "Medium",
            (false, TodoPriority::High) => "High",
            (false, TodoPriority::Urgent) => "Urgent",
        };
        let mut csv = String::from(if zh {
            "\u{FEFF}类型,ID,标题/名称,状态,负责人,进度/优先级,关联节点,开始日期,截止日期\n"
        } else {
            "\u{FEFF}Type,ID,Title/Name,Status,Owner/Assignee,Progress/Priority,Linked Node,Start Date,Due Date\n"
        });
        let kind_stage = if zh { "阶段" } else { "Stage" };
        let kind_todo = if zh { "待办" } else { "Todo" };
        for st in &project.stages {
            csv.push_str(&format!(
                "{},{},{},{},{},{}%,,{},{}\n",
                kind_stage,
                esc(&st.id),
                esc(&st.name),
                esc(stage_status_label(&st.status)),
                esc(&st.owner),
                st.progress,
                esc(st.start_date.as_deref().unwrap_or("")),
                esc(st.due_date.as_deref().unwrap_or("")),
            ));
        }
        for td in &project.todos {
            csv.push_str(&format!(
                "{},{},{},{},{},{},{},{},{}\n",
                kind_todo,
                esc(&td.id),
                esc(&td.title),
                esc(todo_status_label(&td.status)),
                esc(&td.assignee),
                esc(todo_prio_label(&td.priority)),
                esc(td.node_path.as_deref().unwrap_or("")),
                esc(td.start_date.as_deref().unwrap_or("")),
                esc(td.due_date.as_deref().unwrap_or("")),
            ));
        }
        Ok(csv)
    }

    pub fn audit_project_hygiene(
        &self,
        project_id: &str,
    ) -> Result<ProjectHygieneReport, StoreError> {
        let project = self.get_project(project_id)?;
        Ok(audit_project_hygiene(&project))
    }

    pub fn purge_project_orphans(
        &self,
        project_id: &str,
    ) -> Result<HygienePurgeResult, StoreError> {
        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let target_id = p.id.clone();
        let res = purge_orphan_metadata(p).map_err(StoreError::RuleViolation)?;
        if res.purged_count > 0 {
            p.updated_at = Utc::now().to_rfc3339();
            self.persist_for_project(&mut guard, &target_id)?;
        }
        Ok(res)
    }
}

fn find_playable_entry(root: &Path) -> Option<String> {
    if !root.exists() {
        return None;
    }
    let mut best: Option<String> = None;
    fn walk(root: &Path, dir: &Path, depth: usize, best: &mut Option<String>) {
        if depth > 4 || best.is_some() {
            return;
        }
        let entries = match fs::read_dir(dir) {
            Ok(e) => e,
            Err(_) => return,
        };
        let mut subdirs = Vec::new();
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') || name == "node_modules" || name == "target" || name == "archive" {
                continue;
            }
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_symlink() {
                continue;
            }
            let path = entry.path();
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
                if let Ok(meta) = fs::symlink_metadata(&path) {
                    if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
                        continue;
                    }
                }
            }
            if ft.is_file() && name.eq_ignore_ascii_case("index.html") {
                if let Ok(rel) = path.strip_prefix(root) {
                    *best = Some(rel.to_string_lossy().replace('\\', "/"));
                    return;
                }
            } else if ft.is_dir() {
                subdirs.push(path);
            }
        }
        // Prefer `games/` and `build/` first
        subdirs.sort_by_key(|p| {
            let n = p.file_name().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
            if n == "build" { 0 } else if n == "games" { 1 } else { 2 }
        });
        for sd in subdirs {
            walk(root, &sd, depth + 1, best);
            if best.is_some() {
                return;
            }
        }
    }
    walk(root, root, 0, &mut best);
    best
}
