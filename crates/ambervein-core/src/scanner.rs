use crate::aliases::resolve_display_alias_for_locale;
use crate::models::{
    FileNode, FilePreview, Project, ProjectScanResult, ProjectStats, TodoStatus, VersionEntry,
    VersionGroupSummary,
};
use crate::office::{
    extract_docx_text, extract_pptx_slides, extract_xlsx_sheets, parse_csv_preview,
    MAX_OFFICE_FILE_BYTES,
};
use crate::templates::infer_stage_for_path;
use crate::version::parse_version_info;
use base64::Engine as _;
use chrono::{DateTime, Utc};
use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use thiserror::Error;

type VersionMap = BTreeMap<String, (String, String, Vec<(VersionEntry, bool)>)>;

#[derive(Debug, Error)]
pub enum ScanError {
    #[error("Project root directory does not exist: {0}")]
    RootMissing(String),
    #[error("Path is outside project root")]
    OutsideRoot,
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
}

pub fn default_ignore_patterns() -> Vec<String> {
    vec![
        ".git".to_string(),
        ".ambervein".to_string(),
        "node_modules".to_string(),
        "target".to_string(),
        ".next".to_string(),
        "__pycache__".to_string(),
        ".venv".to_string(),
        ".vs".to_string(),
        ".idea".to_string(),
        "Library".to_string(),
        "Temp".to_string(),
        "Obj".to_string(),
    ]
}

#[derive(Debug, Clone)]
pub struct VirtualGitTreeEntry {
    pub relative_path: String,
    pub size: u64,
}

fn build_todo_counts(project: &Project) -> HashMap<String, (usize, usize)> {
    let mut todo_counts: HashMap<String, (usize, usize)> = HashMap::new();
    for todo in &project.todos {
        if let Some(path) = &todo.node_path {
            let norm = normalize_rel(path);
            let entry = todo_counts.entry(norm).or_insert((0, 0));
            entry.0 += 1;
            if todo.status == TodoStatus::Done {
                entry.1 += 1;
            }
        }
    }
    todo_counts
}

fn finalize_scan_result(
    project: &Project,
    mut root_node: FileNode,
    mut stats: ProjectStats,
    version_map: VersionMap,
    todo_counts: &HashMap<String, (usize, usize)>,
    effective_locale: Option<&str>,
) -> ProjectScanResult {
    root_node.name = project.name.clone();

    // Build version group summaries and determine final markers
    let mut final_paths: HashMap<String, bool> = HashMap::new();
    let mut version_groups: Vec<VersionGroupSummary> = Vec::new();

    for (group_key, (directory, base_name, mut items)) in version_map {
        // Keep groups that have >= 2 versions OR any explicit final pin OR archive version prefix
        if items.len() < 2 && !project.version_finals.contains_key(&group_key) {
            continue;
        }
        items.sort_by(|a, b| crate::version::natural_cmp(&a.0.name, &b.0.name));

        let pinned = project.version_finals.get(&group_key).cloned();
        let chosen_final = if let Some(p) = pinned {
            Some(p)
        } else {
            items
                .iter()
                .rev()
                .find(|(_, looks_final)| *looks_final)
                .map(|(entry, _)| entry.relative_path.clone())
                .or_else(|| items.last().map(|(entry, _)| entry.relative_path.clone()))
        };

        let files: Vec<VersionEntry> = items
            .into_iter()
            .map(|(mut entry, _)| {
                let is_final = chosen_final
                    .as_deref()
                    .map(|f| f == entry.relative_path)
                    .unwrap_or(false);
                entry.is_final = is_final;
                if is_final {
                    final_paths.insert(entry.relative_path.clone(), true);
                }
                entry
            })
            .collect();

        version_groups.push(VersionGroupSummary {
            group_key,
            base_name,
            directory,
            files,
            final_path: chosen_final,
        });
    }

    stats.version_groups = version_groups.len();
    apply_final_flags(&mut root_node, &final_paths);
    inject_virtual_nodes(&mut root_node, project, todo_counts, effective_locale);
    apply_logical_reparenting(&mut root_node, &project.node_parent_overrides);
    prune_hidden_nodes(&mut root_node, &project.hidden_nodes);
    apply_node_orders(&mut root_node, &project.node_orders);

    ProjectScanResult {
        project: project.clone(),
        root: root_node,
        version_groups,
        stats,
    }
}

pub fn scan_project_tree(project: &Project, max_depth: usize) -> Result<ProjectScanResult, ScanError> {
    scan_project_tree_with_locale(project, max_depth, None)
}

pub fn scan_project_tree_with_locale(
    project: &Project,
    max_depth: usize,
    app_locale: Option<&str>,
) -> Result<ProjectScanResult, ScanError> {
    let root_path = PathBuf::from(&project.root_path);
    if !root_path.exists() {
        return Err(ScanError::RootMissing(project.root_path.clone()));
    }

    let effective_locale = project.alias_language.as_deref().or(app_locale);
    let todo_counts = build_todo_counts(project);

    let mut stats = ProjectStats {
        total_files: 0,
        total_dirs: 0,
        total_size: 0,
        version_groups: 0,
        extensions: HashMap::new(),
    };

    let mut version_map: VersionMap = BTreeMap::new();

    let root_node = scan_dir_recursive(
        &root_path,
        &root_path,
        project,
        &todo_counts,
        &mut stats,
        &mut version_map,
        0,
        max_depth,
        effective_locale,
    )?;

    Ok(finalize_scan_result(
        project,
        root_node,
        stats,
        version_map,
        &todo_counts,
        effective_locale,
    ))
}

#[derive(Default)]
struct VirtualDirBuilder {
    dirs: BTreeMap<String, VirtualDirBuilder>,
    files: BTreeMap<String, u64>,
}

/// Build a full `ProjectScanResult` purely in memory from Git tree entries without touching disk.
/// Runs the exact same ignore filtering, version grouping, alias/stage/note/role resolution,
/// virtual node injection, logical reparenting, hidden pruning, and sibling ordering as `scan_project_tree`.
pub fn build_virtual_scan_from_entries(
    project: &Project,
    entries: &[VirtualGitTreeEntry],
    max_depth: usize,
) -> ProjectScanResult {
    build_virtual_scan_from_entries_with_locale(project, entries, max_depth, None)
}

pub fn build_virtual_scan_from_entries_with_locale(
    project: &Project,
    entries: &[VirtualGitTreeEntry],
    max_depth: usize,
    app_locale: Option<&str>,
) -> ProjectScanResult {
    let effective_locale = project.alias_language.as_deref().or(app_locale);
    let todo_counts = build_todo_counts(project);
    let mut root_builder = VirtualDirBuilder::default();

    for entry in entries {
        let norm = normalize_rel(&entry.relative_path);
        if norm.is_empty() {
            continue;
        }
        let segments: Vec<&str> = norm.split('/').filter(|s| !s.is_empty()).collect();
        if segments.is_empty() {
            continue;
        }
        // Always ignore `.git` and `.ambervein` in addition to `project.ignore_patterns`
        if segments.iter().any(|seg| {
            seg.eq_ignore_ascii_case(".git")
                || seg.eq_ignore_ascii_case(".ambervein")
                || should_ignore(seg, &project.ignore_patterns)
        }) {
            continue;
        }

        let mut cursor = &mut root_builder;
        for dir_seg in &segments[..segments.len() - 1] {
            cursor = cursor.dirs.entry((*dir_seg).to_string()).or_default();
        }
        let file_name = segments[segments.len() - 1].to_string();
        cursor.files.insert(file_name, entry.size);
    }

    let mut stats = ProjectStats {
        total_files: 0,
        total_dirs: 0,
        total_size: 0,
        version_groups: 0,
        extensions: HashMap::new(),
    };
    let mut version_map: VersionMap = BTreeMap::new();

    let root_node = materialize_virtual_dir(
        "",
        &project.name,
        &root_builder,
        project,
        &todo_counts,
        &mut stats,
        &mut version_map,
        0,
        max_depth,
        effective_locale,
    );

    finalize_scan_result(
        project,
        root_node,
        stats,
        version_map,
        &todo_counts,
        effective_locale,
    )
}

#[allow(clippy::too_many_arguments)]
fn materialize_virtual_dir(
    rel: &str,
    name: &str,
    builder: &VirtualDirBuilder,
    project: &Project,
    todo_counts: &HashMap<String, (usize, usize)>,
    stats: &mut ProjectStats,
    version_map: &mut VersionMap,
    depth: usize,
    max_depth: usize,
    effective_locale: Option<&str>,
) -> FileNode {
    let parsed_ver = if rel.is_empty() {
        None
    } else {
        parse_version_info(name, true)
    };
    let parent_dir = Path::new(rel)
        .parent()
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_default();

    let (ver_group, ver_tag) = if let Some(pv) = parsed_ver {
        let gk = format!("{}::{}", parent_dir, pv.base_name);
        version_map
            .entry(gk.clone())
            .or_insert_with(|| (parent_dir.clone(), pv.base_name.clone(), Vec::new()))
            .2
            .push((
                VersionEntry {
                    relative_path: rel.to_string(),
                    name: name.to_string(),
                    version_tag: pv.version_tag.clone(),
                    size: 0,
                    modified_at: None,
                    is_final: false,
                    is_dir: true,
                },
                pv.looks_final,
            ));
        (Some(gk), Some(pv.version_tag))
    } else {
        (None, None)
    };

    let mut children = Vec::new();
    if depth < max_depth {
        // Directories first, sorted naturally to match `scan_dir_recursive`
        let mut dir_names: Vec<&String> = builder.dirs.keys().collect();
        dir_names.sort_by(|a, b| crate::version::natural_cmp(a, b));
        for dir_name in dir_names {
            if let Some(sub_builder) = builder.dirs.get(dir_name) {
                stats.total_dirs += 1;
                let child_rel = if rel.is_empty() {
                    dir_name.clone()
                } else {
                    format!("{}/{}", rel, dir_name)
                };
                children.push(materialize_virtual_dir(
                    &child_rel,
                    dir_name,
                    sub_builder,
                    project,
                    todo_counts,
                    stats,
                    version_map,
                    depth + 1,
                    max_depth,
                    effective_locale,
                ));
            }
        }

        // Files second, sorted naturally
        let mut file_entries: Vec<(&String, &u64)> = builder.files.iter().collect();
        file_entries.sort_by(|(a, _), (b, _)| crate::version::natural_cmp(a, b));
        for (file_name, &size) in file_entries {
            stats.total_files += 1;
            stats.total_size += size;
            let frel = if rel.is_empty() {
                file_name.clone()
            } else {
                format!("{}/{}", rel, file_name)
            };
            let ext = Path::new(file_name)
                .extension()
                .map(|e| e.to_string_lossy().to_lowercase());
            if let Some(ref e) = ext {
                *stats.extensions.entry(e.clone()).or_insert(0) += 1;
            }

            let f_parent = Path::new(&frel)
                .parent()
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default();

            let (f_group, f_tag) = if let Some(pv) = parse_version_info(file_name, false) {
                let gk = format!("{}::{}", f_parent, pv.base_name);
                version_map
                    .entry(gk.clone())
                    .or_insert_with(|| (f_parent.clone(), pv.base_name.clone(), Vec::new()))
                    .2
                    .push((
                        VersionEntry {
                            relative_path: frel.clone(),
                            name: file_name.clone(),
                            version_tag: pv.version_tag.clone(),
                            size,
                            modified_at: None,
                            is_final: false,
                            is_dir: false,
                        },
                        pv.looks_final,
                    ));
                (Some(gk), Some(pv.version_tag))
            } else {
                (None, None)
            };

            let (tc, tdc) = todo_counts.get(&frel).copied().unwrap_or((0, 0));
            let stage_id = project
                .node_stage_links
                .get(&frel)
                .cloned()
                .or_else(|| infer_stage_for_path(&project.template_id, &frel));
            let display_name = resolve_display_alias_for_locale(
                &project.node_aliases,
                &frel,
                file_name,
                false,
                effective_locale,
            );
            let logical_parent = project.node_parent_overrides.get(&frel).cloned();
            let locked_by_human = is_path_directly_locked(&frel, &project.human_locked_nodes);

            children.push(FileNode {
                id: frel.clone(),
                name: file_name.clone(),
                display_name,
                relative_path: frel.clone(),
                logical_parent,
                locked_by_human,
                is_virtual: false,
                node_role: project
                    .node_roles
                    .get(&frel)
                    .copied()
                    .filter(|r| r.is_special()),
                is_dir: false,
                size,
                modified_at: None,
                extension: ext,
                version_group: f_group,
                version_tag: f_tag,
                is_final: false,
                stage_id,
                note: project.node_notes.get(&frel).cloned(),
                todo_count: tc,
                todo_done_count: tdc,
                children: Vec::new(),
            });
        }
    }

    let (tc, tdc) = todo_counts.get(rel).copied().unwrap_or((0, 0));
    let stage_id = project
        .node_stage_links
        .get(rel)
        .cloned()
        .or_else(|| infer_stage_for_path(&project.template_id, rel));

    let display_name = if rel.is_empty() {
        project.node_aliases.get("").cloned()
    } else {
        resolve_display_alias_for_locale(&project.node_aliases, rel, name, true, effective_locale)
    };
    let logical_parent = project.node_parent_overrides.get(rel).cloned();
    let locked_by_human = is_path_directly_locked(rel, &project.human_locked_nodes);

    FileNode {
        id: rel.to_string(),
        name: name.to_string(),
        display_name,
        relative_path: rel.to_string(),
        logical_parent,
        locked_by_human,
        is_virtual: false,
        node_role: project
            .node_roles
            .get(rel)
            .copied()
            .filter(|r| r.is_special()),
        is_dir: true,
        size: 0,
        modified_at: None,
        extension: None,
        version_group: ver_group,
        version_tag: ver_tag,
        is_final: false,
        stage_id,
        note: project.node_notes.get(rel).cloned(),
        todo_count: tc,
        todo_done_count: tdc,
        children,
    }
}

#[allow(clippy::too_many_arguments)]
fn scan_dir_recursive(
    root: &Path,
    current: &Path,
    project: &Project,
    todo_counts: &HashMap<String, (usize, usize)>,
    stats: &mut ProjectStats,
    version_map: &mut VersionMap,
    depth: usize,
    max_depth: usize,
    effective_locale: Option<&str>,
) -> Result<FileNode, ScanError> {
    let rel = current
        .strip_prefix(root)
        .unwrap_or(Path::new(""))
        .to_string_lossy()
        .replace('\\', "/");
    let name = if rel.is_empty() {
        project.name.clone()
    } else {
        current
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| rel.clone())
    };

    let meta = fs::metadata(current)?;
    let modified_at = meta
        .modified()
        .ok()
        .map(|t| DateTime::<Utc>::from(t).to_rfc3339());

    let parsed_ver = if rel.is_empty() {
        None
    } else {
        parse_version_info(&name, true)
    };
    let parent_dir = Path::new(&rel)
        .parent()
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_default();

    let (ver_group, ver_tag) = if let Some(pv) = parsed_ver {
        let gk = format!("{}::{}", parent_dir, pv.base_name);
        version_map
            .entry(gk.clone())
            .or_insert_with(|| (parent_dir.clone(), pv.base_name.clone(), Vec::new()))
            .2
            .push((
                VersionEntry {
                    relative_path: rel.clone(),
                    name: name.clone(),
                    version_tag: pv.version_tag.clone(),
                    size: 0,
                    modified_at: modified_at.clone(),
                    is_final: false,
                    is_dir: true,
                },
                pv.looks_final,
            ));
        (Some(gk), Some(pv.version_tag))
    } else {
        (None, None)
    };

    let mut children = Vec::new();
    if depth < max_depth {
        let mut entries: Vec<fs::DirEntry> = fs::read_dir(current)?
            .filter_map(|e| e.ok())
            .collect();
        entries.sort_by(|a, b| {
            let a_dir = a.file_type().map(|t| t.is_dir()).unwrap_or(false);
            let b_dir = b.file_type().map(|t| t.is_dir()).unwrap_or(false);
            b_dir.cmp(&a_dir).then_with(|| {
                crate::version::natural_cmp(
                    &a.file_name().to_string_lossy(),
                    &b.file_name().to_string_lossy(),
                )
            })
        });

        for entry in entries {
            let entry_name = entry.file_name().to_string_lossy().to_string();
            if should_ignore(&entry_name, &project.ignore_patterns) {
                continue;
            }
            let entry_path = entry.path();
            let ft = match entry.file_type() {
                Ok(t) => t,
                Err(_) => continue,
            };

            if ft.is_dir() {
                stats.total_dirs += 1;
                if let Ok(child_dir) = scan_dir_recursive(
                    root,
                    &entry_path,
                    project,
                    todo_counts,
                    stats,
                    version_map,
                    depth + 1,
                    max_depth,
                    effective_locale,
                ) {
                    children.push(child_dir);
                }
            } else if ft.is_file() {
                stats.total_files += 1;
                let fmeta = match entry.metadata() {
                    Ok(m) => m,
                    Err(_) => continue,
                };
                let size = fmeta.len();
                stats.total_size += size;
                let fmod = fmeta
                    .modified()
                    .ok()
                    .map(|t| DateTime::<Utc>::from(t).to_rfc3339());
                let frel = entry_path
                    .strip_prefix(root)
                    .unwrap_or(&entry_path)
                    .to_string_lossy()
                    .replace('\\', "/");
                let ext = entry_path
                    .extension()
                    .map(|e| e.to_string_lossy().to_lowercase());
                if let Some(ref e) = ext {
                    *stats.extensions.entry(e.clone()).or_insert(0) += 1;
                }

                let f_parent = Path::new(&frel)
                    .parent()
                    .map(|p| p.to_string_lossy().replace('\\', "/"))
                    .unwrap_or_default();

                let (f_group, f_tag) = if let Some(pv) = parse_version_info(&entry_name, false) {
                    let gk = format!("{}::{}", f_parent, pv.base_name);
                    version_map
                        .entry(gk.clone())
                        .or_insert_with(|| (f_parent.clone(), pv.base_name.clone(), Vec::new()))
                        .2
                        .push((
                            VersionEntry {
                                relative_path: frel.clone(),
                                name: entry_name.clone(),
                                version_tag: pv.version_tag.clone(),
                                size,
                                modified_at: fmod.clone(),
                                is_final: false,
                                is_dir: false,
                            },
                            pv.looks_final,
                        ));
                    (Some(gk), Some(pv.version_tag))
                } else {
                    (None, None)
                };

                let (tc, tdc) = todo_counts.get(&frel).copied().unwrap_or((0, 0));
                let stage_id = project
                    .node_stage_links
                    .get(&frel)
                    .cloned()
                    .or_else(|| infer_stage_for_path(&project.template_id, &frel));

                let display_name = resolve_display_alias_for_locale(
                    &project.node_aliases,
                    &frel,
                    &entry_name,
                    false,
                    effective_locale,
                );
                let logical_parent = project.node_parent_overrides.get(&frel).cloned();
                let locked_by_human = is_path_directly_locked(&frel, &project.human_locked_nodes);

                children.push(FileNode {
                    id: frel.clone(),
                    name: entry_name,
                    display_name,
                    relative_path: frel.clone(),
                    logical_parent,
                    locked_by_human,
                    is_virtual: false,
                    node_role: project
                        .node_roles
                        .get(&frel)
                        .copied()
                        .filter(|r| r.is_special()),
                    is_dir: false,
                    size,
                    modified_at: fmod,
                    extension: ext,
                    version_group: f_group,
                    version_tag: f_tag,
                    is_final: false,
                    stage_id,
                    note: project.node_notes.get(&frel).cloned(),
                    todo_count: tc,
                    todo_done_count: tdc,
                    children: Vec::new(),
                });
            }
        }
    }

    let (tc, tdc) = todo_counts.get(&rel).copied().unwrap_or((0, 0));
    let stage_id = project
        .node_stage_links
        .get(&rel)
        .cloned()
        .or_else(|| infer_stage_for_path(&project.template_id, &rel));

    let display_name = if rel.is_empty() {
        project.node_aliases.get("").cloned()
    } else {
        resolve_display_alias_for_locale(
            &project.node_aliases,
            &rel,
            &name,
            true,
            effective_locale,
        )
    };
    let logical_parent = project.node_parent_overrides.get(&rel).cloned();
    let locked_by_human = is_path_directly_locked(&rel, &project.human_locked_nodes);

    Ok(FileNode {
        id: rel.clone(),
        name,
        display_name,
        relative_path: rel.clone(),
        logical_parent,
        locked_by_human,
        is_virtual: false,
        node_role: project
            .node_roles
            .get(&rel)
            .copied()
            .filter(|r| r.is_special()),
        is_dir: true,
        size: 0,
        modified_at,
        extension: None,
        version_group: ver_group,
        version_tag: ver_tag,
        is_final: false,
        stage_id,
        note: project.node_notes.get(&rel).cloned(),
        todo_count: tc,
        todo_done_count: tdc,
        children,
    })
}

fn apply_final_flags(node: &mut FileNode, final_paths: &HashMap<String, bool>) {
    if final_paths.contains_key(&node.relative_path) {
        node.is_final = true;
    }
    for child in &mut node.children {
        apply_final_flags(child, final_paths);
    }
}

fn apply_logical_reparenting(root: &mut FileNode, overrides: &HashMap<String, String>) {
    if overrides.is_empty() {
        return;
    }
    // Sort deterministically (shallower first, then lexicographical) to prevent HashMap jitter
    let mut entries: Vec<(&String, &String)> = overrides.iter().collect();
    entries.sort_by(|(ka, _), (kb, _)| {
        let da = ka.matches('/').count();
        let db = kb.matches('/').count();
        da.cmp(&db).then_with(|| ka.cmp(kb))
    });

    for (node_path, target_parent) in entries {
        if node_path.is_empty() || node_path == target_parent {
            continue;
        }
        // Prevent moving a folder inside itself
        if !target_parent.is_empty() && target_parent.starts_with(&format!("{}/", node_path)) {
            continue;
        }
        if let Some(extracted) = remove_node_by_id(root, node_path) {
            // Also guard against logical cycle (target_parent already inside extracted subtree)
            if !target_parent.is_empty() && contains_node_id(&extracted, target_parent) {
                root.children.push(extracted);
                continue;
            }
            let mut pending = Some(extracted);
            if !insert_node_under(root, target_parent, &mut pending) {
                // Fallback to root if target parent no longer exists
                if let Some(remaining) = pending {
                    root.children.push(remaining);
                }
            }
        }
    }
}

fn remove_node_by_id(parent: &mut FileNode, target_id: &str) -> Option<FileNode> {
    if let Some(pos) = parent.children.iter().position(|c| c.id == target_id) {
        return Some(parent.children.remove(pos));
    }
    for child in &mut parent.children {
        if let Some(found) = remove_node_by_id(child, target_id) {
            return Some(found);
        }
    }
    None
}

fn insert_node_under(
    current: &mut FileNode,
    target_parent_id: &str,
    node: &mut Option<FileNode>,
) -> bool {
    if current.id == target_parent_id {
        if let Some(taken) = node.take() {
            current.children.push(taken);
        }
        return true;
    }
    for child in &mut current.children {
        if insert_node_under(child, target_parent_id, node) {
            return true;
        }
    }
    false
}

fn contains_node_id(current: &FileNode, target_id: &str) -> bool {
    if current.id == target_id {
        return true;
    }
    current.children.iter().any(|c| contains_node_id(c, target_id))
}

fn inject_virtual_nodes(
    root: &mut FileNode,
    project: &Project,
    todo_counts: &HashMap<String, (usize, usize)>,
    effective_locale: Option<&str>,
) {
    for vn in &project.virtual_nodes {
        // Once a planned virtual node has been materialized on disk, prefer the real disk node.
        if contains_node_id(root, &vn.id) {
            continue;
        }
        let (tc, tdc) = todo_counts.get(&vn.id).copied().unwrap_or((0, 0));
        let display_name = project
            .node_aliases
            .get(&vn.id)
            .cloned()
            .or_else(|| vn.display_name.clone())
            .or_else(|| {
                resolve_display_alias_for_locale(
                    &project.node_aliases,
                    &vn.id,
                    &vn.name,
                    vn.is_dir,
                    effective_locale,
                )
            });
        let node = FileNode {
            id: vn.id.clone(),
            name: vn.name.clone(),
            display_name,
            relative_path: vn.id.clone(),
            logical_parent: Some(vn.parent_path.clone()),
            locked_by_human: is_path_directly_locked(&vn.id, &project.human_locked_nodes),
            is_virtual: true,
            node_role: project
                .node_roles
                .get(&vn.id)
                .copied()
                .or(vn.role)
                .filter(|r| r.is_special()),
            is_dir: vn.is_dir,
            size: 0,
            modified_at: Some(vn.created_at.clone()),
            extension: if vn.is_dir {
                None
            } else {
                Path::new(&vn.name)
                    .extension()
                    .map(|e| e.to_string_lossy().to_lowercase())
            },
            version_group: None,
            version_tag: None,
            is_final: false,
            stage_id: project.node_stage_links.get(&vn.id).cloned(),
            note: project.node_notes.get(&vn.id).cloned(),
            todo_count: tc,
            todo_done_count: tdc,
            children: Vec::new(),
        };
        let mut pending = Some(node);
        if !insert_node_under(root, &vn.parent_path, &mut pending) {
            if let Some(remaining) = pending {
                root.children.push(remaining);
            }
        }
    }
}

fn prune_hidden_nodes(current: &mut FileNode, hidden: &[String]) {
    if hidden.is_empty() {
        return;
    }
    current.children.retain(|c| !hidden.iter().any(|h| h == &c.id));
    for child in &mut current.children {
        prune_hidden_nodes(child, hidden);
    }
}

fn apply_node_orders(current: &mut FileNode, orders: &HashMap<String, Vec<String>>) {
    if orders.is_empty() {
        return;
    }
    if let Some(ordered_ids) = orders.get(&current.id) {
        if !ordered_ids.is_empty() {
            let rank: HashMap<&str, usize> = ordered_ids
                .iter()
                .enumerate()
                .map(|(idx, id)| (id.as_str(), idx))
                .collect();
            // Stable sort: explicitly ordered siblings come first by rank,
            // newly discovered or unlisted siblings preserve their default order after them.
            current.children.sort_by_key(|child| {
                rank.get(child.id.as_str())
                    .map(|&r| (0u8, r))
                    .unwrap_or((1u8, 0))
            });
        }
    }
    for child in &mut current.children {
        apply_node_orders(child, orders);
    }
}

pub(crate) fn should_ignore(name: &str, patterns: &[String]) -> bool {
    patterns.iter().any(|p| p.eq_ignore_ascii_case(name))
}

pub fn normalize_rel(path: &str) -> String {
    let mut s = path.trim().replace('\\', "/");
    while let Some(rest) = s.strip_prefix("./") {
        s = rest.to_string();
    }
    s.trim_matches('/').to_string()
}

/// Strip Windows verbatim extended-length prefixes (`\\?\UNC\server\share` -> `\\server\share`,
/// `\\?\C:\foo` -> `C:\foo`) without corrupting UNC network paths.
pub fn strip_windows_verbatim_prefix(raw: &str) -> String {
    if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{}", rest)
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        raw.to_string()
    }
}

/// Compare two already-normalized relative paths using platform semantics
/// (case-insensitive on Windows and macOS APFS, case-sensitive on Linux/other Unix).
pub(crate) fn rel_eq_normalized(a: &str, b: &str) -> bool {
    #[cfg(any(windows, target_os = "macos"))]
    {
        a.to_lowercase() == b.to_lowercase()
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        a == b
    }
}

/// Normalize and compare two relative paths using platform semantics.
pub(crate) fn rel_eq(a: &str, b: &str) -> bool {
    let na = normalize_rel(a);
    let nb = normalize_rel(b);
    rel_eq_normalized(&na, &nb)
}

/// Returns true if normalized `path` equals normalized `prefix` or is a descendant inside `prefix/`.
/// Empty `path` or `prefix` always returns false.
pub(crate) fn rel_is_within(path: &str, prefix: &str) -> bool {
    let p = normalize_rel(path);
    let pref = normalize_rel(prefix);
    if p.is_empty() || pref.is_empty() {
        return false;
    }
    #[cfg(any(windows, target_os = "macos"))]
    {
        let pl = p.to_lowercase();
        let prefl = pref.to_lowercase();
        pl == prefl
            || (pl.len() > prefl.len()
                && pl.starts_with(&prefl)
                && pl.as_bytes().get(prefl.len()) == Some(&b'/'))
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        p == pref
            || (p.len() > pref.len()
                && p.starts_with(&pref)
                && p.as_bytes().get(pref.len()) == Some(&b'/'))
    }
}

/// Strictly validate and normalize a relative path inside a project root.
/// Rejects empty paths, `.`, `..` traversal, control characters, absolute paths, and Windows drive prefixes.
pub fn validate_rel_path(rel_path: &str) -> Result<String, String> {
    let raw = rel_path.trim().replace('\\', "/");
    if raw.is_empty() {
        return Err("File path cannot be empty".to_string());
    }
    if raw.starts_with('/') {
        return Err(format!("Absolute path is not allowed: {}", rel_path));
    }
    // Reject Windows drive-letter prefixes (e.g. `C:/...` or `C:foo`) on ALL platforms
    if raw.len() >= 2 && raw.as_bytes()[0].is_ascii_alphabetic() && raw.as_bytes()[1] == b':' {
        return Err(format!("Windows drive prefix is not allowed: {}", rel_path));
    }
    let path = Path::new(&raw);
    if path.is_absolute() {
        return Err(format!("Absolute path is not allowed: {}", rel_path));
    }
    let mut parts: Vec<String> = Vec::new();
    for comp in path.components() {
        match comp {
            Component::Normal(os) => {
                let seg = os.to_string_lossy().to_string();
                if seg.chars().any(|c| c == '\0' || c.is_control()) {
                    return Err(format!("Invalid control character in path: {}", rel_path));
                }
                parts.push(seg);
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(format!("Path traversal is not allowed: {}", rel_path));
            }
        }
    }
    if parts.is_empty() {
        return Err(format!("Path cannot refer to project root: {}", rel_path));
    }
    Ok(parts.join("/"))
}

/// Check whether `file_path` itself is directly listed in `locked_nodes`.
/// Uses case-insensitive matching on Windows and macOS to match NTFS/APFS semantics and `is_path_locked`.
pub fn is_path_directly_locked(file_path: &str, locked_nodes: &[String]) -> bool {
    let norm_file = normalize_rel(file_path);
    if norm_file.is_empty() {
        return false;
    }
    #[cfg(any(windows, target_os = "macos"))]
    let cmp_file = norm_file.to_lowercase();
    #[cfg(not(any(windows, target_os = "macos")))]
    let cmp_file = norm_file;

    for locked in locked_nodes {
        let norm_locked = normalize_rel(locked);
        if norm_locked.is_empty() {
            continue;
        }
        #[cfg(any(windows, target_os = "macos"))]
        let cmp_locked = norm_locked.to_lowercase();
        #[cfg(not(any(windows, target_os = "macos")))]
        let cmp_locked = norm_locked;

        if cmp_file == cmp_locked {
            return true;
        }
    }
    false
}

/// Check whether `file_path` is protected by `locked_nodes` (exact file or descendant of a locked folder).
/// Uses case-insensitive matching on Windows and macOS to match NTFS/APFS semantics.
pub fn is_path_locked(file_path: &str, locked_nodes: &[String]) -> bool {
    let norm_file = normalize_rel(file_path);
    if norm_file.is_empty() {
        return false;
    }
    #[cfg(any(windows, target_os = "macos"))]
    let cmp_file = norm_file.to_lowercase();
    #[cfg(not(any(windows, target_os = "macos")))]
    let cmp_file = norm_file;

    for locked in locked_nodes {
        let norm_locked = normalize_rel(locked);
        if norm_locked.is_empty() {
            continue;
        }
        #[cfg(any(windows, target_os = "macos"))]
        let cmp_locked = norm_locked.to_lowercase();
        #[cfg(not(any(windows, target_os = "macos")))]
        let cmp_locked = norm_locked;

        if cmp_file == cmp_locked
            || (cmp_file.len() > cmp_locked.len()
                && cmp_file.starts_with(&cmp_locked)
                && cmp_file.as_bytes().get(cmp_locked.len()) == Some(&b'/'))
        {
            return true;
        }
    }
    false
}

pub fn resolve_node_path(project: &Project, relative_path: &str) -> Result<PathBuf, ScanError> {
    let root = fs::canonicalize(&project.root_path)?;
    let trimmed = relative_path.trim();
    let candidate = if trimmed.is_empty() {
        root.clone()
    } else {
        let validated = validate_rel_path(trimmed).map_err(|_| ScanError::OutsideRoot)?;
        root.join(&validated)
    };
    let canonical = fs::canonicalize(&candidate)?;
    if !canonical.starts_with(&root) {
        return Err(ScanError::OutsideRoot);
    }
    Ok(canonical)
}

fn read_file_bounded(path: &Path, max_bytes: usize) -> Result<(Vec<u8>, bool), std::io::Error> {
    let file = File::open(path)?;
    let mut bytes = Vec::with_capacity(max_bytes.min(64 * 1024));
    file.take((max_bytes + 1) as u64).read_to_end(&mut bytes)?;
    let truncated = bytes.len() > max_bytes;
    if truncated {
        let mut end = max_bytes;
        // Step back to a valid UTF-8 character boundary so multibyte chars are not sliced mid-sequence
        while end > 0 && (bytes[end] & 0b1100_0000) == 0b1000_0000 {
            end -= 1;
        }
        bytes.truncate(end);
    }
    Ok((bytes, truncated))
}

pub fn read_file_preview(project: &Project, relative_path: &str) -> Result<FilePreview, ScanError> {
    let canonical = resolve_node_path(project, relative_path)?;
    let rel_norm = normalize_rel(relative_path);
    let abs_display = strip_windows_verbatim_prefix(&canonical.to_string_lossy());

    let name = canonical
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| rel_norm.clone());

    let meta = fs::metadata(&canonical)?;
    if meta.is_dir() {
        return Ok(FilePreview {
            relative_path: rel_norm,
            absolute_path: abs_display,
            name,
            size: 0,
            kind: "directory".to_string(),
            mime_type: None,
            content: None,
            data_url: None,
            sheets: None,
            slides: None,
            truncated: false,
        });
    }

    let ext = canonical
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let size = meta.len();

    // Media / PDF via base64 data URL (up to 25MB)
    const MAX_MEDIA_BYTES: u64 = 25 * 1024 * 1024;
    let media_info: Option<(&str, &str)> = match ext.as_str() {
        "png" => Some(("image", "image/png")),
        "jpg" | "jpeg" => Some(("image", "image/jpeg")),
        "gif" => Some(("image", "image/gif")),
        "webp" => Some(("image", "image/webp")),
        "svg" => Some(("image", "image/svg+xml")),
        "bmp" => Some(("image", "image/bmp")),
        "ico" => Some(("image", "image/x-icon")),
        "mp3" => Some(("audio", "audio/mpeg")),
        "wav" => Some(("audio", "audio/wav")),
        "ogg" => Some(("audio", "audio/ogg")),
        "flac" => Some(("audio", "audio/flac")),
        "m4a" | "aac" => Some(("audio", "audio/mp4")),
        "mp4" => Some(("video", "video/mp4")),
        "webm" => Some(("video", "video/webm")),
        "mov" => Some(("video", "video/quicktime")),
        "mkv" => Some(("video", "video/x-matroska")),
        "pdf" => Some(("pdf", "application/pdf")),
        _ => None,
    };

    if let Some((kind, mime)) = media_info {
        if size <= MAX_MEDIA_BYTES {
            let file = File::open(&canonical)?;
            let mut bytes = Vec::with_capacity(size.min(64 * 1024) as usize);
            file.take(MAX_MEDIA_BYTES + 1).read_to_end(&mut bytes)?;
            if bytes.len() as u64 <= MAX_MEDIA_BYTES {
                let actual_size = bytes.len() as u64;
                let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
                return Ok(FilePreview {
                    relative_path: rel_norm,
                    absolute_path: abs_display,
                    name,
                    size: actual_size,
                    kind: kind.to_string(),
                    mime_type: Some(mime.to_string()),
                    content: None,
                    data_url: Some(format!("data:{};base64,{}", mime, b64)),
                    sheets: None,
                    slides: None,
                    truncated: false,
                });
            }
        }
        return Ok(FilePreview {
            relative_path: rel_norm,
            absolute_path: abs_display,
            name,
            size,
            kind: kind.to_string(),
            mime_type: Some(mime.to_string()),
            content: Some("文件超过 25MB，请点击上方「用系统程序打开」流畅播放/查看。".to_string()),
            data_url: None,
            sheets: None,
            slides: None,
            truncated: true,
        });
    }

    // Office OpenXML formats (bounded to MAX_OFFICE_FILE_BYTES = 50 MiB)
    if ext == "docx" {
        if size > MAX_OFFICE_FILE_BYTES {
            return Ok(FilePreview {
                relative_path: rel_norm,
                absolute_path: abs_display,
                name,
                size,
                kind: "docx".to_string(),
                mime_type: Some("application/vnd.openxmlformats-officedocument.wordprocessingml.document".to_string()),
                content: Some("文件超过 50MB 预览安全上限，请使用系统程序打开。".to_string()),
                data_url: None,
                sheets: None,
                slides: None,
                truncated: true,
            });
        }
        let content = extract_docx_text(&canonical).unwrap_or_else(|e| format!("DOCX 解析失败: {}", e));
        return Ok(FilePreview {
            relative_path: rel_norm,
            absolute_path: abs_display,
            name,
            size,
            kind: "docx".to_string(),
            mime_type: Some("application/vnd.openxmlformats-officedocument.wordprocessingml.document".to_string()),
            content: Some(content),
            data_url: None,
            sheets: None,
            slides: None,
            truncated: false,
        });
    }

    if ext == "xlsx" {
        if size > MAX_OFFICE_FILE_BYTES {
            return Ok(FilePreview {
                relative_path: rel_norm,
                absolute_path: abs_display,
                name,
                size,
                kind: "xlsx".to_string(),
                mime_type: Some("application/vnd.openxmlformats-officedocument.spreadsheetml.sheet".to_string()),
                content: Some("文件超过 50MB 预览安全上限，请使用系统程序打开。".to_string()),
                data_url: None,
                sheets: None,
                slides: None,
                truncated: true,
            });
        }
        let sheets = extract_xlsx_sheets(&canonical).ok();
        return Ok(FilePreview {
            relative_path: rel_norm,
            absolute_path: abs_display,
            name,
            size,
            kind: "xlsx".to_string(),
            mime_type: Some("application/vnd.openxmlformats-officedocument.spreadsheetml.sheet".to_string()),
            content: None,
            data_url: None,
            sheets,
            slides: None,
            truncated: false,
        });
    }

    if ext == "pptx" {
        if size > MAX_OFFICE_FILE_BYTES {
            return Ok(FilePreview {
                relative_path: rel_norm,
                absolute_path: abs_display,
                name,
                size,
                kind: "pptx".to_string(),
                mime_type: Some("application/vnd.openxmlformats-officedocument.presentationml.presentation".to_string()),
                content: Some("文件超过 50MB 预览安全上限，请使用系统程序打开。".to_string()),
                data_url: None,
                sheets: None,
                slides: None,
                truncated: true,
            });
        }
        let slides = extract_pptx_slides(&canonical).ok();
        return Ok(FilePreview {
            relative_path: rel_norm,
            absolute_path: abs_display,
            name,
            size,
            kind: "pptx".to_string(),
            mime_type: Some("application/vnd.openxmlformats-officedocument.presentationml.presentation".to_string()),
            content: None,
            data_url: None,
            sheets: None,
            slides,
            truncated: false,
        });
    }

    // CSV / TSV structured table
    if ext == "csv" || ext == "tsv" {
        const MAX_CSV_BYTES: usize = 256 * 1024;
        let (bytes, truncated) = read_file_bounded(&canonical, MAX_CSV_BYTES)?;
        let text = String::from_utf8_lossy(&bytes).to_string();
        let delim = if ext == "tsv" { '\t' } else { ',' };
        let sheet = parse_csv_preview(&text, delim, &name);
        return Ok(FilePreview {
            relative_path: rel_norm,
            absolute_path: abs_display,
            name,
            size,
            kind: "csv".to_string(),
            mime_type: Some("text/csv".to_string()),
            content: Some(text),
            data_url: None,
            sheets: Some(vec![sheet]),
            slides: None,
            truncated,
        });
    }

    let is_text = matches!(
        ext.as_str(),
        "md" | "markdown"
            | "txt"
            | "json"
            | "toml"
            | "yaml"
            | "yml"
            | "rs"
            | "ts"
            | "tsx"
            | "js"
            | "jsx"
            | "css"
            | "scss"
            | "html"
            | "htm"
            | "py"
            | "sh"
            | "ps1"
            | "bat"
            | "cmd"
            | "xml"
            | "ini"
            | "cfg"
            | "env"
            | "lua"
            | "gd"
            | "tscn"
            | "tres"
            | "cs"
            | "cpp"
            | "hpp"
            | "h"
            | "c"
            | "sql"
            | "log"
            | "gitignore"
            | ""
    );

    if !is_text {
        return Ok(FilePreview {
            relative_path: rel_norm,
            absolute_path: abs_display,
            name,
            size,
            kind: "binary".to_string(),
            mime_type: None,
            content: None,
            data_url: None,
            sheets: None,
            slides: None,
            truncated: false,
        });
    }

    let is_html = matches!(ext.as_str(), "html" | "htm");
    let max_bytes: usize = if is_html {
        10 * 1024 * 1024 // 10 MB for HTML/single-file games
    } else {
        2 * 1024 * 1024 // 2 MB for code, markdown, JSON, configs
    };

    let (bytes, truncated) = read_file_bounded(&canonical, max_bytes)?;
    // Extensionless binary files (e.g. compiled executables, DB files) must not render as garbled text
    if ext.is_empty() && bytes.iter().take(8192).any(|&b| b == 0) {
        return Ok(FilePreview {
            relative_path: rel_norm,
            absolute_path: abs_display,
            name,
            size,
            kind: "binary".to_string(),
            mime_type: None,
            content: None,
            data_url: None,
            sheets: None,
            slides: None,
            truncated: false,
        });
    }
    let text = String::from_utf8_lossy(&bytes).to_string();
    let kind = if is_html {
        "html"
    } else if ext == "md" || ext == "markdown" {
        "markdown"
    } else {
        "text"
    };

    Ok(FilePreview {
        relative_path: rel_norm,
        absolute_path: abs_display,
        name,
        size,
        kind: kind.to_string(),
        mime_type: Some(if is_html { "text/html" } else { "text/plain" }.to_string()),
        content: Some(text),
        data_url: None,
        sheets: None,
        slides: None,
        truncated,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{IdeSyncConfig, NodeRole, TodoItem, TodoPriority, VirtualNode};
    use uuid::Uuid;

    fn mk_node(id: &str, children: Vec<FileNode>) -> FileNode {
        FileNode {
            id: id.to_string(),
            name: id.rsplit('/').next().unwrap_or(id).to_string(),
            display_name: None,
            relative_path: id.to_string(),
            logical_parent: None,
            locked_by_human: false,
            is_virtual: false,
            node_role: None,
            is_dir: true,
            size: 0,
            modified_at: None,
            extension: None,
            version_group: None,
            version_tag: None,
            is_final: false,
            stage_id: None,
            note: None,
            todo_count: 0,
            todo_done_count: 0,
            children,
        }
    }

    fn sample_project(root: &Path) -> Project {
        Project {
            id: "scan-demo".to_string(),
            name: "ScanDemo".to_string(),
            root_path: root.to_string_lossy().to_string(),
            template_id: "software_dev".to_string(),
            description: String::new(),
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
            ignore_patterns: default_ignore_patterns(),
            stages: vec![],
            reviews: vec![],
            todos: vec![],
            version_finals: HashMap::new(),
            node_stage_links: HashMap::new(),
            node_notes: HashMap::new(),
            custom_fields: HashMap::new(),
            node_parent_overrides: HashMap::new(),
            node_orders: HashMap::new(),
            human_locked_nodes: vec![],
            change_notices: vec![],
            node_aliases: HashMap::new(),
            virtual_nodes: vec![],
            hidden_nodes: vec![],
            node_links: vec![],
            node_colors: HashMap::new(),
            node_triage: HashMap::new(),
            node_roles: HashMap::new(),
            sub_canvases: vec![],
            arch_guardrails: vec![],
            causal_veins: vec![],
            guardrail_changelog: vec![],
            ide_sync: IdeSyncConfig::default(),
            alias_language: None,
            git_sync_enabled: false,
        }
    }

    fn find_node<'a>(node: &'a FileNode, id: &str) -> Option<&'a FileNode> {
        if node.id == id {
            return Some(node);
        }
        for c in &node.children {
            if let Some(found) = find_node(c, id) {
                return Some(found);
            }
        }
        None
    }

    #[test]
    fn normalize_and_validate_rel_path_handle_unicode_spaces_special_chars_and_traversal() {
        assert_eq!(normalize_rel("  ././src\\nested/file.rs/ "), "src/nested/file.rs");
        assert_eq!(normalize_rel("///"), "");

        // Valid relative paths including CJK, spaces, dotfiles, and punctuation
        assert_eq!(validate_rel_path("src\\main.rs").unwrap(), "src/main.rs");
        assert_eq!(validate_rel_path("./src/./lib.rs").unwrap(), "src/lib.rs");
        assert_eq!(
            validate_rel_path("中文 目录/设计稿 (v1)[草稿]@team+1&2#3.md").unwrap(),
            "中文 目录/设计稿 (v1)[草稿]@team+1&2#3.md"
        );
        assert_eq!(validate_rel_path(".github/workflows/ci.yml").unwrap(), ".github/workflows/ci.yml");

        // Rejected paths: empty, root-only, traversal, absolute, drive prefix, NUL byte
        for bad in [
            "",
            "   ",
            ".",
            "./",
            "/",
            "/etc/passwd",
            "../secret.txt",
            "src/../secret.txt",
            "src/sub/..",
            "a\0b.rs",
            "C:\\Windows\\win.ini",
            "C:/Windows/win.ini",
        ] {
            assert!(
                validate_rel_path(bad).is_err(),
                "expected validate_rel_path({:?}) to fail",
                bad
            );
        }
    }

    #[test]
    fn insert_node_under_moves_subtree_without_cloning_and_preserves_on_miss() {
        let mut root = mk_node(
            "",
            vec![
                mk_node("a", vec![mk_node("a/b", vec![mk_node("a/b/c", vec![])])]),
                mk_node("other", vec![]),
            ],
        );

        let moved = mk_node("moved", vec![mk_node("moved/leaf", vec![])]);
        let mut slot = Some(moved);
        assert!(insert_node_under(&mut root, "a/b/c", &mut slot));
        assert!(slot.is_none(), "node must be moved out of Option when target matches");
        assert_eq!(root.children[0].children[0].children[0].children.len(), 1);
        assert_eq!(
            root.children[0].children[0].children[0].children[0].id,
            "moved"
        );

        let mut miss_slot = Some(mk_node("orphan", vec![]));
        assert!(!insert_node_under(&mut root, "does/not/exist", &mut miss_slot));
        assert!(
            miss_slot.is_some(),
            "node must stay intact in Option when target parent is missing"
        );
    }

    #[test]
    fn strip_windows_verbatim_prefix_preserves_unc_and_strips_drive_prefix() {
        assert_eq!(
            strip_windows_verbatim_prefix(r"\\?\UNC\server\share\proj\src\lib.rs"),
            r"\\server\share\proj\src\lib.rs"
        );
        assert_eq!(
            strip_windows_verbatim_prefix(r"\\?\D:\Workspace\DemoRepo\src\lib.rs"),
            r"D:\Workspace\DemoRepo\src\lib.rs"
        );
        assert_eq!(
            strip_windows_verbatim_prefix("/opt/demo/repo/src/lib.rs"),
            "/opt/demo/repo/src/lib.rs"
        );
    }

    #[test]
    fn validate_rel_path_rejects_control_chars_and_windows_drive_prefixes() {
        assert!(validate_rel_path("src/foo\nbar.rs").is_err());
        assert!(validate_rel_path("src/foo\rbar.rs").is_err());
        assert!(validate_rel_path("C:/Windows/System32/cmd.exe").is_err());
        assert!(validate_rel_path("C:relative.txt").is_err());
        assert_eq!(validate_rel_path("src/ok.rs").unwrap(), "src/ok.rs");
    }

    #[test]
    fn lock_matching_and_rel_within_prevent_sibling_prefix_collisions() {
        let locked = vec!["".to_string(), "src/core".to_string(), "./docs\\spec.md".to_string()];

        assert!(!is_path_locked("", &locked));
        assert!(!is_path_directly_locked("", &locked));

        // Direct file & dir locks
        assert!(is_path_directly_locked("src/core", &locked));
        assert!(is_path_locked("src/core", &locked));
        assert!(is_path_directly_locked("docs/spec.md", &locked));

        // Descendant of locked dir is protected by `is_path_locked` but not directly locked
        assert!(!is_path_directly_locked("src/core/engine.rs", &locked));
        assert!(is_path_locked("src/core/engine.rs", &locked));

        // Sibling prefix (`src/core2`) must NEVER false-match `src/core`
        assert!(!is_path_locked("src/core2/engine.rs", &locked));
        assert!(!rel_is_within("src/core2/engine.rs", "src/core"));
        assert!(rel_is_within("src/core/engine.rs", "src/core"));
        assert!(!rel_is_within("", "src/core"));
        assert!(!rel_is_within("src/core", ""));

        #[cfg(windows)]
        {
            assert!(is_path_locked("SRC\\CORE\\Engine.RS", &locked));
            assert!(is_path_directly_locked("DOCS/SPEC.MD", &locked));
            assert!(rel_eq("SRC/Core", "src\\core"));
        }
    }

    #[test]
    fn scan_project_tree_handles_ignore_rules_cjk_spaces_special_names_versions_and_depth() {
        let tmp = std::env::temp_dir().join(format!("ambervein_scan_full_{}", Uuid::new_v4()));
        fs::create_dir_all(tmp.join("设计 文档/子目录 (最终)")).unwrap();
        fs::create_dir_all(tmp.join("NODE_MODULES/pkg")).unwrap();
        fs::create_dir_all(tmp.join("custom_ignored")).unwrap();
        fs::create_dir_all(tmp.join("assets")).unwrap();

        fs::write(tmp.join("设计 文档/需求 说明 [v1].md"), "# 需求").unwrap();
        fs::write(tmp.join("设计 文档/子目录 (最终)/notes #1@2+3&4.txt"), "hello").unwrap();
        fs::write(tmp.join(".env.example"), "PORT=3721").unwrap();
        fs::write(tmp.join("NODE_MODULES/pkg/index.js"), "ignored").unwrap();
        fs::write(tmp.join("custom_ignored/skip.txt"), "ignored").unwrap();
        fs::write(tmp.join("assets/poster_v1.png"), b"v1").unwrap();
        fs::write(tmp.join("assets/poster_v2.png"), b"v2").unwrap();
        fs::write(tmp.join("assets/poster_v10.png"), b"v10").unwrap();

        let mut proj = sample_project(&tmp);
        proj.ignore_patterns.push("custom_ignored".to_string());
        proj.todos.push(TodoItem {
            id: "td-1".to_string(),
            title: "Review spec".to_string(),
            node_path: Some("设计 文档/需求 说明 [v1].md".to_string()),
            stage_id: None,
            status: TodoStatus::Done,
            priority: TodoPriority::Medium,
            assignee: "Human".to_string(),
            start_date: None,
            due_date: None,
            tags: vec![],
            context: None,
            review_id: None,
            commit_hash: None,
            dispatch_mode: None,
            claimed_by: None,
            claimed_at: None,
            worktree_branch: None,
            related_docs: vec![],
            verification_matrix: vec![],
            review_pins: vec![],
            evidences: vec![],
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        });

        // Missing root error
        let mut bad_proj = sample_project(&tmp.join("missing_root"));
        bad_proj.name = "Missing".to_string();
        assert!(matches!(
            scan_project_tree(&bad_proj, 5),
            Err(ScanError::RootMissing(_))
        ));

        // Full scan
        let res = scan_project_tree_with_locale(&proj, 5, Some("en")).unwrap();
        assert!(find_node(&res.root, "NODE_MODULES").is_none(), "case-insensitive ignore must skip NODE_MODULES");
        assert!(find_node(&res.root, "custom_ignored").is_none());
        assert!(find_node(&res.root, ".env.example").is_some());

        let cjk_doc = find_node(&res.root, "设计 文档/需求 说明 [v1].md").expect("CJK + space file present");
        assert_eq!(cjk_doc.todo_count, 1);
        assert_eq!(cjk_doc.todo_done_count, 1);
        assert!(find_node(&res.root, "设计 文档/子目录 (最终)/notes #1@2+3&4.txt").is_some());

        // Version group natural sorting: v1 < v2 < v10, with v10 automatically marked final
        assert_eq!(res.version_groups.len(), 1);
        let vg = &res.version_groups[0];
        let names: Vec<&str> = vg.files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, vec!["poster_v1.png", "poster_v2.png", "poster_v10.png"]);
        assert_eq!(vg.final_path.as_deref(), Some("assets/poster_v10.png"));
        assert!(find_node(&res.root, "assets/poster_v10.png").unwrap().is_final);

        // Explicit version_finals pin overrides automatic choice
        proj.version_finals
            .insert(vg.group_key.clone(), "assets/poster_v2.png".to_string());
        let res_pinned = scan_project_tree(&proj, 5).unwrap();
        assert_eq!(
            res_pinned.version_groups[0].final_path.as_deref(),
            Some("assets/poster_v2.png")
        );
        assert!(find_node(&res_pinned.root, "assets/poster_v2.png").unwrap().is_final);
        assert!(!find_node(&res_pinned.root, "assets/poster_v10.png").unwrap().is_final);

        // Depth limit 0 returns only root node with empty children
        let res_d0 = scan_project_tree(&proj, 0).unwrap();
        assert!(res_d0.root.children.is_empty());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn virtual_nodes_logical_reparenting_cycles_hidden_pruning_and_sibling_orders() {
        let tmp = std::env::temp_dir().join(format!("ambervein_scan_logic_{}", Uuid::new_v4()));
        fs::create_dir_all(tmp.join("dir_a/sub")).unwrap();
        fs::create_dir_all(tmp.join("dir_b")).unwrap();
        fs::write(tmp.join("dir_a/alpha.rs"), "a").unwrap();
        fs::write(tmp.join("dir_a/beta.rs"), "b").unwrap();
        fs::write(tmp.join("dir_a/secret.rs"), "hidden").unwrap();
        fs::write(tmp.join("realized.md"), "already on disk").unwrap();

        let mut proj = sample_project(&tmp);
        // Virtual nodes: one still virtual, one already materialized on disk (must not duplicate!)
        proj.virtual_nodes = vec![
            VirtualNode {
                id: "planned_module".to_string(),
                name: "planned_module".to_string(),
                display_name: Some("规划模块".to_string()),
                parent_path: "dir_b".to_string(),
                is_dir: true,
                role: Some(NodeRole::Converge),
                created_at: "2026-01-01T00:00:00Z".to_string(),
            },
            VirtualNode {
                id: "realized.md".to_string(),
                name: "realized.md".to_string(),
                display_name: Some("Should Skip".to_string()),
                parent_path: "".to_string(),
                is_dir: false,
                role: None,
                created_at: "2026-01-01T00:00:00Z".to_string(),
            },
        ];
        // Logical reparenting:
        // - valid move: dir_a/alpha.rs -> dir_b
        // - invalid self-move: dir_b -> dir_b (ignored)
        // - invalid move folder into own descendant: dir_a -> dir_a/sub (ignored)
        // - missing target parent: dir_a/beta.rs -> ghost_dir (falls back to root)
        proj.node_parent_overrides.insert("dir_a/alpha.rs".into(), "dir_b".into());
        proj.node_parent_overrides.insert("dir_b".into(), "dir_b".into());
        proj.node_parent_overrides.insert("dir_a".into(), "dir_a/sub".into());
        proj.node_parent_overrides.insert("dir_a/beta.rs".into(), "ghost_dir".into());

        // Hidden node pruned
        proj.hidden_nodes = vec!["dir_a/secret.rs".into()];

        // Sibling ordering on root: place dir_b before dir_a, unlisted siblings follow in default order
        proj.node_orders
            .insert("".into(), vec!["dir_b".into(), "dir_a".into()]);

        let res = scan_project_tree(&proj, 5).unwrap();
        assert!(find_node(&res.root, "dir_a/secret.rs").is_none());

        // Root order: dir_b first, dir_a second, then remaining unlisted children (dir_a/beta.rs fallback + realized.md)
        assert_eq!(res.root.children[0].id, "dir_b");
        assert_eq!(res.root.children[1].id, "dir_a");

        // realized.md appears once and is NOT virtual
        let realized_matches: Vec<&FileNode> = res
            .root
            .children
            .iter()
            .filter(|c| c.id == "realized.md")
            .collect();
        assert_eq!(realized_matches.len(), 1);
        assert!(!realized_matches[0].is_virtual);

        // dir_b contains reparented dir_a/alpha.rs and virtual planned_module with Converge role
        let dir_b = find_node(&res.root, "dir_b").unwrap();
        assert!(dir_b.children.iter().any(|c| c.id == "dir_a/alpha.rs"));
        let planned = dir_b.children.iter().find(|c| c.id == "planned_module").unwrap();
        assert!(planned.is_virtual);
        assert_eq!(planned.node_role, Some(NodeRole::Converge));
        assert_eq!(planned.display_name.as_deref(), Some("规划模块"));

        // dir_a/beta.rs fell back to root because ghost_dir does not exist
        assert!(res.root.children.iter().any(|c| c.id == "dir_a/beta.rs"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn build_virtual_scan_from_entries_filters_git_ambervein_and_matches_locale_rules() {
        let mut proj = sample_project(Path::new("virtual_root"));
        proj.ignore_patterns = vec!["dist".to_string()]; // intentionally omit .git & .ambervein to prove hard-coded filter
        proj.alias_language = Some("zh-CN".to_string());

        let entries = vec![
            VirtualGitTreeEntry { relative_path: "".into(), size: 0 },
            VirtualGitTreeEntry { relative_path: ".git/HEAD".into(), size: 23 },
            VirtualGitTreeEntry { relative_path: ".ambervein/project.json".into(), size: 100 },
            VirtualGitTreeEntry { relative_path: "DIST/bundle.js".into(), size: 500 },
            VirtualGitTreeEntry { relative_path: "src/engine.rs".into(), size: 120 },
            VirtualGitTreeEntry { relative_path: "中文 目录/报告 v1.md".into(), size: 64 },
            VirtualGitTreeEntry { relative_path: "中文 目录/报告 v2.md".into(), size: 80 },
        ];

        let res = build_virtual_scan_from_entries_with_locale(&proj, &entries, 5, Some("en"));
        assert_eq!(res.stats.total_files, 3);
        assert_eq!(res.stats.total_dirs, 2);
        assert_eq!(res.stats.total_size, 264);
        assert!(find_node(&res.root, ".git").is_none());
        assert!(find_node(&res.root, ".ambervein").is_none());
        assert!(find_node(&res.root, "DIST").is_none());

        // Project alias_language ("zh-CN") overrides app_locale ("en")
        let src_dir = find_node(&res.root, "src").unwrap();
        assert_eq!(src_dir.display_name.as_deref(), Some("核心源码"));
        assert_eq!(res.version_groups.len(), 1);
    }

    #[test]
    fn read_file_preview_handles_all_kinds_utf8_truncation_unicode_paths_and_traversal() {
        let tmp = std::env::temp_dir().join(format!("ambervein_preview_{}", Uuid::new_v4()));
        fs::create_dir_all(tmp.join("中文 文件夹")).unwrap();
        fs::write(tmp.join("中文 文件夹/说明 文档.md"), "# 标题\n内容").unwrap();
        fs::write(tmp.join("page.html"), "<h1>Hi</h1>").unwrap();
        fs::write(tmp.join("data.tsv"), "k\tv\n1\t2\n").unwrap();
        fs::write(tmp.join("icon.png"), b"\x89PNG\r\n\x1a\n").unwrap();
        fs::write(tmp.join("Makefile"), "all:\n\techo ok\n").unwrap();
        fs::write(tmp.join("rawbin"), b"\x7fELF\x00\x01\x02").unwrap();
        fs::write(tmp.join("archive.unknownext"), b"blob").unwrap();
        fs::write(tmp.join("cjk_trunc.txt"), "中".repeat(10)).unwrap();

        let proj = sample_project(&tmp);

        // Directory preview
        let dir_prev = read_file_preview(&proj, "中文 文件夹").unwrap();
        assert_eq!(dir_prev.kind, "directory");
        assert!(dir_prev.content.is_none());

        // Markdown with Chinese + space path
        let md_prev = read_file_preview(&proj, "中文 文件夹/说明 文档.md").unwrap();
        assert_eq!(md_prev.kind, "markdown");
        assert_eq!(md_prev.content.as_deref(), Some("# 标题\n内容"));

        // HTML
        let html_prev = read_file_preview(&proj, "page.html").unwrap();
        assert_eq!(html_prev.kind, "html");
        assert_eq!(html_prev.mime_type.as_deref(), Some("text/html"));

        // TSV parsed as CSV table
        let tsv_prev = read_file_preview(&proj, "data.tsv").unwrap();
        assert_eq!(tsv_prev.kind, "csv");
        assert_eq!(tsv_prev.sheets.as_ref().unwrap().len(), 1);

        // Media base64 data URL
        let png_prev = read_file_preview(&proj, "icon.png").unwrap();
        assert_eq!(png_prev.kind, "image");
        assert!(png_prev
            .data_url
            .as_deref()
            .unwrap()
            .starts_with("data:image/png;base64,"));

        // Extensionless text vs extensionless binary vs unknown binary ext
        assert_eq!(read_file_preview(&proj, "Makefile").unwrap().kind, "text");
        assert_eq!(read_file_preview(&proj, "rawbin").unwrap().kind, "binary");
        assert_eq!(read_file_preview(&proj, "archive.unknownext").unwrap().kind, "binary");

        // UTF-8 multibyte safe truncation in read_file_bounded (each '中' is 3 bytes; max_bytes=5 -> 3 bytes)
        let (bounded, truncated) = read_file_bounded(&tmp.join("cjk_trunc.txt"), 5).unwrap();
        assert!(truncated);
        assert_eq!(bounded.len(), 3);
        assert_eq!(std::str::from_utf8(&bounded).unwrap(), "中");

        // Path traversal rejected
        assert!(matches!(
            read_file_preview(&proj, "../outside.txt"),
            Err(ScanError::OutsideRoot)
        ));

        let _ = fs::remove_dir_all(&tmp);
    }
}
