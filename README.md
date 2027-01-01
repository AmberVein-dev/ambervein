# AmberVein `v1.1.0`

**English** | [简体中文](./README.cn.md) | [Cold-Start Guide](./COLD_START_GUIDE.md) | [Global Rules Template](./GLOBAL_COLLABORATION_RULES.md) | [MCP Cookbook](./MCP_INTEGRATION_COOKBOOK.md) | [Benchmarks (116 Clean Runs)](./BENCHMARKS.md) | [Security & Zero-Egress](./SECURITY.md) | [Changelog](./CHANGELOG.md)

**Help humans understand what AI changed — and stop it from silently breaking your core architecture (100% local & offline)**

Everyone is building tools to help AI read your code. The real bottleneck in AI-assisted engineering is simpler: **humans can no longer keep up with what AI just changed.**

An agent can edit 15 files in two minutes and pass every unit test, while a flat Git diff hides the cross-layer blast radius. Worse, agents routinely bypass existing core wrappers and duplicate logic that compiles cleanly while quietly eroding your architecture, as static `CLAUDE.md` / `.cursor/rules` files go stale within days. **AmberVein `v1.1.0`** puts human oversight back in front:

- **Immediate Day-0 Context (`<15ms`, zero repo files)**: Offline static dependency + Git co-change & 90-day rework indexing stored strictly in your OS cache directory (**-17.9% mean tokens vs. bare agents** across 48 pure Day-0 external OSS runs; roughly on par with expert hand-written zero-staleness `AGENTS.md` at -3.1% overall — see benchmark table below).
- **Clear Human Review Cockpit (Free, 100% Offline Desktop)**: Translate live diffs into Feature Flows, press `X` for AI X-Ray to inspect the exact 1–2 hop context fed to the agent, and review a pre-commit handoff brief.
- **Targeted Protection Without Slowing Refactors**: Lock only 5–12 load-bearing invariants (`human_locked`; leave exploration zones open for clean refactoring), enforced deterministically in milliseconds via the Apache-2.0 Rust core (`ambervein-core`) and an ultra-slim 8-tool MCP / CLI (`ambervein-cli`, `9,540 B`).

![AmberVein Cold-Start Denoise & Milestone Convergence](./docs/assets/cold-start-evolution.gif)

*Cold-start on `sharkdp/fd` (`v1.1.0`): raw 76-file physical tree → denoised semantic core skeleton, 3 Feature Flows, and a live Milestone Converge Gate with 1–2 hop impact radar.*

> **Zero manual diagramming or regex writing**: You never hand-pick layouts, `path#symbol` anchors, or regex rules. Click **"Copy AI Organize Prompt"** in the desktop app (or copy the prompt in the Cold-Start Guide) and paste it to your AI agent — **your agent automatically denoises the map, writes aliases, drafts Feature Flows, and proposes core guardrails (with symbols, patterns, and plain-English failure impact)**. You only click **Lock / Dismiss** on the drafts, **Revert Hunk** if a red blocker trips, and **Sync to IDE** after reviewing the read-only diff.

---

## See What AI Changed. Catch What It Broke. Keep Control.

### 1. Three White-Box "Understand AI" Cockpit Windows + Feature Flows
- **See what AI just changed**: Translates your live diff into plain-language feature flows instead of 500 lines of flat diff, folding shared entrypoints honestly without false alarms.
- **See what AI sees (`X` key · AI X-Ray)**: Press `X` on the Vein Map to reveal the exact 1–2 hop static imports, Git co-change contracts, and 90-day rework hotspots injected into your agent (`@AV-SLICE v1`, byte-identical `slice_hash` across CLI/MCP/Desktop), with 5-lens film switching (`auto | flow | data | deps | risk`) and one-click guardrail drafting.
- **See whether the handoff is safe**: Combines L1/L2 mechanical status, 1-second 3-tier collision resolution, and collapsible doc/coverage advisories right in the Commit/Archive view.
- **Dual-Mode Feature Flows (`Overview` vs. `Engineering`)**: Default **Overview** mode distills 3–6 end-to-end user feature flows into 4–6 plain-language steps (AI picks the best diagram layout automatically and folds internal helpers); switch to **Engineering** mode anytime for full `path#symbol` verification rates and zero-token `[DRIFT?]` signals.

![AmberVein AI X-Ray and Feature Flow Spotlight](./docs/assets/xray-and-feature-flow-en.gif)

### 2. Don't Trust AI Placebo Summaries — Catch Violations Deterministically in Rust
Asking an LLM to review its own diff produces polite placebo reports. AmberVein runs an **anti-placebo dual-layer model**: humans lock 5–12 load-bearing invariants as `human_locked` (the **single human lock** across AmberVein — unprotected modules stay free exploration zones where AI refactors boldly without legacy patches), and Rust enforces a **4-Level Git Diff Audit** in milliseconds (workspace, `--staged`, and `--commit`, zero LLM tokens):
- **L1 (Critical, blocking)**: deleted locked anchor or vanished bound symbol (verified with comment/string-stripped `source_lex.rs`, closing Git rename and comment-ghost bypasses).
- **L2 (High, blocking)**: added `+` diff lines (including adjacent 2-line wraps) hitting literal or `re:<regex>` forbidden patterns, shown inline with a plain-language failure explanation, **one-click single-hunk rollback**, or 1-second 3-tier collision resolution.
- **L3 / L4 (Advisory, non-blocking)**: anchor file touched or cross-scope drift outside active todos (with `HEAD+diff` fingerprint-bound local acknowledgement), plus zero-token **Doc-Drift** and uncovered-module reminders.

![AmberVein Guardrail L2 Mechanical Diff Blocker & Single-Hunk Rollback](./docs/assets/guardrail-l2-rollback-en.gif)

### 3. Human Sovereignty First — Preview-Before-Write Sync to Every AI IDE
AI agents can draft veins, run `discover` to rank candidate anchors, or queue replacement drafts into the **Guardrail Focus Deck** (`guardrail(action="propose", supersedes=[...])`) — **they can never lock, edit, delete, or unlock a `human_locked` Architecture Guardrail** (enforced by compile-time `HumanApprovalSeal` and `ChangeActor::Agent`). Once you approve rules in the cockpit, **Compile-to-IDE** compiles only fresh locked guardrails and a compact L1 vein index into Cursor `.mdc` (with per-vein `globs`), `CLAUDE.md`, `AGENTS.md`, `GEMINI.md`, or `.agents/rules/ambervein-guardrails.md` inside managed blocks — always showing a full read-only Diff preview first and defaulting to `.git/info/exclude` so your team repo stays clean.

![AmberVein Human Sovereignty and Preview-Before-Write IDE Sync](./docs/assets/guardrails-ide-sync-en.png)

### 4. Task Board with Bound Living Plans, Final Reviews & Git Commit Traceability
Complex tasks are not isolated Kanban titles. On the **Task Board** (with atomic CAS claiming and `occupied_paths` collision filtering for multi-agent work), any task can carry a bound **Living Plan** so new AI sessions inherit the agreed design automatically. Once completed, one click promotes the Living Plan in place to a **Final Review** and automatically links it to the latest Git HEAD commit — connecting plans, tasks, review verdicts, and exact Git diffs into one auditable trail alongside the read-only **Vein Map Time Machine**.

![AmberVein Task Board Living Plan to Final Review & Git Commit](./docs/assets/kanban-review-commit-en.gif)

---

## Positioning: Built for Human Oversight, Not Another Code Search Index

| Dimension | Automated Code Indexing / AST Graph Tools | AmberVein (`v1.1.0`) |
| :--- | :--- | :--- |
| **Primary Audience** | **AI reading code** — auto-indexes full-repo symbols for agent lookup | **Humans understanding & governing AI** — Day-0 context entry + white-box cockpit + mechanical edit guardrails |
| **Day-0 vs. Curated Layer** | Full-repo function/call graphs (thousands of nodes; blind to cross-language IPC/storage contracts) | `<15ms` zero-config Day-0 static + Git co-change graph (no Tree-sitter/graph DB/local LLM) leading into 3–6 human feature veins + 5–12 `human_locked` invariants |
| **After AI Edits Code** | Read-only retrieval; graph goes stale until re-indexed | Zero-token Rust `[STALE]` & `[DRIFT?]` checks, L1–L4 Diff blocking, single-hunk rollback, and doc-drift radar |

AmberVein deliberately skips heavy full-repo AST call graphs, graph databases, and embedded local LLMs, and **does not replace code search or symbol indexing tools** — they help AI read faster, while AmberVein turns classic static dependencies + Git behavioral mining into a `<15ms`, zero-config, Agent-Native zero-friction entry point leading into human guardrails and a white-box review cockpit.

---

## Four Zero-Egress Security & Trust Commitments

See the verbatim Desktop CSP, capability surface, and verification commands in **[SECURITY.md](./SECURITY.md)**.

1. **Publicly Auditable Open-Source Core & MCP**: The core engine (`crates/ambervein-core`), CLI & 8-tool MCP server (`crates/ambervein-cli`), and `.ambervein/` Schema v3 data format are licensed under **Apache-2.0**, with public CI ([`.github/workflows/ci.yml`](./.github/workflows/ci.yml)) enforcing zero network dependencies and zero `std::net` usage.
2. **Offline-First Desktop Distribution (Currently Closed-Source & Unsigned)**: Packaged with zero public outbound domains in its Tauri CSP, zero telemetry, no login, and manual-only updater (`updater.endpoints: []`); see **[SECURITY.md](./SECURITY.md)** for the exact open-core vs. closed-desktop audit boundary and `SHA256SUMS.txt` verification steps.
3. **Plaintext Data, Zero Lock-In & OS Cache Isolation**: Project metadata lives in local `ambervein_store.json` (Schema v3) or optional deterministic `BTreeMap`-sorted `.ambervein/` JSON; derived Day-0 context caches live strictly in OS `runtime_cache_dir()` and never pollute managed repositories.
4. **Preview-Before-Write IDE Rules & Hooks**: Compile-to-IDE rule syncing is off by default and provides a full read-only preview before writing; updates touch only managed blocks while preserving hand-written user rules, with one-click zero-residue uninstall.

---

## Measured Payoff: Benchmarks (4 Repos · 3 Languages · 116 Clean Runs + 3 Cold Starts)

AmberVein's primary job is **human comprehension and deterministic L1/L2 architecture governance**. As a measured bonus payoff, both its **zero-cold-start Day-0 engine** and curated L1/L2 maps significantly cut blind exploration turns and tokens.

Across `AmberVein` (Rust + Tauri + React) and 3 third-party OSS repos (`honojs/hono` TS, `encode/httpx` Python, `sharkdp/fd` Rust), we ran **116 physically isolated, zero-contamination runs** (**72 v1.1.0 `n=2` tri-arm runs** pitting **Bare Agent** vs. **Expert 0%-Rot Static `AGENTS.md` + grep** vs. **AmberVein v1.1**, plus **44 v1.0 A/B runs** and **3 full 4-step cold starts**). Every clean run passed **116/116 Golden Blind Tests (100%)** with **0 Control transcript leaks**:

| Phase & Scope | Repositories & Mode | Model Tier | Total Tokens vs. Bare (Mean / Med) | vs. Expert Static `AGENTS.md` | Statistical Gate / Notes |
| :--- | :--- | :--- | :---: | :---: | :--- |
| **Phase 3 · v1.1 Black-Box (66 runs, `n=2`)** | `AmberVein` (Full v1.1) + `fd` / `httpx` (**Pure Day-0**) | **Neon-High + Flash** | **-16.3%** / **-14.3%** (`[-24.1%, -6.1%]`) | **-3.1%** / **-2.4%** | **18/22 wins** (`p = 0.0022`) |
| **Phase 3 · Pure Day-0 OSS (48 runs, `n=2`)** | `fd` (Rust) + `httpx` (Py), **0 rules / 0 veins / 0 docs** | **Neon-High + Flash** | **-17.9%** / **-16.8%** (`[-27.4%, -4.0%]`) | **-1.5%** / +3.3% | **14/16 wins** (`p = 0.0021`); `httpx` **8/8 (-27.5%)** |
| **Phase 3 · Flagship Neon (42 runs, `n=2`)** | `AmberVein` + `fd` + `httpx` (black-box) | **Gemini Neon (High)** | **-18.0%** / **-21.4%** (`[-24.6%, -10.6%]`) | **-9.4%** **`[-16.3%, -2.7%]`** | **Statistically beats Expert `AGENTS.md`**; turns **-12.4%** |
| **Phase 3 · Pure Day-0 Neon (24 runs, `n=2`)** | `fd` (Rust) + `httpx` (Py), **Pure Day-0** | **Gemini Neon (High)** | **-23.3%** / **-22.1%** (`[-29.3%, -15.5%]`) | **-13.5%** **`[-22.8%, -4.6%]`** | **8/8 wins vs. Bare** (`p = 0.0039`) |
| **Phase 1–2 · v1.0 Curated (44 runs)** | `AmberVein`, `hono`, `httpx`, `fd` | **Neon (High/Med) & Flash** | **-16.5% to -50.4%** | — | **~27% fewer turns**; core cold-start breaks even in **~1–2.5 tasks** |

- **Offline 3-Repo Calibration (`324` files)**: `cos = 0.40` retains **2.3×–3.2×** more real co-change edges than `0.55` at CLI P95 `<= 1–2 ms`, **0 budget violations**, and **16/16 strict `0 B / 0 tok`** on negative-control `T4`.
- **Full Transparency & Public Repro Kits**: Complete 116-run raw ledgers, honest limitations (including `AV_T4` static card prefix floor and Flash `FD_T1` T3 over-exploration), and all 18 earlier harness-debugging pilot/smoke runs are published in **[BENCHMARKS.md](./BENCHMARKS.md)**, **[`benchmarks/v1_1_day0/`](./benchmarks/v1_1_day0/README.md)**, and **[`benchmarks/phase2_oss/`](./benchmarks/phase2_oss/README.md)**.

---

## Open Core Licensing Boundary

- **Open-Source Core (`Apache-2.0`)**: `crates/ambervein-core`, `crates/ambervein-cli` (CLI & 8-tool MCP server, cross-platform across **Windows / macOS / Linux**), and the `.ambervein/` collaborative data specification (Schema v3).
- **Desktop Application (Currently Closed-Source, Free Distribution)**: Native desktop workbench distributed as prebuilt **Windows (`x86_64` NSIS / MSI)** installers in `v1.1.0` (with `SHA256SUMS.txt` verification checksums; macOS desktop release planned after hardware QA and Apple notarization).

## Quick Start & Building from Source

- **Install Open-Source CLI & 8-Tool MCP via Cargo ([crates.io](https://crates.io/crates/ambervein-cli))**:
  ```bash
  cargo install ambervein-cli
  ```
- **Desktop App & Prebuilt Binaries**: Download the **Windows** desktop installer (`.exe` / `.msi`) or standalone cross-platform `ambervein-cli` archive (**Windows / macOS / Linux**) from GitHub Releases and verify `SHA256SUMS.txt` (see [SECURITY.md](./SECURITY.md)).
- **10-Second Day-0 Tryout (Zero Config, Zero Ledger)**:
  ```bash
  # Build OS-isolated offline Agent Context Graph cache (0 files written to your repo)
  ambervein-cli neural build --repo .
  # Inspect the exact <15ms @AV-SLICE v1 white-box context for any source file
  ambervein-cli vein match --repo . --path src/main.rs --explain
  ```
- **Onboard Your First Project (5–10 Min)**: Follow the bilingual **[New Project Cold-Start Guide (EN / 中文)](./COLD_START_GUIDE.md)** (copy-paste MCP 4-Step SOP prompt or pure CLI commands, human lock review, and Compile-to-IDE setup).
- **Build Open-Source Core & CLI / MCP from Source**:
  ```bash
  # 1. Run Rust tests and zero-warning Clippy checks
  cargo test --workspace --locked
  cargo clippy --workspace --all-targets --locked -- -D warnings

  # 2. Build the release CLI & 8-tool MCP server binary
  cargo build --release --locked -p ambervein-cli
  ```

## AI Integration (CLI & 8-Tool MCP Server)

The desktop **AI / MCP** tab provides one-click copyable setup prompts, standard MCP JSON, and Stdio form fields for the ultra-slim **8-tool MCP surface** (`project`, `vein`, `guardrail`, `git`, `todo`, `review`, `canvas`, `stage`; measured wire size **`9,540 bytes <= 10.5 KB`**, zero bare `object` schemas); standalone / CLI users can also copy the official bilingual **[Global Collaboration Rules Template (EN / 中文)](./GLOBAL_COLLABORATION_RULES.md)** or follow **[MCP_INTEGRATION_COOKBOOK.md](./MCP_INTEGRATION_COOKBOOK.md)**. Manual configuration example:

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

Zero-scan `<15ms` per-file L2 causal vein & Day-0 slice matching (supports `--hook-stdin` for `jq`-free cross-platform `PreToolUse` hooks):

```bash
ambervein-cli vein match <project> --path <file_path> --max-chars 2400
ambervein-cli vein match <project> --hook-stdin --max-chars 2400
```

> **MCP Host Token Tip**: The consolidated 8-tool MCP schema measures **`9,540 bytes`** (`<= 10.5 KB`, ~2.5k tokens even on eager full-schema hosts — 71% smaller than v1.0) with zero bare `object` types; both lazy and eager hosts can mount it cleanly, or pair the compiled rule card with `ambervein-cli` hooks for zero-MCP-schema workflows (see measured token boundaries in [BENCHMARKS.md](./BENCHMARKS.md#61-production-overhead-boundary-global-rules--mcp-host-types)).
