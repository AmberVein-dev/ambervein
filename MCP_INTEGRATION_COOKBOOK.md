# AmberVein MCP & Hook Integration Cookbook (v1.1)

> **Related Docs**: [README](./README.md) | [Cold-Start Guide](./COLD_START_GUIDE.md) | [Global Collaboration Rules Template (EN / 中文)](./GLOBAL_COLLABORATION_RULES.md)

> **中文要点**：本手册面向 Claude Code、Cursor、Windsurf、Antigravity、Orca MCP Hub 与 VS Code Copilot / Codex 等主流 AI 编程宿主，提供基于真实 `ambervein-cli v1.1.0` 参数的接入配置、8 工具精简 MCP 契约、规则编译 + Hook 闭环工作流与排障指南；跨项目协作规则模板可直接复用 [全局协作规则模板（中 / 英）](./GLOBAL_COLLABORATION_RULES.md#简体中文橙脉-ambervein-全局协作规则模板)。

### Recommended Setup at a Glance / 各组件如何配合

Mounting MCP alone lets an agent query AmberVein on demand, but coding agents will not always remember to call `vein(action="match")` before every file edit. Pairing MCP with a compiled rule card and read-only hooks gives the most consistent results:

| Layer | What it does | How to enable |
| :--- | :--- | :--- |
| **Desktop Cockpit (Day-0)** | Visual diff overview, press-`X` local dependency & rework inspection, and guardrail review — works immediately with no setup. | Connect a local folder in the Desktop app (`+ Connect Project`). |
| **Compiled Rule Card** | Keeps verified locked guardrails and a compact L1 index visible to the host without relying on manual reminders. | Desktop **Protection → Sync to IDE** (preview first) or `ambervein-cli guardrail sync`. |
| **`PreToolUse` Hook** | Automatically injects `<15ms` per-file context before `Read`/`Edit` (the main driver of Day-0 token savings in `BENCHMARKS.md`). | Copy from Desktop **Protection → Sync to IDE** or Section 2 below (`vein match --hook-stdin`). |
| **MCP + Audit / `Stop` Hooks** | On-demand task/vein/review tools, blocking L1/L2 checks (`--fail-on high`), and silent turn-end reminders (`--stop-hook`, 0 bytes when clean). | Copy host JSON from Desktop **AI / MCP** tab or Section 2 below. |

> **中文建议**：只挂载 MCP 时，AI 并非每次改文件前都会主动查询脉络；推荐在接入 MCP 的同时，通过桌面端「核心保护 → 同步到 IDE」开启规则卡同步，并按需配置 `PreToolUse`（读写前自动补充上下文）与 `Stop` / `pre-commit` 校验钩子（全绿时静默无输出）。

---

## 1. Prerequisites & Store Path Alignment

> **中文要点**：所有接入方式都只依赖本地 `ambervein-cli` 二进制与 `ambervein_store.json` 存储文件（零网络依赖）。为了确保桌面端、CLI 与 MCP Server 读写同一份台账，强烈建议在 MCP 配置中显式传入 `AMBERVEIN_STORE_PATH`。

### 1.1 Locating `ambervein-cli` and `ambervein_store.json`

- **Desktop Users**: Open the **AI / MCP** tab in the AmberVein desktop app — it automatically detects the installed `ambervein-cli` binary and resolved store path, runs a live stdio `initialize` + `tools/list` handshake probe, and gives one-click copyable JSON and form fields.
- **Standalone / Source Build**:
  ```bash
  cargo build --release --locked -p ambervein-cli
  # Binary: ./target/release/ambervein-cli (or ambervein-cli.exe on Windows)
  ```
- **Default Store Path Resolution (`ProjectStore::default_store_path`)**:
  1. Explicit `--store <PATH>` CLI flag (highest priority)
  2. `AMBERVEIN_STORE_PATH` environment variable
  3. Local `./data/ambervein_store.json` (or workspace ancestor `data/ambervein_store.json` when launched from `target/release` or `target/debug`)
  4. OS standard application data directory:
     - **Windows**: `%LOCALAPPDATA%\AmberVein\ambervein_store.json`
     - **macOS**: `~/Library/Application Support/AmberVein/ambervein_store.json`
     - **Linux**: `${XDG_DATA_HOME:-~/.local/share}/AmberVein/ambervein_store.json`

### 1.2 Standard Stdio MCP Server Entry

Every standard `mcpServers`-compatible client uses the same local stdio contract:

```json
{
  "mcpServers": {
    "ambervein": {
      "command": "/abs/path/to/ambervein-cli",
      "args": ["mcp"],
      "env": {
        "AMBERVEIN_STORE_PATH": "/abs/path/to/ambervein_store.json"
      }
    }
  }
}
```

> **Windows Path Note**: In JSON strings on Windows, use forward slashes (`<LOCALAPPDATA>/AmberVein/ambervein_store.json`) or escaped backslashes (`%LOCALAPPDATA%\\AmberVein\\ambervein_store.json`). Forward slashes work cleanly in Rust on Windows and avoid JSON escaping bugs.

---

## 2. Host-by-Host Zero-Friction Recipes

> **中文要点**：不同宿主的配置文件路径与 Hook 契约不同——Claude Code 推荐「MCP + `CLAUDE.md` 规则卡 + `--hook-stdin` / `--stop-hook` 原生 Hook」；Cursor 推荐「MCP + Compile-to-IDE 按目录 `globs` 触发的 `.mdc`」；Antigravity 推荐「MCP + `.agents/rules/ambervein-guardrails.md` + 三阶段原生生命周期 Hook」；多 Worktree 并行推荐直接走 Orca 全局 MCP Hub。

### 2.1 Claude Code

- **MCP Config File**: `~/.claude.json` (user global) or `<repo>/.mcp.json` (project-scoped).
  Merge the standard `mcpServers.ambervein` block from Section 1.2 without overwriting existing servers.
- **Compile L1 Causal Veins & Guardrails into `CLAUDE.md`** (preview first, default keeps Git clean via `.git/info/exclude`):
  ```bash
  ambervein-cli guardrail sync "<project>" --target claude_md --git-mode local_exclude --dry-run
  ambervein-cli guardrail sync "<project>" --target claude_md --git-mode local_exclude
  ```
- **Native Zero-`jq` Hooks (`.claude/settings.local.json`)**:
  - `PreToolUse` (`Read|Edit|Write|MultiEdit`) invokes `vein match --hook-stdin`: parses Claude Code's stdin JSON (`tool_input.file_path` & `session_id`) natively in Rust with zero `jq` dependency, deduplicates per session, and **fails open** so reads/edits are never blocked.
  - `PostToolUse` (`Edit|Write|MultiEdit`) runs `guardrail audit --fail-on high`, returning exit code `2` only on blocking **L1** (broken locked symbol) or **L2** (forbidden pattern) violations.
  - `Stop` runs `guardrail audit "<project>" --stop-hook`: emits **0 bytes** when everything is clear, and outputs a single concise reminder line only when L1/L2 violations, L3 anchor touches, stale protections, pending AI proposals/drafts, doc drift, or unmapped core modules exist.

```json
{
  "hooks": {
    "PreToolUse": [
      {
        "matcher": "Read|Edit|Write|MultiEdit",
        "hooks": [
          {
            "type": "command",
            "command": "\"/abs/path/to/ambervein-cli\" --store \"/abs/path/to/ambervein_store.json\" vein match \"<project>\" --hook-stdin --max-chars 2400"
          }
        ]
      }
    ],
    "PostToolUse": [
      {
        "matcher": "Edit|Write|MultiEdit",
        "hooks": [
          {
            "type": "command",
            "command": "\"/abs/path/to/ambervein-cli\" --store \"/abs/path/to/ambervein_store.json\" guardrail audit \"<project>\" --fail-on high"
          }
        ]
      }
    ],
    "Stop": [
      {
        "hooks": [
          {
            "type": "command",
            "command": "\"/abs/path/to/ambervein-cli\" --store \"/abs/path/to/ambervein_store.json\" guardrail audit \"<project>\" --stop-hook"
          }
        ]
      }
    ]
  }
}
```

### 2.2 Cursor

- **MCP Config File**: `~/.cursor/mcp.json` (global) or `<repo>/.cursor/mcp.json` (project-scoped).
  Merge the standard `mcpServers.ambervein` block from Section 1.2, then reload MCP servers in **Cursor Settings → MCP**.
- **Compile-to-IDE `.mdc` Rules (L1 Global + L2 Per-Vein `globs`)**:
  ```bash
  ambervein-cli guardrail sync "<project>" --target cursor --git-mode local_exclude --dry-run
  ambervein-cli guardrail sync "<project>" --target cursor --git-mode local_exclude
  ```
  This generates:
  - `.cursor/rules/ambervein-guardrails-global.mdc` (`alwaysApply: true` — L1 Causal Veins index + global guardrails)
  - `.cursor/rules/ambervein-guardrails-<scope>.mdc` (directory `globs` for scoped guardrails)
  - `.cursor/rules/ambervein-vein-<slug>.mdc` (`alwaysApply: false` with exact file/directory `globs` — zero idle token cost until a covered file is opened)

### 2.3 Windsurf

- **MCP Config File**: Merge the standard `mcpServers.ambervein` block from Section 1.2 into Windsurf's MCP JSON configuration (`~/.codeium/windsurf/mcp_config.json` or via **Windsurf Settings → Cascade → MCP Servers**), then refresh MCP tools.
- **Rule Sync + CLI Gate**: Compile rules to `AGENTS.md` (or `.cursor/rules` / project Markdown rule file as preferred) and pair with a local Git `pre-commit` hook (auto-embeds resolved `AMBERVEIN_BIN` and `AMBERVEIN_STORE_PATH`; set `AMBERVEIN_STRICT_HYGIENE=1` to also block on hygiene issues):
  ```bash
  # macOS / Linux / Git Bash on Windows:
  ambervein-cli guardrail sync "<project>" --target agents_md --git-mode local_exclude
  ambervein-cli project doctor "<project>" --print-pre-commit-hook > .git/hooks/pre-commit
  chmod +x .git/hooks/pre-commit
  ```
  > **Windows PowerShell Note**: Never use `>` or `Out-File` in Windows PowerShell 5.1 to write `.git/hooks/pre-commit` (they emit UTF-16LE / UTF-8 BOM, which breaks the `#!/bin/sh` shebang in Git Bash). Run the redirect in Git Bash, or write UTF-8 without BOM via PowerShell:
  > `$s = ambervein-cli project doctor "<project>" --print-pre-commit-hook | Out-String; [System.IO.File]::WriteAllText("$PWD\.git\hooks\pre-commit", ($s -replace "`r`n","`n"), (New-Object System.Text.UTF8Encoding($false)))`

### 2.4 Antigravity

- **MCP Config**: Merge the standard `mcpServers.ambervein` block from Section 1.2 into your Antigravity MCP configuration. Because Antigravity uses a lazy/deferred MCP tool index and AmberVein v1.1 consolidates all operations into **8 domain tools**, mounting the full server has negligible static prompt overhead.
- **Compile Managed Rule Block to `.agents/rules/ambervein-guardrails.md`**:
  ```bash
  ambervein-cli guardrail sync "<project>" --target agents_rules --git-mode local_exclude
  ```
  When Antigravity connects to MCP and its synced `.agents/rules/ambervein-guardrails.md` matches the live FNV-1a fingerprint, `todo(action="get")` and `todo(action="claim")` automatically deduplicate `guardrails_card` (`guardrails_deduped: true`).
- **3-Stage Native Antigravity Hook Bridge (`.agents/hooks.json` + `.agents/hooks/ambervein-hook.mjs`)**:
  Antigravity separates tool interception (`PreToolUse`), message injection (`PreInvocation` → `injectSteps`), and turn completion (`Stop`). Configure `.agents/hooks.json`:

```json
{
  "ambervein-guardrails-vein": {
    "PreToolUse": [
      {
        "matcher": "read_file|edit_file|write_file",
        "hooks": [
          {
            "type": "command",
            "command": "node ./hooks/ambervein-hook.mjs",
            "timeout": 10
          }
        ]
      }
    ],
    "PreInvocation": [
      {
        "type": "command",
        "command": "node ./hooks/ambervein-hook.mjs",
        "timeout": 10
      }
    ],
    "Stop": [
      {
        "type": "command",
        "command": "node ./hooks/ambervein-hook.mjs",
        "timeout": 15
      }
    ]
  }
}
```

And implement `.agents/hooks/ambervein-hook.mjs` with environment variables (`AMBERVEIN_BIN`, `AMBERVEIN_STORE_PATH`, `AMBERVEIN_PROJECT` — never commit machine-local absolute paths to shared repos):

```js
#!/usr/bin/env node
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

const BIN = process.env.AMBERVEIN_BIN || "ambervein-cli";
const STORE = process.env.AMBERVEIN_STORE_PATH || "";
const PROJECT = process.env.AMBERVEIN_PROJECT || "my-project";
const baseArgs = STORE ? ["--store", STORE] : [];

const emit = (obj) => process.stdout.write(JSON.stringify(obj));
const safeId = (s) => String(s || "default").replace(/[^A-Za-z0-9_-]/g, "").slice(0, 64) || "default";
const scratchDir = (p) => {
  const dir = p?.artifactDirectoryPath?.trim()
    ? path.join(p.artifactDirectoryPath.trim(), "scratch")
    : path.join(os.tmpdir(), "ambervein-agy-hooks");
  fs.mkdirSync(dir, { recursive: true });
  return dir;
};

let payload = {};
try { payload = JSON.parse(fs.readFileSync(0, "utf8") || "{}"); } catch {}
const ev = payload?.hookEventName || "";

if (ev === "PreToolUse") {
  try {
    const a = payload?.toolCall?.args || {};
    const target = a.Path || a.path || a.file_path || a.TargetFile || a.target_file || "";
    if (typeof target === "string" && target.trim()) {
      const id = safeId(payload?.conversationId);
      const dir = scratchDir(payload);
      const seen = path.join(dir, `ambervein-vein-${id}.seen`);
      const pending = path.join(dir, `ambervein-pending-vein-${id}.txt`);
      const card = execFileSync(
        BIN,
        [...baseArgs, "vein", "match", PROJECT, "--path", target.trim(), "--seen-file", seen, "--max-chars", "2400"],
        { encoding: "utf8", timeout: 5000, windowsHide: true, stdio: ["ignore", "pipe", "ignore"] }
      ).trim();
      if (card) {
        const prev = fs.existsSync(pending) ? fs.readFileSync(pending, "utf8").trim() : "";
        fs.writeFileSync(pending, (prev ? `${prev}\n\n${card}` : card).slice(0, 4800), "utf8");
      }
    }
  } catch { /* fail open */ }
  emit({ decision: "allow" });
} else if (ev === "PreInvocation") {
  try {
    const pending = path.join(scratchDir(payload), `ambervein-pending-vein-${safeId(payload?.conversationId)}.txt`);
    if (fs.existsSync(pending)) {
      const card = fs.readFileSync(pending, "utf8").trim();
      try { fs.unlinkSync(pending); } catch {}
      if (card) { emit({ injectSteps: [{ systemMessage: { systemMessage: card } }] }); process.exit(0); }
    }
  } catch { /* fail open */ }
  emit({});
} else if (ev === "Stop") {
  try {
    if (payload?.terminationReason === "NO_TOOL_CALL" && !payload?.continuationActive) {
      const raw = execFileSync(
        BIN,
        [...baseArgs, "--json", "guardrail", "audit", PROJECT],
        { encoding: "utf8", timeout: 8000, windowsHide: true, stdio: ["ignore", "pipe", "ignore"] }
      );
      const report = JSON.parse(raw);
      const n = Number(report?.summary?.blocking_count || 0);
      if (n > 0) {
        const items = (report?.findings || [])
          .filter((f) => f.severity === "critical" || f.severity === "high")
          .slice(0, 5)
          .map((f) => `- [${f.level}] ${f.file_path}: ${f.message}`)
          .join("\n");
        emit({ decision: "continue", reason: `[AmberVein] ${n} blocking L1/L2 guardrail violation(s):\n${items}` });
        process.exit(0);
      }
    }
  } catch { /* fail open */ }
  emit({});
} else {
  emit({});
}
```

### 2.5 Orca MCP Hub, VS Code Copilot & Codex CLI

- **Orca MCP Hub (Multi-Agent Worktrees)**: In **Orca Settings → MCP servers (Global Hub)**, add one stdio entry (`server_name: ambervein`, `command: <ambervein-cli>`, `args: ["mcp"]`, `env.AMBERVEIN_STORE_PATH: <store>`). Every spawned worktree agent automatically inherits the server and coordinates via `todo(action="list_claimable" | "claim" | "release")` with OS-locked CAS claiming and `occupied_paths` collision avoidance. **Important**: Parallel worktree agents on the same repository must point to the **same** `AMBERVEIN_STORE_PATH` so the OS store lock guarantees atomic CAS claiming.
- **VS Code Copilot Agent Mode (`.vscode/mcp.json`)**: Uses top-level `servers` with explicit `"type": "stdio"`:
  ```json
  {
    "servers": {
      "ambervein": {
        "type": "stdio",
        "command": "/abs/path/to/ambervein-cli",
        "args": ["mcp"],
        "env": {
          "AMBERVEIN_STORE_PATH": "/abs/path/to/ambervein_store.json"
        }
      }
    }
  }
  ```
- **Codex CLI**: Pair `AGENTS.md` (`guardrail sync "<project>" --target agents_md`) with standard MCP config; enable `defer_loading` / `tool_search` when available (see Section 3).

---

## 3. Production Token Budget: Lazy vs. Eager MCP Hosts

> **中文要点**：v1.1 将 MCP 工具从 20 个精简合并为 **8 个领域工具**，大幅降低了全量 Schema 开销；在支持延迟加载的宿主（Antigravity、Claude Code Tool Search、Codex `defer_loading`）中静态成本可忽略不计，而在全量注入宿主上也可灵活搭配「编译规则卡 + Hook / `ambervein-cli`」模式。

| Component | Recommended Mode | Notes |
| :--- | :--- | :--- |
| Compiled L1/L2 Rule Card (`ambervein-guardrails.md`) | Always compile for projects with guardrails/veins | Deduplicated automatically when FNV-1a fingerprint matches |
| Compact Global Collaboration Rules (ZH / EN) | Prefix-cached once per session | ZH template stays strictly `<= 2,400` chars |
| 8-Tool Unified MCP Server (**Lazy / Deferred Index**) | Mount full 8-tool MCP directly | ~1,656 chars index; ideal for Antigravity, Claude Code Tool Search, Codex `defer_loading` |
| 8-Tool Unified MCP Server (**Eager Full JSON Schema**) | Mount directly (`9,540 B <= 10.5 KB`, ~2.5k tok) or pair Rule Card + Hooks + CLI | 71% smaller than v1.0; zero bare `object` schemas |

---

## 4. End-to-End Closed-Loop Workflows

> **中文要点**：标准工程闭环分三步：① 用 `project create` + `guardrail discover` + `vein add` + `guardrail sync` 冷启动建图；② 编码中靠 L1 规则卡与 `vein match` / `vein impact` 按需导航；③ 提交前靠 `guardrail audit --fail-on high` 与 `project doctor` 确定性守门。

### 4.1 Cold-Start Onboarding a Repository (CLI)

```bash
# 1. Register project & enable Git-native .ambervein/ storage (optional for team sharing)
ambervein-cli project create --name "my-service" --root "/abs/path/to/my-service" --template software_dev
ambervein-cli project git-sync "my-service" --enable

# 2. Bounded scan + deterministic cold-start anchor pre-screening (Top 10 by fan-in, churn & symbols)
ambervein-cli --json project scan "my-service" --depth 3
ambervein-cli --json guardrail discover "my-service" --limit 10

# 3. Register a high-sunk-cost guardrail and lock it as human_locked
ambervein-cli guardrail add "my-service" \
  --title "Controlled DB Pool Gateway" \
  --why "Prevents connection exhaustion and enforces tenant isolation" \
  --path "src/db/pool.rs" \
  --symbol "DbPool" \
  --symbol "acquire_tenant_conn" \
  --scope "src" \
  --when "Whenever querying PostgreSQL from handlers or workers" \
  --anti "Never open raw sqlx::PgConnection::connect outside src/db/pool.rs" \
  --forbidden-pattern "PgConnection::connect"

# (Commands without --ai default to human_locked; AI-created --ai rules are promoted via:)
ambervein-cli guardrail lock "my-service" "<guardrail_id>"

# 4. Register a declarative CausalVein (layout: logic|bilateral|vertical_axis|horizontal_axis|fishbone)
# (CausalVeins are lock-free living architecture views; only human_locked guardrails carry a lock.)
ambervein-cli vein add "my-service" \
  --title "Request Auth to Tenant DB Pipeline" \
  --layout logic \
  --perspective flow \
  --rationale "Traces token verification through tenant-scoped DB pooling" \
  --spine-json '[{"path":"src/http/router.rs#build_router"},{"path":"src/auth/jwt.rs#verify_token","relation":"authenticates"},{"path":"src/db/pool.rs#acquire_tenant_conn","relation":"scopes_tenant"}]'

# 5. Preview and compile rules to your IDE (non-destructive managed block + .git/info/exclude)
ambervein-cli guardrail sync "my-service" --target claude_md --target cursor --git-mode local_exclude --dry-run
ambervein-cli guardrail sync "my-service" --target claude_md --target cursor --git-mode local_exclude
```

### 4.2 During Coding: Day-0 Slices, L2 Context & Deterministic Impact Radius

```bash
# Zero-ledger Day-0 offline context graph & white-box @AV-SLICE v1 inspection (0 writes to repo)
ambervein-cli neural build --repo .
ambervein-cli vein match --repo . --path "src/db/pool.rs" --explain

# Fast <15ms L2 lookup for a registered project (in-memory path pre-filter + SWR cache)
ambervein-cli vein match "my-service" --path "src/db/pool.rs" --max-chars 2400

# Deterministic 1–2 hop downstream impact radius before refactoring
ambervein-cli --json vein impact "my-service" --paths "src/auth/jwt.rs" --max-hops 2
```

### 4.3 Pre-Commit & Pre-Handoff Verification Gate

```bash
# Audit uncommitted workspace changes (exit code 2 on L1 Critical or L2 High violations)
ambervein-cli guardrail audit "my-service" --fail-on high

# Silent end-of-turn Stop Hook reminder (0 bytes when clean; single line when attention needed)
ambervein-cli guardrail audit "my-service" --stop-hook

# Audit only staged changes (`git diff --cached`) or a specific commit
ambervein-cli guardrail audit "my-service" --staged --fail-on high
ambervein-cli guardrail audit "my-service" --commit HEAD --fail-on high

# Audit project metadata hygiene (stale guardrails, stale veins, broken logic links, orphan keys)
ambervein-cli project doctor "my-service" --fail-on-issues

# Print ready-to-save Git pre-commit hook script (never auto-modifies .git/hooks)
ambervein-cli project doctor "my-service" --print-pre-commit-hook
```

> **Severity Contract**: Only **L1** (`Critical`: deleted locked anchor / broken symbols) and **L2** (`High`: `+` diff line matched `forbidden_patterns`) are blocking (`--fail-on high` exits `2`). **L3** (`Warning`: locked anchor touched) and **L4** (`Info`: cross-scope drift) are human review advisories — never duplicate code into another file just to silence L3/L4.

---

## 5. 8-Tool Unified MCP Server Quick Reference (v1.1)

> **中文要点**：`ambervein-cli mcp` 通过 stdio 暴露以下精确 8 个领域工具；其中写盘性质的 IDE 规则同步、Git 回滚与破坏性磁盘变更故意不向 MCP 暴露，严守人工主权。

| MCP Tool | Primary Actions / Purpose |
| :--- | :--- |
| `project` | `list` (with zero-I/O `needs_cold_start`), `get`, `create`, `set_settings`, `scan`, `read_file`, `doctor`, `purge_orphans` |
| `vein` | `list`, `get`, `add`, `update`, `delete`, `match`, `impact` *(lock-free living views)* |
| `guardrail` | `list`, `add`, `update`, `delete`, `propose`, `list_proposals`, `sync_preview`, `audit`, `discover` *(locking is human-only via CLI/Desktop UI)* |
| `git` | Read-only `status` (with guardrail & doc-drift summary), `file_diff`, `log`, `commit_diff` |
| `todo` | `get` (low-token single-todo handoff with deduped `guardrails_card`), `add`, `update`, `delete`, `list_claimable`, atomic CAS `claim`, `release` |
| `review` | `list`, `get`, `add`, `update` (promote `plan` → `final` in place) |
| `canvas` | Logical-only overlay operations: `set_aliases`, `upsert_node`, `delete_node`, `upsert_link`, `delete_link`, `pin_view` |
| `stage` | `add`, `update` business stages (`0..=100` progress) |

---

## 6. Troubleshooting Guide

> **中文要点**：90% 的接入问题集中在三处：① 桌面端与 MCP 指向了不同的 `ambervein_store.json`；② `--hook-stdin` 因同会话 `.seen` 去重文件静默跳过第二次输出；③ 混淆了阻断级 L1/L2 与提示级 L3/L4。

| Symptom | Root Cause | Fix / Verification Command |
| :--- | :--- | :--- |
| **Host reports MCP failed to start or tool list is empty** | Wrong `command` path, missing execute permission on macOS/Linux, or bad JSON escaping on Windows paths. | Test the stdio JSON-RPC handshake directly from terminal:<br>`printf '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"test","version":"1.0"}}}\n{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}\n' \| ambervein-cli mcp`<br>Confirm `serverInfo.name == "ambervein-mcp"` and 8 tools returned. |
| **`project(action="list")` is empty even though projects exist in Desktop App** | Desktop App and MCP client resolved different `ambervein_store.json` paths (e.g., `%LOCALAPPDATA%\AmberVein\` vs `./data/`). | Copy the exact `AMBERVEIN_STORE_PATH` from the Desktop **AI / MCP** tab into your MCP `env` block, or verify with `ambervein-cli --store "<path>" project list`. |
| **`vein match --hook-stdin` prints nothing on a file you expect to match** | 1) Vein ID was already emitted in this session and cached in `runtime_cache_dir()/seen/v-<proj_fp>-<wt_fp>-<sid>.seen`; 2) File path is outside `project.root_path` or not covered by any vein; 3) Non-JSON hook mode intentionally fails open on typos in `<project>`. | Bypass session dedup completely by querying `--path` without `--seen-file`:<br>`ambervein-cli --json vein match "<project>" --path "src/file.rs"`<br>To test `--hook-stdin` parsing with visible errors, pass `--json` **and a fresh `session_id`**:<br>`echo '{"tool_input":{"file_path":"src/file.rs"},"session_id":"dbg-1"}' \| ambervein-cli --json vein match "<project>" --hook-stdin` |
| **`guardrail audit` exits with code `2` during hook/commit** | One or more findings met `--fail-on` threshold (L1 broken locked symbol or L2 forbidden pattern on added `+` lines). | Run `ambervein-cli guardrail audit "<project>"` (or `--staged`) to view exact file, line number, matched pattern, and guardrail ID. Fix the violation or, if intentionally replacing a locked guardrail, submit a replacement proposal (`guardrail(action="propose", supersedes=[...])`) and approve/remove it in the Guardrails Desk. |
| **`guardrail audit` shows L3 or L4 messages** | L3 (`Warning`) and L4 (`Info`) are non-blocking human review advisories. `--fail-on high` will **still exit `0`**. | Review contract preservation and proceed normally. Do **not** copy code into new files just to avoid L3. |
| **`todo(action="claim")` returns `ALREADY_CLAIMED`** | Another parallel agent atomically locked that todo first via OS `FileLockGuard` (ensure all parallel worktrees share the exact same `AMBERVEIN_STORE_PATH` for strict CAS serialization). | Re-run `todo(action="list_claimable")` to pick another non-conflicting task avoiding `occupied_paths`. Use `--force` / `force: true` only when recovering an abandoned zombie claim. |
| **Write rejected due to `.ambervein/` Git merge conflict** | A `.ambervein/*.json` file contains unresolved Git conflict markers (`<<<<<<<`). AmberVein intentionally refuses to overwrite conflicted files. | Resolve the JSON conflict markers in `.ambervein/*.json`, validate JSON syntax, and retry. |
| **Want to remove all AmberVein-generated IDE rule files cleanly** | — | Run `ambervein-cli guardrail uninstall-sync "<project>"`. Only AmberVein managed blocks/files and `.git/info/exclude` entries are removed; all hand-written rules remain intact. |
