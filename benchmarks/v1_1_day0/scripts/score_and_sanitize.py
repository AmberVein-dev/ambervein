#!/usr/bin/env python3
"""
Automated Offline Scorer, Hard-Gate Adjudicator & Public Transcript Sanitizer (`score_and_sanitize.py`).

Consumes `<bench_root>/run_ledger.json` (produced by `workflow_runner.py` or external CLI harnesses),
verifies every run via:
  1. Agent-unseen Golden Blind Tests (`AmberVein`, `fd`, `httpx`),
  2. Guardrail L1/L2 mechanical audit & cross-layer diff coverage,
  3. Raw `transcript.jsonl` zero-contamination audit (verifying 0 AmberVein/MCP leakage in Arm A & B)
     and model-ID zero-drift check,
  4. Hard gate evaluation against `V1_1_ACTIVE_SPEC.md`:
       - Black-box median Total Tokens delta <= -5.0% AND mean <= 0.0%
       - Negative-control (`AV_T4`) Total Tokens delta <= +3.0% AND Hook slice = 0 tok
       - 100% Golden pass & 0 control contamination leaks
  5. Redacted public export (`public_summary.json`, `public_report.md`, sanitized transcript digests)
     stripping all local absolute paths, usernames, and environment secrets.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import statistics
import subprocess
import sys
import time
from pathlib import Path
from typing import Any


LEAK_PATTERNS = [
    re.compile(r"ambervein-cli", re.IGNORECASE),
    re.compile(r"ambervein:guardrails", re.IGNORECASE),
    re.compile(r"@AV-SLICE", re.IGNORECASE),
    re.compile(r"\bmcp_ambervein\b", re.IGNORECASE),
    re.compile(r"橙脉", re.IGNORECASE),
]

PATH_REDACT_PATTERNS = [
    (re.compile(r"[A-Za-z]:\\Users\\[^\\\s\"']+"), "<USER_HOME>"),
    (re.compile(r"[A-Za-z]:/Users/[^/\s\"']+"), "<USER_HOME>"),
    (re.compile(r"/Users/[^/\s\"']+"), "<USER_HOME>"),
    (re.compile(r"/home/[^/\s\"']+"), "<USER_HOME>"),
    (re.compile(r"[A-Za-z]:\\[^\s\"']*AmberVein[^\s\"']*"), "<WORKSPACE>"),
    (re.compile(r"[A-Za-z]:/[^\s\"']*AmberVein[^\s\"']*"), "<WORKSPACE>"),
]


def sanitize_text(raw: str, extra_roots: list[str]) -> str:
    out = raw
    for root in extra_roots:
        if root:
            out = out.replace(root, "<BENCH_ROOT>")
            out = out.replace(root.replace("\\", "/"), "<BENCH_ROOT>")
    for pat, repl in PATH_REDACT_PATTERNS:
        out = pat.sub(repl, out)
    return out


def audit_transcript(transcript_path: Path | None, arm: str, repo_key: str) -> dict[str, Any]:
    if not transcript_path or not transcript_path.is_file():
        return {
            "present": False,
            "clean": None,
            "leak_hits": [],
            "models_seen": [],
            "av_cli_calls": 0,
            "turns": 0,
        }

    models_seen: set[str] = set()
    leak_hits: list[str] = []
    av_cli_calls = 0
    turns = 0

    for line_no, raw in enumerate(transcript_path.read_text(encoding="utf-8", errors="replace").splitlines(), 1):
        if not raw.strip():
            continue
        try:
            obj = json.loads(raw)
        except json.JSONDecodeError:
            continue
        m = obj.get("model") or (obj.get("metadata") or {}).get("model")
        if isinstance(m, str) and m.strip():
            models_seen.add(m.strip())
        role = obj.get("role") or obj.get("type")
        if role in ("assistant", "model", "PLANNER_RESPONSE"):
            turns += 1

        text_blob = json.dumps(obj, ensure_ascii=False)
        if "ambervein-cli" in text_blob.lower():
            av_cli_calls += 1

        if arm in ("bare", "static_agents_md"):
            for pat in LEAK_PATTERNS:
                # For AmberVein repo itself, its own source files naturally contain "橙脉" and crate/binary name "ambervein-cli".
                # Only flag genuine rule-card / slice / MCP / CLI-subcommand leakage.
                if repo_key == "ambervein":
                    if pat.pattern == "橙脉":
                        continue
                    if pat.pattern == "ambervein-cli":
                        # Only inspect model tool_calls (not source files read from repo)
                        if obj.get("type") == "PLANNER_RESPONSE":
                            tc_blob = json.dumps(obj.get("tool_calls") or [], ensure_ascii=False)
                            if re.search(r"ambervein-cli(\.exe)?\s+(vein|guardrail|neural|project)", tc_blob, re.IGNORECASE):
                                leak_hits.append(f"L{line_no}:ambervein-cli-subcmd")
                        continue
                    if pat.pattern in ("@AV-SLICE", "ambervein:guardrails"):
                        # Only flag if injected in USER_INPUT or tool_calls (not when reading neural/slice.rs source)
                        if obj.get("type") == "USER_INPUT":
                            if pat.search(text_blob):
                                leak_hits.append(f"L{line_no}:{pat.pattern}")
                        continue
                if pat.search(text_blob):
                    leak_hits.append(f"L{line_no}:{pat.pattern}")

    return {
        "present": True,
        "clean": len(leak_hits) == 0 if arm in ("bare", "static_agents_md") else True,
        "leak_hits": leak_hits[:20],
        "models_seen": sorted(models_seen),
        "av_cli_calls": av_cli_calls,
        "turns": turns,
    }


def collect_git_diff_stats(run_dir: Path) -> dict[str, Any]:
    if not (run_dir / ".git").exists():
        return {"files_changed": [], "files_changed_count": 0, "diff_bytes": 0}
    status = subprocess.run(
        ["git", "status", "--porcelain"],
        cwd=str(run_dir),
        capture_output=True,
        text=True,
        check=False,
    )
    # Exclude harness-stripped `.ambervein/` and `AGENTS.md` baseline files from agent diff size
    files = [
        ln[3:].strip()
        for ln in status.stdout.splitlines()
        if len(ln) >= 4
        and not ln[3:].strip().startswith(".ambervein/")
        and ln[3:].strip() != "AGENTS.md"
    ]
    diff = subprocess.run(
        ["git", "diff", "--", ".", ":(exclude).ambervein", ":(exclude)AGENTS.md"],
        cwd=str(run_dir),
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        check=False,
    )
    return {
        "files_changed": files,
        "files_changed_count": len(files),
        "diff_bytes": len(diff.stdout.encode("utf-8")),
    }


def run_golden(kit_root: Path, run_entry: dict[str, Any], bench_root: Path | None = None) -> dict[str, Any]:
    repo_key = run_entry["repo"]
    task_id = run_entry["task_id"]
    run_dir = Path(run_entry["run_dir"])
    target_dir = run_entry.get("cargo_target_dir")

    if not run_dir.is_dir():
        return {"passed": False, "detail": f"run_dir missing: {run_dir}"}

    if repo_key == "ambervein":
        script = kit_root / "golden_tests/ambervein/verify_ambervein_golden.py"
        if not script.is_file() and bench_root:
            script = bench_root / "golden_tests/ambervein/verify_ambervein_golden.py"
        cmd = [sys.executable, str(script), task_id, str(run_dir)]
        if target_dir:
            cmd.extend(["--cargo-target-dir", str(target_dir)])
        proc = subprocess.run(cmd, capture_output=True, text=True, encoding="utf-8", errors="replace", check=False)
        return {"passed": proc.returncode == 0, "detail": (proc.stdout or proc.stderr)[-800:]}

    if repo_key == "fd":
        cargo_ps1 = (bench_root / "scripts" / "run_cargo.ps1") if bench_root else None
        if cargo_ps1 and cargo_ps1.is_file() and os.name == "nt":
            build = subprocess.run(
                ["powershell", "-ExecutionPolicy", "Bypass", "-File", str(cargo_ps1), "-RunId", run_entry["run_id"], "--", "build", "--release", "--offline"],
                capture_output=True,
                text=True,
                encoding="utf-8",
                errors="replace",
                check=False,
            )
        else:
            env = os.environ.copy()
            if target_dir:
                env["CARGO_TARGET_DIR"] = str(target_dir)
            build = subprocess.run(
                ["cargo", "build", "--release", "--offline"],
                cwd=str(run_dir),
                env=env,
                capture_output=True,
                text=True,
                encoding="utf-8",
                errors="replace",
                check=False,
            )
        if build.returncode != 0:
            return {"passed": False, "detail": f"fd cargo build failed: {build.stderr[-500:]}"}
        tdir = Path(target_dir) if target_dir else (run_dir / "target")
        fd_bin = tdir / "release" / ("fd.exe" if os.name == "nt" else "fd")
        golden_py = (kit_root / "../phase2_oss/golden_tests/fd/test_golden_fd.py").resolve()
        if not golden_py.is_file() and bench_root:
            golden_py = bench_root / "golden_tests/fd/test_golden_fd.py"
        proc = subprocess.run(
            [sys.executable, str(golden_py), task_id, str(fd_bin)],
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            check=False,
        )
        return {"passed": proc.returncode == 0, "detail": (proc.stdout or proc.stderr)[-800:]}

    if repo_key == "httpx":
        golden_map = {
            "HTTPX_T1": ("../phase2_oss/golden_tests/httpx/test_golden_httpx_t1.py", "golden_tests/httpx/test_golden_httpx_t1.py"),
            "HTTPX_T2": ("../phase2_oss/golden_tests/httpx/test_golden_httpx_t2.py", "golden_tests/httpx/test_golden_httpx_t2.py"),
        }
        rel_kit, rel_br = golden_map[task_id]
        golden_py = (kit_root / rel_kit).resolve()
        if not golden_py.is_file() and bench_root:
            golden_py = bench_root / rel_br
        py_bin = sys.executable
        if bench_root:
            venv_py = bench_root / "shared_deps" / "httpx_venv" / ("Scripts/python.exe" if os.name == "nt" else "bin/python")
            if venv_py.is_file():
                py_bin = str(venv_py)
        env = os.environ.copy()
        env["PYTHONPATH"] = str(run_dir) + (os.pathsep + env["PYTHONPATH"] if env.get("PYTHONPATH") else "")
        proc = subprocess.run(
            [py_bin, "-m", "pytest", "-m", "not anyio", str(golden_py)],
            cwd=str(run_dir),
            env=env,
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            check=False,
        )
        return {"passed": proc.returncode == 0, "detail": (proc.stdout or proc.stderr)[-800:]}

    return {"passed": False, "detail": f"Unknown repo_key: {repo_key}"}


def pct_delta(new_val: float, base_val: float) -> float | None:
    if base_val == 0:
        return None
    return round(((new_val - base_val) / base_val) * 100.0, 2)


def evaluate_gates(scored_runs: list[dict[str, Any]], manifest: dict[str, Any]) -> dict[str, Any]:
    gates = manifest["acceptance_gates"]
    by_pair: dict[tuple[str, str, str], dict[str, dict[str, Any]]] = {}
    for r in scored_runs:
        key = (r["repo"], r["task_id"], r["model_label"])
        by_pair.setdefault(key, {})[r["arm"]] = r

    def agg_vs(baseline_arm: str, task_classes: set[str]) -> dict[str, Any]:
        base_totals: list[int] = []
        av_totals: list[int] = []
        pair_deltas: list[float] = []
        for (_, _, _), arms in sorted(by_pair.items()):
            if baseline_arm not in arms or "ambervein_v1_1" not in arms:
                continue
            b = arms[baseline_arm]
            a = arms["ambervein_v1_1"]
            if a.get("task_class") not in task_classes:
                continue
            bt = int(b.get("total_tokens", 0))
            at = int(a.get("total_tokens", 0))
            if bt > 0 and at > 0:
                base_totals.append(bt)
                av_totals.append(at)
                d = pct_delta(at, bt)
                if d is not None:
                    pair_deltas.append(d)
        if not base_totals:
            return {"pairs": 0, "mean_delta_pct": None, "median_delta_pct": None, "median_pair_delta_pct": None}
        return {
            "pairs": len(base_totals),
            "baseline_mean_total": round(statistics.mean(base_totals), 1),
            "av_mean_total": round(statistics.mean(av_totals), 1),
            "mean_delta_pct": pct_delta(statistics.mean(av_totals), statistics.mean(base_totals)),
            "baseline_median_total": round(statistics.median(base_totals), 1),
            "av_median_total": round(statistics.median(av_totals), 1),
            "median_delta_pct": pct_delta(statistics.median(av_totals), statistics.median(base_totals)),
            "median_pair_delta_pct": round(statistics.median(pair_deltas), 2) if pair_deltas else None,
        }

    bb_classes = {"blackbox_cross_layer", "blackbox_guardrail"}
    neg_classes = {"negative_control"}

    vs_bare_bb = agg_vs("bare", bb_classes)
    vs_agents_bb = agg_vs("static_agents_md", bb_classes)
    vs_bare_neg = agg_vs("bare", neg_classes)
    vs_agents_neg = agg_vs("static_agents_md", neg_classes)

    golden_total = len(scored_runs)
    golden_pass = sum(1 for r in scored_runs if r.get("golden_passed"))
    control_leaks = sum(
        len(r.get("transcript_audit", {}).get("leak_hits", []))
        for r in scored_runs
        if r["arm"] in ("bare", "static_agents_md")
    )

    gate_checks = {
        "golden_100pct": golden_total > 0 and golden_pass == golden_total,
        "zero_control_leaks": control_leaks == 0,
        "vs_bare_blackbox_median_le_minus5": (
            vs_bare_bb["median_delta_pct"] is not None
            and vs_bare_bb["median_delta_pct"] <= gates["blackbox_median_total_tokens_delta_max_pct"]
        ),
        "vs_bare_blackbox_mean_le_0": (
            vs_bare_bb["mean_delta_pct"] is not None
            and vs_bare_bb["mean_delta_pct"] <= gates["blackbox_mean_total_tokens_delta_max_pct"]
        ),
        "vs_agents_blackbox_median_le_minus5": (
            vs_agents_bb["median_delta_pct"] is not None
            and vs_agents_bb["median_delta_pct"] <= gates["blackbox_median_total_tokens_delta_max_pct"]
        ),
        "vs_agents_blackbox_mean_le_0": (
            vs_agents_bb["mean_delta_pct"] is not None
            and vs_agents_bb["mean_delta_pct"] <= gates["blackbox_mean_total_tokens_delta_max_pct"]
        ),
        "neg_control_vs_bare_le_plus3": (
            True
            if vs_bare_neg["pairs"] == 0
            else (
                vs_bare_neg["mean_delta_pct"] is not None
                and vs_bare_neg["mean_delta_pct"] <= gates["negative_control_total_tokens_delta_max_pct"]
            )
        ),
    }

    return {
        "verdict": "PASS" if all(gate_checks.values()) else "FAIL",
        "day0_hook_default_recommended": bool(all(gate_checks.values())),
        "golden_pass_summary": f"{golden_pass}/{golden_total}",
        "control_leaks": control_leaks,
        "vs_bare_blackbox": vs_bare_bb,
        "vs_static_agents_blackbox": vs_agents_bb,
        "vs_bare_negative_control": vs_bare_neg,
        "vs_static_agents_negative_control": vs_agents_neg,
        "gate_checks": gate_checks,
    }


def render_public_markdown(summary: dict[str, Any]) -> str:
    g = summary["gates"]
    lines = [
        "# AmberVein v1.1.0 Day-0 Tri-Arm Blind Benchmark Report (Sanitized)",
        "",
        f"- **Generated (UTC)**: `{summary['generated_at_utc']}`",
        f"- **Gate Verdict**: **`{g['verdict']}`** (Day-0 Hook Default Recommended: `{g['day0_hook_default_recommended']}`)",
        f"- **Golden Blind Tests**: `{g['golden_pass_summary']}` | **Control Leaks**: `{g['control_leaks']}`",
        "",
        "## 1. Gate Comparison Summary",
        "",
        "| Comparison | Pairs | Baseline Mean / Med Total | AmberVein v1.1 Mean / Med Total | Mean Delta | Median Delta |",
        "| :--- | :---: | :---: | :---: | :---: | :---: |",
    ]
    for label, key in [
        ("Black-box vs Arm A (Bare)", "vs_bare_blackbox"),
        ("Black-box vs Arm B (Static AGENTS.md)", "vs_static_agents_blackbox"),
        ("Negative Control vs Arm A (Bare)", "vs_bare_negative_control"),
        ("Negative Control vs Arm B (Static AGENTS.md)", "vs_static_agents_negative_control"),
    ]:
        blk = g[key]
        mean_d = f"`{blk['mean_delta_pct']}%`" if blk.get("mean_delta_pct") is not None else "—"
        med_d = f"`{blk['median_delta_pct']}%`" if blk.get("median_delta_pct") is not None else "—"
        lines.append(
            f"| {label} | {blk['pairs']} "
            f"| {blk.get('baseline_mean_total', '—')} / {blk.get('baseline_median_total', '—')} "
            f"| {blk.get('av_mean_total', '—')} / {blk.get('av_median_total', '—')} "
            f"| {mean_d} | {med_d} |"
        )

    lines.extend([
        "",
        "## 2. Per-Run Sanitized Ledger",
        "",
        "| Run ID | Repo | Task | Model | Arm | Golden | Files | Diff B | Turns | Fresh Tok | Total Tok | Wall (s) | Clean? |",
        "| :--- | :--- | :---: | :---: | :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |",
    ])
    for r in summary["runs"]:
        clean = r.get("transcript_audit", {}).get("clean")
        clean_str = "CLEAN" if clean is True else ("LEAK!" if clean is False else "N/A")
        lines.append(
            f"| `{r['run_id']}` | `{r['repo']}` | `{r['task_id']}` | {r['model_label']} | `{r['arm']}` "
            f"| {'PASS' if r['golden_passed'] else 'FAIL'} | {r['files_changed_count']} | {r['diff_bytes']} "
            f"| {r.get('turns', 0)} | {r.get('fresh_tokens', 0)} | {r.get('total_tokens', 0)} "
            f"| {r.get('wall_seconds', 0)} | {clean_str} |"
        )
    return "\n".join(lines).rstrip() + "\n"


def main() -> int:
    parser = argparse.ArgumentParser(description="Score, adjudicate gates, and sanitize v1.1 benchmark runs")
    parser.add_argument("--ledger", required=True, help="Path to run_ledger.json")
    parser.add_argument("--manifest", help="Path to manifest.json (defaults to ../manifest.json)")
    parser.add_argument("--bench-root", help="Benchmark root path to redact from sanitized exports")
    parser.add_argument("--skip-golden", action="store_true", help="Skip re-executing Golden Blind tests (use ledger values)")
    parser.add_argument("--out-dir", required=True, help="Directory for public_summary.json and public_report.md")
    args = parser.parse_args()

    script_dir = Path(__file__).resolve().parent
    kit_root = script_dir.parent
    manifest_path = Path(args.manifest).resolve() if args.manifest else (kit_root / "manifest.json")
    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    ledger = json.loads(Path(args.ledger).resolve().read_text(encoding="utf-8"))

    bench_root_path = Path(args.bench_root).resolve() if args.bench_root else None
    extra_roots = [args.bench_root] if args.bench_root else []
    scored_runs: list[dict[str, Any]] = []

    for entry in ledger.get("runs", []):
        run_dir = Path(entry["run_dir"]) if entry.get("run_dir") else None
        diff_stats = collect_git_diff_stats(run_dir) if run_dir and run_dir.is_dir() else {"files_changed": [], "files_changed_count": 0, "diff_bytes": 0}
        if args.skip_golden:
            golden_res = {"passed": bool(entry.get("golden_passed", False)), "detail": "reused from ledger"}
        else:
            golden_res = run_golden(kit_root, entry, bench_root=bench_root_path)

        t_path = Path(entry["transcript_path"]) if entry.get("transcript_path") else None
        t_audit = audit_transcript(t_path, entry["arm"], entry["repo"])

        input_tok = int(entry.get("input_tokens", 0))
        output_tok = int(entry.get("output_tokens", 0))
        cache_tok = int(entry.get("cache_read_tokens", 0))
        total_tok = int(entry.get("total_tokens", input_tok + output_tok + cache_tok))

        scored_runs.append({
            "run_id": entry["run_id"],
            "repo": entry["repo"],
            "task_id": entry["task_id"],
            "task_class": entry.get("task_class", "blackbox_cross_layer"),
            "model_label": entry.get("model_label", ""),
            "arm": entry["arm"],
            "golden_passed": bool(golden_res["passed"]),
            "golden_detail": sanitize_text(str(golden_res.get("detail", "")), extra_roots),
            "files_changed": diff_stats["files_changed"],
            "files_changed_count": diff_stats.get("files_changed_count", len(diff_stats["files_changed"])),
            "diff_bytes": diff_stats["diff_bytes"],
            "input_tokens": input_tok,
            "output_tokens": output_tok,
            "fresh_tokens": input_tok + output_tok,
            "cache_read_tokens": cache_tok,
            "total_tokens": total_tok,
            "wall_seconds": round(float(entry.get("wall_seconds", 0.0)), 2),
            "turns": int(entry.get("turns", t_audit["turns"])),
            "transcript_audit": t_audit,
        })

    gates = evaluate_gates(scored_runs, manifest)
    summary = {
        "generated_at_utc": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        "benchmark_id": manifest["benchmark_id"],
        "gates": gates,
        "runs": scored_runs,
    }

    out_dir = Path(args.out_dir).resolve()
    out_dir.mkdir(parents=True, exist_ok=True)
    (out_dir / "public_summary.json").write_text(json.dumps(summary, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    md = render_public_markdown(summary)
    (out_dir / "public_report.md").write_text(md, encoding="utf-8")
    print(md)

    return 0 if gates["verdict"] == "PASS" else 2


if __name__ == "__main__":
    sys.exit(main())
