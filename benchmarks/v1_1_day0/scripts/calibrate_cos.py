#!/usr/bin/env python3
"""
AmberVein v1.1 Offline Day-0 Calibration (`cos=0.40` vs `cos=0.55`) & T4 Silence Gate Verifier.

Runs zero-LLM-token deterministic calibration directly against `ambervein-cli` across one or more
repositories, comparing `cos_min_bp=4000` (0.40) vs `cos_min_bp=5500` (0.55) on both `read` and
`edit` hook modes.

For repositories that already contain `.ambervein/` (such as `AmberVein` itself), passing
`--also-simulate-day0` creates a disposable shallow/local git clone in a temp directory with
`.ambervein/` removed (never touching the source repo) so both `v1_1_full` and pure
`day0_zero_coldstart` telemetry can be measured side-by-side.
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from typing import Any

SOURCE_EXTS = {
    ".rs", ".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs",
    ".py", ".pyi", ".go", ".java", ".kt", ".cs", ".c", ".cpp", ".h", ".hpp",
}
IGNORE_DIRS = {
    ".git", ".ambervein", "node_modules", "target", "dist", "build", "out",
    ".venv", "venv", "__pycache__", "vendor", "third_party", "coverage",
    ".next", ".vite", ".turbo", ".cache", "data",
}
EDGE_IMPORT_OUT = 0x01
EDGE_IMPORT_IN = 0x02
EDGE_CO_CHANGE = 0x04
EDGE_TEST_PAIR = 0x08
EDGE_DOC_PAIR = 0x10
EDGE_CROSS_BOUNDARY = 0x20


def find_cli(cli_arg: str | None, repo_root: Path) -> Path:
    if cli_arg:
        p = Path(cli_arg).resolve()
        if p.is_file():
            return p
        raise FileNotFoundError(f"ambervein-cli not found at {p}")
    ext = ".exe" if os.name == "nt" else ""
    candidates = [
        repo_root / "target" / "release" / f"ambervein-cli{ext}",
        repo_root / "target" / "debug" / f"ambervein-cli{ext}",
    ]
    for c in candidates:
        if c.is_file():
            return c
    found = shutil.which("ambervein-cli")
    if found:
        return Path(found)
    raise FileNotFoundError("Could not locate ambervein-cli; pass --cli <path>")


def list_source_files(repo: Path, max_files: int | None = None) -> list[str]:
    files: list[str] = []
    for root, dirs, names in os.walk(repo):
        dirs[:] = sorted(d for d in dirs if d not in IGNORE_DIRS and not d.startswith("."))
        rel_dir = Path(root).relative_to(repo)
        for name in sorted(names):
            ext = Path(name).suffix.lower()
            if ext not in SOURCE_EXTS:
                continue
            if name.endswith((".d.ts", ".min.js", ".generated.rs", ".generated.ts")):
                continue
            rel = (rel_dir / name).as_posix() if str(rel_dir) != "." else name
            files.append(rel)
    if max_files and len(files) > max_files:
        # Deterministic even sampling across sorted tree
        step = len(files) / max_files
        files = [files[int(i * step)] for i in range(max_files)]
    return files


def run_cli_json(cli: Path, args: list[str], env: dict[str, str], cwd: Path) -> dict[str, Any]:
    proc = subprocess.run(
        [str(cli), *args],
        cwd=str(cwd),
        env=env,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        check=False,
    )
    if proc.returncode != 0:
        raise RuntimeError(
            f"CLI failed (rc={proc.returncode}): {' '.join(args)}\nSTDERR: {proc.stderr.strip()}"
        )
    return json.loads(proc.stdout)


def percentile(values: list[float], p: float) -> float:
    if not values:
        return 0.0
    s = sorted(values)
    idx = min(len(s) - 1, max(0, int(round((p / 100.0) * (len(s) - 1)))))
    return float(s[idx])


def calibrate_single_repo(
    cli: Path,
    label: str,
    repo: Path,
    cos_values: list[int],
    modes: list[str],
    t4_paths: list[str],
    spot_paths: list[str],
    max_files: int | None,
    temp_base: Path | None = None,
) -> dict[str, Any]:
    with tempfile.TemporaryDirectory(
        prefix=f"av_cal_{label}_",
        dir=str(temp_base) if temp_base else None,
    ) as tmp:
        tmp_path = Path(tmp)
        env = os.environ.copy()
        env["AMBERVEIN_CACHE_DIR"] = str(tmp_path / "cache")
        env["AMBERVEIN_STATE_DIR"] = str(tmp_path / "state")

        build_info = run_cli_json(cli, ["neural", "build", "--repo", str(repo), "--json"], env, repo)
        source_files = list_source_files(repo, max_files=max_files)
        # Ensure t4_paths and spot_paths are included if they exist
        existing_set = set(source_files)
        for p in [*t4_paths, *spot_paths]:
            if (repo / p).is_file() and p not in existing_set:
                source_files.append(p)
                existing_set.add(p)

        matrix: dict[str, dict[str, Any]] = {}
        spot_samples: dict[str, dict[str, Any]] = {}
        t4_checks: list[dict[str, Any]] = []

        for cos_bp in cos_values:
            for mode in modes:
                key = f"cos_{cos_bp}_{mode}"
                silent_count = 0
                emitted_tokens: list[int] = []
                all_tokens: list[int] = []
                latencies_ms: list[float] = []
                cochange_edges_total = 0
                cross_boundary_edges_total = 0
                files_with_cochange = 0
                files_with_cross_boundary = 0
                files_with_pain = 0
                files_with_law = 0
                files_with_vein = 0
                budget_violations = 0
                max_budget = 220 if mode == "read" else 250

                for rel in source_files:
                    t0 = time.perf_counter()
                    payload = run_cli_json(
                        cli,
                        [
                            "vein", "match", "--explain",
                            "--repo", str(repo),
                            "--tool-mode", mode,
                            "--cos-min-bp", str(cos_bp),
                            "--json",
                            rel,
                        ],
                        env,
                        repo,
                    )
                    wall_ms = (time.perf_counter() - t0) * 1000.0
                    sl = payload["slice"]
                    gate = sl["silence_gate"]
                    tok = int(sl["estimated_tokens"])
                    latencies_ms.append(float(payload.get("elapsed_ms", wall_ms)))
                    all_tokens.append(tok)

                    if gate["silent"]:
                        silent_count += 1
                    else:
                        emitted_tokens.append(tok)
                        if tok > max_budget:
                            budget_violations += 1

                    syns = sl.get("synapses", [])
                    co_edges = [s for s in syns if (int(s.get("kind_mask", 0)) & EDGE_CO_CHANGE) != 0]
                    cb_edges = [s for s in syns if (int(s.get("kind_mask", 0)) & EDGE_CROSS_BOUNDARY) != 0]
                    cochange_edges_total += len(co_edges)
                    cross_boundary_edges_total += len(cb_edges)
                    if co_edges:
                        files_with_cochange += 1
                    if cb_edges:
                        files_with_cross_boundary += 1
                    if sl.get("pains"):
                        files_with_pain += 1
                    if sl.get("laws"):
                        files_with_law += 1
                    if sl.get("veins"):
                        files_with_vein += 1

                    if rel in t4_paths:
                        t4_checks.append({
                            "path": rel,
                            "cos_min_bp": cos_bp,
                            "mode": mode,
                            "silent": bool(gate["silent"]),
                            "estimated_tokens": tok,
                            "passed": bool(gate["silent"] and tok == 0),
                        })

                    if rel in spot_paths and mode == "edit":
                        spot_samples.setdefault(rel, {})[str(cos_bp)] = {
                            "silent": bool(gate["silent"]),
                            "estimated_tokens": tok,
                            "synapses": [
                                {
                                    "path": s["path"],
                                    "tier": s["tier"],
                                    "co_cnt": s["co_cnt"],
                                    "cos_bp": s["cos_bp"],
                                    "kind_mask": s["kind_mask"],
                                }
                                for s in syns
                            ],
                            "pain_count": len(sl.get("pains", [])),
                            "law_count": len(sl.get("laws", [])),
                            "vein_count": len(sl.get("veins", [])),
                            "telegram_preview": sl.get("telegram_preview", ""),
                        }

                n = max(1, len(source_files))
                matrix[key] = {
                    "cos_min_bp": cos_bp,
                    "mode": mode,
                    "files_tested": len(source_files),
                    "silent_count": silent_count,
                    "silence_rate_pct": round((silent_count / n) * 100.0, 2),
                    "emitted_count": len(source_files) - silent_count,
                    "mean_tokens_all": round(statistics.mean(all_tokens), 2) if all_tokens else 0.0,
                    "mean_tokens_emitted": round(statistics.mean(emitted_tokens), 2) if emitted_tokens else 0.0,
                    "p95_tokens_emitted": round(percentile([float(x) for x in emitted_tokens], 95), 2),
                    "max_tokens_emitted": max(emitted_tokens) if emitted_tokens else 0,
                    "budget_cap": max_budget,
                    "budget_violations": budget_violations,
                    "cli_elapsed_ms_p50": round(percentile(latencies_ms, 50), 2),
                    "cli_elapsed_ms_p95": round(percentile(latencies_ms, 95), 2),
                    "files_with_cochange": files_with_cochange,
                    "cochange_edges_total": cochange_edges_total,
                    "files_with_cross_boundary": files_with_cross_boundary,
                    "cross_boundary_edges_total": cross_boundary_edges_total,
                    "files_with_pain": files_with_pain,
                    "files_with_law": files_with_law,
                    "files_with_vein": files_with_vein,
                }

        return {
            "label": label,
            "has_ambervein_truth": (repo / ".ambervein").is_dir(),
            "build": {
                "elapsed_ms": build_info.get("elapsed_ms"),
                "wt_nodes": build_info.get("wt_nodes"),
                "wt_edges": build_info.get("wt_edges"),
                "wt_truncated": build_info.get("wt_truncated"),
                "hist_commits_scanned": build_info.get("hist_commits_scanned"),
                "hist_nodes": build_info.get("hist_nodes"),
                "hist_edges": build_info.get("hist_edges"),
                "pain_hotspots": build_info.get("pain_hotspots"),
            },
            "files_tested": len(source_files),
            "matrix": matrix,
            "t4_checks": t4_checks,
            "t4_all_zero_tokens": all(c["passed"] for c in t4_checks) if t4_checks else None,
            "spot_samples": spot_samples,
        }


def make_day0_temp_clone(src_repo: Path, dst_repo: Path) -> None:
    """Create a disposable copy of `src_repo` with `.ambervein/` and build artifacts omitted.

    Uses pure Python copy (preserving `.git/` for real `git log` behavioral mining) so it works
    reliably across Windows sandboxes without spawning MSYS `sh.exe`.
    """
    skip_dirs = {
        ".ambervein",
        "target",
        "node_modules",
        "dist",
        "build",
        "out",
        "data",
        ".venv",
        "venv",
        "__pycache__",
    }

    def ignore_fn(directory: str, names: list[str]) -> set[str]:
        ignored: set[str] = set()
        for n in names:
            if n in skip_dirs:
                ignored.add(n)
            elif n.endswith(".lock") and Path(directory).name == ".git":
                ignored.add(n)
        return ignored

    shutil.copytree(src_repo, dst_repo, ignore=ignore_fn, symlinks=False, ignore_dangling_symlinks=True)


def render_markdown(report: dict[str, Any]) -> str:
    lines: list[str] = [
        "# AmberVein v1.1 Offline Calibration Report (`cos=0.40` vs `cos=0.55` & T4 Silence Gate)",
        "",
        f"- **Generated (UTC)**: `{report['generated_at_utc']}`",
        f"- **Cosine Candidates**: `{report['cos_values']}` bp (`0.40` vs `0.55`)",
        f"- **Zero-Token Hard Gate (`T4 = 0 tok`)**: `{'PASS' if report['t4_gate_passed'] else 'FAIL'}`",
        "",
        "## 1. Repository-Wide Calibration Matrix",
        "",
        "| Repo Profile | Truth Layer | Mode | `cos_min_bp` | Files | Silence Rate | Mean Tok (All / Emitted) | Max Tok / Cap | Budget Violations | Co-Change Files (Edges) | Cross-Boundary Files (Edges) | Pain Files | CLI P50 / P95 (ms) |",
        "| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |",
    ]
    for repo_res in report["repos"]:
        truth_tag = "Full `.ambervein/`" if repo_res["has_ambervein_truth"] else "Pure Day-0 (0 truth)"
        for _, m in repo_res["matrix"].items():
            lines.append(
                f"| `{repo_res['label']}` | {truth_tag} | `{m['mode']}` | `{m['cos_min_bp']}` "
                f"| {m['files_tested']} | **{m['silence_rate_pct']}%** ({m['silent_count']}/{m['files_tested']}) "
                f"| {m['mean_tokens_all']} / {m['mean_tokens_emitted']} "
                f"| {m['max_tokens_emitted']} / {m['budget_cap']} | {m['budget_violations']} "
                f"| {m['files_with_cochange']} ({m['cochange_edges_total']}) "
                f"| {m['files_with_cross_boundary']} ({m['cross_boundary_edges_total']}) "
                f"| {m['files_with_pain']} | {m['cli_elapsed_ms_p50']} / {m['cli_elapsed_ms_p95']} |"
            )

    lines.extend(["", "## 2. T4 Negative-Control Zero-Token Verification", ""])
    lines.append("| Repo Profile | Target File | Mode | `cos_min_bp` | Silent? | Canonical Tokens | Gate |")
    lines.append("| :--- | :--- | :---: | :---: | :---: | :---: | :---: |")
    for repo_res in report["repos"]:
        for c in repo_res.get("t4_checks", []):
            lines.append(
                f"| `{repo_res['label']}` | `{c['path']}` | `{c['mode']}` | `{c['cos_min_bp']}` "
                f"| `{c['silent']}` | `{c['estimated_tokens']}` | **{'PASS' if c['passed'] else 'FAIL'}** |"
            )

    lines.extend(["", "## 3. Spot-Check Diff (`cos=4000` vs `cos=5500` on Edit Mode)", ""])
    for repo_res in report["repos"]:
        spots = repo_res.get("spot_samples", {})
        if not spots:
            continue
        lines.append(f"### `{repo_res['label']}`")
        for path, by_cos in spots.items():
            s40 = by_cos.get("4000", {})
            s55 = by_cos.get("5500", {})
            syn40 = ", ".join(f"`{x['path']}`(co={x['co_cnt']},cos={x['cos_bp']})" for x in s40.get("synapses", [])) or "(none)"
            syn55 = ", ".join(f"`{x['path']}`(co={x['co_cnt']},cos={x['cos_bp']})" for x in s55.get("synapses", [])) or "(none)"
            lines.append(f"- **`{path}`**")
            lines.append(f"  - `cos=0.40`: `{s40.get('estimated_tokens', 0)} tok` | synapses: {syn40}")
            lines.append(f"  - `cos=0.55`: `{s55.get('estimated_tokens', 0)} tok` | synapses: {syn55}")
        lines.append("")

    return "\n".join(lines).rstrip() + "\n"


def main() -> int:
    parser = argparse.ArgumentParser(description="Offline cos=0.40 vs 0.55 calibration for AmberVein v1.1")
    parser.add_argument("--cli", help="Path to ambervein-cli binary")
    parser.add_argument(
        "--repo",
        action="append",
        required=True,
        help="Target repository in `label=path` format (repeatable)",
    )
    parser.add_argument(
        "--also-simulate-day0",
        action="store_true",
        help="For repos containing `.ambervein/`, also measure a disposable clone with `.ambervein/` stripped",
    )
    parser.add_argument("--cos", default="4000,5500", help="Comma-separated cos_min_bp values")
    parser.add_argument("--modes", default="read,edit", help="Comma-separated hook tool modes")
    parser.add_argument("--max-files", type=int, default=None, help="Optional cap on sampled files per repo")
    parser.add_argument("--t4-path", action="append", default=[], help="Relative path expected to stay 0 tok")
    parser.add_argument("--spot-path", action="append", default=[], help="Relative path to record detailed diff")
    parser.add_argument("--temp-dir", help="Optional base directory for temporary caches/clones")
    parser.add_argument("--out-json", help="Write JSON calibration report to path")
    parser.add_argument("--out-md", help="Write Markdown calibration report to path")
    args = parser.parse_args()

    temp_base: Path | None = None
    if args.temp_dir:
        temp_base = Path(args.temp_dir).resolve()
        temp_base.mkdir(parents=True, exist_ok=True)

    script_root = Path(__file__).resolve().parents[3]
    cli = find_cli(args.cli, script_root)
    cos_values = [int(x.strip()) for x in args.cos.split(",") if x.strip()]
    modes = [x.strip() for x in args.modes.split(",") if x.strip()]

    default_t4 = args.t4_path or [
        "web/src/components/kanban/kanbanSearch.ts",
        "web/tests/kanbanSearch.test.ts",
    ]
    default_spots = args.spot_path or [
        "crates/ambervein-core/src/store.rs",
        "crates/ambervein-core/src/git_store.rs",
        "crates/ambervein-cli/src/mcp/schema.rs",
        "web/src/api.ts",
        "src/cli.rs",
        "src/fmt/mod.rs",
        "httpx/_client.py",
        "httpx/_decoders.py",
    ]

    results: list[dict[str, Any]] = []
    for item in args.repo:
        if "=" not in item:
            raise ValueError(f"--repo must be `label=path`, got: {item}")
        label, raw_path = item.split("=", 1)
        repo_path = Path(raw_path).resolve()
        if not repo_path.is_dir():
            raise FileNotFoundError(f"Repository directory does not exist: {repo_path}")

        res = calibrate_single_repo(
            cli, label, repo_path, cos_values, modes, default_t4, default_spots, args.max_files, temp_base=temp_base
        )
        results.append(res)

        if args.also_simulate_day0 and (repo_path / ".ambervein").is_dir():
            with tempfile.TemporaryDirectory(
                prefix=f"av_day0_clone_{label}_",
                dir=str(temp_base) if temp_base else None,
            ) as tmp_clone:
                clone_dir = Path(tmp_clone) / "repo"
                make_day0_temp_clone(repo_path, clone_dir)
                day0_res = calibrate_single_repo(
                    cli,
                    f"{label}_day0_zero_truth",
                    clone_dir,
                    cos_values,
                    modes,
                    default_t4,
                    default_spots,
                    args.max_files,
                    temp_base=temp_base,
                )
                results.append(day0_res)

    t4_checks_all = [c for r in results for c in r.get("t4_checks", [])]
    t4_passed = all(c["passed"] for c in t4_checks_all) if t4_checks_all else True
    budget_ok = all(
        m["budget_violations"] == 0
        for r in results
        for m in r["matrix"].values()
    )

    report = {
        "generated_at_utc": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        "cos_values": cos_values,
        "modes": modes,
        "t4_gate_passed": t4_passed,
        "budget_gate_passed": budget_ok,
        "repos": results,
    }

    md = render_markdown(report)
    if args.out_json:
        out_j = Path(args.out_json)
        out_j.parent.mkdir(parents=True, exist_ok=True)
        out_j.write_text(json.dumps(report, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    if args.out_md:
        out_m = Path(args.out_md)
        out_m.parent.mkdir(parents=True, exist_ok=True)
        out_m.write_text(md, encoding="utf-8")

    print(md)
    if not t4_passed or not budget_ok:
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main())
