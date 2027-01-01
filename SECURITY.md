# Security Policy & Zero-Egress Transparency Manifest (`v1.1.0`)

**English** | [简体中文](#简体中文安全策略与零外联透明清单) | [README](./README.md) | [Changelog](./CHANGELOG.md)

AmberVein is engineered as a **100% local-first, zero-telemetry, no-login** architecture governance workbench. This document publishes the exact security boundaries, verbatim Desktop Content Security Policy (CSP), zero-egress CI gates, AI-vs-Human trust model, and release verification instructions.

---

## 1. Desktop CSP & Local-Only Origin Manifest (Verbatim)

The following `app.security.csp` is compiled verbatim into `crates/ambervein-app/tauri.conf.json` and continuously verified by `scripts/release-preflight.mjs` (Gate 1 fails immediately if any public external domain is introduced):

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
| `'self'` | Packaged local frontend bundle | Serves compiled desktop UI assets from `web/dist` embedded inside the binary |
| `ipc:` / `http://ipc.localhost` | Tauri v2 IPC bridge | Local frontend ↔ Rust desktop backend command channel |
| `http(s)://ambervein.localhost` / `ambervein:` | Tauri custom local asset protocol | Read-only local preview of repository images, media, and documents (validated via `validate_rel_path` + `resolve_node_path`) |
| `http://127.0.0.1:*` / `http://localhost:*` | Loopback only | Local development/HTTP preview server (never reachable off-machine) |
| **Public Internet Domains** | **None (`0`)** | **Zero external domains allowed by CSP** |

### Minimal Tauri Capabilities & Zero-Startup-Network Updater

- **Minimal Window Capability** (`crates/ambervein-app/capabilities/default.json`): grants only `core:default` to the `main` window — no unrestricted shell or arbitrary HTTP fetch permissions.
- **Zero Telemetry, No Login, Zero Startup Outbound Requests**: AmberVein never phones home, never collects analytics/telemetry, and never requires an account.
- **Manual-Only Updater** (`crates/ambervein-app/tauri.conf.json` & `crates/ambervein-app/src/updater.rs`):
  - Default release builds ship with `"createUpdaterArtifacts": false`, `"endpoints": []`, and `"pubkey": ""` — clicking "Check for Updates" degrades cleanly offline without making any network request.
  - Even when updater endpoints are configured at build time, update checks run **only** on explicit user click, reject non-HTTPS URLs in release builds, and disable ambient runtime environment variable overrides in release mode (`cfg!(debug_assertions)` only) to prevent endpoint or signing-key hijacking.

---

## 2. Open-Core Zero-Network Gate & Storage Isolation

1. **CI-Enforced Zero Network Crates & Zero `std::net`** (`scripts/release-preflight.mjs` Gate 4):
   - Transitive dependency audit across `crates/ambervein-core` and `crates/ambervein-cli` (Apache-2.0 Open Core) blocks all HTTP/TLS/async-socket crates (`reqwest`, `hyper`, `ureq`, `tokio`, `socket2`, `mio`, `curl`, `axum`, `tonic`, `rustls`, `native-tls`, `quinn`, etc.).
   - Comment- and string-stripped Rust source scanning verifies zero references to `std::net`, `TcpStream`, `UdpSocket`, or Unix sockets across both open-core crates (including `build.rs`).
2. **Controlled Git Subprocess Gateway (`crates/ambervein-core/src/git_ops.rs`)**:
   - All Git invocations pass through `make_git_readonly_cmd` with `GIT_OPTIONAL_LOCKS=0`, `env_remove("GIT_EXTERNAL_DIFF")`, bounded channel timeouts, Windows `CREATE_NO_WINDOW`, and `-z` NUL-delimited path parsing. Raw `Command::new("git")` outside `git_ops.rs` is blocked by an L2 guardrail (`gr-f8136510`).
3. **OS-Isolated Runtime State & Derived Caches (`crates/ambervein-core/src/runtime_paths.rs`)**:
   - Derived offline Agent Context Graph caches (`neural/hist-*`, `neural/wt-*`, `seen/`, `hooks/`) live strictly under the OS cache directory (`runtime_cache_dir()`) and never pollute your managed repository's `.ambervein/` directory or source tree.
   - Managed repositories are scanned **read-only** by default; Compile-to-IDE sync is opt-in, shows a full read-only Diff preview before writing, edits only managed comment blocks, and defaults to `.git/info/exclude` (`local_exclude`).

---

## 3. AI-vs-Human Trust Boundary

- **MCP Channel = Untrusted AI Surface (`ChangeActor::Agent`)**:
  - The 8-tool stdio MCP server (`ambervein-cli mcp`) cannot construct the compile-time `HumanApprovalSeal` and never exposes `lock`, `unlock`, `approve`, `apply_ide_sync`, or Git write/revert actions.
  - AI agents can draft veins, run read-only `discover`/`audit`, or queue guardrail replacement proposals (`guardrail(action="propose")`) into `guardrail_inbox.json` — **they can never lock, edit, delete, or downgrade any `human_locked` Architecture Guardrail**.
- **Human Sovereign Surface (`ambervein-cli` / Desktop App)**:
  - Locking guardrails, approving proposals, resolving L1/L2 collisions, reverting hunks, and syncing IDE rules are strictly human-initiated local actions.
  - Final non-bypassable enforcement rests on deterministic local Git diff auditing (`ambervein-cli guardrail audit --staged --fail-on high` in `pre-commit` / CI).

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

**橙脉（AmberVein）** 坚持 **100% 本地优先、零遥测、免登录** 的安全架构。本文档完整公开桌面端逐字 CSP 策略、零外联 CI 门禁、AI 与人类双面信任边界以及发版产物校验方式。

## 1. 桌面端 CSP 与零公网外域承诺（逐字公开）

`crates/ambervein-app/tauri.conf.json` 内置的 `app.security.csp` 全文如下，且受 `scripts/release-preflight.mjs` 门禁 1 持续校验（一旦混入任何公网域名立即阻断构建）：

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

- **公网外域数量：`0`** —— 仅放行本地内置前端（`'self'`）、Tauri IPC 通道、本地受控资产协议（`ambervein:` / `ambervein.localhost`）与本机回环地址（`127.0.0.1` / `localhost`）。
- **最小权限声明**：`crates/ambervein-app/capabilities/default.json` 仅授予 `main` 窗口 `core:default`。
- **零启动外联与纯手动更新**：默认发版配置为 `endpoints: []`、`createUpdaterArtifacts: false`，启动时绝不发起任何外部请求；更新检查仅在用户主动点击时触发，且 Release 构建强制禁用环境变量劫持更新端点/公钥。

## 2. 开源核心零网络门禁与存储物理隔离

- **CI 强制零网络 Crate 与零 `std::net`**：`ambervein-core` 与 `ambervein-cli`（Apache-2.0）在 `release-preflight.mjs` 门禁 4 中禁止任何网络依赖库（`reqwest`/`hyper`/`tokio`/`socket2`/`rustls` 等）及任何源码级 `std::net` 调用。
- **受控 Git 通道**：全部 Git 子进程统一收口于 `git_ops.rs`（`GIT_OPTIONAL_LOCKS=0`、禁用 `GIT_EXTERNAL_DIFF`、防黑框、超时与 `-z` 路径安全解析），受 L2 护栏 `gr-f8136510` 机械守护。
- **仓外缓存隔离**：离线隐性依赖网与 Hook 会话去重缓存全部落盘 OS 隔离缓存目录（`runtime_cache_dir()`），绝不向被管理项目的 `.ambervein/` 或源码目录写入运行态垃圾。

## 3. AI 与人类信任边界

- **MCP 通道 = 不可信 AI 面（`ChangeActor::Agent`）**：8 工具 MCP 无法构造编译期 `HumanApprovalSeal`，永不暴露 `lock` / `unlock` / `approve` / `apply_ide_sync` / Git 回滚接口；AI 只能起草或通过 `guardrail(action="propose")` 提交待审提案，**永远无权锁定、修改、删除或降级任何 `human_locked` 架构护栏**。
- **本机可信面（`ambervein-cli` / 桌面端）**：锁定护栏、审批提案、三档撞线修复、单 Hunk 回滚与 IDE 规则落盘均由人类显式触发；终极防绕过信任根锚定于事后 Git Diff 确定性审计（`pre-commit` / CI）。

## 4. 发版产物校验与漏洞私密上报

- 下载 Release 安装包或 CLI 归档后，请对照同版本 `SHA256SUMS.txt` 核验 SHA-256 哈希（Windows PowerShell：`Get-FileHash <文件> -Algorithm SHA256`；macOS：`shasum -a 256 -c SHA256SUMS.txt --ignore-missing`；Linux：`sha256sum -c SHA256SUMS.txt --ignore-missing`）。
- 如发现路径越界、命令注入、护栏绕过或安全边界问题，请勿在公开 Issue 披露，请通过 GitHub 私密安全公告通道提交：https://github.com/AmberVein-dev/ambervein/security/advisories/new
