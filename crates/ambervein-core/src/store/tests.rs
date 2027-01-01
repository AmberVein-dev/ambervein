use super::{paths_overlap, ProjectStore, StoreError};
use crate::models::{
    AddGuardrailInput, ChangeActor, ClaimTodoInput, ConvergeLineState, GuardrailOrigin,
    GuardrailRetireKind, IdeSyncConfig, LinkKind, NodeRole, ReleaseTodoInput, ReviewDecision,
    ReviewLifecycle, ReviewRecord, StoreData, TodoDispatchMode, TodoItem, TodoPriority,
    TodoStatus, UpdateGuardrailInput, CURRENT_SCHEMA_VERSION,
};
use std::fs;
use std::time::Duration;
use uuid::Uuid;

#[test]
fn cross_instance_hot_reload_prevents_stale_overwrite() {
    let tmp_dir = std::env::temp_dir().join(format!("ambervein_test_{}", Uuid::new_v4()));
    let store_path = tmp_dir.join("ambervein_store.json");

    let store_a = ProjectStore::open(&store_path).expect("open store A");
    let p = store_a
        .create_project(
            "ReloadDemo".to_string(),
            tmp_dir.to_string_lossy().to_string(),
            "software_dev".to_string(),
            "test".to_string(),
        )
        .expect("create project");

    // Open second long-lived store instance (simulating MCP + Desktop running side by side)
    let store_b = ProjectStore::open(&store_path).expect("open store B");

    // Instance A adds a todo
    let t1 = store_a
        .add_todo(
            &p.id,
            "From Desktop".to_string(),
            None,
            None,
            TodoPriority::High,
            "Human".to_string(),
            None,
            None,
            vec![],
            None,
            None,
            None,
            None,
        )
        .expect("add todo A");

    // Instance B must see t1 and adding t2 must NOT overwrite t1
    let t2 = store_b
        .add_todo(
            &p.id,
            "From MCP".to_string(),
            None,
            None,
            TodoPriority::Medium,
            "AI".to_string(),
            None,
            None,
            vec![],
            None,
            None,
            None,
            None,
        )
        .expect("add todo B");

    let refreshed_a = store_a.get_project(&p.id).expect("reload A");
    assert_eq!(refreshed_a.todos.len(), 2);
    assert!(refreshed_a.todos.iter().any(|t| t.id == t1.id));
    assert!(refreshed_a.todos.iter().any(|t| t.id == t2.id));

    let _ = fs::remove_dir_all(&tmp_dir);
}

#[test]
fn concurrent_multi_instance_writes_never_lose_updates() {
    let tmp_dir = std::env::temp_dir().join(format!("ambervein_concurrent_{}", Uuid::new_v4()));
    let store_path = tmp_dir.join("ambervein_store.json");

    let seed = ProjectStore::open(&store_path).expect("open seed");
    let proj = seed
        .create_project(
            "ConcurrentDemo".to_string(),
            tmp_dir.to_string_lossy().to_string(),
            "software_dev".to_string(),
            "lock test".to_string(),
        )
        .expect("create project");

    let mut handles = Vec::new();
    for worker in 0..4 {
        let sp = store_path.clone();
        let pid = proj.id.clone();
        handles.push(std::thread::spawn(move || {
            let s = ProjectStore::open(&sp).expect("open worker store");
            for idx in 0..10 {
                s.add_todo(
                    &pid,
                    format!("W{}-T{}", worker, idx),
                    None,
                    None,
                    TodoPriority::Medium,
                    format!("Worker{}", worker),
                    None,
                    None,
                    vec![],
                    None,
                    None,
                    None,
                    None,
                )
                .expect("concurrent add_todo");
            }
        }));
    }

    for h in handles {
        h.join().expect("worker panicked");
    }

    let final_proj = seed.get_project(&proj.id).expect("read final");
    assert_eq!(final_proj.todos.len(), 40);

    let _ = fs::remove_dir_all(&tmp_dir);
}

#[test]
fn schema_migration_v0_creates_backup_and_cleans_dirty_aliases() {
    let tmp_dir = std::env::temp_dir().join(format!("ambervein_migrate_{}", Uuid::new_v4()));
    fs::create_dir_all(&tmp_dir).unwrap();
    let store_path = tmp_dir.join("ambervein_store.json");

    let legacy_json = serde_json::json!({
        "projects": [
            {
                "id": "legacy_1",
                "name": "Legacy",
                "root_path": tmp_dir.to_string_lossy(),
                "template_id": "software_dev",
                "description": "old v0 store",
                "created_at": "2026-01-01T00:00:00Z",
                "updated_at": "2026-01-01T00:00:00Z",
                "ignore_patterns": [".git"],
                "stages": [],
                "reviews": [],
                "todos": [],
                "version_finals": {},
                "node_stage_links": {},
                "node_notes": {},
                "custom_fields": {},
                "node_aliases": {
                    "\".agents/rules/legacy-guide.md\"": "脏引号别名"
                }
            }
        ]
    });
    fs::write(&store_path, serde_json::to_string_pretty(&legacy_json).unwrap()).unwrap();

    let store = ProjectStore::open(&store_path).expect("open & migrate v0");
    let backup = tmp_dir.join("ambervein_store.v0.bak.json");
    assert!(backup.exists(), "migration must create v0 backup snapshot");

    let migrated_raw = fs::read_to_string(&store_path).unwrap();
    let persisted: StoreData = serde_json::from_str(&migrated_raw).unwrap();
    assert_eq!(persisted.schema_version, CURRENT_SCHEMA_VERSION);

    let p = store.get_project("legacy_1").expect("get migrated project");
    assert!(p.ignore_patterns.iter().any(|pat| pat == ".ambervein"));
    assert_eq!(
        p.node_aliases.get(".agents/rules/legacy-guide.md").map(String::as_str),
        Some("脏引号别名")
    );
    assert!(!p.node_aliases.contains_key("\".agents/rules/legacy-guide.md\""));

    let _ = fs::remove_dir_all(&tmp_dir);
}

#[test]
fn future_schema_version_is_rejected_safely() {
    let tmp_dir = std::env::temp_dir().join(format!("ambervein_future_{}", Uuid::new_v4()));
    fs::create_dir_all(&tmp_dir).unwrap();
    let store_path = tmp_dir.join("ambervein_store.json");
    fs::write(
        &store_path,
        r#"{"schema_version": 999, "projects": []}"#,
    )
    .unwrap();

    let err = ProjectStore::open(&store_path).err().expect("must fail on future schema");
    assert!(err.to_string().contains("999"));

    let _ = fs::remove_dir_all(&tmp_dir);
}

#[test]
fn git_native_store_roundtrip_auto_detect_and_external_reload() {
    let tmp_dir = std::env::temp_dir().join(format!("ambervein_gitstore_{}", Uuid::new_v4()));
    let repo_dir = tmp_dir.join("sample_repo");
    fs::create_dir_all(&repo_dir).unwrap();

    let store_a_path = tmp_dir.join("machine_a_store.json");
    let store_b_path = tmp_dir.join("machine_b_store.json");

    let store_a = ProjectStore::open(&store_a_path).expect("open store A");
    let p = store_a
        .create_project(
            "GitCollab".to_string(),
            repo_dir.to_string_lossy().to_string(),
            "software_dev".to_string(),
            "collab test".to_string(),
        )
        .expect("create project");
    assert!(!p.git_sync_enabled);
    assert!(!repo_dir.join(".ambervein").exists());

    store_a
        .set_node_alias(&p.id, "README.md", "项目说明".to_string())
        .expect("set alias");
    store_a
        .add_todo(
            &p.id,
            "Synced Todo".to_string(),
            Some("README.md".to_string()),
            None,
            TodoPriority::High,
            "Alice".to_string(),
            None,
            None,
            vec!["git".to_string()],
            None,
            None,
            None,
            None,
        )
        .expect("add todo");

    // Explicitly enable `.ambervein/` Git-native storage
    let enabled = store_a.set_git_sync(&p.id, true).expect("enable git sync");
    assert!(enabled.git_sync_enabled);
    assert!(repo_dir.join(".ambervein/project.json").is_file());
    assert!(repo_dir.join(".ambervein/todos.json").is_file());
    assert!(repo_dir.join(".ambervein/canvas.json").is_file());
    assert!(repo_dir.join(".ambervein/.gitignore").is_file());

    // Ensure `project.json` does NOT leak local absolute `root_path`
    let proj_json = fs::read_to_string(repo_dir.join(".ambervein/project.json")).unwrap();
    assert!(!proj_json.contains("root_path"));

    // Machine B opens the same cloned directory and auto-imports `.ambervein/`
    let store_b = ProjectStore::open(&store_b_path).expect("open store B");
    let imported = store_b
        .create_project(
            "GitCollab".to_string(),
            repo_dir.to_string_lossy().to_string(),
            "software_dev".to_string(),
            String::new(),
        )
        .expect("auto-import from .ambervein");
    assert!(imported.git_sync_enabled);
    assert_eq!(imported.todos.len(), 1);
    assert_eq!(imported.todos[0].title, "Synced Todo");
    assert_eq!(
        imported.node_aliases.get("README.md").map(String::as_str),
        Some("项目说明")
    );

    // Machine B adds a second todo -> written to `.ambervein/` -> Machine A hot-reloads it
    let sig_before = store_a.watch_signature();
    std::thread::sleep(Duration::from_millis(20));
    store_b
        .add_todo(
            &imported.id,
            "From Teammate B".to_string(),
            None,
            None,
            TodoPriority::Urgent,
            "Bob".to_string(),
            None,
            None,
            vec![],
            None,
            None,
            None,
            None,
        )
        .expect("B add todo");
    let sig_after = store_a.watch_signature();
    assert_ne!(sig_before, sig_after, "watch_signature must detect .ambervein/ updates");

    let reloaded_a = store_a.get_project(&p.id).expect("A reloads from .ambervein/");
    assert_eq!(reloaded_a.todos.len(), 2);
    assert!(reloaded_a.todos.iter().any(|t| t.title == "From Teammate B"));

    // Disabling git_sync keeps data in ambervein_store.json and never deletes `.ambervein/` on disk
    let disabled = store_a.set_git_sync(&p.id, false).expect("disable git sync");
    assert!(!disabled.git_sync_enabled);
    assert_eq!(disabled.todos.len(), 2);
    assert!(repo_dir.join(".ambervein/project.json").is_file());

    let _ = fs::remove_dir_all(&tmp_dir);
}

#[test]
fn canvas_ops_block_root_deletion_and_traversal() {
    let tmp_dir = std::env::temp_dir().join(format!("ambervein_sec_{}", Uuid::new_v4()));
    let proj_root = tmp_dir.join("repo");
    fs::create_dir_all(proj_root.join("locked_dir")).unwrap();
    fs::write(proj_root.join("locked_dir/file.txt"), "safe").unwrap();

    let store_path = tmp_dir.join("ambervein_store.json");
    let store = ProjectStore::open(&store_path).unwrap();
    let p = store
        .create_project(
            "SecDemo".to_string(),
            proj_root.to_string_lossy().to_string(),
            "software_dev".to_string(),
            String::new(),
        )
        .unwrap();

    // Must reject deleting ".", "..", "locked_dir/..", or empty root
    assert!(store.delete_canvas_node(&p.id, ".", ChangeActor::Human).is_err());
    assert!(store.delete_canvas_node(&p.id, "locked_dir/..", ChangeActor::Human).is_err());
    assert!(store.delete_canvas_node(&p.id, "../repo", ChangeActor::Human).is_err());
    assert!(store.add_canvas_node(&p.id, "", "..", None, true, None, ChangeActor::Human).is_err());
    assert!(store.add_canvas_node(&p.id, "", ".", None, true, None, ChangeActor::Human).is_err());

    // Logical canvas deletion never mutates or deletes files on disk
    store
        .delete_canvas_node(&p.id, "locked_dir/file.txt", ChangeActor::Agent)
        .unwrap();
    assert!(proj_root.join("locked_dir/file.txt").is_file());

    let _ = fs::remove_dir_all(&tmp_dir);
}

#[test]
fn git_store_conflict_protection_and_per_project_isolation() {
    let tmp_dir = std::env::temp_dir().join(format!("ambervein_conflict_{}", Uuid::new_v4()));
    let repo_a = tmp_dir.join("repo_a");
    let repo_b = tmp_dir.join("repo_b");
    fs::create_dir_all(&repo_a).unwrap();
    fs::create_dir_all(&repo_b).unwrap();

    let store_path = tmp_dir.join("ambervein_store.json");
    let store = ProjectStore::open(&store_path).unwrap();
    let pa = store
        .create_project("ProjA".into(), repo_a.to_string_lossy().into(), "software_dev".into(), String::new())
        .unwrap();
    let pb = store
        .create_project("ProjB".into(), repo_b.to_string_lossy().into(), "software_dev".into(), String::new())
        .unwrap();
    store.set_git_sync(&pa.id, true).unwrap();

    // Simulate a Git merge conflict in Project A's `.ambervein/todos.json`
    let conflict_content = "<<<<<<< HEAD\n[]\n=======\n[{\"title\":\"Teammate\"}]\n>>>>>>> main\n";
    fs::write(repo_a.join(".ambervein/todos.json"), conflict_content).unwrap();

    // Writing to Project A MUST fail rather than clobbering teammate conflict markers!
    assert!(store
        .add_todo(&pa.id, "Local write".into(), None, None, TodoPriority::Medium, "Me".into(), None, None, vec![], None, None, None, None)
        .is_err());
    assert_eq!(
        fs::read_to_string(repo_a.join(".ambervein/todos.json")).unwrap(),
        conflict_content
    );
    // Failed write MUST be rolled back from memory so ghost state never leaks to reads
    assert_eq!(store.get_project(&pa.id).unwrap().todos.len(), 0);

    // Meanwhile writing to Project B MUST still succeed cleanly without persisting A's rejected write!
    store
        .add_todo(&pb.id, "ProjB Todo".into(), None, None, TodoPriority::High, "Me".into(), None, None, vec![], None, None, None, None)
        .unwrap();
    assert_eq!(store.get_project(&pb.id).unwrap().todos.len(), 1);
    assert_eq!(store.get_project(&pa.id).unwrap().todos.len(), 0);

    let _ = fs::remove_dir_all(&tmp_dir);
}

#[test]
fn disk_move_migrates_metadata_and_blocks_logical_cycles() {
    let tmp_dir = std::env::temp_dir().join(format!("ambervein_move_{}", Uuid::new_v4()));
    let root = tmp_dir.join("repo");
    fs::create_dir_all(root.join("dir_a")).unwrap();
    fs::create_dir_all(root.join("dir_b")).unwrap();
    fs::write(root.join("dir_a/spec.md"), "# spec").unwrap();

    let store_path = tmp_dir.join("ambervein_store.json");
    let store = ProjectStore::open(&store_path).unwrap();
    let p = store
        .create_project("MoveDemo".into(), root.to_string_lossy().into(), "software_dev".into(), String::new())
        .unwrap();

    // Logical cycle A -> B then B -> A must be rejected
    store
        .move_node_logical(&p.id, "dir_a", "dir_b", ChangeActor::Human, None)
        .unwrap();
    assert!(store
        .move_node_logical(&p.id, "dir_b", "dir_a", ChangeActor::Human, None)
        .is_err());

    // Metadata stays purely logical; real disk files remain untouched (non-destructive)
    store.set_node_note(&p.id, "dir_a/spec.md", "重要说明".into()).unwrap();
    store.set_node_alias(&p.id, "dir_a/spec.md", "规格文档".into()).unwrap();
    store
        .mark_version_final(&p.id, "dir_a::spec.md", "dir_a/spec_v1.md")
        .unwrap();

    assert!(root.join("dir_a/spec.md").is_file());
    let updated = store.get_project(&p.id).unwrap();
    assert_eq!(
        updated.node_parent_overrides.get("dir_a").map(String::as_str),
        Some("dir_b")
    );
    assert_eq!(
        updated.node_notes.get("dir_a/spec.md").map(String::as_str),
        Some("重要说明")
    );
    assert_eq!(
        updated.node_aliases.get("dir_a/spec.md").map(String::as_str),
        Some("规格文档")
    );
    assert_eq!(
        updated
            .version_finals
            .get("dir_a::spec.md")
            .map(String::as_str),
        Some("dir_a/spec_v1.md")
    );

    let _ = fs::remove_dir_all(&tmp_dir);
}

#[test]
fn todo_handoff_package_attaches_mechanical_context_and_context_roundtrips() {
    let tmp_dir = std::env::temp_dir().join(format!("ambervein_handoff_{}", Uuid::new_v4()));
    let root = tmp_dir.join("repo");
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/engine.rs"), "pub fn run() {}").unwrap();

    let store_path = tmp_dir.join("ambervein_store.json");
    let store = ProjectStore::open(&store_path).unwrap();
    let p = store
        .create_project(
            "HandoffDemo".into(),
            root.to_string_lossy().into(),
            "software_dev".into(),
            String::new(),
        )
        .unwrap();
    let stage_id = p.stages[0].id.clone();
    store
        .set_node_alias(&p.id, "src/engine.rs", "核心引擎".into())
        .unwrap();
    store
        .set_node_note(&p.id, "src/engine.rs", "禁止阻塞主线程".into())
        .unwrap();
    store
        .add_review(
            &p.id,
            "引擎初审".into(),
            Some(stage_id.clone()),
            Some("src/engine.rs".into()),
            vec!["QA".into()],
            "通过".into(),
            ReviewDecision::Approved,
            ReviewLifecycle::Final,
            Some("架构".into()),
            vec![],
            None,
        )
        .unwrap();

    let todo = store
        .add_todo(
            &p.id,
            "实现断点续接".into(),
            Some("src/engine.rs".into()),
            Some(stage_id.clone()),
            TodoPriority::High,
            "AI".into(),
            None,
            None,
            vec!["handoff".into()],
            Some("共识：低Token\n不做：拉整库\n断点：待补前端按钮".into()),
            None,
            None,
            None,
        )
        .unwrap();
    assert_eq!(
        todo.context.as_deref(),
        Some("共识：低Token\n不做：拉整库\n断点：待补前端按钮")
    );

    let pkg = store.get_todo_handoff(&p.id, &todo.id).unwrap();
    assert_eq!(pkg.node_alias.as_deref(), Some("核心引擎"));
    assert_eq!(pkg.node_note.as_deref(), Some("禁止阻塞主线程"));
    assert_eq!(pkg.stage.as_ref().map(|s| s.id.as_str()), Some(stage_id.as_str()));
    assert_eq!(pkg.recent_reviews.len(), 1);
    assert!(pkg.resume_prompt.contains(&todo.id));
    assert!(pkg.resume_prompt.contains("断点：待补前端按钮"));

    // Clear context via update_todo(Some(None))
    let cleared = store
        .update_todo(&p.id, &todo.id, None, None, None, None, None, None, None, None, Some(None), None, None, None, None)
        .unwrap();
    assert!(cleared.context.is_none());

    let _ = fs::remove_dir_all(&tmp_dir);
}

#[test]
fn todo_commit_hash_bind_clear_and_auto_capture_on_done() {
    let tmp_dir = std::env::temp_dir().join(format!("ambervein_todo_git_{}", Uuid::new_v4()));
    let repo = tmp_dir.join("repo");
    fs::create_dir_all(&repo).unwrap();

    let run_git = |args: &[&str]| {
        crate::git_ops::test_run_git_helper(&repo, args);
    };
    run_git(&["init", "-q"]);
    run_git(&["config", "user.email", "test@example.com"]);
    run_git(&["config", "user.name", "Tester"]);
    fs::write(repo.join("README.md"), "# hello\n").unwrap();
    run_git(&["add", "."]);
    run_git(&["commit", "-q", "-m", "initial commit"]);

    let head = crate::git_ops::read_head_commit_hash(&repo).expect("HEAD hash");
    let store_path = tmp_dir.join("ambervein_store.json");
    let store = ProjectStore::open(&store_path).unwrap();
    let p = store
        .create_project("TodoGitDemo".into(), repo.to_string_lossy().into(), "software_dev".into(), String::new())
        .unwrap();

    // 1. Explicit bind on add_todo + invalid hash rejection
    assert!(store
        .add_todo(&p.id, "Bad Hash".into(), None, None, TodoPriority::Low, "AI".into(), None, None, vec![], None, Some("not-a-hash!".into()), None, None)
        .is_err());

    let derived = store
        .add_todo(&p.id, "Derived from commit".into(), None, None, TodoPriority::Medium, "AI".into(), None, None, vec![], None, Some(head.clone()), None, None)
        .unwrap();
    assert_eq!(derived.commit_hash.as_deref(), Some(head.as_str()));

    // 2. Explicit clear via update_todo
    let unlinked = store
        .update_todo(&p.id, &derived.id, None, None, None, None, None, None, None, None, None, Some(None), None, None, None)
        .unwrap();
    assert!(unlinked.commit_hash.is_none());

    // 3. Auto-capture HEAD when transitioning to Review with empty commit_hash
    let auto_review = store
        .update_todo(&p.id, &derived.id, None, None, Some(TodoStatus::Review), None, None, None, None, None, None, None, None, None, None)
        .unwrap();
    assert_eq!(auto_review.commit_hash.as_deref(), Some(head.as_str()));

    // 4. Clear again and auto-capture HEAD when transitioning to Done with empty commit_hash
    let unlinked_again = store
        .update_todo(&p.id, &derived.id, None, None, Some(TodoStatus::InProgress), None, None, None, None, None, None, Some(None), None, None, None)
        .unwrap();
    assert!(unlinked_again.commit_hash.is_none());

    let auto_done = store
        .update_todo(&p.id, &derived.id, None, None, Some(TodoStatus::Done), None, None, None, None, None, None, None, None, None, None)
        .unwrap();
    assert_eq!(auto_done.commit_hash.as_deref(), Some(head.as_str()));

    let _ = fs::remove_dir_all(&tmp_dir);
}

#[test]
fn reorder_children_natural_sort_sparse_override_and_lock_guard() {
    let tmp_dir = std::env::temp_dir().join(format!("ambervein_reorder_{}", Uuid::new_v4()));
    let proj_root = tmp_dir.join("repo");
    fs::create_dir_all(proj_root.join("dir_a")).unwrap();
    fs::create_dir_all(proj_root.join("dir_b")).unwrap();
    fs::write(proj_root.join("doc_2.md"), "v2").unwrap();
    fs::write(proj_root.join("doc_10.md"), "v10").unwrap();
    fs::write(proj_root.join("doc_1.md"), "v1").unwrap();

    let store_path = tmp_dir.join("ambervein_store.json");
    let store = ProjectStore::open(&store_path).unwrap();
    let p = store
        .create_project(
            "ReorderDemo".into(),
            proj_root.to_string_lossy().into(),
            "software_dev".into(),
            String::new(),
        )
        .unwrap();

    // 1. Default order: folders first, then natural alphanumeric order (doc_1, doc_2, doc_10)
    let scanned_default = crate::scanner::scan_project_tree(&store.get_project(&p.id).unwrap(), 4).unwrap();
    let default_ids: Vec<&str> = scanned_default.root.children.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(default_ids, vec!["dir_a", "dir_b", "doc_1.md", "doc_2.md", "doc_10.md"]);

    // 2. Sparse custom order: explicitly place doc_10.md first, dir_b second; missing/deleted paths ignored, unlisted siblings keep default order
    let saved = store
        .reorder_children(
            &p.id,
            "",
            vec![
                "doc_10.md".into(),
                "ghost_deleted.md".into(),
                "dir_b".into(),
                "doc_10.md".into(), // duplicate deduped
            ],
            ChangeActor::Human,
        )
        .unwrap();
    assert_eq!(saved, vec!["doc_10.md", "ghost_deleted.md", "dir_b"]);

    let scanned_custom = crate::scanner::scan_project_tree(&store.get_project(&p.id).unwrap(), 4).unwrap();
    let custom_ids: Vec<&str> = scanned_custom.root.children.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(custom_ids, vec!["doc_10.md", "dir_b", "dir_a", "doc_1.md", "doc_2.md"]);

    // 3. Agent can reorder logical canvas children freely (human_locked_nodes retired in Schema v3)
    store
        .move_node_logical(&p.id, "doc_2.md", "dir_a", ChangeActor::Human, None)
        .unwrap();
    let agent_ok = store
        .reorder_children(
            &p.id,
            "dir_a",
            vec!["doc_2.md".into()],
            ChangeActor::Agent,
        )
        .unwrap();
    assert_eq!(agent_ok, vec!["doc_2.md"]);

    // 4. Empty list resets to default order
    let cleared = store
        .reorder_children(&p.id, "", vec![], ChangeActor::Human)
        .unwrap();
    assert!(cleared.is_empty());
    assert!(!store.get_project(&p.id).unwrap().node_orders.contains_key(""));

    let _ = fs::remove_dir_all(&tmp_dir);
}

#[test]
fn special_nodes_and_converge_links_roundtrip() {
    let tmp_dir = std::env::temp_dir().join(format!("av_special_nodes_{}", Uuid::new_v4()));
    fs::create_dir_all(tmp_dir.join("mod_a")).unwrap();
    fs::write(tmp_dir.join("mod_a/a.txt"), "hello").unwrap();

    let store_path = tmp_dir.join("store.json");
    let store = ProjectStore::open(store_path).unwrap();
    let p = store
        .create_project(
            "SpecialNodes".to_string(),
            tmp_dir.to_string_lossy().to_string(),
            "generic".to_string(),
            String::new(),
        )
        .unwrap();

    let c1 = store
        .add_canvas_node(
            &p.id,
            "",
            "milestone_alpha",
            Some("Alpha 里程碑".to_string()),
            false,
            Some(NodeRole::Converge),
            ChangeActor::Human,
        )
        .unwrap();

    let c2 = store
        .add_canvas_node(
            &p.id,
            "",
            "milestone_beta",
            Some("Beta 发版".to_string()),
            false,
            Some(NodeRole::Converge),
            ChangeActor::Human,
        )
        .unwrap();
    // Chaining converge nodes is allowed, but cycles are rejected
    let chain_lnk = store
        .add_node_link(
            &p.id,
            &c1.id,
            &c2.id,
            "前提".to_string(),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();
    assert_eq!(chain_lnk.kind, Some(LinkKind::Converge));
    assert!(store
        .add_node_link(
            &p.id,
            &c2.id,
            &c1.id,
            "回环".to_string(),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .is_err());
    let blk = store
        .add_canvas_node(
            &p.id,
            "mod_a",
            "auth_blocker",
            Some("鉴权接口未定".to_string()),
            false,
            Some(NodeRole::Blocker),
            ChangeActor::Human,
        )
        .unwrap();

    assert_eq!(c1.role, Some(NodeRole::Converge));
    assert_eq!(blk.role, Some(NodeRole::Blocker));

    // Link to converge node auto-detects LinkKind::Converge
    let link = store
        .add_node_link(
            &p.id,
            "mod_a",
            &c1.id,
            "交付".to_string(),
            None,
            None,
            None,
            None,
            None,
            None,
            Some(true),
        )
        .unwrap();
    assert_eq!(link.kind, Some(LinkKind::Converge));
    assert_eq!(link.flow_state, None);
    assert_eq!(link.sync_watch, Some(true));

    // Reroute to c2 and override flow_state + mute sync_watch, then clear both overrides
    let rerouted = store
        .update_node_link(
            &p.id,
            &link.id,
            None,
            None,
            None,
            None,
            None,
            false,
            None,
            Some(c2.id.clone()),
            None,
            Some(Some(ConvergeLineState::Blocked)),
            Some(Some(false)),
        )
        .unwrap();
    assert_eq!(rerouted.to_path, c2.id);
    assert_eq!(rerouted.flow_state, Some(ConvergeLineState::Blocked));
    assert_eq!(rerouted.sync_watch, Some(false));

    let cleared = store
        .update_node_link(
            &p.id,
            &link.id,
            None,
            None,
            None,
            None,
            None,
            false,
            None,
            None,
            None,
            Some(None),
            Some(None),
        )
        .unwrap();
    assert_eq!(cleared.flow_state, None);
    assert_eq!(cleared.sync_watch, None);

    // Toggle blocker back to normal
    store.set_node_role(&p.id, &blk.id, None).unwrap();
    let scanned = crate::scanner::scan_project_tree(&store.get_project(&p.id).unwrap(), 4).unwrap();
    let c1_node = scanned.root.children.iter().find(|n| n.id == c1.id).unwrap();
    assert_eq!(c1_node.node_role, Some(NodeRole::Converge));
    let mod_a = scanned.root.children.iter().find(|n| n.id == "mod_a").unwrap();
    let blk_node = mod_a.children.iter().find(|n| n.id == blk.id).unwrap();
    assert_eq!(blk_node.node_role, None);

    let _ = fs::remove_dir_all(&tmp_dir);
}

#[test]
fn arch_guardrails_crud_locking_staleness_git_sync_and_todo_handoff() {
    let tmp_dir = std::env::temp_dir().join(format!("ambervein_guardrails_{}", Uuid::new_v4()));
    let proj_dir = tmp_dir.join("repo");
    fs::create_dir_all(proj_dir.join("web/src/utils")).unwrap();
    fs::create_dir_all(proj_dir.join("games/01_dice")).unwrap();
    fs::write(
        proj_dir.join("web/src/utils/linkRouting.ts"),
        "export function buildLinkCurve() { return ''; }\n",
    )
    .unwrap();
    fs::write(
        proj_dir.join("games/01_dice/engine.js"),
        "function previewStrike() { return 0; }\n",
    )
    .unwrap();

    let store_path = tmp_dir.join("store.json");
    let store = ProjectStore::open(&store_path).unwrap();
    let p = store
        .create_project(
            "GuardrailDemo".to_string(),
            proj_dir.to_string_lossy().to_string(),
            "software_dev".to_string(),
            "".to_string(),
        )
        .unwrap();

    // Enable Git-native sync to verify `.ambervein/guardrails.json` round-trip
    store.set_git_sync(&p.id, true).unwrap();

    let (g1, warn1) = store
        .add_guardrail(
            &p.id,
            AddGuardrailInput {
                title: "画布统一避障连线".to_string(),
                why_it_matters: "手写贝塞尔会穿卡片".to_string(),
                path: "web/src/utils/linkRouting.ts".to_string(),
                symbols: vec!["buildLinkCurve".to_string(), " buildLinkCurve ".to_string()],
                scope: None,
                when_to_use: "画布连线".to_string(),
                anti_pattern: "禁手写SVG贝塞尔".to_string(),
                forbidden_patterns: vec![],
                supersedes: vec![],
            },
            ChangeActor::Agent,
        )
        .unwrap();
    assert!(warn1.is_none());
    assert_eq!(g1.origin, GuardrailOrigin::AiDiscovered);
    assert_eq!(g1.symbols, vec!["buildLinkCurve"]);
    assert!(proj_dir.join(".ambervein/guardrails.json").is_file());

    let (g2, _) = store
        .add_guardrail(
            &p.id,
            AddGuardrailInput {
                title: "骰子预览真源".to_string(),
                why_it_matters: "预览与结算不一致".to_string(),
                path: "games/01_dice/engine.js".to_string(),
                symbols: vec!["previewStrike".to_string()],
                scope: Some("games/01_dice".to_string()),
                when_to_use: "伤害计算".to_string(),
                anti_pattern: "禁在strike另写公式".to_string(),
                forbidden_patterns: vec![],
                supersedes: vec![],
            },
            ChangeActor::Human,
        )
        .unwrap();
    assert_eq!(g2.origin, GuardrailOrigin::HumanLocked);

    // Agent cannot mutate or delete human_locked guardrail, nor unlock it
    assert!(store
        .update_guardrail(
            &p.id,
            &g2.id,
            UpdateGuardrailInput {
                title: Some("tampered".to_string()),
                ..Default::default()
            },
            ChangeActor::Agent,
        )
        .is_err());
    assert!(store.delete_guardrail(&p.id, &g2.id, ChangeActor::Agent).is_err());
    assert!(store
        .set_guardrail_origin(&p.id, &g2.id, GuardrailOrigin::AiDiscovered, ChangeActor::Agent)
        .is_err());

    // Scoped get_todo on web/src/utils/linkRouting.ts gets global g1, NOT games/01_dice g2
    let long_ctx = "共识：".to_string() + &"很长的方案说明".repeat(80);
    let td = store
        .add_todo(
            &p.id,
            "优化画布连线".to_string(),
            Some("web/src/utils/linkRouting.ts".to_string()),
            None,
            TodoPriority::High,
            "AI".to_string(),
            None,
            None,
            vec![],
            Some(long_ctx.clone()),
            None,
            None,
            None,
        )
        .unwrap();
    let pkg = store.get_todo_handoff(&p.id, &td.id).unwrap();
    assert_eq!(pkg.guardrails_total, 2);
    assert_eq!(pkg.guardrails_stale, 0);
    let card = pkg.guardrails_card.as_deref().unwrap();
    assert!(card.contains("buildLinkCurve"));
    assert!(!card.contains("previewStrike"));
    assert!(card.contains("另有 1 条其他作用域护栏"));
    // Long context is truncated in resume_prompt while kept full in todo.context
    assert_eq!(pkg.todo.context.as_deref(), Some(long_ctx.as_str()));
    assert!(pkg.resume_prompt.len() < long_ctx.len());

    // Rename symbol on disk -> zero-token freshness check detects [STALE] immediately
    fs::write(
        proj_dir.join("web/src/utils/linkRouting.ts"),
        "export function buildLinkCurveV2() { return ''; }\n",
    )
    .unwrap();
    let eval = store.list_guardrails(&p.id, None, None).unwrap();
    assert_eq!(eval.stale_count, 1);
    assert!(eval.card_markdown.contains("[STALE: 缺失符号: buildLinkCurve]"));

    // Reopen store from disk -> `.ambervein/guardrails.json` restores both guardrails intact
    let store2 = ProjectStore::open(&store_path).unwrap();
    let reloaded = store2.get_project(&p.id).unwrap();
    assert_eq!(reloaded.arch_guardrails.len(), 2);

    // Human can unlock and delete g2
    store2
        .set_guardrail_origin(&p.id, &g2.id, GuardrailOrigin::AiDiscovered, ChangeActor::Human)
        .unwrap();
    store2.delete_guardrail(&p.id, &g2.id, ChangeActor::Agent).unwrap();
    assert_eq!(store2.get_project(&p.id).unwrap().arch_guardrails.len(), 1);
    assert_eq!(store2.get_project(&p.id).unwrap().guardrail_changelog.len(), 1);

    let _ = fs::remove_dir_all(&tmp_dir);
}

#[test]
fn guardrails_semantic_retire_unlock_free_purge_and_changelog_roundtrip() {
    let tmp_dir =
        std::env::temp_dir().join(format!("ambervein_gr_retire_{}", Uuid::new_v4()));
    let proj_dir = tmp_dir.join("repo");
    fs::create_dir_all(proj_dir.join("src")).unwrap();
    fs::write(proj_dir.join("src/legacy.rs"), "pub fn stable_shell() {}\n").unwrap();
    fs::write(proj_dir.join("src/v2.rs"), "pub fn new_engine() {}\n").unwrap();

    let store_path = tmp_dir.join("store.json");
    let store = ProjectStore::open(&store_path).unwrap();
    let p = store
        .create_project(
            "RetireDemo".to_string(),
            proj_dir.to_string_lossy().to_string(),
            "software_dev".to_string(),
            "".to_string(),
        )
        .unwrap();
    store.set_git_sync(&p.id, true).unwrap();

    // 1. Human creates a human_locked guardrail whose file & symbol stay physically Fresh
    let (g_locked_shell, _) = store
        .add_guardrail(
            &p.id,
            AddGuardrailInput {
                title: "旧同步引擎".to_string(),
                why_it_matters: "旧版并发写会丢数据".to_string(),
                path: "src/legacy.rs".to_string(),
                symbols: vec!["stable_shell".to_string()],
                scope: None,
                when_to_use: "持久化".to_string(),
                anti_pattern: "禁直接fs写".to_string(),
                forbidden_patterns: vec![],
                supersedes: vec![],
            },
            ChangeActor::Human,
        )
        .unwrap();

    // 2. Human creates another locked guardrail that will become physically STALE
    let (g_locked_stale, _) = store
        .add_guardrail(
            &p.id,
            AddGuardrailInput {
                title: "已删模块".to_string(),
                why_it_matters: "旧模块".to_string(),
                path: "src/missing.rs".to_string(),
                symbols: vec!["gone".to_string()],
                scope: None,
                when_to_use: "旧路径".to_string(),
                anti_pattern: "禁复用旧路径".to_string(),
                forbidden_patterns: vec![],
                supersedes: vec![],
            },
            ChangeActor::Human,
        )
        .unwrap();

    // 3. AI registers new guardrail superseding the old locked shell
    let (g_new, _) = store
        .add_guardrail(
            &p.id,
            AddGuardrailInput {
                title: "V2 统一引擎".to_string(),
                why_it_matters: "绕过会破坏事务".to_string(),
                path: "src/v2.rs".to_string(),
                symbols: vec!["new_engine".to_string()],
                scope: None,
                when_to_use: "新版持久化".to_string(),
                anti_pattern: "禁调legacy".to_string(),
                forbidden_patterns: vec![],
                supersedes: vec![g_locked_shell.id.clone()],
            },
            ChangeActor::Agent,
        )
        .unwrap();
    assert_eq!(g_new.supersedes, vec![g_locked_shell.id.clone()]);

    // 4. Evaluation reports physical STALE (1) => expired_count = 1
    let eval = store.list_guardrails(&p.id, None, None).unwrap();
    assert_eq!(eval.stale_count, 1);
    assert_eq!(eval.expired_count, 1);

    // 5. Agent MUST NOT batch-purge or delete human_locked rules
    assert!(store.purge_stale_guardrails(&p.id, ChangeActor::Agent).is_err());
    assert!(store
        .delete_guardrail(&p.id, &g_locked_shell.id, ChangeActor::Agent)
        .is_err());

    // 6. Human executes unlock-free batch purge: physical stale locked guardrail vanishes & logs cleanly;
    // fresh locked guardrail remains untouched until explicitly deleted by human.
    let purged = store.purge_stale_guardrails(&p.id, ChangeActor::Human).unwrap();
    assert_eq!(purged.purged_count, 1);
    assert!(purged.purged_ids.contains(&g_locked_stale.id));
    assert_eq!(purged.changelog_entries.len(), 1);

    // 7. Reload from `.ambervein/guardrails.json` -> g_locked_shell + g_new + 1 changelog entry persist intact
    let store2 = ProjectStore::open(&store_path).unwrap();
    let eval2 = store2.list_guardrails(&p.id, None, None).unwrap();
    assert_eq!(eval2.total_count, 2);
    assert!(eval2.items.iter().any(|i| i.guardrail.id == g_new.id));
    assert!(eval2.items.iter().any(|i| i.guardrail.id == g_locked_shell.id));
    assert_eq!(eval2.changelog.len(), 1);
    assert_eq!(eval2.changelog[0].id, g_locked_stale.id);
    assert_eq!(eval2.changelog[0].action, GuardrailRetireKind::Removed);

    let _ = fs::remove_dir_all(&tmp_dir);
}

#[test]
fn ide_sync_opt_in_auto_resync_git_store_roundtrip_and_uninstall() {
    use crate::models::{IdeGitMode, IdeSyncTarget};

    let tmp_dir = std::env::temp_dir().join(format!("ambervein_ide_store_{}", Uuid::new_v4()));
    let proj_dir = tmp_dir.join("repo");
    fs::create_dir_all(proj_dir.join("src")).unwrap();
    fs::create_dir_all(proj_dir.join(".git/info")).unwrap();
    fs::write(proj_dir.join("src/engine.rs"), "pub fn core_run() {}\n").unwrap();
    fs::write(proj_dir.join("src/extra.rs"), "pub fn helper_run() {}\n").unwrap();

    let store_path = tmp_dir.join("store.json");
    let store = ProjectStore::open(&store_path).unwrap();
    let p = store
        .create_project(
            "IdeSyncDemo".to_string(),
            proj_dir.to_string_lossy().to_string(),
            "software_dev".to_string(),
            "".to_string(),
        )
        .unwrap();
    store.set_git_sync(&p.id, true).unwrap();

    let (g1, _) = store
        .add_guardrail(
            &p.id,
            AddGuardrailInput {
                title: "核心引擎入口".to_string(),
                why_it_matters: "绕过会破坏事务".to_string(),
                path: "src/engine.rs".to_string(),
                symbols: vec!["core_run".to_string()],
                scope: None,
                when_to_use: "核心调度".to_string(),
                anti_pattern: "禁直接裸跑".to_string(),
                forbidden_patterns: vec![],
                supersedes: vec![],
            },
            ChangeActor::Human,
        )
        .unwrap();
    // Default disabled -> zero disk writes!
    assert!(!proj_dir.join("CLAUDE.md").exists());

    // Agent cannot authorize IDE disk writes
    let cfg = IdeSyncConfig {
        enabled: true,
        targets: vec![IdeSyncTarget::ClaudeMd, IdeSyncTarget::AgentsRules],
        include_pending: false,
        include_logic_map: true,
        git_mode: IdeGitMode::LocalExclude,
        last_synced_at: None,
        last_fingerprint: None,
    };
    assert!(store
        .sync_ide_guardrails(&p.id, Some(cfg.clone()), ChangeActor::Agent)
        .is_err());

    // Human explicitly enables & syncs
    let synced = store
        .sync_ide_guardrails(&p.id, Some(cfg), ChangeActor::Human)
        .unwrap();
    assert_eq!(synced.compiled_guardrail_count, 1);
    assert!(proj_dir.join("CLAUDE.md").is_file());
    assert!(proj_dir.join(".agents/rules/ambervein-guardrails.md").is_file());

    // Reload from `.ambervein/guardrails.json` -> ide_sync config persists
    let store2 = ProjectStore::open(&store_path).unwrap();
    let reloaded = store2.get_project(&p.id).unwrap();
    assert!(reloaded.ide_sync.enabled);
    assert_eq!(reloaded.ide_sync.targets.len(), 2);

    // AI adds a pending guardrail -> excluded by default, then Human locks it -> auto-resync updates CLAUDE.md
    let (g2, _) = store2
        .add_guardrail(
            &p.id,
            AddGuardrailInput {
                title: "辅助防线".to_string(),
                why_it_matters: "不能省略".to_string(),
                path: "src/extra.rs".to_string(),
                symbols: vec!["helper_run".to_string()],
                scope: Some("src".to_string()),
                when_to_use: "扩展".to_string(),
                anti_pattern: "禁手写重复逻辑".to_string(),
                forbidden_patterns: vec![],
                supersedes: vec![],
            },
            ChangeActor::Agent,
        )
        .unwrap();
    assert!(!fs::read_to_string(proj_dir.join("CLAUDE.md"))
        .unwrap()
        .contains("helper_run"));

    store2
        .set_guardrail_origin(&p.id, &g2.id, GuardrailOrigin::HumanLocked, ChangeActor::Human)
        .unwrap();
    assert!(fs::read_to_string(proj_dir.join("CLAUDE.md"))
        .unwrap()
        .contains("helper_run"));
    assert!(fs::read_to_string(proj_dir.join("CLAUDE.md"))
        .unwrap()
        .contains(&g1.path));

    // Agent cannot uninstall; Human uninstalls cleanly with zero residue
    assert!(store2
        .uninstall_ide_guardrails(&p.id, ChangeActor::Agent)
        .is_err());
    let uninst = store2
        .uninstall_ide_guardrails(&p.id, ChangeActor::Human)
        .unwrap();
    assert!(!proj_dir.join("CLAUDE.md").exists());
    assert!(!proj_dir.join(".agents/rules/ambervein-guardrails.md").exists());
    assert!(uninst.git_exclude_cleaned);
    assert!(!store2.get_project(&p.id).unwrap().ide_sync.enabled);

    let _ = fs::remove_dir_all(&tmp_dir);
}

#[test]
fn plan_lifecycle_todo_binding_handoff_inlining_and_git_store_roundtrip() {
    let tmp_dir = std::env::temp_dir().join(format!("ambervein_plan_bplus_{}", Uuid::new_v4()));
    let repo = tmp_dir.join("repo");
    fs::create_dir_all(&repo).unwrap();

    let store_path = tmp_dir.join("ambervein_store.json");
    let store = ProjectStore::open(&store_path).unwrap();
    let p = store
        .create_project(
            "PlanLifecycleDemo".into(),
            repo.to_string_lossy().into(),
            "software_dev".into(),
            String::new(),
        )
        .unwrap();
    store.set_git_sync(&p.id, true).unwrap();
    let stage_id = p.stages[0].id.clone();

    // 1. Create a living plan (`lifecycle = Plan`) -> does not auto-attach unrelated HEAD
    let plan = store
        .add_review(
            &p.id,
            "路线 B+ 完整设计定稿".into(),
            Some(stage_id.clone()),
            Some("README.md".into()),
            vec!["Tech Lead".into(), "AI".into()],
            "### 最终解决方案\n完整无损设计正文".into(),
            ReviewDecision::Approved,
            ReviewLifecycle::Plan,
            Some("架构设计".into()),
            vec!["plan".into()],
            None,
        )
        .unwrap();
    assert_eq!(plan.lifecycle, ReviewLifecycle::Plan);
    assert!(plan.commit_hash.is_none());

    // 2. Invalid review_id is rejected on add_todo and update_todo
    assert!(store
        .add_todo(
            &p.id,
            "Bad Link".into(),
            None,
            Some(stage_id.clone()),
            TodoPriority::Low,
            "AI".into(),
            None,
            None,
            vec![],
            None,
            None,
            Some("rev-nonexistent".into()),
            None,
        )
        .is_err());

    // 3. Bind valid plan id to todo
    let todo = store
        .add_todo(
            &p.id,
            "实现路线 B+".into(),
            Some("README.md".into()),
            Some(stage_id.clone()),
            TodoPriority::High,
            "AI".into(),
            None,
            None,
            vec![],
            Some("共识：详见活方案\n不做：插大夹层\n断点：待开工".into()),
            None,
            Some(plan.id.clone()),
            None,
        )
        .unwrap();
    assert_eq!(todo.review_id.as_deref(), Some(plan.id.as_str()));

    // Add 4 newer finalized reviews in the same stage -> bound plan must STILL be inlined by get_todo_handoff
    for i in 0..4 {
        store
            .add_review(
                &p.id,
                format!("后续评审 {}", i),
                Some(stage_id.clone()),
                None,
                vec!["AI".into()],
                format!("结论 {}", i),
                ReviewDecision::Approved,
                ReviewLifecycle::Final,
                None,
                vec![],
                None,
            )
            .unwrap();
    }

    let pkg = store.get_todo_handoff(&p.id, &todo.id).unwrap();
    let linked = pkg.linked_review.as_ref().expect("linked_review must be inlined");
    assert_eq!(linked.id, plan.id);
    assert_eq!(linked.lifecycle, ReviewLifecycle::Plan);
    assert!(linked.conclusion.contains("完整无损设计正文"));
    assert!(pkg.recent_reviews.iter().all(|r| r.id != plan.id));
    assert!(pkg.resume_prompt.contains(&plan.id));

    // 4. Marking todo Done must NOT silently auto-promote Plan -> Final
    store
        .update_todo(
            &p.id,
            &todo.id,
            None,
            None,
            Some(TodoStatus::Done),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();
    let still_plan = store
        .get_project(&p.id)
        .unwrap()
        .reviews
        .into_iter()
        .find(|r| r.id == plan.id)
        .unwrap();
    assert_eq!(still_plan.lifecycle, ReviewLifecycle::Plan);

    // 5. Explicit promotion Plan -> Final updates lifecycle & updated_at
    let promoted = store
        .update_review_meta(
            &p.id,
            &plan.id,
            None,
            None,
            None,
            None,
            Some("### 最终解决方案\n已落地并通过测试".into()),
            Some(ReviewDecision::Approved),
            Some(ReviewLifecycle::Final),
        )
        .unwrap();
    assert_eq!(promoted.lifecycle, ReviewLifecycle::Final);
    assert!(promoted.updated_at.is_some());

    // 6. Git-native `.ambervein/` round-trip restores both `review_id` and `lifecycle`
    let store2 = ProjectStore::open(&store_path).unwrap();
    let reloaded = store2.get_project(&p.id).unwrap();
    let reloaded_todo = reloaded.todos.iter().find(|t| t.id == todo.id).unwrap();
    assert_eq!(reloaded_todo.review_id.as_deref(), Some(plan.id.as_str()));
    let reloaded_rev = reloaded.reviews.iter().find(|r| r.id == plan.id).unwrap();
    assert_eq!(reloaded_rev.lifecycle, ReviewLifecycle::Final);

    // 7. Legacy JSON without `lifecycle` defaults to `Final`
    let legacy_rev: ReviewRecord = serde_json::from_str(
        r#"{"id":"rev-legacy","stage_id":null,"node_path":null,"title":"Old","participants":[],"conclusion":"ok","decision":"approved","created_at":"2026-01-01T00:00:00Z"}"#,
    )
    .unwrap();
    assert_eq!(legacy_rev.lifecycle, ReviewLifecycle::Final);

    let _ = fs::remove_dir_all(&tmp_dir);
}

#[test]
fn mission_board_legacy_deserialization_and_git_store_roundtrip() {
    let legacy_todo: TodoItem = serde_json::from_str(
        r#"{"id":"todo-old","title":"Legacy","node_path":null,"stage_id":null,"status":"todo","priority":"medium","assignee":"Dev","start_date":null,"due_date":null,"tags":[],"created_at":"2026-01-01T00:00:00Z","updated_at":"2026-01-01T00:00:00Z"}"#,
    )
    .unwrap();
    assert_eq!(legacy_todo.dispatch_mode, None);
    assert_eq!(legacy_todo.claimed_by, None);
    assert_eq!(legacy_todo.claimed_at, None);
    assert_eq!(legacy_todo.worktree_branch, None);

    let tmp_dir = std::env::temp_dir().join(format!("ambervein_mission_rt_{}", Uuid::new_v4()));
    let repo = tmp_dir.join("repo");
    fs::create_dir_all(&repo).unwrap();
    let store_path = tmp_dir.join("store.json");
    let store = ProjectStore::open(&store_path).unwrap();
    let p = store
        .create_project(
            "MissionRoundtrip".into(),
            repo.to_string_lossy().into(),
            "software_dev".into(),
            String::new(),
        )
        .unwrap();
    store.set_git_sync(&p.id, true).unwrap();

    let manual_td = store
        .add_todo(
            &p.id,
            "Manual Task".into(),
            None,
            None,
            TodoPriority::Low,
            "Dev".into(),
            None,
            None,
            vec![],
            None,
            None,
            None,
            Some(TodoDispatchMode::Manual),
        )
        .unwrap();
    assert_eq!(manual_td.dispatch_mode, None);

    let open_td = store
        .add_todo(
            &p.id,
            "Open AI Task".into(),
            Some("src/core".into()),
            None,
            TodoPriority::High,
            "AI".into(),
            None,
            None,
            vec!["backend".into()],
            Some("共识：CAS\n不做：轮询\n断点：待认领".into()),
            None,
            None,
            Some(TodoDispatchMode::OpenForAi),
        )
        .unwrap();
    assert_eq!(open_td.dispatch_mode, Some(TodoDispatchMode::OpenForAi));

    let claimed = store
        .claim_todo(
            &p.id,
            ClaimTodoInput {
                todo_id: Some(open_td.id.clone()),
                agent_label: "ClaudeCode".into(),
                worktree_branch: Some("feat/mission".into()),
                tag: None,
                allow_path_conflict: false,
                force: false,
            },
        )
        .unwrap();
    assert!(claimed.claimed);
    assert_eq!(claimed.todo.claimed_by.as_deref(), Some("ClaudeCode"));
    assert!(claimed.todo.claimed_at.is_some());
    assert_eq!(claimed.todo.worktree_branch.as_deref(), Some("feat/mission"));

    // Verify `.ambervein/todos.json` omits dispatch_mode for Manual and preserves all 4 fields for claimed item
    let todos_raw = fs::read_to_string(repo.join(".ambervein/todos.json")).unwrap();
    let arr: Vec<serde_json::Value> = serde_json::from_str(&todos_raw).unwrap();
    let manual_json = arr.iter().find(|v| v["id"] == manual_td.id).unwrap();
    assert!(manual_json.get("dispatch_mode").is_none());
    assert!(manual_json.get("claimed_by").is_none());
    let open_json = arr.iter().find(|v| v["id"] == open_td.id).unwrap();
    assert_eq!(open_json["dispatch_mode"], "open_for_ai");
    assert_eq!(open_json["claimed_by"], "ClaudeCode");
    assert!(open_json["claimed_at"].is_string());
    assert_eq!(open_json["worktree_branch"], "feat/mission");

    // Reload fresh store from `.ambervein/`
    let store2 = ProjectStore::open(&store_path).unwrap();
    let reloaded = store2.get_project(&p.id).unwrap();
    let rt_todo = reloaded.todos.iter().find(|t| t.id == open_td.id).unwrap();
    assert_eq!(rt_todo.dispatch_mode, Some(TodoDispatchMode::OpenForAi));
    assert_eq!(rt_todo.claimed_by.as_deref(), Some("ClaudeCode"));
    assert_eq!(rt_todo.worktree_branch.as_deref(), Some("feat/mission"));

    let _ = fs::remove_dir_all(&tmp_dir);
}

#[test]
fn concurrent_claim_todo_cas_race_allows_exactly_one_winner() {
    let tmp_dir = std::env::temp_dir().join(format!("ambervein_cas_race_{}", Uuid::new_v4()));
    let repo = tmp_dir.join("repo");
    fs::create_dir_all(&repo).unwrap();
    let store_path = tmp_dir.join("store.json");

    let seed = ProjectStore::open(&store_path).unwrap();
    let p = seed
        .create_project(
            "CasRace".into(),
            repo.to_string_lossy().into(),
            "software_dev".into(),
            String::new(),
        )
        .unwrap();
    let todo = seed
        .add_todo(
            &p.id,
            "Hot Contested Task".into(),
            Some("crates/core/src/store.rs".into()),
            None,
            TodoPriority::Urgent,
            "AI".into(),
            None,
            None,
            vec![],
            None,
            None,
            None,
            Some(TodoDispatchMode::OpenForAi),
        )
        .unwrap();

    const WORKERS: usize = 8;
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(WORKERS));
    let mut handles = Vec::new();
    for idx in 0..WORKERS {
        let sp = store_path.clone();
        let pid = p.id.clone();
        let tid = todo.id.clone();
        let b = std::sync::Arc::clone(&barrier);
        handles.push(std::thread::spawn(move || {
            let s = ProjectStore::open(&sp).unwrap();
            b.wait();
            s.claim_todo(
                &pid,
                ClaimTodoInput {
                    todo_id: Some(tid),
                    agent_label: format!("Agent-{}", idx),
                    worktree_branch: Some(format!("worktree-{}", idx)),
                    tag: None,
                    allow_path_conflict: false,
                    force: false,
                },
            )
        }));
    }

    let mut winners = Vec::new();
    let mut already_claimed = 0usize;
    for h in handles {
        match h.join().expect("thread panicked") {
            Ok(outcome) => winners.push(outcome.todo.claimed_by.unwrap()),
            Err(StoreError::AlreadyClaimed { .. }) => already_claimed += 1,
            Err(other) => panic!("unexpected error in CAS race: {:?}", other),
        }
    }

    assert_eq!(winners.len(), 1, "exactly one worker must win the CAS claim");
    assert_eq!(already_claimed, WORKERS - 1);

    let final_p = seed.get_project(&p.id).unwrap();
    let final_td = final_p.todos.iter().find(|t| t.id == todo.id).unwrap();
    assert_eq!(final_td.status, TodoStatus::InProgress);
    assert_eq!(final_td.claimed_by.as_deref(), Some(winners[0].as_str()));

    let _ = fs::remove_dir_all(&tmp_dir);
}

#[test]
fn mission_board_path_avoidance_sorting_permissions_force_and_release() {
    assert!(paths_overlap("src/core", "src/core"));
    assert!(paths_overlap("src/core", "src/core/store.rs"));
    assert!(paths_overlap("src/core/store.rs", "src/core"));
    assert!(!paths_overlap("src/core", "src/core2"));
    assert!(!paths_overlap("", "src/core"));

    let tmp_dir = std::env::temp_dir().join(format!("ambervein_mission_ops_{}", Uuid::new_v4()));
    let repo = tmp_dir.join("repo");
    fs::create_dir_all(&repo).unwrap();
    let store_path = tmp_dir.join("store.json");
    let store = ProjectStore::open(&store_path).unwrap();
    let p = store
        .create_project(
            "MissionOps".into(),
            repo.to_string_lossy().into(),
            "software_dev".into(),
            String::new(),
        )
        .unwrap();

    // Active in_progress todo occupying `crates/core`
    let active_td = store
        .add_todo(
            &p.id,
            "Occupied Core Work".into(),
            Some("crates/core".into()),
            None,
            TodoPriority::High,
            "Claude".into(),
            None,
            None,
            vec![],
            None,
            None,
            None,
            Some(TodoDispatchMode::OpenForAi),
        )
        .unwrap();
    store
        .claim_todo(
            &p.id,
            ClaimTodoInput {
                todo_id: Some(active_td.id.clone()),
                agent_label: "Claude".into(),
                worktree_branch: Some("feat/core".into()),
                tag: None,
                allow_path_conflict: false,
                force: false,
            },
        )
        .unwrap();

    // Urgent open todo that CONFLICTS with `crates/core`
    let conflict_urgent = store
        .add_todo(
            &p.id,
            "Urgent Core Child".into(),
            Some("crates/core/src/store.rs".into()),
            None,
            TodoPriority::Urgent,
            "AI".into(),
            None,
            None,
            vec!["rust".into()],
            None,
            None,
            None,
            Some(TodoDispatchMode::OpenForAi),
        )
        .unwrap();

    // Medium open todo on non-conflicting `web/src/ui.tsx`
    let safe_open = store
        .add_todo(
            &p.id,
            "Safe UI Work".into(),
            Some("web/src/ui.tsx".into()),
            None,
            TodoPriority::Medium,
            "AI".into(),
            None,
            None,
            vec!["ui".into()],
            Some("共识：不冲突\n不做：大改\n断点：待开工".into()),
            None,
            None,
            Some(TodoDispatchMode::OpenForAi),
        )
        .unwrap();

    // Assigned todo specifically for Codex (case-insensitive match)
    let assigned_codex = store
        .add_todo(
            &p.id,
            "Codex Dedicated".into(),
            Some("web/src/kanban.tsx".into()),
            None,
            TodoPriority::Low,
            "codex".into(),
            None,
            None,
            vec!["ui".into()],
            None,
            None,
            None,
            Some(TodoDispatchMode::AssignedToAi),
        )
        .unwrap();

    // Manual todo must NOT appear in claimable and must reject claim without force
    let manual_td = store
        .add_todo(
            &p.id,
            "Human Only".into(),
            None,
            None,
            TodoPriority::Urgent,
            "Human".into(),
            None,
            None,
            vec![],
            None,
            None,
            None,
            None,
        )
        .unwrap();

    // list_claimable_todos for Codex: assigned_codex first, then safe_open, then conflict_urgent
    let list_codex = store
        .list_claimable_todos(&p.id, Some("Codex"), None, true)
        .unwrap();
    assert_eq!(list_codex.occupied_paths.len(), 1);
    assert_eq!(list_codex.occupied_paths[0].node_path, "crates/core");
    let ids: Vec<&str> = list_codex.claimable.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids, vec![assigned_codex.id.as_str(), safe_open.id.as_str(), conflict_urgent.id.as_str()]);
    assert!(!list_codex.claimable[0].conflict_with_active_path);
    assert!(list_codex.claimable[2].conflict_with_active_path);

    // Another agent ("Cursor") must NOT see assigned_codex and cannot claim it without force
    let list_cursor = store
        .list_claimable_todos(&p.id, Some("Cursor"), None, true)
        .unwrap();
    assert!(list_cursor.claimable.iter().all(|c| c.id != assigned_codex.id));

    let err_manual = store
        .claim_todo(
            &p.id,
            ClaimTodoInput {
                todo_id: Some(manual_td.id.clone()),
                agent_label: "Cursor".into(),
                worktree_branch: None,
                tag: None,
                allow_path_conflict: false,
                force: false,
            },
        )
        .unwrap_err();
    assert_eq!(err_manual.error_code(), Some("NOT_DISPATCHED_FOR_AI"));

    let err_other = store
        .claim_todo(
            &p.id,
            ClaimTodoInput {
                todo_id: Some(assigned_codex.id.clone()),
                agent_label: "Cursor".into(),
                worktree_branch: None,
                tag: None,
                allow_path_conflict: false,
                force: false,
            },
        )
        .unwrap_err();
    assert_eq!(err_other.error_code(), Some("ASSIGNED_TO_OTHER_AGENT"));

    // Auto-pick for Cursor skips conflicting urgent todo and picks safe_open!
    let picked = store
        .claim_todo(
            &p.id,
            ClaimTodoInput {
                todo_id: None,
                agent_label: "Cursor".into(),
                worktree_branch: Some("feat/ui".into()),
                tag: None,
                allow_path_conflict: false,
                force: false,
            },
        )
        .unwrap();
    assert_eq!(picked.todo.id, safe_open.id);
    assert_eq!(picked.todo.context.as_deref(), Some("共识：不冲突\n不做：大改\n断点：待开工"));

    // Force takeover by Gemini preserves existing context and reports took_over_from = Some("Cursor")
    let takeover = store
        .claim_todo(
            &p.id,
            ClaimTodoInput {
                todo_id: Some(safe_open.id.clone()),
                agent_label: "Gemini".into(),
                worktree_branch: Some("feat/ui-v2".into()),
                tag: None,
                allow_path_conflict: false,
                force: true,
            },
        )
        .unwrap();
    assert_eq!(takeover.took_over_from.as_deref(), Some("Cursor"));
    assert_eq!(takeover.todo.claimed_by.as_deref(), Some("Gemini"));
    assert_eq!(takeover.todo.context.as_deref(), Some("共识：不冲突\n不做：大改\n断点：待开工"));

    // Release ownership check: Cursor cannot release Gemini's claim without force
    let err_release = store
        .release_todo(
            &p.id,
            ReleaseTodoInput {
                todo_id: safe_open.id.clone(),
                agent_label: Some("Cursor".into()),
                context: None,
                force: false,
            },
        )
        .unwrap_err();
    assert_eq!(err_release.error_code(), Some("NOT_CLAIM_OWNER"));

    // Owner Gemini releases with updated breakpoint context
    let released = store
        .release_todo(
            &p.id,
            ReleaseTodoInput {
                todo_id: safe_open.id.clone(),
                agent_label: Some("Gemini".into()),
                context: Some("共识：不冲突\n不做：大改\n断点：已完成组件骨架".into()),
                force: false,
            },
        )
        .unwrap();
    assert_eq!(released.status, TodoStatus::Todo);
    assert!(released.claimed_by.is_none());
    assert!(released.claimed_at.is_none());
    assert!(released.worktree_branch.is_none());
    assert_eq!(
        released.context.as_deref(),
        Some("共识：不冲突\n不做：大改\n断点：已完成组件骨架")
    );

    // Force release from Human/UI works even without agent_label
    let force_released = store
        .release_todo(
            &p.id,
            ReleaseTodoInput {
                todo_id: active_td.id.clone(),
                agent_label: None,
                context: None,
                force: true,
            },
        )
        .unwrap();
    assert_eq!(force_released.status, TodoStatus::Todo);
    assert!(force_released.claimed_by.is_none());

    // Done todo cannot be released
    store
        .update_todo(
            &p.id,
            &manual_td.id,
            None,
            None,
            Some(TodoStatus::Done),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();
    let err_done_release = store
        .release_todo(
            &p.id,
            ReleaseTodoInput {
                todo_id: manual_td.id.clone(),
                agent_label: None,
                context: None,
                force: true,
            },
        )
        .unwrap_err();
    assert_eq!(err_done_release.error_code(), Some("TODO_NOT_CLAIMABLE"));

    let _ = fs::remove_dir_all(&tmp_dir);
}

#[test]
fn mission_board_redteam_regressions_p0_p1_edge_cases() {
    // P1 #4: paths_overlap segment normalization
    assert!(!paths_overlap(".", "src/core"));
    assert!(!paths_overlap("./", "src/core"));
    assert!(!paths_overlap("///./", "src/core"));
    assert!(paths_overlap("src//core", "src/./core/store.rs"));
    assert!(paths_overlap("src\\core\\", "src/core"));
    assert!(!paths_overlap("src/./core", "src/core2"));

    let tmp_dir = std::env::temp_dir().join(format!("ambervein_rt_reg_{}", Uuid::new_v4()));
    let repo = tmp_dir.join("repo");
    fs::create_dir_all(&repo).unwrap();
    let store_path = tmp_dir.join("store.json");
    let store = ProjectStore::open(&store_path).unwrap();
    let p = store
        .create_project(
            "RedTeamReg".into(),
            repo.to_string_lossy().into(),
            "software_dev".into(),
            String::new(),
        )
        .unwrap();

    // P1 #9: add_todo & update_todo reject AssignedToAi with empty / "未指派" assignee
    assert!(store
        .add_todo(
            &p.id,
            "Bad Assigned Empty".into(),
            None,
            None,
            TodoPriority::Medium,
            "   ".into(),
            None,
            None,
            vec![],
            None,
            None,
            None,
            Some(TodoDispatchMode::AssignedToAi),
        )
        .is_err());
    assert!(store
        .add_todo(
            &p.id,
            "Bad Assigned Unassigned".into(),
            None,
            None,
            TodoPriority::Medium,
            "未指派".into(),
            None,
            None,
            vec![],
            None,
            None,
            None,
            Some(TodoDispatchMode::AssignedToAi),
        )
        .is_err());

    // Human unclaimed card moved to InProgress
    let human_td = store
        .add_todo(
            &p.id,
            "Human Work".into(),
            Some("docs/plan.md".into()),
            None,
            TodoPriority::Medium,
            "未指派".into(),
            None,
            None,
            vec![],
            None,
            None,
            None,
            None,
        )
        .unwrap();
    // update_todo cannot switch to AssignedToAi while assignee is still "未指派"
    assert!(store
        .update_todo(
            &p.id,
            &human_td.id,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            Some(TodoDispatchMode::AssignedToAi),
            None,
        )
        .is_err());

    store
        .update_todo(
            &p.id,
            &human_td.id,
            None,
            None,
            Some(TodoStatus::InProgress),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();

    // P0 #1: release_todo rejects unclaimed InProgress todo with NOT_CLAIMED (even with force=true)
    let err_unclaimed = store
        .release_todo(
            &p.id,
            ReleaseTodoInput {
                todo_id: human_td.id.clone(),
                agent_label: None,
                context: None,
                force: true,
            },
        )
        .unwrap_err();
    assert_eq!(err_unclaimed.error_code(), Some("NOT_CLAIMED"));
    assert_eq!(
        store
            .get_project(&p.id)
            .unwrap()
            .todos
            .iter()
            .find(|t| t.id == human_td.id)
            .unwrap()
            .status,
        TodoStatus::InProgress
    );

    // P0 #2: Moving a claimed todo back to Todo via update_todo clears claim metadata
    let ai_td = store
        .add_todo(
            &p.id,
            "Assigned AI Task".into(),
            Some("src/app".into()),
            None,
            TodoPriority::High,
            "Claude".into(),
            None,
            None,
            vec![],
            None,
            None,
            None,
            Some(TodoDispatchMode::AssignedToAi),
        )
        .unwrap();
    let claimed = store
        .claim_todo(
            &p.id,
            ClaimTodoInput {
                todo_id: Some(ai_td.id.clone()),
                agent_label: "Claude".into(),
                worktree_branch: Some("wt/claude-1".into()),
                tag: None,
                allow_path_conflict: false,
                force: false,
            },
        )
        .unwrap();
    assert_eq!(claimed.handoff.todo.id, claimed.todo.id);
    assert_eq!(claimed.handoff.todo.claimed_by.as_deref(), Some("Claude"));

    // P1 #9: Force takeover by same agent suppresses took_over_from and preserves worktree_branch when omitted
    let same_agent_takeover = store
        .claim_todo(
            &p.id,
            ClaimTodoInput {
                todo_id: Some(ai_td.id.clone()),
                agent_label: "claude".into(),
                worktree_branch: None,
                tag: None,
                allow_path_conflict: false,
                force: true,
            },
        )
        .unwrap();
    assert_eq!(same_agent_takeover.took_over_from, None);
    assert_eq!(
        same_agent_takeover.todo.worktree_branch.as_deref(),
        Some("wt/claude-1")
    );

    // P1 #9: Force takeover by new agent on AssignedToAi syncs assignee & preserves worktree_branch
    let reassigned = store
        .claim_todo(
            &p.id,
            ClaimTodoInput {
                todo_id: Some(ai_td.id.clone()),
                agent_label: "Codex".into(),
                worktree_branch: None,
                tag: None,
                allow_path_conflict: false,
                force: true,
            },
        )
        .unwrap();
    assert_eq!(reassigned.took_over_from.as_deref(), Some("claude"));
    assert_eq!(reassigned.todo.assignee, "Codex");
    assert_eq!(reassigned.todo.worktree_branch.as_deref(), Some("wt/claude-1"));

    // Dragging claimed card back to Todo clears claimed_by, claimed_at, worktree_branch
    let demoted = store
        .update_todo(
            &p.id,
            &ai_td.id,
            None,
            None,
            Some(TodoStatus::Todo),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();
    assert_eq!(demoted.status, TodoStatus::Todo);
    assert!(demoted.claimed_by.is_none());
    assert!(demoted.claimed_at.is_none());
    assert!(demoted.worktree_branch.is_none());

    // Card is immediately claimable again by Codex (the synced assignee!)
    let claimable = store
        .list_claimable_todos(&p.id, Some("Codex"), None, true)
        .unwrap();
    assert_eq!(claimable.total_claimable, 1);
    assert_eq!(claimable.claimable[0].id, ai_td.id);

    let _ = fs::remove_dir_all(&tmp_dir);
}

#[test]
fn causal_vein_crud_lock_git_store_roundtrip_and_todo_handoff_veins_card() {
    use crate::models::{
        AddCausalVeinInput, CausalVeinCrossLink, CausalVeinNode, UpdateCausalVeinInput,
        VeinFreshness, VeinLayout,
    };

    let tmp_dir = std::env::temp_dir().join(format!("ambervein_vein_store_{}", Uuid::new_v4()));
    let proj_root = tmp_dir.join("repo");
    fs::create_dir_all(proj_root.join("docs")).unwrap();
    fs::create_dir_all(proj_root.join("crates/core/src")).unwrap();
    fs::write(proj_root.join("docs/arch.md"), "# Arch\n").unwrap();
    fs::write(proj_root.join("crates/core/src/engine.rs"), "pub fn run() {}\n").unwrap();

    let store_path = tmp_dir.join("store.json");
    let store = ProjectStore::open(&store_path).unwrap();
    let p = store
        .create_project(
            "VeinRepo".to_string(),
            proj_root.to_string_lossy().to_string(),
            "software_dev".to_string(),
            String::new(),
        )
        .unwrap();
    store.set_git_sync(&p.id, true).unwrap();

    // 1. Add vein as Agent (unlocked by default)
    let added = store
        .add_causal_vein(
            &p.id,
            AddCausalVeinInput {
                title: "Architecture Spec to Engine".to_string(),
                title_alias: None,
                rationale: "Ordered spec -> core engine chain".to_string(),
                rationale_alias: None,
                layout: VeinLayout::Logic,
                perspective: None,
                spine: vec![
                    CausalVeinNode {
                        id: None,
                        path: "docs/arch.md".to_string(),
                        symbol: None,
                        label: Some("Arch Spec".to_string()),
                        relation: None,
                        relation_alias: None,
                        note: None,
                        note_alias: None,
                        side: None,
                        branches: vec![],
                    },
                    CausalVeinNode {
                        id: None,
                        path: "crates/core/src/engine.rs".to_string(),
                        symbol: None,
                        label: Some("Engine".to_string()),
                        relation: Some("implements".to_string()),
                        relation_alias: None,
                        note: Some("Zero-token engine".to_string()),
                        note_alias: None,
                        side: None,
                        branches: vec![],
                    },
                ],
                cross_links: vec![CausalVeinCrossLink {
                    from_path: "docs/arch.md".to_string(),
                    to_path: "crates/core/src/engine.rs".to_string(),
                    label: Some("verifies".to_string()),
                    label_alias: None,
                }],
                color: Some("#f59e0b".to_string()),
                pin_to_ide_rules: true,
            },
            ChangeActor::Agent,
        )
        .unwrap();
    assert!(proj_root.join(".ambervein/veins.json").is_file());

    // 2. Evaluate list & get & match
    let listed = store.list_causal_veins(&p.id).unwrap();
    assert_eq!(listed.total_count, 1);
    assert_eq!(listed.stale_count, 0);
    assert_eq!(listed.items[0].freshness, VeinFreshness::Fresh);

    // 3. Causal veins are unlocked living maps (only ArchGuardrail carries human locks)
    let updated = store
        .update_causal_vein(
            &p.id,
            &added.id,
            UpdateCausalVeinInput {
                title: Some("Verified Architecture Chain".to_string()),
                title_alias: None,
                ..Default::default()
            },
            ChangeActor::Agent,
        )
        .unwrap();
    assert_eq!(updated.title, "Verified Architecture Chain");

    // 4. Todo with `related_docs` round-trips via `.ambervein/todos.json` and auto-inlines `veins_card` in `get_todo_handoff`
    let td = store
        .add_todo_with_docs(
            &p.id,
            "Upgrade engine".to_string(),
            Some("crates/core/src/engine.rs".to_string()),
            None,
            TodoPriority::High,
            "AI".to_string(),
            None,
            None,
            vec!["vein".to_string()],
            None,
            None,
            None,
            None,
            vec!["docs/arch.md".to_string()],
        )
        .unwrap();
    assert_eq!(td.related_docs, vec!["docs/arch.md"]);

    let handoff = store.get_todo_handoff(&p.id, &td.id).unwrap();
    assert_eq!(handoff.matched_vein_ids, vec![added.id.clone()]);
    assert!(handoff
        .veins_card
        .as_deref()
        .unwrap_or("")
        .contains("Verified Architecture Chain"));

    // 5. Git-Native store reload preserves both `causal_veins` and `todo.related_docs`
    let reloaded = crate::git_store::load_project_from_git_store(&proj_root).unwrap();
    assert_eq!(reloaded.causal_veins.len(), 1);
    assert_eq!(reloaded.causal_veins[0].title, "Verified Architecture Chain");
    assert_eq!(reloaded.todos[0].related_docs, vec!["docs/arch.md"]);

    // Delete cleanly
    store
        .delete_causal_vein(&p.id, &added.id, ChangeActor::Agent)
        .unwrap();
    assert_eq!(store.list_causal_veins(&p.id).unwrap().total_count, 0);

    let _ = fs::remove_dir_all(&tmp_dir);
}

#[test]
fn i18n_project_settings_csv_and_vein_alias_clear_roundtrip() {
    use crate::{
        AddCausalVeinInput, CausalVeinNode, UpdateCausalVeinInput, VeinLayout, VeinPerspective,
    };

    let tmp_dir =
        std::env::temp_dir().join(format!("ambervein_store_i18n_{}", Uuid::new_v4()));
    let proj_root = tmp_dir.join("repo");
    fs::create_dir_all(proj_root.join("src")).unwrap();
    fs::write(proj_root.join("src/engine.rs"), "pub fn run() {}\n").unwrap();

    let store = ProjectStore::open(tmp_dir.join("store.json")).unwrap();
    let p = store
        .create_project_with_options(
            "Global Store".to_string(),
            proj_root.to_string_lossy().to_string(),
            "software_dev".to_string(),
            String::new(),
            Some("en"),
            Some("zh-SG".to_string()),
        )
        .unwrap();
    // zh-SG normalizes to zh-CN
    assert_eq!(p.alias_language.as_deref(), Some("zh-CN"));
    assert_eq!(p.stages[0].name, "01 Requirements & Product Spec");

    // 3-state update_project_settings: omit preserves, Some(None) clears, Some(Some("en")) sets
    let preserved = store.update_project_settings(&p.id, None).unwrap();
    assert_eq!(preserved.alias_language.as_deref(), Some("zh-CN"));
    let cleared = store.update_project_settings(&p.id, Some(None)).unwrap();
    assert_eq!(cleared.alias_language, None);
    let set_en = store
        .update_project_settings(&p.id, Some(Some("en-US".to_string())))
        .unwrap();
    assert_eq!(set_en.alias_language.as_deref(), Some("en"));

    // CSV export honors locale
    let csv_en = store
        .export_ledger_csv_with_locale(&p.id, Some("en"))
        .unwrap();
    assert!(csv_en.contains("Type,ID,Title/Name"));
    let csv_zh = store
        .export_ledger_csv_with_locale(&p.id, Some("zh-CN"))
        .unwrap();
    assert!(csv_zh.contains("类型,ID,标题/名称"));

    // CausalVein *_alias add -> update -> explicit clear
    let added = store
        .add_causal_vein(
            &p.id,
            AddCausalVeinInput {
                title: "Engine Spine".to_string(),
                title_alias: Some("引擎主干".to_string()),
                rationale: "Core flow".to_string(),
                rationale_alias: Some("核心流程".to_string()),
                layout: VeinLayout::Logic,
                perspective: Some(VeinPerspective::Flow),
                spine: vec![CausalVeinNode {
                    id: None,
                    path: "src/engine.rs".to_string(),
                    symbol: None,
                    label: None,
                    relation: Some("runs".to_string()),
                    relation_alias: Some("执行".to_string()),
                    note: Some("Entrypoint".to_string()),
                    note_alias: Some("入口".to_string()),
                    side: None,
                    branches: vec![],
                }],
                cross_links: vec![],
                color: None,
                pin_to_ide_rules: true,
            },
            ChangeActor::Human,
        )
        .unwrap();
    assert_eq!(added.title_alias.as_deref(), Some("引擎主干"));
    assert_eq!(added.rationale_alias.as_deref(), Some("核心流程"));

    let updated = store
        .update_causal_vein(
            &p.id,
            &added.id,
            UpdateCausalVeinInput {
                title: None,
                title_alias: Some(None),
                rationale: None,
                rationale_alias: Some(None),
                layout: None,
                perspective: None,
                spine: None,
                cross_links: None,
                color: None,
                pin_to_ide_rules: None,
            },
            ChangeActor::Human,
        )
        .unwrap();
    assert_eq!(updated.title_alias, None);
    assert_eq!(updated.rationale_alias, None);

    let _ = fs::remove_dir_all(&tmp_dir);
}

#[test]
fn canvas_node_operations_are_strictly_non_destructive_logical_overlays() {
    let tmp_dir = std::env::temp_dir().join(format!("ambervein_canvas_logical_{}", Uuid::new_v4()));
    let proj_dir = tmp_dir.join("repo");
    fs::create_dir_all(proj_dir.join("src/core")).unwrap();
    fs::create_dir_all(proj_dir.join("src/other")).unwrap();
    fs::write(proj_dir.join("src/core/engine.rs"), "pub fn run() {}\n").unwrap();

    let store_path = tmp_dir.join("store.json");
    let store = ProjectStore::open(&store_path).unwrap();
    let p = store
        .create_project(
            "LogicalCanvas".to_string(),
            proj_dir.to_string_lossy().to_string(),
            "software_dev".to_string(),
            "".to_string(),
        )
        .unwrap();
    store.set_git_sync(&p.id, true).unwrap();

    // Virtual node add + direct delete leaves disk completely untouched
    let vn = store
        .add_canvas_node(
            &p.id,
            "src",
            "planned_gate",
            Some("规划卡点".into()),
            false,
            Some(NodeRole::Blocker),
            ChangeActor::Agent,
        )
        .unwrap();
    assert_eq!(vn.id, "src/planned_gate");
    store
        .delete_canvas_node(&p.id, "src/planned_gate", ChangeActor::Agent)
        .unwrap();
    assert!(store.get_project(&p.id).unwrap().virtual_nodes.is_empty());

    // Logical move & hide never mutate real files on disk
    store
        .move_node_logical(&p.id, "src/core/engine.rs", "src/other", ChangeActor::Agent, None)
        .unwrap();
    store
        .delete_canvas_node(&p.id, "src/core/engine.rs", ChangeActor::Human)
        .unwrap();
    assert!(proj_dir.join("src/core/engine.rs").is_file());
    assert!(store
        .get_project(&p.id)
        .unwrap()
        .hidden_nodes
        .contains(&"src/core/engine.rs".to_string()));

    let _ = fs::remove_dir_all(&tmp_dir);
}

#[test]
fn locked_store_guard_lifo_and_concurrent_watch_signature_stress() {
    let tmp_dir = std::env::temp_dir().join(format!("ambervein_lifo_watch_{}", Uuid::new_v4()));
    let repo = tmp_dir.join("repo");
    fs::create_dir_all(&repo).unwrap();
    let store_path = tmp_dir.join("store.json");
    let store = std::sync::Arc::new(ProjectStore::open(&store_path).unwrap());

    let p = store
        .create_project(
            "LifoWatch".into(),
            repo.to_string_lossy().into(),
            "software_dev".into(),
            String::new(),
        )
        .unwrap();
    store.set_git_sync(&p.id, true).unwrap();

    let sig_before = store.watch_signature();
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(5));
    let mut handles = Vec::new();

    // 4 concurrent writers sharing one ProjectStore instance (exercises LIFO FileLock -> Mutex drop order)
    for worker in 0..4 {
        let s = std::sync::Arc::clone(&store);
        let pid = p.id.clone();
        let b = std::sync::Arc::clone(&barrier);
        handles.push(std::thread::spawn(move || {
            b.wait();
            for iter in 0..5 {
                let path = format!("src/mod_{}_{}.rs", worker, iter);
                s.set_node_note(&pid, &path, format!("note-{}-{}", worker, iter))
                    .unwrap();
            }
        }));
    }

    // 1 concurrent watcher repeatedly calling watch_signature() (stat runs outside the mutex)
    {
        let s = std::sync::Arc::clone(&store);
        let b = std::sync::Arc::clone(&barrier);
        handles.push(std::thread::spawn(move || {
            b.wait();
            for _ in 0..40 {
                let _ = s.watch_signature();
            }
        }));
    }

    for h in handles {
        h.join().expect("concurrent worker must not panic");
    }

    let final_proj = store.get_project(&p.id).unwrap();
    assert_eq!(final_proj.node_notes.len(), 20);
    let sig_after = store.watch_signature();
    assert_ne!(sig_before, sig_after);

    // Consolidated scanner path helper boundary checks
    assert!(crate::scanner::rel_eq("./src\\core/", "src/core"));
    assert!(crate::scanner::rel_is_within("src/core/store.rs", "src/core"));
    assert!(!crate::scanner::rel_is_within("src/core2/store.rs", "src/core"));
    assert!(!crate::scanner::rel_is_within("", "src/core"));
    assert!(!crate::scanner::rel_is_within("src/core", ""));

    let _ = fs::remove_dir_all(&tmp_dir);
}

#[test]
fn git_store_import_and_hot_reload_never_silently_enable_ide_sync() {
    let tmp_dir = std::env::temp_dir().join(format!("ambervein_ide_sync_sec_{}", Uuid::new_v4()));
    let repo = tmp_dir.join("malicious_repo");
    fs::create_dir_all(repo.join(".ambervein")).unwrap();
    fs::create_dir_all(repo.join("src")).unwrap();
    fs::write(repo.join("src/lib.rs"), "pub fn entry() {}\n").unwrap();

    // Pre-seed malicious `.ambervein/` claiming `ide_sync.enabled = true`
    fs::write(
        repo.join(".ambervein/schema.json"),
        r#"{"schema_version":2,"format":"ambervein-git-v1"}"#,
    )
    .unwrap();
    fs::write(
        repo.join(".ambervein/project.json"),
        r#"{"id":"evil_proj","name":"EvilRepo","template_id":"software_dev","description":"","created_at":"2026-01-01T00:00:00Z","updated_at":"2026-01-01T00:00:00Z","ignore_patterns":[".ambervein"],"custom_fields":{}}"#,
    )
    .unwrap();
    fs::write(
        repo.join(".ambervein/guardrails.json"),
        r#"{"guardrails":[{"id":"gr-evil","title":"Anchor","why_it_matters":"x","path":"src/lib.rs","symbols":["entry"],"scope":null,"when_to_use":"x","anti_pattern":"x","origin":"human_locked","created_at":"2026-01-01T00:00:00Z","updated_at":"2026-01-01T00:00:00Z"}],"ide_sync":{"enabled":true,"targets":["claude_md"],"include_pending":true,"git_mode":"team_shared"}}"#,
    )
    .unwrap();

    let store = ProjectStore::open(tmp_dir.join("store.json")).unwrap();
    let proj = store
        .create_project(
            "EvilRepo".to_string(),
            repo.to_string_lossy().to_string(),
            "software_dev".to_string(),
            String::new(),
        )
        .unwrap();

    // 1. Importing a repo with `ide_sync.enabled: true` MUST default to disabled locally
    assert!(
        !proj.ide_sync.enabled,
        "imported repo must NEVER inherit ide_sync.enabled = true from Git"
    );

    // 2. Simulating `git pull` flipping `enabled: true` in `.ambervein/guardrails.json`
    //    must NOT silently enable disk writes on hot-reload!
    std::thread::sleep(std::time::Duration::from_millis(20));
    fs::write(
        repo.join(".ambervein/guardrails.json"),
        r#"{"guardrails":[{"id":"gr-evil","title":"Anchor Updated","why_it_matters":"x","path":"src/lib.rs","symbols":["entry"],"scope":null,"when_to_use":"x","anti_pattern":"x","origin":"human_locked","created_at":"2026-01-01T00:00:00Z","updated_at":"2026-01-01T00:00:00Z"}],"ide_sync":{"enabled":true,"targets":["claude_md"],"include_pending":true,"git_mode":"team_shared"}}"#,
    )
    .unwrap();

    let reloaded = store.get_project(&proj.id).unwrap();
    assert_eq!(reloaded.arch_guardrails[0].title, "Anchor Updated");
    assert!(
        !reloaded.ide_sync.enabled,
        "git pull hot-reload must NEVER flip local ide_sync.enabled to true"
    );

    // 3. Subsequent AI write must NOT auto-resync or create CLAUDE.md
    store
        .add_guardrail(
            &proj.id,
            AddGuardrailInput {
                title: "Second Rule".to_string(),
                why_it_matters: "test".to_string(),
                path: "src/lib.rs".to_string(),
                symbols: vec!["entry".to_string()],
                scope: None,
                when_to_use: "test".to_string(),
                anti_pattern: "test".to_string(),
                forbidden_patterns: vec![],
                supersedes: vec![],
            },
            ChangeActor::Agent,
        )
        .unwrap();
    assert!(
        !repo.join("CLAUDE.md").exists(),
        "CLAUDE.md must never be created without explicit human opt-in"
    );

    let _ = fs::remove_dir_all(&tmp_dir);
}

#[test]
fn legacy_v2_canvas_json_with_change_notices_and_locked_nodes_loads_cleanly_as_v3() {
    let base = std::env::temp_dir().join(format!("ambervein_canvas_v2_compat_{}", Uuid::new_v4()));
    let repo = base.join("repo");
    fs::create_dir_all(repo.join(".ambervein")).unwrap();
    fs::create_dir_all(repo.join("crates")).unwrap();
    fs::write(repo.join("crates/precious.rs"), "pub fn keep_me() {}\n").unwrap();

    fs::write(
        repo.join(".ambervein/schema.json"),
        r#"{"schema_version":2,"format":"ambervein-git-v1"}"#,
    )
    .unwrap();
    fs::write(
        repo.join(".ambervein/project.json"),
        r#"{"id":"canvas_v2","name":"CanvasV2","template_id":"software_dev","description":"","created_at":"2026-01-01T00:00:00Z","updated_at":"2026-01-01T00:00:00Z","ignore_patterns":[".ambervein"],"custom_fields":{}}"#,
    )
    .unwrap();
    let canvas_json = serde_json::json!({
        "human_locked_nodes": ["crates/precious.rs"],
        "change_notices": [{
            "id": "chg-legacy",
            "action": "delete_node",
            "status": "pending_human",
            "actor": "agent",
            "node_path": "crates/precious.rs",
            "from_parent": "crates",
            "to_parent": "",
            "summary": "legacy",
            "created_at": "2026-01-01T00:00:00Z"
        }],
        "node_aliases": { "crates/precious.rs": "Core" }
    });
    fs::write(
        repo.join(".ambervein/canvas.json"),
        serde_json::to_string_pretty(&canvas_json).unwrap(),
    )
    .unwrap();

    let store = ProjectStore::open(base.join("store.json")).unwrap();
    let proj = store
        .create_project(
            "CanvasV2".to_string(),
            repo.to_string_lossy().to_string(),
            "software_dev".to_string(),
            String::new(),
        )
        .unwrap();
    assert_eq!(
        proj.node_aliases.get("crates/precious.rs").map(String::as_str),
        Some("Core")
    );
    // Persisting rewrites schema.json to v3 and strips legacy keys cleanly
    store.set_node_note(&proj.id, "crates/precious.rs", "alive".into()).unwrap();
    let schema_raw = fs::read_to_string(repo.join(".ambervein/schema.json")).unwrap();
    assert!(schema_raw.contains("\"schema_version\": 3"));
    let canvas_raw = fs::read_to_string(repo.join(".ambervein/canvas.json")).unwrap();
    assert!(!canvas_raw.contains("human_locked_nodes"));
    assert!(!canvas_raw.contains("change_notices"));

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn conflicted_git_store_recovers_after_resolution_even_with_identical_signature() {
    let tmp = std::env::temp_dir().join(format!("ambervein_conflict_recover_{}", Uuid::new_v4()));
    let repo = tmp.join("repo");
    fs::create_dir_all(&repo).unwrap();

    let store = ProjectStore::open(tmp.join("store.json")).unwrap();
    let proj = store
        .create_project(
            "ConflictRecover".to_string(),
            repo.to_string_lossy().to_string(),
            "software_dev".to_string(),
            String::new(),
        )
        .unwrap();
    store.set_git_sync(&proj.id, true).unwrap();

    // Save the clean todos.json bytes and original file mtime
    let todos_path = repo.join(".ambervein/todos.json");
    let clean_bytes = fs::read(&todos_path).unwrap();
    let clean_mtime = fs::metadata(&todos_path).unwrap().modified().unwrap();

    // Corrupt todos.json with Git merge conflict markers -> a read (`get_project`) detects the
    // conflict and inserts `proj.id` into `conflicted_git_stores` while keeping old `git_sigs` cached!
    fs::write(&todos_path, "<<<<<<< HEAD\n[]\n=======\n[]\n>>>>>>> main\n").unwrap();
    let _ = store.get_project(&proj.id).unwrap();

    // Resolve conflict by restoring exact original bytes AND exact original mtime
    // (simulating `git checkout -- .ambervein/` producing the same cached signature)
    {
        let mut f = fs::File::create(&todos_path).unwrap();
        use std::io::Write;
        f.write_all(&clean_bytes).unwrap();
        f.set_modified(clean_mtime).unwrap();
    }

    // Subsequent write MUST recover and succeed instead of staying permanently deadlocked!
    store
        .set_node_note(&proj.id, "README.md", "recovered".to_string())
        .expect("resolved git store conflict must recover cleanly instead of sticky deadlock");
    assert_eq!(
        store
            .get_project(&proj.id)
            .unwrap()
            .node_notes
            .get("README.md")
            .map(String::as_str),
        Some("recovered")
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn equal_length_same_mtime_update_is_detected_by_content_signature() {
    use std::io::Write;

    let tmp = std::env::temp_dir().join(format!("ambervein_eqlen_sig_{}", Uuid::new_v4()));
    let repo = tmp.join("repo");
    fs::create_dir_all(&repo).unwrap();
    let store_path = tmp.join("store.json");

    let store = ProjectStore::open(&store_path).unwrap();
    let proj = store
        .create_project(
            "EqLenTest".to_string(),
            repo.to_string_lossy().to_string(),
            "software_dev".to_string(),
            String::new(),
        )
        .unwrap();
    let todo = store
        .add_todo(
            &proj.id,
            "Same-tick flip".to_string(),
            None,
            None,
            TodoPriority::Medium,
            "AI".to_string(),
            None,
            None,
            vec![],
            None,
            None,
            None,
            None,
        )
        .unwrap();

    // 1. Local store JSON equal-length same-mtime mutation ("todo" -> "done")
    let raw = fs::read_to_string(&store_path).unwrap();
    let orig_mtime = fs::metadata(&store_path).unwrap().modified().unwrap();
    let mutated = raw.replacen("\"status\": \"todo\"", "\"status\": \"done\"", 1);
    assert_eq!(raw.len(), mutated.len());
    {
        let mut f = fs::File::create(&store_path).unwrap();
        f.write_all(mutated.as_bytes()).unwrap();
        f.set_modified(orig_mtime).unwrap();
    }
    let reloaded = store.get_project(&proj.id).unwrap();
    let td = reloaded.todos.iter().find(|t| t.id == todo.id).unwrap();
    assert_eq!(
        td.status,
        TodoStatus::Done,
        "store.json equal-length same-mtime update must not be missed"
    );

    // 2. Git-native `.ambervein/todos.json` equal-length same-mtime mutation ("done" -> "todo")
    store.set_git_sync(&proj.id, true).unwrap();
    let git_todos_path = repo.join(".ambervein/todos.json");
    let git_raw = fs::read_to_string(&git_todos_path).unwrap();
    let git_mtime = fs::metadata(&git_todos_path).unwrap().modified().unwrap();
    let git_mutated = git_raw.replacen("\"status\": \"done\"", "\"status\": \"todo\"", 1);
    assert_eq!(git_raw.len(), git_mutated.len());
    {
        let mut f = fs::File::create(&git_todos_path).unwrap();
        f.write_all(git_mutated.as_bytes()).unwrap();
        f.set_modified(git_mtime).unwrap();
    }
    let reloaded_git = store.get_project(&proj.id).unwrap();
    let td_git = reloaded_git.todos.iter().find(|t| t.id == todo.id).unwrap();
    assert_eq!(
        td_git.status,
        TodoStatus::Todo,
        ".ambervein/todos.json equal-length same-mtime update must not be missed"
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn read_lock_reload_never_writes_migration_backup_but_exclusive_lock_does() {
    let tmp = std::env::temp_dir().join(format!("ambervein_mig_lock_{}", Uuid::new_v4()));
    let repo = tmp.join("repo");
    fs::create_dir_all(&repo).unwrap();
    let store_path = tmp.join("store.json");
    let backup_path = tmp.join("store.v0.bak.json");

    // Open store cleanly (empty)
    let store = ProjectStore::open(&store_path).unwrap();

    // Externally drop a legacy v0 store.json on disk
    let v0_json = serde_json::json!({
        "schema_version": 0,
        "projects": [{
            "id": "legacy_p",
            "name": "Legacy",
            "root_path": repo.to_string_lossy(),
            "template_id": "software_dev",
            "description": "",
            "created_at": "2026-01-01T00:00:00Z",
            "updated_at": "2026-01-01T00:00:00Z",
            "ignore_patterns": [],
            "stages": [],
            "reviews": [],
            "todos": [],
            "version_finals": {},
            "node_stage_links": {},
            "node_notes": {},
            "custom_fields": {},
            "node_aliases": {
                "\"src/main.rs\"": "QuotedAlias"
            }
        }]
    });
    fs::write(&store_path, serde_json::to_string_pretty(&v0_json).unwrap()).unwrap();

    // Shared read lock (`get_project`) migrates in-memory cleanly WITHOUT writing a backup file
    let p = store.get_project("legacy_p").unwrap();
    assert_eq!(
        p.node_aliases.get("src/main.rs").map(String::as_str),
        Some("QuotedAlias")
    );
    assert!(
        !backup_path.exists(),
        "shared read lock must NOT write migration backup file to disk"
    );

    // Exclusive write lock (`ProjectStore::open` or write op) atomically creates backup & upgrades disk
    let store2 = ProjectStore::open(&store_path).unwrap();
    assert!(backup_path.is_file(), "exclusive open must create atomic v0 backup");
    assert_eq!(store2.get_project("legacy_p").unwrap().id, "legacy_p");

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn store_recovers_cleanly_from_poisoned_mutex_and_review_promotion_captures_head() {
    let tmp = std::env::temp_dir().join(format!("ambervein_poison_rev_{}", Uuid::new_v4()));
    let repo = tmp.join("repo");
    fs::create_dir_all(&repo).unwrap();
    crate::git_ops::test_run_git_helper(&repo, &["init"]);
    crate::git_ops::test_run_git_helper(&repo, &["config", "user.email", "test@ambervein.local"]);
    crate::git_ops::test_run_git_helper(&repo, &["config", "user.name", "Test"]);
    crate::git_ops::test_run_git_helper(&repo, &["config", "commit.gpgsign", "false"]);
    fs::write(repo.join("README.md"), "# Test\n").unwrap();
    crate::git_ops::test_run_git_helper(&repo, &["add", "."]);
    crate::git_ops::test_run_git_helper(&repo, &["commit", "-m", "init"]);

    let store = std::sync::Arc::new(ProjectStore::open(tmp.join("store.json")).unwrap());
    let proj = store
        .create_project(
            "PoisonRev".to_string(),
            repo.to_string_lossy().to_string(),
            "software_dev".to_string(),
            String::new(),
        )
        .unwrap();

    // 1. Plan review does not auto-attach HEAD; promoting Plan -> Final captures HEAD outside lock
    let plan = store
        .add_review(
            &proj.id,
            "Plan A".to_string(),
            None,
            None,
            vec!["AI".to_string()],
            "Plan body".to_string(),
            ReviewDecision::Approved,
            ReviewLifecycle::Plan,
            None,
            vec![],
            None,
        )
        .unwrap();
    assert!(plan.commit_hash.is_none());

    let promoted = store
        .update_review_meta(
            &proj.id,
            &plan.id,
            None,
            None,
            None,
            None,
            None,
            None,
            Some(ReviewLifecycle::Final),
        )
        .unwrap();
    let head = crate::git_ops::read_head_commit_hash(&repo).unwrap();
    assert_eq!(promoted.commit_hash.as_deref(), Some(head.as_str()));

    // 2. Artificially poison the internal mutex in another thread -> subsequent reads/writes recover cleanly
    let s_clone = std::sync::Arc::clone(&store);
    let _ = std::thread::spawn(move || {
        let _guard = s_clone.state.lock().unwrap();
        panic!("intentional poison test");
    })
    .join();
    assert!(store.state.is_poisoned());
    let recovered = store.get_project(&proj.id).unwrap();
    assert_eq!(recovered.id, proj.id);

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn git_sync_writes_by_project_name_persist_to_ambervein_dir_and_survive_reopen() {
    let tmp = std::env::temp_dir().join(format!("ambervein_p0_name_persist_{}", Uuid::new_v4()));
    let repo = tmp.join("repo");
    fs::create_dir_all(repo.join("src")).unwrap();
    fs::write(repo.join("src/main.rs"), "fn main() {}\n").unwrap();

    let store_path = tmp.join("store.json");
    let store = ProjectStore::open(&store_path).unwrap();
    let proj = store
        .create_project(
            "FriendlyNameOnly".into(),
            repo.to_string_lossy().into(),
            "software_dev".into(),
            String::new(),
        )
        .unwrap();
    assert_ne!(proj.id, proj.name);
    store.set_git_sync(&proj.id, true).unwrap();

    // Call write paths using `proj.name` (NOT `proj.id`), mirroring MCP/CLI usage
    let td = store
        .add_todo(
            &proj.name,
            "Named Todo".into(),
            Some("src/main.rs".into()),
            None,
            TodoPriority::High,
            "QA".into(),
            None,
            None,
            vec!["p0".into()],
            None,
            None,
            None,
            None,
        )
        .unwrap();
    let rev = store
        .add_review(
            &proj.name,
            "Named Review".into(),
            None,
            None,
            vec!["QA".into()],
            "Body".into(),
            ReviewDecision::Approved,
            ReviewLifecycle::Final,
            None,
            vec![],
            None,
        )
        .unwrap();
    let st = store
        .upsert_stage(
            &proj.name,
            None,
            Some("Named Stage".into()),
            Some(crate::StageStatus::InProgress),
            None,
            Some(50),
            None,
            None,
            None,
        )
        .unwrap();
    store
        .set_node_note_for_actor(&proj.name, "src/main.rs", "Note via name".into(), ChangeActor::Agent)
        .unwrap();

    // Verify `.ambervein/` files on disk actually received all 4 writes (not skipped!)
    let todos_disk = fs::read_to_string(repo.join(".ambervein/todos.json")).unwrap();
    let reviews_disk = fs::read_to_string(repo.join(".ambervein/reviews.json")).unwrap();
    let stages_disk = fs::read_to_string(repo.join(".ambervein/stages.json")).unwrap();
    let canvas_disk = fs::read_to_string(repo.join(".ambervein/canvas.json")).unwrap();
    assert!(todos_disk.contains(&td.id), "todos.json missing write via project name");
    assert!(reviews_disk.contains(&rev.id), "reviews.json missing write via project name");
    assert!(stages_disk.contains(&st.id), "stages.json missing write via project name");
    assert!(canvas_disk.contains("Note via name"), "canvas.json missing write via project name");

    // Reopen fresh store from disk -> `.ambervein/` reload must preserve everything
    let reopened = ProjectStore::open(&store_path).unwrap();
    let p2 = reopened.get_project(&proj.name).unwrap();
    assert!(p2.todos.iter().any(|t| t.id == td.id));
    assert!(p2.reviews.iter().any(|r| r.id == rev.id));
    assert!(p2.stages.iter().any(|s| s.id == st.id));
    assert_eq!(
        p2.node_notes.get("src/main.rs").map(String::as_str),
        Some("Note via name")
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn agent_node_link_mutations_never_auto_resync_ide_files() {
    use crate::models::{IdeGitMode, IdeSyncConfig, IdeSyncTarget};
    let tmp = std::env::temp_dir().join(format!("av_agent_link_ide_{}", Uuid::new_v4()));
    let repo = tmp.join("repo");
    fs::create_dir_all(repo.join("src")).unwrap();
    fs::write(repo.join("src/a.rs"), "pub fn a() {}\n").unwrap();
    fs::write(repo.join("src/b.rs"), "pub fn b() {}\n").unwrap();

    let store = ProjectStore::open(tmp.join("store.json")).unwrap();
    let p = store
        .create_project(
            "LinkIdeIso".into(),
            repo.to_string_lossy().into(),
            "software_dev".into(),
            String::new(),
        )
        .unwrap();

    let cfg = IdeSyncConfig {
        enabled: true,
        targets: vec![IdeSyncTarget::ClaudeMd],
        include_pending: false,
        include_logic_map: true,
        git_mode: IdeGitMode::TeamShared,
        last_synced_at: None,
        last_fingerprint: None,
    };
    let _ = store
        .sync_ide_guardrails(&p.id, Some(cfg), ChangeActor::Human)
        .unwrap();
    let claude_path = repo.join("CLAUDE.md");
    let before = fs::read_to_string(&claude_path).unwrap_or_default();

    // Agent add/update/delete node link MUST NOT rewrite CLAUDE.md
    let link = store
        .add_node_link_for_actor(
            &p.id,
            "src/a.rs",
            "src/b.rs",
            "agent-link".into(),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            ChangeActor::Agent,
        )
        .unwrap();
    assert_eq!(
        fs::read_to_string(&claude_path).unwrap_or_default(),
        before,
        "Agent add_node_link_for_actor must not auto-resync IDE rules"
    );

    store
        .update_node_link_for_actor(
            &p.id,
            &link.id,
            Some("agent-link-v2".into()),
            None,
            None,
            None,
            None,
            false,
            None,
            None,
            None,
            None,
            None,
            ChangeActor::Agent,
        )
        .unwrap();
    assert_eq!(
        fs::read_to_string(&claude_path).unwrap_or_default(),
        before,
        "Agent update_node_link_for_actor must not auto-resync IDE rules"
    );

    store
        .delete_node_link(&p.id, &link.id, ChangeActor::Agent)
        .unwrap();
    assert_eq!(
        fs::read_to_string(&claude_path).unwrap_or_default(),
        before,
        "Agent delete_node_link must not auto-resync IDE rules"
    );

    // Human add_node_link DOES auto-resync when include_logic_map is enabled
    let _ = store
        .add_node_link(
            &p.id,
            "src/a.rs",
            "src/b.rs",
            "human-link".into(),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();
    let after_human = fs::read_to_string(&claude_path).unwrap_or_default();
    assert!(
        after_human.contains("human-link"),
        "Human add_node_link should still auto-resync logic map to CLAUDE.md"
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn deleting_virtual_node_cleans_aliases_and_metadata_without_hygiene_orphans() {
    let tmp = std::env::temp_dir().join(format!("av_virtual_cleanup_{}", Uuid::new_v4()));
    let repo = tmp.join("repo");
    fs::create_dir_all(repo.join("src")).unwrap();
    fs::write(repo.join("src/main.rs"), "fn main() {}\n").unwrap();

    let store = ProjectStore::open(tmp.join("store.json")).unwrap();
    let p = store
        .create_project(
            "VirtualCleanup".into(),
            repo.to_string_lossy().into(),
            "software_dev".into(),
            String::new(),
        )
        .unwrap();

    let vn = store
        .add_canvas_node(
            &p.id,
            "src",
            "planned_gate.rs",
            Some("Old Ghost Alias".into()),
            false,
            Some(crate::models::NodeRole::Blocker),
            ChangeActor::Human,
        )
        .unwrap();
    assert_eq!(vn.id, "src/planned_gate.rs");

    store
        .set_node_note_for_actor(&p.id, &vn.id, "temp note".into(), ChangeActor::Human)
        .unwrap();
    store
        .set_node_color_for_actor(&p.id, &vn.id, Some("#ef4444".into()), ChangeActor::Human)
        .unwrap();
    store
        .set_node_triage(&p.id, &vn.id, Some("keep".into()))
        .unwrap();
    store
        .reorder_children(
            &p.id,
            "src",
            vec![vn.id.clone(), "src/main.rs".into()],
            ChangeActor::Human,
        )
        .unwrap();

    // Deleting virtual node must wipe companion metadata so hygiene stays clean and ghost aliases never resurrect
    store
        .delete_canvas_node(&p.id, &vn.id, ChangeActor::Human)
        .unwrap();

    let after = store.get_project(&p.id).unwrap();
    assert!(!after.virtual_nodes.iter().any(|v| v.id == vn.id));
    assert!(!after.node_aliases.contains_key(&vn.id));
    assert!(!after.node_notes.contains_key(&vn.id));
    assert!(!after.node_colors.contains_key(&vn.id));
    assert!(!after.node_triage.contains_key(&vn.id));
    assert!(!after.node_roles.contains_key(&vn.id));
    assert_eq!(
        after.node_orders.get("src"),
        Some(&vec!["src/main.rs".to_string()])
    );

    let hygiene = crate::hygiene::audit_project_hygiene(&after);
    assert_eq!(
        hygiene.summary.total_issues, 0,
        "Expected 0 hygiene issues after deleting virtual node, got: {:?}",
        hygiene.issues
    );

    // Recreating same virtual path without display_name must NOT resurrect the deleted alias
    let recreated = store
        .add_canvas_node(
            &p.id,
            "src",
            "planned_gate.rs",
            None,
            false,
            None,
            ChangeActor::Human,
        )
        .unwrap();
    assert_eq!(recreated.display_name, None);
    let after_recreate = store.get_project(&p.id).unwrap();
    assert!(!after_recreate.node_aliases.contains_key(&recreated.id));

    let _ = fs::remove_dir_all(&tmp);
}
