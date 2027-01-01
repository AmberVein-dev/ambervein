# AmberVein Architecture

**AmberVein** is a local-first engineering governance engine and AI coding workbench built around an **Anti-Placebo Dual-Layer Trust Model**: AI agents draft high-signal semantic maps (`CausalVein`), humans lock load-bearing invariants (`human_locked` `ArchGuardrail` — the sole human lock across AmberVein), and a deterministic, zero-network Rust engine verifies every path, symbol, diff violation, and downstream impact radius at **zero LLM token cost**.

This document describes the architecture of the open-source Rust core (`ambervein-core`), the CLI and 8-tool MCP server (`ambervein-cli`), and the Git-native `.ambervein/` storage format (`ambervein-git-v1`).

---

## 1. System Layering & Open Core Boundary

AmberVein separates deterministic local verification and collaboration semantics (Apache-2.0 open-source core) from UI presentation layers:

```mermaid
flowchart TB
    subgraph Hosts["AI Coding Hosts & Developer Tools"]
        IDE["IDEs & Agents<br/>(Claude Code / Cursor / Windsurf / Antigravity / Orca / Codex)"]
        GIT["Git Hooks & CLI<br/>(PreToolUse / PostToolUse / pre-commit)"]
    end

    subgraph OpenCore["Open-Source Core (Apache-2.0 · Zero Network Dependencies)"]
        CLI["crates/ambervein-cli<br/>Clap CLI + 8-Tool JSON-RPC 2.0 Stdio MCP Server"]
        CORE["crates/ambervein-core<br/>Deterministic Governance Engine"]
        subgraph CoreEngines["ambervein-core Internal Subsystems"]
            STORE["store/* + storage_lock.rs + migrations.rs<br/>Cross-Process Locking & Schema v3"]
            GITSTORE["git_store.rs<br/>Deterministic .ambervein/ (8 JSON files)"]
            GUARD["guardrails.rs + guardrails_audit.rs<br/>guardrails_discover.rs + guardrails_compiler.rs"]
            VEINS["veins.rs<br/>CausalVein L1/L2 Engine & 1–2 Hop Impact Radius"]
            HYGIENE["hygiene.rs<br/>4-Source Doc-Drift Radar & Hook Templates"]
            GITOPS["git_ops/* + git_semantic.rs<br/>Controlled Git Wrapper, Hunks, Time Machine"]
            SCAN["scanner.rs + assets.rs + office.rs + mcp_runtime.rs<br/>Read-Only Tree Scan & Bounded Previews"]
        end
    end

    subgraph Desktop["Desktop Workbench (Currently Closed-Source, Free Distribution)"]
        APP["Native Tauri v2 Desktop App<br/>Offline Local-First Review Workbench"]
    end

    subgraph Storage["Plaintext Local & Git-Native Persistence"]
        LOCAL["ambervein_store.json (+ .lock)<br/>Machine-Local Store"]
        REPO["project_root/.ambervein/<br/>8 Sorted JSON Files + .gitignore"]
        IDERULES["Compiled IDE Rules (Opt-In)<br/>.cursor/rules/*.mdc | CLAUDE.md | AGENTS.md<br/>GEMINI.md | .agents/rules/ambervein-guardrails.md"]
    end

    IDE <-->|"MCP stdio (JSON-RPC 2.0)"| CLI
    GIT -->|"--hook-stdin / audit --fail-on"| CLI
    CLI --> CORE
    APP --> CORE
    CORE --> CoreEngines
    STORE <--> LOCAL
    GITSTORE <--> REPO
    GUARD -->|"One-Way Managed Blocks"| IDERULES
    IDE -.->|"Passive Native Load"| IDERULES
```

### Core Design Principles

1. **Zero Network Egress in Open Core**: Neither `ambervein-core` nor `ambervein-cli` depends on any HTTP client, async network runtime, or telemetry SDK (`reqwest`, `ureq`, `tokio`, `std::net` are absent from their dependency trees).
2. **Read-Only Repository Scanning by Default**: Managed repositories are inspected without mutating source files. Vein Map structural operations (reordering, aliasing, logical hiding, cross-branch links) write strictly to AmberVein's overlay metadata.
3. **Human Sovereignty (`human_locked`)**: AI tools exposed via MCP can draft proposals, query maps, run audits, and queue replacement drafts (`guardrail(action="propose", supersedes=[...])`), but **cannot** lock, overwrite, delete, or unlock `human_locked` guardrails (the sole human lock across AmberVein — locking is human-only via the Desktop UI or CLI), and cannot invoke destructive Git reverts or disk-mutating IDE rule syncs.
4. **Progressive Context Delivery (L1 / L2)**: Instead of dumping massive repository graphs into prompts, AmberVein compiles a compact single-line **L1 hot index** into native IDE rule files and delivers full **L2 causal subtrees** on demand by file path (`vein match`, `todo(action="get")`, or `PreToolUse` hooks).

---

## 2. Crate & Module Map

### `crates/ambervein-core` (Library Crate · Apache-2.0)

| Module(s) | Responsibility |
| :--- | :--- |
| `models.rs`, `dto.rs` | Canonical domain types (`Project`, `TodoItem`, `BusinessStage`, `ReviewRecord`, `ArchGuardrail`, `CausalVein`, `NodeLink`, `SubCanvas`, `IdeSyncConfig`), `CURRENT_SCHEMA_VERSION = 3`, and cross-end request DTOs. |
| `store.rs`, `store/*.rs` | `ProjectStore` state container split by domain (`projects`, `stages`, `todos`, `reviews`, `canvas`, `guardrails`, `guardrail_inbox`, `veins`), compile-time `HumanApprovalSeal`, hot-reload on external edits, rollback-on-failure persistence, and atomic CAS Mission Board claiming (`list_claimable` / `claim` / `release`). |
| `storage_lock.rs`, `migrations.rs`, `runtime_paths.rs` | Cross-process OS advisory locking (`File::lock` / `lock_shared` — `LockFileEx` on Windows, `flock` on Unix; requires Rust 1.89+), Schema `v2 -> v3` backup migration chain, and OS-isolated `runtime_state_dir()` / `runtime_cache_dir()`. |
| `git_store.rs` | Deterministic 8-file `.ambervein/` collaborative serializer/deserializer and pure in-memory historical blob parser (`parse_project_from_git_store_blobs`). |
| `scanner.rs`, `source_lex.rs`, `aliases.rs`, `templates.rs`, `version.rs`, `assets.rs`, `office.rs` | Read-only bounded directory scanning, path validation (`validate_rel_path`, `resolve_node_path`), comment/string-stripped byte lexer (`source_lex.rs`), natural sorting & version-group parsing (`natural_cmp`, `parse_version_info`), EN/ZH locale-aware aliases & templates, and bounded file/Office previews. |
| `neural/*.rs` | Zero-token, zero-float `u128` Day-0 offline Agent Context Graph (static imports + focused Git co-change `cos >= 0.40` + 90-day rework hotspots), lock-free SWR cache (`hist-*` / `wt-*`), and Attention-Native `@AV-SLICE v1` projection (`project_neural_slice`). |
| `git_ops.rs`, `git_ops/*.rs`, `git_semantic.rs` | Single controlled Git subprocess gateway (`make_git_cmd`) + submodules (`cmd`, `workspace`, `hunks`, `staging`, `checkpoints`, `time_machine`) and semantic commit / node timeline helpers. |
| `guardrails.rs`, `guardrails_audit.rs`, `guardrails_discover.rs`, `guardrails_compiler/*.rs` | Zero-token guardrail freshness evaluation, 4-level Git diff audit engine (L1–L4), bounded cold-start static anchor pre-screener (`discover`), and Compile-to-IDE rule generator. |
| `veins.rs`, `bace.rs`, `auto_subtitle.rs`, `vein_coverage.rs` | Declarative `CausalVein` validation, `path#symbol` liveness, BACE-Lite zero-token `[DRIFT?]` anchors, zero-token leaf auto-subtitles, L1/L2 card rendering, fast zero-scan path matching (`match_veins_for_paths`), and deterministic 1–2 hop downstream impact radius (`compute_impact_radius`). |
| `hygiene/*.rs`, `hygiene/doctor_lite.rs`, `hygiene/doc_l0/*.rs` | 4-source anti-spam Doc-Drift Radar (`detect_doc_drift`), L0 deterministic doc facts, read-only `doctor_lite` with canonical token budget checks (`4,000 / 1,500 / 1,000`), orphan logical metadata pruning (`purge_orphans`), and read-only Hook template generators. |
| `mcp_runtime.rs` | Local `ambervein-cli` discovery, standard MCP JSON / host preset builders, stdio `initialize` + `tools/list` handshake probe, and compact collaboration rule templates. |

### `crates/ambervein-cli` (Binary Crate · Apache-2.0)

- **`src/main.rs` + `src/cmd/*.rs`**: Clap v4 CLI exposing top-level command groups (`mcp`, `project`, `todo`, `stage`, `review`, `node`, `link`, `sub-canvas`, `git`, `guardrail`, `vein`, `neural`), with global `--store <PATH>` and `--json` flags.
- **`src/mcp/*.rs`**: Stateful newline-delimited JSON-RPC 2.0 stdio server (`protocolVersion: "2024-11-05"`, `serverInfo.name: "ambervein-mcp"`) exposing an ultra-slim **8-tool domain surface** (`project`, `vein`, `guardrail`, `git`, `todo`, `review`, `canvas`, `stage`; `9,540 B <= 10.5 KB`, zero bare `object` schemas) with strict `ChangeActor::Agent` isolation and automatic client-aware guardrail deduplication (`guardrails_deduped`).

---

## 3. Dual-Layer Storage & `.ambervein/` Git-Native Model

AmberVein separates **machine-local state** from **repository-portable team semantics** so teams can collaborate over standard Git workflows with zero cloud backend.

```mermaid
flowchart LR
    subgraph Procs["Concurrent Local Processes"]
        P1["Desktop App"]
        P2["MCP Server (ambervein-cli mcp)"]
        P3["CLI / Hooks (ambervein-cli)"]
    end

    subgraph Lock["Concurrency Control (storage_lock.rs)"]
        M["In-Process Mutex"]
        FL["OS FileLockGuard<br/>ambervein_store.json.lock<br/>(LockFileEx / flock)"]
    end

    subgraph LocalLayer["Machine-Local Store"]
        JSON["ambervein_store.json<br/>(schema_version: 3, local root_paths)"]
    end

    subgraph GitLayer["Optional Git-Native Layer (repo_root/.ambervein/)"]
        GLOCK[".ambervein/.lock (gitignored)"]
        F1["schema.json (ambervein-git-v1)"]
        F2["project.json (NO root_path!)"]
        F3["stages.json | todos.json | reviews.json"]
        F4["canvas.json (BTreeMap sorted)"]
        F5["guardrails.json | veins.json"]
    end

    P1 --> M
    P2 --> M
    P3 --> M
    M --> FL
    FL --> JSON
    JSON <-->|"Hot-reload on signature change<br/>& atomic mirror on persist"| GLOCK
    GLOCK --> F1
    GLOCK --> F2
    GLOCK --> F3
    GLOCK --> F4
    GLOCK --> F5
```

### 3.1 Local Store Path Resolution & Locking

`ProjectStore::default_store_path()` resolves the store location deterministically in order:
1. Explicit CLI `--store <path>` flag.
2. `AMBERVEIN_STORE_PATH` environment variable (if non-empty).
3. Local `./data/ambervein_store.json` if present (or ancestor workspace `data/ambervein_store.json` when launched from `target/debug` or `target/release`).
4. Platform standard user data directory:
   - **Windows**: `%LOCALAPPDATA%\AmberVein\ambervein_store.json`
   - **macOS**: `$HOME/Library/Application Support/AmberVein/ambervein_store.json`
   - **Linux / Unix**: `$XDG_DATA_HOME/AmberVein/ambervein_store.json` or `$HOME/.local/share/AmberVein/ambervein_store.json`

Every read/write acquires the in-process `Mutex` first and the OS advisory lock (`FileLockGuard::lock_shared` / `lock_exclusive`, with bounded timeout backoff and Unix `(dev, ino)` split-brain verification) second. Because Rust drops struct fields in declaration order, `LockedStoreGuard` declares `_file_lock` before `state` so the OS file lock is released **before** the in-process mutex — achieving strict LIFO lock release relative to `Mutex -> FileLock` acquisition and preventing lock-order handoff races across threads and processes. On write failure, `persist_with_target` reloads the last committed disk state (or clears in-memory state on first-write failure) so rejected mutations never leak into memory.

### 3.2 `.ambervein/` Git-Native Collaborative Layout (`ambervein-git-v1`)

When Git-native sync is enabled (`ambervein-cli project git-sync <project> --enable`), AmberVein mirrors the project into `<project_root>/.ambervein/` with **8 deterministic tracked files** (`TRACKED_FILES` in `git_store.rs`):

| File | Contents & Determinism Guarantees |
| :--- | :--- |
| `schema.json` | `{"schema_version": 3, "format": "ambervein-git-v1"}` — rejects loading stores created by newer incompatible schemas. |
| `project.json` | Portable metadata (`id`, `name`, `template_id`, `description`, `ignore_patterns`, `BTreeMap`-sorted `custom_fields`, `alias_language`). **`root_path` is deliberately omitted** so every collaborator binds their own local checkout path. |
| `stages.json` | Business stages (`BusinessStage[]`). |
| `todos.json` | Kanban & Mission Board tasks (`TodoItem[]`, including optional `related_docs`, `verification_matrix`, `review_pins`, `evidences`, and claim fields). |
| `reviews.json` | Living plans (`lifecycle: "plan"`) and finalized review records (`lifecycle: "final"`). |
| `canvas.json` | Semantic overlay (`node_aliases`, `node_notes`, `node_orders`, `node_links`, `virtual_nodes`, `hidden_nodes`, `sub_canvases`, etc.), serialized via `BTreeMap` for sorted keys and minimal Git diffs. |
| `guardrails.json` | Bundled `{ guardrails, changelog, ide_sync }` (also backward-compatible with legacy bare `ArchGuardrail[]` arrays). **`ide_sync.enabled` and local sync timestamps are strictly machine-local and never inherited from Git** — importing or hot-reloading `.ambervein/guardrails.json` never silently activates IDE file writes on disk. |
| `veins.json` | Declarative `CausalVein[]` blueprints. |
| `.gitignore` | Auto-maintained to ignore `.lock` and `*.tmp` inside `.ambervein/`. |

**Conflict Safety & Time Machine Replay**:
- If a tracked `.ambervein/*.json` file contains unresolved Git merge conflict markers, AmberVein marks the project in `conflicted_git_stores` and refuses to overwrite `.ambervein/` until resolved.
- `git_ops/time_machine.rs` reads historical Git tree objects via `git cat-file --batch` (capped at `MAX_TIME_MACHINE_TREE_ENTRIES = 12,000`) and passes `.ambervein/` blobs to `parse_project_from_git_store_blobs` to reconstruct read-only historical canvases entirely in memory — gracefully degrading when older commits predate `veins.json`.

---

## 4. Guardrails L1–L4 Audit Engine, Cold-Start Discovery & Compile-to-IDE

Architecture guardrails encode **5–12 load-bearing architectural invariants** per project/scope (`GUARDRAIL_SOFT_LIMIT = 12`). Rather than relying on an LLM to remember rules or judge its own diff, Rust executes deterministic verification across four stages.

```mermaid
flowchart TB
    DISC["Cold-Start Static Pre-Screener<br/>(guardrails_discover.rs)<br/>Fan-in + Git Churn + Exported Symbols"] -->|"Top 8–12 Candidates"| REG["Guardrail Registry<br/>(ai_discovered -> human_locked)"]
    REG -->|"Zero-Token Freshness<br/>(guardrails.rs)"| FRESH{"Path & Symbols Alive?<br/>(4 MiB bounded text read)"}
    FRESH -->|"Missing file / symbol"| STALE["[STALE] Blocked from IDE Sync<br/>Surfaced in Desk & Doctor"]
    FRESH -->|"Fresh + human_locked"| COMP["Compile-to-IDE<br/>(guardrails_compiler.rs)<br/>Cursor .mdc / CLAUDE / AGENTS / GEMINI"]

    DIFF["Git Working Tree / --staged / --commit<br/>(git_ops/workspace.rs · make_git_cmd)"] --> AUDIT["4-Level Guardrail Audit<br/>(guardrails_audit.rs)"]
    REG --> AUDIT
    AUDIT --> L1["L1 Critical (Blocking)<br/>Deleted locked anchor or broken symbols"]
    AUDIT --> L2["L2 High (Blocking)<br/>Added '+' lines match forbidden_patterns"]
    AUDIT --> L3["L3 Warning (Advisory)<br/>human_locked anchor file modified"]
    AUDIT --> L4["L4 Info (Advisory)<br/>Touched locked scope outside active todo"]
    DIFF --> DRIFT["4-Source Doc-Drift Radar<br/>(hygiene.rs · threshold >= 40 lines)"]
```

### 4.1 Zero-Token Freshness Verification (`guardrails.rs`)

- Every guardrail anchor path passes through `validate_rel_path` + `resolve_node_path` (rejecting path traversal and out-of-root symlinks).
- Files are read with a hard 4 MiB cap (`MAX_GUARDRAIL_SCAN_BYTES`) and an 8 KiB NUL-byte binary probe (`BINARY_PROBE_BYTES`).
- **Zero-AST Identifier Matching (`symbol_exists_in_text`)**: Pure code identifiers (`[A-Za-z0-9_$]+`) enforce ASCII identifier boundaries so short symbols (e.g., `api`, `open`) never false-match substrings like `capital` or `reopen`. Non-identifier anchors (e.g., Markdown headings, CLI flags, dotted keys) use exact substring matching.

### 4.2 Cold-Start Static Pre-Screener (`guardrails_discover.rs`)

`ambervein-cli guardrail discover <project>` runs a bounded, read-only static scan with strict resource ceilings (`MAX_DISCOVER_DEPTH = 8`, `MAX_DISCOVER_ENTRIES = 6,000`, `MAX_DISCOVER_SOURCE_FILES = 1,500`, `MAX_DISCOVER_FILE_BYTES = 128 KiB`, `MAX_GIT_CHURN_COMMITS = 200`, never following symlinks). It ranks Top 1–12 candidate core anchor files (default 10) using three deterministic signals:
1. Cross-file import/module fan-in (`reference_count`)
2. Recent Git commit churn (`git_commit_count`)
3. Exported entry symbols (`exported_symbol_count`, up to 3 `suggested_symbols`)

It outputs evidence-backed candidates and a bootstrap prompt without fabricating speculative prose rules.

### 4.3 4-Level Git Diff Audit (`guardrails_audit.rs`)

`audit_project_guardrails` audits uncommitted workspace changes, `--staged` index changes, or a specific `--commit <hash>`, producing deterministically sorted findings:

| Level | Severity | Gate Role | Exact Detection Rule |
| :--- | :---: | :---: | :--- |
| **L1** (`l1_symbol_broken`) | `Critical` | **Blocking** | Diff deletes a `human_locked` anchor file, or bound `symbols` are missing across **all audit modes** (live working tree, `--staged` index blobs via `git show :<path>`, and `--commit <hash>` snapshots via `git show <commit>:<path>`). Large diffs exceeding the 4 MiB stdout cap propagate `diff_truncated: true` so truncation is never silently hidden. |
| **L2** (`l2_forbidden_pattern`) | `High` | **Blocking** | Diff added lines (`+`) inside a guardrail's scope match any literal or `re:<regex>` entry in `forbidden_patterns` (capped at `MAX_FINDINGS_PER_RULE_PER_FILE = 5`; file-anchored guardrails exempt the anchor file itself so encapsulation modules aren't self-flagged). |
| **L3** (`l3_core_anchor_touched`) | `Warning` | **Non-blocking Advisory** | A `human_locked` anchor file is modified while its symbols remain intact. Explicitly warns agents **not** to duplicate code elsewhere just to silence L3. |
| **L4** (`l4_cross_scope_drift`) | `Info` | **Non-blocking Advisory** | When `in_progress` todos exist, changed files touch a `human_locked` scope outside active todo scopes. Aggregated **once per drifted scope** to prevent Cartesian alert fatigue. |

Passing `--fail-on critical|high|warning|info` exits with status code **`2`** when any finding meets or exceeds the requested severity (`blocking_count = critical + high`, `passed = blocking_count == 0`).

### 4.4 4-Source Anti-Spam Doc-Drift Radar (`hygiene.rs`)

During `guardrail audit` and `inspect_git(status)`, `detect_doc_drift` surfaces non-blocking advisories when code changes cross `DOC_DRIFT_LINE_THRESHOLD = 40` lines (or touch structural/locked anchors) without updating associated docs. Candidate docs are deduplicated across four sources in five priority tiers:
1. `CausalVein` primary upstream/connected docs (with visited-set **Stop-at-First-Doc** circuit breaker and `bilateral` upstream-wing inheritance)
2. Explicit `NodeLink` doc connections (respecting `auto` / `watch` / `mute` `sync_watch` toggles)
3. Active `TodoItem.related_docs`
4. Proximity doc whitelist (`README.md`, `ARCHITECTURE.md`, `SPEC.md`, `DESIGN.md`), with a noise gate suppressing root `README.md` unless a `human_locked` guardrail is touched
5. `CausalVein` folded low-priority root-doc references (collapsed below direct docs to avoid alert fatigue)

### 4.5 Compile-to-IDE & Host-Aware Deduplication (`guardrails_compiler.rs`)

AmberVein acts as the **Single Source of Truth (SSOT)** and compiles **Fresh, `human_locked`** guardrails + verified **L1 Causal Veins** (plus non-broken `Core Logic Map` links) one-way into native host rule files:

- **Cursor**: `.cursor/rules/ambervein-guardrails-<slug>.mdc` (grouped by global / scope `globs`) + per-vein `.cursor/rules/ambervein-vein-<slug>.mdc` (`alwaysApply: false` with exact path `globs`).
- **Markdown Hosts**: `CLAUDE.md`, `AGENTS.md`, `GEMINI.md`, and `.agents/rules/ambervein-guardrails.md`, updated idempotently via managed comment markers:
  - `<!-- ambervein:guardrails:start hash=<fnv1a64> synced=<date> -->` … `<!-- ambervein:guardrails:end -->`
  - All hand-written user text outside the markers is preserved untouched; `uninstall-sync` strips only managed blocks and deletes files only when empty or tagged as AmberVein-owned.
- **Git Governance Modes**: `local_exclude` (default — records generated paths in `.git/info/exclude` inside `# ambervein:guardrails:start/end` markers to keep shared Git repos clean) or `team_shared`.
- **MCP Deduplication**: When an MCP client identifies itself in `initialize.clientInfo.name` (e.g., `claude-code`, `codex-cli`, `antigravity`, `gemini-cli`) and its corresponding synced rule file matches the live FNV-1a fingerprint, `todo(action="get")` and `todo(action="claim")` omit duplicate guardrail text and return `guardrails_deduped: true` while keeping L2 `veins_card` intact.

---

## 5. CausalVein Engine (`veins.rs`)

A `CausalVein` is a declarative, human-and-AI-readable architectural spine capturing cross-layer causality (such as Frontend IPC → Backend Handler → Persistence → `.ambervein/` Mirror) that flat directory trees and single-language AST parsers miss.

```mermaid
flowchart LR
    subgraph Model["CausalVein Schema (veins.json)"]
        META["id, title (+ alias), layout (5 archetypes)<br/>perspective (flow | data | deps)<br/>pin_to_ide_rules"]
        SPINE["Ordered Spine (CausalVeinNode[])<br/>path + optional #symbol + relation + side"]
        BR["Recursive Branches<br/>(max depth 8, max 64 nodes)"]
        XL["Cross Links (max 64)<br/>from_path -> to_path"]
    end

    subgraph Runtime["Zero-Token Rust Runtime (veins.rs)"]
        LIVE["evaluate_causal_vein<br/>Path + path#symbol Liveness -> Fresh | Stale"]
        L1["format_vein_l1_index_line<br/>Single-line IDE Hot Index (folds stale & depth>=2)"]
        L2["match_veins_for_paths<br/>Zero-Scan / Zero-Git L2 Lookup<br/>(--hook-stdin, --seen-file, --max-chars 2400)"]
        IMP["compute_impact_radius<br/>In-Memory 1–2 Hop Downstream BFS<br/>(max 60 nodes, tags guardrails & veins)"]
    end

    META --> LIVE
    SPINE --> LIVE
    BR --> LIVE
    XL --> LIVE
    LIVE --> L1
    LIVE --> L2
    SPINE --> IMP
    BR --> IMP
    XL --> IMP
```

### 5.1 Structural Model & Bounds

- **5 Layout Archetypes (`VeinLayout`)**: `logic` (rightward logic tree), `bilateral` (central hub with `upstream`/`downstream` wings), `vertical_axis`, `horizontal_axis`, and `fishbone`.
- **3 Architectural Perspectives (`VeinPerspective`)**: `flow` (execution flow), `data` (data/schema contracts), and `deps` (module dependencies).
- **Hard Complexity Ceilings**: `CAUSAL_VEIN_MAX_DEPTH = 8`, `CAUSAL_VEIN_MAX_NODES = 64`, `CAUSAL_VEIN_MAX_CROSS_LINKS = 64` — intentionally enforcing high signal-to-noise blueprints rather than sprawling auto-generated graphs.
- **`path#symbol` Liveness**: Inline `path#symbol` syntax (or explicit `symbol` field) is verified on every evaluation by `check_node_symbol_alive` using the same bounded zero-AST identifier matcher as guardrails. Hidden or deleted paths or missing symbols immediately flip the vein to `VeinFreshness::Stale`.

### 5.2 Fast L2 Matching & Zero-`jq` Hook Pipeline

`ambervein-cli vein match` pre-filters stored veins in memory by path first (capped at `MAX_MATCHED_VEINS_IN_CARD = 6`) and then runs bounded per-node `path#symbol` liveness checks with a shared `VeinEvalCache` — with **zero directory traversal (`scan_project_tree`) and zero `git` subprocess calls**:
- Normalizes both relative and project-rooted absolute paths (including case-insensitive Windows prefix stripping).
- Returns up to `MAX_MATCHED_VEINS_IN_CARD = 6` veins ranked by exact-match first, truncated cleanly on UTF-8 character boundaries (`--max-chars 2400`).
- With `--hook-stdin`, parses stdin JSON natively **before** opening `ProjectStore` (extracting common host pointers like `/tool_input/file_path`, `/tool_input/path`, `/arguments/file_path`, `/session_id`, `/conversationId`), applies cross-process locked session deduplication via a `.seen` file (`temp_dir()/ambervein-vein-seen/` or `--seen-file`), and fails open in non-JSON mode so `PreToolUse` hooks never block editor reads/writes.

### 5.3 Deterministic 1–2 Hop Impact Radius (`compute_impact_radius`)

`compute_impact_radius(project, raw_seeds, max_hops)` constructs a directed graph strictly in memory from:
1. All `CausalVein` spine transitions, recursive branches (reversing direction for `VeinSide::Upstream` wings on `bilateral` veins so upstream changes propagate toward the hub), and `cross_links`.
2. All non-`Converge` `NodeLink` architectural edges (excluding hidden and `Converge` milestone nodes).

It matches seed paths by exact or ancestor/descendant containment, runs deterministic BFS for `1` or `2` hops (capped at `IMPACT_RADIUS_MAX_NODES = 60`), and annotates every impacted downstream node with its provenance edges (`ImpactEdgeSource`), `affected_vein_ids`, and `affected_guardrail_ids`.

---

## 6. Controlled Git Subprocess Gateway & Multi-Agent Mission Board

### 6.1 Controlled Git Gateway (`git_ops.rs` & `git_ops/cmd.rs`)

All Git operations flow through a single wrapper (`git_ops.rs::make_git_cmd` + `git_ops/cmd.rs::run_git_bounded`) that:
- Spawns `git` directly without a shell (`Command::new("git")`) with `-c core.fsmonitor=false`, `--literal-pathspecs`, `GIT_TERMINAL_PROMPT=0`, `LC_ALL=C`, `LANGUAGE=C`, and Windows `CREATE_NO_WINDOW` (`0x0800_0000`).
- Enforces hard runtime limits: **10-second timeout**, **4 MiB stdout cap**, and **128 KiB stderr cap**.
- Passes user-supplied paths strictly after `--` and commit messages over stdin (`-F -`), using NUL-delimited (`-z`) Git output for non-ASCII filename safety.

### 6.2 Atomic Multi-Agent Mission Board (`store/todos.rs`)

To support parallel worktree agents (e.g., Orca, Claude Code worktrees) without inter-agent chat loops:
- **`list_claimable`**: Returns open/assigned tasks plus `occupied_paths` from all currently `in_progress` todos so sibling agents avoid directory collisions.
- **`claim`**: Runs inside `FileLockGuard::lock_exclusive` with Compare-And-Swap semantics (parallel worktree agents must share the same `AMBERVEIN_STORE_PATH` so the OS store lock serializes concurrent claims) — concurrent collisions return `ALREADY_CLAIMED(todo_id=..., by=...)`, while a successful claim transitions the task to `in_progress`, stamps `claimed_by`/`worktree_branch`, and returns the full low-token handoff package (`guardrails_card`, `veins_card`, `linked_review`, `todo.context`) in a single round-trip.
- **`release`**: Releases ownership back to `todo` with an updated `Breakpoint:` handoff note; finished tasks default to `review` for human sign-off.
