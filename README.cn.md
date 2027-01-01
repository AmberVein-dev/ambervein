# 橙脉 (AmberVein) `v1.1.0`

[English](./README.md) | **简体中文** | [新项目冷启动指南](./COLD_START_GUIDE.md#简体中文新项目冷启动与建图指南) | [全局协作规则模板](./GLOBAL_COLLABORATION_RULES.md#简体中文橙脉-ambervein-全局协作规则模板) | [MCP 接入实战手册](./MCP_INTEGRATION_COOKBOOK.md) | [基准实测报告（116 路）](./BENCHMARKS.md) | [安全与零外联透明清单](./SECURITY.md#简体中文安全策略与零外联透明清单) | [更新日志](./CHANGELOG.md)

**让人看懂 AI 改了什么，并拦住它别把架构改废 —— 100% 本地离线可视化审校驾驶舱与确定性护栏工作台**

大家都在卷“让 AI 看懂代码”，但 Vibe Coding 真正的失控点是——**人已经看不懂 AI 了**。

AI 两分钟改完 15 个文件、单测全绿，但扁平的 Git Diff 看不出跨层波及面；更常见的是 AI 凭训练惯性“顺手重造轮子”——明明项目里已有打磨好的避障连线算法或公共封装，它仍会随手手搓一条新的 SVG 贝塞尔曲线或裸调底层 API，编译和单测全过，架构却已悄悄撕裂，手写的 `CLAUDE.md` / `.cursor/rules` 过一周便静默腐烂。**橙脉（AmberVein `v1.1.0`）**把视角翻转回人类掌控：**Day-0 即用，把经典的静态依赖与 Git 行为挖掘做成 `<15ms`、零配置、实测净省约 18% Token 的 Agent-Native 零门槛入口；在免费、100% 本地离线的原生桌面端用三大白盒驾驶舱窗口一眼看懂 AI 改了啥、脑子里装了啥、交差靠不靠谱；全仓统一为唯一一把 `human_locked` 架构保护锁，并经由 Apache-2.0 开源 Rust 核心引擎（`ambervein-core`）与极简 8 工具 MCP / CLI（`ambervein-cli`，实测 `9,540 B <= 10.5 KB`）完成机械级 L1/L2 守门。**

![橙脉 5 幕冷启动演进演示](./docs/assets/cold-start-evolution-zh.gif)

*在第三方开源 Rust 仓库 `sharkdp/fd` 上的 5 幕实机演进：冷启动静态初筛 → 沉淀中文因果脉络 → 2 跳下游影响面聚光灯 → L2 机械触线阻断与单 Hunk 回滚 → 预览授权同步到所有 AI IDE。*

---

## 一眼看懂 AI 的改动，机械拦住越界，牢牢握住主权

### 1. 三大「让人看懂 AI」白盒主窗口 × 功能链路双模式
- **看懂「AI 刚改了啥」（`AiChangeStoryBanner`）**：在活地图上把扁平 Git Diff 实时翻译成大白话功能链路，对高扇入公共入口诚实折叠、绝不误吓用户。
- **看懂「AI 脑子里装了啥」（按 `X` 键 · AI X-Ray）**：平时 0 干扰，按 `X` 立刻摊开 AI 看到的 1–2 跳静态引用、Git 共改契约与 90 天返工热区（与 CLI/MCP 字节级一致的 `slice_hash`），支持 `auto | flow | data | deps | risk` 五胶片切换与未保护文件一键起草护栏。
- **看懂「AI 交差靠不靠谱」（`AiHandoffBriefCard`）**：在提交/存档页一站式汇集 L1/L2 机械红绿灯、撞线 1 秒三档闭环与可折叠文档/未纳管模块提醒。
- **功能链路双模式（概览 × 工程）**：默认**概览模式**按用户可见功能把 3–6 条主干凝练为 4–6 步大白话（支持 `logic` / `bilateral` / `vertical_axis` / `horizontal_axis` / `fishbone` 5 种布局），自动折叠内部辅助文件；一键切**工程模式**即可看齐 `path#symbol` 验真率与零 Token BACE-Lite `[DRIFT?]` 语义漂移提示。

![橙脉因果脉络与 2 跳下游影响面聚光灯](./docs/assets/vein-map-spotlight-zh.png)

### 2. 不信 AI 的“安慰剂自评”，用 Rust 零 Token 机械抓包
让 AI 自己总结“我改得没问题”本质上是概率模型自我背书。橙脉采用**反安慰剂双层可信模型**：全软件收口为唯一一把保护锁——人类只锁定 5–12 条高沉没成本承重墙红线（`human_locked`，未保护探索区鼓励 AI 大胆重构、不叠补丁），改完代码由 Rust 毫秒级跑完 **L1–L4 四级 Git Diff 审计**（支持工作区、`--staged` 与 `--commit`，全程 0 LLM Token）：
- **L1（Critical，阻断）**：删除锁定锚点文件，或绑定的关键符号消失（由剥离注释与字符串的 `source_lex.rs` 验真，封堵 Git 改名与注释假存活绕过）。
- **L2（High，阻断）**：Diff 新增行（含相邻 2 行换行防绕过扫描）命中字面量或 `re:<正则>` 禁区模式，页面直接亮红灯、用人话提示**「AI 忘了会出什么事故」**，支持**单 Hunk 一键撤回**或 **1 秒三档安全闭环**。
- **L3 / L4（Warning / Info，非阻断审校提示）**：触碰锁定文件本身或跨活跃待办作用域越界（支持绑定 `HEAD+diff` 本地指纹放行），并配套确定性**文档漂移雷达**与未纳管核心模块提醒。

![橙脉 L2 护栏审计机械阻断与单块回滚](./docs/assets/guardrail-audit-l2-zh.png)

### 3. 人类掌握主权，规则预览后透明同步到所有 AI IDE
AI 可以通过 `discover` 初筛候选锚点、起草脉络或调用 `guardrail(action="propose", supersedes=[...])` 将探索毕业草案递交进 **护栏审校 Focus Deck**，但**永远无权自锁、改写、删除或解锁任何 `human_locked` 架构护栏**（由编译期 `HumanApprovalSeal` 与 `ChangeActor::Agent` 强制隔离）。人类拍板锁定后，**Compile-to-IDE** 仅将新鲜存活的锁定红线与紧凑 L1 热索引编译到 Cursor `.mdc`（按脉络精确 `globs`）、`CLAUDE.md`、`AGENTS.md`、`GEMINI.md` 或 `.agents/rules/ambervein-guardrails.md` 受控区块——落盘前必须先看完整只读 Diff 预览，默认写入 `.git/info/exclude` 零污染团队仓库。配合看板 **AI 接取中心**（原子 CAS 领单 + `occupied_paths` 路径撞车筛选）与只读**图谱时光机**，多 Agent 并行也能井然有序。

![橙脉人类主权与 Compile-to-IDE 落盘前只读预览](./docs/assets/guardrails-ide-sync-zh.png)

---

## 定位边界：为人看懂 AI 而建，而非又一个代码搜索引擎

| 维度 | 自动代码索引 / 全量 AST 图谱类工具 | 橙脉（AmberVein `v1.1.0`） |
| :--- | :--- | :--- |
| **核心服务对象** | **让 AI 读懂代码** —— 自动扫描全量符号，方便 Agent 检索查询 | **让人看懂并管住 AI** —— Day-0 零门槛上下文入口 + 白盒审校驾驶舱 + 机械级改后护栏阻断 |
| **图谱粒度与边界** | 全仓库函数/调用图（节点庞杂，且单语言 AST 看不到跨端协议与业务契约） | `<15ms` 零配置静态依赖 + Git 共改离线网（不引 Tree-sitter/图库/本地小模型），通往 3–6 条人话功能主干 + 5–12 条 `human_locked` 红线 |
| **AI 改完代码之后** | 偏只读查询；代码一改索引即过时，需重扫 | Rust 零 Token `[STALE]` / `[DRIFT?]` 验活、L1–L4 Diff 抓包、单 Hunk 回滚、文档漂移雷达 |

橙脉刻意不卷全量 AST 函数调用图、图数据库或本地小模型，也**不替代代码检索或符号索引工具**——后者帮 AI 读得更快，橙脉将经典的静态依赖 + Git 行为挖掘做到 `<15ms`、零配置、实测净省约 18% Token 的 Agent-Native 零门槛入口，通往人类护栏与白盒驾驶舱。

---

## 四大零外联安全与信任承诺

桌面端逐字 CSP 策略、权限面与产物哈希核验命令详见 **[安全策略与零外联透明清单（SECURITY.md）](./SECURITY.md#简体中文安全策略与零外联透明清单)**。

1. **核心与 MCP 完全开源可审计**：核心引擎（`crates/ambervein-core`）、CLI 与极简 8 工具 MCP Server（`crates/ambervein-cli`）及 `.ambervein/` Schema v3 数据格式遵循 **Apache-2.0** 协议，CI 强制校验零第三方网络依赖且零 `std::net` 调用。
2. **桌面端默认 100% 本地离线、零遥测、免登录**：严格收口 Tauri CSP（零公网外域放行）；应用启动时**绝不发起任何外部网络请求**，软件更新默认关闭端点（`updater.endpoints: []`）且仅支持用户手动点击触发，离线或未配置时零报错静默降级。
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

- **桌面端与预编译 CLI（推荐）**：从 GitHub Releases 下载 **Windows** 桌面安装包（`.exe` / `.msi`）或全平台独立 `ambervein-cli` 归档（**Windows / macOS / Linux**），并按 [SECURITY.md](./SECURITY.md#简体中文安全策略与零外联透明清单) 核对 `SHA256SUMS.txt`。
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
