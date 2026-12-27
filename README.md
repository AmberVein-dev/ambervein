# AmberVein `v1.0.0`

**English** | [简体中文](./README.cn.md) | [Cold-Start Guide](./COLD_START_GUIDE.md) | [Global Rules Template](./GLOBAL_COLLABORATION_RULES.md) | [Benchmarks (Full Report)](./BENCHMARKS.md) | [Changelog](./CHANGELOG.md)

**Help Humans Understand What AI Just Did — Local-First Visual Review Cockpit & Deterministic Guardrail Workbench**

Everyone is building tools to help AI read your code. Almost no one is building tools to help **humans understand what AI just changed** — and stop it from silently breaking your architecture.

AI agents now edit 15 files in two minutes and pass unit tests, leaving humans staring at flat Git diffs with no view of cross-layer blast radius. Worse, agents routinely fall back on training habits and reinvent wheels — even when your repo already has a battle-tested edge-routing engine or shared wrapper, an agent will happily hand-roll raw SVG Bézier curves or raw API calls that pass every test while quietly duplicating core logic, as static `CLAUDE.md` / `.cursor/rules` files rot within days. **AmberVein** flips the workflow around human oversight: **humans inspect cross-layer causality, trace deterministic 1–2 hop blast radius, lock load-bearing invariants (`human_locked`), and roll back violations inside a free, 100% offline desktop cockpit — while AI agents navigate and self-audit through an open-source Rust core (`ambervein-core`) and CLI / 20-tool MCP pipeline (`ambervein-cli`).**

![AmberVein 5-Act Cold-Start Evolution](./docs/assets/cold-start-evolution.gif)

*5-act live evolution on `sharkdp/fd`: cold-start discovery → curated causal spines → deterministic 2-hop blast-radius spotlight → mechanical L2 diff blocker & single-hunk rollback → preview-before-write IDE sync.*

---

## See What AI Changed. Catch What It Broke. Keep Control.

### 1. Trace Cross-Layer Causality & Blast Radius at a Glance
Instead of dumping thousands of unreadable AST nodes, **Declarative Causal Veins (`CausalVein`)** capture 4–8 human-readable architectural backbones across `flow`, `data`, and `deps` perspectives (with **5 structural layouts**: rightward logic, bilateral center, vertical, horizontal, and fishbone) — bridging cross-layer contracts that single-language ASTs miss. Toggle **Changes Only** to spotlight the exact spine touched by your current diff and highlight its **deterministic 1–2 hop downstream Impact Radius** in real time. Every node pins `path#symbol`, verified by Rust at zero LLM tokens so dead paths immediately flip to `[STALE]`.

![AmberVein Causal Vein Map and 2-Hop Impact Spotlight](./docs/assets/vein-map-spotlight-en.png)

### 2. Don't Trust AI Placebo Summaries — Catch Violations Deterministically in Rust
Asking an LLM to review its own diff produces polite placebo reports. AmberVein runs an **anti-placebo dual-layer model**: humans lock 5–12 load-bearing invariants as `human_locked`, and Rust enforces a **4-Level Git Diff Audit** in milliseconds (workspace, `--staged`, and `--commit`, zero LLM tokens):
- **L1 (Critical, blocking)**: deleted locked anchor or vanished bound symbol.
- **L2 (High, blocking)**: added `+` diff lines hitting literal or `re:<regex>` forbidden patterns, shown inline with a plain-language failure explanation and **one-click single-hunk rollback**.
- **L3 / L4 (Advisory, non-blocking)**: anchor file touched or cross-scope drift outside active todos (with `HEAD`/fingerprint-bound human acknowledgement), plus a multi-source anti-spam **Doc-Drift Radar**.

![AmberVein Guardrail L2 Mechanical Diff Blocker](./docs/assets/guardrail-audit-l2-en.png)

### 3. Human Sovereignty First — Preview-Before-Write Sync to Every AI IDE
AI agents can draft veins, run `discover` to rank candidate anchors, or file non-destructive `retire` proposals — **they can never lock, edit, delete, or unlock a `human_locked` guardrail or vein**. Once you approve rules in the cockpit, **Compile-to-IDE** compiles only fresh locked guardrails and a compact L1 vein index into Cursor `.mdc` (with per-vein `globs`), `CLAUDE.md`, `AGENTS.md`, `GEMINI.md`, or `.agents/rules/ambervein-guardrails.md` inside managed blocks — always showing a full read-only Diff preview first and defaulting to `.git/info/exclude` so your team repo stays clean. Pair it with the Kanban **AI Claim Center** (atomic CAS task claiming + occupied-path collision avoidance) and a read-only **Vein Map Time Machine**.

![AmberVein Human Sovereignty and Preview-Before-Write IDE Sync](./docs/assets/guardrails-ide-sync-en.png)

---

## Positioning: Built for Human Oversight, Not Another Code Search Index

| Dimension | Automated Code Indexing / AST Graph Tools | AmberVein |
| :--- | :--- | :--- |
| **Primary Audience** | **AI reading code** — auto-indexes full-repo symbols for agent lookup | **Humans understanding & governing AI** — visual blast-radius review + mechanical edit guardrails |
| **Granularity** | Full-repo function/call graphs (often thousands of nodes; blind to cross-language IPC/storage contracts) | 4–8 human-readable cross-layer spines + 5–12 `human_locked` load-bearing invariants |
| **After AI Edits Code** | Read-only retrieval; graph goes stale until re-indexed | Zero-token Rust `[STALE]` rot check, L1–L4 Diff blocking, single-hunk rollback, and doc-drift radar |

AmberVein deliberately skips heavy full-repo AST call graphs and **does not replace code search or symbol indexing tools** — they help AI read faster, while AmberVein helps humans verify what AI changed and stop architectural drift. The two layers are naturally complementary.

---

## Four Zero-Egress Security & Trust Commitments

1. **Fully Open & Auditable Core + MCP**: The core engine (`crates/ambervein-core`), CLI & 20-tool MCP server (`crates/ambervein-cli`), and `.ambervein/` data format are licensed under **Apache-2.0** with zero network dependencies and zero `std::net` usage (enforced in CI).
2. **100% Local Offline Desktop by Default (Zero Telemetry, No Login)**: Strict Tauri CSP with zero public outbound domains; the desktop app **never initiates external network requests on startup**. Update checks are strictly manual and degrade silently when offline or unconfigured.
3. **Plaintext Data, Zero Lock-In**: Project metadata is stored in local `ambervein_store.json`, or optionally synced as deterministic `BTreeMap`-sorted Git-friendly JSON under `.ambervein/`. Managed repositories are scanned read-only by default — AmberVein never mutates your source files behind your back.
4. **Preview-Before-Write IDE Rules & Hooks**: Compile-to-IDE rule syncing is off by default and provides a full read-only preview before writing; updates touch only managed blocks while preserving hand-written user rules, with one-click zero-residue uninstall.

---

## Bonus Measured Payoff: Benchmarks (4 Repos · 3 Languages · 44 Clean A/B Runs + 3 Cold Starts)

AmberVein's primary job is **human comprehension and deterministic L1/L2 architecture governance**. As a measured secondary payoff, once humans lock clear cross-layer maps, agents spend far less time blindly grepping across repositories.

Across our in-house Rust + Tauri + React codebase (`AmberVein`) and 3 third-party OSS repositories (`honojs/hono` TS, `encode/httpx` Python, `sharkdp/fd` Rust), spanning **Gemini Neon (High / Medium)** and **Flash (`Hydrogen High`)**, we ran **44 physically isolated, zero-contamination A/B runs** plus **3 full 4-step cold-start sessions** (**44/44** passed builds, unit tests, 4-level guardrail audits, and agent-unseen Golden Blind Tests; **22/22** Control transcripts audited clean with 0% leakage; all Phase 2 OSS prompts, compiled cards, and Golden Blind Tests are published in [`benchmarks/phase2_oss/`](./benchmarks/phase2_oss/README.md)):

| Phase & Scope | Repositories | Model Tier | LLM Turns | Fresh Tokens (Mean / Med) | Total Tokens (Mean / Med) | Wall Time |
| :--- | :--- | :--- | :---: | :---: | :---: | :---: |
| **Phase 1 (20 clean runs)** | `AmberVein` (Rust + Tauri + React) | **Gemini Neon (High)** | **-27.2%** | **-8.7%** / **-48.0%** | **-28.1%** / **-48.2%** | **-14.9%** |
| **Phase 1 (20 clean runs)** | `AmberVein` (Rust + Tauri + React) | **Flash** (`Hydrogen High`) | **-28.3%** | **-31.1%** / **-9.6%** | **-50.4%** / **-27.1%** | **-31.3%** |
| **Phase 2 (16 black-box)** | `encode/httpx` (Py) + `sharkdp/fd` (Rust) | **Gemini Neon (Medium)** | **-27.5%** | **-12.5%** / **-12.1%** | **-19.3%** / **-22.4%** | **-17.2%** |
| **Phase 2 (16 black-box)** | `encode/httpx` (Py) + `sharkdp/fd` (Rust) | **Flash** (`Hydrogen High`) | **-21.3%** | **-11.0%** / **-18.2%** | **-20.4%** / **-34.2%** | **-3.2%** (`fd`: -21.2%) |
| **Phase 2 (All 24 runs)** | `hono` (TS) + `httpx` (Py) + `fd` (Rust) | **Neon-Med / Flash** | **-21.7% / -15.4%** | **-8.8% / -5.0%** | **-16.5% / -13.0%** (Med -26.4% / -22.7%) | **-12.9% / -1.5%** |

- **Cross-Tier Matchup**: At 100% Golden Blind parity in Phase 1, lightweight **Flash + AmberVein** outperformed bare **Neon-High** on Total Tokens (**-13.9% mean / -29.3% median**), Fresh Tokens (**-16.0% mean / -34.8% median**), and Wall Time (**-32.6%**).
- **Cold-Start Cost & Break-Even**: Cold-starting an unseen TS/Python/Rust repo averaged **~2.4 min / 87.8k Fresh / 579.8k Total Tokens** for the core AI engine (`Phase A1`, **0 STALE / 0 false positives**; **826.2k** for the full 4-step SOP with human visual canvas polish), breaking even in **~2.5 tasks on Neon-Med** and **~1 task (0.9) on Flash** on pure black-box workloads.
- **Conservative Lower Bound**: To prevent hook leakage into concurrent Control runs, IDE lifecycle hooks were intentionally disabled — Treatment agents spent 1–3 explicit CLI tool turns per run (`ambervein-cli`), all counted in the numbers above. Production IDE hook deployments run out-of-band without extra tool turns.
- Full 44-run raw tables, negative controls (`T4` micro-edit & path-hinted `hono T1` overhead), variance notes, and all 6 pre-fix pilot/smoke runs are disclosed in **[BENCHMARKS.md](./BENCHMARKS.md)**.

---

## Open Core Licensing Boundary

- **Open-Source Core (`Apache-2.0`)**: `crates/ambervein-core`, `crates/ambervein-cli` (CLI & 20-tool MCP server, cross-platform across **Windows / macOS / Linux**), and the `.ambervein/` collaborative data specification.
- **Desktop Application (Currently Closed-Source, Free Distribution)**: Native desktop workbench distributed as prebuilt **Windows (`x86_64` NSIS / MSI)** installers in `v1.0.0` (with `SHA256SUMS.txt` verification checksums; macOS desktop release planned after hardware QA and Apple notarization).

## Quick Start & Building from Source

- **Desktop App & Prebuilt CLI (Recommended)**: Download the **Windows** desktop installer (`.exe` / `.msi`) or standalone cross-platform `ambervein-cli` archive (**Windows / macOS / Linux**) from GitHub Releases and verify `SHA256SUMS.txt`.
- **Onboard Your First Project (5–10 Min)**: Follow the bilingual **[New Project Cold-Start Guide (EN / 中文)](./COLD_START_GUIDE.md)** (copy-paste MCP 4-Step SOP prompt or pure CLI commands, human lock review, and Compile-to-IDE setup).
- **Build Open-Source Core & CLI / MCP from Source**:
  ```bash
  # 1. Run Rust tests and zero-warning Clippy checks
  cargo test --workspace --locked
  cargo clippy --workspace --all-targets --locked -- -D warnings

  # 2. Build the release CLI & 20-tool MCP server binary
  cargo build --release --locked -p ambervein-cli
  ```

## AI Integration (CLI & 20-Tool MCP Server)

The desktop **MCP Setup** tab provides one-click copyable setup prompts, standard MCP JSON, and Stdio form fields; standalone / CLI users can also copy the official bilingual **[Global Collaboration Rules Template (EN / 中文)](./GLOBAL_COLLABORATION_RULES.md)** directly. Manual configuration example:

```json
{
  "mcpServers": {
    "ambervein": {
      "command": "<path-to-ambervein-cli>",
      "args": ["mcp"],
      "env": {
        "AMBERVEIN_STORE_PATH": "<path-to-ambervein-store>/ambervein_store.json"
      }
    }
  }
}
```

Zero-scan per-file L2 causal vein matching (supports `--hook-stdin` for `jq`-free cross-platform `PreToolUse` hooks):

```bash
ambervein-cli vein match <project> --path <file_path> --max-chars 2400
ambervein-cli vein match <project> --hook-stdin --max-chars 2400
```

> **MCP Host Token Tip**: Lazy/deferred MCP hosts can mount the full 20-tool server directly with negligible static overhead; on eager full-schema hosts, consider enabling on-demand loading or using the compiled rule card + Hook / `ambervein-cli` zero-MCP-schema workflow (see measured token boundaries in [BENCHMARKS.md](./BENCHMARKS.md#51-production-overhead-boundary-global-rules--mcp-host-types)).
