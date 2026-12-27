# AmberVein New Project Cold-Start Guide (`v1.0.0`)

**English** | [简体中文](#简体中文新项目冷启动与建图指南) | [README](./README.md) | [Global Rules Template](./GLOBAL_COLLABORATION_RULES.md) | [MCP Cookbook](./MCP_INTEGRATION_COOKBOOK.md) | [Benchmarks](./BENCHMARKS.md)

This guide walks you through onboarding an existing or brand-new repository into **AmberVein** in **~5–10 minutes** using the official **v1.0.0 4-Step Cold-Start SOP**:

1. **Pre-Screen, Denoise & Order** (`discover` core anchors first, logically hide noise, order top-level modules)
2. **Semantic Layer** (concise business role aliases, hub notes, and stage bindings)
3. **Causal Skeleton, Guardrail Drafts & Focused Views** (`CausalVein` with `path#symbol` + 5–12 high-sunk-cost guardrail drafts)
4. **Human Lock Review & Compile-to-IDE** (human verifies & locks invariants, compiles L1/L2 rules, wires optional zero-`jq` hooks)

> **When to run Cold-Start vs. Skip**: Full cold-start onboarding averages **~2.4 minutes** for the core AI governance layer and pays back in **~1–2.5 cross-layer tasks** (see [BENCHMARKS.md](./BENCHMARKS.md)). It shines on multi-module repositories, cross-layer architectures, long-lived teams, and multi-agent workflows. For a one-off 1–2 file throwaway edit, skip full onboarding.

---

## 0. Prerequisites (30 Seconds)

1. **Register Your Repository**:
   - **Desktop Workbench**: Click **`+ Map Project`**, select your repository root folder, choose the **`software_dev`** template, and optionally set a **Semantic Alias Language** (or leave it to follow the app locale).
   - **CLI (Windows / macOS / Linux)**:
     ```bash
     ambervein-cli project create --name my-app --root /path/to/my-app --template software_dev
     ```
2. **Optional — Enable Git-Native `.ambervein/` Team Sync**:
   - Turn on `.ambervein/` mirroring in Project Settings or via CLI so veins, guardrails, reviews, and todos version cleanly alongside your code (omitting machine-local `root_path`):
     ```bash
     ambervein-cli project git-sync my-app --enable
     ```
3. **Connect Your AI Host (for Path A)**:
   - Open the Desktop **`AI / MCP`** tab and copy your host preset (Orca MCP Hub, Claude Code, Cursor / Windsurf, VS Code Copilot, or Standard MCP JSON), or see [MCP_INTEGRATION_COOKBOOK.md](./MCP_INTEGRATION_COOKBOOK.md).

---

## Path A (Recommended): One-Shot AI Cold-Start via MCP

Paste the prompt below into your MCP-connected coding agent (replace `<PROJECT_NAME>` with the project name registered in Step 0). The agent will run all 4 cold-start steps on AmberVein's logical layer **without touching any source file on disk**, and hand the unlocked drafts back for your 2-minute lock review.

```text
Initialize and organize the AmberVein Vein Map, Causal Veins, and initial Architecture Guardrail drafts for project "<PROJECT_NAME>" following the official v1.0.0 4-Step Cold-Start SOP:

1. Pre-Screen, Denoise & Order:
   - First call `scan_project(project="<PROJECT_NAME>", max_depth=3)` and `manage_guardrails(action="discover", project="<PROJECT_NAME>", limit=10)` to identify high-signal core anchor files (import fan-in, Git churn, exported symbols) at zero token cost.
   - Logically hide build caches, lockfiles, or pure noise nodes via `manage_canvas_node(action="delete")` (logical overlay only — NEVER delete or modify any file on disk).
   - Order the top 2–3 directory levels via `manage_canvas_node(action="reorder")` so entry docs -> architecture/rules -> tightly coupled core modules -> data/scripts -> config sit adjacent with minimal visual link crossings.

2. Semantic Layer:
   - Follow the project's `alias_language` (or our current conversation language when unset; for English repos, leave self-explanatory directories like `src/`, `docs/`, `tests/` unaliased and supply concise business-role aliases for obscure or core modules) using `set_node_aliases`.
   - Attach a concise 1-sentence positioning `note` (and `stage_id` if applicable) to key architectural hubs via `update_node_meta`.

3. Causal Skeleton, Guardrail Drafts & Focused Views:
   - Inspect the top candidate core files from Step 1 and create 2–4 durable cross-layer `CausalVein`s via `manage_vein(action="add")`:
     * Pick the best layout archetype (`logic` | `bilateral` | `vertical_axis` | `horizontal_axis` | `fishbone`) and explicit `perspective` (`flow` | `data` | `deps`).
     * Pin real verified `path#symbol` anchors on key spine nodes so Rust can verify liveness at zero token cost.
     * Keep canonical English `title`/`relation` (and add `title_alias`/`relation_alias` if the project uses non-English aliases).
   - Draft 5–12 high-sunk-cost core Architecture Guardrails via `manage_guardrails(action="add")` (core engines, persistence/IPC contracts, security wrappers — never ordinary UI/CRUD). Fill in verified `symbols`, clear `anti_pattern`, and objective `forbidden_patterns` (literal or `re:<regex>`) wherever static diff blocking applies.
   - Optionally add 3–6 durable backbone links (`manage_node_link`) and pin 2–4 core subsystems as focused Views (`manage_sub_canvas`).

4. Non-Destructive Guard & Human Lock Handoff:
   - Write ONLY to AmberVein's logical layer; preserve any existing `human_locked_nodes`, custom orderings, or notes; NEVER touch source files on disk.
   - Do NOT call any `lock` action — newly created guardrails and causal veins must remain unlocked drafts.
   - When finished, report: (a) created Causal Veins with freshness status, (b) drafted Guardrails ready for human lock review, and (c) any architectural risks spotted along the way.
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

# 3. Capture 2–4 cross-layer Causal Veins with path#symbol liveness anchors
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

1. **Inspect & Lock Vetted Drafts**:
   - **Desktop Workbench**:
     - Open **Vein Map** → inspect each Causal Vein across layouts and click the lock icon on spines you want frozen.
     - Open **Guardrails** → review each `[Pending Review]` draft (check anchor path, `symbols`, and `forbidden_patterns`), delete noisy ones, and click **Lock** on the **5–12 true load-bearing invariants**.
   - **CLI Equivalent**:
     ```bash
     ambervein-cli guardrail list my-app
     ambervein-cli guardrail lock my-app <GUARDRAIL_ID>
     ambervein-cli vein list my-app
     ambervein-cli vein lock my-app <VEIN_ID>
     ```
2. **Preview & Compile Rules to Your IDE (Opt-In, Zero-Residue)**:
   - Preview first (`--dry-run` writes nothing to disk), then sync with default `--git-mode local_exclude` (records generated files in `.git/info/exclude` so your team's Git repo stays untouched):
     ```bash
     # Supported targets: cursor | claude_md | agents_md | gemini_md | agents_rules
     ambervein-cli guardrail sync my-app --target claude_md --target cursor --with-logic-map --dry-run
     ambervein-cli guardrail sync my-app --target claude_md --target cursor --with-logic-map
     ```
   - Want to undo cleanly later? Run `ambervein-cli guardrail uninstall-sync my-app` (strips only AmberVein managed blocks and preserves all hand-written rules).
3. **Optional — Wire Read-Only Hooks (Zero-`jq` L2 Vein Match & Pre-Commit Audit)**:
   - **L2 Per-File Hook** (`PreToolUse` / Read & Edit tools):
     ```bash
     ambervein-cli vein match my-app --hook-stdin --max-chars 2400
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

[English](#ambervein-new-project-cold-start-guide-v100) | **简体中文** | [中文 README](./README.cn.md) | [全局协作规则模板](./GLOBAL_COLLABORATION_RULES.md#简体中文橙脉-ambervein-全局协作规则模板) | [基准实测报告](./BENCHMARKS.md)

本指南带你用 **5–10 分钟**，按 **v1.0.0 官方 4 步冷启动 SOP** 将现有仓库或新项目接入 **橙脉（AmberVein）**：

1. **静态初筛、降噪与定序**（先用 `discover` 零 Token 找出核心锚点，再逻辑隐藏噪音、梳理前 2–3 层目录）
2. **赋语义层**（精炼业务别名、枢纽节点一句定位说明、绑定业务阶段）
3. **搭因果骨架、起草护栏与聚焦视图**（带 `path#symbol` 存活锚点的 `CausalVein` + 5–12 条高沉没成本护栏草案）
4. **人类审校锁定与 Compile-to-IDE 编译**（人类把关锁定真正承重墙，编译 L1/L2 规则卡，按需挂载零 `jq` Hook）

> **什么时候值得跑冷启动 / 什么时候跳过？** 核心 AI 建图平均仅耗时 **~2.4 分钟**，在纯黑盒跨层任务上约 **1–2.5 次任务即可回本**（详见 [BENCHMARKS.md](./BENCHMARKS.md)）。非常适合多模块仓库、跨层架构、长期维护项目与多 Agent 协作；如果只是一次性改 1–2 个小文件就走，直接跳过冷启动即可。

---

## 0. 准备工作（30 秒）

1. **登记本地项目**：
   - **桌面工作台**：点击右上角 **`+ 映射项目（Map Project）`**，选择仓库根目录，模板选 **`软件工程研发（software_dev）`**，按需设置「语义别名语言」（留空则自动跟随界面语言）。
   - **命令行 CLI（Windows / macOS / Linux 全平台）**：
     ```bash
     ambervein-cli project create --name my-app --root /path/to/my-app --template software_dev
     ```
2. **（可选）开启 `.ambervein/` Git 原生协作存储**：
   - 在项目设置中开启或执行下方命令，将因果脉络、护栏、评审与看板以 8 个确定性 JSON 文件镜像到 `.ambervein/` 随 Git 共享（刻意不写本机绝对路径 `root_path`）：
     ```bash
     ambervein-cli project git-sync my-app --enable
     ```
3. **接入你的 AI 编程宿主（走路径 A 时需要）**：
   - 打开桌面端 **`AI / MCP`** 页一键复制对应宿主配置（Orca MCP Hub、Claude Code、Cursor / Windsurf、VS Code Copilot 或标准 MCP JSON），完整接入说明见 [MCP_INTEGRATION_COOKBOOK.md](./MCP_INTEGRATION_COOKBOOK.md)。

---

## 路径 A（推荐）：通过 MCP 一键引导 AI 完成 4 步冷启动

将下面这段提示词直接粘贴给已挂载 AmberVein MCP 的 AI 编程助手（把 `<项目名>` 替换成第 0 步登记的项目名称）。AI 全程**只写橙脉逻辑层，绝不改动磁盘上的任何源码文件**，完成后会把未锁定草案交给你花 2 分钟审校锁定：

```text
请严格按照 AmberVein v1.0.0 官方 4 步冷启动 SOP，为已登记项目「<项目名>」初始化脉络图谱、核心因果脉络与首批架构护栏草案：

1. 静态初筛、降噪与定序（先锚点后排布）：
   - 先调用 `scan_project(project="<项目名>", max_depth=3)` 与 `manage_guardrails(action="discover", project="<项目名>", limit=10)`，零 Token 获取按导入扇入、Git 变更热点与导出符号排序的核心候选锚点。
   - 用 `manage_canvas_node(action="delete")` 逻辑隐藏构建缓存、锁文件等纯噪音节点（仅作用于逻辑视图，严禁删改任何磁盘文件）。
   - 用 `manage_canvas_node(action="reorder")` 梳理前 2–3 层核心目录：顶层按「总览入口/文档 → 规划与规则 → 核心主干（强交互模块紧邻） → 数据/脚本 → 底层配置」排列，减少跨分支连线交叉。

2. 赋语义（人类看图即懂）：
   - 遵循项目的 `alias_language`（未设则跟随当前对话语言；英文仓跳过 `src/`、`docs/`、`tests/` 等自解释目录，只给核心模块和晦涩入口补精炼业务角色别名），批量调用 `set_node_aliases`。
   - 用 `update_node_meta` 为关键枢纽节点补一句定位说明（`note`），必要时绑定业务阶段（`stage_id`）。

3. 搭因果骨架、起草护栏与聚焦视图：
   - 精读第 1 步筛出的核心锚点，调用 `manage_vein(action="add")` 沉淀 2–4 条核心跨层 `CausalVein`：
     * 显式选择最贴合的布局原型（`logic` | `bilateral` | `vertical_axis` | `horizontal_axis` | `fishbone`）与架构视角（`flow` | `data` | `deps`）；
     * 在主干关键节点上绑定真实存在的 `path#symbol`，供 Rust 零 Token 验真存活；
     * 保留规范英文 `title`/`relation`，并在中文语境下补充 `title_alias`/`relation_alias`。
   - 调用 `manage_guardrails(action="add")` 为 5–12 个高沉没成本核心引擎/契约/安全封装起草首批护栏（禁止给普通 UI/CRUD 建护栏），每条填齐真实 `symbols`、清晰 `anti_pattern`，以及可静态拦截的字面量或 `re:<正则>` `forbidden_patterns`。
   - 按需补充 3–6 条长期主干级连线（`manage_node_link`），并将 2–4 个独立子系统 Pin 为聚焦视图（`manage_sub_canvas`）。

4. 守边界与人工锁定交接：
   - 全程仅写橙脉逻辑层，绝不触碰磁盘原文件；若项目已有 `human_locked_nodes`、人工排序或备注，只做增量补全，绝不覆盖。
   - 严禁调用任何锁定动作（AI 无权锁单），新建护栏与脉络均保持未锁定草案。
   - 完成后向我汇报：(1) 新建因果脉络清单与验真状态；(2) 待我审校锁定的护栏草案清单；(3) 阅读代码过程中顺带发现的架构风险（仅汇报，勿擅自改代码）。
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

# 3. 沉淀 2–4 条带 path#symbol 存活锚点的跨层因果脉络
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

AI 负责起草地图，**锁定权永远在你手里**。锁定后的规则与脉络会晋升为 `human_locked` 硬防线，AI 经 MCP 无法改写、删除或解锁。

1. **审校并锁定精选草案**：
   - **桌面工作台**：
     - 打开 **脉络图谱（Vein Map）** → 切换视角核对每条因果脉络，对确认无误的主干点击锁图标冻结；
     - 打开 **架构护栏（Guardrails）** → 逐条检查 `[待审校]` 草案的锚点路径、`symbols` 与 `forbidden_patterns`，删掉多余条目，只给真正核心的 **5–12 条承重墙护栏** 点击 **锁定**。
   - **CLI 等效操作**：
     ```bash
     ambervein-cli guardrail list my-app
     ambervein-cli guardrail lock my-app <GUARDRAIL_ID>
     ambervein-cli vein list my-app
     ambervein-cli vein lock my-app <VEIN_ID>
     ```
2. **预览并编译规则到你的 IDE（默认关闭、零残留）**：
   - 先用 `--dry-run` 只读预览变更，再正式同步；默认采用 `--git-mode local_exclude`（将生成路径记入 `.git/info/exclude`，绝不污染团队 Git 仓）：
     ```bash
     # 支持目标：cursor | claude_md | agents_md | gemini_md | agents_rules
     ambervein-cli guardrail sync my-app --target claude_md --target cursor --with-logic-map --dry-run
     ambervein-cli guardrail sync my-app --target claude_md --target cursor --with-logic-map
     ```
   - 随时想干净撤回？执行 `ambervein-cli guardrail uninstall-sync my-app`（仅清理 AmberVein 托管区块，完整保留你手写的任何规则）。
3. **（可选）接入只读 Hook（零 `jq` 按文件匹配 L2 脉络 + 提交前审计）**：
   - **L2 按文件动态匹配 Hook**（挂载在 `PreToolUse` 读写工具前）：
     ```bash
     ambervein-cli vein match my-app --hook-stdin --max-chars 2400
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
