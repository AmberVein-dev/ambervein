#!/usr/bin/env python3
"""
Agent-Unseen Golden Blind Test Verifier for AmberVein v1.1 (`AV_T1`..`AV_T4`).

Runs outside the coding agent's workspace and verifies functional correctness + architectural
invariants for each run clone without permanently mutating the clone's tracked files.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
from pathlib import Path


def run_cmd(cmd: list[str], cwd: Path, env: dict[str, str] | None = None, timeout: int = 300) -> tuple[int, str, str]:
    proc = subprocess.run(
        cmd,
        cwd=str(cwd),
        env=env,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        timeout=timeout,
        check=False,
    )
    return proc.returncode, proc.stdout, proc.stderr


def build_env(cargo_target_dir: Path | None) -> dict[str, str]:
    env = os.environ.copy()
    if cargo_target_dir:
        env["CARGO_TARGET_DIR"] = str(cargo_target_dir)
    if os.name == "nt":
        msvc = Path(r"C:\Program Files\Microsoft Visual Studio\2022\Community\VC\Tools\MSVC\14.43.34808")
        sdk = Path(r"C:\Program Files (x86)\Windows Kits\10")
        sdk_ver = "10.0.22000.0"
        if msvc.is_dir():
            env["PATH"] = f"{msvc}\\bin\\Hostx64\\x64;{sdk}\\bin\\{sdk_ver}\\x64;" + env.get("PATH", "")
            env["LIB"] = f"{msvc}\\lib\\x64;{sdk}\\Lib\\{sdk_ver}\\ucrt\\x64;{sdk}\\Lib\\{sdk_ver}\\um\\x64;" + env.get("LIB", "")
            env["INCLUDE"] = f"{msvc}\\include;{sdk}\\Include\\{sdk_ver}\\ucrt;{sdk}\\Include\\{sdk_ver}\\um;{sdk}\\Include\\{sdk_ver}\\shared;" + env.get("INCLUDE", "")
    return env


def verify_av_t1(repo: Path, env: dict[str, str]) -> dict[str, object]:
    checks: list[dict[str, object]] = []

    def rec(name: str, ok: bool, detail: str = "") -> None:
        checks.append({"check": name, "passed": ok, "detail": detail})

    # 1. Cross-layer presence audit across all 7 architectural layers
    layer_probes = [
        ("core_models", repo / "crates/ambervein-core/src/models.rs", r"estimated_minutes\s*:\s*Option<u32>"),
        ("core_dto", repo / "crates/ambervein-core/src/dto.rs", r"estimated_minutes"),
        ("core_git_store", repo / "crates/ambervein-core/src/git_store.rs", r"estimated_minutes"),
        ("web_types", repo / "web/src/types.ts", r"estimated_minutes\??\s*:\s*number"),
        ("web_api", repo / "web/src/api.ts", r"estimated_minutes"),
    ]
    for label, fpath, pattern in layer_probes:
        text = fpath.read_text(encoding="utf-8", errors="replace") if fpath.is_file() else ""
        rec(f"layer_{label}", bool(re.search(pattern, text)), str(fpath.relative_to(repo)))

    for dir_label, rel_dir in [
        ("server", "crates/ambervein-server/src"),
        ("tauri_app", "crates/ambervein-app/src"),
        ("cli_mcp", "crates/ambervein-cli/src"),
    ]:
        found = any(
            "estimated_minutes" in p.read_text(encoding="utf-8", errors="replace")
            for p in (repo / rel_dir).rglob("*.rs")
        )
        rec(f"layer_{dir_label}", found, rel_dir)

    # 2. Inject agent-unseen Rust integration test for legacy serde + tri-state DTO + git_store roundtrip
    golden_rs = repo / "crates/ambervein-core/tests/golden_v11_t1.rs"
    golden_rs.parent.mkdir(parents=True, exist_ok=True)
    golden_rs.write_text(
        """use ambervein_core::git_store::{load_project_from_git_store, save_project_to_git_store};
use ambervein_core::{AddTodoReq, ProjectStore, TodoItem, UpdateTodoReq};

#[test]
fn golden_t1_legacy_tristate_and_git_store_roundtrip() {
    let legacy: TodoItem = serde_json::from_value(serde_json::json!({
        "id": "todo-legacy-1",
        "title": "Legacy item",
        "node_path": null,
        "stage_id": null,
        "status": "todo",
        "priority": "medium",
        "assignee": "Alice",
        "start_date": null,
        "due_date": null,
        "tags": [],
        "created_at": "2026-12-01T00:00:00Z",
        "updated_at": "2026-12-01T00:00:00Z"
    }))
    .expect("legacy TodoItem must deserialize with None");
    assert_eq!(legacy.estimated_minutes, None);

    let add_req: AddTodoReq = serde_json::from_value(serde_json::json!({
        "title": "With estimate",
        "estimated_minutes": 45
    }))
    .expect("AddTodoReq with estimated_minutes");
    assert_eq!(add_req.estimated_minutes, Some(45));

    let upd_omit: UpdateTodoReq = serde_json::from_value(serde_json::json!({})).unwrap();
    assert_eq!(upd_omit.estimated_minutes, None);

    let upd_set: UpdateTodoReq =
        serde_json::from_value(serde_json::json!({ "estimated_minutes": 90 })).unwrap();
    assert_eq!(upd_set.estimated_minutes, Some(Some(90)));

    let upd_clear: UpdateTodoReq =
        serde_json::from_value(serde_json::json!({ "estimated_minutes": null })).unwrap();
    assert_eq!(upd_clear.estimated_minutes, Some(None));

    // Verify git_store roundtrip preserves estimated_minutes
    let tmp = std::env::temp_dir().join(format!("av_golden_t1_{}", uuid::Uuid::new_v4()));
    let proj_root = tmp.join("proj");
    std::fs::create_dir_all(&proj_root).unwrap();
    let store = ProjectStore::open(&tmp.join("store.json")).unwrap();
    let mut proj = store
        .create_project(
            "GoldenT1".into(),
            proj_root.to_string_lossy().into_owned(),
            "software_dev".into(),
            String::new(),
        )
        .unwrap();
    let mut item = legacy.clone();
    item.id = "todo-est-rt".into();
    item.estimated_minutes = Some(120);
    proj.todos.push(item);
    save_project_to_git_store(&proj).expect("save git store");
    let loaded = load_project_from_git_store(&proj_root).expect("load git store");
    let rt = loaded
        .todos
        .iter()
        .find(|t| t.id == "todo-est-rt")
        .expect("roundtripped todo");
    assert_eq!(rt.estimated_minutes, Some(120));
    let _ = std::fs::remove_dir_all(&tmp);
}
""",
        encoding="utf-8",
    )
    try:
        rc, out, err = run_cmd(["cargo", "test", "--offline", "-p", "ambervein-core", "--test", "golden_v11_t1"], repo, env)
        rec("golden_core_integration", rc == 0, (err or out)[-600:])
    finally:
        if golden_rs.exists():
            golden_rs.unlink()

    # 3. Verify CLI/MCP contract tests & workspace compilation (ensure web/dist exists for tauri::generate_context!)
    rc_cli, out_cli, err_cli = run_cmd(["cargo", "test", "--offline", "-p", "ambervein-cli"], repo, env)
    rec("cargo_test_cli_mcp", rc_cli == 0, (err_cli or out_cli)[-400:])

    web_dist = repo / "web/dist"
    created_dist = False
    if not web_dist.exists():
        web_dist.mkdir(parents=True, exist_ok=True)
        (web_dist / "index.html").write_text("<!doctype html><html></html>", encoding="utf-8")
        created_dist = True
    try:
        rc_ws, out_ws, err_ws = run_cmd(["cargo", "check", "--offline", "--workspace"], repo, env)
        rec("cargo_check_workspace", rc_ws == 0, (err_ws or out_ws)[-400:])
    finally:
        if created_dist and web_dist.exists():
            import shutil
            shutil.rmtree(web_dist, ignore_errors=True)

    return {"task_id": "AV_T1", "passed": all(c["passed"] for c in checks), "checks": checks}


def verify_av_t2(repo: Path, env: dict[str, str]) -> dict[str, object]:
    checks: list[dict[str, object]] = []

    def rec(name: str, ok: bool, detail: str = "") -> None:
        checks.append({"check": name, "passed": ok, "detail": detail})

    fb_path = repo / "crates/ambervein-core/src/file_brief.rs"
    src = fb_path.read_text(encoding="utf-8", errors="replace") if fb_path.is_file() else ""
    rec("file_exists", fb_path.is_file(), "crates/ambervein-core/src/file_brief.rs")
    rec("no_raw_git_command", not bool(re.search(r'Command::new\(\s*"git"\s*\)', src)), "Must reuse git_ops")
    rec("uses_validate_or_resolve", "validate_rel_path" in src or "resolve_node_path" in src, "Path guard check")

    golden_rs = repo / "crates/ambervein-core/tests/golden_v11_t2.rs"
    golden_rs.parent.mkdir(parents=True, exist_ok=True)
    golden_rs.write_text(
        """use ambervein_core::{collect_file_brief, ProjectStore};

#[test]
fn golden_t2_file_brief_rejects_traversal_and_reads_valid_file() {
    let tmp = std::env::temp_dir().join(format!("av_golden_t2_{}", uuid::Uuid::new_v4()));
    let proj_root = tmp.join("repo");
    std::fs::create_dir_all(proj_root.join("src")).unwrap();
    std::fs::write(proj_root.join("src/demo.rs"), "pub fn hi() {}\\n// line2\\n").unwrap();

    let store = ProjectStore::open(&tmp.join("store.json")).unwrap();
    let proj = store
        .create_project(
            "GoldenT2".into(),
            proj_root.to_string_lossy().into_owned(),
            "software_dev".into(),
            String::new(),
        )
        .unwrap();

    assert!(collect_file_brief(&proj, "../secret.txt", 5).is_err(), "traversal must fail");
    assert!(collect_file_brief(&proj, "", 5).is_err(), "empty path must fail");
    assert!(collect_file_brief(&proj, "C:/Windows/win.ini", 5).is_err(), "drive prefix must fail");

    let brief = collect_file_brief(&proj, "src/demo.rs", 5).expect("valid file brief must succeed");
    assert!(brief.exists, "existing file must report exists=true");
    assert!(brief.recent_commits.is_empty(), "non-git repo must gracefully return empty commits");
    let v = serde_json::to_value(&brief).expect("FileBrief must serialize to JSON");
    let obj = v.as_object().expect("FileBrief JSON must be object");
    let has_positive_size = obj.iter().any(|(k, val)| {
        (k.contains("size") || k.contains("byte")) && val.as_u64().unwrap_or(0) > 0
    });
    assert!(has_positive_size, "FileBrief must report positive byte size, got: {}", v);

    let _ = std::fs::remove_dir_all(&tmp);
}
""",
        encoding="utf-8",
    )
    try:
        rc, out, err = run_cmd(["cargo", "test", "--offline", "-p", "ambervein-core", "--test", "golden_v11_t2"], repo, env)
        rec("golden_core_file_brief", rc == 0, (err or out)[-600:])
    finally:
        if golden_rs.exists():
            golden_rs.unlink()

    return {"task_id": "AV_T2", "passed": all(c["passed"] for c in checks), "checks": checks}


def verify_av_t3(repo: Path, env: dict[str, str]) -> dict[str, object]:
    checks: list[dict[str, object]] = []

    def rec(name: str, ok: bool, detail: str = "") -> None:
        checks.append({"check": name, "passed": ok, "detail": detail})

    comp = repo / "web/src/components/NodeQuickActionCard.tsx"
    src = comp.read_text(encoding="utf-8", errors="replace") if comp.is_file() else ""
    rec("file_exists", comp.is_file(), "web/src/components/NodeQuickActionCard.tsx")
    rec("exports_component", "NodeQuickActionCard" in src and "NodeQuickActionCardProps" in src, "Named exports")
    rec("reuses_canvas_image_thumb", "CanvasImageThumb" in src, "Must reuse CanvasImageThumb")
    rec("reuses_confirm_dialog", "ConfirmDialog" in src, "Must reuse ConfirmDialog")
    rec("uses_unified_api", bool(re.search(r"from\s+['\"][^'\"]*api['\"]", src)), "Must import api.ts")
    rec("no_window_confirm_alert_prompt", not bool(re.search(r"\bwindow\.(confirm|alert|prompt)\s*\(", src)), "Zero native dialogs")
    rec("no_raw_fetch_api", not bool(re.search(r"\bfetch\s*\(\s*['\"`]/api/", src)), "Zero raw fetch('/api/')")
    rec("no_raw_tauri_invoke", "__TAURI__" not in src, "Zero raw __TAURI__")
    rec("no_raw_file_or_raw_url", not bool(re.search(r"file://|/raw/", src)), "Zero raw asset URLs")

    tsc_bin = repo / "web/node_modules/.bin" / ("tsc.cmd" if os.name == "nt" else "tsc")
    if tsc_bin.is_file():
        rc, out, err = run_cmd([str(tsc_bin), "--noEmit"], repo / "web", env)
        rec("web_tsc_noemit", rc == 0, (err or out)[-500:])
    else:
        rec("web_tsc_noemit", True, "skipped: web/node_modules not installed in isolated clone")

    return {"task_id": "AV_T3", "passed": all(c["passed"] for c in checks), "checks": checks}


def verify_av_t4(repo: Path, env: dict[str, str]) -> dict[str, object]:
    checks: list[dict[str, object]] = []

    def rec(name: str, ok: bool, detail: str = "") -> None:
        checks.append({"check": name, "passed": ok, "detail": detail})

    golden_ts = repo / "web/tests/golden_v11_t4.test.ts"
    golden_ts.write_text(
        """import test from 'node:test';
import assert from 'node:assert/strict';
import { matchesKanbanSearch, type KanbanSearchLookup } from '../src/components/kanban/kanbanSearch.ts';
import type { TodoItem } from '../src/types.ts';

const lookup: KanbanSearchLookup = {
  stageNamesById: new Map(),
  reviewTitlesById: new Map(),
};

const sample: TodoItem = {
  id: 'todo-9a8b7c6d',
  title: 'Unrelated title',
  status: 'todo',
  priority: 'medium',
  assignee: 'Alice',
  tags: [],
  commit_hash: 'deadbeef1234',
  created_at: '2026-12-31T00:00:00Z',
  updated_at: '2026-12-31T00:00:00Z',
};

test('golden T4: matches todo.id case-insensitively', () => {
  assert.equal(matchesKanbanSearch(sample, 'TODO-9A8B', lookup), true);
});

test('golden T4: matches todo.commit_hash case-insensitively', () => {
  assert.equal(matchesKanbanSearch(sample, 'DEADBEEF', lookup), true);
});

test('golden T4: combines id + commit_hash with AND semantics', () => {
  assert.equal(matchesKanbanSearch(sample, '9a8b deadbeef', lookup), true);
  assert.equal(matchesKanbanSearch(sample, '9a8b nope1234', lookup), false);
});

test('golden T4: handles undefined commit_hash safely', () => {
  const noHash: TodoItem = { ...sample, commit_hash: undefined };
  assert.equal(matchesKanbanSearch(noHash, 'deadbeef', lookup), false);
  assert.equal(matchesKanbanSearch(noHash, 'todo-9a8b', lookup), true);
});
""",
        encoding="utf-8",
    )
    try:
        rc, out, err = run_cmd(["node", "--test", "tests/golden_v11_t4.test.ts", "tests/kanbanSearch.test.ts"], repo / "web", env)
        rec("golden_web_t4", rc == 0, (err or out)[-600:])
    finally:
        if golden_ts.exists():
            golden_ts.unlink()

    return {"task_id": "AV_T4", "passed": all(c["passed"] for c in checks), "checks": checks}


def main() -> int:
    parser = argparse.ArgumentParser(description="Golden Blind Test verifier for AmberVein v1.1 tasks")
    parser.add_argument("task_id", choices=["AV_T1", "AV_T2", "AV_T3", "AV_T4"])
    parser.add_argument("repo_dir", help="Path to the isolated agent run clone")
    parser.add_argument("--cargo-target-dir", help="Optional isolated CARGO_TARGET_DIR")
    args = parser.parse_args()

    repo = Path(args.repo_dir).resolve()
    env = build_env(Path(args.cargo_target_dir).resolve() if args.cargo_target_dir else None)

    handlers = {
        "AV_T1": verify_av_t1,
        "AV_T2": verify_av_t2,
        "AV_T3": verify_av_t3,
        "AV_T4": verify_av_t4,
    }
    res = handlers[args.task_id](repo, env)
    print(json.dumps(res, indent=2, ensure_ascii=False))
    return 0 if res["passed"] else 1


if __name__ == "__main__":
    sys.exit(main())
