use super::{find_mut, ProjectStore, StoreError};
use crate::models::{
    ChangeAction, ChangeActor, ChangeNotice, ChangeStatus, ConvergeLineState, LinkKind, NodeLink,
    NodeRole, Project, SubCanvas, VirtualNode,
};
use crate::scanner::{is_path_locked, normalize_rel, validate_rel_path};
use chrono::Utc;
use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use uuid::Uuid;

fn ensure_not_locked_for_actor(
    actor: &ChangeActor,
    norm_path: &str,
    locked_nodes: &[String],
) -> Result<(), StoreError> {
    if *actor == ChangeActor::Agent && is_path_locked(norm_path, locked_nodes) {
        return Err(StoreError::RuleViolation(format!(
            "节点 {}（或其所属目录）已由人工锁定，Agent 禁止修改其元数据（gr-56856e10）",
            norm_path
        )));
    }
    Ok(())
}

fn is_symlink_or_reparse(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        meta.file_type().is_symlink()
            || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

fn is_windows_reserved_device_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name);
    let upper = stem.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

fn validate_single_disk_name(name: &str) -> Result<String, StoreError> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        return Err(StoreError::RuleViolation(format!(
            "非法文件/目录名：{}",
            name
        )));
    }
    if trimmed.ends_with('.')
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains(':')
        || trimmed.chars().any(|c| c == '\0' || c.is_control())
    {
        return Err(StoreError::RuleViolation(format!(
            "安全拦截：文件名包含非法分隔符或控制字符：{}",
            name
        )));
    }
    if is_windows_reserved_device_name(trimmed) {
        return Err(StoreError::RuleViolation(format!(
            "安全拦截：禁止使用系统保留设备名：{}",
            name
        )));
    }
    let mut comps = Path::new(trimmed).components();
    match (comps.next(), comps.next()) {
        (Some(Component::Normal(_)), None) => Ok(trimmed.to_string()),
        _ => Err(StoreError::RuleViolation(format!(
            "安全拦截：必须为单层安全文件名：{}",
            name
        ))),
    }
}

/// Resolve a path inside `root_path` WITHOUT dereferencing symlinks/junctions.
/// Every existing ancestor directory is checked via `symlink_metadata` to ensure zero symlink escape.
fn resolve_disk_path_no_follow(
    root_path: &str,
    rel_path: &str,
    allow_root: bool,
    allow_leaf_symlink: bool,
) -> Result<(PathBuf, PathBuf), StoreError> {
    let canonical_root = fs::canonicalize(root_path)?;
    let trimmed = rel_path.trim();
    if trimmed.is_empty() {
        if allow_root {
            return Ok((canonical_root.clone(), canonical_root));
        }
        return Err(StoreError::RuleViolation(
            "安全拦截：禁止对项目根目录执行该磁盘操作".to_string(),
        ));
    }

    let validated = validate_rel_path(trimmed).map_err(StoreError::RuleViolation)?;
    let segs: Vec<&str> = validated.split('/').collect();
    let mut cursor = canonical_root.clone();

    for (idx, seg) in segs.iter().enumerate() {
        cursor.push(seg);
        let is_leaf = idx + 1 == segs.len();
        let meta = fs::symlink_metadata(&cursor).map_err(|e| {
            StoreError::RuleViolation(format!("路径不存在或无法访问 '{}': {}", validated, e))
        })?;
        if is_symlink_or_reparse(&meta) {
            if !is_leaf || !allow_leaf_symlink {
                return Err(StoreError::RuleViolation(format!(
                    "安全拦截：路径 '{}' 包含符号链接/联接点，禁止解引用执行磁盘写入或搬移",
                    validated
                )));
            }
        } else if !is_leaf && !meta.is_dir() {
            return Err(StoreError::RuleViolation(format!(
                "路径 '{}' 的父级不是有效目录",
                validated
            )));
        }
    }

    if !cursor.starts_with(&canonical_root) {
        return Err(StoreError::RuleViolation(
            "安全拦截：目标路径越界项目根目录".to_string(),
        ));
    }
    Ok((canonical_root, cursor))
}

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
        actor: ChangeActor,
    ) -> Result<(), StoreError> {
        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let norm = normalize_rel(node_path);
        ensure_not_locked_for_actor(&actor, &norm, &p.human_locked_nodes)?;
        if note.trim().is_empty() {
            p.node_notes.remove(&norm);
        } else {
            p.node_notes.insert(norm, note);
        }
        p.updated_at = Utc::now().to_rfc3339();
        self.persist_for_project(&mut guard, project_id)?;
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
        actor: ChangeActor,
    ) -> Result<(), StoreError> {
        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let norm = normalize_rel(node_path);
        ensure_not_locked_for_actor(&actor, &norm, &p.human_locked_nodes)?;
        match stage_id {
            Some(sid) if !sid.trim().is_empty() => {
                p.node_stage_links.insert(norm, sid);
            }
            _ => {
                p.node_stage_links.remove(&norm);
            }
        }
        p.updated_at = Utc::now().to_rfc3339();
        self.persist_for_project(&mut guard, project_id)?;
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
        actor: ChangeActor,
    ) -> Result<(), StoreError> {
        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let norm = normalize_rel(relative_path);
        ensure_not_locked_for_actor(&actor, &norm, &p.human_locked_nodes)?;
        p.version_finals.insert(group_key.to_string(), norm);
        p.updated_at = Utc::now().to_rfc3339();
        self.persist_for_project(&mut guard, project_id)?;
        Ok(())
    }

    pub fn move_node_logical(
        &self,
        project_id: &str,
        node_path: &str,
        target_parent: &str,
        actor: ChangeActor,
        custom_reason: Option<String>,
    ) -> Result<ChangeNotice, StoreError> {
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

        // Also check logical ancestor chain (via existing `node_parent_overrides`) to prevent cycles like A->B and B->A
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

        if actor == ChangeActor::Agent && is_path_locked(&norm_node, &p.human_locked_nodes) {
            return Err(StoreError::RuleViolation(format!(
                "节点 {}（或其所属目录）已由人工拖拽锁定，Agent 必须遵守人工归属位置",
                norm_node
            )));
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

        if actor == ChangeActor::Human && !p.human_locked_nodes.iter().any(|n| n == &norm_node) {
            p.human_locked_nodes.push(norm_node.clone());
        }

        let from_label = if from_parent.is_empty() {
            "项目根目录"
        } else {
            &from_parent
        };
        let to_label = if norm_target.is_empty() {
            "项目根目录"
        } else {
            &norm_target
        };

        let summary = custom_reason.unwrap_or_else(|| match actor {
            ChangeActor::Human => format!(
                "[人工强制] 将「{}」从「{}」调整至「{}」（已锁定，Agent 需按此执行）",
                norm_node, from_label, to_label
            ),
            ChangeActor::Agent => format!(
                "[AI 建议] 将「{}」从「{}」归类至「{}」（待人工确认）",
                norm_node, from_label, to_label
            ),
        });

        let notice = ChangeNotice {
            id: format!("chg-{}", &Uuid::new_v4().to_string()[..8]),
            action: ChangeAction::MoveNode,
            status: match actor {
                ChangeActor::Human => ChangeStatus::PendingAgentAck,
                ChangeActor::Agent => ChangeStatus::PendingHuman,
            },
            actor,
            node_path: norm_node,
            from_parent,
            to_parent: norm_target,
            summary,
            deleted_link: None,
            created_at: Utc::now().to_rfc3339(),
        };

        let target_id = p.id.clone();
        let should_auto_sync = p.ide_sync.enabled
            && p.ide_sync.include_logic_map
            && !p.ide_sync.targets.is_empty();
        p.change_notices.insert(0, notice.clone());
        p.updated_at = Utc::now().to_rfc3339();
        self.persist_for_project(&mut guard, project_id)?;
        drop(guard);
        if should_auto_sync {
            self.try_auto_resync_ide(&target_id);
        }
        Ok(notice)
    }

    pub fn reorder_children(
        &self,
        project_id: &str,
        parent_path: &str,
        ordered_children: Vec<String>,
        actor: ChangeActor,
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

        if actor == ChangeActor::Agent {
            if !norm_parent.is_empty() && is_path_locked(&norm_parent, &p.human_locked_nodes) {
                return Err(StoreError::RuleViolation(format!(
                    "目录 {} 已由人工锁定，Agent 不可调整其子节点顺序",
                    norm_parent
                )));
            }
            for ch in &clean_children {
                if is_path_locked(ch, &p.human_locked_nodes) {
                    return Err(StoreError::RuleViolation(format!(
                        "节点 {}（或其所属目录）已由人工锁定，Agent 不可调整其排序",
                        ch
                    )));
                }
            }
        }

        if clean_children.is_empty() {
            p.node_orders.remove(&norm_parent);
        } else {
            p.node_orders
                .insert(norm_parent.clone(), clean_children.clone());
        }

        p.updated_at = Utc::now().to_rfc3339();
        self.persist_for_project(&mut guard, project_id)?;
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
        actor: ChangeActor,
    ) -> Result<(VirtualNode, ChangeNotice), StoreError> {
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
        if actor == ChangeActor::Agent && is_path_locked(&node_id, &p.human_locked_nodes) {
            return Err(StoreError::RuleViolation(format!(
                "节点 {}（或其所属目录）已由人工锁定，Agent 不可在其下新增或覆写逻辑节点",
                node_id
            )));
        }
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
            parent_path: norm_parent.clone(),
            name: clean_name.clone(),
            display_name: display_name.filter(|s| !s.trim().is_empty()),
            is_dir,
            role: effective_role,
            created_at: now.clone(),
        };
        if let Some(ref alias) = vn.display_name {
            p.node_aliases.insert(node_id.clone(), alias.clone());
        }
        if let Some(r) = effective_role {
            p.node_roles.insert(node_id.clone(), r);
        }
        p.hidden_nodes.retain(|h| h != &node_id);
        p.virtual_nodes.push(vn.clone());

        let parent_label = if norm_parent.is_empty() {
            "项目根目录"
        } else {
            &norm_parent
        };
        let kind_label = match effective_role {
            Some(NodeRole::Converge) => "收束节点",
            Some(NodeRole::Blocker) => "卡点节点",
            _ => {
                if is_dir {
                    "文件夹节点"
                } else {
                    "文件节点"
                }
            }
        };
        let summary = match actor {
            ChangeActor::Human => format!(
                "[人工新增] 在「{}」下新增{}「{}」（画布逻辑节点，可选择同步创建到磁盘）",
                parent_label, kind_label, clean_name
            ),
            ChangeActor::Agent => format!(
                "[AI 建议新增] 在「{}」下规划{}「{}」（待人工确认）",
                parent_label, kind_label, clean_name
            ),
        };

        let notice = ChangeNotice {
            id: format!("chg-{}", &Uuid::new_v4().to_string()[..8]),
            action: ChangeAction::AddNode,
            status: match actor {
                ChangeActor::Human => ChangeStatus::PendingAgentAck,
                ChangeActor::Agent => ChangeStatus::PendingHuman,
            },
            actor,
            node_path: node_id,
            from_parent: norm_parent.clone(),
            to_parent: norm_parent,
            summary,
            deleted_link: None,
            created_at: now,
        };
        p.change_notices.insert(0, notice.clone());
        p.updated_at = Utc::now().to_rfc3339();
        self.persist_for_project(&mut guard, project_id)?;
        Ok((vn, notice))
    }

    pub fn delete_canvas_node(
        &self,
        project_id: &str,
        node_path: &str,
        actor: ChangeActor,
    ) -> Result<ChangeNotice, StoreError> {
        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let norm = validate_rel_path(node_path)
            .map_err(|_| StoreError::RuleViolation("不能删除项目根节点或非法路径".to_string()))?;
        if actor == ChangeActor::Agent && is_path_locked(&norm, &p.human_locked_nodes) {
            return Err(StoreError::RuleViolation(format!(
                "节点 {}（或其所属目录）已由人工锁定，Agent 不可删除",
                norm
            )));
        }

        if !p.hidden_nodes.iter().any(|h| h == &norm) {
            p.hidden_nodes.push(norm.clone());
        }

        let parent = Path::new(&norm)
            .parent()
            .map(|x| x.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        let is_virtual = p.virtual_nodes.iter().any(|v| v.id == norm);
        let summary = match actor {
            ChangeActor::Human => {
                if is_virtual {
                    format!("[人工删除] 从画布移除逻辑节点「{}」", norm)
                } else {
                    format!(
                        "[人工移除] 从画布移除节点「{}」（磁盘原文件安全保留，可在通知中撤回或同步删除磁盘文件）",
                        norm
                    )
                }
            }
            ChangeActor::Agent => format!(
                "[AI 建议移除] 从画布隐藏节点「{}」（待人工确认，不删磁盘文件）",
                norm
            ),
        };

        let notice = ChangeNotice {
            id: format!("chg-{}", &Uuid::new_v4().to_string()[..8]),
            action: ChangeAction::DeleteNode,
            status: match actor {
                ChangeActor::Human => ChangeStatus::PendingAgentAck,
                ChangeActor::Agent => ChangeStatus::PendingHuman,
            },
            actor,
            node_path: norm,
            from_parent: parent,
            to_parent: String::new(),
            summary,
            deleted_link: None,
            created_at: Utc::now().to_rfc3339(),
        };
        let target_id = p.id.clone();
        let should_auto_sync = p.ide_sync.enabled
            && p.ide_sync.include_logic_map
            && !p.ide_sync.targets.is_empty();
        p.change_notices.insert(0, notice.clone());
        p.updated_at = Utc::now().to_rfc3339();
        self.persist_for_project(&mut guard, project_id)?;
        drop(guard);
        if should_auto_sync {
            self.try_auto_resync_ide(&target_id);
        }
        Ok(notice)
    }

    pub fn confirm_change(
        &self,
        project_id: &str,
        change_id: &str,
        apply_to_disk: bool,
    ) -> Result<(), StoreError> {
        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let idx = p
            .change_notices
            .iter()
            .position(|c| c.id == change_id)
            .ok_or_else(|| StoreError::ItemNotFound(change_id.to_string()))?;
        let notice = p.change_notices[idx].clone();

        if apply_to_disk && is_special_logic_node(p, &notice.node_path) {
            return Err(StoreError::RuleViolation(
                "纯逻辑特殊节点（收束/卡点等）仅存在于画布语义层，不支持同步到磁盘".to_string(),
            ));
        }

        match notice.action {
            ChangeAction::MoveNode => {
                if apply_to_disk {
                    let validated_src = validate_rel_path(&notice.node_path)
                        .map_err(StoreError::RuleViolation)?;
                    let (_, src) = resolve_disk_path_no_follow(
                        &p.root_path,
                        &validated_src,
                        false,
                        false,
                    )?;
                    let (_, dst_dir) = resolve_disk_path_no_follow(
                        &p.root_path,
                        &notice.to_parent,
                        true,
                        false,
                    )?;
                    let dst_dir_meta = fs::symlink_metadata(&dst_dir)?;
                    if is_symlink_or_reparse(&dst_dir_meta) || !dst_dir_meta.is_dir() {
                        return Err(StoreError::RuleViolation(
                            "目标路径不是有效目录，无法执行磁盘移动".to_string(),
                        ));
                    }
                    let fname_raw = src
                        .file_name()
                        .ok_or_else(|| StoreError::RuleViolation("无效源文件名".to_string()))?
                        .to_string_lossy()
                        .to_string();
                    let fname = validate_single_disk_name(&fname_raw)?;
                    let dst = dst_dir.join(&fname);
                    match fs::symlink_metadata(&dst) {
                        Ok(_) => {
                            return Err(StoreError::RuleViolation(format!(
                                "目标目录已存在同名文件或符号链接: {}",
                                fname
                            )));
                        }
                        Err(e) if e.kind() == ErrorKind::NotFound => {}
                        Err(e) => return Err(StoreError::Io(e)),
                    }
                    fs::rename(&src, &dst)?;
                    let new_rel = if notice.to_parent.trim().is_empty() {
                        fname
                    } else {
                        format!("{}/{}", normalize_rel(&notice.to_parent), fname)
                    };
                    p.node_parent_overrides.remove(&notice.node_path);
                    p.human_locked_nodes.retain(|x| x != &notice.node_path);
                    migrate_project_node_paths(p, &notice.node_path, &new_rel);
                }
            }
            ChangeAction::AddNode => {
                if apply_to_disk {
                    if let Some(vn_pos) = p.virtual_nodes.iter().position(|v| v.id == notice.node_path) {
                        let vn = p.virtual_nodes[vn_pos].clone();
                        let clean_name = validate_single_disk_name(&vn.name)?;
                        let (root, parent_dir) = resolve_disk_path_no_follow(
                            &p.root_path,
                            &vn.parent_path,
                            true,
                            false,
                        )?;
                        let parent_meta = fs::symlink_metadata(&parent_dir)?;
                        if is_symlink_or_reparse(&parent_meta) || !parent_meta.is_dir() {
                            return Err(StoreError::RuleViolation(
                                "父目录不是有效真实目录，拒绝写入磁盘".to_string(),
                            ));
                        }
                        let target = parent_dir.join(&clean_name);
                        if !target.starts_with(&root) {
                            return Err(StoreError::RuleViolation(
                                "安全拦截：新增路径越界项目根目录".to_string(),
                            ));
                        }
                        match fs::symlink_metadata(&target) {
                            Ok(_) => {
                                return Err(StoreError::RuleViolation(format!(
                                    "磁盘已存在同名路径或符号链接：{}",
                                    clean_name
                                )));
                            }
                            Err(e) if e.kind() == ErrorKind::NotFound => {}
                            Err(e) => return Err(StoreError::Io(e)),
                        }
                        if vn.is_dir {
                            fs::create_dir(&target)?;
                        } else {
                            OpenOptions::new()
                                .write(true)
                                .create_new(true)
                                .open(&target)?;
                        }
                        p.virtual_nodes.remove(vn_pos);
                    }
                }
            }
            ChangeAction::DeleteNode => {
                // Permanently drop virtual node if it was virtual
                let was_virtual = p.virtual_nodes.iter().any(|v| v.id == notice.node_path);
                if was_virtual {
                    p.virtual_nodes.retain(|v| v.id != notice.node_path);
                    p.hidden_nodes.retain(|h| h != &notice.node_path);
                } else if apply_to_disk {
                    let validated = validate_rel_path(&notice.node_path)
                        .map_err(StoreError::RuleViolation)?;
                    let (root, target) = resolve_disk_path_no_follow(
                        &p.root_path,
                        &validated,
                        false,
                        true,
                    )?;
                    if target == root || !target.starts_with(&root) {
                        return Err(StoreError::RuleViolation(
                            "安全拦截：禁止删除项目根目录或越界路径".to_string(),
                        ));
                    }
                    let meta = fs::symlink_metadata(&target)?;
                    if is_symlink_or_reparse(&meta) {
                        // Never dereference symlink/junction targets: remove ONLY the link entry itself!
                        #[cfg(windows)]
                        {
                            use std::os::windows::fs::MetadataExt;
                            // On Windows, `meta.is_dir()` is false for directory symlinks (`mklink /D`);
                            // check FILE_ATTRIBUTE_DIRECTORY so both junctions and dir symlinks call remove_dir.
                            const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
                            if (meta.file_attributes() & FILE_ATTRIBUTE_DIRECTORY) != 0 {
                                fs::remove_dir(&target)?;
                            } else {
                                fs::remove_file(&target)?;
                            }
                        }
                        #[cfg(not(windows))]
                        {
                            fs::remove_file(&target)?;
                        }
                    } else if meta.is_dir() {
                        fs::remove_dir_all(&target)?;
                    } else if meta.is_file() {
                        fs::remove_file(&target)?;
                    }
                    p.hidden_nodes.retain(|h| h != &notice.node_path);
                }
            }
            ChangeAction::DeleteLink => {}
        }

        p.change_notices.remove(idx);
        p.updated_at = Utc::now().to_rfc3339();
        self.persist_for_project(&mut guard, project_id)?;
        Ok(())
    }

    pub fn revert_change(&self, project_id: &str, change_id: &str) -> Result<(), StoreError> {
        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let idx = p
            .change_notices
            .iter()
            .position(|c| c.id == change_id)
            .ok_or_else(|| StoreError::ItemNotFound(change_id.to_string()))?;
        let notice = p.change_notices.remove(idx);

        match notice.action {
            ChangeAction::MoveNode => {
                let disk_parent = Path::new(&notice.node_path)
                    .parent()
                    .map(|x| x.to_string_lossy().replace('\\', "/"))
                    .unwrap_or_default();
                if notice.from_parent == disk_parent {
                    p.node_parent_overrides.remove(&notice.node_path);
                } else {
                    p.node_parent_overrides
                        .insert(notice.node_path.clone(), notice.from_parent);
                }
                p.human_locked_nodes.retain(|x| x != &notice.node_path);
            }
            ChangeAction::AddNode => {
                p.virtual_nodes.retain(|v| v.id != notice.node_path);
                p.node_aliases.remove(&notice.node_path);
            }
            ChangeAction::DeleteNode => {
                p.hidden_nodes.retain(|h| h != &notice.node_path);
            }
            ChangeAction::DeleteLink => {
                if let Some(link) = notice.deleted_link {
                    if !p.node_links.iter().any(|l| l.id == link.id) {
                        p.node_links.push(link);
                    }
                }
            }
        }

        p.updated_at = Utc::now().to_rfc3339();
        self.persist_for_project(&mut guard, project_id)?;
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
        actor: ChangeActor,
    ) -> Result<(), StoreError> {
        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let norm = normalize_rel(node_path);
        ensure_not_locked_for_actor(&actor, &norm, &p.human_locked_nodes)?;
        if alias.trim().is_empty() {
            p.node_aliases.remove(&norm);
        } else {
            p.node_aliases.insert(norm, alias.trim().to_string());
        }
        p.updated_at = Utc::now().to_rfc3339();
        self.persist_for_project(&mut guard, project_id)?;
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
        actor: ChangeActor,
    ) -> Result<usize, StoreError> {
        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let normalized: Vec<(String, String)> = aliases
            .into_iter()
            .map(|(k, v)| (normalize_rel(&k), v))
            .collect();
        for (norm, _) in &normalized {
            ensure_not_locked_for_actor(&actor, norm, &p.human_locked_nodes)?;
        }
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
        self.persist_for_project(&mut guard, project_id)?;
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
        let should_auto_sync = p.ide_sync.enabled
            && p.ide_sync.include_logic_map
            && !p.ide_sync.targets.is_empty();
        p.node_links.push(link.clone());
        p.updated_at = Utc::now().to_rfc3339();
        self.persist_for_project(&mut guard, project_id)?;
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
        let should_auto_sync = p.ide_sync.enabled
            && p.ide_sync.include_logic_map
            && !p.ide_sync.targets.is_empty();
        p.updated_at = Utc::now().to_rfc3339();
        self.persist_for_project(&mut guard, project_id)?;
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
    ) -> Result<ChangeNotice, StoreError> {
        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let idx = p
            .node_links
            .iter()
            .position(|l| l.id == link_id)
            .ok_or_else(|| StoreError::ItemNotFound(link_id.to_string()))?;
        let removed = p.node_links.remove(idx);

        let label_part = if removed.label.trim().is_empty() {
            "关联".to_string()
        } else {
            removed.label.trim().to_string()
        };
        let summary = match actor {
            ChangeActor::Human => format!(
                "[人工删除连线] 移除「{}」（{} → {}）",
                label_part, removed.from_path, removed.to_path
            ),
            ChangeActor::Agent => format!(
                "[AI 删除连线] 移除「{}」（{} → {}）",
                label_part, removed.from_path, removed.to_path
            ),
        };
        let notice = ChangeNotice {
            id: format!("chg-{}", &Uuid::new_v4().to_string()[..8]),
            action: ChangeAction::DeleteLink,
            status: match actor {
                ChangeActor::Human => ChangeStatus::PendingAgentAck,
                ChangeActor::Agent => ChangeStatus::PendingHuman,
            },
            actor,
            node_path: removed.from_path.clone(),
            from_parent: removed.from_path.clone(),
            to_parent: removed.to_path.clone(),
            summary,
            deleted_link: Some(removed),
            created_at: Utc::now().to_rfc3339(),
        };
        let target_id = p.id.clone();
        let should_auto_sync = p.ide_sync.enabled
            && p.ide_sync.include_logic_map
            && !p.ide_sync.targets.is_empty();
        p.change_notices.insert(0, notice.clone());
        p.updated_at = Utc::now().to_rfc3339();
        self.persist_for_project(&mut guard, project_id)?;
        drop(guard);
        if should_auto_sync {
            self.try_auto_resync_ide(&target_id);
        }
        Ok(notice)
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
        actor: ChangeActor,
    ) -> Result<(), StoreError> {
        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let norm = normalize_rel(node_path);
        ensure_not_locked_for_actor(&actor, &norm, &p.human_locked_nodes)?;
        match color.map(|c| c.trim().to_string()).filter(|c| !c.is_empty()) {
            Some(c) => {
                p.node_colors.insert(norm, c);
            }
            None => {
                p.node_colors.remove(&norm);
            }
        }
        p.updated_at = Utc::now().to_rfc3339();
        self.persist_for_project(&mut guard, project_id)?;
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
        actor: ChangeActor,
    ) -> Result<(), StoreError> {
        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let norm = normalize_rel(node_path);
        ensure_not_locked_for_actor(&actor, &norm, &p.human_locked_nodes)?;
        match status.map(|s| s.trim().to_string()).filter(|s| s == "keep" || s == "reject") {
            Some(s) => {
                p.node_triage.insert(norm, s);
            }
            None => {
                p.node_triage.remove(&norm);
            }
        }
        p.updated_at = Utc::now().to_rfc3339();
        self.persist_for_project(&mut guard, project_id)?;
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
        actor: ChangeActor,
    ) -> Result<(), StoreError> {
        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let norm = normalize_rel(node_path);
        ensure_not_locked_for_actor(&actor, &norm, &p.human_locked_nodes)?;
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
        self.persist_for_project(&mut guard, project_id)?;
        Ok(())
    }

    /// Explicitly lock or unlock a canvas node in `human_locked_nodes`.
    /// Human-only entry point (Desktop / HTTP UI); NEVER expose to MCP / AI agents.
    pub fn set_node_lock(
        &self,
        project_id: &str,
        node_path: &str,
        locked: bool,
    ) -> Result<bool, StoreError> {
        let mut guard = self.lock_and_reload()?;
        let p = find_mut(&mut guard.projects, project_id)?;
        let norm = validate_rel_path(node_path).map_err(|_| {
            StoreError::RuleViolation("不能锁定或解锁项目根节点或非法路径".to_string())
        })?;

        #[cfg(any(windows, target_os = "macos"))]
        let cmp_norm = norm.to_lowercase();
        #[cfg(not(any(windows, target_os = "macos")))]
        let cmp_norm = norm.clone();

        let matches_norm = |existing: &str| -> bool {
            let ex = normalize_rel(existing);
            #[cfg(any(windows, target_os = "macos"))]
            {
                ex.to_lowercase() == cmp_norm
            }
            #[cfg(not(any(windows, target_os = "macos")))]
            {
                ex == cmp_norm
            }
        };

        p.human_locked_nodes.retain(|x| !matches_norm(x));
        if locked {
            p.human_locked_nodes.push(norm);
            p.human_locked_nodes.sort();
            p.human_locked_nodes.dedup();
        }

        p.updated_at = Utc::now().to_rfc3339();
        self.persist_for_project(&mut guard, project_id)?;
        Ok(locked)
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
            self.persist_for_project(&mut guard, project_id)?;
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
        self.persist_for_project(&mut guard, project_id)?;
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
        self.persist_for_project(&mut guard, project_id)?;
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
        self.persist_for_project(&mut guard, project_id)?;
        Ok(())
    }
}

fn rewrite_rel_prefix(path: &str, old_prefix: &str, new_prefix: &str) -> Option<String> {
    let norm = normalize_rel(path);
    let old = normalize_rel(old_prefix);
    let new = normalize_rel(new_prefix);
    if old.is_empty() || old == new {
        return None;
    }
    if norm == old {
        Some(new)
    } else {
        norm.strip_prefix(&format!("{}/", old))
            .map(|rest| format!("{}/{}", new, rest))
    }
}

fn migrate_map_keys(map: &mut HashMap<String, String>, old_rel: &str, new_rel: &str) {
    let entries: Vec<(String, String)> = map.drain().collect();
    for (k, v) in entries {
        let nk = rewrite_rel_prefix(&k, old_rel, new_rel).unwrap_or(k);
        map.insert(nk, v);
    }
}

fn is_special_logic_node(p: &Project, rel_path: &str) -> bool {
    if p.node_roles
        .get(rel_path)
        .copied()
        .map(|r| r.is_special())
        .unwrap_or(false)
    {
        return true;
    }
    p.virtual_nodes
        .iter()
        .find(|v| v.id == rel_path)
        .and_then(|v| v.role)
        .map(|r| r.is_special())
        .unwrap_or(false)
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

fn migrate_project_node_paths(p: &mut Project, old_rel: &str, new_rel: &str) {
    migrate_map_keys(&mut p.node_notes, old_rel, new_rel);
    migrate_map_keys(&mut p.node_aliases, old_rel, new_rel);
    migrate_map_keys(&mut p.node_stage_links, old_rel, new_rel);
    migrate_map_keys(&mut p.node_colors, old_rel, new_rel);
    migrate_map_keys(&mut p.node_triage, old_rel, new_rel);
    let roles_entries: Vec<(String, NodeRole)> = p.node_roles.drain().collect();
    for (k, v) in roles_entries {
        let nk = rewrite_rel_prefix(&k, old_rel, new_rel).unwrap_or(k);
        p.node_roles.insert(nk, v);
    }

    let overrides: Vec<(String, String)> = p.node_parent_overrides.drain().collect();
    for (k, v) in overrides {
        let nk = rewrite_rel_prefix(&k, old_rel, new_rel).unwrap_or(k);
        let nv = rewrite_rel_prefix(&v, old_rel, new_rel).unwrap_or(v);
        p.node_parent_overrides.insert(nk, nv);
    }

    let orders: Vec<(String, Vec<String>)> = p.node_orders.drain().collect();
    for (k, list) in orders {
        let nk = if k.is_empty() {
            String::new()
        } else {
            rewrite_rel_prefix(&k, old_rel, new_rel).unwrap_or(k)
        };
        let nlist: Vec<String> = list
            .into_iter()
            .map(|item| rewrite_rel_prefix(&item, old_rel, new_rel).unwrap_or(item))
            .collect();
        p.node_orders.insert(nk, nlist);
    }

    let finals: Vec<(String, String)> = p.version_finals.drain().collect();
    for (k, v) in finals {
        if let Some(nv) = rewrite_rel_prefix(&v, old_rel, new_rel) {
            let nk = if let Some((_, base)) = k.split_once("::") {
                let new_dir = Path::new(&nv)
                    .parent()
                    .map(|x| x.to_string_lossy().replace('\\', "/"))
                    .unwrap_or_default();
                format!("{}::{}", new_dir, base)
            } else {
                k
            };
            p.version_finals.insert(nk, nv);
        } else {
            p.version_finals.insert(k, v);
        }
    }
    for lnk in &mut p.node_links {
        if let Some(nf) = rewrite_rel_prefix(&lnk.from_path, old_rel, new_rel) {
            lnk.from_path = nf;
        }
        if let Some(nt) = rewrite_rel_prefix(&lnk.to_path, old_rel, new_rel) {
            lnk.to_path = nt;
        }
    }
    for td in &mut p.todos {
        if let Some(ref mut np) = td.node_path {
            if let Some(nn) = rewrite_rel_prefix(np, old_rel, new_rel) {
                *np = nn;
            }
        }
    }
    for rv in &mut p.reviews {
        if let Some(ref mut np) = rv.node_path {
            if let Some(nn) = rewrite_rel_prefix(np, old_rel, new_rel) {
                *np = nn;
            }
        }
    }
    for sc in &mut p.sub_canvases {
        if let Some(nr) = rewrite_rel_prefix(&sc.root_path, old_rel, new_rel) {
            sc.root_path = nr;
        }
    }
    for locked in &mut p.human_locked_nodes {
        if let Some(nl) = rewrite_rel_prefix(locked, old_rel, new_rel) {
            *locked = nl;
        }
    }
    for hidden in &mut p.hidden_nodes {
        if let Some(nh) = rewrite_rel_prefix(hidden, old_rel, new_rel) {
            *hidden = nh;
        }
    }
    for vn in &mut p.virtual_nodes {
        if let Some(ni) = rewrite_rel_prefix(&vn.id, old_rel, new_rel) {
            vn.id = ni;
        }
        if let Some(np) = rewrite_rel_prefix(&vn.parent_path, old_rel, new_rel) {
            vn.parent_path = np;
        }
    }
}
