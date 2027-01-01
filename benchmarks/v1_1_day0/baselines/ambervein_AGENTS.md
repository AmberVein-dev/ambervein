# AmberVein Repository Guide (Static AGENTS.md Baseline)

AmberVein is a local-first, offline-only software architecture & project management tool built as a Rust multi-crate workspace + Tauri v2 desktop shell + React/TypeScript frontend.

## Workspace Layout

- `crates/ambervein-core/` — Core domain models (`src/models.rs`), tri-state update DTOs (`src/dto.rs`), local JSON ledger (`src/store.rs` + `src/store/`), Git-Native `.ambervein/` deterministic multi-file sync (`src/git_store.rs`), safe read-only/revert Git subprocess wrappers (`src/git_ops.rs`), path-safe file scanner (`src/scanner.rs`), architecture guardrails & compiler (`src/guardrails.rs`, `src/guardrails_audit.rs`, `src/guardrails_compiler.rs` + `guardrails_compiler/`), offline context graph (`src/neural/`), and hygiene/doctor checks (`src/hygiene.rs`, `src/doctor_lite.rs`).
- `crates/ambervein-cli/` — Offline CLI & MCP stdio server (`src/main.rs`, `src/cli_args.rs`, `src/todo_cmds.rs`, `src/mcp/` with 8 tools: `project`, `vein`, `guardrail`, `git`, `todo`, `review`, `canvas`, `stage`).
- `crates/ambervein-server/` — Local Axum HTTP REST API (`src/main.rs`, `src/routes/`).
- `crates/ambervein-app/` — Tauri v2 desktop shell exposing IPC commands (`src/commands.rs`, `src/lib.rs`).
- `web/` — React 19 + TypeScript + Vite frontend (`src/types.ts`, `src/api.ts`, `src/components/`, `src/utils/`, `tests/*.test.ts`).

## Key Engineering Conventions

1. **Zero Network / Offline Core**: `ambervein-core` and `ambervein-cli` must never use `std::net` or network crates.
2. **Git Subprocess Wrapper**: Never spawn raw `Command::new("git")` in other crates/modules; reuse `ambervein_core::git_ops` helpers (which enforce `GIT_OPTIONAL_LOCKS=0`, hidden Windows console, timeouts, and `-z` UTF-8 safe output).
3. **Path Safety**: Never read project files with raw `Path::join(rel)`. Always validate and resolve through `scanner::validate_rel_path` and `scanner::resolve_node_path` to prevent traversal and symlink escapes.
4. **Persistence & Git-Native Sync**: Always mutate ledgers via `ProjectStore`. `.ambervein/` serialization (`git_store.rs`) must stay deterministic (`BTreeMap`) and must never persist machine-local absolute `root_path`. Any new field on `TodoItem` must be wired across `models.rs`, `dto.rs` (tri-state `Option<Option<T>>` with `deserialize_double_option`), `git_store.rs`, `store/`, `ambervein-server`, `ambervein-app`, `ambervein-cli` (CLI + MCP schema/handlers), and `web/src/types.ts` + `web/src/api.ts`.
5. **MCP Contract**: Keep exactly 8 MCP tools with zero bare `{"type": "object"}` properties and within the schema byte budget enforced by `crates/ambervein-cli/src/mcp/` unit tests.
6. **Frontend Conventions**:
   - All backend calls and asset URLs must go through `web/src/api.ts` (`api`, `buildProjectAssetUrl`). Never call raw `fetch('/api/...')` or `window.__TAURI__`, and never construct raw `file://` or `/raw/` paths.
   - Reuse `web/src/components/mindmap/CanvasImageThumb.tsx` for local image thumbnail previews.
   - Reuse `web/src/components/ConfirmDialog.tsx` for confirmation dialogs; never use browser `window.confirm`, `window.alert`, or `window.prompt`.
   - Use standard `title` (plus optional `data-tooltip-tone`) so `GlobalTooltip` styles tooltips automatically; do not build custom ad-hoc tooltip popovers.

## Verification Commands

- Rust core tests: `cargo test -p ambervein-core`
- Rust CLI/MCP tests: `cargo test -p ambervein-cli`
- Full Rust check: `cargo check --workspace`
- Frontend typecheck & tests (inside `web/`): `npx tsc --noEmit` and `npm run test`
