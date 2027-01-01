use crate::git_store::has_git_store;
use crate::models::{StoreData, CURRENT_SCHEMA_VERSION};
use crate::scanner::normalize_rel;
use crate::store::StoreError;
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// Outcome of inspecting and migrating a `StoreData` payload loaded from disk.
#[derive(Debug, Clone)]
pub struct MigrationOutcome {
    pub migrated: bool,
    pub from_version: u32,
    pub to_version: u32,
    pub backup_path: Option<PathBuf>,
}

/// Validate `data.schema_version` and run all pending migrations up to `CURRENT_SCHEMA_VERSION`.
/// If a migration is required and `store_path` exists on disk, a pre-migration backup snapshot
/// `<stem>.v<old>.bak.json` is atomically written before mutating the store.
/// Caller MUST hold the exclusive store file lock when invoking this function.
pub fn migrate_store_if_needed(
    data: &mut StoreData,
    store_path: &Path,
) -> Result<MigrationOutcome, StoreError> {
    migrate_store_inner(data, Some(store_path))
}

/// Pure in-memory migration without touching disk or writing backup files.
/// Safe to invoke under a shared cross-process read lock (`lock_for_read`).
pub(crate) fn migrate_store_in_memory(data: &mut StoreData) -> Result<MigrationOutcome, StoreError> {
    migrate_store_inner(data, None)
}

fn migrate_store_inner(
    data: &mut StoreData,
    backup_store_path: Option<&Path>,
) -> Result<MigrationOutcome, StoreError> {
    let from_version = data.schema_version;

    if from_version > CURRENT_SCHEMA_VERSION {
        return Err(StoreError::RuleViolation(format!(
            "Store schema version {} is newer than supported version {}. Please upgrade AmberVein.",
            from_version, CURRENT_SCHEMA_VERSION
        )));
    }

    if from_version == CURRENT_SCHEMA_VERSION {
        return Ok(MigrationOutcome {
            migrated: false,
            from_version,
            to_version: CURRENT_SCHEMA_VERSION,
            backup_path: None,
        });
    }

    let backup_path = match backup_store_path {
        Some(store_path) if store_path.exists() => {
            Some(create_migration_backup_atomic(store_path, from_version)?)
        }
        _ => None,
    };

    let mut current = from_version;
    while current < CURRENT_SCHEMA_VERSION {
        match current {
            0 => migrate_v0_to_v1(data),
            1 => migrate_v1_to_v2(data),
            2 => migrate_v2_to_v3(data),
            other => {
                return Err(StoreError::RuleViolation(format!(
                    "No migration path from schema version {}",
                    other
                )));
            }
        }
        current += 1;
        data.schema_version = current;
    }

    Ok(MigrationOutcome {
        migrated: true,
        from_version,
        to_version: data.schema_version,
        backup_path,
    })
}

fn create_migration_backup_atomic(
    store_path: &Path,
    from_version: u32,
) -> Result<PathBuf, StoreError> {
    let stem = store_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("ambervein_store");
    let backup_name = format!("{}.v{}.bak.json", stem, from_version);
    let backup_path = store_path.with_file_name(backup_name);
    if !backup_path.exists() {
        let bytes = fs::read(store_path)?;
        let tmp_name = format!(
            "{}.v{}.bak.{}.{}.tmp",
            stem,
            from_version,
            std::process::id(),
            &Uuid::new_v4().to_string()[..6]
        );
        let tmp_path = store_path.with_file_name(tmp_name);
        let write_res = (|| -> std::io::Result<()> {
            let mut f = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp_path)?;
            f.write_all(&bytes)?;
            f.sync_all()?;
            Ok(())
        })();
        if let Err(e) = write_res {
            let _ = fs::remove_file(&tmp_path);
            return Err(StoreError::Io(e));
        }
        if let Err(e) = fs::rename(&tmp_path, &backup_path) {
            let _ = fs::remove_file(&tmp_path);
            if !backup_path.exists() {
                return Err(StoreError::Io(e));
            }
        }
    }
    Ok(backup_path)
}

/// v0 -> v1:
/// - Clean malformed quoted alias keys deterministically (sorted by raw key)
/// - Ensure `.ambervein` is in each project's `ignore_patterns` so metadata doesn't pollute canvas scans
fn migrate_v0_to_v1(data: &mut StoreData) {
    for project in &mut data.projects {
        if !project.ignore_patterns.iter().any(|p| p == ".ambervein") {
            project.ignore_patterns.push(".ambervein".to_string());
        }

        let mut entries: Vec<(String, String)> = project.node_aliases.drain().collect();
        entries.sort_by(|a, b| a.0.cmp(&b.0));

        let mut cleaned_aliases: HashMap<String, String> = HashMap::with_capacity(entries.len());
        for (raw_key, val) in entries {
            let unquoted = raw_key.trim().trim_matches('"');
            let norm = normalize_rel(unquoted);
            if norm.is_empty() {
                continue;
            }
            // Prefer already-clean key if both existed
            if raw_key == norm || !cleaned_aliases.contains_key(&norm) {
                cleaned_aliases.insert(norm, val);
            }
        }
        project.node_aliases = cleaned_aliases;
    }
}

/// v1 -> v2:
/// - Auto-detect existing `<root_path>/.ambervein/project.json` directories and mark `git_sync_enabled = true`
fn migrate_v1_to_v2(data: &mut StoreData) {
    for project in &mut data.projects {
        if !project.git_sync_enabled && has_git_store(Path::new(&project.root_path)) {
            project.git_sync_enabled = true;
        }
    }
}

/// v2 -> v3:
/// - Three-locks-to-one cleanup: retired `human_locked_nodes` and `change_notices`
///   (unknown legacy JSON keys are silently stripped on deserialize and omitted on write).
fn migrate_v2_to_v3(_data: &mut StoreData) {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git_store::save_project_to_git_store;
    use crate::models::{IdeSyncConfig, Project};
    use uuid::Uuid;

    fn sample_project(id: &str, root: &Path) -> Project {
        Project {
            id: id.to_string(),
            name: format!("Proj {}", id),
            root_path: root.to_string_lossy().to_string(),
            template_id: "software_dev".to_string(),
            description: String::new(),
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
            ignore_patterns: vec![".git".to_string()],
            stages: vec![],
            reviews: vec![],
            todos: vec![],
            version_finals: HashMap::new(),
            node_stage_links: HashMap::new(),
            node_notes: HashMap::new(),
            custom_fields: HashMap::new(),
            node_parent_overrides: HashMap::new(),
            node_orders: HashMap::new(),
            node_aliases: HashMap::new(),
            virtual_nodes: vec![],
            hidden_nodes: vec![],
            node_links: vec![],
            node_colors: HashMap::new(),
            node_triage: HashMap::new(),
            node_roles: HashMap::new(),
            sub_canvases: vec![],
            arch_guardrails: vec![],
            causal_veins: vec![],
            guardrail_changelog: vec![],
            ide_sync: IdeSyncConfig::default(),
            alias_language: None,
            git_sync_enabled: false,
        }
    }

    #[test]
    fn current_schema_version_is_noop_and_creates_no_backup() {
        let tmp = std::env::temp_dir().join(format!("ambervein_mig_noop_{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();
        let store_path = tmp.join("ambervein_store.json");
        fs::write(&store_path, "{}").unwrap();

        let mut data = StoreData {
            schema_version: CURRENT_SCHEMA_VERSION,
            projects: vec![],
        };
        let outcome = migrate_store_if_needed(&mut data, &store_path).unwrap();
        assert!(!outcome.migrated);
        assert_eq!(outcome.from_version, CURRENT_SCHEMA_VERSION);
        assert_eq!(outcome.to_version, CURRENT_SCHEMA_VERSION);
        assert!(outcome.backup_path.is_none());
        assert!(!tmp.join(format!("ambervein_store.v{}.bak.json", CURRENT_SCHEMA_VERSION)).exists());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn future_schema_version_is_rejected_without_mutating_or_backing_up() {
        let tmp = std::env::temp_dir().join(format!("ambervein_mig_future_{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();
        let store_path = tmp.join("ambervein_store.json");
        fs::write(&store_path, "{\"schema_version\": 99}").unwrap();

        let mut data = StoreData {
            schema_version: CURRENT_SCHEMA_VERSION + 5,
            projects: vec![],
        };
        let err = migrate_store_if_needed(&mut data, &store_path).unwrap_err();
        assert!(matches!(err, StoreError::RuleViolation(_)));
        assert_eq!(data.schema_version, CURRENT_SCHEMA_VERSION + 5);
        assert!(!tmp.join(format!("ambervein_store.v{}.bak.json", CURRENT_SCHEMA_VERSION + 5)).exists());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn v0_to_v2_cleans_aliases_prefers_clean_key_dedups_ignore_detects_git_store_and_preserves_existing_backup() {
        let tmp = std::env::temp_dir().join(format!("ambervein_mig_v0_{}", Uuid::new_v4()));
        let repo_with_git_store = tmp.join("repo_git");
        let repo_plain = tmp.join("repo_plain");
        fs::create_dir_all(&repo_with_git_store).unwrap();
        fs::create_dir_all(&repo_plain).unwrap();

        let mut p_git = sample_project("p-git", &repo_with_git_store);
        save_project_to_git_store(&p_git).unwrap();
        p_git.git_sync_enabled = false;
        p_git.node_aliases.insert("\".agents/rules/a.md\"".to_string(), "规则文件".to_string());
        p_git.node_aliases.insert("./docs\\spec.md".to_string(), "设计文档".to_string());
        p_git.node_aliases.insert("src/lib.rs".to_string(), "干净原值".to_string());
        p_git.node_aliases.insert("\"src/lib.rs\"".to_string(), "脏引号覆盖值".to_string());
        p_git.node_aliases.insert("\"\"".to_string(), "应被丢弃".to_string());
        p_git.node_aliases.insert("   ".to_string(), "空白丢弃".to_string());

        let mut p_plain = sample_project("p-plain", &repo_plain);
        p_plain.ignore_patterns.push(".ambervein".to_string());

        let store_path = tmp.join("ambervein_store.json");
        fs::write(&store_path, "{\"original\": true}").unwrap();

        let mut data = StoreData {
            schema_version: 0,
            projects: vec![p_git, p_plain],
        };

        let outcome = migrate_store_if_needed(&mut data, &store_path).unwrap();
        assert!(outcome.migrated);
        assert_eq!(outcome.from_version, 0);
        assert_eq!(outcome.to_version, CURRENT_SCHEMA_VERSION);
        let backup = outcome.backup_path.expect("v0 backup must be created");
        assert_eq!(backup, tmp.join("ambervein_store.v0.bak.json"));
        assert_eq!(fs::read_to_string(&backup).unwrap(), "{\"original\": true}");

        let pg = &data.projects[0];
        assert!(pg.git_sync_enabled, "v1->v2 must detect existing .ambervein/project.json");
        assert_eq!(pg.ignore_patterns.iter().filter(|p| *p == ".ambervein").count(), 1);
        assert_eq!(pg.node_aliases.get(".agents/rules/a.md").map(String::as_str), Some("规则文件"));
        assert_eq!(pg.node_aliases.get("docs/spec.md").map(String::as_str), Some("设计文档"));
        assert_eq!(
            pg.node_aliases.get("src/lib.rs").map(String::as_str),
            Some("干净原值"),
            "already-clean key must win over dirty quoted duplicate"
        );
        assert_eq!(pg.node_aliases.len(), 3);

        let pp = &data.projects[1];
        assert!(!pp.git_sync_enabled);
        assert_eq!(pp.ignore_patterns.iter().filter(|p| *p == ".ambervein").count(), 1);

        // Existing backup file must NOT be overwritten if migration runs again
        fs::write(&store_path, "{\"mutated\": true}").unwrap();
        let mut data2 = StoreData {
            schema_version: 0,
            projects: vec![],
        };
        let outcome2 = migrate_store_if_needed(&mut data2, &store_path).unwrap();
        assert_eq!(outcome2.backup_path.as_deref(), Some(backup.as_path()));
        assert_eq!(fs::read_to_string(&backup).unwrap(), "{\"original\": true}");

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn v1_to_v2_and_in_memory_migration_without_disk_file() {
        let tmp = std::env::temp_dir().join(format!("ambervein_mig_v1_{}", Uuid::new_v4()));
        let repo = tmp.join("repo_v1");
        fs::create_dir_all(&repo).unwrap();

        let p_seed = sample_project("p1", &repo);
        save_project_to_git_store(&p_seed).unwrap();

        // 1. Disk v1 store -> creates .v1.bak.json and enables git_sync
        let store_path = tmp.join("custom.json");
        fs::write(&store_path, "{\"schema_version\": 1}").unwrap();
        let mut p1 = sample_project("p1", &repo);
        p1.git_sync_enabled = false;
        let mut p2 = sample_project("p2", &tmp.join("nonexistent_dir"));
        p2.git_sync_enabled = true; // already true must remain true

        let mut data = StoreData {
            schema_version: 1,
            projects: vec![p1, p2],
        };
        let outcome = migrate_store_if_needed(&mut data, &store_path).unwrap();
        assert!(outcome.migrated);
        assert_eq!(outcome.from_version, 1);
        assert_eq!(outcome.to_version, CURRENT_SCHEMA_VERSION);
        assert_eq!(outcome.backup_path, Some(tmp.join("custom.v1.bak.json")));
        assert!(data.projects[0].git_sync_enabled);
        assert!(data.projects[1].git_sync_enabled);

        // 2. Non-existent store_path skips creating a backup file
        let mut mem_data = StoreData {
            schema_version: 0,
            projects: vec![],
        };
        let missing_path = tmp.join("does_not_exist.json");
        let mem_outcome = migrate_store_if_needed(&mut mem_data, &missing_path).unwrap();
        assert!(mem_outcome.migrated);
        assert!(mem_outcome.backup_path.is_none());
        assert_eq!(mem_data.schema_version, CURRENT_SCHEMA_VERSION);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn v2_to_v3_deserializes_legacy_locked_nodes_and_change_notices_and_creates_v2_backup() {
        let tmp = std::env::temp_dir().join(format!("ambervein_mig_v2_{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();
        let store_path = tmp.join("ambervein_store.json");
        let legacy_v2_json = r#"{
            "schema_version": 2,
            "projects": [{
                "id": "p-v2",
                "name": "LegacyV2",
                "root_path": ".",
                "template_id": "software_dev",
                "description": "",
                "created_at": "2026-01-01T00:00:00Z",
                "updated_at": "2026-01-01T00:00:00Z",
                "ignore_patterns": [".git", ".ambervein"],
                "stages": [],
                "reviews": [],
                "todos": [],
                "version_finals": {},
                "node_stage_links": {},
                "node_notes": {},
                "custom_fields": {},
                "human_locked_nodes": ["src/core.rs"],
                "change_notices": [{
                    "id": "chg-dead1234",
                    "action": "move_node",
                    "actor": "human",
                    "node_path": "src/a.rs",
                    "from_parent": "src",
                    "to_parent": "",
                    "summary": "legacy notice",
                    "status": "pending_agent_ack",
                    "created_at": "2026-01-01T00:00:00Z"
                }]
            }]
        }"#;
        fs::write(&store_path, legacy_v2_json).unwrap();

        let mut data: StoreData = serde_json::from_str(legacy_v2_json).unwrap();
        assert_eq!(data.schema_version, 2);
        let outcome = migrate_store_if_needed(&mut data, &store_path).unwrap();
        assert!(outcome.migrated);
        assert_eq!(outcome.from_version, 2);
        assert_eq!(outcome.to_version, 3);
        assert_eq!(outcome.backup_path, Some(tmp.join("ambervein_store.v2.bak.json")));
        assert_eq!(data.schema_version, 3);
        let reserialized = serde_json::to_string(&data).unwrap();
        assert!(!reserialized.contains("human_locked_nodes"));
        assert!(!reserialized.contains("change_notices"));

        let _ = fs::remove_dir_all(&tmp);
    }
}
