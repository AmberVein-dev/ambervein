# Phase 2 OSS Cold-Start SOP & Split Token Telemetry Protocol (`v1.0`)

**English Summary** | [Verbatim Chinese Protocol (Phase 2 Execution Record)](#一官方-4-步冷启动与脉络图谱整理-sopv10-完整版) | [General User Cold-Start Guide (EN / 中文)](../../COLD_START_GUIDE.md)

> **Looking to onboard your own repository?** Use the standalone bilingual **[New Project Cold-Start Guide (`COLD_START_GUIDE.md`)](../../COLD_START_GUIDE.md)**, which contains copy-paste EN/ZH MCP prompts and exact `v1.0.0` CLI flags.
>
> **Purpose of this file**: This document records the exact cold-start onboarding protocol executed during **Phase 2 OSS benchmarks** (`honojs/hono`, `encode/httpx`, `sharkdp/fd` in [BENCHMARKS.md](../../BENCHMARKS.md)). An English summary is provided below; the original Chinese protocol fed to the onboarding agent is preserved **verbatim** underneath for scientific reproducibility.

---

## English Executive Summary & 4-Step Protocol Overview

To measure cold-start onboarding cost transparently for two distinct audiences — *"What is the minimum cost purely to power AI navigation & guardrails?"* vs. *"What does the full human-readable visual Vein Map polish add?"* — each unseen repository was onboarded in an isolated `--store <isolated_store.json>` (never touching local user data) using a stateful 2-phase session:

1. **Phase A1 — Core AI Governance Engine (`T_core_ai`, break-even baseline)**:
   - Register & scan the repository (`project create` → `project scan`), run zero-token static anchor discovery (`guardrail discover --json`), inspect top candidate core files, create **2–4 cross-layer `CausalVein`s** (`vein add` with explicit `--layout`, `--perspective`, and verified `path#symbol` anchors), register **5–8 high-value `ArchGuardrail`s** (`guardrail add` with `--symbol`, `--anti`, and literal/`re:<regex>` `--forbidden-pattern`), lock approved rules (`guardrail lock`), and compile L1/L2 rules (`guardrail sync --target agents_rules --git-mode local_exclude --with-logic-map`). Verify `0 STALE`.
2. **Phase A2 — Human Visual & Semantic Map Polish (`T_visual_semantic = T_total - T_core_ai`)**:
   - Resume the same agent to apply the remaining visual ergonomics on AmberVein's logical layer (never touching disk files): hide build/lockfile noise (`node delete`), reorder top 2–3 directory tiers so tightly coupled modules sit adjacent (`node reorder`), add concise business-role aliases & hub notes (`node alias` / `node note` following `alias_language`), add 3–6 durable backbone links (`link add`), and pin 2–4 subsystem Views (`sub-canvas add`).
3. **4-Step Conceptual Structure (mapped in the verbatim Chinese protocol below)**:
   - **Step 1 · Denoise & Order** (`node delete` logical hide + `node reorder` top 2–3 levels)
   - **Step 2 · Semantic Layer** (`node alias` + `node note` + `node link-stage`)
   - **Step 3 · Causal Skeleton & Views** (`vein add` 2–4 spines + 3–6 `link add` + 2–4 `sub-canvas add`)
   - **Step 4 · Guardrail Cold-Start & Rule Compilation** (`guardrail discover` → 5–8 `guardrail add` → `guardrail lock` → `guardrail sync`)

*(Note: In the v1.0.0 product release, `guardrail discover` was promoted to Step 1 in [`COLD_START_GUIDE.md`](../../COLD_START_GUIDE.md) and `mcp_runtime.rs`; the verbatim Phase 2 record below reflects the exact wording used when collecting the published Phase 2 telemetry.)*

---

## Verbatim Chinese Protocol (Phase 2 Execution Record)

> 原文基于 `crates/ambervein-core/src/mcp_runtime.rs::build_cold_start_canvas_sop_for_locale` 并同步补齐 **v1.0 最新字段与 CLI 参数**（5 大因果脉络布局、`perspective`、符号级零 Token `[STALE]` 校验、L2 `forbidden_patterns` 与 `guardrail sync` 编译），供第二阶段第三方开源仓冷启动成本实测使用（以下为实测执行时的中文原稿，原样保留以供核验）。

---

## 一、官方 4 步冷启动与脉络图谱整理 SOP（v1.0 完整版）

1. **Step 1 · 降噪与定序（阅读流 + 连线最短）**：
   - 先用 `node delete` 逻辑隐藏构建缓存、锁文件等纯噪音节点（绝不删磁盘文件）；
   - 再用 `node reorder` 梳理前 2–3 层核心目录——顶层按「总览入口/文档 → 规划与规则 → 核心主干（强交互模块紧邻） → 数据/素材/脚本 → 底层配置」排列，模块内部按「入口/模型 → 核心引擎/主流程 → 业务子模块 → 工具/样式」排列，使强依赖模块物理相邻、减少跨分支连线交叉。
2. **Step 2 · 赋语义（人类看图即懂）**：
   - 按项目 `alias_language`（未设则跟随语言；纯英文仓跳过 `src`/`docs`/`tests` 等自解释目录，只给核心模块与晦涩入口补语义别名）批量调用 `node alias` 补齐精炼语义别名；
   - 为关键枢纽节点用 `node note` 补充一句定位说明，并用 `node link-stage` 绑定业务阶段。
3. **Step 3 · 搭骨架（因果脉络 + 长期连线 + 聚焦视图）**：
   - 用 `vein add` 沉淀 **2–4 条**核心跨层因果脉络：
     - 显式选择最契合的 5 大布局原型之一 `--layout`：`logic | bilateral | vertical_axis | horizontal_axis | fishbone`；
     - 标注架构视角 `--perspective`：`flow | data | deps`；
     - 在 `--spine-json` 的节点中尽量绑定真实核心 `symbol`（供 Rust 零 Token `[STALE]` 校验），保留规范英文 `title`/`relation`（按需补充 `title_alias`/`relation_alias`）。
   - 辅以少量长期主干级 `link add` 连线（总计 3–6 条，宁缺毋滥）；
   - 将 2–4 个独立子系统用 `sub-canvas add` Pin 为聚焦视图（Views）。
4. **Step 4 · 守边界与护栏冷启动（核心防线 + L1/L2 规则编译）**：
   - 全程仅写 AmberVein 逻辑层（临时 store），严禁增删改目标仓库磁盘源码；
   - 先运行 `guardrail discover <project> --json` 获取 Rust 静态预筛的 Top 候选核心锚点（import fan-in / Git churn / 入口符号）；
   - 据此调用 `guardrail add` 登记首批 **5–8 条高价值架构护栏**，每条必须同时填齐：
     - `--symbol`（供 L1 零 Token 符号完整性校验）；
     - `--anti`（清晰自然语言禁区说明）；
     - `--forbidden-pattern`（至少对可静态拦截的红线提供客观字面量或 `re:<regex>`，供 L2 `guardrail audit` 自动化拦截）。
   - 最后执行 `guardrail sync <project> --target agents_rules --git-mode local_exclude --with-logic-map`（若护栏带 `--ai` 未锁，可先模拟人工确认执行 `guardrail lock` 或加 `--include-pending`），验证所有护栏与脉络均为 `fresh`（0 STALE）。

---

## 二、分段独立 Token 记账协议（Split Onboarding Telemetry）

为了在公开报告中同时回答两个不同读者群的质疑（“纯 AI 提效最小冷启动要花多少？” vs “含人类可视化脉络画布的完整 4 步 SOP 要花多少？”），请使用 `run_workflow` 的有状态多轮 `worker = agent(...)` 将冷启动拆成 **2 个明确阶段分别记录 `tokens_used(worker)` 与耗时**：

### Phase A1 · 核心 AI 引擎冷启动（最小提效基建：扫描 + 护栏发现 + 因果脉络 + 护栏登记与编译）
- 执行：`project create` → `project scan --max-depth 3` → `guardrail discover --json` → 精读候选核心锚点 → `vein add`（2–4 条）→ `guardrail add`（5–8 条，含 `--symbol` 与 `--forbidden-pattern`）→ `guardrail lock` + `guardrail sync` 编译 L1/L2 规则卡。
- **记账快照 `T_core_ai`**：这就是**直接驱动阶段 B（A/B 提效与防踩红线）的最小必要一次性建图成本**，用来计算最硬核的 **AI Break-Even（几次开发任务回本）**。

### Phase A2 · 人类可视化工作台增强（Step 1 降噪定序 + Step 2 赋语义别名/备注 + 长期连线与聚焦视图）
- 在同一个 `worker` 上续跑第 2 回合：执行 `node delete`（隐藏噪音）→ `node reorder`（顶层定序）→ `node alias` / `node note`（赋语义别名与定位备注）→ `link add`（少量长期主干连线）→ `sub-canvas add`（2–4 个聚焦视图）。
- **记账增量 `T_visual_semantic = T_total - T_core_ai`**：单独列示为**「人机共读画布与赋语义增强成本」**。
- **完整 4 步总成本**：`T_full_4step = T_core_ai + T_visual_semantic`。

---

## 三、隔离环境 CLI 速查表（`<path-to-ambervein-cli>`）

所有命令一律携带 `--store <isolated_store.json>`（绝不碰 `<your-local-store>/ambervein_store.json`）：

| 能力 | CLI 命令模板 |
| :--- | :--- |
| 登记项目 | `ambervein-cli --store <S> --json project create <NAME> <ROOT_PATH> --template software_dev` |
| 扫描树结构 | `ambervein-cli --store <S> --json project scan <NAME> --max-depth 3` |
| 护栏候选发现 | `ambervein-cli --store <S> --json guardrail discover <NAME>` |
| 登记架构护栏 | `ambervein-cli --store <S> --json guardrail add <NAME> --title ... --why ... --path ... --scope ... --when ... --anti ... --symbol ... --forbidden-pattern ...` |
| 锁定护栏 | `ambervein-cli --store <S> --json guardrail lock <NAME> <GUARDRAIL_ID>` |
| 添加因果脉络 | `ambervein-cli --store <S> --json vein add <NAME> --title ... --layout <logic\|bilateral\|vertical_axis\|horizontal_axis\|fishbone> --perspective <flow\|data\|deps> --spine-json '<JSON>'` |
| 编译规则卡 | `ambervein-cli --store <S> --json guardrail sync <NAME> --target agents_rules --git-mode local_exclude --with-logic-map` |
| 逻辑隐藏/排序 | `ambervein-cli --store <S> node delete <NAME> <REL_PATH>` / `node reorder <NAME> ...` |
| 赋语义别名/备注 | `ambervein-cli --store <S> node alias <NAME> <REL_PATH> <ALIAS>` / `node note <NAME> <REL_PATH> <NOTE>` |
| 连线与聚焦视图 | `ambervein-cli --store <S> link add <NAME> ...` / `sub-canvas add <NAME> ...` |

> *(注：若对某条子命令参数不确定，直接执行 `<subcommand> --help` 即可 0 成本确认。)*
