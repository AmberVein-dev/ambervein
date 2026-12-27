# 橙脉 (AmberVein) `v1.0.0`

[English](./README.md) | **简体中文** | [新项目冷启动指南](./COLD_START_GUIDE.md#简体中文新项目冷启动与建图指南) | [全局协作规则模板](./GLOBAL_COLLABORATION_RULES.md#简体中文橙脉-ambervein-全局协作规则模板) | [基准实测报告](./BENCHMARKS.md) | [更新日志](./CHANGELOG.md)

**让人看懂 AI 改了什么，并拦住它别把架构改废 —— 100% 本地离线可视化审校驾驶舱与确定性护栏工作台**

大家都在卷“让 AI 看懂代码”，但 Vibe Coding 真正的失控点是——**人已经看不懂 AI 了**。

AI 两分钟改完 15 个文件、单测全绿，但扁平的 Git Diff 看不出跨层波及面；更常见的是 AI 凭训练惯性“顺手重造轮子”——明明项目里已有打磨好的避障连线算法或公共封装，它仍会随手手搓一条新的 SVG 贝塞尔曲线或裸调底层 API，编译和单测全过，架构却已悄悄撕裂，手写的 `CLAUDE.md` / `.cursor/rules` 过一周便静默腐烂。**橙脉（AmberVein）**把视角翻转回人类掌控：**人类在免费、100% 本地离线的原生桌面驾驶舱里，一眼看懂 AI 动了哪条架构主干、波及多远、踩没踩红线并一键回滚；AI 则通过开源 Rust 核心引擎（`ambervein-core`）与 CLI / 20 工具 MCP 管道（`ambervein-cli`）沿人类锁定的地图精准导航、复用既有引擎并完成机械自检。**

![橙脉 5 幕冷启动演进演示](./docs/assets/cold-start-evolution-zh.gif)

*在第三方开源 Rust 仓库 `sharkdp/fd` 上的 5 幕实机演进：冷启动静态初筛 → 沉淀中文因果脉络 → 2 跳下游影响面聚光灯 → L2 机械触线阻断与单 Hunk 回滚 → 预览授权同步到所有 AI IDE。*

---

## 一眼看懂 AI 的改动，机械拦住越界，牢牢握住主权

### 1. 一眼看懂 AI 动了哪条主干、波及多远
不做动辄上万节点、人眼根本看不过来的自动符号网，而是用 **声明式因果脉络（`CausalVein`）** 提炼 4–8 条人类秒懂的跨层主干（支持 `flow` / `data` / `deps` 多视角切换与 **5 种结构独立视图**：右向逻辑、中心双向、纵轴、横轴、鱼骨图），专门打通单语言语法树看不见的跨端/跨层契约。点开 **「仅看改动」**，画布立即聚光灯锁定本次 Diff 触碰的主干并高亮 **Rust 确定性 1–2 跳下游影响面**；每个节点绑定 `path#symbol`，Rust 零 Token 实时验活，文件或符号消失立即标 `[STALE]`。

![橙脉因果脉络与 2 跳下游影响面聚光灯](./docs/assets/vein-map-spotlight-zh.png)

### 2. 不信 AI 的“安慰剂自评”，用 Rust 零 Token 机械抓包
让 AI 自己总结“我改得没问题”本质上是概率模型自我背书。橙脉采用**反安慰剂双层可信模型**：人类只锁定 5–12 条高沉没成本承重墙红线（`human_locked`），改完代码由 Rust 毫秒级跑完 **L1–L4 四级 Git Diff 审计**（支持工作区、`--staged` 与 `--commit`，全程 0 LLM Token）：
- **L1（Critical，阻断）**：删除锁定锚点文件，或绑定的关键符号消失。
- **L2（High，阻断）**：Diff 新增行（`+`）命中字面量或 `re:<正则>` 禁区模式，页面直接亮红灯、用人话提示**「AI 忘了会出什么事故」**，旁边提供**「回滚此块」**一键精准撤回单 Hunk。
- **L3 / L4（Warning / Info，非阻断审校提示）**：触碰锁定文件本身或跨活跃待办作用域越界（支持绑定 `HEAD`/改动指纹的人工放行），并配套多源无噪音**文档漂移雷达**。

![橙脉 L2 护栏审计机械阻断与单块回滚](./docs/assets/guardrail-audit-l2-zh.png)

### 3. 人类掌握主权，规则预览后透明同步到所有 AI IDE
AI 可以通过 `discover` 初筛候选锚点、起草脉络或挂接非破坏性 `retire` 退役提案，但**永远无权自锁、改写、删除或解锁任何 `human_locked` 护栏与脉络**。人类拍板锁定后，**Compile-to-IDE** 仅将新鲜存活的锁定红线与紧凑 L1 热索引编译到 Cursor `.mdc`（按脉络精确 `globs`）、`CLAUDE.md`、`AGENTS.md`、`GEMINI.md` 或 `.agents/rules/ambervein-guardrails.md` 受控区块——落盘前必须先看完整只读 Diff 预览，默认写入 `.git/info/exclude` 零污染团队仓库。配合看板 **AI 接取中心**（原子 CAS 领单 + 目录占用避让）与只读**图谱时光机**，多 Agent 并行也能井然有序。

![橙脉人类主权与 Compile-to-IDE 落盘前只读预览](./docs/assets/guardrails-ide-sync-zh.png)

---

## 定位边界：为人看懂 AI 而建，而非又一个代码搜索引擎

| 维度 | 自动代码索引 / 全量 AST 图谱类工具 | 橙脉（AmberVein） |
| :--- | :--- | :--- |
| **核心服务对象** | **让 AI 读懂代码** —— 自动扫描全量符号，方便 Agent 检索查询 | **让人看懂并管住 AI** —— 可视化波及面审校 + 机械级改后护栏阻断 |
| **图谱粒度与边界** | 全仓库函数/调用图（节点庞杂，且单语言 AST 看不到跨端协议与业务契约） | 4–8 条人眼可读的跨层因果主干 + 5–12 条 `human_locked` 承重墙红线 |
| **AI 改完代码之后** | 偏只读查询；代码一改索引即过时，需重扫 | Rust 零 Token 实时 `[STALE]` 验活、L1–L4 Diff 抓包、单 Hunk 回滚、文档漂移雷达 |

橙脉刻意不卷全量 AST 函数调用图，也**不替代代码检索或符号索引工具**——后者帮 AI 读得更快，橙脉帮人看懂 AI 改了什么并守住架构底线，两者天然上下游互补。

---

## 四大零外联安全与信任承诺

1. **核心与 MCP 完全开源可审计**：核心引擎（`crates/ambervein-core`）、CLI 与 20 工具 MCP Server（`crates/ambervein-cli`）及 `.ambervein/` 数据格式遵循 **Apache-2.0** 协议，CI 强制校验零第三方网络依赖且零 `std::net` 调用。
2. **桌面端默认 100% 本地离线、零遥测、免登录**：严格收口 Tauri CSP（零公网外域放行）；应用启动时**绝不发起任何外部网络请求**，软件更新仅支持用户手动点击触发，离线或未配置端点时零报错静默降级，可全程断网使用与验证。
3. **明文数据零锁死**：项目元数据独立保存在本地 `ambervein_store.json`，或按需开启项目内 `.ambervein/` 确定性 `BTreeMap` 排序 JSON 随 Git 协作，对被管理工程默认只读扫描，绝不擅自改写原代码文件。
4. **IDE 规则与 Hook 预览授权**：Compile-to-IDE 规则同步默认关闭，开启前提供完整只读预览；仅写入受控托管区块，严格保留用户手写内容并支持一键零残留卸载。

---

## 附带实测红利：导航提效与护栏基准（4 仓库 · 3 语言 · 44 路零污染 A/B + 3 轮冷启动）

橙脉的首要使命是**让人眼看清跨层因果、用确定性护栏拦住 AI 越界与静态规则腐烂**；作为把架构地图整理清楚后的附带实测红利，AI 不必再盲目全局 `grep`，探索轮次与 Token 开销随之显著下降。

我们在自研 Rust + Tauri + React 全栈仓（`AmberVein`）与 3 个第三方开源仓（`honojs/hono` TS、`encode/httpx` Python、`sharkdp/fd` Rust）上，覆盖 **Gemini Neon (High / Medium)** 与 **Flash (`Hydrogen High`)** 完成了 **44 路物理隔离、零污染 A/B 对照**与 **3 轮完整 4 步冷启动建图实测**（全部 **44/44** 通过编译、单测、4 级护栏审计与独立 Golden 盲测，**22/22** Control 对照组 `transcript.jsonl` 审计 0 泄漏；第三方开源三仓的原始 Prompt、编译规则卡与盲测套件已直接公开于 [`benchmarks/phase2_oss/`](./benchmarks/phase2_oss/README.md)）：

| 阶段与范围 | 代码库 | 模型档位 | LLM 轮次 | Fresh Token（均值 / 中位数） | Total Token（均值 / 中位数） | 墙上耗时 |
| :--- | :--- | :--- | :---: | :---: | :---: | :---: |
| **Phase 1（20 路）** | `AmberVein`（Rust + Tauri + React） | **Gemini Neon (High)** | **-27.2%** | **-8.7%** / **-48.0%** | **-28.1%** / **-48.2%** | **-14.9%** |
| **Phase 1（20 路）** | `AmberVein`（Rust + Tauri + React） | **Flash** (`Hydrogen High`) | **-28.3%** | **-31.1%** / **-9.6%** | **-50.4%** / **-27.1%** | **-31.3%** |
| **Phase 2（16 路纯黑盒）** | `encode/httpx` (Py) + `sharkdp/fd` (Rust) | **Gemini Neon (Medium)** | **-27.5%** | **-12.5%** / **-12.1%** | **-19.3%** / **-22.4%** | **-17.2%** |
| **Phase 2（16 路纯黑盒）** | `encode/httpx` (Py) + `sharkdp/fd` (Rust) | **Flash** (`Hydrogen High`) | **-21.3%** | **-11.0%** / **-18.2%** | **-20.4%** / **-34.2%** | **-3.2%**（`fd`: -21.2%） |
| **Phase 2（全量 24 路）** | `hono` (TS) + `httpx` (Py) + `fd` (Rust) | **Neon-Med / Flash** | **-21.7% / -15.4%** | **-8.8% / -5.0%** | **-16.5% / -13.0%**（中位数 -26.4% / -22.7%） | **-12.9% / -1.5%** |

- **跨档位表现**：在 Phase 1 独立 Golden 盲测 100% 打平的前提下，轻量 **Flash + AmberVein** 在总 Token（均值 **-13.9%** / 中位数 **-29.3%**）、Fresh Token（均值 **-16.0%** / 中位数 **-34.8%**）与耗时（**-32.6%**）三项优于裸跑 **Neon-High**。
- **冷启动成本与回本周期**：TS / Python / Rust 三仓核心 AI 建图均值仅 **~2.4 分钟 / 87.8k Fresh / 579.8k Total Tokens**（含人类可视化画布的完整 4 步 SOP 均值 **826.2k**，**0 STALE / 0 误报**），在纯黑盒任务上 **Neon-Med 约 2.5 次任务回本、Flash 约 1 次（0.9）即回本**。
- **保守下界说明**：为彻底杜绝同批并发 Control 组被 Hook 污染，实验刻意禁用了 IDE 生命周期 Hook，Treatment 组每次需显式手调 1–3 次 `ambervein-cli`（均已全额计入轮次、耗时与 Token）；在真实开启原生 Hook 的环境中实际净收益更优。
- 完整 44 路原始明细、负对照（`T4` 单点微改与路径提示 `hono T1` 开销分析）、单次波动与 6 路早期排坑记录详见 **[BENCHMARKS.md](./BENCHMARKS.md)**。

---

## Open Core 授权边界

- **开源核心层（Apache-2.0）**：`crates/ambervein-core`、`crates/ambervein-cli`（全平台 CLI 与 20 工具 MCP Server，支持 **Windows / macOS / Linux**）及 `.ambervein/` 协同数据规范。
- **桌面客户端（暂时闭源，免费分发）**：原生桌面工作台，`v1.0.0` 首发提供 **Windows（`x86_64` NSIS / MSI）** 预编译安装包及 `SHA256SUMS.txt` 校验文件（macOS 桌面端将在完成实机验收与 Apple 公证后推出）。

## 快速开始与源码构建

- **桌面端与预编译 CLI（推荐）**：从 GitHub Releases 下载 **Windows** 桌面安装包（`.exe` / `.msi`）或全平台独立 `ambervein-cli` 归档（**Windows / macOS / Linux**），并核对 `SHA256SUMS.txt`。
- **新项目冷启动建图（5–10 分钟上手）**：查看中英双语 **[新项目冷启动与建图 4 步指南](./COLD_START_GUIDE.md#简体中文新项目冷启动与建图指南)**（内置可直接复制的 MCP 一键建图 Prompt、纯 CLI 等效命令、人类审校锁定与 Compile-to-IDE 清单）。
- **从源码构建开源核心与 CLI / MCP**：
  ```bash
  # 1. 运行 Rust 测试与 Clippy 零警告检查
  cargo test --workspace --locked
  cargo clippy --workspace --all-targets --locked -- -D warnings

  # 2. 构建发布版 CLI 与 20 工具 MCP Server 二进制
  cargo build --release --locked -p ambervein-cli
  ```

## AI 接入（CLI & 20 工具 MCP Server）

桌面端「MCP 接入」页提供通用一键接入 Prompt、标准 MCP JSON 与表单式 Stdio 字段一键复制；纯 CLI 或无桌面端用户也可直接复用官方双语 **[全局协作规则模板（中 / 英）](./GLOBAL_COLLABORATION_RULES.md#简体中文橙脉-ambervein-全局协作规则模板)**。手动配置示例如下：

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

按文件零扫描匹配 L2 因果脉络（支持 `--hook-stdin` 零 `jq` 跨平台 `PreToolUse` Hook）：

```bash
ambervein-cli vein match <project> --path <file_path> --max-chars 2400
ambervein-cli vein match <project> --hook-stdin --max-chars 2400
```

> **MCP 宿主开销提示**：支持 Lazy / 按需延迟加载的宿主可直接全量挂载 20 工具 MCP；Eager 全量注入型宿主建议开启按需加载，或采用「规则卡 + Hook / `ambervein-cli`」零 MCP Schema 方案，实测 Token 边界见 [BENCHMARKS.md](./BENCHMARKS.md#51-production-overhead-boundary-global-rules--mcp-host-types)。
