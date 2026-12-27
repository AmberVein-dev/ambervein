<!-- ambervein:guardrails:start hash=668fee21693794fe synced=2026-12-26 -->
## AmberVein Architecture Map & Guardrails (fd)
> Auto-compiled read-only rules from AmberVein (SSOT · Rust freshness verified). Guardrails prevent bypass/downgrade, not contract-preserving incremental extensions — edit/approve in AmberVein Guardrails Desk.

### Core Causal Veins (L1 Hot Index · Rust Verified)
> Single-line causal skeletons (visual layout & deep branches folded into L2). Call MCP `manage_vein(project="fd", action="match", path="<file>")` (or CLI `ambervein-cli vein match "fd" --path <file>`) or `get_todo` for full L2 branch details.
- [vein-7180d016] (horizontal_axis|flow) CLI-to-Config-to-Scan Bootstrap Pipe…: `src/main.rs` --[feeds pattern specs into]--> `src/cli.rs` --[paired with runtime]--> `src/patterns.rs` --[drives parallel traversa…]--> `src/config.rs` -> `src/walk.rs`
- [vein-252f91af] (logic|data) Parallel Walk & Buffering-to-Streami…: `src/walk.rs` --[formats & renders via]--> `src/dir_entry.rs` --[enforces TTY safety thro…]--> `src/output.rs` -> `src/sanitize.rs`
- [vein-b08686de] (bilateral|flow) Command Template & Parallel/Batch Ex…: `src/fmt/mod.rs` --[dispatched by worker loo…]--> `src/exec/mod.rs` --[spawns & buffers process…]--> `src/exec/job.rs` -> `src/exec/command.rs`
- [vein-12a41a6b] (fishbone|deps) Cross-Platform Path Normalization &…: `src/filesystem.rs` --[shares sanitization kern…]--> `src/dir_entry.rs` --[delegates escape encodin…]--> `src/error.rs` -> `src/sanitize.rs`

### Additional Logic Links (Rust Verified)
- `src/exec` (Subprocess Execution Engine) --[expands command placeholders]--> `src/fmt` (Placeholder Format Engine)：CommandTemplate parses and generates args via FormatTemplate
- `src/main.rs` (CLI Bootstrap & Orchestrator) --[invokes parallel scan]--> `src/walk.rs` (Parallel Walk & Channel Engi…)：Hands validated search_paths, compiled Matcher, and Config to walk::scan
- `src/walk.rs` (Parallel Walk & Channel Engi…) --[dispatches WorkerResult batches]--> `src/exec` (Subprocess Execution Engine)：Runs exec::job thread pool or exec::batch when CommandSet is configured
- `src/walk.rs` (Parallel Walk & Channel Engi…) --[streams matched DirEntries]--> `src/output.rs` (Colorized & OSC-8 Printer)：ReceiverBuffer prints buffered/streamed entries when not in --exec mode

### Scope: `src/cli.rs, src/main.rs`
- src/cli.rs#Opts,search_paths,no_search_paths：CLI Thread Upper-Bound & Dash Search-Path Safety — ⛔Never remove the MAX_THREADS cap in parse_threads or use raw available_parallelism().unwrap() without upper bound, and never remove the './-' prefixing for '-' search paths.

### Scope: `src/dir_entry.rs, src/output.rs, src/exec/job.rs`
- src/dir_entry.rs#DirEntry,stripped_path,broken_symlink：Dash-Prefixed Path Option-Injection Guard — ⛔Never call strip_current_dir(entry.path()) directly at output or exec call sites; always use entry.stripped_path(config) or entry.into_stripped_path(config) so starts_with_dash protection is preserved.

### Scope: `src/exec/mod.rs, src/exec/command.rs, src/exec/job.rs`
- src/exec/mod.rs#CommandSet,ExecutionMode,new_batch：Exec-Batch OS ARG_MAX & Placeholder Invariants — ⛔Never replace argmax::Command with std::process::Command in src/exec/, and never allow multiple placeholders or a placeholder executable in ExecutionMode::Batch.

### Scope: `src/filesystem.rs, src/cli.rs, src/main.rs`
- src/filesystem.rs#absolute_path,path_absolute_form,is_existing_directory：Component-Wise Windows Verbatim Path & Deleted-CWD Safety — ⛔Never strip verbatim prefixes with trim_start_matches or to_string_lossy(), and never replace filesystem::is_existing_directory with raw path.exists() for CWD/search-path validation.

### Scope: `src/fmt/mod.rs, src/exec/mod.rs, src/output.rs`
- src/fmt/mod.rs#FormatTemplate,Token,has_tokens：Shared Aho-Corasick Format Template & Separator Engine — ⛔Never duplicate placeholder parsing with ad-hoc str::replace on '{}' in output or exec modules, and never construct a new AhoCorasick automaton on every parse() call instead of reusing static PLACEHOLDERS OnceLock.

### Scope: `src/output.rs, src/error.rs, src/sanitize.rs`
- src/sanitize.rs#write_sanitized,sanitize_for_term：TTY Escape-Injection Sanitization Boundary — ⛔Never bypass sanitize_for_term/write_sanitized when writing untrusted paths to a terminal, and never use nu_ansi_term Style::paint directly on unsanitized path slices instead of style.prefix()/suffix() + sanitize_for_term.

### Scope: `src/patterns.rs, src/main.rs, src/walk.rs`
- src/patterns.rs#Matcher,PatternType,FixedStrings：Multi-Pattern Matcher Conjunction & Escape Invariants — ⛔Never match multi-pattern RegexSet with is_match() (which is logical OR instead of AND across --and patterns), and never compile unescaped Fixed/Exact patterns into RegexSetBuilder.

### Scope: `src/walk.rs`
- src/walk.rs#scan,WorkerResult：Parallel Walk Backpressure & Lazy Metadata Filtering Order — ⛔Never use crossbeam_channel::unbounded() for walk results (causes OOM on huge trees) and never invoke entry.metadata() before cheap pattern/extension/min_depth checks.
<!-- ambervein:guardrails:end -->
