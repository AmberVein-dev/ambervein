# AmberVein New Project Cold-Start Guide (`v1.1`)

**English** | [简体中文](#简体中文新项目冷启动与建图指南) | [README](./README.md) | [Global Rules Template](./GLOBAL_COLLABORATION_RULES.md) | [MCP Cookbook](./MCP_INTEGRATION_COOKBOOK.md) | [Benchmarks](./BENCHMARKS.md)

This guide explains how to onboard a repository into **AmberVein** step by step, from zero-configuration inspection to full team governance.

> **Important — Your AI Does the Heavy Lifting (You Don't Write Layouts or Regexes)**:
> Steps 1–3 below (denoising the map, naming modules, picking diagram layouts, binding `path#symbol` anchors, and drafting guardrail symbols/regexes) are **executed automatically by your coding agent** when you click **"Copy AI Organize Prompt"** in the Desktop app (or paste the prompt in Path A). **You never fill out those fields by hand** — you only spend ~2 minutes reading the agent's plain-English summaries and clicking **Lock / Dismiss** and **Sync to IDE**.

- **Start Immediately (Day-0, no setup required)**:
  - **Desktop**: Click **`+ Connect Project`** to open a local folder, then press **`X`** on any file in the map to inspect its 1–2 hop static imports, Git co-change partners, and 90-day rework history immediately.
  - **CLI**: Run `ambervein-cli neural build --repo .` followed by `ambervein-cli vein match --repo . --path <file> --explain` (writes derived caches only to your OS cache directory; 0 files written into your repository).
- **Lightweight Setup (`< 30` source files, ~1 minute — AI-automated)**: Paste the one-click organize prompt to your agent; it creates only **1–2 core feature flows** and **2–3 guardrail drafts** for you to approve. For a one-off 1–2 file edit, skip onboarding altogether.
- **Full 4-Step Cold-Start SOP (multi-module repos / teams, ~5–10 minutes total, ~2 minutes human clicks)**:
  1. **Pre-Screen & Denoise *(AI runs automatically)***: discovers core anchors via static fan-in/churn and logically hides noise
  2. **Semantic Layer & Module Coloring *(AI runs automatically)***: adds concise role aliases, hub notes, and top-level module colors
  3. **Feature Flows, Guardrail Drafts & Milestone Map *(AI runs automatically)***: drafts 3–6 plain-language Feature Flows, 5–12 core guardrail drafts (with verified symbols & patterns), and right-wing convergence milestones
  4. **Human Lock Review & Compile-to-IDE *(Your ~2-minute review)***: read the plain-English failure explanations, click **Lock / Dismiss**, and preview-sync rules to your AI IDE

> **Payback Reference**: Full core governance onboarding averages **~2.4 minutes** and pays back in **~1–2.5 cross-layer tasks** (see [BENCHMARKS.md](./BENCHMARKS.md)).

---

## 0. Prerequisites (30 Seconds)

1. **Register Your Repository**:
   - **Desktop Workbench**: Click **`+ Connect Project`**, select your repository root folder, choose the **`software_dev`** template, and optionally set a **Semantic Alias Language** (or leave it to follow the app locale).
   - **CLI (Windows / macOS / Linux)**:
     ```bash
     ambervein-cli project create --name my-app --root /path/to/my-app --template software_dev
     ```
2. **Optional — Enable Git-Native `.ambervein/` Team Sync**:
   - Turn on `.ambervein/` mirroring in Project Settings or via CLI so veins, guardrails, reviews, and todos version cleanly alongside your code (omitting machine-local `root_path`):
     ```bash
     ambervein-cli project git-sync my-app --enable
     ```
3. **Connect Your AI Host (for Path A — no manual JSON editing required)**:
   - Open the Desktop **`AI / MCP`** tab and click **"Copy Universal Setup Prompt"** to let your AI configure MCP for you automatically — or copy a host preset (Orca MCP Hub, Claude Code, Cursor / Windsurf, VS Code Copilot, or Standard MCP JSON). See [MCP_INTEGRATION_COOKBOOK.md](./MCP_INTEGRATION_COOKBOOK.md) for details.

---

## Path A (Recommended): One-Shot AI Cold-Start via MCP

Paste the prompt below into your MCP-connected coding agent (replace `<PROJECT_NAME>` with the project name registered in Step 0). The agent will run all 4 cold-start steps on AmberVein's logical layer **without touching any source file on disk**, and hand the unlocked drafts back for your 2-minute lock review.

```text
Initialize and organize the AmberVein Vein Map, Feature Flows (`CausalVein`s), and initial Architecture Guardrail drafts for project "<PROJECT_NAME>" following the official 4-Step Cold-Start SOP (using the 8-tool MCP: `project`/`vein`/`guardrail`/`git`/`todo`/`review`/`canvas`/`stage`; layer boundary: `canvas` handles macro module skeletons/colors/notes/stages/triage/finals/convergence milestones; `vein` handles file/symbol-level code causal chains; Small-Repo Fast Tier: if the repo has < 30 source files, run a 60-second lightweight pass — only 1–2 core feature flows + 2–3 guardrail drafts, skipping right-wing milestones and pinned views):

1. Pre-Screen & Denoise:
   - First call `project(action="scan", project="<PROJECT_NAME>", depth=3)` and `guardrail(action="discover", project="<PROJECT_NAME>", limit=10)` to identify high-signal core anchor files (import fan-in, Git churn, exported symbols) at zero token cost.
   - Logically hide build caches, lockfiles, or pure noise nodes via `canvas(action="delete_node")` (logical overlay only — NEVER delete or modify any file on disk).

2. Semantic Layer & Module Coloring:
   - Follow the project's `alias_language` (or our current conversation language when unset; for English repos, leave self-explanatory directories like `src/`, `docs/`, `tests/` unaliased and supply concise business-role aliases for obscure or core modules) using `canvas(action="set_aliases", entries=[...])`.
   - Call `canvas(action="upsert_node")` to attach a concise 1-sentence positioning `note` (and `stage_id` if applicable) to key architectural hubs, **apply distinct `color` accents to top-level modules**, and (for non-code/multimodal projects) optionally mark `triage` (`keep` | `reject`) and `version_final_group_key` finals.

3. Causal Skeleton, Guardrail Drafts & Milestone Convergence Map:
   - Inspect the top candidate core files from Step 1 and create 3–6 end-to-end **user-visible feature flow** `CausalVein`s via `vein(action="add")` (e.g., "User Sign-In", "Commit Safety Gate", rather than pure technical layer diagrams):
     * Distill each spine into **4–6 plain-language steps** and tuck internal/helper files under `branches` so Desktop Overview mode folds them cleanly.
     * Pick the best layout archetype (`logic` | `bilateral` | `vertical_axis` | `horizontal_axis` | `fishbone`) and explicit `perspective` (`flow` | `data` | `deps`).
     * Pin real verified `path#symbol` anchors on key spine nodes so Rust can verify liveness at zero token cost.
     * Keep canonical English `title`/`relation` and fill plain-language `title_alias`/`relation_alias`/`note_alias` (matching `alias_language`).
   - Draft 5–12 high-sunk-cost core Architecture Guardrails via `guardrail(action="add")` (core engines, persistence/IPC contracts, security wrappers — never ordinary UI/CRUD). Fill in verified `symbols`, clear `anti_pattern`, and objective `forbidden_patterns` (literal or `re:<regex>`) wherever static diff blocking applies.
   - **Chained Milestone Convergence Battle-Map**: if the project has clear phase/release goals, create 1–3 right-wing milestone convergence nodes via `canvas(action="upsert_node", role="converge")` and connect core delivery modules into them via `canvas(action="upsert_link", kind="converge", flow_state="active"|"done"|"blocked")` alongside 3–6 macro `kind="logic"` driver links so the global progress battle-map is immediately visible. **Across major versions NEVER delete completed historical milestones — chain `old_milestone (done) -> new_milestone (active) <- new modules / blockers` (completed upstream milestones auto-fold into compact history stubs)**; optionally pin 2–4 core subsystems as focused Views via `canvas(action="pin_view")`.

4. Non-Destructive Guard & Human Lock Handoff:
   - Write ONLY to AmberVein's logical layer; preserve existing manual annotations; NEVER touch source files on disk.
   - Do NOT call any `lock` action — `human_locked` Architecture Guardrails are the single human lock and newly created guardrails must remain unlocked drafts.
   - When finished, report: (a) module coloring, aliases, and convergence milestone links, (b) created Causal Veins with freshness status, (c) drafted Guardrails ready for human lock review, and (d) any architectural risks spotted along the way.
```

---

## Path B: Pure CLI Cold-Start (No MCP Required)

Every governance step works natively from the Apache-2.0 `ambervein-cli` on Windows, macOS, and Linux — ideal for Eager full-schema hosts, headless servers, or scriptable onboarding:

```bash
# 1. Register, scan, and run the zero-token static pre-screener
ambervein-cli project create --name my-app --root /path/to/my-app --template software_dev
ambervein-cli --json project scan my-app --depth 3
ambervein-cli --json guardrail discover my-app --limit 10

# 2. (Optional) Denoise & add human-readable map semantics (logical overlay only)
ambervein-cli node delete my-app "dist"
ambervein-cli node reorder my-app --parent-path "" docs src scripts Cargo.toml
ambervein-cli node alias my-app "src/core/store.rs" "Single Source of Truth Store"
ambervein-cli node note my-app "src/core/store.rs" "All persistence must pass through OS-locked ProjectStore"

# 3. Capture 3–6 user-visible feature flow Causal Veins (4–6 steps + path#symbol anchors)
ambervein-cli --json vein add my-app \
  --title "Request to Persistence Spine" \
  --layout logic \
  --perspective flow \
  --rationale "Trace API boundary through domain engine to disk store" \
  --spine-json '[
    {"path":"src/api/router.rs","symbol":"handle_request","relation":"dispatches_to"},
    {"path":"src/core/engine.rs","symbol":"apply_mutation","relation":"persists_via"},
    {"path":"src/core/store.rs","symbol":"persist_atomic"}
  ]'

# 4. Register 5–12 load-bearing Architecture Guardrails (use --ai to keep as draft)
ambervein-cli --json guardrail add my-app \
  --title "Controlled Git Subprocess Gateway" \
  --why "Prevents shell injection, hanging processes, and flag injection" \
  --path "src/core/git_ops.rs" \
  --symbol "make_git_cmd" \
  --scope "src/" \
  --when "Whenever running any git subprocess" \
  --anti "Do not spawn raw Command::new(\"git\") outside src/core/git_ops.rs" \
  --forbidden-pattern 'Command::new("git")' \
  --ai

# 5. (Optional) Pin durable links & focused subsystem views
ambervein-cli link add my-app "docs/ARCHITECTURE.md" "src/core/store.rs" --label "specifies" --sync-watch watch
ambervein-cli sub-canvas add my-app --name "Core Engine" --root "src/core"
```

> Run `ambervein-cli <subcommand> --help` (for example `ambervein-cli vein add --help`) to inspect all flags offline.

---

## Final Human Step (2 Minutes): Review, Lock & Compile-to-IDE

AI drafts the map; **you hold the lock**. Locking promotes vetted drafts into enforceable `human_locked` invariants that AI agents can never overwrite, delete, or unlock via MCP.

1. **Inspect & Lock Vetted Guardrail Drafts** (`human_locked` guardrails are the sole human lock; Causal Veins remain living maps):
   - **Desktop Workbench**:
     - Open **Vein Map** → inspect your colored modules, right-wing convergence battle-map, and **Feature Flows** across all 5 layouts (default **Overview** mode vs. **Engineering** mode).
     - Open **Protection** (Guardrails) → review each `[Pending Review]` draft (check anchor path, `symbols`, and `forbidden_patterns`), delete noisy ones, and click **Lock** on the **5–12 true load-bearing invariants**.
   - **CLI Equivalent**:
     ```bash
     ambervein-cli guardrail list my-app
     ambervein-cli guardrail lock my-app <GUARDRAIL_ID>
     ambervein-cli vein list my-app
     ```
2. **Preview & Compile Rules to Your IDE (Opt-In, Zero-Residue)**:
   - **Desktop Workbench**: Open **Protection → Sync to IDE** to inspect the full read-only diff preview, write managed rule blocks (defaulting to `.git/info/exclude`), and copy ready-to-use hook templates in one place.
   - **CLI Equivalent**: Preview first (`--dry-run` writes nothing to disk), then sync with default `--git-mode local_exclude` (records generated files in `.git/info/exclude` so your team's Git repo stays untouched):
     ```bash
     # Supported targets: cursor | claude_md | agents_md | gemini_md | agents_rules
     ambervein-cli guardrail sync my-app --target claude_md --target cursor --with-logic-map --dry-run
     ambervein-cli guardrail sync my-app --target claude_md --target cursor --with-logic-map
     ```
   - Want to undo cleanly later? Run `ambervein-cli guardrail uninstall-sync my-app` (strips only AmberVein managed blocks and preserves all hand-written rules).
3. **Optional — Wire Read-Only Hooks (Auto Context Injection, Turn-End Reminder & Pre-Commit Audit)**:
   - **Per-File Context Hook** (`PreToolUse` on Read/Edit — injects relevant context automatically without relying on the agent to call MCP):
     ```bash
     ambervein-cli vein match my-app --hook-stdin --max-chars 2400
     ```
   - **Silent Turn-End Reminder Hook** (`Stop` — emits `0` bytes when everything is clean, or one concise line if blocking findings, stale protections, or pending proposals need attention):
     ```bash
     ambervein-cli guardrail audit my-app --stop-hook
     ```
   - **Git Pre-Commit Gate** (prints a ready-to-review script without modifying `.git/hooks`):
     ```bash
     ambervein-cli project doctor my-app --print-pre-commit-hook
     ```

---

## Cold-Start Verification Checklist

Run these 4 fast local checks (all **0 LLM tokens**, **0 network requests**) to confirm your cold-start is spotless:

- [ ] **Zero Stale Anchors**: `ambervein-cli project doctor my-app` reports `0` stale guardrails, `0` stale causal veins, and `0` broken logic links.
- [ ] **Clean Baseline Audit**: `ambervein-cli guardrail audit my-app --fail-on high` exits `0` (confirming your `forbidden_patterns` do not falsely trigger on normal code).
- [ ] **L2 Vein Lookup Works**: `ambervein-cli vein match my-app --path <a-core-file>` returns the expected causal vein card within `2400` chars.
- [ ] **IDE Sync Clean**: Your target rule file (`CLAUDE.md` / `AGENTS.md` / `.cursor/rules/*.mdc` / `.agents/rules/ambervein-guardrails.md`) contains the compiled `human_locked` rules + L1 vein index, and `git status` remains clean under `local_exclude`.

---
---

# 简体中文：新项目冷启动与建图指南

[English](#ambervein-new-project-cold-start-guide-v11) | **简体中文** | [中文 README](./README.cn.md) | [全局协作规则模板](./GLOBAL_COLLABORATION_RULES.md#简体中文橙脉-ambervein-全局协作规则模板) | [MCP 接入实战手册](./MCP_INTEGRATION_COOKBOOK.md) | [基准实测报告](./BENCHMARKS.md)

本指南按从轻到重的顺序介绍如何将项目接入 **橙脉（AmberVein）**，你可以按项目体量选择适合的档位。

> **先说清楚：你不需要自己画图、选布局，也不需要手写正则表达式**
> 下面的第 1–3 步（全仓降噪、取中文语义名、选流程图布局、绑定 `path#symbol`、起草护栏符号与禁区正则）**全部由你的 AI 编程助手自动执行**——你只需要在桌面端点一下 **「一键复制 AI 整理指令」**（或复制下方路径 A 的提示词）粘贴给 AI。**人全程只负责第 4 步（约 2 分钟）**：看 AI 写好的人话“忘了会出什么事故”说明，点 **「锁定 / 忽略」**，再点一次 **「同步到 AI IDE」**。

- **免配置直接上手（Day-0，无需建图）**：
  - **桌面端**：点击 **`+ 接入本地项目`** 导入仓库后，在活地图上选中任意文件并按 **`X`** 键，即可直接查看该文件的 1–2 跳静态引用、Git 共改关联与近 90 天返工记录。
  - **命令行 CLI**：直接执行 `ambervein-cli neural build --repo .` 和 `ambervein-cli vein match --repo . --path <文件路径> --explain`（派生缓存仅写入系统隔离目录，不会往你的仓库写入任何文件）。
- **小仓库轻量接入（源码 `< 30` 个文件，约 1 分钟，AI 自动完成）**：复制一键整理指令发给 AI，它会自动只建 **1–2 条主功能链路** + 起草 **2–3 条核心保护**供你点选锁定；若只是一次性修改 1–2 个文件，无需冷启动。
- **完整 4 步冷启动 SOP（多模块仓库 / 团队项目，总计约 5–10 分钟，人类仅需点约 2 分钟）**：
  1. **静态初筛与降噪 *（AI 自动执行）***：零 Token 找出核心锚点并逻辑隐藏噪音文件
  2. **赋语义层与模块着色 *（AI 自动执行）***：自动补齐中文业务别名、枢纽定位说明与顶级模块着色
  3. **搭功能链路、起草护栏与收束节点 *（AI 自动执行）***：自动生成 3–6 条大白话功能链路、5–12 条核心保护草案（含符号与禁区模式）以及右翼里程碑收束节点
  4. **人类审校锁定与同步到 IDE *（你只需花 2 分钟点选）***：看人话事故说明点**锁定 / 忽略**，预览后一键同步规则给所有 AI IDE

> **投入回本参考**：完整核心建图平均约耗时 **2.4 分钟**，在跨层任务上约 **1–2.5 次任务即可回本**（实测数据见 [BENCHMARKS.md](./BENCHMARKS.md)）。

---

## 0. 准备工作（30 秒）

1. **登记本地项目**：
   - **桌面工作台**：点击右上角 **`+ 接入本地项目（Connect Project）`**，选择仓库根目录，模板选 **`软件工程研发（software_dev）`**，按需设置「语义别名语言」（留空则自动跟随界面语言）。
   - **命令行 CLI（Windows / macOS / Linux 全平台）**：
     ```bash
     ambervein-cli project create --name my-app --root /path/to/my-app --template software_dev
     ```
2. **（可选）开启 `.ambervein/` Git 原生协作存储**：
   - 在项目设置中开启或执行下方命令，将因果脉络、护栏、评审与看板以 8 个确定性 JSON 文件镜像到 `.ambervein/` 随 Git 共享（刻意不写本机绝对路径 `root_path`）：
     ```bash
     ambervein-cli project git-sync my-app --enable
     ```
3. **接入你的 AI 编程宿主（走路径 A 时需要，无需手改 JSON）**：
   - 打开桌面端 **`MCP 接入`** 页，直接点 **「一键复制通用接入指令」** 贴给你的 AI，由它自动替你完成 MCP 配置；也可按需一键复制各宿主标准配置（Orca MCP Hub、Claude Code、Cursor / Windsurf、VS Code Copilot 或标准 MCP JSON），完整说明见 [MCP_INTEGRATION_COOKBOOK.md](./MCP_INTEGRATION_COOKBOOK.md)。

---

## 路径 A（推荐）：通过 MCP 一键引导 AI 完成 4 步冷启动

将下面这段提示词直接粘贴给已挂载 AmberVein MCP 的 AI 编程助手（把 `<项目名>` 替换成第 0 步登记的项目名称）。AI 全程**只写橙脉逻辑层，绝不改动磁盘上的任何源码文件**，完成后会把未锁定草案交给你花 2 分钟审校锁定：

```text
请严格按照 AmberVein 官方 4 步冷启动 SOP（使用极简 8 工具 MCP：`project`/`vein`/`guardrail`/`git`/`todo`/`review`/`canvas`/`stage`；分层边界：`canvas` 管宏观模块骨架、着色/备注/阶段、多模态筛选定稿与里程碑收束；`vein` 管文件/函数级业务代码因果链；**轻量分档**：若项目源码文件 < 30 个，请走 60 秒轻量冷启动——只建 1–2 条主功能链路 + 起草 2–3 条核心保护，跳过右翼里程碑与聚焦视图，勿硬凑条目），为已登记项目「<项目名>」初始化脉络图谱、核心功能链路与首批核心保护草案：

1. 静态初筛与降噪（先锚点后视图）：
   - 先调用 `project(action="scan", project="<项目名>", depth=3)` 与 `guardrail(action="discover", project="<项目名>", limit=10)`，零 Token 获取按导入扇入、Git 变更热点与导出符号排序的核心候选锚点。
   - 用 `canvas(action="delete_node")` 逻辑隐藏构建缓存、锁文件等纯噪音节点（仅作用于逻辑视图，严禁删改任何磁盘文件）。

2. 赋语义与模块着色（人类看图即懂）：
   - 遵循项目的 `alias_language`（未设则跟随当前对话语言；英文仓跳过 `src/`、`docs/`、`tests/` 等自解释目录，只给核心模块和晦涩入口补精炼业务角色别名），批量调用 `canvas(action="set_aliases", entries=[...])`。
   - 用 `canvas(action="upsert_node")` 为关键枢纽节点补一句定位说明（`note`）并按需绑定业务阶段（`stage_id`），同时**为顶级大模块顺手加上清晰的区分着色（`color`）**；非代码/多模态项目可按需标记 `triage`（`keep`/`reject`）与 `version_final_group_key` 定稿。

3. 搭因果骨架、起草护栏与全局作战图：
   - 精读第 1 步筛出的核心锚点，调用 `vein(action="add")` 按**端到端用户可见功能场景**（如“用户登录”“提交防改崩”，而非纯技术分层）沉淀 3–6 条 `CausalVein`：
     * 每条主干凝练为 **4–6 步大白话步骤**，内部辅助文件挂进 `branches`（桌面端概览模式自动折叠为 `+N 个内部文件`）；
     * 显式选择最贴合的布局原型（`logic` | `bilateral` | `vertical_axis` | `horizontal_axis` | `fishbone`）与架构视角（`flow` | `data` | `deps`）；
     * 在主干关键节点上绑定真实存在的 `path#symbol`，供 Rust 零 Token 验真存活；
     * 保留规范英文 `title`/`relation`，并在中文语境下补齐通俗的 `title_alias`/`relation_alias`/`note_alias`。
   - 调用 `guardrail(action="add")` 为 5–12 个高沉没成本核心引擎/契约/安全封装起草首批护栏（禁止给普通 UI/CRUD 建护栏），每条填齐真实 `symbols`、清晰 `anti_pattern`，以及可静态拦截的字面量或 `re:<正则>` `forbidden_patterns`。
   - **链式全局进度作战图**：若项目有明确阶段/发版目标，用 `canvas(action="upsert_node", role="converge")` 在右翼建立 1–3 个里程碑收束目标节点，并用 `canvas(action="upsert_link", kind="converge", flow_state="active"|"done"|"blocked")` 将核心交付模块汇聚过去（同时搭配 3–6 条宏观 `kind="logic"` 模块驱动线）。**跨大版本演进时严禁删除已完结历史里程碑，统一采用链式接力（`旧里程碑(done) → 新里程碑(active) ← 新交付模块/卡点`，已收束旧里程碑在画布自动折叠为紧凑历史桩）**；最后按需用 `canvas(action="pin_view")` 将 2–4 个独立子系统 Pin 为聚焦视图。

4. 守边界与人工锁定交接：
   - 全程仅写橙脉逻辑层，绝不触碰磁盘原文件；若项目已有人工标注或备注，只做增量补全，绝不覆盖。
   - 严禁调用任何锁定动作（全仓唯一人工锁为 `human_locked` 架构护栏，AI 无权锁单），新建护栏保持未锁定草案。
   - 完成后向我汇报：(1) 模块着色、关键别名与右翼里程碑收束作战图；(2) 新建因果脉络清单与验真状态；(3) 待我审校锁定的护栏草案清单；(4) 阅读代码过程中顺带发现的架构风险（仅汇报，勿擅自改代码）。
```

---

## 路径 B：纯 CLI 冷启动（无需挂载 MCP）

所有建图与治理步骤均可直接通过 Apache-2.0 开源的 `ambervein-cli` 在 Windows / macOS / Linux 上完成，适合 Eager 全量注入型宿主、无头服务器或脚本化接入：

```bash
# 1. 登记项目、扫描目录树并运行零 Token 静态初筛
ambervein-cli project create --name my-app --root /path/to/my-app --template software_dev
ambervein-cli --json project scan my-app --depth 3
ambervein-cli --json guardrail discover my-app --limit 10

# 2. （可选）逻辑降噪与赋语义（绝不改写磁盘源码）
ambervein-cli node delete my-app "dist"
ambervein-cli node reorder my-app --parent-path "" docs src scripts Cargo.toml
ambervein-cli node alias my-app "src/core/store.rs" "核心持久化状态仓"
ambervein-cli node note my-app "src/core/store.rs" "所有读写必须经由带 OS 文件锁的 ProjectStore"

# 3. 按用户可见功能场景沉淀 3–6 条 4–6 步大白话因果脉络（绑定 path#symbol 存活锚点）
ambervein-cli --json vein add my-app \
  --title "Request to Persistence Spine" \
  --title-alias "请求到持久化核心主链路" \
  --layout logic \
  --perspective flow \
  --rationale "Trace API boundary through domain engine to disk store" \
  --spine-json '[
    {"path":"src/api/router.rs","symbol":"handle_request","relation":"dispatches_to","relation_alias":"分发至"},
    {"path":"src/core/engine.rs","symbol":"apply_mutation","relation":"persists_via","relation_alias":"持久化经由"},
    {"path":"src/core/store.rs","symbol":"persist_atomic"}
  ]'

# 4. 登记 5–12 条承重墙架构护栏（加 --ai 标记为待审草案）
ambervein-cli --json guardrail add my-app \
  --title "Controlled Git Subprocess Gateway" \
  --why "统一收口 Git 子进程调用，防止命令注入、卡死与参数逃逸" \
  --path "src/core/git_ops.rs" \
  --symbol "make_git_cmd" \
  --scope "src/" \
  --when "任何需要调用 git 子进程的场景" \
  --anti "严禁在 src/core/git_ops.rs 之外裸调 Command::new(\"git\")" \
  --forbidden-pattern 'Command::new("git")' \
  --ai

# 5. （可选）补充长期主干连线与聚焦视图
ambervein-cli link add my-app "docs/ARCHITECTURE.md" "src/core/store.rs" --label "架构契约" --sync-watch watch
ambervein-cli sub-canvas add my-app --name "核心引擎" --root "src/core"
```

> 任何子命令不确定参数时，直接运行 `ambervein-cli <子命令> --help`（例如 `ambervein-cli vein add --help`）即可离线查阅完整参数。

---

## 最后一步（人类把关 2 分钟）：审校锁定与 Compile-to-IDE

AI 负责起草地图，**锁定权永远在你手里**。全仓唯一人工锁为 `human_locked` 架构护栏（因果脉络与脉络图谱保持自动保鲜活视图）；锁定后的护栏晋升为硬防线，AI 经 MCP 无法改写、删除或解锁。

1. **审校并锁定精选护栏草案**：
   - **桌面工作台**：
     - 打开 **活地图（Vein Map）** → 查看顶级模块着色、右翼里程碑收束作战图及 **功能链路**（默认 **概览** 模式 × 一键切 **工程** 模式，支持 5 种结构布局）；
     - 打开 **核心保护（Guardrails）** → 逐条检查 `[待审校]` 草案的锚点路径、`symbols` 与 `forbidden_patterns`，删掉多余条目，只给真正核心的 **5–12 条承重墙护栏** 点击 **锁定**。
   - **CLI 等效操作**：
     ```bash
     ambervein-cli guardrail list my-app
     ambervein-cli guardrail lock my-app <GUARDRAIL_ID>
     ambervein-cli vein list my-app
     ```
2. **预览并编译规则到你的 IDE（默认关闭、零残留）**：
   - **桌面工作台**：打开 **核心保护 → 同步到 IDE** 抽屉，可直接查看完整只读 Diff 预览、一键写入托管规则块（默认记入 `.git/info/exclude`），并在同一入口复制各类 Hook 模板。
   - **CLI 等效操作**：先用 `--dry-run` 只读预览变更，再正式同步；默认采用 `--git-mode local_exclude`（将生成路径记入 `.git/info/exclude`，绝不污染团队 Git 仓）：
     ```bash
     # 支持目标：cursor | claude_md | agents_md | gemini_md | agents_rules
     ambervein-cli guardrail sync my-app --target claude_md --target cursor --with-logic-map --dry-run
     ambervein-cli guardrail sync my-app --target claude_md --target cursor --with-logic-map
     ```
   - 随时想干净撤回？执行 `ambervein-cli guardrail uninstall-sync my-app`（仅清理 AmberVein 托管区块，完整保留你手写的任何规则）。
3. **（可选）接入只读 Hook（读写前自动注入上下文 + 回合结束静默提醒 + 提交前审计）**：
   - **按文件自动注入 Hook**（挂载在 `PreToolUse` 读写工具前，无需依赖 AI 主动记着调 MCP）：
     ```bash
     ambervein-cli vein match my-app --hook-stdin --max-chars 2400
     ```
   - **回合结束静默提醒 Hook**（挂载在 `Stop`——全部正常时输出 `0` 字节不打扰；仅当存在阻断触线、过期保护或待审提案时打印一行简短提醒）：
     ```bash
     ambervein-cli guardrail audit my-app --stop-hook
     ```
   - **Git `pre-commit` 守门脚本**（仅打印脚本供审阅，绝不擅自改写 `.git/hooks`）：
     ```bash
     ambervein-cli project doctor my-app --print-pre-commit-hook
     ```

---

## 冷启动验收清单（全部 0 Token、纯本地毫秒级完成）

跑完下面 4 项检查，确认冷启动干净无误即可投入日常研发：

- [ ] **零过期锚点**：`ambervein-cli project doctor my-app` 显示 `0` 条过期护栏、`0` 条过期因果脉络、`0` 条断裂逻辑连线。
- [ ] **基线零误报**：`ambervein-cli guardrail audit my-app --fail-on high` 退出码为 `0`（确认 `forbidden_patterns` 不会对正常代码产生误报）。
- [ ] **L2 脉络能精准命中**：`ambervein-cli vein match my-app --path <核心文件路径>` 能在 `2400` 字符内返回对应的因果脉络卡。
- [ ] **IDE 同步干净无污染**：目标规则文件（`CLAUDE.md` / `AGENTS.md` / `.cursor/rules/*.mdc` / `.agents/rules/ambervein-guardrails.md`）已生成 `human_locked` 护栏 + L1 单行脉络热索引，且在 `local_exclude` 模式下 `git status` 保持干净。
