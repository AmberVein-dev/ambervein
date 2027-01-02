# Changelog

All notable changes to **AmberVein** (`ambervein-core`, `ambervein-cli`, `.ambervein/` format specification, and Desktop Workbench releases) are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Planned (`v1.1.5+` / `v1.2+`)
- Read-only M4a multi-worktree collision radar (`HardConflict` / `SameFileOverlap`, free single-repo).
- Windows Authenticode installer code signing & Flash-tier T3 static-import cue softening.
- Local Safety Airbag (`v1.2+`): one-click green checkpoint rollback with migration/DB protection.

---

## [1.1.1] - 2027-01-02

Security dependency hardening and MCP protocol annotation compliance release for `ambervein-core`, `ambervein-cli`, and the Desktop Workbench.

### Security & Dependencies
- **Eliminated 8 transitive/direct dependency CVEs in `ambervein-core`**:
  - Upgraded `zip` from `2.x` (`2.6.1`) to `9.x` (`9.10.1`), clearing 6 advisories (`GHSA-m665-v7pm-7grj`, `RUSTSEC-2026-0369`, `GHSA-q7v9-x93c-xqv3`, `RUSTSEC-2026-0367`, `GHSA-8hxf-qr8p-62x4`, `RUSTSEC-2026-0368`).
  - Upgraded `quick-xml` from `0.37` (`0.37.5`) to `0.42` (`0.42.0`), clearing 2 DoS advisories (`RUSTSEC-2026-0194`, `RUSTSEC-2026-0195`).
  - Adapted `crates/ambervein-core/src/office.rs` to `zip 9` (`Result`-checked entry names) and `quick-xml 0.42` (`xml10_content()`, `Attribute::normalized_value()`, and `Event::GeneralRef` entity/character-reference decoding) with regression tests.

### Added — MCP Protocol Compliance
- **Standard MCP `ToolAnnotations` across all 8 tools (`crates/ambervein-cli/src/mcp/schema.rs`)**:
  - Declared explicit boolean `readOnlyHint`, `destructiveHint`, `idempotentHint`, and `openWorldHint` (`false` across all tools for 100% offline execution) on `project`, `vein`, `guardrail`, `git`, `todo`, `review`, `canvas`, and `stage` while preserving the 8-tool freeze and `<= 10,500 B` wire-size cap.
  - Added full unit-test assertions covering all 4 annotation hints on every MCP tool.

---

## [1.1.0] - 2027-01-01

Major **Human-AI Cockpit & Zero-Cold-Start Day-0** release of **AmberVein** — shrinking MCP wire overhead by 71% (20 → 8 tools), unifying protection around a single `human_locked` lock (`Schema v3`), adding a `<15ms` offline Agent Context Graph that saves ~18% tokens on Day-0 with zero hand-written docs, and placing three white-box "Understand AI" windows at the center of the desktop workbench.

### Added — Open-Source Core & CLI / MCP (`Apache-2.0`)
- **Day-0 Offline Agent Context Graph (`crates/ambervein-core/src/neural/`)**:
  - Zero-token, zero-float `u128` offline indexing (`ambervein-cli neural build [--repo <path>]`) combining static imports (`source_lex.rs`), focused Git co-change (`cos >= 0.40`), and 90-day non-test rework hotspots — stored strictly in OS-isolated `runtime_cache_dir()` with lock-free SWR fallback (`hist-*` / `wt-*`) and `<15ms` `PreToolUse` hook hot paths.
  - Attention-Native `@AV-SLICE v1` projection (`project_neural_slice`) with Recency-Last ordering (`[SYNAPSE|SOFT]` → `[VEIN|INTENT]` → `[PAIN|WARN]` → `[LAW|MUST]`), 65.5%–78.2% silence gating (`T4 = 0 B / 0 tok`), and byte-identical `slice_hash` across CLI (`vein match --explain --repo .`), MCP, HTTP, and Tauri.
  - Multi-lens projection (`SliceLens`: `auto | flow | data | deps | risk`) and Hook tool-mode simulation (`auto | read | edit`).
- **Ultra-Slim 8-Tool MCP Contract & Schema v3 (`<= 10.5 KB`)**:
  - Consolidated the 20-tool MCP surface into **8 domain tools** (`project`, `vein`, `guardrail`, `git`, `todo`, `review`, `canvas`, `stage`) totaling **9,540 bytes** (`bare_objs == 0`, zero hidden actions, 71% wire reduction vs. v1.0.0) with strict `ChangeActor::Agent` / compile-time `HumanApprovalSeal` isolation.
  - Upgraded ledger storage to **`CURRENT_SCHEMA_VERSION = 3`** with automatic `.v2.bak.json` backup migration (`migrations.rs`), retiring parallel node/vein locks so `human_locked` Architecture Guardrails are the single human lock across the entire product.
  - Added `guardrail_inbox.json` sidecar proposal queue (`guardrail(action="propose" | "list_proposals")` and CLI `proposals` / `approve` / `reject`), `resolve_guardrail_collision` (3-tier safety loop), `suggest_guardrail_symbols` (Git rename + diff `+` export suggestions), and `dry_run_forbidden_patterns` (`Anchor Self-Verified ✓`).
- **Zero-Token Anti-Rot & Modular Core Hardening**:
  - Shared `source_lex.rs` comment/string-stripped symbol liveness verification (eliminating comment-ghost false-alive detections), Git rename L1 bypass closure, adjacent 2-line `+` L2 anti-wrap scanning, and unified `rust_facade_owns_submodule` resolution.
  - **BACE-Lite** (`bace.rs`, `vein_anchors.json`) zero-token `[DRIFT?]` semantic radar, leaf-file zero-token auto-subtitles (`auto_subtitle.rs`), deterministic uncovered-module coverage reminders (`vein_coverage.rs`), L0 deterministic doc-drift facts (`hygiene/doc_l0/`), and read-only `doctor_lite.rs` with canonical token budget checks (`4,000 / 1,500 / 1,000`).
  - Modularized `mcp.rs`, `guardrails_compiler.rs`, `hygiene.rs`, and `cli/main.rs` into cohesive submodules with real-process `cli_contract.rs` integration tests.

### Added — Desktop Workbench (Closed-Source, Free Distribution)
- **Three White-Box "Understand AI" Cockpit Windows**:
  - **Window 1 — AI Change Overview Banner (`AiChangeStoryBanner`)**: Translates uncommitted diffs into plain-language feature flows while folding high-degree shared entrypoints (`degree >= 8` or `>= 3` veins) honestly without false alarms.
  - **Window 2 — One-Key AI X-Ray (`X` key, `CanvasNeuralXraySvgLayer` + `XrayInspectorCard`)**: Visualizes 1–2 hop imports, co-change contracts, and 90-day rework hotspots with 5-lens film switching (`auto | flow | data | deps | risk`), coverage badges, and one-click guardrail drafting.
  - **Window 3 — AI Handoff Brief (`AiHandoffBriefCard`)**: Unified pre-commit / archive checkpoint combining L1/L2 mechanical status, 1-second 3-tier collision resolution (`GuardrailCollisionActions`), local `HEAD+diff` acknowledgement fingerprints (`auditAckStore.ts`), and collapsible doc/coverage advisories.
- **Zero-Friction Feature Flows & Guardrail Focus Deck**:
  - Dual-mode Feature Flows: **Overview (default)** for plain-language 4–6 step feature flow diagrams with folded internal helper pills, and **Engineering** mode with full `path#symbol` verification rates and `[DRIFT?]` badges.
  - Chained milestone history stubs (`convergeHistory.ts`) automatically folding completed upstream milestones (`v1.0 (done) → v1.1 (active)`).
  - Streamlined `GuardrailFocusDeck` (12-line code window, L2 dry-run verifier, proposal approval/rejection, single-row green summary when clear) and Kanban multi-agent `occupied_paths` conflict filter.

### Added — Benchmarks, Security & Release Verification
- **v1.1.0 Phase 3 Day-0 Tri-Arm Blind Benchmark (`72 Clean Runs · n=2`)**: Published full reproducibility kit under `benchmarks/v1_1_day0/` (`AmberVein`, `sharkdp/fd`, `encode/httpx` — Bare vs. Expert 0%-rot Static `AGENTS.md` vs. AmberVein v1.1; **72/72 Golden Blind PASS**, **0 leaks**; **-16.3%** vs. Bare `p=0.0022`, **-17.9%** on pure Day-0 OSS `p=0.0021`, and Flagship Neon beating Expert `AGENTS.md` by **-9.4% `[-16.3%, -2.7%]`** / **-13.5%** pure Day-0).
- Published bilingual **`SECURITY.md`** Zero-Egress Transparency Manifest clarifying the publicly auditable open-core CI gates (`.github/workflows/ci.yml`) vs. closed-source desktop distribution declarations, alongside expanded privacy/secret scanning across all public release docs.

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

[Unreleased]: https://github.com/AmberVein-dev/ambervein/compare/v1.1.0...HEAD
[1.1.0]: https://github.com/AmberVein-dev/ambervein/compare/v1.0.0...v1.1.0
[1.0.0]: https://github.com/AmberVein-dev/ambervein/releases/tag/v1.0.0
