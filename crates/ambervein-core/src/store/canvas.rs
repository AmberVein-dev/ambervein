use super::{find_mut, ProjectStore, StoreError};
use crate::models::{
    ChangeActor, ConvergeLineState, LinkKind, NodeLink, NodeRole, Project, SubCanvas, VirtualNode,
};
use crate::scanner::{normalize_rel, validate_rel_path};
use chrono::Utc;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use uuid::Uuid;

impl ProjectStore {
    pub fn set_node_note(
        &self,
        project_id: &str,
        node_path: &str,
        note: String,
    ) -> Result<(), StoreError> {
        self.set_node_note_for_actor(project_id, node_path, note, ChangeActor::Human)
    }

    pub fn set_node_note_for_actor(
        &self,
        project_id: &str,
        node_path: &str,
        note: String,
        _actor: ChangeActor,
    ) -> Result<(), StoreError> {
        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let norm = normalize_rel(node_path);
        if note.trim().is_empty() {
            p.node_notes.remove(&norm);
        } else {
            p.node_notes.insert(norm, note);
        }
        p.updated_at = Utc::now().to_rfc3339();
        let persisted_project_id = p.id.clone();
        self.persist_for_project_by_id(&mut guard, &persisted_project_id)?;
        Ok(())
    }

    pub fn set_node_stage(
        &self,
        project_id: &str,
        node_path: &str,
        stage_id: Option<String>,
    ) -> Result<(), StoreError> {
        self.set_node_stage_for_actor(project_id, node_path, stage_id, ChangeActor::Human)
    }

    pub fn set_node_stage_for_actor(
        &self,
        project_id: &str,
        node_path: &str,
        stage_id: Option<String>,
        _actor: ChangeActor,
    ) -> Result<(), StoreError> {
        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let norm = normalize_rel(node_path);
        match stage_id {
            Some(sid) if !sid.trim().is_empty() => {
                p.node_stage_links.insert(norm, sid);
            }
            _ => {
                p.node_stage_links.remove(&norm);
            }
        }
        p.updated_at = Utc::now().to_rfc3339();
        let persisted_project_id = p.id.clone();
        self.persist_for_project_by_id(&mut guard, &persisted_project_id)?;
        Ok(())
    }

    pub fn mark_version_final(
        &self,
        project_id: &str,
        group_key: &str,
        relative_path: &str,
    ) -> Result<(), StoreError> {
        self.mark_version_final_for_actor(project_id, group_key, relative_path, ChangeActor::Human)
    }

    pub fn mark_version_final_for_actor(
        &self,
        project_id: &str,
        group_key: &str,
        relative_path: &str,
        _actor: ChangeActor,
    ) -> Result<(), StoreError> {
        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let norm = normalize_rel(relative_path);
        p.version_finals.insert(group_key.to_string(), norm);
        p.updated_at = Utc::now().to_rfc3339();
        let persisted_project_id = p.id.clone();
        self.persist_for_project_by_id(&mut guard, &persisted_project_id)?;
        Ok(())
    }

    pub fn move_node_logical(
        &self,
        project_id: &str,
        node_path: &str,
        target_parent: &str,
        actor: ChangeActor,
        _custom_reason: Option<String>,
    ) -> Result<(), StoreError> {
        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let norm_node = validate_rel_path(node_path)
            .map_err(|_| StoreError::RuleViolation("不能拖拽项目根节点或非法路径".to_string()))?;
        let norm_target = if target_parent.trim().is_empty() {
            String::new()
        } else {
            validate_rel_path(target_parent)
                .map_err(|e| StoreError::RuleViolation(format!("非法目标目录路径: {}", e)))?
        };

        if norm_node == norm_target || norm_target.starts_with(&format!("{}/", norm_node)) {
            return Err(StoreError::RuleViolation(
                "不能将目录移动到自身或子目录中".to_string(),
            ));
        }

        // Check logical ancestor chain (via existing `node_parent_overrides`) to prevent cycles like A->B and B->A
        {
            let mut cursor = norm_target.clone();
            let mut visited = HashSet::new();
            while !cursor.is_empty() {
                if cursor == norm_node {
                    return Err(StoreError::RuleViolation(
                        "不能形成循环归属（目标目录位于当前节点的逻辑子树内）".to_string(),
                    ));
                }
                if !visited.insert(cursor.clone()) {
                    break;
                }
                cursor = p
                    .node_parent_overrides
                    .get(&cursor)
                    .cloned()
                    .unwrap_or_else(|| {
                        Path::new(&cursor)
                            .parent()
                            .map(|x| x.to_string_lossy().replace('\\', "/"))
                            .unwrap_or_default()
                    });
            }
        }

        let disk_parent = Path::new(&norm_node)
            .parent()
            .map(|x| x.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        let from_parent = p
            .node_parent_overrides
            .get(&norm_node)
            .cloned()
            .unwrap_or(disk_parent.clone());

        if norm_target == disk_parent {
            p.node_parent_overrides.remove(&norm_node);
        } else {
            p.node_parent_overrides
                .insert(norm_node.clone(), norm_target.clone());
        }

        if from_parent != norm_target {
            if let Some(list) = p.node_orders.get_mut(&from_parent) {
                list.retain(|x| x != &norm_node);
                if list.is_empty() {
                    p.node_orders.remove(&from_parent);
                }
            }
        }

        let target_id = p.id.clone();
        let should_auto_sync = actor != ChangeActor::Agent
            && p.ide_sync.enabled
            && p.ide_sync.include_logic_map
            && !p.ide_sync.targets.is_empty();
        p.updated_at = Utc::now().to_rfc3339();
        let persisted_project_id = p.id.clone();
        self.persist_for_project_by_id(&mut guard, &persisted_project_id)?;
        drop(guard);
        if should_auto_sync {
            self.try_auto_resync_ide(&target_id);
        }
        Ok(())
    }

    pub fn reorder_children(
        &self,
        project_id: &str,
        parent_path: &str,
        ordered_children: Vec<String>,
        _actor: ChangeActor,
    ) -> Result<Vec<String>, StoreError> {
        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let norm_parent = if parent_path.trim().is_empty() {
            String::new()
        } else {
            validate_rel_path(parent_path)
                .map_err(|e| StoreError::RuleViolation(format!("非法父目录路径: {}", e)))?
        };

        let mut clean_children: Vec<String> = Vec::with_capacity(ordered_children.len());
        let mut seen = HashSet::new();
        for raw in ordered_children {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            let norm = validate_rel_path(trimmed)
                .map_err(|e| StoreError::RuleViolation(format!("非法子节点路径 {}: {}", trimmed, e)))?;
            if seen.insert(norm.clone()) {
                clean_children.push(norm);
            }
        }

        if clean_children.is_empty() {
            p.node_orders.remove(&norm_parent);
        } else {
            p.node_orders
                .insert(norm_parent.clone(), clean_children.clone());
        }

        p.updated_at = Utc::now().to_rfc3339();
        let persisted_project_id = p.id.clone();
        self.persist_for_project_by_id(&mut guard, &persisted_project_id)?;
        Ok(clean_children)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add_canvas_node(
        &self,
        project_id: &str,
        parent_path: &str,
        name: &str,
        display_name: Option<String>,
        is_dir: bool,
        role: Option<NodeRole>,
        _actor: ChangeActor,
    ) -> Result<VirtualNode, StoreError> {
        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let clean_name = name.trim().replace(['/', '\\'], "_");
        if clean_name.is_empty() || clean_name == "." || clean_name == ".." {
            return Err(StoreError::RuleViolation("节点名称无效（不能为空、. 或 ..）".to_string()));
        }
        let norm_parent = if parent_path.trim().is_empty() {
            String::new()
        } else {
            validate_rel_path(parent_path)
                .map_err(|e| StoreError::RuleViolation(format!("父目录路径非法: {}", e)))?
        };
        let node_id = if norm_parent.is_empty() {
            clean_name.clone()
        } else {
            format!("{}/{}", norm_parent, clean_name)
        };
        let node_id = validate_rel_path(&node_id).map_err(StoreError::RuleViolation)?;
        if p.virtual_nodes.iter().any(|v| v.id == node_id) {
            return Err(StoreError::RuleViolation(format!(
                "同目录下已存在同名逻辑节点：{}",
                clean_name
            )));
        }

        let effective_role = role.filter(|r| r.is_special());
        let now = Utc::now().to_rfc3339();
        let vn = VirtualNode {
            id: node_id.clone(),
            parent_path: norm_parent,
            name: clean_name,
            display_name: display_name.filter(|s| !s.trim().is_empty()),
            is_dir,
            role: effective_role,
            created_at: now,
        };
        if let Some(ref alias) = vn.display_name {
            p.node_aliases.insert(node_id.clone(), alias.clone());
        }
        if let Some(r) = effective_role {
            p.node_roles.insert(node_id.clone(), r);
        }
        p.hidden_nodes.retain(|h| h != &node_id);
        p.virtual_nodes.push(vn.clone());
        p.updated_at = Utc::now().to_rfc3339();
        let persisted_project_id = p.id.clone();
        self.persist_for_project_by_id(&mut guard, &persisted_project_id)?;
        Ok(vn)
    }

    pub fn delete_canvas_node(
        &self,
        project_id: &str,
        node_path: &str,
        actor: ChangeActor,
    ) -> Result<(), StoreError> {
        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let norm = validate_rel_path(node_path)
            .map_err(|_| StoreError::RuleViolation("不能删除项目根节点或非法路径".to_string()))?;

        // Pure virtual nodes are removed directly along with their companion metadata;
        // real disk files are only hidden non-destructively.
        let was_virtual = p.virtual_nodes.iter().any(|v| v.id == norm);
        if was_virtual {
            p.virtual_nodes.retain(|v| v.id != norm);
            p.hidden_nodes.retain(|h| h != &norm);
            p.node_roles.remove(&norm);
            p.node_aliases.remove(&norm);
            p.node_notes.remove(&norm);
            p.node_colors.remove(&norm);
            p.node_triage.remove(&norm);
            p.node_stage_links.remove(&norm);
            p.node_parent_overrides.remove(&norm);
            p.node_orders.remove(&norm);
            for children in p.node_orders.values_mut() {
                children.retain(|c| c != &norm);
            }
            p.node_orders.retain(|_, children| !children.is_empty());
        } else if !p.hidden_nodes.iter().any(|h| h == &norm) {
            p.hidden_nodes.push(norm);
        }

        let target_id = p.id.clone();
        let should_auto_sync = actor != ChangeActor::Agent
            && p.ide_sync.enabled
            && p.ide_sync.include_logic_map
            && !p.ide_sync.targets.is_empty();
        p.updated_at = Utc::now().to_rfc3339();
        let persisted_project_id = p.id.clone();
        self.persist_for_project_by_id(&mut guard, &persisted_project_id)?;
        drop(guard);
        if should_auto_sync {
            self.try_auto_resync_ide(&target_id);
        }
        Ok(())
    }

    pub fn unhide_canvas_node(
        &self,
        project_id: &str,
        node_path: &str,
        actor: ChangeActor,
    ) -> Result<(), StoreError> {
        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let norm = validate_rel_path(node_path)
            .map_err(|_| StoreError::RuleViolation("不能恢复项目根节点或非法路径".to_string()))?;
        let before = p.hidden_nodes.len();
        p.hidden_nodes.retain(|h| h != &norm);
        if p.hidden_nodes.len() == before {
            return Ok(());
        }
        let target_id = p.id.clone();
        let should_auto_sync = actor != ChangeActor::Agent
            && p.ide_sync.enabled
            && p.ide_sync.include_logic_map
            && !p.ide_sync.targets.is_empty();
        p.updated_at = Utc::now().to_rfc3339();
        let persisted_project_id = p.id.clone();
        self.persist_for_project_by_id(&mut guard, &persisted_project_id)?;
        drop(guard);
        if should_auto_sync {
            self.try_auto_resync_ide(&target_id);
        }
        Ok(())
    }

    pub fn set_node_alias(
        &self,
        project_id: &str,
        node_path: &str,
        alias: String,
    ) -> Result<(), StoreError> {
        self.set_node_alias_for_actor(project_id, node_path, alias, ChangeActor::Human)
    }

    pub fn set_node_alias_for_actor(
        &self,
        project_id: &str,
        node_path: &str,
        alias: String,
        _actor: ChangeActor,
    ) -> Result<(), StoreError> {
        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let norm = normalize_rel(node_path);
        if alias.trim().is_empty() {
            p.node_aliases.remove(&norm);
        } else {
            p.node_aliases.insert(norm, alias.trim().to_string());
        }
        p.updated_at = Utc::now().to_rfc3339();
        let persisted_project_id = p.id.clone();
        self.persist_for_project_by_id(&mut guard, &persisted_project_id)?;
        Ok(())
    }

    pub fn set_node_aliases_batch(
        &self,
        project_id: &str,
        aliases: std::collections::HashMap<String, String>,
    ) -> Result<usize, StoreError> {
        self.set_node_aliases_batch_for_actor(project_id, aliases, ChangeActor::Human)
    }

    pub fn set_node_aliases_batch_for_actor(
        &self,
        project_id: &str,
        aliases: std::collections::HashMap<String, String>,
        _actor: ChangeActor,
    ) -> Result<usize, StoreError> {
        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let normalized: Vec<(String, String)> = aliases
            .into_iter()
            .map(|(k, v)| (normalize_rel(&k), v))
            .collect();
        let mut count = 0;
        for (norm, v) in normalized {
            if v.trim().is_empty() {
                p.node_aliases.remove(&norm);
            } else {
                p.node_aliases.insert(norm, v.trim().to_string());
                count += 1;
            }
        }
        p.updated_at = Utc::now().to_rfc3339();
        let persisted_project_id = p.id.clone();
        self.persist_for_project_by_id(&mut guard, &persisted_project_id)?;
        Ok(count)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add_node_link(
        &self,
        project_id: &str,
        from_path: &str,
        to_path: &str,
        label: String,
        note: Option<String>,
        color: Option<String>,
        from_port: Option<String>,
        to_port: Option<String>,
        kind: Option<LinkKind>,
        flow_state: Option<ConvergeLineState>,
        sync_watch: Option<bool>,
    ) -> Result<NodeLink, StoreError> {
        self.add_node_link_for_actor(
            project_id,
            from_path,
            to_path,
            label,
            note,
            color,
            from_port,
            to_port,
            kind,
            flow_state,
            sync_watch,
            ChangeActor::Human,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add_node_link_for_actor(
        &self,
        project_id: &str,
        from_path: &str,
        to_path: &str,
        label: String,
        note: Option<String>,
        color: Option<String>,
        from_port: Option<String>,
        to_port: Option<String>,
        kind: Option<LinkKind>,
        flow_state: Option<ConvergeLineState>,
        sync_watch: Option<bool>,
        actor: ChangeActor,
    ) -> Result<NodeLink, StoreError> {
        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let from_norm = normalize_rel(from_path);
        let to_norm = normalize_rel(to_path);
        if from_norm == to_norm {
            return Err(StoreError::RuleViolation("不能将节点连线到自身".to_string()));
        }
        if would_create_converge_cycle(p, &from_norm, &to_norm, None) {
            return Err(StoreError::RuleViolation(
                "收束节点之间不能形成循环依赖".to_string(),
            ));
        }
        let clean_port = |port: Option<String>| -> Option<String> {
            port.and_then(|s| match s.trim() {
                "top" | "right" | "bottom" | "left" => Some(s.trim().to_string()),
                _ => None,
            })
        };
        let clean_note = note
            .map(|n| n.trim().to_string())
            .filter(|n| !n.is_empty());
        let resolved_kind = match kind {
            Some(LinkKind::Converge) => Some(LinkKind::Converge),
            Some(LinkKind::Logic) => None,
            None => {
                let target_is_converge = p
                    .node_roles
                    .get(&to_norm)
                    .copied()
                    .or_else(|| {
                        p.virtual_nodes
                            .iter()
                            .find(|v| v.id == to_norm)
                            .and_then(|v| v.role)
                    })
                    == Some(NodeRole::Converge);
                if target_is_converge {
                    Some(LinkKind::Converge)
                } else {
                    None
                }
            }
        };
        let link = NodeLink {
            id: format!("lnk-{}", &Uuid::new_v4().to_string()[..8]),
            from_path: from_norm,
            to_path: to_norm,
            label: label.trim().to_string(),
            note: clean_note,
            color,
            from_port: clean_port(from_port),
            to_port: clean_port(to_port),
            kind: resolved_kind,
            flow_state,
            sync_watch,
            created_at: Utc::now().to_rfc3339(),
        };
        let target_id = p.id.clone();
        let should_auto_sync = actor != ChangeActor::Agent
            && p.ide_sync.enabled
            && p.ide_sync.include_logic_map
            && !p.ide_sync.targets.is_empty();
        p.node_links.push(link.clone());
        p.updated_at = Utc::now().to_rfc3339();
        let persisted_project_id = p.id.clone();
        self.persist_for_project_by_id(&mut guard, &persisted_project_id)?;
        drop(guard);
        if should_auto_sync {
            self.try_auto_resync_ide(&target_id);
        }
        Ok(link)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_node_link(
        &self,
        project_id: &str,
        link_id: &str,
        label: Option<String>,
        note: Option<String>,
        color: Option<String>,
        from_port: Option<Option<String>>,
        to_port: Option<Option<String>>,
        swap_direction: bool,
        from_path: Option<String>,
        to_path: Option<String>,
        kind: Option<Option<LinkKind>>,
        flow_state: Option<Option<ConvergeLineState>>,
        sync_watch: Option<Option<bool>>,
    ) -> Result<NodeLink, StoreError> {
        self.update_node_link_for_actor(
            project_id,
            link_id,
            label,
            note,
            color,
            from_port,
            to_port,
            swap_direction,
            from_path,
            to_path,
            kind,
            flow_state,
            sync_watch,
            ChangeActor::Human,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_node_link_for_actor(
        &self,
        project_id: &str,
        link_id: &str,
        label: Option<String>,
        note: Option<String>,
        color: Option<String>,
        from_port: Option<Option<String>>,
        to_port: Option<Option<String>>,
        swap_direction: bool,
        from_path: Option<String>,
        to_path: Option<String>,
        kind: Option<Option<LinkKind>>,
        flow_state: Option<Option<ConvergeLineState>>,
        sync_watch: Option<Option<bool>>,
        actor: ChangeActor,
    ) -> Result<NodeLink, StoreError> {
        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let target_is_converge = |path: &str, roles: &HashMap<String, NodeRole>, vns: &[VirtualNode]| {
            roles
                .get(path)
                .copied()
                .or_else(|| vns.iter().find(|v| v.id == path).and_then(|v| v.role))
                == Some(NodeRole::Converge)
        };
        let roles_snap = p.node_roles.clone();
        let vns_snap = p.virtual_nodes.clone();
        let (cur_from, cur_to) = {
            let existing = p
                .node_links
                .iter()
                .find(|l| l.id == link_id)
                .ok_or_else(|| StoreError::ItemNotFound(link_id.to_string()))?;
            (existing.from_path.clone(), existing.to_path.clone())
        };
        let mut next_from = cur_from;
        let mut next_to = cur_to;
        if let Some(ref fp) = from_path {
            let norm = normalize_rel(fp);
            if !norm.is_empty() {
                next_from = norm;
            }
        }
        if let Some(ref tp) = to_path {
            let norm = normalize_rel(tp);
            if !norm.is_empty() {
                next_to = norm;
            }
        }
        if swap_direction {
            std::mem::swap(&mut next_from, &mut next_to);
        }
        if next_from == next_to {
            return Err(StoreError::RuleViolation("不能将节点连线到自身".to_string()));
        }
        if would_create_converge_cycle(p, &next_from, &next_to, Some(link_id)) {
            return Err(StoreError::RuleViolation(
                "收束节点之间不能形成循环依赖".to_string(),
            ));
        }
        let link = p
            .node_links
            .iter_mut()
            .find(|l| l.id == link_id)
            .ok_or_else(|| StoreError::ItemNotFound(link_id.to_string()))?;

        let clean_port = |port: Option<String>| -> Option<String> {
            port.and_then(|s| match s.trim() {
                "top" | "right" | "bottom" | "left" => Some(s.trim().to_string()),
                _ => None,
            })
        };

        if let Some(fp) = from_path {
            let norm = normalize_rel(&fp);
            if !norm.is_empty() {
                if norm == link.to_path {
                    return Err(StoreError::RuleViolation("不能将节点连线到自身".to_string()));
                }
                link.from_path = norm;
            }
        }
        if let Some(tp) = to_path {
            let norm = normalize_rel(&tp);
            if !norm.is_empty() {
                if norm == link.from_path {
                    return Err(StoreError::RuleViolation("不能将节点连线到自身".to_string()));
                }
                link.to_path = norm;
                if kind.is_none() && target_is_converge(&link.to_path, &roles_snap, &vns_snap) {
                    link.kind = Some(LinkKind::Converge);
                }
            }
        }
        if let Some(lbl) = label {
            link.label = lbl.trim().to_string();
        }
        if let Some(n) = note {
            let trimmed = n.trim().to_string();
            link.note = if trimmed.is_empty() {
                None
            } else {
                Some(trimmed)
            };
        }
        if let Some(c) = color {
            let trimmed = c.trim().to_string();
            link.color = if trimmed.is_empty() {
                None
            } else {
                Some(trimmed)
            };
        }
        if let Some(fp) = from_port {
            link.from_port = clean_port(fp);
        }
        if let Some(tp) = to_port {
            link.to_port = clean_port(tp);
        }
        if let Some(k) = kind {
            link.kind = k.filter(|kk| matches!(kk, LinkKind::Converge));
        }
        if let Some(fs) = flow_state {
            link.flow_state = fs;
        }
        if let Some(sw) = sync_watch {
            link.sync_watch = sw;
        }
        if swap_direction {
            std::mem::swap(&mut link.from_path, &mut link.to_path);
            std::mem::swap(&mut link.from_port, &mut link.to_port);
        }

        let updated = link.clone();
        let target_id = p.id.clone();
        let should_auto_sync = actor != ChangeActor::Agent
            && p.ide_sync.enabled
            && p.ide_sync.include_logic_map
            && !p.ide_sync.targets.is_empty();
        p.updated_at = Utc::now().to_rfc3339();
        let persisted_project_id = p.id.clone();
        self.persist_for_project_by_id(&mut guard, &persisted_project_id)?;
        drop(guard);
        if should_auto_sync {
            self.try_auto_resync_ide(&target_id);
        }
        Ok(updated)
    }

    pub fn delete_node_link(
        &self,
        project_id: &str,
        link_id: &str,
        actor: ChangeActor,
    ) -> Result<(), StoreError> {
        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let idx = p
            .node_links
            .iter()
            .position(|l| l.id == link_id)
            .ok_or_else(|| StoreError::ItemNotFound(link_id.to_string()))?;
        p.node_links.remove(idx);

        let target_id = p.id.clone();
        let should_auto_sync = actor != ChangeActor::Agent
            && p.ide_sync.enabled
            && p.ide_sync.include_logic_map
            && !p.ide_sync.targets.is_empty();
        p.updated_at = Utc::now().to_rfc3339();
        let persisted_project_id = p.id.clone();
        self.persist_for_project_by_id(&mut guard, &persisted_project_id)?;
        drop(guard);
        if should_auto_sync {
            self.try_auto_resync_ide(&target_id);
        }
        Ok(())
    }

    pub fn set_node_color(
        &self,
        project_id: &str,
        node_path: &str,
        color: Option<String>,
    ) -> Result<(), StoreError> {
        self.set_node_color_for_actor(project_id, node_path, color, ChangeActor::Human)
    }

    pub fn set_node_color_for_actor(
        &self,
        project_id: &str,
        node_path: &str,
        color: Option<String>,
        _actor: ChangeActor,
    ) -> Result<(), StoreError> {
        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let norm = normalize_rel(node_path);
        match color.map(|c| c.trim().to_string()).filter(|c| !c.is_empty()) {
            Some(c) => {
                p.node_colors.insert(norm, c);
            }
            None => {
                p.node_colors.remove(&norm);
            }
        }
        p.updated_at = Utc::now().to_rfc3339();
        let persisted_project_id = p.id.clone();
        self.persist_for_project_by_id(&mut guard, &persisted_project_id)?;
        Ok(())
    }

    pub fn set_node_triage(
        &self,
        project_id: &str,
        node_path: &str,
        status: Option<String>,
    ) -> Result<(), StoreError> {
        self.set_node_triage_for_actor(project_id, node_path, status, ChangeActor::Human)
    }

    pub fn set_node_triage_for_actor(
        &self,
        project_id: &str,
        node_path: &str,
        status: Option<String>,
        _actor: ChangeActor,
    ) -> Result<(), StoreError> {
        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let norm = normalize_rel(node_path);
        match status.map(|s| s.trim().to_string()).filter(|s| s == "keep" || s == "reject") {
            Some(s) => {
                p.node_triage.insert(norm, s);
            }
            None => {
                p.node_triage.remove(&norm);
            }
        }
        p.updated_at = Utc::now().to_rfc3339();
        let persisted_project_id = p.id.clone();
        self.persist_for_project_by_id(&mut guard, &persisted_project_id)?;
        Ok(())
    }

    pub fn set_node_role(
        &self,
        project_id: &str,
        node_path: &str,
        role: Option<NodeRole>,
    ) -> Result<(), StoreError> {
        self.set_node_role_for_actor(project_id, node_path, role, ChangeActor::Human)
    }

    pub fn set_node_role_for_actor(
        &self,
        project_id: &str,
        node_path: &str,
        role: Option<NodeRole>,
        _actor: ChangeActor,
    ) -> Result<(), StoreError> {
        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let norm = normalize_rel(node_path);
        let effective = role.filter(|r| r.is_special());
        match effective {
            Some(r) => {
                p.node_roles.insert(norm.clone(), r);
            }
            None => {
                p.node_roles.remove(&norm);
            }
        }
        if let Some(vn) = p.virtual_nodes.iter_mut().find(|v| v.id == norm) {
            vn.role = effective;
        }
        // Keep link kinds aligned when a node becomes a converge target
        if effective == Some(NodeRole::Converge) {
            for lnk in &mut p.node_links {
                if lnk.to_path == norm && lnk.kind.is_none() {
                    lnk.kind = Some(LinkKind::Converge);
                }
            }
        }
        p.updated_at = Utc::now().to_rfc3339();
        let persisted_project_id = p.id.clone();
        self.persist_for_project_by_id(&mut guard, &persisted_project_id)?;
        Ok(())
    }

    pub fn add_sub_canvas(
        &self,
        project_id: &str,
        name: String,
        root_path: String,
        color: Option<String>,
    ) -> Result<SubCanvas, StoreError> {
        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let norm_root = validate_rel_path(&root_path).map_err(|_| {
            StoreError::RuleViolation(
                "子画布必须绑定一个有效的子目录或分组相对路径，不能绑定项目根路径或越界路径"
                    .to_string(),
            )
        })?;
        let clean_name = name.trim().to_string();
        if clean_name.is_empty() {
            return Err(StoreError::RuleViolation("子画布名称不能为空".to_string()));
        }
        let clean_color = color.map(|c| c.trim().to_string()).filter(|c| !c.is_empty());

        if let Some(existing) = p.sub_canvases.iter_mut().find(|c| c.root_path == norm_root) {
            existing.name = clean_name;
            if clean_color.is_some() {
                existing.color = clean_color;
            }
            let cloned = existing.clone();
            p.updated_at = Utc::now().to_rfc3339();
            let persisted_project_id = p.id.clone();
            self.persist_for_project_by_id(&mut guard, &persisted_project_id)?;
            return Ok(cloned);
        }

        let canvas = SubCanvas {
            id: format!("sc-{}", &Uuid::new_v4().to_string()[..8]),
            name: clean_name,
            root_path: norm_root,
            color: clean_color,
            created_at: Utc::now().to_rfc3339(),
        };
        p.sub_canvases.push(canvas.clone());
        p.updated_at = Utc::now().to_rfc3339();
        let persisted_project_id = p.id.clone();
        self.persist_for_project_by_id(&mut guard, &persisted_project_id)?;
        Ok(canvas)
    }

    pub fn rename_sub_canvas(
        &self,
        project_id: &str,
        canvas_id: &str,
        name: String,
    ) -> Result<SubCanvas, StoreError> {
        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let clean_name = name.trim().to_string();
        if clean_name.is_empty() {
            return Err(StoreError::RuleViolation("子画布名称不能为空".to_string()));
        }
        let item = p
            .sub_canvases
            .iter_mut()
            .find(|c| c.id == canvas_id)
            .ok_or_else(|| StoreError::ItemNotFound(canvas_id.to_string()))?;
        item.name = clean_name;
        let cloned = item.clone();
        p.updated_at = Utc::now().to_rfc3339();
        let persisted_project_id = p.id.clone();
        self.persist_for_project_by_id(&mut guard, &persisted_project_id)?;
        Ok(cloned)
    }

    pub fn delete_sub_canvas(
        &self,
        project_id: &str,
        canvas_id: &str,
    ) -> Result<(), StoreError> {
        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        p.sub_canvases.retain(|c| c.id != canvas_id);
        p.updated_at = Utc::now().to_rfc3339();
        let persisted_project_id = p.id.clone();
        self.persist_for_project_by_id(&mut guard, &persisted_project_id)?;
        Ok(())
    }
}

fn is_converge_node(p: &Project, rel_path: &str) -> bool {
    p.node_roles
        .get(rel_path)
        .copied()
        .or_else(|| {
            p.virtual_nodes
                .iter()
                .find(|v| v.id == rel_path)
                .and_then(|v| v.role)
        })
        == Some(NodeRole::Converge)
}

fn would_create_converge_cycle(
    p: &Project,
    from_path: &str,
    to_path: &str,
    ignore_link_id: Option<&str>,
) -> bool {
    if !is_converge_node(p, from_path) || !is_converge_node(p, to_path) {
        return false;
    }
    let mut visited: HashSet<&str> = HashSet::new();
    let mut stack: Vec<&str> = vec![to_path];
    while let Some(cur) = stack.pop() {
        if cur == from_path {
            return true;
        }
        if !visited.insert(cur) {
            continue;
        }
        for lnk in &p.node_links {
            if ignore_link_id == Some(lnk.id.as_str()) {
                continue;
            }
            if lnk.from_path == cur && is_converge_node(p, &lnk.to_path) {
                stack.push(lnk.to_path.as_str());
            }
        }
    }
    false
}
