#!/usr/bin/env python3
"""
Zero-Contamination Pre-Flight Auditor (`verify_clean_env.py`) for AmberVein v1.1 Tri-Arm Benchmarks.

Ensures the isolated benchmark root `<bench_root>` and host user-rule paths will NOT leak
AmberVein instructions, IDE rules, or MCP tools into Arm A (Bare Agent) or Arm B (Static AGENTS.md).
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import subprocess
import sys
from pathlib import Path


FORBIDDEN_BENCH_ROOT_ENTRIES = [
    ".agents",
    ".claude",
    ".cursor",
    ".windsurf",
    "AGENTS.md",
    "CLAUDE.md",
    "GEMINI.md",
    ".ambervein",
]


def check_command(name: str) -> str | None:
    return shutil.which(name)


def main() -> int:
    parser = argparse.ArgumentParser(description="Verify zero-contamination isolation before running v1.1 benchmarks")
    parser.add_argument("--bench-root", required=True, help="Isolated benchmark workspace root directory")
    parser.add_argument("--cli", help="Expected path to ambervein-cli inside/accessible from bench-root")
    parser.add_argument(
        "--allow-global-gemini-md",
        action="store_true",
        help="Warn instead of failing if ~/.gemini/config/GEMINI.md exists (ONLY for dry-run prep, NEVER for official runs)",
    )
    parser.add_argument("--json", action="store_true", help="Emit JSON report")
    args = parser.parse_args()

    bench_root = Path(args.bench_root).resolve()
    errors: list[str] = []
    warnings: list[str] = []
    checks: dict[str, object] = {"bench_root": str(bench_root)}

    if not bench_root.exists():
        errors.append(f"Benchmark root does not exist yet: {bench_root}")
    else:
        leaked = [e for e in FORBIDDEN_BENCH_ROOT_ENTRIES if (bench_root / e).exists()]
        checks["bench_root_leaked_entries"] = leaked
        if leaked:
            errors.append(f"Forbidden rule/config entries present in bench_root: {', '.join(leaked)}")

        # Also check immediate parent directory for accidental .agents/GEMINI.md inheritance
        parent_leaked = [e for e in (".agents", "GEMINI.md", "AGENTS.md", "CLAUDE.md") if (bench_root.parent / e).exists()]
        checks["parent_leaked_entries"] = parent_leaked
        if parent_leaked:
            warnings.append(f"Parent directory {bench_root.parent} contains: {', '.join(parent_leaked)} (verify host does not inherit upward)")

    # Check global user rule file ~/.gemini/config/GEMINI.md
    home = Path.home()
    global_gemini = home / ".gemini" / "config" / "GEMINI.md"
    global_active = global_gemini.is_file() and global_gemini.stat().st_size > 0
    checks["global_gemini_md_active"] = global_active
    if global_active:
        msg = (
            f"Global user rules file is active: {global_gemini}. "
            "Temporarily rename/disable it before running Arm A / Arm B official benchmark waves."
        )
        if args.allow_global_gemini_md:
            warnings.append(msg)
        else:
            errors.append(msg)

    # Check CLI binary
    cli_path: Path | None = None
    if args.cli:
        cli_path = Path(args.cli).resolve()
    else:
        ext = ".exe" if os.name == "nt" else ""
        candidate = bench_root / "bin" / f"ambervein-cli{ext}"
        if candidate.is_file():
            cli_path = candidate

    if not cli_path or not cli_path.is_file():
        errors.append(f"ambervein-cli binary missing (expected at {cli_path or bench_root / 'bin' / 'ambervein-cli'})")
    else:
        proc = subprocess.run([str(cli_path), "--version"], capture_output=True, text=True, check=False)
        checks["cli_version"] = proc.stdout.strip() if proc.returncode == 0 else None
        if proc.returncode != 0:
            errors.append(f"ambervein-cli --version failed: {proc.stderr.strip()}")

    # Check toolchain availability
    tools = {t: check_command(t) for t in ("git", "python", "cargo", "node")}
    checks["toolchain"] = {k: bool(v) for k, v in tools.items()}
    for required in ("git", "python", "cargo"):
        if not tools[required]:
            errors.append(f"Required tool not found on PATH: {required}")

    result = {
        "passed": len(errors) == 0,
        "errors": errors,
        "warnings": warnings,
        "checks": checks,
    }

    if args.json:
        print(json.dumps(result, indent=2, ensure_ascii=False))
    else:
        status = "PASS (CLEAN)" if result["passed"] else "FAIL (CONTAMINATION / MISSING PREREQ)"
        print(f"[verify_clean_env] {status}")
        for w in warnings:
            print(f"  WARN : {w}")
        for e in errors:
            print(f"  ERROR: {e}")

    return 0 if result["passed"] else 1


if __name__ == "__main__":
    sys.exit(main())
