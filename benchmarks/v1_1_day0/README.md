# AmberVein v1.1.0 Day-0 Tri-Arm Blind Benchmark Kit (3 Repos · 72 Clean Runs · `n=2`)

> **中文摘要**：本目录完整公开 `v1.1.0` 发版硬闸门（`todo-d893f964`）的**三组对照盲测结果（72 路清洁双重复 + 12 路修前 Pilot 全量透明披露）与全部可复现资产**——包括 **8 道原始任务条目（Verbatim Prompts）**、**3 份专家级静态 `AGENTS.md` 原文（Arm B 强对手）**、**AmberVein 编译 L1/L2 规则卡（Arm C）**、**Agent 不可见的 Golden 盲测套件**、**3 仓离线零 Token `cos=0.40 vs 0.55` 校准数据**、**72 路完整脱敏原始台账（含 95% Bootstrap CI 与 Exact Sign Test）** 以及一键复跑脚本。

---

## 1. Included Reproducibility Assets (Direct Links)

| Asset Type | `AmberVein` (Rust + TS) | `sharkdp/fd` (Rust) | `encode/httpx` (Python) |
| :--- | :--- | :--- | :--- |
| **Pinned Baseline Commit** | `608fd150` | `d5e53849ce96ee1dd8a9a8daa50942bc820d7811` | `e347fb5e93b91f7cf63a575f595f33db8d90fe20` |
| **Arm C Mode** | `v1_1_full` (L1/L2 Card + Neural Slice) | **`day0_zero_coldstart`** (0 guardrails / 0 veins / 0 docs) | **`day0_zero_coldstart`** (0 guardrails / 0 veins / 0 docs) |
| **Verbatim Task Prompts** | [tasks/v11_ambervein.json](./tasks/v11_ambervein.json) (`AV_T1`–`AV_T4`) | [../phase2_oss/tasks/phase2_fd.json](../phase2_oss/tasks/phase2_fd.json) (`FD_T1`–`FD_T2`) | [../phase2_oss/tasks/phase2_httpx.json](../phase2_oss/tasks/phase2_httpx.json) (`HTTPX_T1`–`HTTPX_T2`) |
| **Arm B: Expert Static `AGENTS.md`** | [baselines/ambervein_AGENTS.md](./baselines/ambervein_AGENTS.md) | [baselines/fd_AGENTS.md](./baselines/fd_AGENTS.md) | [baselines/httpx_AGENTS.md](./baselines/httpx_AGENTS.md) |
| **Arm C: Compiled L1/L2 Card** | [cards/ambervein_v1_1_compiled_card.md](./cards/ambervein_v1_1_compiled_card.md) | *(None — Pure Day-0 offline neural slices only)* | *(None — Pure Day-0 offline neural slices only)* |
| **Agent-Unseen Golden Blind Tests** | [golden_tests/ambervein/verify_ambervein_golden.py](./golden_tests/ambervein/verify_ambervein_golden.py) | [../phase2_oss/golden_tests/fd/test_golden_fd.py](../phase2_oss/golden_tests/fd/test_golden_fd.py) | [test_golden_httpx_t1.py](../phase2_oss/golden_tests/httpx/test_golden_httpx_t1.py), [t2](../phase2_oss/golden_tests/httpx/test_golden_httpx_t2.py) |
| **3-Repo Offline Calibration (`cos=0.40` vs `0.55`)** | [results/calibration_3repos.md](./results/calibration_3repos.md) · [JSON](./results/calibration_3repos.json) | *(included)* | *(included)* |
| **72-Run Clean Ledger + 12-Run Pilot** | [results/v1_1_72run_ledger.md](./results/v1_1_72run_ledger.md) · [JSON](./results/v1_1_72run_summary.json) | *(included)* | *(included)* |

### Harness Scripts (`scripts/`)
- [manifest.json](./manifest.json) — 36-run (12 waves × 3 concurrent paired arms) benchmark manifest & gate thresholds
- [scripts/calibrate_cos.py](./scripts/calibrate_cos.py) — Zero-LLM-token offline `cos=0.40` vs `0.55` & `T4 = 0 tok` silence-gate calibrator
- [scripts/verify_clean_env.py](./scripts/verify_clean_env.py) — Zero-contamination pre-flight auditor
- [scripts/setup_bench_workspace.py](./scripts/setup_bench_workspace.py) — Per-run isolated clone, cache, `AGENTS.md`, and Day-0 PreToolUse hook scaffolder
- [scripts/workflow_runner.py](./scripts/workflow_runner.py) — Antigravity `run_workflow` concurrent tri-arm orchestrator
- [scripts/score_and_sanitize.py](./scripts/score_and_sanitize.py) — Automated Golden verifier, transcript leak auditor, gate adjudicator, and public redactor

---

## 2. Final 72-Run Statistical Results (`Rep 1 + Rep 2`, `n=2` per Cell)

- **Quality & Isolation**: **72/72 Golden Blind PASS (100%)**, **0/72 Control Transcript Leaks (100% CLEAN)**, **0 Silent Model Drift** (`gemini-4-neon-high` & `gemini-4-hydrogen-tiered-high`).
- **Statistical Methods**: 10,000-iteration Paired Bootstrap 95% Confidence Intervals (`seed=20261231`) and Exact One-Sided Binomial Sign Test (`p`).

| Evaluation Slice | Pairs (Runs) | **AV vs. Bare Mean (95% CI)** | **AV vs. Bare Med / Pair-Med** | **Wins (`p`)** | **AV vs. Expert `AGENTS.md` Mean (95% CI)** | **AV vs. `AGENTS.md` Med / Pair-Med** | **Wins** |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| **All 72 Runs (incl. `AV_T4`)** | 24 (72) | **-16.1%** `[-23.9%, -6.2%]` | -16.8% / -15.9% | **19/24** (`p=0.0033`) | **-3.0%** `[-11.0%, +6.5%]` | -0.7% / -2.6% | 14/24 |
| **All Black-Box (3 Repos)** | 22 (66) | **-16.3%** `[-24.1%, -6.1%]` | -14.3% / -15.9% | **18/22** (`p=0.0022`) | **-3.1%** `[-11.2%, +6.4%]` | -2.4% / -2.6% | 13/22 |
| **External OSS Pure Day-0 (`fd` + `httpx`)** | 16 (48) | **-17.9%** `[-27.4%, -4.0%]` | -16.8% / -22.4% | **14/16** (`p=0.0021`) | **-1.5%** `[-12.6%, +12.3%]` | +3.3% / -1.0% | 9/16 |
| **Flagship Neon Black-Box (3 Repos)** | 14 (42) | **-18.0%** `[-24.6%, -10.6%]` | -21.4% / -15.9% | **12/14** (`p=0.0065`) | **-9.4%** **`[-16.3%, -2.7%]`** | **-13.3%** / -9.2% | **10/14** |
| **External Pure Day-0 Neon (`fd` + `httpx`)** | 8 (24) | **-23.3%** `[-29.3%, -15.5%]` | -22.1% / -26.5% | **8/8** (`p=0.0039`) | **-13.5%** **`[-22.8%, -4.6%]`** | **-10.6%** / -13.0% | **6/8** |
| **`encode/httpx` Pure Day-0 (Py)** | 8 (24) | **-27.5%** `[-33.2%, -18.4%]` | -21.6% / -30.2% | **8/8** (`p=0.0039`) | **-9.3%** `[-18.2%, +1.6%]` | -0.2% / -4.4% | 6/8 |
| **`AmberVein` Full v1.1 Black-Box** | 6 (18) | **-13.3%** `[-24.2%, -2.1%]` | -9.1% / -6.6% | 4/6 | **-6.0%** `[-13.9%, +3.1%]` | **-5.6%** / -5.6% | 4/6 |
| **`sharkdp/fd` Pure Day-0 (Rust)** | 8 (24) | **-4.3%** `[-23.6%, +18.9%]` | -8.6% / -14.2% | 6/8 *(Neon 4/4: -27.1%)* | +8.6% *(Neon 4/4: -17.6%)* | +3.9% / +6.9% | 3/8 |
| **Negative Control (`AV_T4`, Full Card)** | 2 (6) | +18.5% *(+42k; offline slice = 0 tok)* | +18.5% | 1/2 *(Wall -15.9%)* | +14.9% *(+35k)* | +14.9% | 1/2 |

---

## 3. Offline 3-Repo Calibration Summary (`cos=0.40` vs `cos=0.55` & `T4 = 0 tok`)

Full raw tables: [results/calibration_3repos.md](./results/calibration_3repos.md).

| Repo Profile | Truth Layer | `cos_min_bp` | Files | Silence Rate | Mean Tok (All / Emitted) | Budget Violations | Co-Change Files (Edges) | CLI P95 |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| `ambervein` (edit) | Full `.ambervein/` | **`4000` (`0.40`)** | 239 | 41.42% | 93.9 / 160.3 | **0** | **20 (32)** | **1.0 ms** |
| `ambervein` (edit) | Full `.ambervein/` | `5500` (`0.55`) | 239 | 41.42% | 93.5 / 159.6 | 0 | 10 (11) | 1.0 ms |
| `ambervein_day0_zero_truth` | Pure Day-0 (0 truth) | **`4000` (`0.40`)** | 239 | **78.24%** | **26.5** / 121.6 | **0** | **19 (31)** | **1.0 ms** |
| `fd` (edit) | Pure Day-0 (0 truth) | **`4000` (`0.40`)** | 25 | 4.0% | 80.7 / 84.0 | **0** | **15 (39)** | **<1 ms** |
| `fd` (edit) | Pure Day-0 (0 truth) | `5500` (`0.55`) | 25 | 4.0% | 78.2 / 81.4 | 0 | 9 (12) | <1 ms |
| `httpx` (edit) | Pure Day-0 (0 truth) | **`4000` (`0.40`)** | 60 | **68.33%** | **22.6** / 71.3 | **0** | **18 (37)** | **<1 ms** |
| `httpx` (edit) | Pure Day-0 (0 truth) | `5500` (`0.55`) | 60 | 78.33% | 14.2 / 65.6 | 0 | 12 (16) | <1 ms |

- **`cos = 0.40` strictly dominates `0.55` across all 3 languages**: Retains **2.3×–3.2×** more real co-change edges at virtually identical token cost (`httpx/_client.py` drops from 3 cross-module co-change edges at `0.40` to `0` edges at `0.55`; `fd/src/cli.rs` loses `src/main.rs` at `0.55`; `ambervein/store.rs` loses all cross-crate co-change edges at `0.55`).
- **`T4 = 0 tok` Hard Gate**: `kanbanSearch.ts` & `kanbanSearch.test.ts` pass **16/16** checks at strictly `0 B / 0 tok`.

---

## 4. How to Independently Reproduce (Claude Code / Codex / Cursor / Antigravity)

> **Critical Anti-Contamination Rule**: Always run from a dedicated isolated `<bench_root>` directory with zero `.agents/`, `.claude/`, or global `GEMINI.md` rules active and MCP disabled (`EnableMCPTools: false`). Copy any shared `node_modules` or Python `venv` *inside* `<bench_root>/shared_deps/` rather than linking outside `<bench_root>` to avoid sandbox `EPERM`.

```bash
# 1. Clone external OSS mirrors once (outside <bench_root>)
git clone https://github.com/sharkdp/fd.git <mirrors>/fd
git clone https://github.com/encode/httpx.git <mirrors>/httpx

# 2. Run offline cos=0.40 vs 0.55 calibration across all 3 repos (0 LLM tokens)
python benchmarks/v1_1_day0/scripts/calibrate_cos.py \
  --cli target/release/ambervein-cli \
  --repo ambervein=. \
  --repo fd=<mirrors>/fd \
  --repo httpx=<mirrors>/httpx \
  --also-simulate-day0 \
  --out-json <bench_root>/calibration_3repos.json \
  --out-md <bench_root>/calibration_3repos.md

# 3. Scaffold 36 isolated per-run clones, targets, caches, AGENTS.md, and Day-0 hooks
python benchmarks/v1_1_day0/scripts/setup_bench_workspace.py \
  --bench-root <bench_root> \
  --cli target/release/ambervein-cli \
  --source-repo ambervein=. \
  --source-repo fd=<mirrors>/fd \
  --source-repo httpx=<mirrors>/httpx \
  --cos-min-bp 4000

# 4. Verify zero contamination before running any wave
python benchmarks/v1_1_day0/scripts/verify_clean_env.py --bench-root <bench_root>

# 5. Execute waves (Antigravity `workflow_runner.py` or external CLI hosts using <bench_root>/meta/<run_id>/run_spec.json)
# 6. Score Golden Blind tests, audit Control transcripts, and export sanitized artifacts
python benchmarks/v1_1_day0/scripts/score_and_sanitize.py \
  --ledger <bench_root>/run_ledger.json \
  --bench-root <bench_root> \
  --out-dir <bench_root>/public_release_artifacts
```
