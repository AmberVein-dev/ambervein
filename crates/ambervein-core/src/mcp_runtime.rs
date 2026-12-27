use crate::aliases::is_chinese_locale;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum McpHostCategory {
    Hub,
    Ide,
    Cli,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct McpStdioFields {
    pub server_name: String,
    pub command: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct McpHostPreset {
    pub id: String,
    pub name: String,
    pub category: McpHostCategory,
    pub recommended: bool,
    pub supports_multi_agent: bool,
    pub config_location: String,
    pub summary: String,
    pub setup_steps: Vec<String>,
    pub config_json: String,
    pub onboarding_prompt: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpRuntimeInfo {
    pub pm_binary_path: String,
    pub pm_binary_exists: bool,
    pub store_path: String,
    pub mcp_json: String,
    pub agent_prompt: String,
    pub global_rules_markdown: String,
    pub global_rules_prompt: String,
    #[serde(default)]
    pub stdio_fields: McpStdioFields,
    #[serde(default)]
    pub host_presets: Vec<McpHostPreset>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpHandshakeResult {
    pub ok: bool,
    pub pm_binary_path: String,
    pub server_name: Option<String>,
    pub server_version: Option<String>,
    pub tool_count: usize,
    pub latency_ms: u64,
    pub error: Option<String>,
}

/// Locate the best available `ambervein-cli` CLI/MCP binary on this machine.
/// Priority:
/// 1. Sibling `ambervein-cli(.exe)` next to the running desktop executable (packaged installer layout)
/// 2. Workspace `target/release/ambervein-cli(.exe)` (preferred during development to avoid debug lock conflicts)
/// 3. Workspace `target/debug/ambervein-cli(.exe)`
/// 4. Fallback bare `"ambervein-cli"` (from system PATH)
pub fn resolve_cli_binary_info() -> (PathBuf, bool) {
    let (path, exists) = resolve_cli_binary();
    (normalize_native_path(&path), exists)
}

/// Resolve and normalize the store path into a platform-native absolute path.
pub fn absolutize_store_path(path: &Path) -> PathBuf {
    absolutize(path)
}

fn resolve_cli_binary() -> (PathBuf, bool) {
    let bin_name = if cfg!(windows) {
        "ambervein-cli.exe"
    } else {
        "ambervein-cli"
    };

    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let sibling = dir.join(bin_name);
            if sibling.is_file() {
                return (sibling, true);
            }
        }
        for ancestor in exe.ancestors().skip(1).take(5) {
            let release = ancestor.join("target").join("release").join(bin_name);
            if release.is_file() {
                return (release, true);
            }
            let debug = ancestor.join("target").join("debug").join(bin_name);
            if debug.is_file() {
                return (debug, true);
            }
        }
    }

    let cwd_release = PathBuf::from("target").join("release").join(bin_name);
    if cwd_release.is_file() {
        return (absolutize(&cwd_release), true);
    }
    let cwd_debug = PathBuf::from("target").join("debug").join(bin_name);
    if cwd_debug.is_file() {
        return (absolutize(&cwd_debug), true);
    }

    (PathBuf::from(bin_name), false)
}

fn normalize_native_path(path: &Path) -> PathBuf {
    path.components().collect()
}

fn absolutize(path: &Path) -> PathBuf {
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else if let Ok(cwd) = std::env::current_dir() {
        cwd.join(path)
    } else {
        path.to_path_buf()
    };
    normalize_native_path(&joined)
}

/// Detect local MCP runtime paths and build both the standard JSON snippet and
/// an ACE-Studio-style one-click Agent onboarding prompt.
pub fn detect_mcp_runtime(store_path: &Path, active_project_name: Option<&str>) -> McpRuntimeInfo {
    detect_mcp_runtime_with_locale(store_path, active_project_name, Some("en"))
}

/// Locale-aware MCP runtime detector (`en` baseline or `zh-CN`).
pub fn detect_mcp_runtime_with_locale(
    store_path: &Path,
    active_project_name: Option<&str>,
    locale: Option<&str>,
) -> McpRuntimeInfo {
    let zh = is_chinese_locale(locale);
    let (cli_path, cli_exists) = resolve_cli_binary();
    let cli_path = normalize_native_path(&cli_path);
    let abs_store = absolutize(store_path);

    let cli_str = cli_path.to_string_lossy().to_string();
    let store_str = abs_store.to_string_lossy().to_string();

    let mut stdio_env = BTreeMap::new();
    stdio_env.insert("AMBERVEIN_STORE_PATH".to_string(), store_str.clone());
    let stdio_fields = McpStdioFields {
        server_name: "ambervein".to_string(),
        command: cli_str.clone(),
        args: vec!["mcp".to_string()],
        env: stdio_env,
    };

    let mcp_json_val = serde_json::json!({
        "mcpServers": {
            "ambervein": {
                "command": cli_str,
                "args": ["mcp"],
                "env": {
                    "AMBERVEIN_STORE_PATH": store_str
                }
            }
        }
    });
    let mcp_json = serde_json::to_string_pretty(&mcp_json_val).unwrap_or_default();

    let vscode_json_val = serde_json::json!({
        "servers": {
            "ambervein": {
                "type": "stdio",
                "command": cli_str,
                "args": ["mcp"],
                "env": {
                    "AMBERVEIN_STORE_PATH": store_str
                }
            }
        }
    });
    let vscode_json = serde_json::to_string_pretty(&vscode_json_val).unwrap_or_default();

    let normalized_project = active_project_name
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let host_presets = build_host_presets(
        &stdio_fields,
        &mcp_json,
        &vscode_json,
        normalized_project,
    );

    let agent_prompt = if zh {
        let project_hint = normalized_project
            .map(|name| format!("当前项目名称：`{}`", name))
            .unwrap_or_else(|| "接入后请先调用 `list_projects` 查看所有已登记项目。".to_string());
        format!(
            "请帮我将本地研发看盘与治理工作台「橙脉 (AmberVein)」接入你的 MCP（或 CLI）工具链，并验证连通性。\n\
             \n\
             ### 1. 本机运行环境\n\
             - CLI / MCP 可执行文件：`{cli}`\n\
             - 数据文件路径（`AMBERVEIN_STORE_PATH`）：`{store}`\n\
             - {project_hint}\n\
             \n\
             ### 2. MCP 配置（请无损合并到你当前的 MCP 配置文件中，保留已有其他服务）\n\
             ```json\n\
             {mcp_json}\n\
             ```\n\
             （注：如果你使用 VS Code Copilot MCP，顶层键为 `servers` 并加上 `\"type\": \"stdio\"`。）\n\
             \n\
             ### 3. CLI 兜底用法（若当前环境暂不支持 MCP，可直接通过终端调用）\n\
             - 列出项目：`\"{cli}\" --store \"{store}\" --json project list`\n\
             - 获取项目详情：`\"{cli}\" --store \"{store}\" --json project get <项目名或ID>`\n\
             - 读取单个待办低 Token 交接包：`\"{cli}\" --store \"{store}\" --json todo get <项目名或ID> <todo_id>`\n\
             \n\
             ### 4. 接入验证与协作约定\n\
             1. 配置完成后，请调用 `list_projects`（或运行上方 CLI）确认能读取到我的项目列表；\n\
             2. 后续协作时请遵守非破坏原则：脉络图谱移动/增删节点仅作逻辑提议，严禁擅自删除或移动磁盘原文件；\n\
             3. 续接单个待办优先调用 `get_todo(project, todo_id)` 低 Token 恢复上下文；修改跨层/核心模块前先查 `manage_guardrails(action=\"list\")`、`manage_vein(action=\"match\" | \"impact\")` 并对齐 `human_locked_nodes`，交差前运行 `manage_guardrails(action=\"audit\")` 自检，完成关键交付后用 `manage_review` 沉淀结论；\n\
             4. 撰写节点语义别名（`set_node_aliases`）或因果脉络别名（`title_alias`/`relation_alias`）时，优先遵循项目的 `alias_language`（未设则跟随当前对话/界面语言）。",
            cli = cli_str,
            store = store_str,
            project_hint = project_hint,
            mcp_json = mcp_json,
        )
    } else {
        let project_hint = normalized_project
            .map(|name| format!("Active project name: `{}`", name))
            .unwrap_or_else(|| "After connecting, call `list_projects` to view all registered projects.".to_string());
        format!(
            "Please connect my local trustworthy Review Workbench & governance hub \"AmberVein\" to your MCP (or CLI) toolchain and verify connectivity.\n\
             \n\
             ### 1. Local Runtime\n\
             - CLI / MCP executable: `{cli}`\n\
             - Store path (`AMBERVEIN_STORE_PATH`): `{store}`\n\
             - {project_hint}\n\
             \n\
             ### 2. MCP Configuration (merge non-destructively into your existing MCP config)\n\
             ```json\n\
             {mcp_json}\n\
             ```\n\
             (Note: VS Code Copilot MCP uses top-level `servers` with `\"type\": \"stdio\"`.)\n\
             \n\
             ### 3. CLI Fallback (if MCP is unavailable)\n\
             - List projects: `\"{cli}\" --store \"{store}\" --json project list`\n\
             - Get project: `\"{cli}\" --store \"{store}\" --json project get <project>`\n\
             - Low-token todo handoff: `\"{cli}\" --store \"{store}\" --json todo get <project> <todo_id>`\n\
             \n\
             ### 4. Verification & Collaboration Contract\n\
             1. Call `list_projects` (or run the CLI above) to confirm connectivity;\n\
             2. Never mutate, move, or delete user source files on disk during Vein Map organization;\n\
             3. Prefer `get_todo(project, todo_id)` for low-token resumption; before modifying cross-layer/core modules, check `manage_guardrails(action=\"list\")`, `manage_vein(action=\"match\" | \"impact\")`, and `human_locked_nodes`, self-audit via `manage_guardrails(action=\"audit\")` before handoff, and record key decisions via `manage_review`;\n\
             4. When authoring semantic aliases (`set_node_aliases`) or CausalVein aliases (`title_alias`/`relation_alias`), follow the project's `alias_language` (or the user's interface language when unset).",
            cli = cli_str,
            store = store_str,
            project_hint = project_hint,
            mcp_json = mcp_json,
        )
    };

    let global_rules_markdown = build_recommended_global_rules_for_locale(locale).to_string();
    let global_rules_prompt = if zh {
        format!(
            "请帮我将以下「橙脉 (AmberVein) 项目协作全局规则」无损合并到你当前的全局规则 / 指令文件中（如 `GEMINI.md`、`CLAUDE.md`、`AGENTS.md`、`.agents/rules/` 或 `.cursor/rules/`）。\n\
             要求：完整保留我已有的其他全局规则，若已存在旧版橙脉规则则原地更新，不要删除或覆盖无关内容。\n\
             \n\
             ```markdown\n\
             {rules}\n\
             ```",
            rules = global_rules_markdown
        )
    } else {
        format!(
            "Please merge the following \"AmberVein Project Collaboration Rules\" non-destructively into your global instruction file (e.g. `GEMINI.md`, `CLAUDE.md`, `AGENTS.md`, `.agents/rules/`, or `.cursor/rules/`).\n\
             Requirement: preserve all existing user rules; update any prior AmberVein section in place without overwriting unrelated content.\n\
             \n\
             ```markdown\n\
             {rules}\n\
             ```",
            rules = global_rules_markdown
        )
    };

    McpRuntimeInfo {
        pm_binary_path: cli_str,
        pm_binary_exists: cli_exists,
        store_path: store_str,
        mcp_json,
        agent_prompt,
        global_rules_markdown,
        global_rules_prompt,
        stdio_fields,
        host_presets,
    }
}

fn build_host_presets(
    stdio_fields: &McpStdioFields,
    standard_mcp_json: &str,
    vscode_mcp_json: &str,
    active_project_name: Option<&str>,
) -> Vec<McpHostPreset> {
    let project_arg_literal = active_project_name
        .map(|name| serde_json::to_string(name).unwrap_or_else(|_| "\"<project>\"".to_string()));

    let orca_project_line = match &project_arg_literal {
        Some(lit) => format!(
            "- Target project argument: `project={}` (verify via `list_projects` first).",
            lit
        ),
        None => "- Target project: run `list_projects` first to pick the registered project name or ID.".to_string(),
    };
    let orca_guardrails_call = match &project_arg_literal {
        Some(lit) => format!("manage_guardrails(project={}, action=\"list\")", lit),
        None => "manage_guardrails(project=\"<project>\", action=\"list\")".to_string(),
    };
    let orca_list_claimable_call = match &project_arg_literal {
        Some(lit) => format!("manage_todo(project={}, action=\"list_claimable\")", lit),
        None => "manage_todo(project=\"<project>\", action=\"list_claimable\")".to_string(),
    };
    let orca_claim_call = match &project_arg_literal {
        Some(lit) => format!(
            "manage_todo(project={}, action=\"claim\", agent_label=\"<your-agent-name>\", worktree_branch=\"<current-branch>\")",
            lit
        ),
        None => "manage_todo(project=\"<project>\", action=\"claim\", agent_label=\"<your-agent-name>\", worktree_branch=\"<current-branch>\")".to_string(),
    };
    let orca_release_call = match &project_arg_literal {
        Some(lit) => format!(
            "manage_todo(project={}, action=\"release\", todo_id=\"<todo_id>\", agent_label=\"<your-agent-name>\", context=\"Breakpoint: ...\")",
            lit
        ),
        None => "manage_todo(project=\"<project>\", action=\"release\", todo_id=\"<todo_id>\", agent_label=\"<your-agent-name>\", context=\"Breakpoint: ...\")".to_string(),
    };

    let orca_prompt = format!(
        "You are operating inside a multi-agent worktree environment with AmberVein connected via Orca's centralized MCP Hub.\n\
         \n\
         ### 1. Environment Check\n\
         - MCP Server Name: `{server_name}`\n\
         {orca_project_line}\n\
         \n\
         ### 2. Required Startup Sequence\n\
         1. Call `list_projects` to confirm the `ambervein` MCP server is reachable.\n\
         2. Call `{orca_guardrails_call}` to load active architecture guardrails and forbidden patterns before editing code.\n\
         3. Call `{orca_list_claimable_call}` to inspect open Mission Board tasks and currently `occupied_paths` across sibling agents.\n\
         4. Atomically claim one conflict-free task via `{orca_claim_call}`. Read the returned `handoff` package (`guardrails_card`, `linked_review`, `todo.context`) before making changes.\n\
         5. If blocked or handing off early, release the lock via `{orca_release_call}`. On completion, move the todo to `review` for human verification.",
        server_name = stdio_fields.server_name,
        orca_project_line = orca_project_line,
        orca_guardrails_call = orca_guardrails_call,
        orca_list_claimable_call = orca_list_claimable_call,
        orca_claim_call = orca_claim_call,
        orca_release_call = orca_release_call,
    );

    let project_focus = match &project_arg_literal {
        Some(lit) => format!("Target project: `project={}`.", lit),
        None => "After connecting, call `list_projects` to locate the target project.".to_string(),
    };

    let claude_prompt = format!(
        "Connect the local AmberVein MCP server to Claude Code without overwriting existing MCP servers.\n\
         {project_focus}\n\
         \n\
         Config location: `~/.claude.json` or project `.mcp.json`\n\
         ```json\n\
         {standard_mcp_json}\n\
         ```\n\
         \n\
         Verification:\n\
         1. Call `list_projects` to confirm connectivity.\n\
         2. Before editing core files, inspect `{orca_guardrails_call}`.\n\
         3. For multi-session work, use `{orca_list_claimable_call}` and atomic `claim` / `release` on the Mission Board.",
        project_focus = project_focus,
        standard_mcp_json = standard_mcp_json,
        orca_guardrails_call = orca_guardrails_call,
        orca_list_claimable_call = orca_list_claimable_call,
    );

    let cursor_prompt = format!(
        "Merge the local AmberVein MCP server into Cursor / Windsurf MCP configuration without removing existing entries.\n\
         {project_focus}\n\
         \n\
         Config location: `~/.cursor/mcp.json` or project `.cursor/mcp.json`\n\
         ```json\n\
         {standard_mcp_json}\n\
         ```\n\
         \n\
         Verification:\n\
         1. Reload MCP servers and call `list_projects`.\n\
         2. Call `get_todo(project, todo_id)` for low-token task resumption or `{orca_guardrails_call}` before modifying core modules.",
        project_focus = project_focus,
        standard_mcp_json = standard_mcp_json,
        orca_guardrails_call = orca_guardrails_call,
    );

    let vscode_prompt = format!(
        "Merge the local AmberVein stdio MCP server into VS Code Copilot MCP configuration (uses top-level `servers` key and `\"type\": \"stdio\"`).\n\
         {project_focus}\n\
         \n\
         Config location: `.vscode/mcp.json` (or User `settings.json` under `mcp`)\n\
         ```json\n\
         {vscode_mcp_json}\n\
         ```\n\
         \n\
         Verification:\n\
         1. Start the `ambervein` MCP server in VS Code and call `list_projects`.\n\
         2. Check `{orca_guardrails_call}` before changing locked architecture anchors.",
        project_focus = project_focus,
        vscode_mcp_json = vscode_mcp_json,
        orca_guardrails_call = orca_guardrails_call,
    );

    let generic_prompt = format!(
        "Configure the local AmberVein stdio MCP server in your MCP-compatible client.\n\
         {project_focus}\n\
         \n\
         Standard `mcpServers` JSON:\n\
         ```json\n\
         {standard_mcp_json}\n\
         ```\n\
         \n\
         Verification: call `list_projects`, then use `get_todo(project, todo_id)` and `{orca_guardrails_call}` during development.",
        project_focus = project_focus,
        standard_mcp_json = standard_mcp_json,
        orca_guardrails_call = orca_guardrails_call,
    );

    vec![
        McpHostPreset {
            id: "orca".to_string(),
            name: "Orca MCP Hub".to_string(),
            category: McpHostCategory::Hub,
            recommended: true,
            supports_multi_agent: true,
            config_location: "Settings -> MCP servers (Global Hub)".to_string(),
            summary: "Configure AmberVein once in Orca's centralized MCP Hub so every parallel worktree agent automatically inherits architecture guardrails, living plans, and atomic Mission Board claiming.".to_string(),
            setup_steps: vec![
                "Open Orca Settings -> MCP servers (Global Hub).".to_string(),
                "Add a local stdio server named `ambervein` once using the form fields (Command, Args, Env) or the standard JSON block.".to_string(),
                "All parallel worktree agents automatically inherit AmberVein guardrails, living plans, and Mission Board atomic claiming (`list_claimable` / `claim` / `release`).".to_string(),
            ],
            config_json: standard_mcp_json.to_string(),
            onboarding_prompt: orca_prompt,
        },
        McpHostPreset {
            id: "claude_code".to_string(),
            name: "Claude Code".to_string(),
            category: McpHostCategory::Cli,
            recommended: false,
            supports_multi_agent: true,
            config_location: "~/.claude.json or project .mcp.json".to_string(),
            summary: "Connect AmberVein via standard stdio `mcpServers` for single-session or multi-worktree Claude Code workflows.".to_string(),
            setup_steps: vec![
                "Open `~/.claude.json` (global) or `<repo>/.mcp.json` (project-scoped).".to_string(),
                "Merge the `mcpServers.ambervein` JSON block without overwriting other servers.".to_string(),
                "Start Claude Code and verify with `list_projects` or paste the onboarding prompt.".to_string(),
            ],
            config_json: standard_mcp_json.to_string(),
            onboarding_prompt: claude_prompt,
        },
        McpHostPreset {
            id: "cursor".to_string(),
            name: "Cursor / Windsurf".to_string(),
            category: McpHostCategory::Ide,
            recommended: false,
            supports_multi_agent: false,
            config_location: "~/.cursor/mcp.json or .cursor/mcp.json".to_string(),
            summary: "Attach AmberVein to Cursor or Windsurf for low-token `get_todo` handoffs and live guardrail checks alongside Compile-to-IDE `.mdc` rules.".to_string(),
            setup_steps: vec![
                "Open Cursor Settings -> MCP (or edit `~/.cursor/mcp.json` / `.cursor/mcp.json`).".to_string(),
                "Merge the `mcpServers.ambervein` stdio entry and refresh MCP tools.".to_string(),
                "Verify connectivity with `list_projects` and `manage_guardrails(action=\"list\")`.".to_string(),
            ],
            config_json: standard_mcp_json.to_string(),
            onboarding_prompt: cursor_prompt,
        },
        McpHostPreset {
            id: "vscode_copilot".to_string(),
            name: "VS Code Copilot".to_string(),
            category: McpHostCategory::Ide,
            recommended: false,
            supports_multi_agent: false,
            config_location: ".vscode/mcp.json (or User settings.json)".to_string(),
            summary: "Uses VS Code's `servers` schema with explicit `\"type\": \"stdio\"` for GitHub Copilot Agent Mode.".to_string(),
            setup_steps: vec![
                "Create or open `.vscode/mcp.json` in your workspace (or VS Code User MCP settings).".to_string(),
                "Paste the `servers.ambervein` block with `\"type\": \"stdio\"`.".to_string(),
                "Click Start on the `ambervein` server in VS Code and run `list_projects` in Copilot Agent Mode.".to_string(),
            ],
            config_json: vscode_mcp_json.to_string(),
            onboarding_prompt: vscode_prompt,
        },
        McpHostPreset {
            id: "generic_stdio".to_string(),
            name: "Standard MCP JSON".to_string(),
            category: McpHostCategory::Cli,
            recommended: false,
            supports_multi_agent: false,
            config_location: "Client mcpServers JSON configuration".to_string(),
            summary: "Universal local stdio configuration for Claude Desktop, Antigravity, Codex, and any standard MCP client.".to_string(),
            setup_steps: vec![
                "Locate your client's `mcpServers` JSON file.".to_string(),
                "Merge the `ambervein` stdio entry with `command`, `args: [\"mcp\"]`, and `AMBERVEIN_STORE_PATH`.".to_string(),
                "Restart the MCP client and verify tool discovery via `list_projects`.".to_string(),
            ],
            config_json: standard_mcp_json.to_string(),
            onboarding_prompt: generic_prompt,
        },
    ]
}

fn build_recommended_global_rules_for_locale(locale: Option<&str>) -> &'static str {
    if is_chinese_locale(locale) {
        return r#"# 橙脉 (AmberVein) 项目协作规则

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
- 无关纯问答不调写入工具；每次同步橙脉后，文末简列已同步条目与待敲定事项。"#;
    }

    r#"# AmberVein Project Collaboration Rules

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
- Do not call AmberVein write tools for unrelated Q&A. Whenever you sync to AmberVein, briefly list synced items and open decisions at the end of your reply."#
}

/// On-demand 4-step cold-start Vein Map organization SOP injected only when a project's map is
/// still unorganized (`get_project` / `scan_project`), keeping global rules compact.
pub fn build_cold_start_canvas_sop() -> &'static str {
    build_cold_start_canvas_sop_for_locale(Some("en"))
}

pub fn build_cold_start_canvas_sop_for_locale(locale: Option<&str>) -> &'static str {
    if is_chinese_locale(locale) {
        return r#"新项目冷启动与脉络图谱整理 4 步 SOP（首次初始化空图谱或用户要求「整理脉络图谱」时遵循）：
1. 静态初筛、降噪与定序（先锚点后排布）：如项目尚未建护栏，先调 `manage_guardrails(action="discover")` 零 Token 拿核心候选锚点与符号榜；再用 `manage_canvas_node(action="delete")` 逻辑隐藏构建缓存、锁文件等纯噪音节点（不删磁盘文件），并用 `manage_canvas_node(action="reorder", parent_path=..., ordered_children=[...])` 梳理前 2–3 层核心目录——顶层按「总览入口/文档 → 规划与规则 → 核心主干（强交互模块紧邻） → 数据/素材/脚本 → 底层配置」排列，模块内部按「入口/模型 → 核心引擎/主流程 → 业务子模块 → 工具/样式」排列，使强依赖模块物理相邻、减少跨分支连线交叉。
2. 赋语义（看图即懂）：按项目 `alias_language`（未设则跟随界面语言）批量调用 `set_node_aliases` 为核心目录与关键入口补齐精炼语义别名；为关键枢纽节点补充一句 `note` 定位说明并绑定业务阶段 `stage_id`。
3. 搭骨架（因果脉络 + 护栏草案 + 聚焦视图）：结合第 1 步高信号锚点，用 `manage_vein(action="add")` 沉淀 1–3 条核心跨层因果脉络——显式标注 `perspective`（`flow`/`data`/`deps`）、给关键节点钉上真实 `path#symbol` 供 Rust 零 Token 验真（保留规范英文 `title`/`relation` 并按需补 `title_alias`/`relation_alias`）；按需用 `manage_guardrails(action="add")` 为 5–12 个高沉没成本核心模块起草首批护栏；辅以少量长期主干级 `manage_node_link` 连线（总计 3–8 条，宁缺毋滥），并将 2–4 个独立子系统 Pin 为聚焦视图（`manage_sub_canvas`）。
4. 守边界与人工锁定交接：全程仅写橙脉逻辑层，严禁增删改磁盘原文件；若已存在 `human_locked_nodes`、用户自定义排序或手动备注，只做增量补全，绝不覆盖。新建护栏与因果脉络均为未锁定草案（AI 禁调 `lock`），完工后汇报清单交由人类在桌面端或 CLI 审校锁定。"#;
    }

    r#"Cold-Start 4-Step Vein Map Organization SOP (use when initializing an unorganized map):
1. Pre-Screen, Denoise & Order: if no guardrails exist yet, run `manage_guardrails(action="discover")` first to surface high-signal core anchors and symbols at zero token cost; logically hide build caches/lockfiles via `manage_canvas_node(action="delete")` (never touch disk files), then order the top 2–3 directory levels with `manage_canvas_node(action="reorder")` so tightly coupled modules sit adjacent to minimize link crossings.
2. Semantic Layer: add high-signal semantic aliases via `set_node_aliases` following the project's `alias_language` (or app locale when unset; for English, skip self-explanatory names like `src`/`docs`/`tests` and alias obscure modules or multimodal assets); attach concise `note` summaries and `stage_id` bindings on key hubs.
3. Causal Skeleton, Guardrail Drafts & Views: grounded in Step 1's candidate anchors, capture 1–3 core cross-layer declarative `CausalVein`s via `manage_vein(action="add")` — tag `perspective` (`flow`/`data`/`deps`), pin verified `path#symbol` anchors for zero-token Rust liveness checks (keep canonical English `title`/`relation` and optionally add `title_alias`/`relation_alias`), and optionally draft 5–12 high-sunk-cost core guardrails via `manage_guardrails(action="add")`; supplement with durable architecture links (3–8 total) and pin 2–4 core subsystems as focused Views (`manage_sub_canvas`).
4. Non-Destructive Guard & Human Lock Handoff: write to AmberVein's logical overlay only; never alter disk files, and always preserve `human_locked_nodes`, manual orderings, and human notes. Newly created guardrails and causal veins remain unlocked drafts (AI must never call `lock`) — present the summary so the human can review and lock them in the Desktop UI or CLI."#
}

/// Spawn the resolved `ambervein-cli` binary in `mcp` mode, perform a real JSON-RPC
/// `initialize` + `tools/list` handshake over stdio, and report health metrics.
pub fn test_mcp_handshake(store_path: &Path) -> McpHandshakeResult {
    test_mcp_handshake_with_locale(store_path, Some("en"))
}

fn format_handshake_error_msg(zh: bool, kind: &str, detail: Option<&str>) -> String {
    match kind {
        "missing_cli" => {
            if zh {
                "未在本机找到 ambervein-cli 可执行文件，请先构建 ambervein-cli 或确认安装包完整。"
                    .to_string()
            } else {
                "Local ambervein-cli executable was not found. Build ambervein-cli or verify your installation package."
                    .to_string()
            }
        }
        "spawn_failed" => {
            let d = detail.unwrap_or("unknown");
            if zh {
                format!("拉起 ambervein-cli MCP 进程失败：{}", d)
            } else {
                format!("Failed to spawn ambervein-cli MCP process: {}", d)
            }
        }
        "wait_failed" => {
            let d = detail.unwrap_or("unknown");
            if zh {
                format!("等待 MCP 握手输出失败：{}", d)
            } else {
                format!("Failed while waiting for MCP handshake output: {}", d)
            }
        }
        "timeout" => {
            if zh {
                "MCP 握手超时（超过 8 秒未响应，请检查存储锁或二进制状态）".to_string()
            } else {
                "MCP handshake timed out after 8 seconds (check store lock or binary health)."
                    .to_string()
            }
        }
        "invalid_response" => match detail.map(str::trim).filter(|s| !s.is_empty()) {
            Some(stderr) => {
                if zh {
                    format!("MCP 握手异常：{}", stderr)
                } else {
                    format!("MCP handshake error: {}", stderr)
                }
            }
            None => {
                if zh {
                    "MCP 服务未返回有效的 initialize / tools/list 响应".to_string()
                } else {
                    "MCP server did not return valid initialize / tools/list responses.".to_string()
                }
            }
        },
        _ => detail.unwrap_or("MCP handshake error").to_string(),
    }
}

/// Locale-aware MCP handshake probe (`en` baseline or `zh-CN`).
pub fn test_mcp_handshake_with_locale(
    store_path: &Path,
    locale: Option<&str>,
) -> McpHandshakeResult {
    let zh = is_chinese_locale(locale);
    let (cli_path, cli_exists) = resolve_cli_binary();
    let cli_str = cli_path.to_string_lossy().to_string();
    let started = Instant::now();

    if !cli_exists {
        return McpHandshakeResult {
            ok: false,
            pm_binary_path: cli_str,
            server_name: None,
            server_version: None,
            tool_count: 0,
            latency_ms: started.elapsed().as_millis() as u64,
            error: Some(format_handshake_error_msg(zh, "missing_cli", None)),
        };
    }

    let abs_store = absolutize(store_path);
    let mut cmd = Command::new(&cli_path);
    cmd.arg("--store")
        .arg(&abs_store)
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return McpHandshakeResult {
                ok: false,
                pm_binary_path: cli_str,
                server_name: None,
                server_version: None,
                tool_count: 0,
                latency_ms: started.elapsed().as_millis() as u64,
                error: Some(format_handshake_error_msg(
                    zh,
                    "spawn_failed",
                    Some(&e.to_string()),
                )),
            };
        }
    };

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(r) = stdout_pipe {
            let _ = r.take(1024 * 1024).read_to_end(&mut buf);
        }
        buf
    });
    let stderr_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(r) = stderr_pipe {
            let _ = r.take(128 * 1024).read_to_end(&mut buf);
        }
        buf
    });

    if let Some(mut stdin) = child.stdin.take() {
        let init_req = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"ambervein-self-test","version":"1.0"}}}"#;
        let list_req = r#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}"#;
        let _ = writeln!(stdin, "{}", init_req);
        let _ = writeln!(stdin, "{}", list_req);
        let _ = stdin.flush();
    }

    const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(8);
    let mut timed_out = false;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if started.elapsed() >= HANDSHAKE_TIMEOUT {
                    timed_out = true;
                    let _ = child.kill();
                    let _ = child.wait();
                    break;
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout_thread.join();
                let _ = stderr_thread.join();
                return McpHandshakeResult {
                    ok: false,
                    pm_binary_path: cli_str,
                    server_name: None,
                    server_version: None,
                    tool_count: 0,
                    latency_ms: started.elapsed().as_millis() as u64,
                    error: Some(format_handshake_error_msg(
                        zh,
                        "wait_failed",
                        Some(&e.to_string()),
                    )),
                };
            }
        }
    }

    let stdout_bytes = stdout_thread.join().unwrap_or_default();
    let stderr_bytes = stderr_thread.join().unwrap_or_default();
    let latency_ms = started.elapsed().as_millis() as u64;

    if timed_out {
        return McpHandshakeResult {
            ok: false,
            pm_binary_path: cli_str,
            server_name: None,
            server_version: None,
            tool_count: 0,
            latency_ms,
            error: Some(format_handshake_error_msg(zh, "timeout", None)),
        };
    }

    let stdout = String::from_utf8_lossy(&stdout_bytes);
    let mut server_name: Option<String> = None;
    let mut server_version: Option<String> = None;
    let mut tool_count: usize = 0;

    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) {
            if val.get("id").and_then(|v| v.as_i64()) == Some(1) {
                if let Some(info) = val.pointer("/result/serverInfo") {
                    server_name = info.get("name").and_then(|v| v.as_str()).map(String::from);
                    server_version = info.get("version").and_then(|v| v.as_str()).map(String::from);
                }
            } else if val.get("id").and_then(|v| v.as_i64()) == Some(2) {
                if let Some(arr) = val.pointer("/result/tools").and_then(|v| v.as_array()) {
                    tool_count = arr.len();
                }
            }
        }
    }

    if server_name.is_some() && tool_count > 0 {
        McpHandshakeResult {
            ok: true,
            pm_binary_path: cli_str,
            server_name,
            server_version,
            tool_count,
            latency_ms,
            error: None,
        }
    } else {
        let stderr = String::from_utf8_lossy(&stderr_bytes).trim().to_string();
        McpHandshakeResult {
            ok: false,
            pm_binary_path: cli_str,
            server_name,
            server_version,
            tool_count,
            latency_ms,
            error: Some(format_handshake_error_msg(
                zh,
                "invalid_response",
                Some(&stderr),
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detect_mcp_runtime_generates_valid_json_and_prompt_without_hardcoding() {
        let store_path = PathBuf::from(r"C:\tmp\demo_store.json");
        // English baseline
        let info_en = detect_mcp_runtime(&store_path, Some("MyDemoProject"));
        assert!(info_en.store_path.contains("demo_store.json"));
        assert!(info_en.agent_prompt.contains("MyDemoProject"));
        assert!(info_en.agent_prompt.contains("alias_language"));
        assert!(!info_en.agent_prompt.contains("Private_Workspace_Fixture"));
        assert!(!info_en.agent_prompt.contains("sample_private_project"));

        let parsed: serde_json::Value =
            serde_json::from_str(&info_en.mcp_json).expect("mcp_json must be valid JSON");
        assert_eq!(
            parsed
                .pointer("/mcpServers/ambervein/env/AMBERVEIN_STORE_PATH")
                .and_then(|v| v.as_str()),
            Some(info_en.store_path.as_str())
        );
        assert!(info_en.global_rules_markdown.contains("AmberVein Project Collaboration Rules"));
        assert!(info_en.global_rules_markdown.contains("get_todo"));
        assert!(info_en.global_rules_markdown.contains("manage_guardrails"));
        assert!(info_en.global_rules_markdown.contains("manage_vein(action=\"match\""));
        assert!(info_en.global_rules_markdown.contains("manage_vein(action=\"impact\""));
        assert!(info_en.global_rules_markdown.contains("manage_guardrails(action=\"discover\")"));
        assert!(info_en.global_rules_markdown.contains("manage_stage(action=\"update\")"));
        assert!(info_en.global_rules_markdown.contains("### Architecture Guardrail Changes"));
        assert!(info_en.global_rules_markdown.contains("action=\"retire\""));
        assert!(info_en.global_rules_markdown.contains("human_locked_nodes"));
        assert!(info_en.global_rules_markdown.contains("L0 / L1"));
        assert!(info_en.global_rules_markdown.contains("alias_language"));
        assert!(info_en.global_rules_markdown.contains("never call `lock`"));
        assert!(info_en.global_rules_markdown.contains("`human_locked` guardrails and causal veins"));
        assert!(info_en.global_rules_prompt.contains("non-destructively"));
        assert!(info_en.global_rules_prompt.contains(".cursor/rules/"));
        let sop_en = build_cold_start_canvas_sop();
        assert!(sop_en.contains("4-Step Vein Map Organization SOP"));
        assert!(sop_en.contains("manage_vein(action=\"add\")"));
        assert!(sop_en.contains("manage_guardrails(action=\"discover\")"));
        assert!(
            sop_en.find("manage_guardrails(action=\"discover\")").unwrap()
                < sop_en.find("manage_vein(action=\"add\")").unwrap(),
            "Cold-start SOP should run discover before authoring veins"
        );
        assert!(sop_en.contains("path#symbol"));
        assert!(sop_en.contains("perspective"));
        assert!(sop_en.contains("never call `lock`"));
        assert!(sop_en.contains("alias_language"));

        // Chinese locale parity
        let info = detect_mcp_runtime_with_locale(&store_path, Some("MyDemoProject"), Some("zh-CN"));
        assert!(info.global_rules_markdown.contains("先议后改"));
        assert!(info.global_rules_markdown.contains("get_todo"));
        assert!(info.global_rules_markdown.contains("manage_guardrails"));
        assert!(info.global_rules_markdown.contains("manage_vein(action=\"match\""));
        assert!(info.global_rules_markdown.contains("manage_vein(action=\"impact\""));
        assert!(info.global_rules_markdown.contains("manage_guardrails(action=\"discover\")"));
        assert!(info.global_rules_markdown.contains("action=\"retire\""));
        assert!(info.global_rules_markdown.contains("防矫枉过正"));
        assert!(info.global_rules_markdown.contains("架构护栏变更"));
        assert!(info.global_rules_markdown.contains("lifecycle=\"plan\""));
        assert!(info.global_rules_markdown.contains("三行电报体"));
        assert!(info.global_rules_markdown.contains("list_claimable"));
        assert!(info.global_rules_markdown.contains("action=\"claim\""));
        assert!(info.global_rules_markdown.contains("action=\"release\""));
        assert!(info.global_rules_markdown.contains("action_required"));
        assert!(info.global_rules_markdown.contains("supersedes"));
        assert!(info.global_rules_markdown.contains("human_locked"));
        assert!(info.global_rules_markdown.contains("勿调 `lock`"));
        assert!(info.global_rules_markdown.contains("`human_locked` 护栏与脉络均禁改删解锁"));
        assert!(info.global_rules_markdown.contains("human_locked_nodes"));
        assert!(info.global_rules_markdown.contains("L0 / L1"));
        assert!(info.global_rules_markdown.contains("review_id"));
        assert!(info.global_rules_markdown.contains("> 2 个"));
        assert!(info.global_rules_markdown.contains("架构护栏锚点"));
        assert!(info.global_rules_markdown.contains("多轮方案拍板"));
        assert!(info.global_rules_markdown.contains("manage_changes"));
        assert!(info.global_rules_markdown.contains("### 用户原始需求"));
        assert!(info.global_rules_markdown.contains("### 涉及核心文件"));
        assert!(info
            .global_rules_markdown
            .contains("manage_node_link(action=\"delete\")"));
        assert!(info.global_rules_markdown.contains("5–12 条"));
        assert!(
            info.global_rules_markdown.chars().count() <= 2600,
            "global_rules_markdown should stay <= 2600 chars (~60%+ trimmed vs legacy 6303 chars), got {}",
            info.global_rules_markdown.chars().count()
        );
        // Cold-start 4-step SOP must be moved out of global rules and exposed separately
        assert!(!info.global_rules_markdown.contains("降噪与定序"));
        assert!(!info.global_rules_markdown.contains("搭骨架"));
        assert!(!info.global_rules_markdown.contains("4 步 SOP"));
        let sop = build_cold_start_canvas_sop_for_locale(Some("zh-CN"));
        assert!(sop.contains("4 步 SOP"));
        assert!(sop.contains("降噪与定序"));
        assert!(sop.contains("赋语义"));
        assert!(sop.contains("搭骨架"));
        assert!(sop.contains("manage_vein(action=\"add\")"));
        assert!(sop.contains("manage_guardrails(action=\"discover\")"));
        assert!(
            sop.find("manage_guardrails(action=\"discover\")").unwrap()
                < sop.find("manage_vein(action=\"add\")").unwrap(),
            "ZH cold-start SOP should run discover before authoring veins"
        );
        assert!(sop.contains("path#symbol"));
        assert!(sop.contains("perspective"));
        assert!(sop.contains("AI 禁调 `lock`"));
        assert!(sop.contains("守边界"));
        assert!(info.global_rules_prompt.contains("无损合并"));
        assert!(info.global_rules_prompt.contains(".cursor/rules/"));
    }

    #[test]
    fn detect_mcp_runtime_provides_orca_first_class_host_presets_and_stdio_fields() {
        let store_path = PathBuf::from(r"C:\tmp\ambervein_test_store.json");
        let info = detect_mcp_runtime(&store_path, Some(r#"Demo "Quoted"\Proj"#));

        // 1. stdio_fields exact match
        assert_eq!(info.stdio_fields.server_name, "ambervein");
        assert_eq!(info.stdio_fields.command, info.pm_binary_path);
        assert_eq!(info.stdio_fields.args, vec!["mcp".to_string()]);
        assert_eq!(
            info.stdio_fields.env.get("AMBERVEIN_STORE_PATH").map(String::as_str),
            Some(info.store_path.as_str())
        );

        // 2. Orca is index 0, recommended, multi-agent Hub with 3 setup steps
        assert!(info.host_presets.len() >= 5);
        let orca = &info.host_presets[0];
        assert_eq!(orca.id, "orca");
        assert_eq!(orca.category, McpHostCategory::Hub);
        assert!(orca.recommended);
        assert!(orca.supports_multi_agent);
        assert_eq!(orca.setup_steps.len(), 3);
        assert!(orca.onboarding_prompt.contains("list_projects"));
        assert!(orca.onboarding_prompt.contains("manage_guardrails"));
        assert!(orca.onboarding_prompt.contains("list_claimable"));
        assert!(orca.onboarding_prompt.contains("action=\"claim\""));
        assert!(orca.onboarding_prompt.contains("action=\"release\""));
        assert!(orca.onboarding_prompt.contains("Breakpoint:"));
        assert!(!orca.onboarding_prompt.contains("断点"));
        // Properly JSON-escaped project name in prompt
        assert!(orca
            .onboarding_prompt
            .contains(r#"project="Demo \"Quoted\"\\Proj""#));

        // 3. Claude Code supports multi-agent
        let claude = info
            .host_presets
            .iter()
            .find(|p| p.id == "claude_code")
            .expect("claude_code preset must exist");
        assert!(claude.supports_multi_agent);
        assert!(!claude.recommended);

        // 4. Every preset has valid config_json matching exact command + AMBERVEIN_STORE_PATH
        for preset in &info.host_presets {
            let parsed: serde_json::Value = serde_json::from_str(&preset.config_json)
                .unwrap_or_else(|e| panic!("preset {} invalid json: {}", preset.id, e));
            if preset.id == "vscode_copilot" {
                assert_eq!(
                    parsed.pointer("/servers/ambervein/type").and_then(|v| v.as_str()),
                    Some("stdio")
                );
                assert_eq!(
                    parsed.pointer("/servers/ambervein/command").and_then(|v| v.as_str()),
                    Some(info.pm_binary_path.as_str())
                );
                assert_eq!(
                    parsed
                        .pointer("/servers/ambervein/env/AMBERVEIN_STORE_PATH")
                        .and_then(|v| v.as_str()),
                    Some(info.store_path.as_str())
                );
            } else {
                assert_eq!(
                    parsed
                        .pointer("/mcpServers/ambervein/command")
                        .and_then(|v| v.as_str()),
                    Some(info.pm_binary_path.as_str())
                );
                assert_eq!(
                    parsed
                        .pointer("/mcpServers/ambervein/args/0")
                        .and_then(|v| v.as_str()),
                    Some("mcp")
                );
                assert_eq!(
                    parsed
                        .pointer("/mcpServers/ambervein/env/AMBERVEIN_STORE_PATH")
                        .and_then(|v| v.as_str()),
                    Some(info.store_path.as_str())
                );
            }
            // No hardcoded personal paths or private workspace paths
            assert!(!preset.onboarding_prompt.contains("Private_Workspace_Fixture"));
            assert!(!preset.config_location.contains("AppData"));
        }
    }

    #[test]
    fn absolutize_normalizes_mixed_path_separators_for_current_platform() {
        let info = detect_mcp_runtime(Path::new("data/ambervein_store.json"), Some("Demo"));
        #[cfg(windows)]
        {
            assert!(
                !info.store_path.contains('/'),
                "Windows store_path must not contain mixed '/': {}",
                info.store_path
            );
            assert!(info.store_path.ends_with(r"\data\ambervein_store.json"));
        }
        #[cfg(not(windows))]
        {
            assert!(info.store_path.ends_with("/data/ambervein_store.json"));
            assert!(!info.store_path.contains("//"));
        }
    }

    #[test]
    fn handshake_error_messages_localize_cleanly_between_en_and_zh() {
        for kind in [
            "missing_cli",
            "spawn_failed",
            "wait_failed",
            "timeout",
            "invalid_response",
        ] {
            let en = format_handshake_error_msg(false, kind, Some("boom"));
            let zh = format_handshake_error_msg(true, kind, Some("boom"));
            assert!(
                en.is_ascii(),
                "English handshake error '{}' must remain ASCII: {}",
                kind,
                en
            );
            assert!(
                !zh.is_ascii(),
                "Chinese handshake error '{}' must be localized: {}",
                kind,
                zh
            );
        }
        let en_empty = format_handshake_error_msg(false, "invalid_response", Some(""));
        let zh_empty = format_handshake_error_msg(true, "invalid_response", Some(""));
        assert!(en_empty.contains("initialize / tools/list"));
        assert!(zh_empty.contains("未返回有效"));
    }
}
