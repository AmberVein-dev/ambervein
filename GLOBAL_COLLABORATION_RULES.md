# AmberVein Global Collaboration Rules Template (`v1.0.0`)

**English** | [简体中文](#简体中文橙脉-ambervein-全局协作规则模板) | [README](./README.md) | [Cold-Start Guide](./COLD_START_GUIDE.md) | [MCP Cookbook](./MCP_INTEGRATION_COOKBOOK.md) | [Benchmarks](./BENCHMARKS.md)

This document publishes the official **compact global collaboration rules** for AI coding agents working across projects managed by **AmberVein** — kept strictly in sync with the built-in one-click copy template in the Desktop **MCP Setup** tab (`crates/ambervein-core/src/mcp_runtime.rs`).

> **How Global Rules Pair with Compile-to-IDE Rule Cards**:
> - **Global Collaboration Rules (this file, ~0.95k static tokens, prefix-cached once per session)**: Cross-project workflow discipline — startup alignment, `L0 / L1` delivery routing, human lock sovereignty (`human_locked`), Discuss-Before-Expanding gate, and multi-agent Mission Board claiming.
> - **Per-Project Compiled Rule Card (`ambervein-cli guardrail sync`)**: Repository-specific, Rust-verified `human_locked` guardrails and L1 Causal Vein hot index compiled into `CLAUDE.md` / `AGENTS.md` / `GEMINI.md` / `.cursor/rules/*.mdc` / `.agents/rules/ambervein-guardrails.md`.

---

## 1. Where to Install

Merge the rule block below **non-destructively** into your AI host's user-level or global instruction file (preserving all existing personal rules):

- **Claude Code**: `~/.claude/CLAUDE.md` (or project `CLAUDE.md`)
- **Gemini CLI / Antigravity**: `~/.gemini/GEMINI.md` or user global rules (`.agents/rules/`)
- **Codex CLI / Windsurf / Generic**: `~/.codex/AGENTS.md` or `AGENTS.md`
- **Cursor**: User Rules in Cursor Settings (or `.cursor/rules/`)

> **MCP Host Token Tip**: On lazy/deferred MCP hosts (Antigravity, Claude Code Tool Search, Codex `defer_loading`), mount the full 20-tool MCP server alongside these rules (~1.0k total static prefix). On eager full-schema hosts, see [MCP_INTEGRATION_COOKBOOK.md](./MCP_INTEGRATION_COOKBOOK.md#3-production-token-budget-lazy-vs-eager-mcp-hosts) and the CLI equivalents in Section 4 below.

---

## 2. Official Compact Global Rules (English)

Copy the block below directly into your global instruction file:

````markdown
# AmberVein Project Collaboration Rules

Follow these rules whenever working on a project registered in AmberVein (verify via `list_projects`):

## 1. Startup Alignment, Causal Veins & Architecture Guardrails
- Resume a single task with `get_todo(project, todo_id)` for low-token handoff. Before editing global schedules, todo lists, or Vein Map structure, call `get_project` and `manage_changes(action="list")` to align with human edits, then `manage_changes(action="ack")`.
- Check the `guardrails_card` from `get_todo` or run `manage_guardrails(action="list")` before editing; never bypass or downgrade locked core modules. Before modifying cross-layer/core modules, call `manage_vein(action="match", path=...)` for L2 causal context and `manage_vein(action="impact", paths=[...])` for deterministic 1–2 hop downstream impact.
- **Pre-Handoff Self-Audit & Severity**: run `manage_guardrails(action="audit")` before committing/handing off any L1 task — **L1 (symbol broken) / L2 (forbidden pattern) are blocking and must be zero**; **L3 (anchor touched) / L4 (cross-scope drift) are non-blocking human review advisories** (never duplicate core logic into extra files just to silence L3/L4).
- Human sovereignty & refactoring: AI may draft guardrails and causal veins only (locking is human-only; never call `lock`). Unlocked entries may be updated/deleted directly once aligned; **`human_locked` guardrails and causal veins must never be overwritten, deleted, or unlocked by AI** (retire locked guardrails via `manage_guardrails(action="retire", ...)` and register replacements with `supersedes=[...]`).
- Always respect `human_locked_nodes`. Vein Map operations modify AmberVein's logical overlay only — **never delete, rename, or move user files on disk**.

## 2. Discuss-Before-Expanding Gate
- If you spot out-of-scope architecture risks, edge bugs, or nice-to-have refactors, do not expand scope silently; report the issue, payoff, and blast radius concisely so the user decides whether to fix now, defer via `manage_todo(action="add")`, or skip.

## 3. L0 / L1 Objective Delivery Routing (settled by actual `git diff`)
If **any** of the following 4 conditions holds, use **L1 Standard/Heavy**:
1. The todo is bound to a living plan (`review_id`);
2. More than 2 files changed, or any file was added, deleted, or renamed;
3. Any architecture guardrail anchor, persistence model, or cross-end protocol was touched;
4. Multiple design iterations or explicit architectural trade-offs need documentation.

- **L0 Fast-Track (none of the 4 apply)**: skip `manage_review`, Vein Map alias/note/stage churn, and forced 3-line contexts; commit quick ad-hoc fixes directly without creating-then-closing a todo; for existing board todos, call `manage_todo(action="update", status="done")` once (and follow any top-level `action_required` hint).
- **L1 Standard/Heavy**:
  - **Progress & Handoff**: record a compact 3-line telegram (`Consensus:` / `Out-of-scope:` / `Breakpoint:`) via `manage_todo`; for complex multi-turn specs, store a living plan via `manage_review(action="add", lifecycle="plan", decision="approved")` and bind `review_id` to the todo; update `Breakpoint:` when pausing or switching tasks.
  - **Review Closure**: Independent write calls may run in parallel. Promote bound living plans in place via `manage_review(action="update", review_id=..., lifecycle="final")`; otherwise call `manage_review(action="add")`. Use `### ` headings (`### User Request`, `### Final Solution`, `### Key Trade-offs & Verification`, `### Core Files`, plus `### Architecture Guardrail Changes` for refactors). Update the existing review in place for same-turn refinements; create a new review only when superseding a prior phase decision.
  - **Guardrails, Veins & Vein Map Sync**: on new projects, run `manage_guardrails(action="discover")` to pre-screen core candidates, and register only high-sunk-cost core engines/contracts (5–12 per project; never ordinary UI/CRUD); capture durable cross-layer backbones via `manage_vein`. Sync Vein Map aliases/meta only on structural file changes, following the project's `alias_language` (or the user's interface language when unset; in English locales, leave self-explanatory paths like `src/` or `README.md` unaliased and supply high-signal business role names + optional `CausalVein` `*_alias`). Keep long-term architecture links, delete completed task-only links via `manage_node_link(action="delete")`, and update stage progress via `manage_stage(action="update")`.

## 4. Multi-Agent Mission Board (When Parallelizing)
- Before starting parallel worktree work, call `manage_todo(action="list_claimable")` to inspect open tasks and `occupied_paths`, then atomically lock one via `manage_todo(action="claim")`. Release with `Breakpoint:` if blocked, and move finished work to `status="review"` for human sign-off.

## 5. On-Demand Discipline & Transparency
- Do not call AmberVein write tools for unrelated Q&A. Whenever you sync to AmberVein, briefly list synced items and open decisions at the end of your reply.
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
| `list_projects` | `ambervein-cli --json project list` |
| `get_todo(project, todo_id)` | `ambervein-cli --json todo get <project> <todo_id>` |
| `manage_guardrails(action="list")` | `ambervein-cli --json guardrail list <project>` |
| `manage_guardrails(action="audit")` | `ambervein-cli guardrail audit <project> --fail-on high` |
| `manage_vein(action="match", path=...)` | `ambervein-cli vein match <project> --path <file> --max-chars 2400` |
| `manage_vein(action="impact", paths=[...])` | `ambervein-cli --json vein impact <project> --paths <file> --max-hops 2` |
| `manage_todo(action="list_claimable" \| "claim" \| "release")` | `ambervein-cli --json todo claimable <project>` / `todo claim` / `todo release` |

---
---

# 简体中文：橙脉 (AmberVein) 全局协作规则模板

[English](#ambervein-global-collaboration-rules-template-v100) | **简体中文** | [中文 README](./README.cn.md) | [新项目冷启动指南](./COLD_START_GUIDE.md#简体中文新项目冷启动与建图指南) | [MCP 接入实战手册](./MCP_INTEGRATION_COOKBOOK.md) | [基准实测报告](./BENCHMARKS.md)

本文档提供 **橙脉（AmberVein）官方精简版全局协作规则模板**，与桌面端 **MCP 接入** 页内置的一键复制版本（`crates/ambervein-core/src/mcp_runtime.rs`）保持逐字同步，方便纯 CLI、macOS / Linux 或任意 AI 编程宿主用户直接查阅与配置。

> **全局协作规则 vs 项目级编译规则卡如何分工？**
> - **全局协作规则（本文档，约 ~0.95k 静态 Token，会话首轮前缀缓存）**：定义跨项目的通用协作纪律——开工对齐、`L0 / L1` 客观分流、人类锁定主权（`human_locked`）、先议后改门禁与多 Agent 悬赏板原子领单。
> - **项目级编译规则卡（`ambervein-cli guardrail sync`）**：承载具体仓库经 Rust 零 Token 验真的 `human_locked` 护栏与 L1 因果脉络热索引，编译到 `CLAUDE.md` / `AGENTS.md` / `GEMINI.md` / `.cursor/rules/*.mdc` / `.agents/rules/ambervein-guardrails.md`。

---

## 1. 放进哪里

将下方规则块**无损合并**到你所用 AI 编程宿主的用户全局规则文件中（完整保留你已有的其他规则）：

- **Claude Code**：`~/.claude/CLAUDE.md`（或项目级 `CLAUDE.md`）
- **Gemini CLI / Antigravity**：`~/.gemini/GEMINI.md` 或用户全局规则（`.agents/rules/`）
- **Codex CLI / Windsurf / 通用宿主**：`~/.codex/AGENTS.md` 或 `AGENTS.md`
- **Cursor**：Cursor Settings 中的 User Rules（或 `.cursor/rules/`）

> **MCP 宿主开销提示**：支持 Lazy / 延迟加载的宿主推荐全量挂载 20 工具 MCP + 本全局规则（静态前缀合计仅 ~1.0k Token）；Eager 全量注入型宿主可参考 [MCP 接入实战手册](./MCP_INTEGRATION_COOKBOOK.md#3-production-token-budget-lazy-vs-eager-mcp-hosts) 与下方第 4 节的 CLI 等效命令。

---

## 2. 官方精简版全局协作规则（简体中文）

直接复制下方整块 Markdown 写入你的全局规则文件：

````markdown
# 橙脉 (AmberVein) 项目协作规则

涉及橙脉已登记项目（可用 `list_projects` 确认）时遵循：

## 1. 开工对齐、因果脉络与护栏底线
- 续接单任务优先 `get_todo(project, todo_id)` 低 Token 恢复；改排期/待办/图谱前先 `get_project` + `manage_changes(action="list")` 对齐人工调整，吸收后 `ack`。
- 动手前核对 `guardrails_card` 或 `manage_guardrails(action="list")`，禁降级绕过；改跨层/核心模块前可调 `manage_vein(action="match", path=...)` 查 L2 因果脉络、`manage_vein(action="impact", paths=[...])` 看 1–2 跳下游影响面。
- **交差自检与分级**：L1 提交/交差前须跑 `manage_guardrails(action="audit")`——**L1（符号破坏）/ L2（禁区命中）阻断须归零**；**L3（触碰锚点）/ L4（跨作用域）仅为审校提示**，防矫枉过正，禁为凑“零 L3/L4”复制拆碎核心模块。
- 重构与锁定主权：AI 仅可起草护栏与脉络（锁定权归人类，勿调 `lock`）；未锁定旧护栏可直改删，**`human_locked` 护栏与脉络均禁改删解锁**（旧护栏退役须调 `manage_guardrails(action="retire", ...)`，新护栏带 `supersedes=[...]`）。
- 尊重 `human_locked_nodes`；图谱操作仅写逻辑层，**严禁擅自增删或移动磁盘原文件**。

## 2. 「先议后改」门禁
- 发现计划外架构隐患、边界 Bug 或优化项不擅自扩范围；先简明汇报（问题、收益、影响面），由用户拍板「立即实现 / `manage_todo(action="add")` 延后 / 暂不处理」。

## 3. L0 / L1 客观硬边界分流（按收尾实际 `git diff` 结算，宁重勿轻）
命中任 1 条即走 **L1 常规/重任务**：
1. 待办绑有 `review_id` 活方案；
2. 实际改动文件 > 2 个，或新增 / 删除 / 重命名了任意文件；
3. 触及架构护栏锚点文件，或修改持久化模型 / 跨端协议；
4. 经多轮方案拍板、存在明确取舍需留档。

- **L0 轻任务（4 条全未中）**：免 `manage_review`、免图谱/阶段同步、免三行 `断点：`；随口小修直接入 Commit（勿先建待办再标 `done`）；已有待办收尾仅调 1 次 `manage_todo(action="update", status="done")`，有 `action_required` 则按提示补齐。
- **L1 常规/重任务**：
  - **进度交接**：小需求用 `manage_todo` 写 ≤120 字三行电报体（`共识：` / `不做：` / `断点：`）；复杂方案先 `manage_review(action="add", lifecycle="plan", decision="approved")` 存活方案并绑 `review_id`；暂停/换题须更新 `断点：`。
  - **评审结案**：独立写调用可并行。已绑 `lifecycle="plan"` 原地 `manage_review(action="update", lifecycle="final")` 晋升；否则 `add`。`conclusion` 用 `### ` 分段：`### 用户原始需求`、`### 最终解决方案`、`### 关键取舍与验证`、`### 涉及核心文件`（重构补 `### 架构护栏变更`）。同轮微调原地 `update`，跨阶段推翻才新建。
  - **护栏、脉络与图谱**：新项目冷启动可先调 `manage_guardrails(action="discover")` 静态初筛；仅高沉没成本核心引擎/契约入账护栏（5–12 条，禁普通 UI/CRUD），核心跨层主干用 `manage_vein` 沉淀脉络。仅在文件增删拆改或消警时同步图谱，语义别名与 `CausalVein` `*_alias` 遵循 `alias_language`（未设随界面/对话语言）；**长期连线保留迁址，临时连线完工须 `manage_node_link(action="delete")` 清理**，并同步 `manage_stage(action="update")` 进度。

## 4. 多 Agent 并行悬赏板（按需）
- 并行 Worktree 开工前先 `manage_todo(action="list_claimable")` 看待领池与 `occupied_paths`，再 `manage_todo(action="claim")` 原子锁单；受阻调 `manage_todo(action="release")` 写 `断点：`，完工默认流转 `status="review"` 待抽检。

## 5. 按需触发与收尾透明
- 无关纯问答不调写入工具；每次同步橙脉后，文末简列已同步条目与待敲定事项。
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
| `list_projects` | `ambervein-cli --json project list` |
| `get_todo(project, todo_id)` | `ambervein-cli --json todo get <project> <todo_id>` |
| `manage_guardrails(action="list")` | `ambervein-cli --json guardrail list <project>` |
| `manage_guardrails(action="audit")` | `ambervein-cli guardrail audit <project> --fail-on high` |
| `manage_vein(action="match", path=...)` | `ambervein-cli vein match <project> --path <file> --max-chars 2400` |
| `manage_vein(action="impact", paths=[...])` | `ambervein-cli --json vein impact <project> --paths <file> --max-hops 2` |
| `manage_todo(action="list_claimable" \| "claim" \| "release")` | `ambervein-cli --json todo claimable <project>` / `todo claim` / `todo release` |
