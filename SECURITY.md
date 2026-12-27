# Security Policy

AmberVein inspects local repositories, parses Git diffs and document previews, compiles IDE rule files on opt-in, and executes over local stdio MCP. Because developers often open untrusted third-party repositories, we treat local isolation and defense-in-depth as first-class engineering requirements.

## 1. Supported Versions

| Version | Supported | Notes |
| :--- | :---: | :--- |
| `1.0.x` | Yes | Active security fixes for both Open Core (`ambervein-core` / `ambervein-cli`) and Desktop releases |
| `< 1.0.0` | No | Pre-release / internal snapshots |

## 2. Security Architecture & Trust Guarantees

1. **Zero Network Egress (Open Core)**: `ambervein-core` and `ambervein-cli` contain zero network dependencies and never initiate outbound connections.
2. **Offline-by-Default Desktop App**: The currently closed-source desktop app ships with a strict local-only Content Security Policy (zero public outbound domains), zero telemetry, and no account login. Update checks are strictly manual and degrade silently when offline.
3. **Machine-Local Opt-In IDE Sync**: Compiling rules to Cursor, `CLAUDE.md`, `AGENTS.md`, `GEMINI.md`, or `.agents/rules/` is opt-in, provides read-only previews before writing managed blocks, and treats `ide_sync.enabled` as strictly machine-local (never inherited from `.ambervein/guardrails.json` on clone or `git pull`).
4. **Human Sovereignty**: AI tools exposed via MCP cannot self-lock, modify, delete, or unlock `human_locked` guardrails or `human_locked` causal veins; locking requires explicit human action via the Desktop UI or CLI.
5. **Controlled Subprocess & Path Boundaries**: Git execution avoids shell interpolation, enforces timeouts and output caps, and isolates paths inside the registered project root (blocking symlinks, dangling symlinks, NTFS junctions, and arbitrary `gitdir`/`commondir` escapes).

### 2.1 Desktop Zero-Egress Transparency & Self-Verification

Because the native Tauri v2 desktop shell (`ambervein-app`) is currently closed-source while the core engine (`ambervein-core` / `ambervein-cli`) is Apache-2.0, we publish the desktop build's exact security configuration and verification steps so you do not have to rely on trust alone:

- **Verbatim Production Tauri CSP (`crates/ambervein-app/tauri.conf.json`)**:
  ```text
  default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob: http://ambervein.localhost https://ambervein.localhost ambervein:; media-src 'self' data: blob: http://ambervein.localhost https://ambervein.localhost ambervein:; frame-src 'self' data: blob: http://ambervein.localhost https://ambervein.localhost ambervein:; connect-src 'self' ipc: http://ipc.localhost http://127.0.0.1:* http://localhost:*; font-src 'self' data:;
  ```
  *(Zero public outbound domains; enforced automatically by our release preflight gate on every build.)*
- **Updater Default**: Ships with `"endpoints": []`, `"pubkey": ""`, and `"createUpdaterArtifacts": false`; update checks are strictly manual and perform zero background requests.
- **Transitive Dependency Audit (`v1.0.0`)**: Automated preflight audits all **529 Rust crates** and **217 npm packages** (0 GPL/AGPL/LGPL/SSPL/BUSL/proprietary contamination; 100% open-core zero-network verified by CI on `cargo tree` + `std::net` source scan).
- **1-Minute Self-Verification**:
  1. Disconnect Wi-Fi / Ethernet (Airplane Mode) and launch the AmberVein desktop app — every core feature (Vein Map, Guardrails, Diff Audit, Kanban, Reviews, MCP Setup) works with zero errors or login prompts.
  2. On Windows, open **Resource Monitor → Network → Network Activity** (or inspect with Wireshark / Process Monitor) while launching and scanning a repository to confirm zero external remote IPs are contacted by `ambervein.exe` or `ambervein-cli.exe`.

## 3. Vulnerability Scope

### In Scope
- **Untrusted Repository Exploitation**: Path traversal, symlink/junction escapes outside `project.root_path`, malicious `.ambervein/` JSON tampering (e.g., unauthorized disk writes or IDE sync activation), or malicious `.git` metadata escapes.
- **Parser & Resource Exhaustion DoS**: Zip/XML bombs or memory amplification in `office.rs` (`.docx` / `.xlsx` / `.pptx`), unbounded reads in `scanner.rs` / `assets.rs`, or unbounded JSON-RPC input in `mcp.rs`.
- **Command & Argument Injection**: Any bypass of `git_ops.rs` argument isolation, flag injection, or hook template shell-escaping flaws.
- **Governance Bypass**: Bypassing `human_locked` guardrails, `human_locked` causal veins, `human_locked_nodes`, or L1/L2 audit detection through malformed paths or case-sensitivity mismatches.
- **Desktop Workbench Security**: CSP bypass, XSS in local file previews (`ambervein://` / HTML / SVG preview isolation), unauthorized cross-project reads, or updater signature verification bypass in prebuilt releases.

### Out of Scope
- Attacks that already require arbitrary local code execution as the same OS user (e.g., modifying the user's own `ambervein-cli` binary or `PATH` before launch).
- Social engineering or asking users to run untrusted shell scripts outside AmberVein.
- Intentional user-invoked Git operations where a repository's own `.git/hooks/*` execute locally (standard Git behavior; users should inspect `.git/hooks` on untrusted clones).

## 4. Reporting a Vulnerability

**Please do NOT report security vulnerabilities via public GitHub Issues, Discussions, or Pull Requests.**

Report vulnerabilities privately via **GitHub Private Vulnerability Reporting**:

- Go to this repository's **Security → Advisories → Report a vulnerability** page (`https://github.com/AmberVein-dev/ambervein/security/advisories/new`) to submit an encrypted private advisory directly to the maintainers.

### What to Include
- Affected component and version (`ambervein-core`, `ambervein-cli`, or Desktop installer version + OS/architecture).
- Clear reproduction steps or a minimal proof-of-concept (e.g., sample `.ambervein/` JSON, malformed file, or CLI/MCP invocation).
- Impact assessment (what security boundary is crossed) and any suggested mitigation if known.

## 5. Disclosure Timeline & Response Targets

- **Initial Acknowledgement**: Within **72 hours** of receiving a private report.
- **Triage & Severity Confirmation**: Within **7 days**, including confirmation of reproducibility and affected scope.
- **Remediation & Coordinated Release**: Critical / High issues are prioritized for an out-of-band patch release (`v1.0.x`). We follow standard **90-day coordinated disclosure** (or earlier upon mutual agreement once a fix is released).
- **Credit**: Reporters who follow responsible disclosure will be credited in the security advisory and release notes unless they prefer to remain anonymous.

## 6. Verifying Official Release Artifacts

Every official release publishes a `SHA256SUMS.txt` alongside all Windows desktop installers and cross-platform standalone `ambervein-cli` archives (Windows / macOS / Linux). Verify checksums before running downloaded binaries:

```powershell
# Windows (PowerShell)
Get-FileHash .\ambervein-cli-1.0.0-windows-x86_64.zip -Algorithm SHA256
# Compare with the matching line in SHA256SUMS.txt
```

```bash
# macOS (works across all macOS shasum versions)
grep "ambervein-cli-1.0.0-macos-aarch64.tar.gz" SHA256SUMS.txt | shasum -a 256 -c

# GNU/Linux
sha256sum -c --ignore-missing SHA256SUMS.txt
```
