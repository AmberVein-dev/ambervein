# AmberVein Global Collaboration Rules Template (`v1.1`)

**English** | [简体中文](#简体中文橙脉-ambervein-全局协作规则模板) | [README](./README.md) | [Cold-Start Guide](./COLD_START_GUIDE.md) | [MCP Cookbook](./MCP_INTEGRATION_COOKBOOK.md) | [Benchmarks](./BENCHMARKS.md)

This document publishes the official **compact global collaboration rules** for AI coding agents working across projects managed by **AmberVein** — kept strictly in sync with the built-in one-click copy template in the Desktop **AI / MCP** tab (`crates/ambervein-core/src/mcp_runtime.rs`).

> **How Global Rules Pair with Rule Cards & Hooks**:
> - **Global Collaboration Rules (this file, ~0.95k static tokens, prefix-cached once per session)**: Cross-project workflow discipline — startup alignment, `L0 / L1` delivery routing, human lock sovereignty (`human_locked`), Discuss-Before-Expanding gate, and multi-agent Mission Board claiming.
> - **Per-Project Compiled Rule Card & Hooks (`ambervein-cli guardrail sync` + `PreToolUse` / `Stop` hooks)**: Repository-specific, Rust-verified `human_locked` guardrails and automatic per-file context injection. Because agents will not always remember to call `vein(action="match")` before every edit, pairing this file with a compiled rule card and `PreToolUse` hook (see [MCP_INTEGRATION_COOKBOOK.md](./MCP_INTEGRATION_COOKBOOK.md)) makes context delivery consistent.
> - **Lightweight by Default for Early Prototypes**: Rules apply only to repositories registered in AmberVein. During early solo exploration, you do not need to create todos or formal plans up front — edit freely, and lock core modules only once their contracts stabilize.

---

## 1. Where to Install

Merge the rule block below **non-destructively** into your AI host's user-level or global instruction file (preserving all existing personal rules):

- **Claude Code**: `~/.claude/CLAUDE.md` (or project `CLAUDE.md`)
- **Gemini CLI / Antigravity**: `~/.gemini/GEMINI.md` or user global rules (`.agents/rules/`)
- **Codex CLI / Windsurf / Generic**: `~/.codex/AGENTS.md` or `AGENTS.md`
- **Cursor**: User Rules in Cursor Settings (or `.cursor/rules/`)

> **MCP Host Token Tip**: The consolidated **8-tool MCP server** (`project`, `vein`, `guardrail`, `git`, `todo`, `review`, `canvas`, `stage`) stays **`<= 10.5 KB`** total wire size with zero bare `object` schemas, working cleanly on both lazy/deferred and eager MCP hosts. Pure CLI equivalents are listed in Section 4 below.

---

## 2. Official Compact Global Rules (English)

Copy the block below directly into your global instruction file:

````markdown
# AmberVein Project Collaboration Rules

For projects registered in AmberVein (verify via `project(action="list")`; 8 tools: `project`/`vein`/`guardrail`/`git`/`todo`/`review`/`canvas`/`stage`):

## 1. Startup Alignment, Locked vs. Exploration Zones & Architecture Guardrails
- Resume a task via `todo(action="get", project, todo_id)` (low-token). Before editing schedules, boards, or Vein Map, call `project(action="get")` to align with human edits.
- **Locked Zone vs. Exploration Zone**: check `guardrails_card` or `guardrail(action="list")` first — **obey `human_locked` guardrails (never bypass/downgrade): never casually edit protected modules unless explicitly requested; when explicitly asked to refine one, work within its contract (never force manual unlock first) and hand off via L3 review or the 1-second collision loop for confirmation; if intent is ambiguous, ask in 1 plain-language sentence before acting — never unilaterally bypass or rewrite locked zones**. **Refactor unprotected exploration zones boldly without legacy patches**. Before cross-layer/core edits, call `vein(action="match", path=...)` and `vein(action="impact", paths=[...])` for L2 context & 1–2 hop impact.
- **Exploration Graduation Proposals**: when a high-sunk-cost core algorithm, engine, or cross-end contract stabilizes after polish (or a painful bug hotspot is fixed) and is unguarded, proactively call `guardrail(action="propose")` (plain-language reason, anchor symbols, optional L2 regexes) and ask in 1 sentence at reply end whether to lock it. Never spam proposals for routine UI tweaks or unstable drafts.
- **Pre-Handoff Audit**: run `guardrail(action="audit")` before L1 handoff — **L1 (broken symbol) / L2 (forbidden pattern) must be zero**; **L3 (anchor touched) / L4 (cross-scope) are non-blocking advisories** (never duplicate core logic just to silence L3/L4). If `audit` returns blocking issues, `stale_guardrail_count`, `pending_proposal_count`, or `advisory_slot`, end your reply with a 1-sentence heads-up (stay silent when all clear).
- **Sovereignty & Boundaries**: `human_locked` Architecture Guardrails are the sole human lock (AI drafts/proposes only; never call `lock` or edit/delete/unlock locked ones — use `supersedes=[...]` for replacements). `canvas` owns macro skeletons, colors/notes/stages, multimodal triage/finals & convergence milestones; `vein` owns file/symbol causal chains. Logical overlay only — **never mutate user files on disk**.

## 2. Discuss-Before-Expanding Gate
- Do not expand scope silently on out-of-scope risks, edge bugs, or refactors; briefly report issue, payoff & blast radius so the user chooses: fix now, defer via `todo(action="add")`, or skip.

## 3. L0 / L1 Delivery Routing (by actual `git diff`)
Use **L1** if any holds: 1. todo has `review_id` plan; 2. >2 files changed or any add/delete/rename; 3. guardrail anchor, persistence model, or cross-end protocol touched; 4. multi-turn design trade-offs need docs.

- **L0 (none apply)**: skip `review`, Vein Map/stage sync & 3-line contexts; commit ad-hoc fixes directly; for board todos call `todo(action="update", status="done")` once (follow any `action_required`).
- **L1 Standard/Heavy**:
  - **Progress**: log 3-line telegram (`Consensus:`/`Out-of-scope:`/`Breakpoint:`) via `todo`; store complex plans via `review(action="add", lifecycle="plan", decision="approved")` & bind `review_id`; update `Breakpoint:` on pause.
  - **Review Closure**: parallelize independent writes. Promote bound plans via `review(action="update", review_id=..., lifecycle="final")`, else `add`. Headings: `### User Request`, `### Final Solution`, `### Key Trade-offs & Verification`, `### Core Files` (plus `### Architecture Guardrail Changes` for refactors). Update in place for same-turn tweaks.
  - **Guardrails, Veins & Map**: on new repos run `guardrail(action="discover")` first; register only high-sunk-cost core engines/contracts (5–12/repo; no UI/CRUD) and author `vein`s as 4–6 plain-language user feature flow steps (tuck helper files under `branches`, fill `*_alias`). Sync map aliases/meta only on structural changes per `alias_language` (leave self-explanatory English paths like `src/` unaliased). **Never delete completed milestones across versions (chain `old -> new`)**, remove task-only links via `canvas(action="delete_link")`, and sync `stage(action="update")`.

## 4. Multi-Agent Mission Board (When Parallelizing)
- Parallel worktrees: call `todo(action="list_claimable")` for open tasks & `occupied_paths`, lock via `todo(action="claim")`, release with `Breakpoint:` if blocked, and set `status="review"` when done.

## 5. On-Demand Discipline & Transparency
- Skip write tools on unrelated Q&A. End every sync reply with a brief list of synced items and open decisions.
````

---

## 3. One-Click Non-Destructive Merge Prompt (English)

If you prefer letting your coding agent install or update the section for you, paste this prompt:

```text
Please merge the "AmberVein Project Collaboration Rules" from GLOBAL_COLLABORATION_RULES.md non-destructively into your global instruction file (e.g. `GEMINI.md`, `CLAUDE.md`, `AGENTS.md`, `.agents/rules/`, or `.cursor/rules/`).
Requirement: preserve all existing user rules; update any prior AmberVein section in place without overwriting unrelated content.
```

---

## 4. CLI-Only / Zero-MCP-Schema Quick Equivalents

Using `ambervein-cli` directly (e.g. on macOS/Linux without the desktop app, or in zero-MCP-schema mode on eager hosts)? Every core governance call has a 1:1 local CLI command:

| MCP Tool Action | `ambervein-cli` Equivalent |
| :--- | :--- |
| `project(action="list")` | `ambervein-cli --json project list` |
| `todo(action="get", project, todo_id)` | `ambervein-cli --json todo get <project> <todo_id>` |
| `guardrail(action="list")` | `ambervein-cli --json guardrail list <project>` |
| `guardrail(action="audit")` | `ambervein-cli guardrail audit <project> --fail-on high` |
| `vein(action="match", path=...)` | `ambervein-cli vein match <project> --path <file> --max-chars 2400` |
| `vein(action="impact", paths=[...])` | `ambervein-cli --json vein impact <project> --paths <file> --max-hops 2` |
| `todo(action="list_claimable" \| "claim" \| "release")` | `ambervein-cli --json todo claimable <project>` / `todo claim` / `todo release` |

---
---

# 简体中文：橙脉 (AmberVein) 全局协作规则模板

[English](#ambervein-global-collaboration-rules-template-v11) | **简体中文** | [中文 README](./README.cn.md) | [新项目冷启动指南](./COLD_START_GUIDE.md#简体中文新项目冷启动与建图指南) | [MCP 接入实战手册](./MCP_INTEGRATION_COOKBOOK.md) | [基准实测报告](./BENCHMARKS.md)

本文档提供 **橙脉（AmberVein）官方精简版全局协作规则模板**，与桌面端 **AI / MCP** 页内置的一键复制版本（`crates/ambervein-core/src/mcp_runtime.rs`）保持逐字同步，方便纯 CLI、macOS / Linux 或任意 AI 编程宿主用户直接查阅与配置。

> **全局协作规则如何与项目规则卡、Hook 配合？**
> - **全局协作规则（本文档，约 ~0.95k 静态 Token，会话首轮前缀缓存）**：定义跨项目的通用协作纪律——开工对齐、`L0 / L1` 客观分流、人类锁定主权（`human_locked`）、先议后改门禁与多 Agent 悬赏板原子领单。
> - **项目级编译规则卡与 Hook（`ambervein-cli guardrail sync` + `PreToolUse` / `Stop` Hook）**：承载具体仓库经 Rust 验真的 `human_locked` 护栏与读写前自动上下文注入。由于 AI 并非每次改文件前都会主动记着调用 `vein(action="match")`，建议同时启用项目规则同步与 `PreToolUse` Hook（配置见 [MCP_INTEGRATION_COOKBOOK.md](./MCP_INTEGRATION_COOKBOOK.md)），让上下文在编码前自动送达。
> - **早期原型可轻装使用**：规则仅作用于已在橙脉登记的项目。单人探索新项目时无需提前建待办或走评审流程，直接编写与重构即可；待核心模块稳定后再按需锁定保护。

---

## 1. 放进哪里

将下方规则块**无损合并**到你所用 AI 编程宿主的用户全局规则文件中（完整保留你已有的其他规则）：

- **Claude Code**：`~/.claude/CLAUDE.md`（或项目级 `CLAUDE.md`）
- **Gemini CLI / Antigravity**：`~/.gemini/GEMINI.md` 或用户全局规则（`.agents/rules/`）
- **Codex CLI / Windsurf / 通用宿主**：`~/.codex/AGENTS.md` 或 `AGENTS.md`
- **Cursor**：Cursor Settings 中的 User Rules（或 `.cursor/rules/`）

> **MCP 宿主开销提示**：收口后的 **8 工具极简 MCP**（`project`/`vein`/`guardrail`/`git`/`todo`/`review`/`canvas`/`stage`）总体积严控 **`<= 10.5 KB`** 且零裸 `object`，Lazy 与 Eager 宿主均可轻装直挂；纯 CLI 等效命令见下方第 4 节。

---

## 2. 官方精简版全局协作规则（简体中文）

直接复制下方整块 Markdown 写入你的全局规则文件：

````markdown
# 橙脉 (AmberVein) 项目协作规则

已登记项目（`project(action="list")` 确认）遵循（8 工具：`project`/`vein`/`guardrail`/`git`/`todo`/`review`/`canvas`/`stage`）：

## 1. 开工对齐、探索区 vs 固化区与护栏底线
- 续接单任务优先 `todo(action="get", project, todo_id)` 低 Token 恢复；改全局排期/待办/图谱前先 `project(action="get")` 对齐。
- **固化区 vs 探索区**：动手前核对 `guardrails_card` 或 `guardrail(action="list")`——**固化区（`human_locked`）严守红线、禁降级绕过：未经用户明确要求禁顺手改动受保护模块；用户点名精修时在契约内正常改动（不必逼用户先手动解锁），交差由 L3 审校或撞线 1 秒闭环交用户确认；需求模糊不确定是否改保护区时，先用 1 句人话确认再动手，绝不擅自绕开或重写保护区**。**未保护探索区大胆重构，禁叠旧补丁**。改核心/跨层前调 `vein(action="match", path=...)` 与 `vein(action="impact", paths=[...])` 查 L2 脉络与 1–2 跳影响面。
- **探索毕业主动提案**：高沉没成本核心算法/引擎/跨端契约经多轮打磨定型（或高痛觉雷区刚修稳）且未受保护时，主动调 `guardrail(action="propose")` 递交草案（人话原因、锚点符号、可选 L2 防绕过正则），文末 1 句话问用户是否锁定固化；严禁对普通 UI 微调或未定型草稿滥提。
- **交差自检**：L1 交差前跑 `guardrail(action="audit")`——**L1（符号破坏）/ L2（禁区）阻断归零**；**L3（锚点）/ L4（跨作用域）仅审校提示**，防矫枉过正，禁为凑零拆碎核心模块。若返回阻断、`stale_guardrail_count`、`pending_proposal_count` 或 `advisory_slot`，须在当次回复末尾用 1 句话主动提醒用户，全绿则零打扰。
- **主权与边界**：唯一人工锁为 `human_locked` 架构护栏（AI 禁调 `lock`，禁改删解锁，替换带 `supersedes=[...]`）；`canvas` 管宏观骨架/着色备注/阶段/多模态定稿/收束里程碑，`vein` 管文件/函数因果链；图谱仅写逻辑层，**禁动磁盘原文件**。

## 2. 「先议后改」门禁
- 计划外隐患、边界 Bug 或优化不擅自扩范围；简报问题/收益/影响面，交用户拍板「即做 / `todo(action="add")` 延后 / 不做」。

## 3. L0 / L1 客观分流（按收尾 `git diff` 结算，宁重勿轻）
中任 1 条即走 **L1**：1. 待办绑 `review_id`；2. 改 > 2 个文件或增删重命名；3. 触架构护栏锚点或改持久化/跨端协议；4. 经多轮方案拍板需留档。

- **L0（全未中）**：免 `review`/图谱阶段/三行断点；小修直 Commit；已有待办仅调 1 次 `todo(action="update", status="done")`，有 `action_required` 按提示补齐。
- **L1 常规/重任务**：
  - **进度交接**：小需求 `todo` 写 ≤120 字三行电报体（`共识：`/`不做：`/`断点：`）；复杂方案 `review(action="add", lifecycle="plan", decision="approved")` 绑 `review_id`；暂停更新 `断点：`。
  - **评审结案**：独立写调用可并行。已绑 `plan` 原地 `review(action="update", lifecycle="final")` 晋升，否则 `add`。`conclusion` 用 `### ` 分段：`### 用户原始需求`、`### 最终解决方案`、`### 关键取舍与验证`、`### 涉及核心文件`（重构补 `### 架构护栏变更`）。同轮原地 `update`，跨阶段推翻才新建。
  - **护栏/脉络/图谱**：冷启动先 `guardrail(action="discover")` 初筛；仅高沉没成本核心入账护栏（5–12 条，禁 UI/CRUD），`vein` 按用户可见功能建 4–6 步人话主干（子文件挂 `branches`、补 `*_alias`）。仅结构变化同步图谱，别名随 `alias_language`；**跨版本严禁删已完结里程碑（链式接力 `旧里程碑→新里程碑`）**，临时线完工 `canvas(action="delete_link")` 清理，同步 `stage(action="update")`。

## 4. 多 Agent 并行悬赏板（按需）
- 并行 Worktree 先 `todo(action="list_claimable")` 看待领池与 `occupied_paths`，再 `todo(action="claim")` 锁单；受阻 `todo(action="release")` 写 `断点：`，完工转 `status="review"`。

## 5. 按需触发与收尾透明
- 纯问答不调写入；每次同步橙脉后文末简列已同步条目与待敲定项。
````

---

## 3. 一键让 AI 无损合并的提示词（简体中文）

如果你想直接让 AI 帮你写入或原地更新全局规则，把下面这段话连同第 2 节规则块发给它即可：

```text
请帮我将 GLOBAL_COLLABORATION_RULES.md 中的「橙脉 (AmberVein) 项目协作规则」无损合并到你当前的全局规则 / 指令文件中（如 `GEMINI.md`、`CLAUDE.md`、`AGENTS.md`、`.agents/rules/` 或 `.cursor/rules/`）。
要求：完整保留我已有的其他全局规则，若已存在旧版橙脉规则则原地更新，不要删除或覆盖无关内容。
```

---

## 4. 纯 CLI / 零 MCP Schema 场景等效速查

如果你在 macOS / Linux 下仅使用 `ambervein-cli`，或在 Eager 宿主中采用零 MCP Schema 模式，核心动作均有一一对应的本地 CLI 命令：

| MCP 工具动作 | `ambervein-cli` 等效命令 |
| :--- | :--- |
| `project(action="list")` | `ambervein-cli --json project list` |
| `todo(action="get", project, todo_id)` | `ambervein-cli --json todo get <project> <todo_id>` |
| `guardrail(action="list")` | `ambervein-cli --json guardrail list <project>` |
| `guardrail(action="audit")` | `ambervein-cli guardrail audit <project> --fail-on high` |
| `vein(action="match", path=...)` | `ambervein-cli vein match <project> --path <file> --max-chars 2400` |
| `vein(action="impact", paths=[...])` | `ambervein-cli --json vein impact <project> --paths <file> --max-hops 2` |
| `todo(action="list_claimable" \| "claim" \| "release")` | `ambervein-cli --json todo claimable <project>` / `todo claim` / `todo release` |
