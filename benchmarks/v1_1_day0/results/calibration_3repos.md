# AmberVein v1.1 Offline Calibration Report (`cos=0.40` vs `cos=0.55` & T4 Silence Gate)

- **Generated (UTC)**: `2026-12-31T09:34:15Z`
- **Cosine Candidates**: `[4000, 5500]` bp (`0.40` vs `0.55`)
- **Zero-Token Hard Gate (`T4 = 0 tok`)**: `PASS`

## 1. Repository-Wide Calibration Matrix

| Repo Profile | Truth Layer | Mode | `cos_min_bp` | Files | Silence Rate | Mean Tok (All / Emitted) | Max Tok / Cap | Budget Violations | Co-Change Files (Edges) | Cross-Boundary Files (Edges) | Pain Files | CLI P50 / P95 (ms) |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| `ambervein` | Full `.ambervein/` | `read` | `4000` | 239 | **44.77%** (107/239) | 80.12 / 145.06 | 220 / 220 | 0 | 20 (32) | 49 (126) | 78 | 1.0 / 1.0 |
| `ambervein` | Full `.ambervein/` | `edit` | `4000` | 239 | **41.42%** (99/239) | 93.92 / 160.34 | 249 / 250 | 0 | 20 (32) | 46 (115) | 78 | 1.0 / 1.0 |
| `ambervein` | Full `.ambervein/` | `read` | `5500` | 239 | **45.19%** (108/239) | 80.03 / 146.02 | 220 / 220 | 0 | 10 (11) | 50 (132) | 77 | 1.0 / 1.0 |
| `ambervein` | Full `.ambervein/` | `edit` | `5500` | 239 | **41.42%** (99/239) | 93.51 / 159.64 | 249 / 250 | 0 | 10 (11) | 48 (119) | 77 | 1.0 / 1.0 |
| `ambervein_day0_zero_truth` | Pure Day-0 (0 truth) | `read` | `4000` | 239 | **78.24%** (187/239) | 26.46 / 121.6 | 176 / 220 | 0 | 19 (31) | 28 (82) | 52 | 1.0 / 1.0 |
| `ambervein_day0_zero_truth` | Pure Day-0 (0 truth) | `edit` | `4000` | 239 | **78.24%** (187/239) | 26.46 / 121.6 | 176 / 250 | 0 | 19 (31) | 28 (82) | 52 | 1.0 / 1.0 |
| `ambervein_day0_zero_truth` | Pure Day-0 (0 truth) | `read` | `5500` | 239 | **78.66%** (188/239) | 26.28 / 123.18 | 175 / 220 | 0 | 9 (10) | 27 (82) | 51 | 1.0 / 1.0 |
| `ambervein_day0_zero_truth` | Pure Day-0 (0 truth) | `edit` | `5500` | 239 | **78.66%** (188/239) | 26.28 / 123.18 | 175 / 250 | 0 | 9 (10) | 27 (82) | 51 | 1.0 / 1.0 |
| `fd` | Pure Day-0 (0 truth) | `read` | `4000` | 25 | **4.0%** (1/25) | 80.68 / 84.04 | 116 / 220 | 0 | 15 (39) | 4 (6) | 24 | 0.0 / 0.0 |
| `fd` | Pure Day-0 (0 truth) | `edit` | `4000` | 25 | **4.0%** (1/25) | 80.68 / 84.04 | 116 / 250 | 0 | 15 (39) | 4 (6) | 24 | 0.0 / 0.0 |
| `fd` | Pure Day-0 (0 truth) | `read` | `5500` | 25 | **4.0%** (1/25) | 78.16 / 81.42 | 112 / 220 | 0 | 9 (12) | 2 (2) | 24 | 0.0 / 0.0 |
| `fd` | Pure Day-0 (0 truth) | `edit` | `5500` | 25 | **4.0%** (1/25) | 78.16 / 81.42 | 112 / 250 | 0 | 9 (12) | 2 (2) | 24 | 0.0 / 0.0 |
| `httpx` | Pure Day-0 (0 truth) | `read` | `4000` | 60 | **68.33%** (41/60) | 22.57 / 71.26 | 105 / 220 | 0 | 18 (37) | 12 (21) | 0 | 0.0 / 0.0 |
| `httpx` | Pure Day-0 (0 truth) | `edit` | `4000` | 60 | **68.33%** (41/60) | 22.57 / 71.26 | 105 / 250 | 0 | 18 (37) | 12 (21) | 0 | 0.0 / 0.0 |
| `httpx` | Pure Day-0 (0 truth) | `read` | `5500` | 60 | **78.33%** (47/60) | 14.22 / 65.62 | 105 / 220 | 0 | 12 (16) | 9 (17) | 0 | 0.0 / 0.0 |
| `httpx` | Pure Day-0 (0 truth) | `edit` | `5500` | 60 | **78.33%** (47/60) | 14.22 / 65.62 | 105 / 250 | 0 | 12 (16) | 9 (17) | 0 | 0.0 / 0.0 |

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
  - `cos=0.40`: `149 tok` | synapses: `crates/ambervein-cli/src/mcp/mod.rs`(co=0,cos=0), `benchmarks/v1_1_day0/calibration_ambervein.md`(co=0,cos=0)
  - `cos=0.55`: `149 tok` | synapses: `crates/ambervein-cli/src/mcp/mod.rs`(co=0,cos=0), `benchmarks/v1_1_day0/calibration_ambervein.md`(co=0,cos=0)
- **`crates/ambervein-core/src/git_store.rs`**
  - `cos=0.40`: `244 tok` | synapses: `crates/ambervein-core/src/store/tests.rs`(co=3,cos=5070), `.agents/rules/ambervein-guardrails.md`(co=0,cos=0), `benchmarks/v1_1_day0/calibration_ambervein.md`(co=0,cos=0), `commercial_roadmap/02_git_native_storage.md`(co=0,cos=0)
  - `cos=0.55`: `248 tok` | synapses: `.agents/rules/ambervein-guardrails.md`(co=0,cos=0), `benchmarks/v1_1_day0/calibration_ambervein.md`(co=0,cos=0), `commercial_roadmap/02_git_native_storage.md`(co=0,cos=0), `overnight_reports/FIX_SUMMARY.md`(co=0,cos=0)
- **`crates/ambervein-core/src/store.rs`**
  - `cos=0.40`: `246 tok` | synapses: `crates/ambervein-core/src/git_store.rs`(co=4,cos=4961), `crates/ambervein-cli/src/mcp.rs`(co=7,cos=5012), `crates/ambervein-core/src/store/tests.rs`(co=5,cos=5241)
  - `cos=0.55`: `247 tok` | synapses: `benchmarks/v1_1_day0/calibration_ambervein.md`(co=0,cos=0), `overnight_reports/FIX_SUMMARY.md`(co=0,cos=0)
- **`web/src/api.ts`**
  - `cos=0.40`: `232 tok` | synapses: `crates/ambervein-app/src/main.rs`(co=10,cos=7312), `web/src/components/mindmap/MindMapToolbar.tsx`(co=3,cos=6708), `web/src/components/ConfirmDialog.tsx`(co=0,cos=0), `web/src/utils/desktopGuard.ts`(co=0,cos=0), `web/src/utils/linkRouting.ts`(co=0,cos=0), `web/src/components/BusinessLogicView.tsx`(co=0,cos=0), `web/src/components/CanvasNavSidebar.tsx`(co=0,cos=0), `web/src/components/FilePreviewPane.tsx`(co=0,cos=0)
  - `cos=0.55`: `232 tok` | synapses: `crates/ambervein-app/src/main.rs`(co=10,cos=7312), `web/src/components/mindmap/MindMapToolbar.tsx`(co=3,cos=6708), `web/src/components/ConfirmDialog.tsx`(co=0,cos=0), `web/src/utils/desktopGuard.ts`(co=0,cos=0), `web/src/utils/linkRouting.ts`(co=0,cos=0), `web/src/components/BusinessLogicView.tsx`(co=0,cos=0), `web/src/components/CanvasNavSidebar.tsx`(co=0,cos=0), `web/src/components/FilePreviewPane.tsx`(co=0,cos=0)

### `ambervein_day0_zero_truth`
- **`crates/ambervein-cli/src/mcp/schema.rs`**
  - `cos=0.40`: `0 tok` | synapses: (none)
  - `cos=0.55`: `0 tok` | synapses: (none)
- **`crates/ambervein-core/src/git_store.rs`**
  - `cos=0.40`: `144 tok` | synapses: `crates/ambervein-core/src/store/tests.rs`(co=3,cos=5070), `.agents/rules/ambervein-guardrails.md`(co=0,cos=0), `benchmarks/v1_1_day0/calibration_ambervein.md`(co=0,cos=0), `commercial_roadmap/02_git_native_storage.md`(co=0,cos=0), `crates/ambervein-core/src/git_ops/time_machine.rs`(co=0,cos=0), `crates/ambervein-core/src/hygiene/doc_l0/sections.rs`(co=0,cos=0), `crates/ambervein-core/src/migrations.rs`(co=0,cos=0), `crates/ambervein-core/src/storage_lock.rs`(co=0,cos=0)
  - `cos=0.55`: `145 tok` | synapses: `.agents/rules/ambervein-guardrails.md`(co=0,cos=0), `benchmarks/v1_1_day0/calibration_ambervein.md`(co=0,cos=0), `commercial_roadmap/02_git_native_storage.md`(co=0,cos=0), `crates/ambervein-core/src/git_ops/time_machine.rs`(co=0,cos=0), `crates/ambervein-core/src/hygiene/doc_l0/sections.rs`(co=0,cos=0), `crates/ambervein-core/src/migrations.rs`(co=0,cos=0), `crates/ambervein-core/src/storage_lock.rs`(co=0,cos=0), `crates/ambervein-core/src/store/projects.rs`(co=0,cos=0)
- **`crates/ambervein-core/src/store.rs`**
  - `cos=0.40`: `125 tok` | synapses: `crates/ambervein-core/src/git_store.rs`(co=4,cos=4961), `crates/ambervein-core/src/store/tests.rs`(co=5,cos=5241), `crates/ambervein-cli/src/mcp.rs`(co=7,cos=5012), `benchmarks/v1_1_day0/calibration_ambervein.md`(co=0,cos=0), `crates/ambervein-core/src/bace.rs`(co=0,cos=0), `crates/ambervein-core/src/dto.rs`(co=0,cos=0), `crates/ambervein-core/src/git_ops/checkpoints.rs`(co=0,cos=0), `crates/ambervein-core/src/git_ops/cmd.rs`(co=0,cos=0)
  - `cos=0.55`: `125 tok` | synapses: `crates/ambervein-core/src/store/tests.rs`(co=0,cos=0), `benchmarks/v1_1_day0/calibration_ambervein.md`(co=0,cos=0), `crates/ambervein-core/src/bace.rs`(co=0,cos=0), `crates/ambervein-core/src/dto.rs`(co=0,cos=0), `crates/ambervein-core/src/git_ops/checkpoints.rs`(co=0,cos=0), `crates/ambervein-core/src/git_ops/cmd.rs`(co=0,cos=0), `crates/ambervein-core/src/git_ops/hunks.rs`(co=0,cos=0), `crates/ambervein-core/src/git_ops/staging.rs`(co=0,cos=0)
- **`web/src/api.ts`**
  - `cos=0.40`: `137 tok` | synapses: `crates/ambervein-app/src/main.rs`(co=10,cos=7312), `web/src/components/mindmap/MindMapToolbar.tsx`(co=3,cos=6708), `web/src/components/BusinessLogicView.tsx`(co=0,cos=0), `web/src/components/CanvasNavSidebar.tsx`(co=0,cos=0), `web/src/components/FilePreviewPane.tsx`(co=0,cos=0), `web/src/components/GuardrailsIdeSyncDrawer.tsx`(co=0,cos=0), `web/src/components/GuardrailsView.tsx`(co=0,cos=0), `web/src/components/LedgerView.tsx`(co=0,cos=0)
  - `cos=0.55`: `137 tok` | synapses: `crates/ambervein-app/src/main.rs`(co=10,cos=7312), `web/src/components/mindmap/MindMapToolbar.tsx`(co=3,cos=6708), `web/src/components/BusinessLogicView.tsx`(co=0,cos=0), `web/src/components/CanvasNavSidebar.tsx`(co=0,cos=0), `web/src/components/FilePreviewPane.tsx`(co=0,cos=0), `web/src/components/GuardrailsIdeSyncDrawer.tsx`(co=0,cos=0), `web/src/components/GuardrailsView.tsx`(co=0,cos=0), `web/src/components/LedgerView.tsx`(co=0,cos=0)

### `fd`
- **`src/cli.rs`**
  - `cos=0.40`: `98 tok` | synapses: `src/main.rs`(co=7,cos=4375), `tests/tests.rs`(co=12,cos=5773), `src/exec/mod.rs`(co=0,cos=0), `src/filesystem.rs`(co=0,cos=0), `src/filetypes.rs`(co=0,cos=0), `src/filter/mod.rs`(co=0,cos=0)
  - `cos=0.55`: `97 tok` | synapses: `tests/tests.rs`(co=12,cos=5773), `src/exec/mod.rs`(co=0,cos=0), `src/filesystem.rs`(co=0,cos=0), `src/filetypes.rs`(co=0,cos=0), `src/filter/mod.rs`(co=0,cos=0), `src/main.rs`(co=0,cos=0)
- **`src/fmt/mod.rs`**
  - `cos=0.40`: `85 tok` | synapses: `src/exec/mod.rs`(co=4,cos=7071), `src/cli.rs`(co=0,cos=0), `src/config.rs`(co=0,cos=0), `src/main.rs`(co=0,cos=0), `src/output.rs`(co=0,cos=0), `src/fmt/input.rs`(co=0,cos=0)
  - `cos=0.55`: `85 tok` | synapses: `src/exec/mod.rs`(co=4,cos=7071), `src/cli.rs`(co=0,cos=0), `src/config.rs`(co=0,cos=0), `src/main.rs`(co=0,cos=0), `src/output.rs`(co=0,cos=0), `src/fmt/input.rs`(co=0,cos=0)

### `httpx`
- **`httpx/_client.py`**
  - `cos=0.40`: `98 tok` | synapses: `httpx/_api.py`(co=4,cos=6030), `httpx/_config.py`(co=5,cos=4545), `httpx/_transports/default.py`(co=4,cos=4020), `httpx/_main.py`(co=0,cos=0), `httpx/__version__.py`(co=0,cos=0), `httpx/_auth.py`(co=0,cos=0), `httpx/_decoders.py`(co=0,cos=0), `httpx/_exceptions.py`(co=0,cos=0)
  - `cos=0.55`: `0 tok` | synapses: (none)
- **`httpx/_decoders.py`**
  - `cos=0.40`: `61 tok` | synapses: `tests/test_decoders.py`(co=4,cos=6666), `httpx/_client.py`(co=0,cos=0), `httpx/_models.py`(co=0,cos=0), `httpx/_exceptions.py`(co=0,cos=0)
  - `cos=0.55`: `61 tok` | synapses: `tests/test_decoders.py`(co=4,cos=6666), `httpx/_client.py`(co=0,cos=0), `httpx/_models.py`(co=0,cos=0), `httpx/_exceptions.py`(co=0,cos=0)
