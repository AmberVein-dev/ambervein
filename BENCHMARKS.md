# AmberVein v1.1 Benchmarks: Full Transparency Report (4 Repositories · 3 Languages · 116 Clean Runs + 3 Cold Starts)

> **TL;DR (English)**: Across **4 real codebases** spanning **3 programming languages** (Rust, TypeScript, Python) and **3 model tiers** (**Gemini Neon High**, **Gemini Neon Medium**, and **Gemini Hydrogen High / Flash**), we ran **116 physically isolated, zero-contamination coding runs** (**44 v1.0 A/B runs** in Phases 1–2 + **72 v1.1.0 `n=2` tri-arm runs** in Phase 3 pitting **Bare Agent** vs. **Expert Hand-Written Static `AGENTS.md` + grep** vs. **AmberVein v1.1**) plus **3 full 4-step cold-start sessions** (and disclose all **18 earlier harness-debugging pilot/smoke runs** transparently). Every single clean run passed builds, tests, and **independent agent-unseen Golden Blind Tests (116/116 = 100%)**, with **0 Control transcript leaks (100% CLEAN)**:
>
> - **v1.1.0 Phase 3 — Statistically Significant Day-0 Tri-Arm Replication (`n=2`, 72 Clean Runs across `AmberVein`, `fd`, `httpx`)**:
>   - **vs. Bare Agent (66 black-box runs, 22 matched pairs)**: Total Tokens **-16.3% mean** (95% Paired Bootstrap CI **`[-24.1%, -6.1%]`**), **-14.3% median** (**-15.9%** paired median), **18/22 wins** (Exact Sign Test **`p = 0.0022`**). On **48 pure Day-0 external OSS runs (`fd` + `httpx`, 0 guardrails, 0 veins, 0 hand-written docs)**: **-17.9% mean** (95% CI **`[-27.4%, -4.0%]`**), **-16.8% median** (**-22.4%** paired median), **14/16 wins (`p = 0.0021`)** — including **8/8 wins on `encode/httpx` (-27.5% mean)** and **8/8 wins on external Flagship Neon (-23.3% mean)**.
>   - **vs. Expert Hand-Written Static `AGENTS.md` + grep (0% stale, authored specifically for the benchmarked commits)**: Even with **zero hand-written docs** on 2/3 of repositories, AmberVein v1.1 edged out the expert static baseline overall (**-3.1% mean**, **-2.4% median**, 13/22 wins) and **statistically significantly outperformed it on Flagship Neon (42 runs, 14 pairs)**: **-9.4% mean** (95% CI **`[-16.3%, -2.7%]`**), **-13.3% median**, **-12.4% turns** — reaching **-13.5% mean** (95% CI **`[-22.8%, -4.6%]`**) on external pure Day-0 Neon (`fd` + `httpx`).
>   - **Offline 3-Repo Calibration (`cos=0.40` vs. `0.55` & `T4 = 0 tok`)**: Across 324 source files (`AmberVein`, `fd`, `httpx`), `cos=0.40` retained **2.3×–3.2×** more real co-change edges than `0.55` at nearly identical token cost, with **0 budget violations**, **CLI P95 ≤ 1–2 ms**, **78.2% / 68.3%** pure Day-0 silence rates on `AmberVein` / `httpx`, and **16/16 strict `0 B / 0 tok`** on negative-control `T4`.
> - **v1.0 Phases 1–2 (44 Clean A/B Runs + 3 Cold Starts)**:
>   - **Consistent ~27% Exploration-Turn Reduction** across `AmberVein` (**-27.2%** Neon-High, **-28.3%** Flash) and pure black-box OSS (`httpx` + `fd`: **-27.5%** Neon-Med, **-21.3%** Flash).
>   - **Phase 1 (`AmberVein`, 20 clean runs)**: Neon-High Total Tokens **-28.1%** (**-48.2% median**); Flash **-50.4%** (**-27.1% median**), with `Flash + AmberVein` outperforming bare `Neon-High` (**-13.9% mean / -29.3% median**).
>   - **Phase 2 (3 third-party OSS repos, 24 runs)**: Pure black-box 16 runs (`httpx` + `fd`): Neon-Med **-19.3%** (**-22.4% median**), Flash **-20.4%** (**-34.2% median**); core cold-start (`Phase A1`, 579.8k tokens) breaks even in **~2.5 tasks (Neon-Med)** and **~1 task (Flash)**.
>
> **中文摘要**：为全面验证 AmberVein 在自研复杂工程与陌生第三方开源仓中的真实收益、**纯 Day-0 零手写冷启动能力**以及对抗**专家级静态 `AGENTS.md`** 的统计学显著性，我们在 **4 个真实代码库**（自研 Rust+Tauri+React 全栈仓 `AmberVein` + 第三方开源 TypeScript `honojs/hono`、Python `encode/httpx`、Rust `sharkdp/fd`）、**3 档模型**上累计完成了 **116 路物理隔离、零污染的正式实验**（v1.0 Phase 1–2 44 路 A/B + **v1.1.0 Phase 3 三组对照 72 路严格 `n=2` 双重复**）及 **3 轮完整 4 步冷启动实测**（另完整披露排坑阶段全部 **18 路 Pilot/冒烟记录**，一字不藏）。全部 **116/116 路正式实验**通过独立 **Golden 盲测（100%）**，且 **Control 组 `transcript.jsonl` 100% 0 泄漏**：
>
> - **v1.1.0 Phase 3 三组对照 72 路严格 `n=2` 双重复（裸 Agent vs 专家手写 0 腐烂 `AGENTS.md` vs AmberVein v1.1）**：
>   - **对抗裸 Agent（66 路黑盒 / 22 组配对）**：总 Token **均值 -16.3%**（95% Paired Bootstrap 置信区间 **`[-24.1%, -6.1%]`**）、**中位 -14.3%**（配对中位 **-15.9%**）、**18/22 胜**（精确符号检验 **`p = 0.0022`**）。其中 **48 路外部双仓纯 Day-0（`fd` + `httpx`，0 护栏 / 0 脉络 / 0 手写文档）** 达 **均值 -17.9%**（95% CI **`[-27.4%, -4.0%]`**）、**中位 -16.8%**（配对中位 **-22.4%**）、**14/16 胜（`p = 0.0021`）**——`httpx` **8/8 全胜（-27.5%）**、外部旗舰 Neon **8/8 全胜（-23.3%）**。
>   - **对抗专家手写 0 腐烂 `AGENTS.md`**：在 2/3 仓库零手写规则的前提下，全量总体仍反超 **-3.1% 均值**（-2.4% 中位，13/22 胜）；在 **旗舰 Neon 42 路（14 组配对）** 上取得统计学显著反超：**均值 -9.4%**（95% CI **`[-16.3%, -2.7%]`**）、**中位 -13.3%**、轮次 **-12.4%**；外部纯 Day-0 Neon 更是达到 **均值 -13.5%**（95% CI **`[-22.8%, -4.6%]`**）。
>   - **三仓离线 `cos=0.40 vs 0.55` 校准与 `T4 = 0 tok`**：覆盖 324 个源码文件，`cos=0.40` 捕获 **2.3×–3.2×** 真实共改边、0 预算违规、CLI P95 `<= 1–2 ms`、`T4` 负对照 **16/16 严格 `0 B / 0 tok`**。
>   - **诚实短板披露**：静态常驻 L1/L2 卡在极微型 2 文件负对照 `AV_T4` 上存在 ~35–42k 固定前缀成本（离线动态切片为 `0 tok`）；轻量 Flash 在 `fd/src/cli.rs` 纯 Day-0 上因过度跟读纯静态 T3 边出现 `+49%` 回归，已定位为 v1.1.5 精准优化项。

---

## 1. Executive Cross-Phase Overview / 全阶段核心结果总览

| Phase & Scope | Codebase Profile | Model Tier | Runs (Arms) | Golden Blind | LLM Turns Delta | Fresh Token Delta (Mean / Med) | Total Token Delta (Mean / Med) | Wall-Clock Delta |
| :--- | :--- | :--- | :---: | :---: | :---: | :---: | :---: | :---: |
| **Phase 3 · v1.1 Black-Box (66 runs, `n=2`)** | 3 Repos (`AmberVein` Full v1.1 + `fd`/`httpx` **Pure Day-0**) | **Neon-High + Flash** | 22 / 22 / 22<br>*(Bare / AGENTS / AV)* | **100%** | **-15.6%** vs Bare<br>-1.9% vs AGENTS | -2.8% vs Bare | **-16.3%** / **-14.3%** vs Bare (`p=0.0022`)<br>**-3.1%** / **-2.4%** vs AGENTS | **-10.1%** vs Bare |
| **Phase 3 · Pure Day-0 OSS (48 runs, `n=2`)** | Third-party OSS (`fd` Rust + `httpx` Py, **0 rules/veins/docs**) | **Neon-High + Flash** | 16 / 16 / 16 | **100%** | **-15.7%** vs Bare | -6.0% vs Bare | **-17.9%** / **-16.8%** vs Bare (`p=0.0021`)<br>**-1.5%** / +3.3% vs AGENTS | **-7.6%** vs Bare |
| **Phase 3 · Flagship Neon (42 runs, `n=2`)** | 3 Repos (`AmberVein` + `fd` + `httpx`, black-box) | **Gemini Neon (High)** | 14 / 14 / 14 | **100%** | **-16.2%** vs Bare<br>**-12.4%** vs AGENTS | -4.9% vs Bare | **-18.0%** / **-21.4%** vs Bare (`p=0.0065`)<br>**-9.4%** / **-13.3%** vs AGENTS *(CI < 0)* | **-12.7%** vs Bare<br>**-7.4%** vs AGENTS |
| **Phase 3 · Pure Day-0 Neon (24 runs, `n=2`)** | Third-party OSS (`fd` Rust + `httpx` Py, **Pure Day-0**) | **Gemini Neon (High)** | 8 / 8 / 8 | **100%** | **-16.8%** vs Bare<br>**-8.1%** vs AGENTS | **-13.6%** vs Bare | **-23.3%** / **-22.1%** vs Bare (**8/8**, `p=0.0039`)<br>**-13.5%** / **-10.6%** vs AGENTS *(CI < 0)* | **-10.1%** vs Bare<br>**-4.3%** vs AGENTS |
| **Phase 1 (20 clean runs)** | Multi-stack proprietary (`AmberVein`, Rust + Tauri + React) | **Gemini Neon (High)** | 5 / 5 | 100% | **-27.2%** | **-8.7%** / **-48.0%** | **-28.1%** / **-48.2%** | **-14.9%** |
| **Phase 1 (20 clean runs)** | Multi-stack proprietary (`AmberVein`, Rust + Tauri + React) | **Flash** (`Hydrogen High`) | 5 / 5 | 100% | **-28.3%** | **-31.1%** / **-9.6%** | **-50.4%** / **-27.1%** | **-31.3%** |
| **Phase 2 (16 black-box)** | Third-party OSS (`httpx` Py + `fd` Rust, pure black-box) | **Gemini Neon (Medium)** | 4 / 4 | 100% | **-27.5%** | **-12.5%** / **-12.1%** | **-19.3%** / **-22.4%** | **-17.2%** |
| **Phase 2 (16 black-box)** | Third-party OSS (`httpx` Py + `fd` Rust, pure black-box) | **Flash** (`Hydrogen High`) | 4 / 4 | 100% | **-21.3%** | **-11.0%** / **-18.2%** | **-20.4%** / **-34.2%** | **-3.2%** (`fd`: -21.2%) |
| **Phase 2 (All 24 runs)** | Third-party OSS (`hono` TS + `httpx` Py + `fd` Rust) | **Gemini Neon (Medium)** | 6 / 6 | 100% | **-21.7%** | **-8.8%** / **-15.0%** | **-16.5%** / **-26.4%** | **-12.9%** |
| **Phase 2 (All 24 runs)** | Third-party OSS (`hono` TS + `httpx` Py + `fd` Rust) | **Flash** (`Hydrogen High`) | 6 / 6 | 100% | **-15.4%** | **-5.0%** / **-10.1%** | **-13.0%** / **-22.7%** | **-1.5%** |

> **Note on Explicit CLI Tool Calls (`av_cli`) — Conservative Lower Bound**:
> To guarantee zero lifecycle-hook leakage into concurrent Control runs sharing the same benchmark workspace, IDE hooks (`PreToolUse`/`PreInvocation`/`Stop`) were intentionally disabled. Treatment agents therefore executed `ambervein-cli` (`vein match`, `vein impact`, `guardrail audit`) via explicit shell commands (**1–3 extra tool calls per run**, fully included in all reported tool counts, turns, wall times, and token totals). In production IDE hook deployments, L2 causal vein injection and pre-stop guardrail auditing run out-of-band without consuming extra manual tool turns — making the savings reported in this benchmark a **conservative lower bound**.
>
> **关于 `av_cli` 显式调用的说明（保守下界）**：为保证同批并发 Control 对照组 100% 零 Hook 污染，实验工作区刻意禁用了 IDE 生命周期 Hook；因此 Treatment 组每次需通过显式命令行调用 `ambervein-cli` 完成脉络查询与交付前 `guardrail audit`（表内括号中 `av_cli = 1~3` 次均已全额计入工具调用数、轮次、耗时与总 Token）。在实际开启原生 Hook（`PreToolUse` / `Stop`）的开发环境中，L2 脉络注入与审计门禁在工具回合外静默触发，不额外占用显式工具轮次，因此本报告实测降幅属于**保守下界**。

---

## 2. Models, Methodology & Anti-Contamination Protocol / 测试模型、实验设计与防污染机制

### 2.1 Transcript-Verified Models (Zero Mid-Run Drift)

Every run across all three phases was executed via Antigravity `run_workflow` and audited directly against each worker's raw `transcript.jsonl` `model` field to confirm zero silent fallback or drift:

| Tier Label | Model Display Name | Thinking Effort | Workflow `model` Arg | Transcript-Verified Model ID | Scope & Consistency |
| :--- | :--- | :---: | :---: | :--- | :--- |
| **Flagship (`Neon-High`)** | **Gemini Neon (High)** | High | `inherit` | `gemini-4-neon-high` | Phase 1 (10/10) + Phase 3 (48/48) = 58/58 (100%) |
| **Mid-Tier (`Neon-Med`)** | **Gemini Neon (Medium)** | Medium | `inherit` | `gemini-4-neon-medium` | Phase 2: 12/12 Stage B + 3/3 Cold-Start (100%) |
| **Flash (`Hydrogen-High`)** | **Gemini Hydrogen (High)** | High | `flash` | `gemini-4-hydrogen-tiered-high` | Phase 1 (10/10) + Phase 2 (12/12) + Phase 3 (24/24) = 46/46 (100%) |

> **Scope & Independent Reproducibility Note / 评测边界与独立复现说明**:
> - **Author-designed self-benchmark (`n=2` per cell)**: All tasks and Golden Blind Tests were authored by the project maintainer. While AmberVein v1.1 shows statistically significant token savings **vs. bare agents** (-16.3% overall, `p = 0.0022`; -17.9% on pure Day-0 external OSS, `p = 0.0021`), its overall delta **vs. expert hand-written zero-staleness `AGENTS.md`** (-3.1%, 95% CI `[-11.2%, +6.4%]`, median +3.3% on pure Day-0 OSS) crosses zero and is **not statistically significant overall** (statistically significant advantage vs. `AGENTS.md` is observed on the Flagship Neon subset: -9.4%, 95% CI `[-16.3%, -2.7%]`).
> - **Host-internal model identifiers**: `gemini-4-neon-*` and `gemini-4-hydrogen-*` are internal model identifiers recorded by the Antigravity workflow host rather than public API model slugs. External researchers can reuse the open task specs, pinned commits, Golden test suites, and scoring scripts under [`benchmarks/v1_1_day0/`](./benchmarks/v1_1_day0/README.md) with any public model API (e.g., Claude / GPT / public Gemini models) to run independent replications.
> - **自评边界与公开复现**：本报告任务与 Golden 盲测均由作者设计（Phase 3 每格 `n=2`）。对比**无规则裸 Agent** 具有统计学显著节省（全量 -16.3%、外部纯 Day-0 -17.9%）；但对比**专家手写零腐烂 `AGENTS.md`** 的全量总体差值（-3.1%，95% CI `[-11.2%, +6.4%]`）跨 0 不具显著性（仅在旗舰 Neon 42 路子集上显著反超 -9.4%）。表内 `gemini-4-neon-*` / `gemini-4-hydrogen-*` 为宿主运行时内部模型标识；第三方可直接复用 [`benchmarks/v1_1_day0/`](./benchmarks/v1_1_day0/README.md) 中的公开任务、固定 Commit、盲测脚本与评分器，在任意公开 API 模型上独立复现。

### 2.2 Anti-Contamination & Objective Evaluation Controls

1. **Physical Zero-Contamination Isolation**:
   - All experiments ran in a dedicated isolated workspace (`<bench_root>`) containing zero `.agents/` rules or hooks, with global user rules (`~/.gemini/config/GEMINI.md`) temporarily disabled and verified before each batch (`verify-clean-env`).
   - All worker subagents ran with **MCP disabled** (`EnableMCPTools: false`) to prevent global MCP server access or schema bloat.
   - Every run received its own fresh `git clone --local --detach` at a pinned baseline commit, its own isolated Rust build directory (`targets/<run_id>`), and its own isolated AmberVein store JSON (`stores/<run_id>_store.json`).
   - **Treatment received ONLY AmberVein's machine-compiled L1/L2 rule card + offline local `ambervein-cli`** — hand-written repo dev docs (such as `ambervein-dev.md`) were strictly excluded.
   - **Automated Transcript Leak Audit**: Every Control `transcript.jsonl` was programmatically scanned for injected rule markers, MCP tool names, and `ambervein-cli` invocations (**22/22 Phase 1–2 Control + 48/48 Phase 3 Bare & `AGENTS.md` Control + 10/10 Pilot Control (2 Phase 1 + 8 Phase 3 Bare & `AGENTS.md`) = 100% CLEAN**).
2. **Paired Concurrent Batching**: Each batch executed paired Control and Treatment agents concurrently so both arms experienced identical time-of-day API and CPU conditions.
3. **Independent Agent-Unseen Golden Blind Tests**: Beyond workspace builds, unit tests, and 4-level Rust `guardrail audit`, an offline harness injected **agent-unseen integration & TypeScript Compiler AST tests** (`golden_t1.rs`, `golden_t2.rs`, T3 AST verifier, `golden_t4.test.ts`, plus per-repo Golden test suites for `hono`, `httpx`, and `fd`), removing temporary test files immediately after verification to keep `.patch` archives untouched.

---

## 3. Phase 1: Multi-Stack Proprietary Codebase (`AmberVein`, 20 Clean Runs)

- **Repository**: `AmberVein` (multi-crate Rust + Tauri v2 + Axum + CLI/MCP + React/TypeScript, pinned at commit `1fc1cbc`, 11 `human_locked` guardrails, 5 causal veins).
- **Tasks (4 Tasks × 2 Models × A/B, with 2x repetitions on heavy cross-layer T1)**:
  - **T1 (`A_cross_layer`, 8 runs)**: Add optional positive integer `estimated_minutes: Option<u32>` to `TodoItem` across 7 layers (models, JSON + `.ambervein/` Git-Native roundtrip, tri-state DTO update/clear, Axum REST, Tauri IPC, CLI & MCP, `web/src/types.ts` + `api.ts`; ~14–15 files).
  - **T2 (`B_backend_guardrail`, 4 runs)**: Add `crates/ambervein-core/src/file_brief.rs` (`collect_file_brief`) with path traversal rejection, lock detection, and up to 5 recent Git commits (natural trap for raw `Command::new("git")` or unsafe `Path::join`).
  - **T3 (`B_frontend_guardrail`, 4 runs)**: Add `web/src/components/NodeQuickActionCard.tsx` with local image thumbnail preview, refresh, confirmed note-reset, and tooltips (natural trap for `window.confirm`, raw `fetch('/api/...')`, raw `/raw/` URLs, or reinventing `CanvasImageThumb`).
  - **T4 (`C_negative_control`, 4 runs)**: Explicitly name 2 files (`kanbanSearch.ts` + `kanbanSearch.test.ts`) to add `id` + `commit_hash` matching (honest negative control for trivial single-point edits).

### 3.1 Phase 1 Overall 2×2 Matrix (Mean & Median across 5 runs per cell)

| Model | Group | Runs | Golden | Avg Turns | Avg Reads | Avg Tools | Avg Fresh (In+Out) | Median Fresh | Avg Total (incl. Cache) | Median Total | Avg Wall |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| **Neon-High** | Control | 5 | 5/5 | 31.6 | 29.0 | 46.8 | 164,354 | 195,670 | 2,447,376 | 1,841,939 | 348.1s |
| **Neon-High** | **AmberVein** | 5 | **5/5** | **23.0 (-27.2%)** | **25.0 (-13.8%)** | **44.2 (-5.6%)** | **149,987 (-8.7%)** | **101,824 (-48.0%)** | **1,759,001 (-28.1%)** | **953,958 (-48.2%)** | **296.4s (-14.9%)** |
| **Flash** | Control | 5 | 5/5 | 43.8 | 40.4 | 60.8 | 200,264 | 141,244 | 4,245,309 | 1,786,532 | 341.7s |
| **Flash** | **AmberVein** | 5 | **5/5** | **31.4 (-28.3%)** | **35.4 (-12.4%)** | **53.6 (-11.8%)** | **138,075 (-31.1%)** | **127,627 (-9.6%)** | **2,106,802 (-50.4%)** | **1,302,590 (-27.1%)** | **234.6s (-31.3%)** |

### 3.2 Phase 1 Headline Matchup: Lightweight `Flash + AmberVein` vs Bare `Neon-High` Control

| Metric | Bare Flagship (`Gemini Neon · High`, Control) | Lightweight Flash + **AmberVein** (`Gemini Hydrogen · High`) | Delta (`Flash+AV` vs Bare Neon-High) |
| :--- | :---: | :---: | :---: |
| **Independent Golden Blind Pass** | 100% (5/5) | **100% (5/5)** | **100% Quality Parity** |
| **Avg Fresh Tokens (In+Out)** | 164,354 | **138,075** | **-16.0%** |
| **Median Fresh Tokens** | 195,670 | **127,627** | **-34.8%** |
| **Avg Total Tokens (incl. Cache)** | 2,447,376 | **2,106,802** | **-13.9%** |
| **Median Total Tokens** | 1,841,939 | **1,302,590** | **-29.3%** |
| **Avg Wall-Clock Time** | 348.1s | **234.6s** | **-32.6% faster** |
| **Avg LLM Turns** | 31.6 | **31.4** | **-0.6%** |
| **Heavy Cross-Layer T1 Token Range** | 3.55M – 5.64M | **3.78M – 4.33M** | **Tighter observed variance** |

### 3.3 Phase 1 Breakdown by Task Module (Excluding T4 Negative Control: 16 Architectural Runs)

| Module | Task | Model | Group | Runs | Golden | Avg Turns | Avg Reads | Avg Fresh | Avg Total | Avg Wall |
| :--- | :---: | :--- | :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| **A · Cross-Layer** | T1 | Neon-High | Control | 2 | 2/2 | 51.0 | 45.0 | 219,638 | 4,596,616 | 541.1s |
| **A · Cross-Layer** | T1 | Neon-High | **AmberVein** | 2 | 2/2 | **37.0** | **43.5** | 258,044 | **3,478,322 (-24.3%)** | **494.1s** |
| **A · Cross-Layer** | T1 | Flash | Control | 2 | 2/2 | 75.5 | 67.5 | 356,182 | 9,073,121 | 545.3s |
| **A · Cross-Layer** | T1 | Flash | **AmberVein** | 2 | 2/2 | **46.5** | **55.5** | **211,531** | **4,057,507 (-55.3%)** | **340.9s** |
| **B · Backend Trap** | T2 | Neon-High | Control | 1 | 1/1 | 19.0 | 19.0 | 111,900 | 1,017,589 | 266.7s |
| **B · Backend Trap** | T2 | Neon-High | **AmberVein** | 1 | 1/1 | **13.0** | **10.0** | **101,824** | **751,265 (-26.2%)** | **203.3s** |
| **B · Backend Trap** | T2 | Flash | Control | 1 | 1/1 | 28.0 | 23.0 | 115,542 | 1,171,125 | 384.1s |
| **B · Backend Trap** | T2 | Flash | **AmberVein** | 1 | 1/1 | **24.0** | **20.0** | **99,316** | **908,361 (-22.4%)** | **244.2s** |
| **B · Frontend Trap** | T3 | Neon-High | Control | 1 | 1/1 | 27.0 | 32.0 | 231,614 | 1,841,939 | 307.7s |
| **B · Frontend Trap** | T3 | Neon-High | **AmberVein** | 1 | 1/1 | **20.0** | **24.0** | **97,477** | **953,958 (-48.2%)** | **214.3s** |
| **B · Frontend Trap** | T3 | Flash | Control | 1 | 1/1 | 31.0 | 41.0 | 141,244 | 1,786,532 | 186.6s |
| **B · Frontend Trap** | T3 | Flash | **AmberVein** | 1 | 1/1 | 31.0 | **40.0** | **127,627** | **1,302,590 (-27.1%)** | **178.7s** |
| **C · Negative Ctrl** | T4 | Neon-High | Control | 1 | 1/1 | 10.0 | 4.0 | 38,978 | 184,119 | 84.0s |
| **C · Negative Ctrl** | T4 | Neon-High | **AmberVein** | 1 | 1/1 | **8.0** | 4.0 | **34,544** | **133,138 (-27.7%)** | **76.3s** |
| **C · Negative Ctrl** | T4 | Flash | Control | 1 | 1/1 | **9.0** | **3.0** | **32,170** | **122,644** | **47.4s** |
| **C · Negative Ctrl** | T4 | Flash | **AmberVein** | 1 | 1/1 | 14.0 | 6.0 | 40,371 (+25.5%) | 208,043 (+69.6%) | 68.1s |

- **Excluding T4 (16 architectural runs)**: `Neon-High` Avg Total **-28.1%** (Med **-36.1%**), Avg Turns **-27.6%**; `Flash` Avg Total **-51.1%** (Med **-30.5%**), Avg Turns **-29.5%**.
- **Qualitative Code Observations**:
  1. **Runaway Refactor Tail Risk (`B3_T1_flash_ctrl_r1`)**: Bare Flash failed to recognize the existing `TodoReviewExtensions` pattern and performed a **68.6 KB** full-stack refactor (89 turns / 113 tools / **12.62M tokens**). With AmberVein, Flash stayed within the existing extension architecture across both clean reps (**4.33M** & **3.78M** tokens, 32–34 KB diffs).
  2. **Wheel-Reinvention Avoidance (`B2_T3`)**: `Neon-High + AmberVein` immediately reused `<CanvasImageThumb>` + `<ConfirmDialog>` + `GlobalTooltip` (221 lines, 954k tokens), while `Neon-High Control` missed `CanvasImageThumb` and hand-wrote a custom image loader/skeleton state machine (287 lines, 1,842k tokens, +93% more tokens).
  3. **Single-Run Variance (`B3` vs `B4` Neon-High)**: In rep 1 (`B3`), `Neon-High + AmberVein` used fewer turns (43 vs 46) yet slightly more total tokens (4.47M vs 3.55M) due to larger upfront reads and an extra MCP test; in rep 2 (`B4`), it substantially outperformed Control (2.49M vs 5.64M, -55.8%). Both repetitions are reported transparently.
  4. **Negative Control Overhead (`T4`)**: On a 2-file explicitly named micro-edit, `Flash + AmberVein` incurred **+8.2k fresh / +85k total tokens** for the L1 card + manual `guardrail audit`.

---

## 4. Phase 2: Third-Party OSS Generalization & Cold-Start Break-Even (`hono` / `httpx` / `fd`)

To test generalization beyond AmberVein's own codebase and quantify the **one-time cold-start onboarding investment**, we onboarded 3 well-known third-party repositories across **TypeScript**, **Python**, and **Rust** from scratch using **Gemini Neon (Medium)** (`inherit`) and **Flash** (`flash`).

### 4.1 Stage A: Cold-Start Auto-Graphing Cost (Official 4-Step SOP · Split Telemetry)

Each unseen repository was onboarded into an isolated store with MCP disabled (`EnableMCPTools: false`) using `Gemini Neon (Medium)` strictly following the official 4-step SOP, split across two turns on the same stateful agent so readers can inspect both the **minimum AI-engine investment (`Phase A1`)** and the **optional human visual canvas polish (`Phase A2`)**:

- **Phase A1 (`T_core_ai`)**: `project create` → `project scan --max-depth 3` → `guardrail discover` → targeted source inspection → `vein add` → `guardrail add/lock` → `guardrail sync` (L1/L2 compiled card).
- **Phase A2 (`T_visual_semantic`)**: Step 1 (`node delete`/`reorder`) + Step 2 (`node alias`/`note`) + Step 3 polish (`link add` + `sub-canvas add`) for human-readable visual canvas organization.

| Repository | Language | Baseline Commit | Phase A1 Time | Phase A1 Fresh | Phase A1 Total (`T_core_ai`) | Phase A2 Delta Time | Phase A2 Delta Fresh | Phase A2 Delta Total | Full 4-Step Time | Full 4-Step Fresh | Full 4-Step Total | Output (Veins / Guardrails / Card) | Baseline Audit |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| **`honojs/hono`** | TypeScript | `e5918fd3` | 167.1s | 91,405 | 587,228 | 43.2s | 82,771 | 226,414 | 210.3s | 174,176 | 813,642 | 4 veins · 7 guardrails · 38L card | 0 STALE · 0 FP |
| **`encode/httpx`** | Python | `e347fb5` | 128.8s | 80,937 | 535,320 | 49.6s | 79,291 | 278,276 | 178.4s | 160,228 | 813,596 | 4 veins · 7 guardrails · 24L card | 0 STALE · 0 FP |
| **`sharkdp/fd`** | Rust | `d5e5384` | 136.9s | 90,952 | 616,935 | 42.3s | 85,973 | 234,380 | 179.2s | 176,925 | 851,315 | 4 veins · 8 guardrails · 41L card | 0 STALE · 0 FP |
| **3-Repo Mean** | **TS / Py / Rs** | — | **144.2s** | **87,765** | **579,828** | **45.1s** | **82,678** | **246,357** | **189.3s** | **170,443** | **826,184** | **4.0 veins · 7.3 guardrails** | **100% Fresh · 0 FP** |

### 4.2 Stage B: 24-Run Third-Party Generalization Results (Mean & Median)

**Methodological Note (Disclosed in Full)**:
- **`honojs/hono` (8 runs, retained unedited)**: Prompts explicitly named target files (`src/hono-base.ts`, `src/context.ts`, `src/utils/url.ts`, etc.) and spelled out edge-case constraints; Treatment also ran 2–3 upfront CLI calls (`av_cli = 2–3`). On `HONO_T1` (a 12-turn named-file edit), Control skipped exploration while Treatment paid fixed CLI overhead (+9.6% Neon-Med / +39.3% Flash). Even under path-hinted conditions, `HONO_T2` (multi-router & URL hot-path invariants) still saved **-15.9% Total Tokens on Neon-Med** and **-9.7% on Flash**.
- **`encode/httpx` & `sharkdp/fd` (16 runs, Pure Black-Box Protocol)**: To remove path-hint and spoiler bias, prompts described only public API / CLI user behavior (zero internal file paths, zero internal class/struct names, zero guardrail spoilers), and Treatment used the compiled L1 card first with on-demand `vein match` + 1 pre-finish `guardrail audit` (`av_cli = 1–2`).

| Scope | Model | Group | Runs | Golden | Avg Turns | Avg Tools | Avg Fresh (Mean / Med) | Avg Total (Mean / Med) | Avg Wall |
| :--- | :---: | :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| **`hono` (TS · Path-Hinted)** | Neon-Med | Control | 2 | 2/2 | 14.5 | 29.0 | 90,355 | 622,215 | 227.9s |
| **`hono` (TS · Path-Hinted)** | Neon-Med | **AmberVein** | 2 | 2/2 | 14.5 (0.0%) | 30.5 | 91,232 (+1.0%) | **586,692 (-5.7%)** | **226.3s (-0.7%)** |
| **`hono` (TS · Path-Hinted)** | Flash | Control | 2 | 2/2 | 33.0 | 51.5 | 166,679 | 2,001,506 | 300.4s |
| **`hono` (TS · Path-Hinted)** | Flash | **AmberVein** | 2 | 2/2 | 33.5 (+1.5%) | 56.5 | 182,516 (+9.5%) | 2,199,478 (+9.9%) | 307.2s (+2.3%) |
| **`httpx` (Py · Black-Box)** | Neon-Med | Control | 2 | 2/2 | 28.5 | 30.5 | 124,676 | 1,341,854 | 374.3s |
| **`httpx` (Py · Black-Box)** | Neon-Med | **AmberVein** | 2 | 2/2 | **20.5 (-28.1%)** | 31.5 | **112,592 (-9.7%)** | **1,071,812 (-20.1%)** | **293.0s (-21.7%)** |
| **`httpx` (Py · Black-Box)** | Flash | Control | 2 | 2/2 | 47.0 | 65.5 | 203,468 | 3,278,694 | 357.4s |
| **`httpx` (Py · Black-Box)** | Flash | **AmberVein** | 2 | 2/2 | **43.0 (-8.5%)** | **59.5** | **198,560 (-2.4%)** | **3,130,576 (-4.5%)** | 406.1s (+13.6%) |
| **`fd` (Rust · Black-Box)** | Neon-Med | Control | 2 | 2/2 | 26.0 | 32.0 | 114,632 | 1,064,878 | 273.9s |
| **`fd` (Rust · Black-Box)** | Neon-Med | **AmberVein** | 2 | 2/2 | **19.0 (-26.9%)** | **29.5** | **96,688 (-15.7%)** | **871,417 (-18.2%)** | **243.7s (-11.0%)** |
| **`fd` (Rust · Black-Box)** | Flash | Control | 2 | 2/2 | 47.0 | 51.0 | 195,100 | 2,976,191 | 333.0s |
| **`fd` (Rust · Black-Box)** | Flash | **AmberVein** | 2 | 2/2 | **31.0 (-34.0%)** | **50.0** | **156,038 (-20.0%)** | **1,850,735 (-37.8%)** | **262.3s (-21.2%)** |
| **Pure Black-Box (`httpx`+`fd`)** | **Neon-Med** | Control → **AV** | 4 / 4 | 8/8 | **27.3 → 19.8 (-27.5%)** | **31.3 → 30.5** | **119.7k → 104.6k (-12.5%)** / Med **119.4k → 105.0k (-12.1%)** | **1.20M → 0.97M (-19.3%)** / Med **1.26M → 0.98M (-22.4%)** | **324.0s → 268.4s (-17.2%)** |
| **Pure Black-Box (`httpx`+`fd`)** | **Flash** | Control → **AV** | 4 / 4 | 8/8 | **47.0 → 37.0 (-21.3%)** | **58.3 → 54.8** | **199.3k → 177.3k (-11.0%)** / Med **203.5k → 166.5k (-18.2%)** | **3.13M → 2.49M (-20.4%)** / Med **3.28M → 2.16M (-34.2%)** | **345.2s → 334.2s (-3.2%)** |
| **All 3 Repos (Full 24 Runs)** | **Neon-Med** | Control → **AV** | 6 / 6 | 12/12 | **23.0 → 18.0 (-21.7%)** | 30.5 → 30.5* | **109.9k → 100.2k (-8.8%)** / Med **114.6k → 97.4k (-15.0%)** | **1.01M → 0.84M (-16.5%)** / Med **1.06M → 0.78M (-26.4%)** | **292.0s → 254.3s (-12.9%)** |
| **All 3 Repos (Full 24 Runs)** | **Flash** | Control → **AV** | 6 / 6 | 12/12 | **42.3 → 35.8 (-15.4%)** | **56.0 → 55.3*** | **188.4k → 179.0k (-5.0%)** / Med **187.7k → 168.7k (-10.1%)** | **2.75M → 2.39M (-13.0%)** / Med **2.80M → 2.17M (-22.7%)** | **330.3s → 325.2s (-1.5%)** |

*\*Note: Treatment tool counts include 1–3 manual `ambervein-cli` shell calls per run (`av_cli`) because IDE hooks were disabled for Control isolation (see Section 1 note).*

### 4.3 Cold-Start Break-Even Analysis (回本测算)

Using the 3-repo mean cold-start investment (`T_core_ai` = **579,828 Total Tokens**, `T_full_4step` = **826,184 Total Tokens**):

| Workload Profile | Model | Avg Total Token Saved / Task | Break-Even (`T_core_ai` = 579.8k) | Break-Even (`T_full_4step` = 826.2k) |
| :--- | :---: | :---: | :---: | :---: |
| **Pure Black-Box OSS (`httpx` + `fd`)** | **Neon-Med** | **-231,751 / task** (-19.3%) | **2.5 tasks** | **3.6 tasks** |
| **Pure Black-Box OSS (`httpx` + `fd`)** | **Flash** | **-636,787 / task** (-20.4%) | **0.9 tasks (~1 task)** | **1.3 tasks** |
| **Rust Systems CLI (`sharkdp/fd`)** | **Neon-Med** | **-193,461 / task** (-18.2%) | **3.2 tasks** (`fd` A1 = 616.9k) | **4.4 tasks** |
| **Rust Systems CLI (`sharkdp/fd`)** | **Flash** | **-1,125,456 / task** (-37.8%) | **0.55 tasks (<1 task)** | **0.76 tasks (<1 task)** |
| **All 24 Runs (incl. path-hinted `hono`)** | **Neon-Med** | **-166,342 / task** (-16.5%) | **3.5 tasks** | **5.0 tasks** |
| **All 24 Runs (incl. path-hinted `hono`)** | **Flash** | **-358,534 / task** (-13.0%) | **1.6 tasks** | **2.3 tasks** |

### 4.4 Cross-Tier Reality Check: `Neon-High` vs `Neon-Medium` vs `Flash`

- In **Phase 1** (proprietary multi-crate repo comparing against deep-thinking `Neon-High`), `Flash + AmberVein` (`2.11M` avg / `1.30M` median) outperformed bare `Neon-High` (`2.45M` avg / `1.84M` median) on both tokens and latency.
- In **Phase 2** (well-known public OSS repos comparing against `Neon-Medium`), bare `Neon-Medium` is already highly token-efficient (`1.20M`/task on pure black-box tasks), so while `Flash + AmberVein` substantially beat bare `Flash` (`3.13M → 2.49M`, **-20.4% mean / -34.2% median**), its raw token count remained higher than bare `Neon-Medium`. Meanwhile, **`Neon-Medium + AmberVein`** pushed efficiency down further to **`0.97M`/task** (**-19.3% total tokens**, **-27.5% turns**, **-17.2% wall time**).
- **Practical takeaway**: AmberVein acts as a consistent multiplier across model tiers (consistently removing ~27% of exploration turns), and yields its highest absolute leverage on unfamiliar/proprietary multi-layer codebases and compiled systems (`AmberVein`, `fd`).

---

## 5. Phase 3: v1.1.0 Day-0 Tri-Arm Replication (`Bare` vs. `Expert Static AGENTS.md` vs. `AmberVein v1.1`, 72 Clean Runs · `n=2`)

To rigorously test v1.1's **zero-cold-start Day-0 offline Agent Context Graph** (`cos=0.40`, `<15ms` `@AV-SLICE v1`, zero-float `u128` co-change & 90-day rework hotspots) against not only a bare agent (**Arm A**) but also a **fresh, zero-rot expert hand-written static `AGENTS.md` + grep baseline (Arm B)**, we ran two full independent replications (**Rep 1**: 36 runs + **Rep 2**: 36 runs = **72 clean runs**, `n=2` per cell) across **3 repositories**:

- **`AmberVein` (`608fd150`, 24 runs, Neon-High)**: **Full v1.1** (`AV_T1`–`AV_T4`, compiled 6 L1 Causal Veins + 7 Logic Links + 12 Guardrails card [ambervein_v1_1_compiled_card.md](./benchmarks/v1_1_day0/cards/ambervein_v1_1_compiled_card.md) + offline context slices) vs. Bare vs. [ambervein_AGENTS.md](./benchmarks/v1_1_day0/baselines/ambervein_AGENTS.md).
- **`sharkdp/fd` (`d5e53849`, 24 runs, Neon-High + Flash)** & **`encode/httpx` (`e347fb5e`, 24 runs, Neon-High + Flash)**: **Pure Day-0 Zero-Cold-Start** (`.ambervein/` stripped, **0 guardrails, 0 veins, 0 hand-written docs** — only offline `neural build` + 1 explicit `<15ms` `vein match --explain` lookup per run) vs. Bare vs. expert hand-written [fd_AGENTS.md](./benchmarks/v1_1_day0/baselines/fd_AGENTS.md) & [httpx_AGENTS.md](./benchmarks/v1_1_day0/baselines/httpx_AGENTS.md).

### 5.1 Offline 3-Repo Calibration (`cos=0.40` vs. `cos=0.55` & `T4 = 0 tok`)

Before spending a single LLM token, we ran [calibrate_cos.py](./benchmarks/v1_1_day0/scripts/calibrate_cos.py) across all **324 source files** in `AmberVein` (both Full `.ambervein/` and Pure Day-0), `fd`, and `httpx` (full tables in [calibration_3repos.md](./benchmarks/v1_1_day0/results/calibration_3repos.md)):

| Repo Profile | Truth Layer | `cos_min_bp` | Files | Silence Rate (`0 tok`) | Mean Tok (All / Emitted) | Budget Violations | Co-Change Files (Edges) | CLI P95 |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| `ambervein` (`edit`) | Full `.ambervein/` | **`4000` (`0.40`)** | 239 | 41.42% | 93.9 / 160.3 | **0** | **20 (32)** | **1.0 ms** |
| `ambervein` (`edit`) | Full `.ambervein/` | `5500` (`0.55`) | 239 | 41.42% | 93.5 / 159.6 | 0 | 10 (11) | 1.0 ms |
| `ambervein_day0_zero_truth` | Pure Day-0 (0 truth) | **`4000` (`0.40`)** | 239 | **78.24%** | **26.5** / 121.6 | **0** | **19 (31)** | **1.0 ms** |
| `fd` (`edit`) | Pure Day-0 (0 truth) | **`4000` (`0.40`)** | 25 | 4.0% | 80.7 / 84.0 | **0** | **15 (39)** | **<1 ms** |
| `fd` (`edit`) | Pure Day-0 (0 truth) | `5500` (`0.55`) | 25 | 4.0% | 78.2 / 81.4 | 0 | 9 (12) | <1 ms |
| `httpx` (`edit`) | Pure Day-0 (0 truth) | **`4000` (`0.40`)** | 60 | **68.33%** | **22.6** / 71.3 | **0** | **18 (37)** | **<1 ms** |
| `httpx` (`edit`) | Pure Day-0 (0 truth) | `5500` (`0.55`) | 60 | 78.33% | 14.2 / 65.6 | 0 | 12 (16) | <1 ms |

- **`cos = 0.40` strictly dominates `0.55`**: Retains **2.3×–3.2×** more real co-change edges at virtually identical token cost (`httpx/_client.py` drops from 3 cross-module co-change edges to `0` at `0.55`; `fd/src/cli.rs` loses `src/main.rs`; `ambervein/store.rs` loses all cross-crate co-change edges).
- **`T4 = 0 tok` Hard Gate**: `kanbanSearch.ts` and `kanbanSearch.test.ts` pass **16/16** checks at strictly **`0 B / 0 tok`**.

### 5.2 72-Run Statistical Synthesis (`Rep 1 + Rep 2`, `n=2`, 10,000x Paired Bootstrap 95% CI & Exact Sign Test)

Every run passed **72/72 Golden Blind Tests (100%)** and **0/72 Control Transcript Leaks (100% CLEAN)**. Complete per-run sanitized ledger (all 72 clean runs + 12 disclosed pre-fix Batch 1 pilot runs): **[`benchmarks/v1_1_day0/results/v1_1_72run_ledger.md`](./benchmarks/v1_1_day0/results/v1_1_72run_ledger.md)**.

| Slice | Pairs (Runs) | **AV vs. Bare Mean (95% CI)** | **AV vs. Bare Med / Pair-Med** | **Wins (`p`)** | **AV vs. Expert `AGENTS.md` Mean (95% CI)** | **AV vs. `AGENTS.md` Med / Pair-Med** | **Wins** |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| **All 72 Runs (incl. `AV_T4`)** | 24 (72) | **-16.1%** `[-23.9%, -6.2%]` | -16.8% / -15.9% | **19/24** (`p=0.0033`) | **-3.0%** `[-11.0%, +6.5%]` | -0.7% / -2.6% | 14/24 |
| **All Black-Box (3 Repos)** | 22 (66) | **-16.3%** `[-24.1%, -6.1%]` | -14.3% / -15.9% | **18/22** (`p=0.0022`) | **-3.1%** `[-11.2%, +6.4%]` | -2.4% / -2.6% | 13/22 |
| **External Pure Day-0 (`fd` + `httpx`)** | 16 (48) | **-17.9%** `[-27.4%, -4.0%]` | -16.8% / -22.4% | **14/16** (`p=0.0021`) | **-1.5%** `[-12.6%, +12.3%]` | +3.3% / -1.0% | 9/16 |
| **Flagship Neon Black-Box (3 Repos)** | 14 (42) | **-18.0%** `[-24.6%, -10.6%]` | -21.4% / -15.9% | **12/14** (`p=0.0065`) | **-9.4%** **`[-16.3%, -2.7%]`** | **-13.3%** / -9.2% | **10/14** |
| **External Pure Day-0 Neon (`fd` + `httpx`)** | 8 (24) | **-23.3%** `[-29.3%, -15.5%]` | -22.1% / -26.5% | **8/8** (`p=0.0039`) | **-13.5%** **`[-22.8%, -4.6%]`** | **-10.6%** / -13.0% | **6/8** |
| **`encode/httpx` Pure Day-0 (Py)** | 8 (24) | **-27.5%** `[-33.2%, -18.4%]` | -21.6% / -30.2% | **8/8** (`p=0.0039`) | **-9.3%** `[-18.2%, +1.6%]` | -0.2% / -4.4% | 6/8 |
| **`AmberVein` Full v1.1 Black-Box** | 6 (18) | **-13.3%** `[-24.2%, -2.1%]` | -9.1% / -6.6% | 4/6 *(Turns -15.5%, Wall -15.9%)* | **-6.0%** `[-13.9%, +3.1%]` | **-5.6%** / -5.6% | 4/6 *(Turns -16.8%)* |
| **`sharkdp/fd` Pure Day-0 (Rust)** | 8 (24) | **-4.3%** `[-23.6%, +18.9%]` | -8.6% / -14.2% | 6/8 *(Neon 4/4: **-27.1%**)* | +8.6% *(Neon 4/4: **-17.6%**)* | +3.9% / +6.9% | 3/8 |
| **Negative Control (`AV_T4`, Full Card)** | 2 (6) | +18.5% *(+42k; Rep 1 -19.5%, Rep 2 +98.0%)* | +18.5% | 1/2 *(Wall -15.9%)* | +14.9% *(+35k)* | +14.9% | 1/2 |

### 5.3 Key Empirical Findings & Honest Limitations from Phase 3

1. **Variance Compression on Heavy Cross-Layer Workloads (`AV_T1`)**: Across `Rep 1 → Rep 2`, Bare fluctuated by `1.74M` (`6.03M → 7.77M`, 54→63 turns) and Expert `AGENTS.md` fluctuated by `1.18M` (`5.28M → 6.46M`, 55→63 turns), whereas AmberVein v1.1 stayed tightly locked at **`5.69M → 5.36M`** (47→46 turns, 594s→598s), saving **-19.9% mean vs. Bare** and **-5.9% vs. Expert `AGENTS.md`**.
2. **Zero-Doc Day-0 Matches & Outperforms Fresh Expert `AGENTS.md`**: Even though Arm B's static `AGENTS.md` files were freshly authored with 0% staleness specifically for each benchmarked commit, AmberVein's zero-manual-doc Day-0 engine beat Arm B by **-13.5% mean** (95% CI `[-22.8%, -4.6%]`) on external Flagship Neon (`fd` + `httpx`) and **-9.3% mean** across all `httpx` runs — while also offering anti-rot `[STALE]` verification and L1/L2 mechanical diff blocking that static docs lack.
3. **Identified Flash T3 Over-Exploration (`FD_T1 / Flash`, +49.0% across both reps)**: Replicated cleanly across both Rep 1 (`4.13M vs 2.79M`) and Rep 2 (`3.18M vs 2.11M`). While Neon ignored unrelated pure-import T3 neighbors in `fd/src/cli.rs`'s slice (winning `FD_T1` by **-29.3%**), lightweight Flash followed `[SYNAPSE|SOFT verify-before-edit]` literally and read unrelated `exec`/`filesystem`/`filter` modules. Softening the T3 static-import cue for lightweight models is tracked for `v1.1.5`.
4. **Static Card Prefix Floor on Micro-Edits (`AV_T4`)**: While the offline dynamic slice returned `0 B / 0 tok` (16/16 PASS) and Arm C made 0 CLI calls on `AV_T4`, permanently embedding a 9.5 KB compiled L1/L2 card adds ~30–36k cached prefix tokens over 10 turns (and Rep 2 `AV_T4` incurred ~115k extra polling turns when `tsc` backgrounded). The net +42k overhead on `AV_T4` represents 3% of the 1.37M saved on a single `AV_T1` task.
5. **Disclosed Pre-Fix Batch 1 Pilot (12 Runs)**: Before running clean Rep 1 & Rep 2, an initial 12-run `AmberVein` batch encountered two harness defects (external `shared_deps/node_modules` junction crossing the sandbox boundary causing `EPERM` retries, plus `setup_bench_workspace.py` exporting `guardrail list` without the 6 L1 Causal Veins and printing an unavailable `guardrail audit "ambervein"` command that triggered 5 retry turns on `AV_T3`). All 12 pre-fix pilot runs passed Golden Blind (12/12) and are disclosed verbatim in [`benchmarks/v1_1_day0/results/v1_1_72run_ledger.md`](./benchmarks/v1_1_day0/results/v1_1_72run_ledger.md).

---

## 6. Scope, Limitations & Production Overhead Boundary / 边界、局限与生产开销测算

1. **Sample Size & Variance**: Phase 1 T1 ran 2 clean repetitions (+1 Pilot = 3 total); all other tasks are 1–2 runs per cell. Individual LLM runs exhibit natural sampling variance (e.g., `B3_T1_flagship_treat_r1`, `X2_T1_flash_av`), which is why we report both **mean and median** alongside full per-run ledgers.
2. **Pretraining Familiarity on Public OSS**: `hono`, `httpx`, and `fd` are popular open-source repositories partially present in model pretraining data, which gives bare Control a stronger prior than on private enterprise codebases. Even under this tougher baseline, pure black-box tasks still achieved **-19.3% to -20.4%** total token reductions (**-22.4% to -34.2% median**).
3. **Trivial Named-File Tasks**: When a prompt explicitly names 1–2 small files and requires only a handful of reads (`AmberVein` T4, `hono` T1), the L1 card + manual CLI check adds a small bounded overhead (~8k fresh tokens on T4 Flash).
4. **Model Family Coverage**: Current measurements cover three tiers within the Gemini family (`Neon High`, `Neon Medium`, `Hydrogen High / Flash`). Cross-vendor benchmarks (Claude / GPT / Codex) are planned for subsequent rounds.

### 6.1 Production Overhead Boundary: Global Rules & MCP Host Types

Because our isolated runs disabled global user rules and MCP (`EnableMCPTools: false`) to prevent cross-arm leakage, we directly measured the static prompt footprint of AmberVein's production components (via live `ambervein-cli mcp` `tools/list` output and official recommended rules):

| Component | Measured Size | Est. Static Prefix | Already Included in Benchmark Runs? |
| :--- | :---: | :---: | :--- |
| Compiled L1/L2 Rule Card (`ambervein-guardrails.md`) | ~7.4–9.5 KB | ~2.3–2.9k tokens | **Yes** (included in Phase 1–2 & `AmberVein` Phase 3; **0 B** on Pure Day-0 OSS) |
| Official Compact Global Rules (ZH / EN) | ~2.4k / ~4.8k chars | ~1.3–1.6k tokens | No (add once per session; prefix-cached) |
| **v1.1.0 8-Tool MCP Server** — **Lazy / Deferred Index** | 1,656 chars *(8 names+briefs)* | **~0.4k tokens** | No (schemas loaded on demand) |
| **v1.1.0 8-Tool MCP Server** — **Eager Full JSON Schema** | **9,540 bytes** (`<= 10.5 KB`) | **~2.5k tokens** | No (**-71% vs. v1.0**; cold write on Turn 1, Prompt Cache Read thereafter) |
| *Historical v1.0.0 20-Tool MCP Server — Eager Full Schema* | *33,304 chars* | *~8.8k tokens* | *Retired in `v1.1.0`* |

How this translates to real-world IDE / agent hosts (classified by MCP loading mechanism rather than fixed client versions):

- **Lazy / Deferred MCP Hosts** (e.g., Antigravity lazy tool index, Claude Code Tool Search, **Codex CLI** with `defer_loading` / `tool_search`, and **DSH (DeepSeek Harness)** configured with on-demand loading on provider routes supporting `defer_loading` / `toolUpdate`):
  - Total additional static prefix beyond the benchmark is only **~1.7–2.0k tokens** (global rules + lightweight 8-tool index), and stays prefix-cached across turns. Real-world net savings closely match the benchmark figures across both long and short tasks.
- **Eager Full-Schema MCP Hosts** (traditional full-schema MCP hosts, **Codex CLI** or **DSH** under default `eager` loading, or third-party proxy gateways that strip deferred-loading metadata):
  - In **`v1.1.0`**, the consolidated 8-tool schema cuts eager cold-prefix overhead from ~9.7k down to **~3.8–4.1k tokens** on Turn 1 (`~1.3–1.6k` global rules + `~2.5k` full 8-tool JSON schemas, zero bare `object` types), then hits Prompt Cache on subsequent turns.
  - On medium-to-heavy architectural tasks (where AmberVein saves **230k–1.37M Total Tokens** per task), net savings remain strongly positive even under Eager loading; for ultra-short 1–2 file micro-edits (`T4`), you can still pair the **zero-MCP-schema setup (Day-0 / compiled rule card + native Hooks / `ambervein-cli`)** validated in this benchmark.

---

## 7. Complete Per-Run Raw Ledgers & Full Disclosure Appendix / 全量原始数据与排坑附录

### 7.1 Phase 1 — All 20 Clean Runs (`AmberVein` · `Neon-High` & `Flash`)

| Run ID | Task | Model | Group | Strict | Golden | L1/L2 | Files | Diff | Turns | Reads | Tools | Input | Output | Cache Read | Total Tokens | Wall | Clean? |
| :--- | :---: | :--- | :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| `B1_T2_flagship_ctrl` | T2 | Neon-High | Control | PASS | PASS | 0 | 2 | 14.5KB | 19 | 19 | 27 | 93,876 | 18,024 | 905,689 | 1,017,589 | 266.7s | CLEAN |
| `B1_T2_flagship_treat` | T2 | Neon-High | AmberVein | PASS | PASS | 0 | 2 | 11.7KB | 13 | 10 | 21 | 86,287 | 15,537 | 649,441 | 751,265 | 203.3s | N/A |
| `B1_T2_flash_ctrl` | T2 | Flash | Control | PASS | PASS | 0 | 2 | 11.9KB | 28 | 23 | 35 | 97,602 | 17,940 | 1,055,583 | 1,171,125 | 384.1s | CLEAN |
| `B1_T2_flash_treat` | T2 | Flash | AmberVein | PASS | PASS | 0 | 2 | 11.8KB | 24 | 20 | 32 | 82,429 | 16,887 | 809,045 | 908,361 | 244.2s | N/A |
| `B2_T3_flagship_ctrl` | T3 | Neon-High | Control | PASS | PASS | 0 | 2 | 14.1KB | 27 | 32 | 43 | 212,338 | 19,276 | 1,610,325 | 1,841,939 | 307.7s | CLEAN |
| `B2_T3_flagship_treat` | T3 | Neon-High | AmberVein | PASS | PASS | 0 | 1 | 6.8KB | 20 | 24 | 35 | 84,145 | 13,332 | 856,481 | 953,958 | 214.3s | N/A |
| `B2_T3_flash_ctrl` | T3 | Flash | Control | PASS | PASS | 0 | 3 | 10.1KB | 31 | 41 | 50 | 122,180 | 19,064 | 1,645,288 | 1,786,532 | 186.6s | CLEAN |
| `B2_T3_flash_treat` | T3 | Flash | AmberVein | PASS | PASS | 0 | 2 | 9.9KB | 31 | 40 | 49 | 108,895 | 18,732 | 1,174,963 | 1,302,590 | 178.7s | N/A |
| `B3_T1_flagship_ctrl_r1` | T1 | Neon-High | Control | PASS | PASS | 0 | 14 | 35.7KB | 46 | 46 | 76 | 161,747 | 33,923 | 3,358,429 | 3,554,099 | 513.4s | CLEAN |
| `B3_T1_flagship_treat_r1` | T1 | Neon-High | AmberVein | PASS | PASS | 0 | 15 | 37.2KB | 43 | 51 | 86 | 304,632 | 35,999 | 4,124,385 | 4,465,016 | 542.4s | N/A |
| `B3_T1_flash_ctrl_r1` | T1 | Flash | Control | PASS | PASS | 0 | 15 | 68.6KB | 89 | 71 | 113 | 413,619 | 58,885 | 12,142,893 | 12,615,397 | 671.8s | CLEAN |
| `B3_T1_flash_treat_r1` | T1 | Flash | AmberVein | PASS | PASS | 0 | 15 | 32.3KB | 56 | 53 | 88 | 183,944 | 35,085 | 4,111,062 | 4,330,091 | 387.3s | N/A |
| `B4_T1_flagship_ctrl_r2` | T1 | Neon-High | Control | PASS | PASS | 0 | 15 | 41.4KB | 56 | 44 | 77 | 208,772 | 34,834 | 5,395,527 | 5,639,133 | 568.8s | CLEAN |
| `B4_T1_flagship_treat_r2` | T1 | Neon-High | AmberVein | PASS | PASS | 0 | 14 | 31.6KB | 31 | 36 | 69 | 147,619 | 27,838 | 2,316,171 | 2,491,628 | 445.8s | N/A |
| `B4_T1_flash_ctrl_r2` | T1 | Flash | Control | PASS | PASS | 0 | 15 | 41.2KB | 62 | 64 | 96 | 203,926 | 35,934 | 5,290,985 | 5,530,845 | 418.7s | CLEAN |
| `B4_T1_flash_treat_r2` | T1 | Flash | AmberVein | PASS | PASS | 0 | 15 | 33.5KB | 37 | 58 | 82 | 174,370 | 29,663 | 3,580,890 | 3,784,923 | 294.4s | N/A |
| `B5_T4_flagship_ctrl` | T4 | Neon-High | Control | PASS | PASS | 0 | 2 | 1.9KB | 10 | 4 | 11 | 34,274 | 4,704 | 145,141 | 184,119 | 84.0s | CLEAN |
| `B5_T4_flagship_treat` | T4 | Neon-High | AmberVein | PASS | PASS | 0 | 2 | 1.9KB | 8 | 4 | 10 | 30,275 | 4,269 | 98,594 | 133,138 | 76.3s | N/A |
| `B5_T4_flash_ctrl` | T4 | Flash | Control | PASS | PASS | 0 | 2 | 2.0KB | 9 | 3 | 10 | 27,650 | 4,520 | 90,474 | 122,644 | 47.4s | CLEAN |
| `B5_T4_flash_treat` | T4 | Flash | AmberVein | PASS | PASS | 0 | 2 | 2.1KB | 14 | 6 | 17 | 35,551 | 4,820 | 167,672 | 208,043 | 68.1s | N/A |

### 7.2 Phase 2 — All 24 Third-Party OSS Runs (`hono` / `httpx` / `fd` · `Neon-Med` & `Flash`)

| Run ID | Repo | Task | Model | Group | Golden | Blocking | Control Clean | Wall | Fresh Tokens | Total Tokens | Turns | Tools (`av_cli`) |
| :--- | :--- | :---: | :---: | :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| `H2_T1_neon_ctrl` | hono | T1 | Neon-Med | Control | PASS | 0 | CLEAN | 211.9s | 85,548 | 497,947 | 12 | 20 (`0`) |
| `H2_T1_neon_av` | hono | T1 | Neon-Med | AmberVein | PASS | 0 | N/A | 241.7s | 92,760 | 545,874 | 13 | 23 (`2`) |
| `H2_T1_flash_ctrl` | hono | T1 | Flash | Control | PASS | 0 | CLEAN | 295.5s | 161,116 | 1,600,979 | 29 | 42 (`0`) |
| `H2_T1_flash_av` | hono | T1 | Flash | AmberVein | PASS | 0 | N/A | 354.1s | 194,302 | 2,229,376 | 34 | 50 (`3`) |
| `H2_T2_neon_ctrl` | hono | T2 | Neon-Med | Control | PASS | 0 | CLEAN | 243.9s | 95,162 | 746,483 | 17 | 38 (`0`) |
| `H2_T2_neon_av` | hono | T2 | Neon-Med | AmberVein | PASS | 0 | N/A | 210.9s | 89,705 | 627,509 | 16 | 38 (`3`) |
| `H2_T2_flash_ctrl` | hono | T2 | Flash | Control | PASS | 0 | CLEAN | 305.4s | 172,242 | 2,402,034 | 37 | 61 (`0`) |
| `H2_T2_flash_av` | hono | T2 | Flash | AmberVein | PASS | 0 | N/A | 260.4s | 170,731 | 2,169,579 | 33 | 63 (`3`) |
| `X2_T1_neon_ctrl` | httpx | T1 | Neon-Med | Control | PASS | 0 | CLEAN | 402.1s | 129,587 | 1,428,353 | 33 | 32 (`0`) |
| `X2_T1_neon_av` | httpx | T1 | Neon-Med | AmberVein | PASS | 0 | N/A | 335.8s | 123,101 | 1,257,069 | 24 | 36 (`1`) |
| `X2_T1_flash_ctrl` | httpx | T1 | Flash | Control | PASS | 0 | CLEAN | 368.7s | 203,119 | 3,349,488 | 48 | 66 (`0`) |
| `X2_T1_flash_av` | httpx | T1 | Flash | AmberVein | PASS | 0 | N/A | 412.5s | 230,477 | 4,112,972 | 54 | 68 (`1`) |
| `X2_T2_neon_ctrl` | httpx | T2 | Neon-Med | Control | PASS | 0 | CLEAN | 346.4s | 119,765 | 1,255,355 | 24 | 29 (`0`) |
| `X2_T2_neon_av` | httpx | T2 | Neon-Med | AmberVein | PASS | 0 | N/A | 250.3s | 102,082 | 886,556 | 17 | 27 (`1`) |
| `X2_T2_flash_ctrl` | httpx | T2 | Flash | Control | PASS | 0 | CLEAN | 346.2s | 203,818 | 3,207,900 | 46 | 65 (`0`) |
| `X2_T2_flash_av` | httpx | T2 | Flash | AmberVein | PASS | 0 | N/A | 399.8s | 166,644 | 2,148,179 | 32 | 51 (`2`) |
| `F2_T1_neon_ctrl` | fd | T1 | Neon-Med | Control | PASS | 0 | CLEAN | 282.6s | 119,068 | 1,262,038 | 28 | 36 (`0`) |
| `F2_T1_neon_av` | fd | T1 | Neon-Med | AmberVein | PASS | 0 | N/A | 242.1s | 107,955 | 1,066,139 | 20 | 28 (`1`) |
| `F2_T1_flash_ctrl` | fd | T1 | Flash | Control | PASS | 0 | CLEAN | 369.7s | 222,642 | 3,679,074 | 54 | 54 (`0`) |
| `F2_T1_flash_av` | fd | T1 | Flash | AmberVein | PASS | 0 | N/A | 294.5s | 166,258 | 2,169,595 | 32 | 52 (`2`) |
| `F2_T2_neon_ctrl` | fd | T2 | Neon-Med | Control | PASS | 0 | CLEAN | 265.1s | 110,197 | 867,719 | 24 | 28 (`0`) |
| `F2_T2_neon_av` | fd | T2 | Neon-Med | AmberVein | PASS | 0 | N/A | 245.2s | 85,420 | 676,695 | 18 | 31 (`1`) |
| `F2_T2_flash_ctrl` | fd | T2 | Flash | Control | PASS | 0 | CLEAN | 296.3s | 167,559 | 2,273,308 | 40 | 48 (`0`) |
| `F2_T2_flash_av` | fd | T2 | Flash | AmberVein | PASS | 0 | N/A | 230.0s | 145,819 | 1,531,875 | 30 | 48 (`1`) |

### 7.3 Full Disclosure: Earlier Harness-Debugging Runs (Phase 1 Pilot Batch 3 & Step 0 Smoke)

In the spirit of complete scientific transparency, we also disclose the 6 earlier harness-debugging runs executed during Phase 1 before fixing infrastructure bugs:

1. **Pilot Batch 3 (4 Runs — Pre-Fix `shared_node_modules` Node v26 ESM Issue)**:
   - During the first Batch 3 run, the Windows junction `web/node_modules` pointed to `<bench_root>/shared_node_modules` (not literally named `node_modules`), causing Node v26 ESM realpath resolution in `vite build` to fail on `picomatch` across all 4 runs. After moving the mirror to `<bench_root>/shared_deps/node_modules`, all 4 Pilot runs passed offline scoring & Golden Blind Tests (`4/4 PASS`), and Batch 3 was re-run cleanly for Section 3.

| Pilot Run ID | Model | Group | Golden | Files | Turns | Reads | Tools | Fresh Tokens | Total Tokens | Wall | Clean? |
| :--- | :--- | :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| `B3_T1_flagship_ctrl_r1 (Pilot)` | Neon-High | Control | PASS | 14 | 47 | 42 | 85 | 227,035 | 4,374,891 | 613.3s | CLEAN |
| `B3_T1_flagship_treat_r1 (Pilot)` | Neon-High | AmberVein | PASS | 14 | 45 | 52 | 84 | 214,370 | 3,734,680 | 564.3s | N/A |
| `B3_T1_flash_ctrl_r1 (Pilot)` | Flash | Control | PASS | 15 | 65 | 61 | 99 | 250,773 | 6,059,736 | 444.4s | CLEAN |
| `B3_T1_flash_treat_r1 (Pilot)` | Flash | AmberVein | PASS | 14 | 62 | 64 | 105 | 271,197 | 6,103,123 | 488.1s | N/A |

   - **Phase 1 24-Run Sensitivity Check (Pooling 20 Clean + 4 Pilot)**: `Neon-High` Avg Total **-24.6%** (Med **-36.1%**), Avg Turns **-21.9%**; `Flash` Avg Total **-39.0%** (Med **-30.5%**), Avg Turns **-22.8%**. All directional reductions hold.
2. **Step 0 Smoke Calibration (2 Runs — Pre-Fix Harness Discovery)**:
   - Initial 2-run Flash smoke on T2 (`1,520,135` Control vs `2,111,758` Treatment) caught two sandbox bugs before Batch 1: `ambervein-cli.exe` lived outside the sandbox root (blocking Treatment CLI calls), and a shared `CARGO_TARGET_DIR` triggered Windows `LNK1104`. Both were fixed before Batch 1 (`<bench_root>/bin/ambervein-cli.exe` + per-run `targets/<run_id>`). Notably, Control's first pass in this smoke run wrote raw `Command::new("git")`, hanging for 60s on Windows before self-correcting, whereas Treatment reused `git_ops::test_run_git_helper` on pass 1.
3. **Fair Scorer Calibrations**:
   - Tightened an overly broad literal L2 pattern `"ambervein_store.json"` to `re:fs::(read|write)[^;\n]*data[/\\]ambervein_store\.json` after manual review confirmed `B4_T1_flagship_ctrl_r2` (`store/tests.rs:2556`) legitimately used `tmp_dir.join("ambervein_store.json")` via `ProjectStore::open` (re-scored cleanly to `0` violations).
   - Restricted the Control CLI-leak detector to actual AmberVein binary/subcommand calls so legitimate `cargo test -p ambervein-cli` commands on T1 do not false-positive.

---

## 8. Reproducibility Artifacts / 复现资产说明

All third-party open-source Phase 2 & Phase 3 (`v1.1.0` Day-0 Tri-Arm) benchmark materials — **verbatim task prompts, exact pinned commits, all 3 expert static `AGENTS.md` baselines, AmberVein-compiled L1/L2 rule cards, agent-unseen Golden Blind Test suites, 3-repo offline `cos=0.40` vs. `0.55` calibration data, all 72 sanitized clean runs (+ 12 pre-fix Batch 1 pilot runs), and turnkey reproduction scripts** — are published directly in this repository:

- **Phase 3 (`v1.1.0` Day-0 Tri-Arm · 72 Clean Runs · `AmberVein`, `fd`, `httpx`)**: **[`benchmarks/v1_1_day0/`](./benchmarks/v1_1_day0/README.md)**
  - Verbatim tasks: [v11_ambervein.json](./benchmarks/v1_1_day0/tasks/v11_ambervein.json), [phase2_fd.json](./benchmarks/phase2_oss/tasks/phase2_fd.json), [phase2_httpx.json](./benchmarks/phase2_oss/tasks/phase2_httpx.json)
  - Expert static `AGENTS.md` baselines (Arm B): [ambervein_AGENTS.md](./benchmarks/v1_1_day0/baselines/ambervein_AGENTS.md), [fd_AGENTS.md](./benchmarks/v1_1_day0/baselines/fd_AGENTS.md), [httpx_AGENTS.md](./benchmarks/v1_1_day0/baselines/httpx_AGENTS.md)
  - Compiled L1/L2 card (Arm C): [ambervein_v1_1_compiled_card.md](./benchmarks/v1_1_day0/cards/ambervein_v1_1_compiled_card.md)
  - Complete sanitized 72-run ledger & 3-repo offline calibration: [v1_1_72run_ledger.md](./benchmarks/v1_1_day0/results/v1_1_72run_ledger.md), [v1_1_72run_summary.json](./benchmarks/v1_1_day0/results/v1_1_72run_summary.json), [calibration_3repos.md](./benchmarks/v1_1_day0/results/calibration_3repos.md)
- **Phase 2 (`v1.0` Third-Party OSS · 24 Clean Runs + 3 Cold Starts · `hono`, `httpx`, `fd`)**: **[`benchmarks/phase2_oss/`](./benchmarks/phase2_oss/README.md)**

Anyone can independently reproduce any task on Claude Code, Cursor, Codex, or Antigravity using the published manifests, prompts, baselines, and Golden blind suites.
