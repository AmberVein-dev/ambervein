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
            .unwrap_or_else(|| "接入后请先调用 `project(action=\"list\")` 查看所有已登记项目。".to_string());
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
             1. 配置完成后，请调用 `project(action=\"list\")`（或运行上方 CLI）确认能读取到我的项目列表；\n\
             2. 后续协作遵守非破坏原则：`canvas` 操作仅写逻辑覆层，严禁擅自删除或移动磁盘原文件；\n\
             3. 续接单个待办优先调 `todo(action=\"get\", project, todo_id)` 低 Token 恢复上下文；改核心/跨层模块前核对 `guardrail(action=\"list\")` 与 `vein(action=\"match\" | \"impact\")`，固化区严守红线、探索区可大胆重构不叠补丁；交差前运行 `guardrail(action=\"audit\")` 自检，关键交付用 `review` 沉淀结论；\n\
             4. 撰写节点语义别名（`canvas(action=\"set_aliases\")`）或因果脉络别名（`title_alias`/`relation_alias`）时，优先遵循项目的 `alias_language`（未设则跟随当前对话/界面语言）。",
            cli = cli_str,
            store = store_str,
            project_hint = project_hint,
            mcp_json = mcp_json,
        )
    } else {
        let project_hint = normalized_project
            .map(|name| format!("Active project name: `{}`", name))
            .unwrap_or_else(|| "After connecting, call `project(action=\"list\")` to view all registered projects.".to_string());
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
             1. Call `project(action=\"list\")` (or run the CLI above) to confirm connectivity;\n\
             2. Never mutate, move, or delete user source files on disk during Vein Map organization;\n\
             3. Prefer `todo(action=\"get\", project, todo_id)` for low-token resumption; before modifying cross-layer/core modules, check `guardrail(action=\"list\")` and `vein(action=\"match\" | \"impact\")` (strictly obey locked guardrails, refactor exploration zones boldly without stacking patches), self-audit via `guardrail(action=\"audit\")` before handoff, and record key decisions via `review`;\n\
             4. When authoring semantic aliases (`canvas(action=\"set_aliases\")`) or CausalVein aliases (`title_alias`/`relation_alias`), follow the project's `alias_language` (or the user's interface language when unset).",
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
            "- Target project argument: `project={}` (verify via `project(action=\"list\")` first).",
            lit
        ),
        None => "- Target project: run `project(action=\"list\")` first to pick the registered project name or ID.".to_string(),
    };
    let orca_guardrails_call = match &project_arg_literal {
        Some(lit) => format!("guardrail(project={}, action=\"list\")", lit),
        None => "guardrail(project=\"<project>\", action=\"list\")".to_string(),
    };
    let orca_list_claimable_call = match &project_arg_literal {
        Some(lit) => format!("todo(project={}, action=\"list_claimable\")", lit),
        None => "todo(project=\"<project>\", action=\"list_claimable\")".to_string(),
    };
    let orca_claim_call = match &project_arg_literal {
        Some(lit) => format!(
            "todo(project={}, action=\"claim\", agent_label=\"<your-agent-name>\", worktree_branch=\"<current-branch>\")",
            lit
        ),
        None => "todo(project=\"<project>\", action=\"claim\", agent_label=\"<your-agent-name>\", worktree_branch=\"<current-branch>\")".to_string(),
    };
    let orca_release_call = match &project_arg_literal {
        Some(lit) => format!(
            "todo(project={}, action=\"release\", todo_id=\"<todo_id>\", agent_label=\"<your-agent-name>\", context=\"Breakpoint: ...\")",
            lit
        ),
        None => "todo(project=\"<project>\", action=\"release\", todo_id=\"<todo_id>\", agent_label=\"<your-agent-name>\", context=\"Breakpoint: ...\")".to_string(),
    };

    let orca_prompt = format!(
        "You are operating inside a multi-agent worktree environment with AmberVein connected via Orca's centralized MCP Hub.\n\
         \n\
         ### 1. Environment Check\n\
         - MCP Server Name: `{server_name}`\n\
         {orca_project_line}\n\
         \n\
         ### 2. Required Startup Sequence\n\
         1. Call `project(action=\"list\")` to confirm the `ambervein` MCP server is reachable.\n\
         2. Call `{orca_list_claimable_call}` to inspect open Mission Board tasks and currently `occupied_paths` across sibling agents.\n\
         3. Atomically claim one conflict-free task via `{orca_claim_call}`. Read the returned `handoff` package directly (`guardrails_card`, `linked_review`, `todo.context`) before making changes—do NOT call `guardrail(action=\"list\")` redundantly. If no task is claimed (empty board or ad-hoc request), call `{orca_guardrails_call}` before editing code.\n\
         4. If blocked or handing off early, release the lock via `{orca_release_call}`. On completion, move the todo to `review` for human verification.",
        server_name = stdio_fields.server_name,
        orca_project_line = orca_project_line,
        orca_list_claimable_call = orca_list_claimable_call,
        orca_claim_call = orca_claim_call,
        orca_guardrails_call = orca_guardrails_call,
        orca_release_call = orca_release_call,
    );

    let project_focus = match &project_arg_literal {
        Some(lit) => format!("Target project: `project={}`.", lit),
        None => "After connecting, call `project(action=\"list\")` to locate the target project.".to_string(),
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
         1. Call `project(action=\"list\")` to confirm connectivity.\n\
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
         1. Reload MCP servers and call `project(action=\"list\")`.\n\
         2. Call `todo(action=\"get\", project, todo_id)` for low-token task resumption or `{orca_guardrails_call}` before modifying core modules.",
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
         1. Start the `ambervein` MCP server in VS Code and call `project(action=\"list\")`.\n\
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
         Verification: call `project(action=\"list\")`, then use `todo(action=\"get\", project, todo_id)` and `{orca_guardrails_call}` during development.",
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
                "Start Claude Code and verify with `project(action=\"list\")` or paste the onboarding prompt.".to_string(),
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
            summary: "Attach AmberVein to Cursor or Windsurf for low-token `todo(action=\"get\")` handoffs and live guardrail checks alongside Compile-to-IDE `.mdc` rules.".to_string(),
            setup_steps: vec![
                "Open Cursor Settings -> MCP (or edit `~/.cursor/mcp.json` / `.cursor/mcp.json`).".to_string(),
                "Merge the `mcpServers.ambervein` stdio entry and refresh MCP tools.".to_string(),
                "Verify connectivity with `project(action=\"list\")` and `guardrail(action=\"list\")`.".to_string(),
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
                "Click Start on the `ambervein` server in VS Code and run `project(action=\"list\")` in Copilot Agent Mode.".to_string(),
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
                "Restart the MCP client and verify tool discovery via `project(action=\"list\")`.".to_string(),
            ],
            config_json: standard_mcp_json.to_string(),
            onboarding_prompt: generic_prompt,
        },
    ]
}

fn build_recommended_global_rules_for_locale(locale: Option<&str>) -> &'static str {
    if is_chinese_locale(locale) {
        return r#"# 橙脉 (AmberVein) 项目协作规则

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
- 纯问答不调写入；每次同步橙脉后文末简列已同步条目与待敲定项。"#;
    }

    r#"# AmberVein Project Collaboration Rules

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
- Skip write tools on unrelated Q&A. End every sync reply with a brief list of synced items and open decisions."#
}

/// On-demand 4-step cold-start Vein Map organization SOP injected only when a project's map is
/// still unorganized (`project(action="get" | "scan")`), keeping global rules compact.
pub fn build_cold_start_canvas_sop() -> &'static str {
    build_cold_start_canvas_sop_for_locale(Some("en"))
}

pub fn build_cold_start_canvas_sop_for_locale(locale: Option<&str>) -> &'static str {
    if is_chinese_locale(locale) {
        return r#"新项目冷启动与脉络图谱整理 4 步 SOP（首次初始化空图谱或用户要求「整理脉络图谱」时遵循；分层边界：`canvas` 管宏观模块骨架/着色/备注/阶段归属/多模态筛选定稿/里程碑收束，`vein` 管文件/函数级业务代码因果链；**轻量分档**：若项目源码文件 < 30 个，请走 60 秒轻量冷启动——只建 1–2 条主功能链路 + 起草 2–3 条核心保护，跳过右翼里程碑与聚焦视图，勿硬凑条目）：
1. 静态初筛与降噪（先锚点后视图）：先调 `project(action="scan")` 了解结构；如尚未建护栏，先调 `guardrail(action="discover")` 零 Token 拿核心候选锚点与符号榜；再用 `canvas(action="delete_node")` 逻辑隐藏构建缓存、锁文件等纯噪音节点（绝不删磁盘文件）。
2. 赋语义与模块着色（看图即懂）：按项目 `alias_language`（未设则跟随界面语言）批量调用 `canvas(action="set_aliases")` 为核心目录与关键入口补齐精炼语义别名；用 `canvas(action="upsert_node")` 为关键枢纽节点补一句 `note` 定位说明并绑定业务阶段 `stage_id`，同时**为顶级大模块顺手加上清晰的区分着色（`color`）**，非代码/多模态项目可按需标记 `triage`（`keep`/`reject`）与 `version_final_group_key` 定稿。
3. 搭因果骨架、护栏草案与作战图：结合第 1 步高信号锚点，用 `vein(action="add")` 按**端到端用户可见功能场景**（如“用户登录”“提交防改崩”，而非纯技术分层）沉淀 3–6 条 `CausalVein`——每条主干凝练为 **4–6 步大白话步骤**、内部辅助文件挂进 `branches`（自动适配桌面端概览模式折叠），显式标注 `perspective`（`flow`/`data`/`deps`）、给关键节点钉上真实 `path#symbol` 供 Rust 零 Token 验真，并补齐通俗 `title_alias`/`relation_alias`/`note_alias`；按需用 `guardrail(action="add")` 为 5–12 个高沉没成本核心模块起草首批护栏；**若项目有明确阶段/发版目标，用 `canvas(action="upsert_node", role="converge")` 在右翼建立 1–3 个里程碑收束目标节点，并用 `canvas(action="upsert_link", kind="converge", flow_state="active"|"done"|"blocked")` 将核心交付模块汇聚过去（同时搭配 3–6 条宏观 `kind="logic"` 模块驱动线）；跨大版本演进时严禁删除已完结历史里程碑，统一采用链式接力（如 `v1.0(done) → v1.1(active) ← 新交付模块/卡点`，已收束旧里程碑会在画布自动折叠为历史桩）**；最后按需用 `canvas(action="pin_view")` 将 2–4 个独立子系统 Pin 为聚焦视图。
4. 守边界与人工锁定交接：全程仅写橙脉逻辑层，严禁增删改磁盘原文件；若已存在用户手动备注或标注，只做增量补全，绝不覆盖。新建护栏均为未锁定草案（AI 禁调 `lock`），完工后汇报清单交由人类在桌面端或 CLI 审校锁定。"#;
    }

    r#"Cold-Start 4-Step Vein Map Organization SOP (use when initializing an unorganized map; layer boundary: `canvas` manages macro module skeletons, colors/notes/stages, multimodal triage/finals, and convergence milestones; `vein` manages file/symbol-level code causal chains; **Small-Repo Fast Tier**: if the repository has < 30 source files, run a 60-second lightweight pass — create only 1–2 core feature flows + 2–3 guardrail drafts and skip right-wing milestones/pinned views instead of padding noise):
1. Pre-Screen & Denoise: inspect the tree via `project(action="scan")`; if no guardrails exist yet, run `guardrail(action="discover")` first to surface high-signal core anchors and symbols at zero token cost; logically hide build caches/lockfiles via `canvas(action="delete_node")` (never touch disk files).
2. Semantic Layer & Module Coloring: add high-signal semantic aliases via `canvas(action="set_aliases")` following the project's `alias_language` (or app locale when unset; for English, skip self-explanatory names like `src`/`docs`/`tests` and alias obscure modules or multimodal assets); use `canvas(action="upsert_node")` to attach concise `note` summaries, bind `stage_id`, **apply distinct `color` accents to top-level modules**, and (for non-code/multimodal repos) optionally set `triage` (`keep`/`reject`) and `version_final_group_key` finals.
3. Causal Skeleton, Guardrail Drafts & Milestone Convergence Map: grounded in Step 1's candidate anchors, capture 3–6 end-to-end **user-visible feature flow** `CausalVein`s via `vein(action="add")` (e.g., "User Sign-In", "Commit Safety Gate", rather than pure technical layer diagrams) — distill each spine into **4–6 plain-language steps**, tuck helper/internal files under `branches` (so Desktop Overview mode folds them cleanly), tag `perspective` (`flow`/`data`/`deps`), pin verified `path#symbol` anchors for zero-token Rust liveness checks, and fill plain-language `title_alias`/`relation_alias`/`note_alias` alongside canonical English `title`/`relation`; optionally draft 5–12 high-sunk-cost core guardrails via `guardrail(action="add")`. **When the project has clear phase or release goals, create 1–3 right-wing milestone convergence targets via `canvas(action="upsert_node", role="converge")` and route core delivery modules into them via `canvas(action="upsert_link", kind="converge", flow_state="active"|"done"|"blocked")` alongside 3–6 macro `kind="logic"` driver links; across major versions NEVER delete completed historical milestones — chain `old_milestone (done) -> new_milestone (active) <- new delivery modules / blockers` (completed upstream milestones auto-fold into compact history stubs)**; optionally pin 2–4 core subsystems as focused Views via `canvas(action="pin_view")`.
4. Non-Destructive Guard & Human Lock Handoff: write to AmberVein's logical overlay only; never alter disk files, and always preserve manual annotations. Newly created guardrails remain unlocked drafts (AI must never call `lock`) — present the summary so the human can review and lock them in the Desktop UI or CLI."#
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
        assert!(info_en.global_rules_markdown.contains("todo(action=\"get\""));
        assert!(info_en.global_rules_markdown.contains("guardrail(action=\"list\")"));
        assert!(info_en.global_rules_markdown.contains("vein(action=\"match\""));
        assert!(info_en.global_rules_markdown.contains("vein(action=\"impact\""));
        assert!(info_en.global_rules_markdown.contains("guardrail(action=\"discover\")"));
        assert!(info_en.global_rules_markdown.contains("stage(action=\"update\")"));
        assert!(info_en.global_rules_markdown.contains("Locked Zone vs. Exploration Zone"));
        assert!(info_en.global_rules_markdown.contains("Exploration Graduation Proposals"));
        assert!(info_en.global_rules_markdown.contains("guardrail(action=\"propose\")"));
        assert!(info_en.global_rules_markdown.contains("never force manual unlock first"));
        assert!(info_en
            .global_rules_markdown
            .contains("ask in 1 plain-language sentence before acting"));
        assert!(info_en.global_rules_markdown.contains("### Architecture Guardrail Changes"));
        assert!(info_en.global_rules_markdown.contains("supersedes"));
        assert!(info_en.global_rules_markdown.contains("L0 / L1"));
        assert!(info_en.global_rules_markdown.contains("alias_language"));
        assert!(info_en.global_rules_markdown.contains("never call `lock`"));
        assert!(info_en.global_rules_markdown.contains("`human_locked` Architecture Guardrails"));
        assert!(info_en.global_rules_prompt.contains("non-destructively"));
        assert!(info_en.global_rules_prompt.contains(".cursor/rules/"));
        let sop_en = build_cold_start_canvas_sop();
        assert!(sop_en.contains("4-Step Vein Map Organization SOP"));
        assert!(sop_en.contains("vein(action=\"add\")"));
        assert!(sop_en.contains("guardrail(action=\"discover\")"));
        assert!(
            sop_en.find("guardrail(action=\"discover\")").unwrap()
                < sop_en.find("vein(action=\"add\")").unwrap(),
            "Cold-start SOP should run discover before authoring veins"
        );
        assert!(sop_en.contains("canvas(action=\"upsert_node\", role=\"converge\")"));
        assert!(sop_en.contains("canvas(action=\"upsert_link\", kind=\"converge\""));
        assert!(sop_en.contains("user-visible feature flow"));
        assert!(sop_en.contains("4–6 plain-language steps"));
        assert!(sop_en.contains("NEVER delete completed historical milestones"));
        assert!(sop_en.contains("version_final_group_key"));
        assert!(sop_en.contains("path#symbol"));
        assert!(sop_en.contains("perspective"));
        assert!(sop_en.contains("never call `lock`"));
        assert!(sop_en.contains("alias_language"));

        // Chinese locale parity
        let info = detect_mcp_runtime_with_locale(&store_path, Some("MyDemoProject"), Some("zh-CN"));
        assert!(info.global_rules_markdown.contains("先议后改"));
        assert!(info.global_rules_markdown.contains("todo(action=\"get\""));
        assert!(info.global_rules_markdown.contains("guardrail(action=\"list\")"));
        assert!(info.global_rules_markdown.contains("vein(action=\"match\""));
        assert!(info.global_rules_markdown.contains("vein(action=\"impact\""));
        assert!(info.global_rules_markdown.contains("guardrail(action=\"discover\")"));
        assert!(info.global_rules_markdown.contains("固化区 vs 探索区"));
        assert!(info.global_rules_markdown.contains("探索毕业主动提案"));
        assert!(info.global_rules_markdown.contains("guardrail(action=\"propose\")"));
        assert!(info.global_rules_markdown.contains("不必逼用户先手动解锁"));
        assert!(info.global_rules_markdown.contains("先用 1 句人话确认再动手"));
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
        assert!(info.global_rules_markdown.contains("禁调 `lock`"));
        assert!(info.global_rules_markdown.contains("唯一人工锁为 `human_locked` 架构护栏"));
        assert!(info.global_rules_markdown.contains("L0 / L1"));
        assert!(info.global_rules_markdown.contains("review_id"));
        assert!(info.global_rules_markdown.contains("> 2 个"));
        assert!(info.global_rules_markdown.contains("架构护栏锚点"));
        assert!(info.global_rules_markdown.contains("多轮方案拍板"));
        assert!(info.global_rules_markdown.contains("### 用户原始需求"));
        assert!(info.global_rules_markdown.contains("### 涉及核心文件"));
        assert!(info
            .global_rules_markdown
            .contains("canvas(action=\"delete_link\")"));
        assert!(info.global_rules_markdown.contains("5–12 条"));
        assert!(
            info_en.global_rules_markdown.chars().count() <= 5500,
            "English global_rules_markdown should stay <= 5500 chars, got {}",
            info_en.global_rules_markdown.chars().count()
        );
        assert!(
            info.global_rules_markdown.chars().count() <= 2400,
            "Chinese global_rules_markdown should stay <= 2400 chars (hard PR-00 cap), got {}",
            info.global_rules_markdown.chars().count()
        );
        // Cold-start 4-step SOP must be moved out of global rules and exposed separately
        assert!(!info.global_rules_markdown.contains("静态初筛与降噪"));
        assert!(!info.global_rules_markdown.contains("4 步 SOP"));
        let sop = build_cold_start_canvas_sop_for_locale(Some("zh-CN"));
        assert!(sop.contains("4 步 SOP"));
        assert!(sop.contains("静态初筛与降噪"));
        assert!(sop.contains("赋语义与模块着色"));
        assert!(sop.contains("搭因果骨架"));
        assert!(sop.contains("vein(action=\"add\")"));
        assert!(sop.contains("guardrail(action=\"discover\")"));
        assert!(
            sop.find("guardrail(action=\"discover\")").unwrap()
                < sop.find("vein(action=\"add\")").unwrap(),
            "ZH cold-start SOP should run discover before authoring veins"
        );
        assert!(sop.contains("canvas(action=\"upsert_node\", role=\"converge\")"));
        assert!(sop.contains("canvas(action=\"upsert_link\", kind=\"converge\""));
        assert!(sop.contains("端到端用户可见功能场景"));
        assert!(sop.contains("4–6 步大白话步骤"));
        assert!(sop.contains("严禁删除已完结历史里程碑"));
        assert!(sop.contains("version_final_group_key"));
        assert!(sop.contains("path#symbol"));
        assert!(sop.contains("perspective"));
        assert!(sop.contains("AI 禁调 `lock`"));
        assert!(sop.contains("守边界"));
        assert!(info.global_rules_prompt.contains("无损合并"));
        assert!(info.global_rules_prompt.contains(".cursor/rules/"));

        // Verify GLOBAL_COLLABORATION_RULES.md remains verbatim in sync with built-in EN/ZH rules
        let rules_doc_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../GLOBAL_COLLABORATION_RULES.md");
        if rules_doc_path.exists() {
            let doc_raw = std::fs::read_to_string(&rules_doc_path)
                .expect("read GLOBAL_COLLABORATION_RULES.md")
                .replace("\r\n", "\n");
            let en_norm = info_en.global_rules_markdown.replace("\r\n", "\n");
            let zh_norm = info.global_rules_markdown.replace("\r\n", "\n");
            assert!(
                doc_raw.contains(&en_norm),
                "GLOBAL_COLLABORATION_RULES.md English block drifted from mcp_runtime.rs"
            );
            assert!(
                doc_raw.contains(&zh_norm),
                "GLOBAL_COLLABORATION_RULES.md Chinese block drifted from mcp_runtime.rs"
            );
        }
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
        assert!(orca.onboarding_prompt.contains("project(action=\"list\")"));
        assert!(orca.onboarding_prompt.contains("guardrails_card"));
        assert!(
            orca.onboarding_prompt.contains("do NOT call `guardrail(action=\"list\")` redundantly")
                && orca.onboarding_prompt.contains("If no task is claimed"),
            "orca_prompt must avoid redundant list before claim while keeping empty-board fallback"
        );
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
