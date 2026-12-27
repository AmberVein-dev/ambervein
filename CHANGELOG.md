# Changelog

All notable changes to **AmberVein** (`ambervein-core`, `ambervein-cli`, `.ambervein/` format specification, and Desktop Workbench releases) are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Planned (`v1.0.x` / `v1.1`)
- Automated multi-host Benchmark Runner + static `AGENTS.md` 3-way baseline comparison (`v1.0.1`).
- Modular splitting of large CLI/core source files (`mcp.rs`, `main.rs`, `hygiene.rs`, `guardrails_compiler.rs`) with expanded CLI/MCP contract tests (`v1.0.1`).
- Comment-stripping pass in `symbol_exists_in_text` to eliminate comment-ghost false-alive detections (`v1.0.1`).
- Compact MCP tool profile (`ambervein-cli mcp --profile compact`) for eager full-schema MCP hosts (`v1.1`).
- Git co-change heatmaps in `guardrail discover`, 30-second guardrail proposal inbox, zero-token `[DRIFT?]` semantic radar, vein hygiene budgets, and read-only multi-worktree radar (`v1.1+`).

---

## [1.0.0] - 2026-12-27

Initial public **Open Core** release of **AmberVein** — the human-AI visual architecture bridge and deterministic Rust guardrail workbench.

### Added — Open-Source Core (`Apache-2.0`)
- **Declarative Causal Veins (`CausalVein`)**:
  - 5 structural layout archetypes (`logic`, `bilateral`, `vertical_axis`, `horizontal_axis`, `fishbone`) and 3 architectural perspectives (`flow`, `data`, `deps`).
  - Zero-token Rust `path#symbol` liveness checks (bounded 4 MiB read, zero-AST identifier-boundary matching) with automatic `[STALE]` rot pruning before IDE rule compilation.
  - Progressive L1/L2 context delivery: single-line L1 IDE hot index + zero-scan/zero-git `ambervein-cli vein match` (including `--hook-stdin` for zero-`jq` cross-platform `PreToolUse` hooks and per-session dedup).
  - Pure in-memory deterministic 1–2 hop downstream Impact Radius (`vein impact` / `manage_vein(action="impact")`).
- **Architectural Guardrails & 4-Level Git Diff Audit**:
  - Bounded read-only cold-start static pre-screener (`guardrail discover`) ranking Top 8–12 candidate core anchors by cross-file import fan-in, recent Git churn, and exported entry symbols.
  - 4-level Git diff audit (`guardrail audit`) supporting workspace, `--staged`, `--commit <hash>`, and `--fail-on critical|high|warning|info` (exit code `2`): blocking **L1** (deleted locked anchor / broken bound symbols across all modes, with `diff_truncated` propagation) and **L2** (`+` diff lines matching literal or `re:<regex>` `forbidden_patterns`), plus non-blocking **L3/L4** human review advisories.
  - 4-source anti-spam Doc-Drift Radar (`CausalVein` with Stop-at-First-Doc circuit breaker, `NodeLink`, active `TodoItem.related_docs`, and proximity doc whitelist).
  - Non-destructive human sovereignty: locking is strictly human-only (CLI / Desktop UI); AI via MCP can draft or attach `retire` proposals with `supersedes` chains but cannot lock, modify, delete, or unlock `human_locked` guardrails or causal veins.
- **Compile-to-IDE & Read-Only Hook Templates**:
  - Opt-in one-way compilation (`guardrail sync`) to Cursor `.mdc` (including per-vein `globs`), `CLAUDE.md`, `AGENTS.md`, `GEMINI.md`, and `.agents/rules/ambervein-guardrails.md` inside managed comment blocks, defaulting to `.git/info/exclude` (`local_exclude`), with `--dry-run` preview and zero-residue `uninstall-sync`.
  - Exportable Git `pre-commit` script (`project doctor --print-pre-commit-hook`) and read-only IDE hook templates.
- **Dual-Layer Storage & 20-Tool Stdio MCP Server**:
  - Machine-local `ambervein_store.json` (`CURRENT_SCHEMA_VERSION = 2`) protected by Rust 1.89 std OS advisory file locks (`LockFileEx` / `flock`), paired with optional Git-native `.ambervein/` (`ambervein-git-v1`, 8 deterministic `BTreeMap`-sorted JSON files omitting `root_path`).
  - Cross-platform `ambervein-cli` (**Windows / macOS / Linux**) exposing 12 CLI command groups and a 20-tool JSON-RPC 2.0 stdio MCP server (`ambervein-cli mcp`) with client-aware `guardrails_deduped` handoffs and atomic CAS Multi-Agent Mission Board (`list_claimable`, `claim`, `release`).

### Added — Desktop Workbench (Currently Closed-Source, Free Distribution)
- Native Tauri v2 desktop workbench launching in `v1.0.0` for **Windows (`x86_64` NSIS `.exe` and `.msi`)** with bundled `ambervein-cli.exe` sidecar, native Windows OS locale auto-detection, first-run zero-project onboarding, 6 focused `software_dev` views, visual hunk staging, single-hunk rollback, and a pure in-memory read-only Vein Map Time Machine.
- Zero-egress security posture: strict local-only Tauri CSP (verbatim CSP published in `SECURITY.md`), zero telemetry, no login, and manual-only update checks (`updater.endpoints: []`).

### Added — Documentation, Benchmarks & Release Verification
- Bilingual documentation suite: `README.md`, `README.cn.md`, `COLD_START_GUIDE.md` (EN + ZH 4-step SOP with copy-paste MCP prompts & CLI commands), `GLOBAL_COLLABORATION_RULES.md`, `ARCHITECTURE.md`, `MCP_INTEGRATION_COOKBOOK.md`, `SECURITY.md`, `CONTRIBUTING.md`, and `BENCHMARKS.md`.
- Public Phase 2 OSS benchmark reproduction kit under `benchmarks/phase2_oss/` (`honojs/hono`, `encode/httpx`, `sharkdp/fd` — verbatim prompts, pinned commits, compiled L1/L2 cards, unseen Golden Blind Tests, and bilingual `COLD_START_SOP.md`).
- Hardened 3-OS CI (`ubuntu-latest`, `windows-latest`, `macos-15-intel`) enforcing `cargo test --locked`, `clippy -D warnings`, third-party license whitelist, zero network crates (`cargo tree`), and zero `std::net` source usage, plus MSRV `1.89.0` verification.
- Published 7 verified release artifacts (`AmberVein_1.0.0_x64-setup.exe`, `AmberVein_1.0.0_x64_en-US.msi`, 4 cross-platform `ambervein-cli` archives, and `SHA256SUMS.txt`) with independent VirusTotal scans (`0/63` clean `.msi`, `2/70` `.exe` with 68/70 clean).

[Unreleased]: https://github.com/AmberVein-dev/ambervein/compare/v1.0.0...HEAD
[1.0.0]: https://github.com/AmberVein-dev/ambervein/releases/tag/v1.0.0
