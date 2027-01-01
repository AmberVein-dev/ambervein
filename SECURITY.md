# Security Policy & Zero-Egress Transparency Manifest (`v1.1.0`)

**English** | [简体中文](#简体中文安全策略与零外联透明清单) | [README](./README.md) | [Changelog](./CHANGELOG.md)

AmberVein is engineered as a **100% local-first, zero-telemetry, no-login** architecture governance workbench. To keep every claim verifiable, this document separates **what can be audited directly in this public open-source repository** from **declarations that apply to the currently closed-source Desktop distribution**.

---

## 1. Publicly Auditable Open-Core Guarantees (Apache-2.0)

Everything in this section applies to `crates/ambervein-core` and `crates/ambervein-cli` in this public repository and can be verified directly by reading the source and running CI:

1. **Public CI-Enforced Zero Network Dependencies & Zero `std::net`** ([`.github/workflows/ci.yml`](./.github/workflows/ci.yml) — `Verify zero network dependencies & license hygiene`):
   - Public GitHub Actions CI runs `cargo tree --workspace --locked` on every push/PR and fails if network crates (`reqwest`, `ureq`, `hyper`, `tokio`, `curl`) enter either open-core crate.
   - Public CI scans `crates/` and fails on any `std::net`, `TcpStream`, `TcpListener`, `UdpSocket`, or `ToSocketAddrs` reference.
   - Public CI audits all third-party crates via `cargo metadata --locked` to enforce permissive open-source license hygiene (`MIT`, `Apache-2.0`, `BSD`, `ISC`, `Zlib`, `0BSD`, `Unlicense`).
   - You can reproduce all checks locally with `cargo test --workspace --locked` and `cargo tree --workspace --locked`.
2. **Controlled Git Subprocess Gateway (`crates/ambervein-core/src/git_ops.rs` & `git_ops/cmd.rs`)**:
   - All Git invocations pass through `make_git_cmd` / `run_git_bounded` without a shell, enforcing `-c core.fsmonitor=false`, `--literal-pathspecs`, `GIT_TERMINAL_PROMPT=0`, `GIT_OPTIONAL_LOCKS=0` (read-only paths), `env_remove("GIT_EXTERNAL_DIFF")`, Windows `CREATE_NO_WINDOW`, 10-second timeout, 4 MiB stdout cap, 128 KiB stderr cap, and `-z` NUL-delimited path parsing.
3. **OS-Isolated Runtime State & Derived Caches (`crates/ambervein-core/src/runtime_paths.rs`)**:
   - Derived offline Agent Context Graph caches (`neural/hist-*`, `neural/wt-*`, `seen/`, `hooks/`) live strictly under the OS cache directory (`runtime_cache_dir()`, overridable via `AMBERVEIN_CACHE_DIR`) and never pollute your managed repository's `.ambervein/` directory or source tree.
   - Managed repositories are scanned **read-only** by default; Compile-to-IDE sync is opt-in, shows a full read-only Diff preview before writing, edits only managed comment blocks, and defaults to `.git/info/exclude` (`local_exclude`).

---

## 2. AI-vs-Human Trust Boundary (Compile-Time Enforced in Open Core)

- **MCP Channel = Untrusted AI Surface (`ChangeActor::Agent`)**:
  - The 8-tool stdio MCP server (`ambervein-cli mcp`, defined in `crates/ambervein-cli/src/mcp/`) cannot construct the compile-time `HumanApprovalSeal` and never exposes `lock`, `unlock`, `approve`, `apply_ide_sync`, or Git write/revert actions.
  - AI agents can draft veins, run read-only `discover`/`audit`, or queue guardrail replacement proposals (`guardrail(action="propose")`) into `guardrail_inbox.json` — **they can never lock, edit, delete, or downgrade any `human_locked` Architecture Guardrail**.
- **Human Sovereign Surface (`ambervein-cli` / Desktop App)**:
  - Locking guardrails, approving proposals, resolving L1/L2 collisions, reverting hunks, and syncing IDE rules are strictly human-initiated local actions.
  - Final non-bypassable enforcement rests on deterministic local Git diff auditing (`ambervein-cli guardrail audit --staged --fail-on high` in `pre-commit` / CI).

---

## 3. Desktop Workbench Declarations (Closed-Source Binary Distribution)

> **Transparency Note**: The native Tauri v2 Desktop Workbench (`AmberVein_1.1.0_x64-setup.exe` / `.msi`) is currently built from a separate private repository and distributed free of charge as **unsigned** Windows x86_64 installers. Because the desktop shell and frontend source are not in this public repository, **the CSP and capability declarations below cannot be verified by reading this repository alone**. Security-sensitive users can either (a) use only the 100% open-source `ambervein-core` + `ambervein-cli` (built from source or verified via `SHA256SUMS.txt`), or (b) independently verify desktop offline behavior via local OS firewall rules / packet capture.

The desktop build declares the following verbatim Tauri `app.security.csp` (checked by private release preflight gates before packaging):

```text
default-src 'self';
script-src 'self' 'unsafe-inline';
style-src 'self' 'unsafe-inline';
img-src 'self' data: blob: http://ambervein.localhost https://ambervein.localhost ambervein:;
media-src 'self' data: blob: http://ambervein.localhost https://ambervein.localhost ambervein:;
frame-src 'self' data: blob: http://ambervein.localhost https://ambervein.localhost ambervein:;
connect-src 'self' ipc: http://ipc.localhost http://127.0.0.1:* http://localhost:*;
font-src 'self' data:;
```

| Origin / Scheme | Scope | Purpose |
| :--- | :--- | :--- |
| `'self'` | Packaged local frontend bundle | Serves compiled desktop UI assets embedded inside the binary (`'unsafe-inline'` is currently kept for Vite/Tauri bootstrap and inline styles) |
| `ipc:` / `http://ipc.localhost` | Tauri v2 IPC bridge | Local frontend ↔ Rust desktop backend command channel |
| `http(s)://ambervein.localhost` / `ambervein:` | Tauri custom local asset protocol | Read-only local preview of repository images, media, and documents (validated via open-core `validate_rel_path` + `resolve_node_path`) |
| `http://127.0.0.1:*` / `http://localhost:*` | Loopback only | Local development/HTTP preview server (loopback only, never reachable off-machine) |
| **Public Internet Domains** | **None (`0`)** | **Zero external domains allowed by CSP** |

- **Minimal Window Capability**: The `main` window grants only `core:default` — no unrestricted shell or arbitrary HTTP fetch plugin permissions.
- **Zero Telemetry, No Login, Manual-Only Updater**: Default release builds ship with `"createUpdaterArtifacts": false`, `"endpoints": []`, and `"pubkey": ""` — zero startup outbound requests, and clicking "Check for Updates" degrades cleanly offline.
- **Code Signing Status**: `v1.1.0` Windows installers are **not yet Authenticode-signed** (Windows SmartScreen may display an "Unknown publisher" prompt). Always verify `SHA256SUMS.txt` before running any installer.

---

## 4. Verifying Release Artifacts (`SHA256SUMS.txt`)

Every GitHub Release ships with `SHA256SUMS.txt`. Verify your download before running it:

```powershell
# Windows PowerShell
Get-FileHash .\AmberVein_1.1.0_x64-setup.exe -Algorithm SHA256
# Compare the printed Hash against the matching entry in SHA256SUMS.txt
```

```bash
# macOS
shasum -a 256 -c SHA256SUMS.txt --ignore-missing

# Linux
sha256sum -c SHA256SUMS.txt --ignore-missing
```

---

## 5. Reporting a Security Vulnerability

Please **do not** open public GitHub issues for suspected security vulnerabilities (such as path traversal, command injection, guardrail bypass, or CSP escape). Instead, submit a private report via GitHub Security Advisories:

- **Private Advisory**: https://github.com/AmberVein-dev/ambervein/security/advisories/new
- **Supported Versions**: `1.1.x` (active), `1.0.x` (security fixes via upgrade to `1.1.x`).

---
---

# 简体中文：安全策略与零外联透明清单

[English](#security-policy--zero-egress-transparency-manifest-v110) | **简体中文** | [中文 README](./README.cn.md) | [更新日志](./CHANGELOG.md)

**橙脉（AmberVein）** 坚持 **100% 本地优先、零遥测、免登录** 的安全架构。为确保每一项承诺都可核验，本文档明确区分**可在当前公开开源仓库直接审计的保证**与**当前闭源桌面端构建的声明**。

## 1. 公开仓可直接审计的开源核心保证（Apache-2.0）

本节适用于当前公开仓库中的 `crates/ambervein-core` 与 `crates/ambervein-cli`，任何人均可直接阅读源码或查看公开 CI 运行记录进行独立核验：

- **公开 CI 强制零网络依赖与零 `std::net`**（见 [`.github/workflows/ci.yml`](./.github/workflows/ci.yml) 的 `Verify zero network dependencies & license hygiene` 步骤）：
  - 每次提交均通过 `cargo tree --workspace --locked` 检查，禁止 `reqwest`/`ureq`/`hyper`/`tokio`/`curl` 等网络库进入开源核心。
  - 扫描 `crates/` 源码，禁止出现 `std::net`、`TcpStream`、`TcpListener`、`UdpSocket`、`ToSocketAddrs` 调用。
  - 通过 `cargo metadata --locked` 校验全部第三方依赖均为宽松开源许可证。
- **受控 Git 通道**（`crates/ambervein-core/src/git_ops.rs` 与 `git_ops/cmd.rs`）：全部 Git 子进程均无 Shell 直接拉起，强制 `-c core.fsmonitor=false`、`--literal-pathspecs`、`GIT_TERMINAL_PROMPT=0`、禁用 `GIT_EXTERNAL_DIFF`、10 秒超时、4 MiB 输出上限与 `-z` 路径安全解析。
- **仓外缓存隔离**（`crates/ambervein-core/src/runtime_paths.rs`）：离线隐性依赖网与 Hook 会话去重缓存全部落盘 OS 隔离缓存目录（`runtime_cache_dir()`，支持 `AMBERVEIN_CACHE_DIR` 覆盖），绝不污染被管理仓库的 `.ambervein/` 或源码目录。

## 2. AI 与人类信任边界（开源核心编译期强制）

- **MCP 通道 = 不可信 AI 面（`ChangeActor::Agent`）**：8 工具 MCP 无法构造编译期 `HumanApprovalSeal`，永不暴露 `lock` / `unlock` / `approve` / `apply_ide_sync` / Git 回滚接口；AI 只能起草或通过 `guardrail(action="propose")` 提交待审提案，**永远无权锁定、修改、删除或降级任何 `human_locked` 架构护栏**。
- **本机可信面（`ambervein-cli` / 桌面端）**：锁定护栏、审批提案、三档撞线修复、单 Hunk 回滚与 IDE 规则落盘均由人类显式触发；终极防绕过信任根锚定于事后 Git Diff 确定性审计（`pre-commit` / CI）。

## 3. 桌面端构建声明（当前闭源分发）

> **透明边界说明**：原生 Tauri v2 桌面端（`AmberVein_1.1.0_x64-setup.exe` / `.msi`）目前在独立私有仓库构建并以**未进行 Authenticode 代码签名**的 Windows x86_64 安装包免费分发。由于桌面外壳与前端源码不在本公开仓库内，**以下 CSP 与权限声明无法仅凭本仓库源码直接核对**。对安全审计要求极高的用户，可仅使用 100% 开源可自编译的 `ambervein-core` + `ambervein-cli`，或通过本机防火墙/抓包独立验证桌面端零外联行为。

桌面端私有构建内置如下逐字 `app.security.csp`（打包前由私有发布预检脚本校验零公网外域）：

```text
default-src 'self';
script-src 'self' 'unsafe-inline';
style-src 'self' 'unsafe-inline';
img-src 'self' data: blob: http://ambervein.localhost https://ambervein.localhost ambervein:;
media-src 'self' data: blob: http://ambervein.localhost https://ambervein.localhost ambervein:;
frame-src 'self' data: blob: http://ambervein.localhost https://ambervein.localhost ambervein:;
connect-src 'self' ipc: http://ipc.localhost http://127.0.0.1:* http://localhost:*;
font-src 'self' data:;
```

- **公网外域数量：`0`** —— 仅放行本地内置前端（`'self'`；`'unsafe-inline'` 目前用于本地打包启动与样式）、Tauri IPC 通道、本地受控资产协议（`ambervein:` / `ambervein.localhost`）与本机回环地址（`127.0.0.1` / `localhost`）。
- **最小权限与纯手动更新**：主窗口仅授予 `core:default`；默认发版配置为 `endpoints: []`、`createUpdaterArtifacts: false`，启动时绝不发起外部请求。
- **代码签名现状**：`v1.1.0` Windows 安装包暂未进行商业代码签名（SmartScreen 可能提示未知发布者），运行前请先对照 `SHA256SUMS.txt` 核验哈希。

## 4. 发版产物校验与漏洞私密上报

- 下载 Release 安装包或 CLI 归档后，请对照同版本 `SHA256SUMS.txt` 核验 SHA-256 哈希（Windows PowerShell：`Get-FileHash <文件> -Algorithm SHA256`；macOS：`shasum -a 256 -c SHA256SUMS.txt --ignore-missing`；Linux：`sha256sum -c SHA256SUMS.txt --ignore-missing`）。
- 如发现路径越界、命令注入、护栏绕过或安全边界问题，请勿在公开 Issue 披露，请通过 GitHub 私密安全公告通道提交：https://github.com/AmberVein-dev/ambervein/security/advisories/new
