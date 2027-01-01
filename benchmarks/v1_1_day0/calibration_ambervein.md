# AmberVein v1.1 Offline Calibration Report (`cos=0.40` vs `cos=0.55` & T4 Silence Gate)

- **Generated (UTC)**: `2026-12-31T09:12:05Z`
- **Cosine Candidates**: `[4000, 5500]` bp (`0.40` vs `0.55`)
- **Zero-Token Hard Gate (`T4 = 0 tok`)**: `PASS`

## 1. Repository-Wide Calibration Matrix

| Repo Profile | Truth Layer | Mode | `cos_min_bp` | Files | Silence Rate | Mean Tok (All / Emitted) | Max Tok / Cap | Budget Violations | Co-Change Files (Edges) | Cross-Boundary Files (Edges) | Pain Files | CLI P50 / P95 (ms) |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| `ambervein` | Full `.ambervein/` | `read` | `4000` | 239 | **41.84%** (100/239) | 83.93 / 144.31 | 220 / 220 | 0 | 24 (47) | 50 (119) | 78 | 2.0 / 2.0 |
| `ambervein` | Full `.ambervein/` | `edit` | `4000` | 239 | **38.49%** (92/239) | 101.05 / 164.29 | 249 / 250 | 0 | 24 (45) | 47 (106) | 78 | 2.0 / 2.0 |
| `ambervein` | Full `.ambervein/` | `read` | `5500` | 239 | **42.26%** (101/239) | 83.89 / 145.28 | 220 / 220 | 0 | 15 (19) | 51 (131) | 77 | 2.0 / 2.0 |
| `ambervein` | Full `.ambervein/` | `edit` | `5500` | 239 | **38.49%** (92/239) | 100.63 / 163.61 | 249 / 250 | 0 | 15 (19) | 48 (113) | 77 | 2.0 / 2.0 |
| `ambervein_day0_zero_truth` | Pure Day-0 (0 truth) | `read` | `4000` | 239 | **78.24%** (187/239) | 26.49 / 121.77 | 176 / 220 | 0 | 21 (44) | 26 (76) | 52 | 2.0 / 2.0 |
| `ambervein_day0_zero_truth` | Pure Day-0 (0 truth) | `edit` | `4000` | 239 | **78.24%** (187/239) | 26.49 / 121.77 | 176 / 250 | 0 | 21 (44) | 26 (76) | 52 | 2.0 / 2.0 |
| `ambervein_day0_zero_truth` | Pure Day-0 (0 truth) | `read` | `5500` | 239 | **78.66%** (188/239) | 26.31 / 123.29 | 175 / 220 | 0 | 12 (16) | 26 (79) | 51 | 2.0 / 2.0 |
| `ambervein_day0_zero_truth` | Pure Day-0 (0 truth) | `edit` | `5500` | 239 | **78.66%** (188/239) | 26.31 / 123.29 | 175 / 250 | 0 | 12 (16) | 26 (79) | 51 | 2.0 / 2.0 |

## 2. T4 Negative-Control Zero-Token Verification

| Repo Profile | Target File | Mode | `cos_min_bp` | Silent? | Canonical Tokens | Gate |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: |
| `ambervein` | `web/src/components/kanban/kanbanSearch.ts` | `read` | `4000` | `True` | `0` | **PASS** |
| `ambervein` | `web/tests/kanbanSearch.test.ts` | `read` | `4000` | `True` | `0` | **PASS** |
| `ambervein` | `web/src/components/kanban/kanbanSearch.ts` | `edit` | `4000` | `True` | `0` | **PASS** |
| `ambervein` | `web/tests/kanbanSearch.test.ts` | `edit` | `4000` | `True` | `0` | **PASS** |
| `ambervein` | `web/src/components/kanban/kanbanSearch.ts` | `read` | `5500` | `True` | `0` | **PASS** |
| `ambervein` | `web/tests/kanbanSearch.test.ts` | `read` | `5500` | `True` | `0` | **PASS** |
| `ambervein` | `web/src/components/kanban/kanbanSearch.ts` | `edit` | `5500` | `True` | `0` | **PASS** |
| `ambervein` | `web/tests/kanbanSearch.test.ts` | `edit` | `5500` | `True` | `0` | **PASS** |
| `ambervein_day0_zero_truth` | `web/src/components/kanban/kanbanSearch.ts` | `read` | `4000` | `True` | `0` | **PASS** |
| `ambervein_day0_zero_truth` | `web/tests/kanbanSearch.test.ts` | `read` | `4000` | `True` | `0` | **PASS** |
| `ambervein_day0_zero_truth` | `web/src/components/kanban/kanbanSearch.ts` | `edit` | `4000` | `True` | `0` | **PASS** |
| `ambervein_day0_zero_truth` | `web/tests/kanbanSearch.test.ts` | `edit` | `4000` | `True` | `0` | **PASS** |
| `ambervein_day0_zero_truth` | `web/src/components/kanban/kanbanSearch.ts` | `read` | `5500` | `True` | `0` | **PASS** |
| `ambervein_day0_zero_truth` | `web/tests/kanbanSearch.test.ts` | `read` | `5500` | `True` | `0` | **PASS** |
| `ambervein_day0_zero_truth` | `web/src/components/kanban/kanbanSearch.ts` | `edit` | `5500` | `True` | `0` | **PASS** |
| `ambervein_day0_zero_truth` | `web/tests/kanbanSearch.test.ts` | `edit` | `5500` | `True` | `0` | **PASS** |

## 3. Spot-Check Diff (`cos=4000` vs `cos=5500` on Edit Mode)

### `ambervein`
- **`crates/ambervein-cli/src/mcp/schema.rs`**
  - `cos=0.40`: `136 tok` | synapses: `crates/ambervein-cli/src/mcp/mod.rs`(co=0,cos=0)
  - `cos=0.55`: `136 tok` | synapses: `crates/ambervein-cli/src/mcp/mod.rs`(co=0,cos=0)
- **`crates/ambervein-core/src/git_store.rs`**
  - `cos=0.40`: `244 tok` | synapses: `crates/ambervein-core/src/store/tests.rs`(co=3,cos=5070), `.agents/rules/ambervein-guardrails.md`(co=0,cos=0), `commercial_roadmap/02_git_native_storage.md`(co=0,cos=0), `overnight_reports/FIX_SUMMARY.md`(co=0,cos=0)
  - `cos=0.55`: `248 tok` | synapses: `.agents/rules/ambervein-guardrails.md`(co=0,cos=0), `commercial_roadmap/02_git_native_storage.md`(co=0,cos=0), `overnight_reports/FIX_SUMMARY.md`(co=0,cos=0), `overnight_reports/audit/01_security_and_opencore.md`(co=0,cos=0)
- **`crates/ambervein-core/src/store.rs`**
  - `cos=0.40`: `246 tok` | synapses: `crates/ambervein-core/src/git_store.rs`(co=4,cos=4961), `crates/ambervein-cli/src/mcp.rs`(co=7,cos=5012), `crates/ambervein-core/src/store/tests.rs`(co=5,cos=5241)
  - `cos=0.55`: `247 tok` | synapses: `overnight_reports/FIX_SUMMARY.md`(co=0,cos=0), `overnight_reports/audit/01_security_and_opencore.md`(co=0,cos=0)
- **`web/src/api.ts`**
  - `cos=0.40`: `234 tok` | synapses: `crates/ambervein-app/src/main.rs`(co=10,cos=7312), `crates/ambervein-server/src/main.rs`(co=6,cos=5454), `crates/ambervein-cli/src/mcp.rs`(co=6,cos=4670), `web/src/components/mindmap/MindMapToolbar.tsx`(co=3,cos=6708), `web/src/components/ConfirmDialog.tsx`(co=0,cos=0), `web/src/components/mindmap/converge.ts`(co=0,cos=0), `web/src/utils/desktopGuard.ts`(co=0,cos=0), `web/src/utils/linkRouting.ts`(co=0,cos=0)
  - `cos=0.55`: `239 tok` | synapses: `crates/ambervein-app/src/main.rs`(co=10,cos=7312), `crates/ambervein-server/src/main.rs`(co=10,cos=7312), `web/src/components/mindmap/MindMapToolbar.tsx`(co=3,cos=6708), `web/src/components/ConfirmDialog.tsx`(co=0,cos=0), `web/src/components/mindmap/converge.ts`(co=0,cos=0), `web/src/utils/desktopGuard.ts`(co=0,cos=0), `web/src/utils/linkRouting.ts`(co=0,cos=0), `web/src/components/BusinessLogicView.tsx`(co=0,cos=0)

### `ambervein_day0_zero_truth`
- **`crates/ambervein-cli/src/mcp/schema.rs`**
  - `cos=0.40`: `0 tok` | synapses: (none)
  - `cos=0.55`: `0 tok` | synapses: (none)
- **`crates/ambervein-core/src/git_store.rs`**
  - `cos=0.40`: `140 tok` | synapses: `crates/ambervein-core/src/store/tests.rs`(co=3,cos=5070), `.agents/rules/ambervein-guardrails.md`(co=0,cos=0), `commercial_roadmap/02_git_native_storage.md`(co=0,cos=0), `crates/ambervein-core/src/git_ops/time_machine.rs`(co=0,cos=0), `crates/ambervein-core/src/hygiene/doc_l0/sections.rs`(co=0,cos=0), `crates/ambervein-core/src/migrations.rs`(co=0,cos=0), `crates/ambervein-core/src/storage_lock.rs`(co=0,cos=0), `crates/ambervein-core/src/store/projects.rs`(co=0,cos=0)
  - `cos=0.55`: `144 tok` | synapses: `.agents/rules/ambervein-guardrails.md`(co=0,cos=0), `commercial_roadmap/02_git_native_storage.md`(co=0,cos=0), `crates/ambervein-core/src/git_ops/time_machine.rs`(co=0,cos=0), `crates/ambervein-core/src/hygiene/doc_l0/sections.rs`(co=0,cos=0), `crates/ambervein-core/src/migrations.rs`(co=0,cos=0), `crates/ambervein-core/src/storage_lock.rs`(co=0,cos=0), `crates/ambervein-core/src/store/projects.rs`(co=0,cos=0), `overnight_reports/FIX_SUMMARY.md`(co=0,cos=0)
- **`crates/ambervein-core/src/store.rs`**
  - `cos=0.40`: `126 tok` | synapses: `crates/ambervein-core/src/git_store.rs`(co=4,cos=4961), `crates/ambervein-core/src/store/tests.rs`(co=5,cos=5241), `crates/ambervein-cli/src/mcp.rs`(co=7,cos=5012), `crates/ambervein-server/src/main.rs`(co=5,cos=4181), `crates/ambervein-app/src/main.rs`(co=10,cos=7312), `crates/ambervein-core/src/bace.rs`(co=0,cos=0), `crates/ambervein-core/src/dto.rs`(co=0,cos=0), `crates/ambervein-core/src/git_ops/checkpoints.rs`(co=0,cos=0)
  - `cos=0.55`: `123 tok` | synapses: `crates/ambervein-core/src/store/tests.rs`(co=0,cos=0), `crates/ambervein-core/src/bace.rs`(co=0,cos=0), `crates/ambervein-core/src/dto.rs`(co=0,cos=0), `crates/ambervein-core/src/git_ops/checkpoints.rs`(co=0,cos=0), `crates/ambervein-core/src/git_ops/cmd.rs`(co=0,cos=0), `crates/ambervein-core/src/git_ops/hunks.rs`(co=0,cos=0), `crates/ambervein-core/src/git_ops/staging.rs`(co=0,cos=0), `crates/ambervein-core/src/git_ops/time_machine.rs`(co=0,cos=0)
- **`web/src/api.ts`**
  - `cos=0.40`: `136 tok` | synapses: `crates/ambervein-app/src/main.rs`(co=10,cos=7312), `crates/ambervein-server/src/main.rs`(co=6,cos=5454), `crates/ambervein-cli/src/mcp.rs`(co=6,cos=4670), `web/src/components/mindmap/MindMapToolbar.tsx`(co=3,cos=6708), `web/src/components/BusinessLogicView.tsx`(co=0,cos=0), `web/src/components/CanvasNavSidebar.tsx`(co=0,cos=0), `web/src/components/FilePreviewPane.tsx`(co=0,cos=0), `web/src/components/GuardrailsIdeSyncDrawer.tsx`(co=0,cos=0)
  - `cos=0.55`: `140 tok` | synapses: `crates/ambervein-app/src/main.rs`(co=10,cos=7312), `crates/ambervein-server/src/main.rs`(co=10,cos=7312), `web/src/components/mindmap/MindMapToolbar.tsx`(co=3,cos=6708), `web/src/components/BusinessLogicView.tsx`(co=0,cos=0), `web/src/components/CanvasNavSidebar.tsx`(co=0,cos=0), `web/src/components/FilePreviewPane.tsx`(co=0,cos=0), `web/src/components/GuardrailsIdeSyncDrawer.tsx`(co=0,cos=0), `web/src/components/GuardrailsView.tsx`(co=0,cos=0)
