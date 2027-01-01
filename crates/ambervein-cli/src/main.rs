#![recursion_limit = "256"]

mod cli_args;
mod cli_args_work;
mod cmd;
mod hook_fast;
mod mcp;
mod neural_cmd;
mod parsers;
#[cfg(test)]
mod main_tests;
#[cfg(test)]
mod main_tests_neural;

pub use parsers::{
    parse_decision, parse_dispatch_mode, parse_port, parse_priority, parse_review_lifecycle,
    parse_stage_status, parse_sync_watch, parse_todo_status, parse_triage,
};
pub(crate) use parsers::{parse_vein_layout, parse_vein_perspective};

use ambervein_core::{ProjectStore, SliceLens, SliceToolMode};
use anyhow::{bail, Result};
use clap::Parser;
use cli_args::{Cli, Commands, NeuralAction, VeinAction};
use hook_fast::{run_hook_neural_match, run_hook_stdin_match, try_fast_hook_stdin_dispatch};
use neural_cmd::{
    execute_vein_match_for_project, resolve_match_project_and_path, run_neural_build,
    run_vein_match_explain,
};
use parsers::print_out;

fn main() -> Result<()> {
    if try_fast_hook_stdin_dispatch()? {
        return Ok(());
    }
    let cli = Cli::parse();
    let store_path = cli.store.unwrap_or_else(ProjectStore::default_store_path);

    // Fast zero-ledger path for `neural build --repo <path>` (or registered project)
    if let Commands::Neural {
        action: NeuralAction::Build { ref project, ref repo },
    } = cli.command
    {
        run_neural_build(&store_path, project.as_deref(), repo.as_deref(), cli.json)?;
        return Ok(());
    }

    // Fast lock-free hot path for `vein match` (`--hook-stdin`, `--explain`, or hook `--path`):
    // avoids acquiring an exclusive OS lock or deserializing `ambervein_store.json` on hot hooks.
    if let Commands::Vein {
        action:
            VeinAction::Match {
                ref project,
                ref path_flag,
                ref path_pos,
                hook_stdin,
                ref seen_file,
                max_chars,
                ref tool_mode,
                ref lens,
                explain,
                ref repo,
                cos_min_bp,
            },
    } = cli.command
    {
        let parsed_tool_mode = SliceToolMode::parse_opt(tool_mode);
        let parsed_lens = lens
            .as_deref()
            .map(SliceLens::parse_opt)
            .unwrap_or(SliceLens::Auto);
        if explain {
            let (proj_opt, target_path) = resolve_match_project_and_path(
                project.as_deref(),
                path_flag.as_deref(),
                path_pos.as_deref(),
                repo.is_some(),
            );
            let Some(target_path) = target_path else {
                bail!("Missing target path for `--explain`: pass --path <PATH> or a positional <PATH>");
            };
            run_vein_match_explain(
                &store_path,
                proj_opt.as_deref(),
                repo.as_deref(),
                &target_path,
                parsed_tool_mode,
                parsed_lens,
                cos_min_bp,
                cli.json,
            )?;
            return Ok(());
        }
        if lens.is_some() {
            eprintln!("Warning: --lens is only applied with --explain; ignoring --lens in hook/match mode.");
        }

        if hook_stdin {
            let Some(proj_name) = project.as_deref() else {
                if cli.json {
                    bail!("Missing <project> argument for `--hook-stdin`");
                }
                return Ok(());
            };
            const MAX_HOOK_STDIN_BYTES: u64 = 4 * 1024 * 1024;
            let mut raw_bytes = Vec::new();
            let mut limited = std::io::Read::take(std::io::stdin(), MAX_HOOK_STDIN_BYTES);
            let _ = std::io::Read::read_to_end(&mut limited, &mut raw_bytes);
            let raw_text = String::from_utf8_lossy(&raw_bytes);
            if let Some(output) = run_hook_stdin_match(
                &store_path,
                proj_name,
                &raw_text,
                seen_file.as_deref(),
                max_chars,
                parsed_tool_mode,
                cos_min_bp,
                cli.json,
            )? {
                println!("{}", output);
            }
            return Ok(());
        }

        let (proj_opt, target_path) = resolve_match_project_and_path(
            project.as_deref(),
            path_flag.as_deref(),
            path_pos.as_deref(),
            repo.is_some(),
        );
        let Some(target_path) = target_path else {
            if cli.json {
                bail!("Missing target path: pass --path <PATH>, a positional <PATH>, or --hook-stdin");
            }
            return Ok(());
        };
        let Some(proj_name) = proj_opt.as_deref() else {
            bail!("Missing <project> argument (or pass `--explain --repo <PATH>` for zero-ledger mode)");
        };

        if !cli.json && (seen_file.is_some() || parsed_tool_mode != SliceToolMode::Auto) {
            let sid = if seen_file.is_some() {
                "scoped_seen"
            } else {
                "default"
            };
            if let Some(output) = run_hook_neural_match(
                &store_path,
                proj_name,
                &target_path,
                sid,
                seen_file.as_deref(),
                parsed_tool_mode,
                cos_min_bp,
                false,
            )? {
                println!("{}", output);
            }
            return Ok(());
        }

        let proj = ProjectStore::open_readonly_for_project(&store_path, proj_name)?;
        let result = execute_vein_match_for_project(
            &proj,
            &target_path,
            seen_file.as_deref(),
            max_chars,
        )?;
        if cli.json {
            print_out(&result, true)?;
        } else if !result.card_markdown.is_empty() {
            println!("{}", result.card_markdown);
        }
        return Ok(());
    }

    let store = ProjectStore::open(store_path)?;

    match cli.command {
        Commands::Mcp => mcp::run_mcp_server(&store)?,
        Commands::Project { action } => cmd::project_git::run_project(&store, action, cli.json)?,
        Commands::Todo { action } => cmd::todo_review::run_todo(&store, *action, cli.json)?,
        Commands::Stage { action } => cmd::todo_review::run_stage(&store, action, cli.json)?,
        Commands::Review { action } => cmd::todo_review::run_review(&store, action, cli.json)?,
        Commands::Node { action } => cmd::canvas::run_node(&store, action, cli.json)?,
        Commands::Link { action } => cmd::canvas::run_link(&store, action, cli.json)?,
        Commands::SubCanvas { action } => cmd::canvas::run_sub_canvas(&store, action, cli.json)?,
        Commands::Git { action } => cmd::project_git::run_git(&store, action, cli.json)?,
        Commands::Guardrail { action } => {
            cmd::guardrail_vein::run_guardrail(&store, action, cli.json)?
        }
        Commands::Vein { action } => cmd::guardrail_vein::run_vein(&store, action, cli.json)?,
        Commands::Neural { .. } => {
            unreachable!("neural commands are dispatched via zero-ledger fast path above")
        }
    }

    Ok(())
}
