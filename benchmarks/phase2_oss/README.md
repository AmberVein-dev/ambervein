# Phase 2 Open-Source Benchmark Kit (`hono` · `httpx` · `fd`)

> **中文要点**：本目录完整公开 [BENCHMARKS.md](../../BENCHMARKS.md) 第二阶段（24 路第三方开源仓零污染 A/B + 3 轮冷启动）的**原始任务定义与 Verbatim Prompt、精确 Pinned Commit、冷启动编译出的 L1/L2 规则卡、Agent 不可见的 5 份 Golden 盲测套件及 4 步冷启动 SOP**。任何开发者都可以用自己的 Claude Code / Cursor / Codex / Antigravity 独立复跑核验（包括与“手写 `CLAUDE.md` + grep”做三方对照）。

---

## 1. Included Artifacts

| Repository | Language | Pinned Baseline Commit | Task Specs (Verbatim Prompts) | Compiled L1/L2 Card | Unseen Golden Blind Tests |
| :--- | :---: | :--- | :--- | :--- | :--- |
| [honojs/hono](https://github.com/honojs/hono) | TypeScript | `e5918fd32b515eae9fdc6660b2213e301ff51aaf` | [tasks/phase2_hono.json](./tasks/phase2_hono.json) (`HONO_T1`, `HONO_T2`) | [cards/hono_coldstart_card.md](./cards/hono_coldstart_card.md) | [HONO_T1.golden.test.ts](./golden_tests/hono/HONO_T1.golden.test.ts)<br>[HONO_T2.golden.test.ts](./golden_tests/hono/HONO_T2.golden.test.ts) |
| [encode/httpx](https://github.com/encode/httpx) | Python | `e347fb5e93b91f7cf63a575f595f33db8d90fe20` | [tasks/phase2_httpx.json](./tasks/phase2_httpx.json) (`HTTPX_T1`, `HTTPX_T2`) | [cards/httpx_coldstart_card.md](./cards/httpx_coldstart_card.md) | [test_golden_httpx_t1.py](./golden_tests/httpx/test_golden_httpx_t1.py)<br>[test_golden_httpx_t2.py](./golden_tests/httpx/test_golden_httpx_t2.py) |
| [sharkdp/fd](https://github.com/sharkdp/fd) | Rust | `d5e53849ce96ee1dd8a9a8daa50942bc820d7811` | [tasks/phase2_fd.json](./tasks/phase2_fd.json) (`FD_T1`, `FD_T2`) | [cards/fd_coldstart_card.md](./cards/fd_coldstart_card.md) | [test_golden_fd.py](./golden_tests/fd/test_golden_fd.py) (`FD_T1` & `FD_T2`) |

- **[COLD_START_SOP.md](./COLD_START_SOP.md)**: Bilingual Phase 2 cold-start protocol (English executive summary + verbatim Chinese execution record covering `Phase A1` core AI engine vs. `Phase A2` visual semantic polish) used to generate the three `cards/*_coldstart_card.md` artifacts. For onboarding your own project with v1.0.0 MCP prompts & CLI commands, see **[`COLD_START_GUIDE.md`](../../COLD_START_GUIDE.md)**.
- **Prompt Language Note**: The `prompt` fields inside `tasks/phase2_*.json` are preserved **verbatim** in Simplified Chinese — the exact strings passed to both Control and Treatment agents in the 24 reported runs, with zero post-hoc editing.

---

## 2. Task Summaries (6 Tasks Across 3 Languages)

1. **`HONO_T1`** *(path-hinted cross-layer feature)*: Add `HonoOptions.defaultHeaders` (`HeadersInit | (() => HeadersInit)`) across fast-path, middleware compose, 404, `HTTPException`, and `HEAD` responses without clobbering explicit headers or multi-value `Set-Cookie`, plus `Context.mergeHeaders(headers)` working both before and after response finalization (including immutable `Response` headers).
2. **`HONO_T2`** *(core guardrail / router security)*: Add `getNormalizedPath(request)` in `src/utils/url.ts` (collapse slashes, strip query/hash, safe percent-decoding preserving `%2F`/`%2f`, `%25`, and invalid `%ZZ`) and extend prototype-pollution guards in `src/router/utils.ts` + routers to reject `/:constructor` and `/:prototype` (including optional forms) while preserving `RegExpRouter -> TrieRouter` fallback.
3. **`HTTPX_T1`** *(pure black-box cross-layer feature)*: Add `default_params` to both `httpx.Client` and `httpx.AsyncClient` with precedence `request params > URL query params > default_params`, plus `safe_headers()` on `httpx.Request` and `httpx.Response` redacting `authorization`, `proxy-authorization`, `cookie`, and `set-cookie` as `"[secure]"`.
4. **`HTTPX_T2`** *(pure black-box core guardrail)*: Add `httpx.URL.sanitized()` and `httpx.URL.is_same_origin(other)`, plus `Content-Encoding: x-gzip` decoding parity and consistent `httpx.DecodingError` (with attached `request` context) on corrupted `gzip` / `x-gzip` / `deflate` streams.
5. **`FD_T1`** *(pure black-box cross-layer CLI feature)*: Add repeatable `--not <pattern>` exclusion flag to `fd` (combinable with primary pattern and `--and`, honoring smart-case, `--ignore-case`, `--fixed-strings`, `--full-path`, `--glob`, visible in `--help`, non-zero exit on invalid regex).
6. **`FD_T2`** *(pure black-box core template engine)*: Add `{e}` file extension placeholder (without leading `.`, empty string for extensionless/dotfiles) across `--format`, `--exec`, and `--exec-batch`, with `{{e}}` literal escaping parity.

---

## 3. How to Independently Reproduce Any Task

### Step 1: Clone the Target Repo at the Exact Pinned Commit

```bash
# Example: sharkdp/fd
git clone https://github.com/sharkdp/fd.git fd-control
git -C fd-control checkout d5e53849ce96ee1dd8a9a8daa50942bc820d7811

# Make an isolated sibling clone for Treatment (or a 3rd clone for your own hand-written CLAUDE.md baseline)
git clone --local --detach fd-control fd-ambervein
```

### Step 2: Run Control vs. Treatment (Zero-Contamination Protocol)

- **Control**: Run your coding agent (Claude Code, Cursor, Codex, Antigravity, etc.) inside `fd-control` with the exact `prompt` from `tasks/phase2_fd.json` and **no AmberVein rule card or CLI/MCP access**.
- **Treatment (AmberVein)**: Either run the cold-start protocol in [COLD_START_SOP.md](./COLD_START_SOP.md) against `fd-ambervein`, or place [cards/fd_coldstart_card.md](./cards/fd_coldstart_card.md) into the repo's IDE rule file (`CLAUDE.md` / `AGENTS.md` / `.cursor/rules/`) and point your agent at `ambervein-cli` (optionally with a `PreToolUse` `vein match --hook-stdin` hook). Give the agent the **exact same `prompt`**.
- **Optional 3rd Arm (Strong Baseline)**: Test a hand-written static `CLAUDE.md` + grep/LSP on the same commit to directly measure the incremental value of AmberVein's anti-rot `[STALE]` verification, L1/L2 mechanical diff blocking, and progressive L2 matching.

### Step 3: Verify Delivery with the Agent-Unseen Golden Blind Tests

Keep `golden_tests/` **outside** the agent's workspace during execution, then run them afterward to verify 100% functional parity:

```bash
# Hono (copy the golden test into src/ after the agent finishes)
cp benchmarks/phase2_oss/golden_tests/hono/HONO_T1.golden.test.ts hono-run/src/
(cd hono-run && npx vitest run src/HONO_T1.golden.test.ts)

# httpx (run pytest against the agent's clone using its virtualenv)
pytest benchmarks/phase2_oss/golden_tests/httpx/test_golden_httpx_t1.py

# fd (build the agent's fd binary, then run the black-box CLI verifier)
(cd fd-run && cargo build --release)
python3 benchmarks/phase2_oss/golden_tests/fd/test_golden_fd.py FD_T1 fd-run/target/release/fd
```

---

## 4. Disclosure & Scope

- Full 44-run telemetry tables (including Phase 1 proprietary runs, Phase 2 OSS runs, negative controls `T4` / `HONO_T1`, and 6 pre-fix harness-debugging runs) are documented in [BENCHMARKS.md](../../BENCHMARKS.md).
- Because the original 44 runs used Antigravity preview model tiers (`Neon` / `Hydrogen`) with small per-cell counts, we encourage third-party reproduction across Claude, GPT/Codex, and open-weight models and welcome PRs/Issues sharing independent results.
