#!/usr/bin/env python3
"""
Isolated Workspace Scaffolder (`setup_bench_workspace.py`) for AmberVein v1.1 Tri-Arm Benchmarks.

Creates physically isolated per-run clones (`git clone --local --detach`), per-run Cargo target
directories, per-run `AMBERVEIN_CACHE_DIR` directories, and arm-specific overlays:
  - Arm A (`bare`): clean checkout with all AGENTS.md/CLAUDE.md/.agents/.ambervein stripped
  - Arm B (`static_agents_md`): clean checkout + expert static AGENTS.md baseline
  - Arm C (`ambervein_v1_1`):
      * `day0_zero_coldstart` (external OSS repos `fd`, `httpx`): zero `.ambervein/`, zero guardrails,
        zero veins — runs `ambervein-cli neural build --repo <run_dir>` into isolated cache and emits
        a minimal Day-0 instruction block + optional Claude/Codex PreToolUse hook template.
      * `v1_1_full` (`AmberVein`): keeps `.ambervein/` truth, compiles L1/L2 card into run metadata,
        and prewarms `neural build` into isolated cache.
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import subprocess
import sys
from pathlib import Path
from typing import Any


def run_cmd(cmd: list[str], cwd: Path | None = None, env: dict[str, str] | None = None) -> str:
    proc = subprocess.run(
        cmd,
        cwd=str(cwd) if cwd else None,
        env=env,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        check=False,
    )
    if proc.returncode != 0:
        raise RuntimeError(f"Command failed ({proc.returncode}): {' '.join(cmd)}\n{proc.stderr.strip()}")
    return proc.stdout.strip()


def strip_contamination_files(run_dir: Path, strip_ambervein_dir: bool) -> None:
    targets = [
        ".agents",
        ".claude",
        ".cursor",
        ".windsurf",
        "AGENTS.md",
        "CLAUDE.md",
        "GEMINI.md",
    ]
    if strip_ambervein_dir:
        targets.append(".ambervein")
    for rel in targets:
        p = run_dir / rel
        if p.is_dir():
            shutil.rmtree(p)
        elif p.is_file():
            p.unlink()


def write_day0_hook_template(meta_dir: Path, cli_bin: Path, run_dir: Path, cache_dir: Path, cos_bp: int) -> Path:
    hook_doc = {
        "description": "Optional Claude Code / Codex PreToolUse hook configuration for zero-turn Day-0 @AV-SLICE injection",
        "env": {
            "AMBERVEIN_CACHE_DIR": str(cache_dir),
            "AMBERVEIN_STATE_DIR": str(meta_dir / "av_state"),
        },
        "hooks": {
            "PreToolUse": [
                {
                    "matcher": "Read|Edit|Write|MultiEdit",
                    "hooks": [
                        {
                            "type": "command",
                            "command": f"\"{cli_bin}\" vein match --explain --repo \"{run_dir}\" --cos-min-bp {cos_bp} --hook-stdin",
                        }
                    ],
                }
            ]
        },
    }
    out = meta_dir / "pretooluse_hook_template.json"
    out.write_text(json.dumps(hook_doc, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    return out


def build_arm_system_appendix(
    arm: str,
    arm_c_mode: str,
    repo_key: str,
    run_dir: Path,
    cli_bin: Path,
    cache_dir: Path,
    state_dir: Path,
    cos_bp: int,
    compiled_card: str | None,
) -> str:
    if arm == "bare":
        return ""
    if arm == "static_agents_md":
        return (
            "Note: This repository includes a static `AGENTS.md` architecture guide at the repo root. "
            "Read it before exploring if helpful."
        )

    # Arm C: AmberVein v1.1
    if arm_c_mode == "day0_zero_coldstart":
        return (
            "## AmberVein v1.1 Day-0 Context Tool (Zero-Cold-Start Mode)\n"
            "An offline AmberVein neural context index (`wt` static imports + `hist` 300-commit co-change/pain graph, "
            "0 manual guardrails, 0 manual veins) has been pre-built for this repository.\n"
            "Before editing an unfamiliar core file, you may run at most 1–2 fast (<15ms) offline lookups to see "
            "hidden co-change files, reverse blast radius, and 90-day bug-fix hotspots:\n"
            f"- Set env `AMBERVEIN_CACHE_DIR={cache_dir}` and `AMBERVEIN_STATE_DIR={state_dir}`\n"
            f"- Command: `\"{cli_bin}\" vein match --explain --repo \"{run_dir}\" --tool-mode edit --cos-min-bp {cos_bp} <relative/file/path>`\n"
            "If the output says `<SILENT 0 B / 0 tok>`, the file has no hidden cross-boundary coupling — proceed normally."
        )

    card_block = f"\n\n{compiled_card.strip()}\n" if compiled_card else ""
    return (
        "## AmberVein v1.1 Full Architecture Context (Compiled L1/L2 Card + Neural Slice)\n"
        "Use the compiled L1 Causal Veins & Guardrail map below first — do NOT call extra CLI commands "
        "for trivial named-file edits or when the L1 map already gives exact paths.\n"
        "Only if you need hidden co-change partners or 90-day bug hotspots before editing a complex file, "
        "you may run a fast (<15ms) offline neural slice lookup:\n"
        f"- Env: `AMBERVEIN_CACHE_DIR={cache_dir}` and `AMBERVEIN_STATE_DIR={state_dir}`\n"
        f"- Slice: `\"{cli_bin}\" vein match --explain --repo \"{run_dir}\" --tool-mode edit --cos-min-bp {cos_bp} <relative/file/path>`\n"
        "If it returns `<SILENT 0 B / 0 tok>`, proceed immediately with zero extra lookups."
        f"{card_block}"
    )


def main() -> int:
    parser = argparse.ArgumentParser(description="Scaffold isolated 3-arm benchmark workspaces for AmberVein v1.1")
    parser.add_argument("--bench-root", required=True, help="Isolated benchmark root directory")
    parser.add_argument("--manifest", help="Path to manifest.json (defaults to ../manifest.json)")
    parser.add_argument("--cli", required=True, help="Path to ambervein-cli binary to copy into <bench_root>/bin/")
    parser.add_argument(
        "--source-repo",
        action="append",
        required=True,
        help="Local source repository mirror in `repo_key=path` format (e.g. ambervein=H:/AmberVein fd=H:/mirrors/fd)",
    )
    parser.add_argument("--cos-min-bp", type=int, default=4000, help="Cosine basis points threshold (default: 4000)")
    parser.add_argument("--waves", help="Optional comma-separated wave numbers to scaffold (default: all)")
    parser.add_argument("--repos", help="Optional comma-separated repo keys to scaffold (default: all)")
    parser.add_argument("--overwrite", action="store_true", help="Remove existing per-run workdir before cloning")
    args = parser.parse_args()

    script_dir = Path(__file__).resolve().parent
    kit_root = script_dir.parent
    manifest_path = Path(args.manifest).resolve() if args.manifest else (kit_root / "manifest.json")
    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))

    bench_root = Path(args.bench_root).resolve()
    bench_root.mkdir(parents=True, exist_ok=True)

    # Copy ambervein-cli into <bench_root>/bin/ so workers stay strictly inside <bench_root>
    bin_dir = bench_root / "bin"
    bin_dir.mkdir(parents=True, exist_ok=True)
    src_cli = Path(args.cli).resolve()
    if not src_cli.is_file():
        raise FileNotFoundError(f"CLI binary not found: {src_cli}")
    cli_bin = bin_dir / src_cli.name
    shutil.copy2(src_cli, cli_bin)

    source_repos: dict[str, Path] = {}
    for entry in args.source_repo:
        if "=" not in entry:
            raise ValueError(f"--source-repo must be `key=path`, got: {entry}")
        k, v = entry.split("=", 1)
        p = Path(v).resolve()
        if not p.is_dir():
            raise FileNotFoundError(f"Source repo `{k}` not found at {p}")
        source_repos[k.strip()] = p

    wave_filter = {int(w.strip()) for w in args.waves.split(",") if w.strip()} if args.waves else None
    repo_filter = {r.strip() for r in args.repos.split(",") if r.strip()} if args.repos else None

    # Pre-load task prompts per repo
    tasks_by_repo: dict[str, dict[str, Any]] = {}
    for repo_key, repo_cfg in manifest["repos"].items():
        t_path = (kit_root / repo_cfg["tasks_file"]).resolve()
        tasks_by_repo[repo_key] = json.loads(t_path.read_text(encoding="utf-8"))["tasks"]

    scaffolded_runs: list[dict[str, Any]] = []
    for run in manifest["runs"]:
        repo_key = run["repo"]
        if repo_filter and repo_key not in repo_filter:
            continue
        if wave_filter and int(run["wave"]) not in wave_filter:
            continue
        if repo_key not in source_repos:
            print(f"[SKIP] {run['run_id']}: no --source-repo provided for `{repo_key}`")
            continue

        repo_cfg = manifest["repos"][repo_key]
        run_id = run["run_id"]
        arm = run["arm"]
        arm_c_mode = repo_cfg["arm_c_mode"]

        run_dir = bench_root / "runs" / run_id
        target_dir = bench_root / "targets" / run_id
        meta_dir = bench_root / "meta" / run_id
        cache_dir = meta_dir / "av_cache"
        state_dir = meta_dir / "av_state"

        if run_dir.exists():
            if not args.overwrite:
                print(f"[KEEP] {run_id}: already exists (pass --overwrite to recreate)")
                continue
            shutil.rmtree(run_dir)

        for d in (run_dir.parent, target_dir, meta_dir, cache_dir, state_dir):
            d.mkdir(parents=True, exist_ok=True)

        # Fresh detached local clone at pinned baseline commit
        run_cmd(["git", "-c", "core.fsmonitor=false", "clone", "--local", "--no-hardlinks", str(source_repos[repo_key]), str(run_dir)])
        baseline = repo_cfg["baseline_commit"]
        if baseline and baseline != "HEAD":
            run_cmd(["git", "checkout", "--detach", baseline], cwd=run_dir)
        else:
            head_sha = run_cmd(["git", "rev-parse", "HEAD"], cwd=run_dir)
            run_cmd(["git", "checkout", "--detach", head_sha], cwd=run_dir)

        pinned_sha = run_cmd(["git", "rev-parse", "HEAD"], cwd=run_dir)

        # Apply arm-specific isolation / overlay
        strip_av = not (arm == "ambervein_v1_1" and arm_c_mode == "v1_1_full")
        strip_contamination_files(run_dir, strip_ambervein_dir=strip_av)

        compiled_card: str | None = None
        if arm == "static_agents_md":
            baseline_md = (kit_root / repo_cfg["static_agents_md"]).resolve()
            shutil.copy2(baseline_md, run_dir / "AGENTS.md")
        elif arm == "ambervein_v1_1":
            env = os.environ.copy()
            env["AMBERVEIN_CACHE_DIR"] = str(cache_dir)
            env["AMBERVEIN_STATE_DIR"] = str(state_dir)
            run_cmd([str(cli_bin), "neural", "build", "--repo", str(run_dir), "--json"], cwd=run_dir, env=env)
            write_day0_hook_template(meta_dir, cli_bin, run_dir, cache_dir, args.cos_min_bp)

            if arm_c_mode == "v1_1_full":
                # Export full compiled L1/L2 rule card (Core Causal Veins + Logic Links + Guardrails)
                card_file = meta_dir / "compiled_l1_l2_card.md"
                src_store = source_repos[repo_key] / "data" / "ambervein_store.json"
                if src_store.is_file():
                    proc = subprocess.run(
                        [
                            str(cli_bin),
                            "guardrail",
                            "sync",
                            repo_cfg.get("project_name", "AmberVein"),
                            "--store",
                            str(src_store),
                            "--dry-run",
                            "--json",
                        ],
                        capture_output=True,
                        text=True,
                        encoding="utf-8",
                        check=False,
                    )
                    if proc.returncode == 0:
                        data = json.loads(proc.stdout)
                        files_preview = data.get("files") or []
                        if files_preview and files_preview[0].get("content_preview"):
                            compiled_card = files_preview[0]["content_preview"]
                            card_file.write_text(compiled_card, encoding="utf-8")
                    if not compiled_card:
                        proc_fb = subprocess.run(
                            [str(cli_bin), "guardrail", "list", repo_cfg.get("project_name", "AmberVein"), "--store", str(src_store), "--json"],
                            capture_output=True,
                            text=True,
                            encoding="utf-8",
                            check=False,
                        )
                        if proc_fb.returncode == 0:
                            compiled_card = json.loads(proc_fb.stdout).get("card_markdown", "")
                            card_file.write_text(compiled_card, encoding="utf-8")

        task_prompt = tasks_by_repo[repo_key][run["task_id"]]["prompt"]
        appendix = build_arm_system_appendix(
            arm=arm,
            arm_c_mode=arm_c_mode,
            repo_key=repo_key,
            run_dir=run_dir,
            cli_bin=cli_bin,
            cache_dir=cache_dir,
            state_dir=state_dir,
            cos_bp=args.cos_min_bp,
            compiled_card=compiled_card,
        )

        # Save materialized run specification for workflow_runner.py or external hosts
        run_spec = {
            **run,
            "arm_c_mode": arm_c_mode if arm == "ambervein_v1_1" else None,
            "pinned_commit": pinned_sha,
            "run_dir": str(run_dir),
            "cargo_target_dir": str(target_dir),
            "ambervein_cache_dir": str(cache_dir),
            "ambervein_state_dir": str(state_dir),
            "cli_bin": str(cli_bin),
            "cos_min_bp": args.cos_min_bp,
            "task_prompt": task_prompt,
            "arm_appendix": appendix,
        }
        (meta_dir / "run_spec.json").write_text(json.dumps(run_spec, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
        scaffolded_runs.append(run_spec)
        print(f"[OK] {run_id} ({repo_key}/{arm}, commit={pinned_sha[:8]})")

    index_path = bench_root / "scaffolded_runs.json"
    index_path.write_text(json.dumps(scaffolded_runs, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    print(f"\nScaffolded {len(scaffolded_runs)} run(s) -> {index_path}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
