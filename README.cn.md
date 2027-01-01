# 橙脉 (AmberVein) `v1.1.0`

[English](./README.md) | **简体中文** | [新项目冷启动指南](./COLD_START_GUIDE.md#简体中文新项目冷启动与建图指南) | [全局协作规则模板](./GLOBAL_COLLABORATION_RULES.md#简体中文橙脉-ambervein-全局协作规则模板) | [MCP 接入实战手册](./MCP_INTEGRATION_COOKBOOK.md) | [基准实测报告（116 路）](./BENCHMARKS.md) | [安全与零外联透明清单](./SECURITY.md#简体中文安全策略与零外联透明清单) | [更新日志](./CHANGELOG.md)

**让人看懂 AI 改了什么，并拦住它别把核心架构改废 —— 100% 本地离线的 AI 编程审校台与核心保护工具**

大家都在卷“让 AI 看懂代码”，但 AI 辅助开发真正的失控点是——**人已经看不懂 AI 了**。

AI 两分钟改完 15 个文件、单测全绿，但扁平的 Git Diff 很难一眼看清跨层影响；更常见的是它凭惯性绕开项目里已有的核心封装，手写重复实现或裸调底层接口，编译和测试全过，架构却悄悄走样，静态规则文件过几天也会失真。**橙脉（AmberVein `v1.1.0`）** 把控制权交回人类手里：

- **零配置先用（Day-0）**：本地 `<15ms` 离线静态依赖 + Git 共改与近 90 天返工上下文（不往仓库写文件；**对比无规则裸 Agent**，在 48 路外部双仓纯 Day-0 盲测中均值省约 17.9% Token，对比专家手写零腐烂 `AGENTS.md` 总体基本持平 -3.1%，详见下方基准表）。
- **让人看懂 AI**：免费、100% 本地离线的原生桌面端，用改动概览、按 `X` 一键透视（AI X-Ray）和提交交差简报看清 AI 改了什么、看到了什么、交差靠不靠谱。
- **拦住越界不束手**：全仓只锁定 5–12 条核心防线（`human_locked`，未保护探索区放手重构），改完由开源 Apache-2.0 Rust 核心（`ambervein-core`）与 8 工具精简 MCP / CLI（`ambervein-cli`，`9,540 B`）毫秒级做 L1/L2 校验。

![橙脉冷启动全仓降噪与收束节点演进](./docs/assets/cold-start-evolution-zh.gif)

*在第三方开源 Rust 仓库 `sharkdp/fd` 上（`v1.1.0`）：原始 76 文件物理目录树 → 一键降噪聚焦核心语义骨架、沉淀功能链路与右翼里程碑收束节点，并实时高亮 1–2 跳影响面。*

> **不用手画图、不用选布局、也不用自己写正则**：从接入 MCP 到冷启动降噪、起中文语义名、画功能链路、连收束节点，再到起草保护规则（包括代码符号、禁区正则与人话事故说明），**全都是在桌面端点一下「一键复制指令」粘贴给你的 AI 自动完成**。你只需要像审校一样点鼠标：看人话说明点**「锁定 / 忽略」**、出红灯点**「回滚此块」**、看只读预览点**「同步到 AI IDE」**。

---

## 一眼看懂 AI 的改动，机械拦住越界，牢牢握住主权

### 1. 三大「让人看懂 AI」白盒主窗口 × 功能链路双模式
- **看懂「AI 刚改了啥」（改动概览横幅）**：在活地图上把扁平 Git Diff 实时翻译成大白话功能链路，对高频公共入口诚实折叠、绝不误吓人。
- **看懂「AI 脑子里装了啥」（按 `X` 键 · AI 透视）**：平时 0 干扰，按 `X` 立刻摊开 AI 看到的 1–2 跳静态引用、Git 共改契约与 90 天返工热区（与 CLI/MCP 字节级一致的 `slice_hash`），支持 `自动 | 业务流 | 数据流 | 依赖 | 风险` 五胶片切换与未保护文件一键起草护栏。
- **看懂「AI 交差靠不靠谱」（提交交差简报）**：在提交与评审页一站式汇集 L1/L2 机械红绿灯、撞线 1 秒三档闭环与可折叠文档/未纳管模块提醒。
- **功能链路双模式（概览 × 工程）**：默认**概览模式**按用户可见功能把 3–6 条主干凝练为 4–6 步大白话（布局与分组由 AI 自动整理，自动折叠内部辅助文件）；一键切**工程模式**即可看齐 `path#symbol` 验真率与零 Token `[DRIFT?]` 语义漂移提示。

![橙脉 AI 上下文透视与功能链路双模式演示](./docs/assets/xray-and-feature-flow-zh.gif)

### 2. 不信 AI 的“安慰剂自评”，用 Rust 零 Token 机械抓包
让 AI 自己总结“我改得没问题”本质上是概率模型自我背书。橙脉采用**反安慰剂双层可信模型**：全软件收口为唯一一把保护锁——人类只锁定 5–12 条高沉没成本承重墙红线（`human_locked`，未保护探索区鼓励 AI 大胆重构、不叠补丁），改完代码由 Rust 毫秒级跑完 **L1–L4 四级 Git Diff 审计**（支持工作区、`--staged` 与 `--commit`，全程 0 LLM Token）：
- **L1（Critical，阻断）**：删除锁定锚点文件，或绑定的关键符号消失（由剥离注释与字符串的 `source_lex.rs` 验真，封堵 Git 改名与注释假存活绕过）。
- **L2（High，阻断）**：Diff 新增行（含相邻 2 行换行防绕过扫描）命中字面量或 `re:<正则>` 禁区模式，页面直接亮红灯、用人话提示**「AI 忘了会出什么事故」**，支持**单 Hunk 一键撤回**或 **1 秒三档安全闭环**。
- **L3 / L4（Warning / Info，非阻断审校提示）**：触碰锁定文件本身或跨活跃待办作用域越界（支持绑定 `HEAD+diff` 本地指纹放行），并配套确定性**文档漂移雷达**与未纳管核心模块提醒。

![橙脉 L2 护栏审计机械阻断与单块回滚演示](./docs/assets/guardrail-l2-rollback-zh.gif)

### 3. 人类掌握主权，规则预览后透明同步到所有 AI IDE
AI 可以通过 `discover` 初筛候选锚点、起草脉络或调用 `guardrail(action="propose", supersedes=[...])` 将探索毕业草案递交进 **护栏审校 Focus Deck**，但**永远无权自锁、改写、删除或解锁任何 `human_locked` 架构护栏**（由编译期 `HumanApprovalSeal` 与 `ChangeActor::Agent` 强制隔离）。人类拍板锁定后，**Compile-to-IDE** 仅将新鲜存活的锁定红线与紧凑 L1 热索引编译到 Cursor `.mdc`（按脉络精确 `globs`）、`CLAUDE.md`、`AGENTS.md`、`GEMINI.md` 或 `.agents/rules/ambervein-guardrails.md` 受控区块——落盘前必须先看完整只读 Diff 预览，默认写入 `.git/info/exclude` 零污染团队仓库。

![橙脉人类主权与 Compile-to-IDE 落盘前只读预览](./docs/assets/guardrails-ide-sync-zh.png)

### 4. 任务看板随身活方案、原地升格正式评审并关联 Git 提交
复杂任务不是孤立的待办标题。**任务看板**（支持多 Agent 原子 CAS 领单与 `occupied_paths` 路径冲突筛选）允许为任务绑定一份完整的**随身活方案（Living Plan）**，切新对话让 AI 续接时自动带入已拍板的设计正文；任务完工后，一键即可将活方案原地**升格为正式评审（Final Review）**并自动吸附绑定最新 Git HEAD 提交，把方案依据、任务状态、评审结论与精确 Commit Diff 串成一条可回溯证据链（同时配套只读**图谱时光机**回放项目演进）。

![橙脉任务看板随身活方案升格正式评审并关联 Git 提交演示](./docs/assets/kanban-review-commit-zh.gif)

---

## 定位边界：为人看懂 AI 而建，而非又一个代码搜索引擎

| 维度 | 自动代码索引 / 全量 AST 图谱类工具 | 橙脉（AmberVein `v1.1.0`） |
| :--- | :--- | :--- |
| **核心服务对象** | **让 AI 读懂代码** —— 自动扫描全量符号，方便 Agent 检索查询 | **让人看懂并管住 AI** —— Day-0 零门槛上下文入口 + 白盒审校驾驶舱 + 机械级改后护栏阻断 |
| **图谱粒度与边界** | 全仓库函数/调用图（节点庞杂，且单语言 AST 看不到跨端协议与业务契约） | `<15ms` 零配置静态依赖 + Git 共改离线网（不引 Tree-sitter/图库/本地小模型），通往 3–6 条人话功能主干 + 5–12 条 `human_locked` 红线 |
| **AI 改完代码之后** | 偏只读查询；代码一改索引即过时，需重扫 | Rust 零 Token `[STALE]` / `[DRIFT?]` 验活、L1–L4 Diff 抓包、单 Hunk 回滚、文档漂移雷达 |

橙脉刻意不卷全量 AST 函数调用图、图数据库或本地小模型，也**不替代代码检索或符号索引工具**——后者帮 AI 读得更快，橙脉将经典的静态依赖 + Git 行为挖掘做到 `<15ms` 零配置离线入口（纯 Day-0 外部双仓对比裸 Agent 均值省约 17.9% Token），通往人类护栏与白盒驾驶舱。

---

## 四大零外联安全与信任承诺

桌面端逐字 CSP 策略、权限面与产物哈希核验命令详见 **[安全策略与零外联透明清单（SECURITY.md）](./SECURITY.md#简体中文安全策略与零外联透明清单)**。

1. **核心与 MCP 完全开源可公开审计**：核心引擎（`crates/ambervein-core`）、CLI 与极简 8 工具 MCP Server（`crates/ambervein-cli`）及 `.ambervein/` Schema v3 数据格式遵循 **Apache-2.0** 协议，公开仓 CI（[`.github/workflows/ci.yml`](./.github/workflows/ci.yml)）强制校验零第三方网络依赖且零 `std::net` 调用。
2. **离线优先桌面端分发（当前闭源且未代码签名）**：桌面端声明零公网外域 CSP、零遥测、免登录与纯手动更新（`updater.endpoints: []`）；开源层可审计边界与闭源桌面端本地验证方式详见 [SECURITY.md](./SECURITY.md#简体中文安全策略与零外联透明清单)。
3. **明文数据零锁死 & 仓外缓存隔离**：项目元数据保存在本地 `ambervein_store.json`（Schema v3）或按需开启项目内 `.ambervein/` 确定性 `BTreeMap` 排序 JSON；Day-0 离线隐性依赖网与 Hook 缓存严格隔离于 OS `runtime_cache_dir()`，绝不污染被管理仓库。
4. **IDE 规则与 Hook 预览授权**：Compile-to-IDE 规则同步默认关闭，开启前提供完整只读预览；仅写入受控托管区块，严格保留用户手写内容并支持一键零残留卸载。

---

## 实测红利：三组对照盲测与基准报告（4 仓库 · 3 语言 · 116 路零污染实验 + 3 轮冷启动）

橙脉的首要使命是**让人眼看清跨层因果、用确定性护栏拦住 AI 越界与静态规则腐烂**；作为实测红利，无论是**零冷启动 Day-0 离线依赖网**还是整理好的 L1/L2 规则卡，都能显著压低 AI 盲目探索轮次与 Token 开销。

我们在 `AmberVein`（Rust + Tauri + React）与 3 个第三方开源仓（`honojs/hono` TS、`encode/httpx` Python、`sharkdp/fd` Rust）上累计完成 **116 路物理隔离、零污染实验**（含 **v1.1.0 Phase 3 三组对照 72 路严格 `n=2` 双重复**——对比**裸 Agent**、**专家手写 0 腐烂静态 `AGENTS.md` + grep** 与 **AmberVein v1.1**，以及 **v1.0 Phase 1–2 44 路 A/B** 与 **3 轮完整 4 步冷启动**）。全部 **116/116 路通过独立 Golden 盲测（100%）**，**Control 组 0 泄漏**：

| 阶段与范围 | 代码库与模式 | 模型档位 | 总 Token vs 裸 Agent（均值 / 中位） | vs 专家手写 `AGENTS.md` | 统计学闸门与说明 |
| :--- | :--- | :--- | :---: | :---: | :--- |
| **Phase 3 · v1.1 黑盒（66 路 `n=2`）** | `AmberVein`（完整 v1.1）+ `fd`/`httpx`（**纯 Day-0**） | **Neon-High + Flash** | **-16.3%** / **-14.3%**（`[-24.1%, -6.1%]`） | **-3.1%** / **-2.4%** | **18/22 胜**（`p = 0.0022`） |
| **Phase 3 · 外部双仓纯 Day-0（48 路）** | `fd` (Rust) + `httpx` (Py)，**0 护栏 / 0 脉络 / 0 手写文档** | **Neon-High + Flash** | **-17.9%** / **-16.8%**（`[-27.4%, -4.0%]`） | **-1.5%** / +3.3% | **14/16 胜**（`p = 0.0021`）；`httpx` **8/8 全胜（-27.5%）** |
| **Phase 3 · 旗舰 Neon 黑盒（42 路）** | `AmberVein` + `fd` + `httpx` | **Gemini Neon (High)** | **-18.0%** / **-21.4%**（`[-24.6%, -10.6%]`） | **-9.4%** **`[-16.3%, -2.7%]`** | **统计学显著反超专家 `AGENTS.md`**；轮次 **-12.4%** |
| **Phase 3 · 外部纯 Day-0 Neon（24 路）** | `fd` (Rust) + `httpx` (Py)，**纯 Day-0** | **Gemini Neon (High)** | **-23.3%** / **-22.1%**（`[-29.3%, -15.5%]`） | **-13.5%** **`[-22.8%, -4.6%]`** | **8/8 全胜裸 Agent**（`p = 0.0039`） |
| **Phase 1–2 · v1.0 建图基线（44 路）** | `AmberVein`、`hono`、`httpx`、`fd` | **Neon (High/Med) & Flash** | **-16.5% 至 -50.4%** | — | **探索轮次稳定降约 ~27%**；核心冷启动 **1–2.5 次任务回本** |

- **三仓 324 文件离线校准**：`cos = 0.40` 比 `0.55` 多保留 **2.3×–3.2×** 真实共改边，CLI P95 `<= 1–2 ms`、0 预算违规、`T4` 负对照 **16/16 严格 `0 B / 0 tok`**。
- **全量公开可复现**：116 路完整原始脱敏台账、诚实短板披露（`AV_T4` 静态卡前缀成本、Flash 在 `fd/src/cli.rs` 纯 Day-0 上对 T3 边过度跟读）以及早期 18 路排坑 Pilot 记录全部公开于 **[BENCHMARKS.md](./BENCHMARKS.md)**、**[`benchmarks/v1_1_day0/`](./benchmarks/v1_1_day0/README.md)** 与 **[`benchmarks/phase2_oss/`](./benchmarks/phase2_oss/README.md)**。

---

## Open Core 授权边界

- **开源核心层（Apache-2.0）**：`crates/ambervein-core`、`crates/ambervein-cli`（全平台 CLI 与极简 8 工具 MCP Server，支持 **Windows / macOS / Linux**）及 `.ambervein/` Schema v3 协同数据规范。
- **桌面客户端（暂时闭源，免费分发）**：原生桌面工作台，`v1.1.0` 提供 **Windows（`x86_64` NSIS / MSI）** 预编译安装包及 `SHA256SUMS.txt` 校验文件（macOS 桌面端将在完成实机验收与 Apple 公证后推出）。

## 快速开始与源码构建

- **一行命令安装开源 CLI 与 8 工具 MCP（[crates.io](https://crates.io/crates/ambervein-cli)）**：
  ```bash
  cargo install ambervein-cli
  ```
- **桌面端与预编译二进制**：从 GitHub Releases 下载 **Windows** 桌面安装包（`.exe` / `.msi`）或全平台独立 `ambervein-cli` 归档（**Windows / macOS / Linux**），并按 [SECURITY.md](./SECURITY.md#简体中文安全策略与零外联透明清单) 核对 `SHA256SUMS.txt`。
- **10 秒零配置 Day-0 体验（无需登记台账、零污染仓库）**：
  ```bash
  # 在 OS 隔离缓存目录构建当前仓库的离线隐性依赖网（0 文件写入你的仓库）
  ambervein-cli neural build --repo .
  # 白盒查看任意源码文件的 <15ms @AV-SLICE v1 上下文切片
  ambervein-cli vein match --repo . --path src/main.rs --explain
  ```
- **新项目冷启动建图（5–10 分钟上手）**：查看中英双语 **[新项目冷启动与建图 4 步指南](./COLD_START_GUIDE.md#简体中文新项目冷启动与建图指南)**（内置可直接复制的 MCP 一键建图 Prompt、纯 CLI 等效命令、人类审校锁定与 Compile-to-IDE 清单）。
- **从源码构建开源核心与 CLI / MCP**：
  ```bash
  # 1. 运行 Rust 测试与 Clippy 零警告检查
  cargo test --workspace --locked
  cargo clippy --workspace --all-targets --locked -- -D warnings

  # 2. 构建发布版 CLI 与极简 8 工具 MCP Server 二进制
  cargo build --release --locked -p ambervein-cli
  ```

## AI 接入（CLI & 极简 8 工具 MCP Server）

桌面端「AI / MCP」页提供通用一键接入 Prompt、标准 MCP JSON 与表单式 Stdio 字段一键复制，对应收口后的 **8 工具极简 MCP 契约**（`project`/`vein`/`guardrail`/`git`/`todo`/`review`/`canvas`/`stage`，实测总体积 **`9,540 B <= 10.5 KB`**、零裸 `object`）；纯 CLI 或无桌面端用户也可直接复用官方双语 **[全局协作规则模板（中 / 英）](./GLOBAL_COLLABORATION_RULES.md#简体中文橙脉-ambervein-全局协作规则模板)** 与 **[MCP 接入实战手册](./MCP_INTEGRATION_COOKBOOK.md)**。手动配置示例如下：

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

按文件 `<15ms` 零扫描匹配 L2 因果脉络与 Day-0 切片（支持 `--hook-stdin` 零 `jq` 跨平台 `PreToolUse` Hook）：

```bash
ambervein-cli vein match <project> --path <file_path> --max-chars 2400
ambervein-cli vein match <project> --hook-stdin --max-chars 2400
```

> **MCP 宿主开销提示**：收口后的 8 工具 MCP Schema 实测仅 **`9,540 字节`**（`<= 10.5 KB`，即使在 Eager 全量宿主上也仅约 ~2.5k Token，较 v1.0 缩减 71%）且无裸 `object`，Lazy 与 Eager 宿主均可轻装直挂；如需零 MCP Schema 模式，也可搭配「编译规则卡 + Hook / `ambervein-cli`」工作流，实测 Token 边界见 [BENCHMARKS.md](./BENCHMARKS.md#61-production-overhead-boundary-global-rules--mcp-host-types)。
