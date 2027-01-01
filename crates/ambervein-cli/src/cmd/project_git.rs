use crate::cli_args::{GitAction, ProjectAction};
use crate::parsers::print_out;
use ambervein_core::{
    absolutize_store_path, available_templates_for_locale, inspect_git_workspace,
    read_file_preview, read_git_commit_diff, read_git_file_diff, read_git_log,
    render_pre_commit_hook_template_with_store, resolve_cli_binary_info, revert_git_tracked_file,
    scan_project_tree_with_locale, ProjectStore,
};
use anyhow::{bail, Result};
use std::collections::HashMap;

pub(crate) fn run_project(store: &ProjectStore, action: ProjectAction, json: bool) -> Result<()> {
    match action {
        ProjectAction::List => {
            let list = store.list_summaries();
            print_out(&list, json)?;
        }
        ProjectAction::Get { project } => {
            let p = store.get_project(&project)?;
            print_out(&p, json)?;
        }
        ProjectAction::Templates { locale } => {
            let templates = available_templates_for_locale(locale.as_deref());
            print_out(&templates, json)?;
        }
        ProjectAction::Create {
            name,
            root,
            template,
            description,
            locale,
            alias_language,
        } => {
            let p = store.create_project_with_options(
                name,
                root,
                template,
                description,
                locale.as_deref(),
                alias_language,
            )?;
            print_out(&p, json)?;
        }
        ProjectAction::Reorder { project_ids } => {
            store.reorder_projects(project_ids)?;
            print_out(&serde_json::json!({"ok": true}), json)?;
        }
        ProjectAction::Fields {
            project,
            sets,
            replace,
        } => {
            let mut map: HashMap<String, String> = if replace {
                HashMap::new()
            } else {
                store.get_project(&project)?.custom_fields
            };
            for pair in sets {
                let Some((k, v)) = pair.split_once('=') else {
                    bail!("Invalid --set entry '{}', expected KEY=VALUE", pair);
                };
                let key = k.trim().to_string();
                if key.is_empty() {
                    bail!("Custom field key cannot be empty");
                }
                let val = v.trim().to_string();
                if val.is_empty() {
                    map.remove(&key);
                } else {
                    map.insert(key, val);
                }
            }
            let updated = store.update_project_fields(&project, map)?;
            print_out(&updated.custom_fields, json)?;
        }
        ProjectAction::ExportCsv {
            project,
            out,
            locale,
        } => {
            let csv = store.export_ledger_csv_with_locale(&project, locale.as_deref())?;
            if let Some(out_path) = out {
                std::fs::write(&out_path, csv)?;
                print_out(&serde_json::json!({ "ok": true, "path": out_path }), json)?;
            } else {
                print!("{}", csv);
            }
        }
        ProjectAction::GitSync {
            project,
            enable,
            disable,
        } => {
            if enable == disable {
                bail!("Please pass exactly one of --enable or --disable");
            }
            let updated = store.set_git_sync(&project, enable)?;
            print_out(
                &serde_json::json!({
                    "ok": true,
                    "project_id": updated.id,
                    "git_sync_enabled": updated.git_sync_enabled,
                    "root_path": updated.root_path,
                }),
                json,
            )?;
        }
        ProjectAction::Scan {
            project,
            depth,
            locale,
        } => {
            let p = store.get_project(&project)?;
            let res = scan_project_tree_with_locale(&p, depth.min(10), locale.as_deref())?;
            print_out(&res, json)?;
        }
        ProjectAction::Preview { project, path } => {
            let p = store.get_project(&project)?;
            let preview = read_file_preview(&p, &path)?;
            print_out(&preview, json)?;
        }
        ProjectAction::Doctor {
            project,
            fail_on_issues,
            print_pre_commit_hook,
        } => {
            if print_pre_commit_hook {
                let p = store.get_project(&project)?;
                let (cli_path, cli_exists) = resolve_cli_binary_info();
                let bin_str = if cli_exists {
                    cli_path.to_string_lossy().to_string()
                } else {
                    "ambervein-cli".to_string()
                };
                let store_str = absolutize_store_path(store.store_path())
                    .to_string_lossy()
                    .to_string();
                print!(
                    "{}",
                    render_pre_commit_hook_template_with_store(&p.name, &bin_str, Some(&store_str))
                );
            } else {
                let report = store.audit_project_hygiene(&project)?;
                let total = report.summary.total_issues;
                print_out(&report, json)?;
                if fail_on_issues && total > 0 {
                    std::process::exit(2);
                }
            }
        }
        ProjectAction::PurgeOrphans { project } => {
            let res = store.purge_project_orphans(&project)?;
            print_out(&res, json)?;
        }
        ProjectAction::SetAliasLanguage {
            project,
            language,
            clear,
        } => {
            let opt = if clear {
                Some(None)
            } else {
                Some(
                    language
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string),
                )
            };
            let updated = store.update_project_settings(&project, opt)?;
            print_out(
                &serde_json::json!({
                    "ok": true,
                    "project_id": updated.id,
                    "alias_language": updated.alias_language,
                }),
                json,
            )?;
        }
    }
    Ok(())
}

pub(crate) fn run_git(store: &ProjectStore, action: GitAction, json: bool) -> Result<()> {
    match action {
        GitAction::Status { project } => {
            let p = store.get_project(&project)?;
            let snap = inspect_git_workspace(&p);
            print_out(&snap, json)?;
        }
        GitAction::Diff { project, path } => {
            let p = store.get_project(&project)?;
            let diff = read_git_file_diff(&p, &path)?;
            print_out(&diff, json)?;
        }
        GitAction::Log { project, limit } => {
            let p = store.get_project(&project)?;
            let log = read_git_log(&p, limit);
            print_out(&log, json)?;
        }
        GitAction::CommitDiff { project, hash } => {
            let p = store.get_project(&project)?;
            let diff = read_git_commit_diff(&p, &hash)?;
            print_out(&diff, json)?;
        }
        GitAction::Revert { project, path } => {
            let p = store.get_project(&project)?;
            let res = revert_git_tracked_file(&p, &path)?;
            print_out(&res, json)?;
        }
    }
    Ok(())
}
