# Contributing to AmberVein

Thank you for your interest in contributing to **AmberVein**! This repository contains the Apache-2.0 open-source core engine (`crates/ambervein-core`), the CLI and 8-tool local MCP server (`crates/ambervein-cli`), and the `.ambervein/` Git-native collaboration format specification.

## 1. Open Core Boundary & Repository Scope

AmberVein follows a transparent **Open Core** model:

- **In Scope (This Public Repository — `Apache-2.0`)**:
  - `crates/ambervein-core`: Deterministic persistence, cross-process locking, `.ambervein/` Git-native storage, Guardrails L1–L4 audit & cold-start `discover`, Compile-to-IDE rule generator, `CausalVein` L1/L2 & impact radius engine, controlled `git_ops` wrapper, Doc-Drift Radar, hygiene diagnostics, and MCP runtime helpers.
  - `crates/ambervein-cli`: Clap CLI (`ambervein-cli`) and 8-tool JSON-RPC 2.0 stdio MCP server (`9,540 B` schema).
  - `.ambervein/` data format specification (`ambervein-git-v1`), benchmarks, and integration documentation.
- **Out of Scope for Source PRs (Currently Closed-Source, Free Distribution)**:
  - The native Tauri v2 Desktop Workbench (`ambervein-app`) and frontend UI (`web/`) are maintained in a separate private repository and distributed free of charge as prebuilt installers via GitHub Releases.
  - You are welcome to open **bug reports or feature requests** for the desktop application in this repository's Issue Tracker using the `desktop-app` label (while using `open-core` for `ambervein-core` / `ambervein-cli` issues).

## 2. Prerequisites & Toolchain

- **Rust Toolchain**: **MSRV `1.89` or newer** (required for stabilized `std::fs::File::lock` and `File::lock_shared` in `crates/ambervein-core/src/storage_lock.rs`). On Windows MSVC targets (`x86_64-pc-windows-msvc`), ensure Visual Studio Build Tools with the C++ desktop workload (`link.exe`) are installed and available in your shell.
- **Git**: Required for `git_ops`, `guardrail audit`, `guardrail discover` churn scoring, and integration tests.
- **Clippy & Rustfmt**: Install via `rustup component add clippy rustfmt`.

## 3. Local Development, Testing & Verification

All pull requests must build cleanly and pass the full workspace test suite and zero-warning Clippy checks:

```bash
# 1. Run all unit & integration tests across ambervein-core and ambervein-cli
cargo test --workspace --locked

# 2. Run Clippy with warnings treated as errors
cargo clippy --workspace --all-targets --locked -- -D warnings

# 3. Verify release build of the CLI & 8-tool MCP server
cargo build --release --locked -p ambervein-cli

# 4. Smoke-test the compiled binary and MCP stdio handshake
./target/release/ambervein-cli --version
```

To run targeted tests for a single module during iteration:

```bash
cargo test --locked -p ambervein-core guardrails_audit
cargo test --locked -p ambervein-cli mcp
```

## 4. Non-Negotiable Engineering Invariants

AmberVein is a governance tool; contributors must uphold the same invariants we enforce on AI agents:

1. **Zero Network Egress in Open Core**: Do **not** add HTTP clients, telemetry, analytics, or network runtimes (`reqwest`, `ureq`, `hyper`, `tokio`, `std::net`, etc.) to `ambervein-core` or `ambervein-cli`. Both crates must remain 100% offline deterministic engines.
2. **Apache-2.0 Dependency Hygiene**: Never introduce GPL, AGPL, LGPL, SSPL, BUSL, or proprietary transitive dependencies. Stick to permissive licenses (`MIT`, `Apache-2.0`, `BSD-2/3-Clause`, `ISC`, `Zlib`, `0BSD`, `Unicode-3.0`).
3. **Controlled Git Execution Only**: Never call `std::process::Command::new("git")` directly outside `crates/ambervein-core/src/git_ops.rs`. All Git invocations must go through `git_ops.rs::make_git_cmd` and `git_ops/cmd.rs::run_git_bounded` (which enforce `-c core.fsmonitor=false`, `--literal-pathspecs`, `GIT_TERMINAL_PROMPT=0`, `LC_ALL=C`, `LANGUAGE=C`, Windows `CREATE_NO_WINDOW`, 10-second timeout, 4 MiB stdout cap, and 128 KiB stderr cap).
4. **Safe Path Validation & Containment**: Never join untrusted user/repository paths directly with `Path::join` for filesystem reads or writes. Always route through `scanner::validate_rel_path` and `scanner::resolve_node_path` (or symlink-safe target resolution in `guardrails_compiler.rs`).
5. **Storage & Schema Discipline**:
   - Never bypass `ProjectStore` with raw `std::fs` reads/writes to `ambervein_store.json`.
   - Maintain backward compatibility with `CURRENT_SCHEMA_VERSION = 3` using `#[serde(default, skip_serializing_if = ...)]` for additive fields. Breaking schema changes require incrementing `CURRENT_SCHEMA_VERSION` and adding a backup-first migration in `migrations.rs`.
   - Keep `.ambervein/` serialization 100% deterministic (`BTreeMap` key ordering, never serialize machine-local `root_path` or active `ide_sync.enabled` into `.ambervein/`).
6. **Human Sovereignty & Non-Destructive Default**:
   - MCP tools must never mutate, rename, or delete managed repository source files on disk.
   - AI/MCP actions must never lock, overwrite, delete, or unlock `human_locked` guardrails (the sole human lock across AmberVein). Locking is strictly human-only via CLI or Desktop UI (`HumanApprovalSeal`).
   - Compile-to-IDE (`guardrails_compiler.rs`) must preserve all hand-written content outside `<!-- ambervein:guardrails:start ... -->` / `<!-- ambervein:guardrails:end -->` markers and must never write without explicit human opt-in.
7. **No Weakened Tests**: Never skip, delete, or loosen an existing test to make a change pass. Every bug fix or new CLI/MCP behavior must include deterministic regression tests (including edge cases and failure paths).

## 5. Pull Request Process

1. **Open an Issue First for Large Changes**: For new CLI flags, MCP schema changes, `.ambervein/` format additions, or architectural refactors, open a discussion or issue before writing code so design trade-offs are aligned early.
2. **Keep PRs Focused**: One logical fix or feature per PR; avoid mixing unrelated formatting churn with behavioral changes.
3. **Commit Style**: Write clear, concise English commit messages describing *what* changed and *why* (e.g., `fix(guardrails_audit): propagate diff truncation flag on large working trees`).
4. **Cross-Layer Check**: If your PR changes a domain type in `ambervein-core/src/models.rs`, verify serialization round-trips in both `ambervein_store.json` and `.ambervein/` (`git_store.rs`), CLI flags (`ambervein-cli/src/cli_args.rs`), and MCP tool schemas (`ambervein-cli/src/mcp/schema.rs`).
5. **Licensing**: By submitting a pull request, you agree that your contributions will be licensed under the **Apache License, Version 2.0** (see `LICENSE` Section 5).
