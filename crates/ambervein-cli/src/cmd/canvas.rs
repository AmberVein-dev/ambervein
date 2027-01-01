use crate::cli_args_work::{LinkAction, NodeAction, SubCanvasAction};
use crate::parsers::{parse_port, parse_sync_watch, parse_triage, print_out};
use ambervein_core::{ChangeActor, ProjectStore};
use anyhow::Result;

pub(crate) fn run_node(store: &ProjectStore, action: NodeAction, json: bool) -> Result<()> {
    match action {
        NodeAction::Note {
            project,
            path,
            note,
        } => {
            store.set_node_note(&project, &path, note)?;
            print_out(&serde_json::json!({"ok": true}), json)?;
        }
        NodeAction::LinkStage {
            project,
            path,
            stage_id,
            clear,
        } => {
            let target = if clear { None } else { stage_id };
            store.set_node_stage(&project, &path, target)?;
            print_out(&serde_json::json!({"ok": true}), json)?;
        }
        NodeAction::MarkFinal {
            project,
            group_key,
            path,
        } => {
            store.mark_version_final(&project, &group_key, &path)?;
            print_out(&serde_json::json!({"ok": true}), json)?;
        }
        NodeAction::Alias {
            project,
            path,
            alias,
        } => {
            store.set_node_alias(&project, &path, alias)?;
            print_out(&serde_json::json!({"ok": true}), json)?;
        }
        NodeAction::Color {
            project,
            path,
            color,
        } => {
            store.set_node_color(&project, &path, color)?;
            print_out(&serde_json::json!({"ok": true}), json)?;
        }
        NodeAction::Triage {
            project,
            path,
            status,
        } => {
            let parsed = status.as_deref().map(parse_triage).transpose()?;
            store.set_node_triage(&project, &path, parsed)?;
            print_out(&serde_json::json!({"ok": true}), json)?;
        }
        NodeAction::Move {
            project,
            path,
            target_parent,
            reason,
        } => {
            store.move_node_logical(&project, &path, &target_parent, ChangeActor::Agent, reason)?;
            print_out(&serde_json::json!({ "ok": true }), json)?;
        }
        NodeAction::Add {
            project,
            parent_path,
            name,
            alias,
            dir,
        } => {
            let vn = store.add_canvas_node(
                &project,
                &parent_path,
                &name,
                alias,
                dir,
                None,
                ChangeActor::Agent,
            )?;
            print_out(&serde_json::json!({ "ok": true, "node": vn }), json)?;
        }
        NodeAction::Delete { project, path } => {
            store.delete_canvas_node(&project, &path, ChangeActor::Agent)?;
            print_out(&serde_json::json!({ "ok": true }), json)?;
        }
        NodeAction::Reorder {
            project,
            parent_path,
            children,
        } => {
            let ordered =
                store.reorder_children(&project, &parent_path, children, ChangeActor::Agent)?;
            print_out(
                &serde_json::json!({
                    "parent_path": parent_path,
                    "ordered_children": ordered
                }),
                json,
            )?;
        }
    }
    Ok(())
}

pub(crate) fn run_link(store: &ProjectStore, action: LinkAction, json: bool) -> Result<()> {
    match action {
        LinkAction::List { project } => {
            let p = store.get_project(&project)?;
            print_out(&p.node_links, json)?;
        }
        LinkAction::Add {
            project,
            from_path,
            to_path,
            label,
            note,
            color,
            from_port,
            to_port,
            sync_watch,
        } => {
            let fp = from_port.as_deref().map(parse_port).transpose()?;
            let tp = to_port.as_deref().map(parse_port).transpose()?;
            let sw = match sync_watch.as_deref() {
                Some(raw) => parse_sync_watch(raw)?,
                None => None,
            };
            let link = store.add_node_link_for_actor(
                &project,
                &from_path,
                &to_path,
                label,
                note,
                color,
                fp,
                tp,
                None,
                None,
                sw,
                ChangeActor::Agent,
            )?;
            print_out(&link, json)?;
        }
        LinkAction::Update {
            project,
            link_id,
            label,
            note,
            color,
            from_port,
            to_port,
            sync_watch,
            swap_direction,
        } => {
            let fp = match from_port.as_deref() {
                Some("") => Some(None),
                Some(s) => Some(Some(parse_port(s)?)),
                None => None,
            };
            let tp = match to_port.as_deref() {
                Some("") => Some(None),
                Some(s) => Some(Some(parse_port(s)?)),
                None => None,
            };
            let sw = match sync_watch.as_deref() {
                Some(raw) => Some(parse_sync_watch(raw)?),
                None => None,
            };
            let link = store.update_node_link_for_actor(
                &project,
                &link_id,
                label,
                note,
                color,
                fp,
                tp,
                swap_direction,
                None,
                None,
                None,
                None,
                sw,
                ChangeActor::Agent,
            )?;
            print_out(&link, json)?;
        }
        LinkAction::Delete { project, link_id } => {
            store.delete_node_link(&project, &link_id, ChangeActor::Agent)?;
            print_out(&serde_json::json!({"ok": true}), json)?;
        }
    }
    Ok(())
}

pub(crate) fn run_sub_canvas(
    store: &ProjectStore,
    action: SubCanvasAction,
    json: bool,
) -> Result<()> {
    match action {
        SubCanvasAction::List { project } => {
            let p = store.get_project(&project)?;
            print_out(&p.sub_canvases, json)?;
        }
        SubCanvasAction::Add {
            project,
            name,
            root,
            color,
        } => {
            let sc = store.add_sub_canvas(&project, name, root, color)?;
            print_out(&sc, json)?;
        }
        SubCanvasAction::Rename {
            project,
            canvas_id,
            name,
        } => {
            let sc = store.rename_sub_canvas(&project, &canvas_id, name)?;
            print_out(&sc, json)?;
        }
        SubCanvasAction::Delete { project, canvas_id } => {
            store.delete_sub_canvas(&project, &canvas_id)?;
            print_out(&serde_json::json!({"ok": true}), json)?;
        }
    }
    Ok(())
}
