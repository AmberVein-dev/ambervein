# fd Repository Guide (Static AGENTS.md Baseline)

`fd` is a fast, user-friendly Rust CLI alternative to `find`.

## Architecture & Module Map

- `src/main.rs` — CLI bootstrap: parses `Opts`, resolves search paths, compiles pattern matchers, constructs `Config`, and invokes `walk::scan`.
- `src/cli.rs` — `clap` derive definitions (`Opts`), CLI flag validation, help text, thread count caps, and search path parsing.
- `src/config.rs` — Runtime immutable `Config` passed into parallel workers, output formatting, and command execution.
- `src/patterns.rs` (and regex/glob builders in `src/main.rs` / `src/regex_helper.rs`) — Pattern compilation (`--glob`, `--fixed-strings`, smart-case / `--ignore-case`, `--and` multi-pattern matching).
- `src/walk.rs` — Parallel directory traversal (`ignore::WalkBuilder`), bounded result channel, lazy metadata filtering, and dispatch to output or `--exec` / `--exec-batch`.
- `src/dir_entry.rs` — `DirEntry` wrapper, path stripping (`stripped_path` / `into_stripped_path` preserving dash-prefixed path safety), and metadata helpers.
- `src/fmt/mod.rs` (and `src/fmt/input.rs`) — Placeholder format template engine (`FormatTemplate`, `Token`, Aho-Corasick placeholder parsing, `{{...}}` escaping) shared by `--format`, `--exec`, and `--exec-batch`.
- `src/exec/mod.rs`, `src/exec/command.rs`, `src/exec/job.rs`, `src/exec/batch.rs` — Subprocess command template expansion and parallel/batch execution (`argmax::Command` for OS `ARG_MAX` safety).
- `src/output.rs` & `src/sanitize.rs` — Colorized / formatted printing and TTY escape sanitization.
- `src/filesystem.rs` — Cross-platform path normalization and directory existence helpers.
- `tests/` — Integration test suite (`tests/tests.rs`, `tests/testenv/`).

## Key Engineering Conventions

1. **Multi-Pattern Semantics**: `--and` requires all patterns to match; do not conflate logical AND with `RegexSet::is_match` (which is logical OR). Preserve consistent smart-case, `--ignore-case`, `--fixed-strings`, `--full-path`, and `--glob` flags across all pattern options.
2. **Shared Template Engine**: Placeholder expansion (`{}`, `{/}`, `{//}`, `{.}`, `{/.}`, etc.) must live in `src/fmt/` so `--format`, `--exec`, and `--exec-batch` stay 100% consistent including `{{...}}` literal escaping and Windows/Unix path handling.
3. **Path & Exec Safety**: Keep `entry.stripped_path(config)` dash-prefix protection, `argmax::Command` batch limits, and `sanitize_for_term` output safety intact.
4. **CLI Exit Codes**: Invalid regex/pattern errors should return a clean error message and non-zero exit code matching existing pattern validation.

## Verification Commands

- Unit & integration tests: `cargo test`
- Release binary build: `cargo build --release`
