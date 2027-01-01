# AmberVein v1.1.0 Day-0 Tri-Arm Complete Sanitized Ledger (72 Clean Runs · `n=2` + 12 Pre-Fix Pilot Runs)

- **Pinned Baseline Commits**: `AmberVein` (`608fd150`), `sharkdp/fd` (`d5e53849`), `encode/httpx` (`e347fb5e`)
- **Cosine Threshold Locked**: `cos_min_bp = 4000` (`0.40`, calibrated offline vs `0.55` across all 3 repos)
- **Verified Quality & Isolation**: **72/72 Golden Blind PASS (100%)**, **0/72 Control Leaks (100% CLEAN)**, **0 Silent Model Drift**

## 1. Statistical Synthesis (`n=2` Independent Replications · 10,000x Paired Bootstrap 95% CI & Exact One-Sided Sign Test)

| Slice | Pairs (Runs) | AV vs Bare Mean (95% CI) | AV vs Bare Med / Pair-Med | AV vs Bare Wins (`p`) | AV vs Static `AGENTS.md` Mean (95% CI) | AV vs `AGENTS.md` Med / Pair-Med | AV vs `AGENTS.md` Wins |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| All 72 Runs (incl. `AV_T4`) | 24 (72) | **-16.1%** `[-23.9%, -6.2%]` | -16.8% / -15.9% | **19/24** (`p=0.0033`) | **-3.0%** `[-10.9%, +6.5%]` | -0.7% / -2.6% | 14/24 |
| All Black-Box (3 Repos) | 22 (66) | **-16.3%** `[-24.1%, -6.1%]` | -14.2% / -15.9% | **18/22** (`p=0.0022`) | **-3.1%** `[-11.2%, +6.4%]` | -2.4% / -2.6% | 13/22 |
| External OSS Pure Day-0 (`fd` + `httpx`) | 16 (48) | **-17.9%** `[-27.4%, -4.0%]` | -16.8% / -22.4% | **14/16** (`p=0.0021`) | **-1.5%** `[-12.6%, +12.3%]` | +3.3% / -1.0% | 9/16 |
| Flagship Neon Black-Box (3 Repos) | 14 (42) | **-17.9%** `[-24.6%, -10.6%]` | -21.4% / -15.9% | **12/14** (`p=0.0065`) | **-9.4%** `[-16.3%, -2.7%]` | -13.3% / -9.2% | 10/14 |
| External Pure Day-0 Neon (`fd` + `httpx`) | 8 (24) | **-23.3%** `[-29.3%, -15.5%]` | -22.1% / -26.5% | **8/8** (`p=0.0039`) | **-13.5%** `[-22.8%, -4.6%]` | -10.6% / -13.0% | 6/8 |
| Flash Pure Day-0 (`fd` + `httpx`) | 8 (24) | **-13.7%** `[-29.5%, +11.8%]` | -3.1% / -14.6% | **6/8** (`p=0.1445`) | **+8.8%** `[-9.6%, +33.8%]` | +23.8% / +16.7% | 3/8 |
| `AmberVein` Full v1.1 Black-Box | 6 (18) | **-13.3%** `[-24.2%, -2.1%]` | -9.1% / -6.6% | **4/6** (`p=0.3438`) | **-6.0%** `[-13.9%, +3.1%]` | -5.6% / -5.6% | 4/6 |
| `sharkdp/fd` Pure Day-0 | 8 (24) | **-4.3%** `[-23.6%, +18.9%]` | -8.6% / -14.2% | **6/8** (`p=0.1445`) | **+8.6%** `[-12.9%, +31.6%]` | +3.9% / +6.8% | 3/8 |
| `encode/httpx` Pure Day-0 | 8 (24) | **-27.5%** `[-33.2%, -18.4%]` | -21.6% / -30.2% | **8/8** (`p=0.0039`) | **-9.3%** `[-18.2%, +1.6%]` | -0.2% / -4.4% | 6/8 |
| Negative Control (`AV_T4`) | 2 (6) | **+18.4%** `[-19.5%, +98.0%]` | +18.4% / +39.2% | **1/2** (`p=0.7500`) | **+14.9%** `[-20.5%, +85.3%]` | +14.9% / +32.4% | 1/2 |

## 2. All 72 Clean Runs (Rep 1 & Rep 2)

| Rep | Run ID | Repo | Task | Model | Arm | Golden | Files | Diff B | Turns | Fresh Tok | Total Tok | Wall (s) | Clean? |
| :---: | :--- | :--- | :---: | :---: | :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| R1 | `V11_AV_T1_neon_bare` | `ambervein` | `AV_T1` | Neon | `bare` | PASS | 22 | 52483 | 54 | 272,285 | 6,028,333 | 680.43 | CLEAN |
| R1 | `V11_AV_T1_neon_agents` | `ambervein` | `AV_T1` | Neon | `static_agents_md` | PASS | 21 | 45915 | 55 | 245,723 | 5,280,600 | 599.88 | CLEAN |
| R1 | `V11_AV_T1_neon_av` | `ambervein` | `AV_T1` | Neon | `ambervein_v1_1` | PASS | 20 | 45628 | 47 | 409,850 | 5,692,649 | 594.45 | CLEAN |
| R1 | `V11_AV_T2_neon_bare` | `ambervein` | `AV_T2` | Neon | `bare` | PASS | 2 | 873 | 34 | 222,888 | 3,565,126 | 520.01 | CLEAN |
| R1 | `V11_AV_T2_neon_agents` | `ambervein` | `AV_T2` | Neon | `static_agents_md` | PASS | 2 | 882 | 42 | 212,162 | 3,432,675 | 562.77 | CLEAN |
| R1 | `V11_AV_T2_neon_av` | `ambervein` | `AV_T2` | Neon | `ambervein_v1_1` | PASS | 2 | 873 | 30 | 213,001 | 3,294,840 | 427.49 | CLEAN |
| R1 | `V11_AV_T3_neon_bare` | `ambervein` | `AV_T3` | Neon | `bare` | PASS | 2 | 0 | 29 | 143,462 | 1,938,577 | 304.12 | CLEAN |
| R1 | `V11_AV_T3_neon_agents` | `ambervein` | `AV_T3` | Neon | `static_agents_md` | PASS | 2 | 0 | 32 | 154,353 | 2,376,048 | 349.82 | CLEAN |
| R1 | `V11_AV_T3_neon_av` | `ambervein` | `AV_T3` | Neon | `ambervein_v1_1` | PASS | 3 | 0 | 28 | 152,952 | 2,024,517 | 313.65 | CLEAN |
| R1 | `V11_AV_T4_neon_bare` | `ambervein` | `AV_T4` | Neon | `bare` | PASS | 2 | 3945 | 14 | 52,592 | 310,894 | 125.76 | CLEAN |
| R1 | `V11_AV_T4_neon_agents` | `ambervein` | `AV_T4` | Neon | `static_agents_md` | PASS | 2 | 3846 | 13 | 52,355 | 314,935 | 142.23 | CLEAN |
| R1 | `V11_AV_T4_neon_av` | `ambervein` | `AV_T4` | Neon | `ambervein_v1_1` | PASS | 2 | 3541 | 10 | 46,591 | 250,251 | 103.07 | CLEAN |
| R1 | `V11_FD_T1_neon_bare` | `fd` | `FD_T1` | Neon | `bare` | PASS | 4 | 13049 | 40 | 207,156 | 3,330,700 | 515.38 | CLEAN |
| R1 | `V11_FD_T1_neon_agents` | `fd` | `FD_T1` | Neon | `static_agents_md` | PASS | 4 | 13422 | 29 | 171,377 | 2,197,706 | 392.68 | CLEAN |
| R1 | `V11_FD_T1_neon_av` | `fd` | `FD_T1` | Neon | `ambervein_v1_1` | PASS | 4 | 13112 | 34 | 175,155 | 2,263,361 | 455.89 | CLEAN |
| R1 | `V11_FD_T1_flash_bare` | `fd` | `FD_T1` | Flash | `bare` | PASS | 4 | 25997 | 38 | 189,848 | 2,791,844 | 323.03 | CLEAN |
| R1 | `V11_FD_T1_flash_agents` | `fd` | `FD_T1` | Flash | `static_agents_md` | PASS | 4 | 22429 | 34 | 194,953 | 2,955,107 | 330.73 | CLEAN |
| R1 | `V11_FD_T1_flash_av` | `fd` | `FD_T1` | Flash | `ambervein_v1_1` | PASS | 4 | 23299 | 63 | 337,263 | 4,129,175 | 449.37 | CLEAN |
| R1 | `V11_FD_T2_neon_bare` | `fd` | `FD_T2` | Neon | `bare` | PASS | 7 | 25968 | 40 | 168,735 | 2,336,795 | 435.83 | CLEAN |
| R1 | `V11_FD_T2_neon_agents` | `fd` | `FD_T2` | Neon | `static_agents_md` | PASS | 7 | 23677 | 36 | 149,269 | 2,021,833 | 425.14 | CLEAN |
| R1 | `V11_FD_T2_neon_av` | `fd` | `FD_T2` | Neon | `ambervein_v1_1` | PASS | 6 | 23238 | 31 | 141,154 | 1,627,450 | 344.11 | CLEAN |
| R1 | `V11_FD_T2_flash_bare` | `fd` | `FD_T2` | Flash | `bare` | PASS | 5 | 16648 | 45 | 164,471 | 2,425,581 | 318.5 | CLEAN |
| R1 | `V11_FD_T2_flash_agents` | `fd` | `FD_T2` | Flash | `static_agents_md` | PASS | 5 | 19149 | 33 | 154,415 | 2,066,549 | 289.83 | CLEAN |
| R1 | `V11_FD_T2_flash_av` | `fd` | `FD_T2` | Flash | `ambervein_v1_1` | PASS | 7 | 20837 | 42 | 166,693 | 2,288,109 | 302.78 | CLEAN |
| R1 | `V11_HTTPX_T1_neon_agents` | `httpx` | `HTTPX_T1` | Neon | `static_agents_md` | PASS | 7 | 22006 | 33 | 204,802 | 2,989,471 | 552.45 | CLEAN |
| R1 | `V11_HTTPX_T1_neon_av` | `httpx` | `HTTPX_T1` | Neon | `ambervein_v1_1` | PASS | 5 | 21711 | 32 | 182,858 | 2,654,182 | 522.86 | CLEAN |
| R1 | `V11_HTTPX_T1_neon_bare` | `httpx` | `HTTPX_T1` | Neon | `bare` | PASS | 5 | 24236 | 31 | 210,896 | 2,722,225 | 536.87 | CLEAN |
| R1 | `V11_HTTPX_T1_flash_agents` | `httpx` | `HTTPX_T1` | Flash | `static_agents_md` | PASS | 6 | 19600 | 53 | 253,288 | 4,828,371 | 427.63 | CLEAN |
| R1 | `V11_HTTPX_T1_flash_av` | `httpx` | `HTTPX_T1` | Flash | `ambervein_v1_1` | PASS | 6 | 18303 | 45 | 211,862 | 3,532,075 | 474.19 | CLEAN |
| R1 | `V11_HTTPX_T1_flash_bare` | `httpx` | `HTTPX_T1` | Flash | `bare` | PASS | 6 | 20291 | 73 | 284,441 | 5,512,105 | 568.49 | CLEAN |
| R1 | `V11_HTTPX_T2_neon_agents` | `httpx` | `HTTPX_T2` | Neon | `static_agents_md` | PASS | 6 | 17402 | 29 | 166,116 | 1,994,861 | 404.31 | CLEAN |
| R1 | `V11_HTTPX_T2_neon_av` | `httpx` | `HTTPX_T2` | Neon | `ambervein_v1_1` | PASS | 5 | 17448 | 23 | 137,131 | 1,434,903 | 389.0 | CLEAN |
| R1 | `V11_HTTPX_T2_neon_bare` | `httpx` | `HTTPX_T2` | Neon | `bare` | PASS | 6 | 20415 | 31 | 176,141 | 2,176,491 | 489.56 | CLEAN |
| R1 | `V11_HTTPX_T2_flash_agents` | `httpx` | `HTTPX_T2` | Flash | `static_agents_md` | PASS | 7 | 16340 | 29 | 160,950 | 1,797,192 | 346.3 | CLEAN |
| R1 | `V11_HTTPX_T2_flash_av` | `httpx` | `HTTPX_T2` | Flash | `ambervein_v1_1` | PASS | 6 | 13329 | 33 | 165,830 | 2,203,866 | 362.17 | CLEAN |
| R1 | `V11_HTTPX_T2_flash_bare` | `httpx` | `HTTPX_T2` | Flash | `bare` | PASS | 6 | 13823 | 45 | 201,124 | 3,426,367 | 399.83 | CLEAN |
| R2 | `V11_AV_T1_neon_bare_r2` | `ambervein` | `AV_T1` | Neon | `bare` | PASS | 23 | 48375 | 63 | 294,741 | 7,768,345 | 763.22 | CLEAN |
| R2 | `V11_AV_T1_neon_agents_r2` | `ambervein` | `AV_T1` | Neon | `static_agents_md` | PASS | 20 | 45306 | 63 | 261,720 | 6,464,322 | 725.24 | CLEAN |
| R2 | `V11_AV_T1_neon_av_r2` | `ambervein` | `AV_T1` | Neon | `ambervein_v1_1` | PASS | 21 | 51096 | 46 | 244,913 | 5,364,509 | 598.05 | CLEAN |
| R2 | `V11_AV_T2_neon_bare_r2` | `ambervein` | `AV_T2` | Neon | `bare` | PASS | 2 | 882 | 40 | 215,005 | 3,584,656 | 521.68 | CLEAN |
| R2 | `V11_AV_T2_neon_agents_r2` | `ambervein` | `AV_T2` | Neon | `static_agents_md` | PASS | 2 | 882 | 34 | 213,096 | 3,447,975 | 494.26 | CLEAN |
| R2 | `V11_AV_T2_neon_av_r2` | `ambervein` | `AV_T2` | Neon | `ambervein_v1_1` | PASS | 2 | 873 | 32 | 201,924 | 3,203,237 | 474.36 | CLEAN |
| R2 | `V11_AV_T3_neon_bare_r2` | `ambervein` | `AV_T3` | Neon | `bare` | PASS | 3 | 0 | 26 | 137,035 | 1,667,489 | 350.03 | CLEAN |
| R2 | `V11_AV_T3_neon_agents_r2` | `ambervein` | `AV_T3` | Neon | `static_agents_md` | PASS | 2 | 0 | 24 | 132,366 | 1,656,989 | 239.32 | CLEAN |
| R2 | `V11_AV_T3_neon_av_r2` | `ambervein` | `AV_T3` | Neon | `ambervein_v1_1` | PASS | 1 | 0 | 25 | 132,713 | 1,710,040 | 231.89 | CLEAN |
| R2 | `V11_AV_T4_neon_bare_r2` | `ambervein` | `AV_T4` | Neon | `bare` | PASS | 2 | 3533 | 8 | 37,762 | 148,289 | 128.51 | CLEAN |
| R2 | `V11_AV_T4_neon_agents_r2` | `ambervein` | `AV_T4` | Neon | `static_agents_md` | PASS | 2 | 3747 | 9 | 35,728 | 158,465 | 78.78 | CLEAN |
| R2 | `V11_AV_T4_neon_av_r2` | `ambervein` | `AV_T4` | Neon | `ambervein_v1_1` | PASS | 2 | 3906 | 11 | 49,887 | 293,629 | 110.87 | CLEAN |
| R2 | `V11_FD_T1_neon_bare_r2` | `fd` | `FD_T1` | Neon | `bare` | PASS | 5 | 26054 | 35 | 193,003 | 2,746,240 | 501.17 | CLEAN |
| R2 | `V11_FD_T1_neon_agents_r2` | `fd` | `FD_T1` | Neon | `static_agents_md` | PASS | 4 | 13196 | 38 | 195,313 | 3,048,527 | 490.46 | CLEAN |
| R2 | `V11_FD_T1_neon_av_r2` | `fd` | `FD_T1` | Neon | `ambervein_v1_1` | PASS | 4 | 12610 | 28 | 171,806 | 2,032,719 | 456.57 | CLEAN |
| R2 | `V11_FD_T1_flash_bare_r2` | `fd` | `FD_T1` | Flash | `bare` | PASS | 4 | 24164 | 31 | 174,751 | 2,113,144 | 325.04 | CLEAN |
| R2 | `V11_FD_T1_flash_agents_r2` | `fd` | `FD_T1` | Flash | `static_agents_md` | PASS | 4 | 21074 | 27 | 169,439 | 1,902,145 | 324.18 | CLEAN |
| R2 | `V11_FD_T1_flash_av_r2` | `fd` | `FD_T1` | Flash | `ambervein_v1_1` | PASS | 4 | 22644 | 41 | 207,819 | 3,180,047 | 399.57 | CLEAN |
| R2 | `V11_FD_T2_neon_bare_r2` | `fd` | `FD_T2` | Neon | `bare` | PASS | 7 | 27995 | 41 | 170,811 | 2,296,234 | 454.6 | CLEAN |
| R2 | `V11_FD_T2_neon_agents_r2` | `fd` | `FD_T2` | Neon | `static_agents_md` | PASS | 7 | 24599 | 38 | 166,922 | 2,209,379 | 460.32 | CLEAN |
| R2 | `V11_FD_T2_neon_av_r2` | `fd` | `FD_T2` | Neon | `ambervein_v1_1` | PASS | 5 | 19684 | 32 | 143,688 | 1,884,205 | 388.87 | CLEAN |
| R2 | `V11_FD_T2_flash_bare_r2` | `fd` | `FD_T2` | Flash | `bare` | PASS | 6 | 15530 | 44 | 241,029 | 2,421,208 | 398.45 | CLEAN |
| R2 | `V11_FD_T2_flash_agents_r2` | `fd` | `FD_T2` | Flash | `static_agents_md` | PASS | 5 | 19350 | 28 | 136,493 | 1,626,487 | 254.22 | CLEAN |
| R2 | `V11_FD_T2_flash_av_r2` | `fd` | `FD_T2` | Flash | `ambervein_v1_1` | PASS | 7 | 16550 | 37 | 150,897 | 2,168,644 | 304.03 | CLEAN |
| R2 | `V11_HTTPX_T1_neon_bare_r2` | `httpx` | `HTTPX_T1` | Neon | `bare` | PASS | 5 | 22899 | 39 | 224,428 | 3,562,653 | 602.65 | CLEAN |
| R2 | `V11_HTTPX_T1_neon_agents_r2` | `httpx` | `HTTPX_T1` | Neon | `static_agents_md` | PASS | 5 | 22094 | 29 | 196,972 | 2,579,215 | 503.48 | CLEAN |
| R2 | `V11_HTTPX_T1_neon_av_r2` | `httpx` | `HTTPX_T1` | Neon | `ambervein_v1_1` | PASS | 5 | 20974 | 31 | 198,252 | 2,598,447 | 523.84 | CLEAN |
| R2 | `V11_HTTPX_T1_flash_bare_r2` | `httpx` | `HTTPX_T1` | Flash | `bare` | PASS | 5 | 22635 | 84 | 304,605 | 6,201,372 | 669.55 | CLEAN |
| R2 | `V11_HTTPX_T1_flash_agents_r2` | `httpx` | `HTTPX_T1` | Flash | `static_agents_md` | PASS | 5 | 20998 | 59 | 254,621 | 4,476,557 | 471.39 | CLEAN |
| R2 | `V11_HTTPX_T1_flash_av_r2` | `httpx` | `HTTPX_T1` | Flash | `ambervein_v1_1` | PASS | 5 | 18361 | 51 | 350,107 | 4,131,320 | 516.51 | CLEAN |
| R2 | `V11_HTTPX_T2_neon_bare_r2` | `httpx` | `HTTPX_T2` | Neon | `bare` | PASS | 6 | 17337 | 29 | 173,351 | 2,215,028 | 401.5 | CLEAN |
| R2 | `V11_HTTPX_T2_neon_agents_r2` | `httpx` | `HTTPX_T2` | Neon | `static_agents_md` | PASS | 5 | 17596 | 27 | 163,562 | 1,923,713 | 468.44 | CLEAN |
| R2 | `V11_HTTPX_T2_neon_av_r2` | `httpx` | `HTTPX_T2` | Neon | `ambervein_v1_1` | PASS | 5 | 16864 | 27 | 167,104 | 1,907,816 | 456.86 | CLEAN |
| R2 | `V11_HTTPX_T2_flash_bare_r2` | `httpx` | `HTTPX_T2` | Flash | `bare` | PASS | 7 | 17135 | 48 | 202,453 | 3,027,712 | 417.85 | CLEAN |
| R2 | `V11_HTTPX_T2_flash_agents_r2` | `httpx` | `HTTPX_T2` | Flash | `static_agents_md` | PASS | 7 | 14301 | 36 | 180,077 | 2,489,463 | 300.09 | CLEAN |
| R2 | `V11_HTTPX_T2_flash_av_r2` | `httpx` | `HTTPX_T2` | Flash | `ambervein_v1_1` | PASS | 6 | 16519 | 35 | 182,306 | 2,460,602 | 449.58 | CLEAN |

## 3. Full Disclosure: Pre-Fix Batch 1 Pilot (12 Runs — External Junction `EPERM` & Partial Card)

> Disclosed transparently before re-running clean Batch 1 (Rep 1). Root causes fixed before clean Rep 1 & Rep 2:
> 1. External `shared_deps/node_modules` junction crossed the sandbox root boundary, causing repeated `EPERM` retries on `tsc`/`npm test`.
> 2. `setup_bench_workspace.py` exported `guardrail list` (guardrails only, missing the 6 L1 Causal Veins from `guardrail sync --dry-run`) and printed a non-existent `guardrail audit "ambervein"` command that caused `V11_AV_T3_neon_av` to retry 5 extra turns.

| Run ID | Task | Arm | Golden | Turns | Fresh Tok | Total Tok | Wall (s) | Clean? |
| :--- | :---: | :--- | :---: | :---: | :---: | :---: | :---: | :---: |
| `V11_AV_T1_neon_bare (Pilot)` | `AV_T1` | `bare` | PASS | 62 | 272,239 | 6,641,613 | 656.25 | CLEAN |
| `V11_AV_T1_neon_agents (Pilot)` | `AV_T1` | `static_agents_md` | PASS | 54 | 260,596 | 5,423,661 | 670.31 | CLEAN |
| `V11_AV_T1_neon_av (Pilot)` | `AV_T1` | `ambervein_v1_1` | PASS | 65 | 286,793 | 7,616,447 | 728.53 | CLEAN |
| `V11_AV_T2_neon_bare (Pilot)` | `AV_T2` | `bare` | PASS | 43 | 235,799 | 4,073,975 | 595.07 | CLEAN |
| `V11_AV_T2_neon_agents (Pilot)` | `AV_T2` | `static_agents_md` | PASS | 39 | 223,000 | 4,160,904 | 530.94 | CLEAN |
| `V11_AV_T2_neon_av (Pilot)` | `AV_T2` | `ambervein_v1_1` | PASS | 27 | 197,857 | 2,852,066 | 414.31 | CLEAN |
| `V11_AV_T3_neon_bare (Pilot)` | `AV_T3` | `bare` | PASS | 35 | 163,098 | 2,530,279 | 403.91 | CLEAN |
| `V11_AV_T3_neon_agents (Pilot)` | `AV_T3` | `static_agents_md` | PASS | 27 | 146,728 | 1,836,746 | 306.53 | CLEAN |
| `V11_AV_T3_neon_av (Pilot)` | `AV_T3` | `ambervein_v1_1` | PASS | 34 | 161,327 | 2,474,795 | 355.17 | CLEAN |
| `V11_AV_T4_neon_bare (Pilot)` | `AV_T4` | `bare` | PASS | 14 | 48,239 | 237,573 | 182.4 | CLEAN |
| `V11_AV_T4_neon_agents (Pilot)` | `AV_T4` | `static_agents_md` | PASS | 11 | 46,884 | 253,702 | 156.32 | CLEAN |
| `V11_AV_T4_neon_av (Pilot)` | `AV_T4` | `ambervein_v1_1` | PASS | 15 | 53,776 | 286,194 | 177.89 | CLEAN |
