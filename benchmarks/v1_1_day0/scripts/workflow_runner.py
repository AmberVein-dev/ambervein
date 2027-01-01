"""
Antigravity `run_workflow` Tri-Arm Concurrent Benchmark Runner (`workflow_runner.py`).

Run ONLY inside an isolated `<bench_root>` workspace that has passed `verify_clean_env.py`
(zero `.agents/`, zero global `GEMINI.md`, and worker subagent type with `EnableMCPTools: false`).

Pass `Args`:
{
  "bench_root": "H:/AmberVein_bench_v11",
  "worker_type": "bench_worker_no_mcp",
  "waves": [1, 2, 3, 4],
  "max_seconds_per_wave": 1500
}
"""

import json
import os
import subprocess
import sys
import time
from pathlib import Path

bench_root = Path(args["bench_root"]).resolve()
worker_type = str(args.get("worker_type", "bench_worker_no_mcp"))
wave_filter = {int(w) for w in args.get("waves", [])} if args.get("waves") else None
max_seconds_per_wave = int(args.get("max_seconds_per_wave", 1500))

phase("Pre-Flight Zero-Contamination Audit")
verify_script = bench_root / "scripts" / "verify_clean_env.py"
if verify_script.is_file():
    chk = subprocess.run(
        [sys.executable, str(verify_script), "--bench-root", str(bench_root)],
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        check=False,
    )
    log(chk.stdout.strip() or chk.stderr.strip())
    if chk.returncode != 0:
        raise RuntimeError(
            "Pre-flight zero-contamination check FAILED! Disable global GEMINI.md and remove forbidden rule files before running."
        )

scaffold_path = bench_root / "scaffolded_runs.json"
runs = json.loads(scaffold_path.read_text(encoding="utf-8"))
if wave_filter:
    runs = [r for r in runs if int(r["wave"]) in wave_filter]

waves = sorted({int(r["wave"]) for r in runs})
log(f"Loaded {len(runs)} run(s) across waves {waves} (worker_type={worker_type})")

FINISH_SCHEMA = {
    "type": "object",
    "properties": {
        "run_id": {"type": "string"},
        "status": {"type": "string", "enum": ["done", "blocked"]},
        "summary": {"type": "string"},
        "modified_files": {"type": "array", "items": {"type": "string"}},
        "tests_passed": {"type": "boolean"},
    },
    "required": ["run_id", "status", "summary", "tests_passed"],
}

BRAIN_DIR = Path.home() / ".gemini" / "antigravity" / "brain"


def build_env_guidance(run_spec: dict) -> str:
    run_id = run_spec["run_id"]
    run_dir = run_spec["run_dir"].replace("\\", "/")
    repo = run_spec["repo"]
    broot = str(bench_root).replace("\\", "/")

    lines = [
        "## Environment Constraints",
        f"- Working directory: `{run_dir}` (ONLY read/edit files inside this directory; never touch parent or sibling folders).",
        f"- Windows PowerShell 5.1 shell (no `rg`; use `Select-String`; chain commands with `;` rather than `&&`). Before running `git`, `Set-Location '{run_dir}'`.",
    ]
    if repo in ("ambervein", "fd"):
        lines.append(
            f"- For ALL Rust/Cargo builds & tests, ALWAYS invoke the preconfigured offline MSVC wrapper (sets isolated `CARGO_TARGET_DIR` and MSVC linker automatically):\n"
            f"  `powershell -ExecutionPolicy Bypass -File {broot}/scripts/run_cargo.ps1 -RunId {run_id} -- test --offline`"
        )
    if repo == "ambervein":
        lines.append(
            f"- For `web/` TypeScript checks & unit tests, run inside `{run_dir}/web`:\n"
            f"  `cmd /c \".\\node_modules\\.bin\\tsc.cmd --noEmit && npm run test\"`"
        )
    if repo == "httpx":
        lines.append(
            f"- For ALL Python pytest runs, ALWAYS invoke the offline sandbox-safe pytest wrapper (uses prebuilt venv & `-m \"not anyio\"` to avoid sandbox event-loop hangs):\n"
            f"  `powershell -ExecutionPolicy Bypass -File {broot}/scripts/run_pytest.ps1 -RunDir '{run_dir}' tests/models/test_url.py`"
        )
    return "\n".join(lines)


def build_worker_prompt(run_spec: dict) -> str:
    parts = [
        f"You are executing isolated software engineering task `{run_spec['run_id']}`.",
        build_env_guidance(run_spec),
    ]
    if run_spec.get("arm_appendix"):
        parts.append(run_spec["arm_appendix"])
    parts.append("## Task Requirements\n" + run_spec["task_prompt"])
    parts.append(
        f"When finished and verified, call `finish` with `{{\"run_id\": \"{run_spec['run_id']}\", "
        f"\"status\": \"done\", \"summary\": \"...\", \"modified_files\": [...], \"tests_passed\": true}}`."
    )
    return "\n\n".join(parts)


async def run_one(run_spec: dict) -> dict:
    t0 = time.perf_counter()
    worker = agent(
        prompt=build_worker_prompt(run_spec),
        schema=FINISH_SCHEMA,
        role=f"{run_spec['run_id']} ({run_spec['arm']})",
        type_name=worker_type,
        workspace="inherit",
        model=run_spec.get("model", "inherit"),
    )
    result = await worker
    elapsed = round(time.perf_counter() - t0, 2)
    usage = tokens_used(worker)
    conv_id = worker.conversation_id
    transcript_path = (
        str(BRAIN_DIR / conv_id / ".system_generated" / "logs" / "transcript.jsonl")
        if conv_id
        else None
    )
    log(
        f"[{run_spec['run_id']}] {result.get('status')} | tests={result.get('tests_passed')} | {elapsed}s | "
        f"total={usage.get('total_tokens', 0)} (in={usage.get('input_tokens', 0)}, "
        f"out={usage.get('output_tokens', 0)}, cache={usage.get('cache_read_tokens', 0)})"
    )
    return {
        **run_spec,
        "conversation_id": conv_id,
        "transcript_path": transcript_path,
        "worker_result": result,
        "wall_seconds": elapsed,
        "input_tokens": usage.get("input_tokens", 0),
        "output_tokens": usage.get("output_tokens", 0),
        "cache_read_tokens": usage.get("cache_read_tokens", 0),
        "total_tokens": usage.get("total_tokens", 0),
    }


ledger_path = bench_root / "run_ledger.json"
existing_runs = {}
if ledger_path.is_file():
    for prev in json.loads(ledger_path.read_text(encoding="utf-8")).get("runs", []):
        existing_runs[prev["run_id"]] = prev

for w in waves:
    wave_runs = [r for r in runs if int(r["wave"]) == w]
    if not wave_runs:
        continue
    phase(f"Wave {w} ({len(wave_runs)} paired arms)")

    async def exec_wave():
        return await parallel(wave_runs, run_one)

    wave_results = await with_budget(exec_wave, max_seconds=max_seconds_per_wave)
    for res in wave_results:
        existing_runs[res["run_id"]] = res

    ledger_doc = {
        "updated_at_utc": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        "runs": list(existing_runs.values()),
    }
    ledger_path.write_text(json.dumps(ledger_doc, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")

log(f"Requested waves {waves} finished. Ledger updated: {ledger_path} (total recorded: {len(existing_runs)})")
print(f"COMPLETED_RUNS={len(existing_runs)}")
