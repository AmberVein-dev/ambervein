//! Zero-token leaf file auto-subtitle extractor.
//!
//! Reads at most the first 4 KiB of an unaliased leaf source/doc file via `validate_rel_path` +
//! `resolve_node_path` and derives a concise human-readable subtitle from either:
//! 1. The first meaningful header doc/comment line (or Markdown `#` title), OR
//! 2. The primary exported symbol / component / type name (skipping duplicates of the filename stem).
//!
//! Strictly read-only and ephemeral: NEVER persisted to `.ambervein/` and NEVER overrides an
//! explicit user/AI `node_aliases` entry.

use crate::models::Project;
use crate::scanner::{normalize_rel, resolve_node_path, validate_rel_path};
use std::fs::File;
use std::io::Read;

const MAX_HEADER_BYTES: usize = 4096;
const MAX_COMMENT_SCAN_LINES: usize = 20;
const MAX_EXPORT_SCAN_LINES: usize = 40;
const MAX_SUBTITLE_CHARS: usize = 48;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LangFamily {
    Rust,
    JsTs,
    Python,
    Go,
    CStyle,
    HashScript,
    Sql,
    Markdown,
}

fn classify_extension(rel_path: &str) -> Option<LangFamily> {
    let lower = rel_path.to_ascii_lowercase();
    let fname = lower.rsplit('/').next().unwrap_or(&lower);
    if fname.ends_with(".d.ts") || fname.ends_with(".min.js") || fname.ends_with(".min.css") {
        return None;
    }
    let (_, ext) = fname.rsplit_once('.')?;
    match ext {
        "rs" => Some(LangFamily::Rust),
        "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" => Some(LangFamily::JsTs),
        "py" => Some(LangFamily::Python),
        "go" => Some(LangFamily::Go),
        "java" | "kt" | "swift" | "cs" | "c" | "cc" | "cpp" | "h" | "hpp" | "php" => {
            Some(LangFamily::CStyle)
        }
        "rb" | "sh" | "bash" | "zsh" | "ps1" => Some(LangFamily::HashScript),
        "sql" => Some(LangFamily::Sql),
        "md" | "mdx" | "markdown" => Some(LangFamily::Markdown),
        _ => None,
    }
}

fn read_header_prefix(project: &Project, rel_path: &str) -> Option<String> {
    let norm = normalize_rel(rel_path);
    if norm.is_empty() {
        return None;
    }
    let validated = validate_rel_path(&norm).ok()?;
    let resolved = resolve_node_path(project, &validated).ok()?;
    if !resolved.is_file() {
        return None;
    }
    let file = File::open(&resolved).ok()?;
    let mut buf = Vec::with_capacity(MAX_HEADER_BYTES.min(2048));
    file.take(MAX_HEADER_BYTES as u64).read_to_end(&mut buf).ok()?;
    if buf.is_empty() || buf.contains(&0) {
        return None;
    }
    // Trim UTF-8 BOM if present
    let slice = buf.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&buf);
    let text = String::from_utf8_lossy(slice);
    Some(text.into_owned())
}

fn is_boilerplate_comment(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    const SKIP_PREFIXES: [&str; 14] = [
        "spdx-license-identifier",
        "copyright",
        "licensed under",
        "all rights reserved",
        "eslint-disable",
        "@ts-",
        "prettier-ignore",
        "noinspection",
        "fmt:",
        "coding:",
        "-*-",
        "go:generate",
        "go:build",
        "+build",
    ];
    if SKIP_PREFIXES.iter().any(|p| lower.contains(p)) {
        return true;
    }
    if lower.starts_with("http://") || lower.starts_with("https://") || lower == "use strict" {
        return true;
    }
    let cjk_chars = text.chars().filter(|c| (*c as u32) >= 0x4E00).count();
    if cjk_chars >= 2 {
        return false;
    }
    let meaningful_chars = text
        .chars()
        .filter(|c| c.is_alphanumeric() || (*c as u32) >= 0x4E00)
        .count();
    meaningful_chars < 3
}

fn clean_and_truncate_subtitle(raw: &str) -> Option<String> {
    let collapsed: String = raw
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim_matches(|c: char| matches!(c, '*' | '#' | '-' | '=' | '/' | '!' | ':'))
        .trim()
        .to_string();
    if collapsed.is_empty() || is_boilerplate_comment(&collapsed) {
        return None;
    }
    let char_count = collapsed.chars().count();
    if char_count <= MAX_SUBTITLE_CHARS {
        return Some(collapsed);
    }
    let truncated: String = collapsed.chars().take(MAX_SUBTITLE_CHARS - 1).collect();
    Some(format!("{}…", truncated.trim_end()))
}

fn parse_block_comment_open(trimmed: &str) -> Option<(&str, bool)> {
    let after_open = trimmed.strip_prefix("/*")?;
    let (raw_body, closed) = match after_open.split_once("*/") {
        Some((before, _)) => (before, true),
        None => (after_open, false),
    };
    let body = raw_body.trim_start_matches(['*', '!']).trim();
    Some((body, closed))
}

fn parse_block_comment_cont(trimmed: &str) -> (&str, bool) {
    let (raw_body, closed) = match trimmed.split_once("*/") {
        Some((before, _)) => (before, true),
        None => (trimmed, false),
    };
    let body = raw_body.trim_start_matches('*').trim();
    (body, closed)
}

fn extract_markdown_heading(text: &str) -> Option<String> {
    let mut in_frontmatter = false;
    for (idx, raw_line) in text.lines().take(MAX_COMMENT_SCAN_LINES).enumerate() {
        let trimmed = raw_line.trim();
        if idx == 0 && trimmed == "---" {
            in_frontmatter = true;
            continue;
        }
        if in_frontmatter {
            if trimmed == "---" {
                in_frontmatter = false;
            }
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("# ") {
            return clean_and_truncate_subtitle(rest);
        }
        if let Some(rest) = trimmed.strip_prefix("## ") {
            return clean_and_truncate_subtitle(rest);
        }
    }
    None
}

fn extract_header_comment(text: &str, lang: LangFamily, rel_path: &str) -> Option<String> {
    let fname = rel_path.rsplit('/').next().unwrap_or(rel_path);
    let stem = fname.rsplit_once('.').map(|(s, _)| s).unwrap_or(fname);
    let fname_key = normalize_stem_key(fname);
    let stem_key = normalize_stem_key(stem);
    let accept = |raw: &str| -> Option<String> {
        let sub = clean_and_truncate_subtitle(raw)?;
        let k = normalize_stem_key(&sub);
        if !k.is_empty() && (k == stem_key || k == fname_key) {
            return None;
        }
        Some(sub)
    };

    if lang == LangFamily::Markdown {
        return extract_markdown_heading(text).and_then(|s| accept(&s));
    }

    let mut in_block_comment = false;
    let mut in_py_docstring: Option<&str> = None;

    for (idx, raw_line) in text.lines().take(MAX_COMMENT_SCAN_LINES).enumerate() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if idx == 0 && trimmed.starts_with("#!") {
            continue;
        }

        match lang {
            LangFamily::Rust => {
                if in_block_comment {
                    let (body, closed) = parse_block_comment_cont(trimmed);
                    if closed {
                        in_block_comment = false;
                    }
                    if let Some(sub) = accept(body) {
                        return Some(sub);
                    }
                    continue;
                }
                if trimmed.starts_with("#![") {
                    continue;
                }
                if let Some(rest) = trimmed
                    .strip_prefix("//!")
                    .or_else(|| trimmed.strip_prefix("///"))
                    .or_else(|| trimmed.strip_prefix("//"))
                {
                    if let Some(sub) = accept(rest) {
                        return Some(sub);
                    }
                    continue;
                }
                if let Some((body, closed)) = parse_block_comment_open(trimmed) {
                    if !closed {
                        in_block_comment = true;
                    }
                    if let Some(sub) = accept(body) {
                        return Some(sub);
                    }
                    continue;
                }
                break;
            }
            LangFamily::JsTs | LangFamily::Go | LangFamily::CStyle => {
                if in_block_comment {
                    let (body, closed) = parse_block_comment_cont(trimmed);
                    if closed {
                        in_block_comment = false;
                    }
                    if let Some(sub) = accept(body) {
                        return Some(sub);
                    }
                    continue;
                }
                if trimmed == "'use strict';"
                    || trimmed == "\"use strict\";"
                    || trimmed == "'use client';"
                    || trimmed == "\"use client\";"
                    || trimmed.starts_with("<?php")
                {
                    continue;
                }
                if let Some(rest) = trimmed.strip_prefix("//") {
                    if let Some(sub) = accept(rest) {
                        return Some(sub);
                    }
                    continue;
                }
                if let Some((body, closed)) = parse_block_comment_open(trimmed) {
                    if !closed {
                        in_block_comment = true;
                    }
                    if let Some(sub) = accept(body) {
                        return Some(sub);
                    }
                    continue;
                }
                break;
            }
            LangFamily::Python => {
                if let Some(delim) = in_py_docstring {
                    let (body, closed) = match trimmed.split_once(delim) {
                        Some((before, _)) => (before.trim(), true),
                        None => (trimmed, false),
                    };
                    if closed {
                        in_py_docstring = None;
                    }
                    if let Some(sub) = accept(body) {
                        return Some(sub);
                    }
                    continue;
                }
                if let Some(rest) = trimmed.strip_prefix('#') {
                    if let Some(sub) = accept(rest) {
                        return Some(sub);
                    }
                    continue;
                }
                let mut matched_doc = false;
                for delim in ["\"\"\"", "'''"] {
                    if let Some(after) = trimmed.strip_prefix(delim) {
                        matched_doc = true;
                        let (body, closed) = match after.split_once(delim) {
                            Some((inner, _)) => (inner, true),
                            None => (after, false),
                        };
                        if !closed {
                            in_py_docstring = Some(delim);
                        }
                        if let Some(sub) = accept(body) {
                            return Some(sub);
                        }
                        break;
                    }
                }
                if matched_doc {
                    continue;
                }
                break;
            }
            LangFamily::HashScript => {
                if let Some(rest) = trimmed.strip_prefix('#') {
                    if let Some(sub) = accept(rest) {
                        return Some(sub);
                    }
                    continue;
                }
                break;
            }
            LangFamily::Sql => {
                if let Some(rest) = trimmed.strip_prefix("--") {
                    if let Some(sub) = accept(rest) {
                        return Some(sub);
                    }
                    continue;
                }
                break;
            }
            LangFamily::Markdown => unreachable!(),
        }
    }
    None
}

fn take_ident(s: &str) -> Option<&str> {
    let trimmed = s.trim_start();
    let end = trimmed
        .bytes()
        .take_while(|&b| b.is_ascii_alphanumeric() || b == b'_' || b == b'$')
        .count();
    if end == 0 {
        return None;
    }
    let first = trimmed.as_bytes()[0];
    if first.is_ascii_digit() {
        return None;
    }
    Some(&trimmed[..end])
}

fn normalize_stem_key(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

fn extract_primary_export(text: &str, lang: LangFamily, rel_path: &str) -> Option<String> {
    let fname = rel_path.rsplit('/').next().unwrap_or(rel_path);
    let stem = fname.rsplit_once('.').map(|(s, _)| s).unwrap_or(fname);
    let stem_key = normalize_stem_key(stem);

    for raw_line in text.lines().take(MAX_EXPORT_SCAN_LINES) {
        let trimmed = raw_line.trim_start();
        if trimmed.is_empty()
            || trimmed.starts_with("//")
            || trimmed.starts_with('#')
            || trimmed.starts_with('*')
            || trimmed.starts_with("/*")
        {
            continue;
        }
        let candidate: Option<&str> = match lang {
            LangFamily::Rust => {
                if let Some(rest) = trimmed.strip_prefix("pub ") {
                    let rest = rest
                        .strip_prefix("async ")
                        .or_else(|| rest.strip_prefix("unsafe "))
                        .unwrap_or(rest);
                    let mut found = None;
                    for kw in ["fn ", "struct ", "enum ", "trait ", "type ", "const "] {
                        if let Some(after) = rest.strip_prefix(kw) {
                            found = take_ident(after);
                            break;
                        }
                    }
                    found
                } else {
                    None
                }
            }
            LangFamily::JsTs => {
                if let Some(rest) = trimmed.strip_prefix("export ") {
                    let rest = rest.strip_prefix("default ").unwrap_or(rest);
                    let rest = rest.strip_prefix("async ").unwrap_or(rest);
                    let rest = rest.strip_prefix("declare ").unwrap_or(rest);
                    let mut found = None;
                    for kw in [
                        "function ",
                        "class ",
                        "const ",
                        "interface ",
                        "type ",
                        "enum ",
                    ] {
                        if let Some(after) = rest.strip_prefix(kw) {
                            found = take_ident(after);
                            break;
                        }
                    }
                    found
                } else {
                    None
                }
            }
            LangFamily::Python => {
                if raw_line.starts_with(' ') || raw_line.starts_with('\t') {
                    None
                } else {
                    let rest = trimmed.strip_prefix("async ").unwrap_or(trimmed);
                    let id = rest
                        .strip_prefix("class ")
                        .or_else(|| rest.strip_prefix("def "))
                        .and_then(take_ident);
                    id.filter(|name| !name.starts_with('_'))
                }
            }
            LangFamily::Go => {
                if raw_line.starts_with(' ') || raw_line.starts_with('\t') {
                    None
                } else {
                    let id = trimmed
                        .strip_prefix("func ")
                        .or_else(|| trimmed.strip_prefix("type "))
                        .and_then(take_ident);
                    id.filter(|name| name.chars().next().is_some_and(|c| c.is_ascii_uppercase()))
                }
            }
            LangFamily::CStyle => {
                if let Some(rest) = trimmed.strip_prefix("public ") {
                    let rest = rest
                        .strip_prefix("final ")
                        .or_else(|| rest.strip_prefix("abstract "))
                        .or_else(|| rest.strip_prefix("static "))
                        .or_else(|| rest.strip_prefix("sealed "))
                        .unwrap_or(rest);
                    let mut found = None;
                    for kw in ["class ", "interface ", "enum ", "struct ", "record "] {
                        if let Some(after) = rest.strip_prefix(kw) {
                            found = take_ident(after);
                            break;
                        }
                    }
                    found
                } else {
                    None
                }
            }
            LangFamily::HashScript | LangFamily::Sql | LangFamily::Markdown => None,
        };

        if let Some(sym) = return_if_distinct(candidate, &stem_key) {
            return Some(sym);
        }
    }
    None
}

fn return_if_distinct(cand: Option<&str>, stem_key: &str) -> Option<String> {
    let sym = cand?;
    if sym.len() < 2 {
        return None;
    }
    let k = normalize_stem_key(sym);
    if !k.is_empty() && k == stem_key {
        return None;
    }
    clean_and_truncate_subtitle(sym)
}

/// Extract a zero-token default subtitle for an unaliased leaf file on disk.
/// Returns `None` for directories, binary/unsupported files, or files with no useful header/export.
pub fn extract_leaf_auto_subtitle(project: &Project, rel_path: &str) -> Option<String> {
    let lang = classify_extension(rel_path)?;
    let prefix = read_header_prefix(project, rel_path)?;
    extract_header_comment(&prefix, lang, rel_path)
        .or_else(|| extract_primary_export(&prefix, lang, rel_path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::IdeSyncConfig;
    use std::collections::HashMap;
    use std::fs;
    use std::path::Path;
    use uuid::Uuid;

    fn mk_project(root: &Path) -> Project {
        Project {
            id: "sub_test".to_string(),
            name: "SubTest".to_string(),
            root_path: root.to_string_lossy().to_string(),
            template_id: "software_dev".to_string(),
            description: String::new(),
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
            ignore_patterns: vec![],
            stages: vec![],
            reviews: vec![],
            todos: vec![],
            version_finals: HashMap::new(),
            node_stage_links: HashMap::new(),
            node_notes: HashMap::new(),
            custom_fields: HashMap::new(),
            node_parent_overrides: HashMap::new(),
            node_orders: HashMap::new(),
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

    #[test]
    fn extracts_header_comments_docstrings_and_primary_exports_safely() {
        let tmp = std::env::temp_dir().join(format!("ambervein_auto_sub_{}", Uuid::new_v4()));
        fs::create_dir_all(tmp.join("src")).unwrap();

        fs::write(
            tmp.join("src/engine.rs"),
            "// SPDX-License-Identifier: Apache-2.0\n\
             //! Streaming diff engine for zero-token audits.\n\
             pub fn run_audit() {}\n",
        )
        .unwrap();
        fs::write(
            tmp.join("src/panel.tsx"),
            "import React from 'react';\nexport const BillingSummaryCard = () => null;\n",
        )
        .unwrap();
        fs::write(
            tmp.join("src/same_name.ts"),
            "export const sameName = 1;\n",
        )
        .unwrap();
        fs::write(
            tmp.join("src/worker.py"),
            "#!/usr/bin/env python3\n\"\"\"Offline invoice reconciler.\"\"\"\ndef sync(): pass\n",
        )
        .unwrap();
        fs::write(
            tmp.join("src/guide.md"),
            "---\ntitle: hidden\n---\n# Architecture Overview\nBody text.\n",
        )
        .unwrap();
        fs::write(tmp.join("src/binary.rs"), b"\x00\x01\x02binary").unwrap();

        let p = mk_project(&tmp);
        assert_eq!(
            extract_leaf_auto_subtitle(&p, "src/engine.rs").as_deref(),
            Some("Streaming diff engine for zero-token audits.")
        );
        assert_eq!(
            extract_leaf_auto_subtitle(&p, "src/panel.tsx").as_deref(),
            Some("BillingSummaryCard")
        );
        // Same stem export is skipped to avoid repeating the filename
        assert_eq!(extract_leaf_auto_subtitle(&p, "src/same_name.ts"), None);
        assert_eq!(
            extract_leaf_auto_subtitle(&p, "src/worker.py").as_deref(),
            Some("Offline invoice reconciler.")
        );
        assert_eq!(
            extract_leaf_auto_subtitle(&p, "src/guide.md").as_deref(),
            Some("Architecture Overview")
        );
        // Binary file & path traversal safely return None
        assert_eq!(extract_leaf_auto_subtitle(&p, "src/binary.rs"), None);
        assert_eq!(extract_leaf_auto_subtitle(&p, "../outside.rs"), None);

        // Integration check with scan_project_tree: explicit alias wins, unaliased leaf gets auto_subtitle,
        // and project.node_aliases / .ambervein/ are never mutated.
        let mut p_scan = mk_project(&tmp);
        p_scan
            .node_aliases
            .insert("src/engine.rs".to_string(), "Manual Engine".to_string());
        let scan = crate::scanner::scan_project_tree(&p_scan, 4).unwrap();
        let src_dir = scan.root.children.iter().find(|c| c.name == "src").unwrap();
        let engine_node = src_dir.children.iter().find(|c| c.name == "engine.rs").unwrap();
        let panel_node = src_dir.children.iter().find(|c| c.name == "panel.tsx").unwrap();
        assert_eq!(engine_node.display_name.as_deref(), Some("Manual Engine"));
        assert_eq!(engine_node.auto_subtitle, None);
        assert_eq!(panel_node.display_name, None);
        assert_eq!(panel_node.auto_subtitle.as_deref(), Some("BillingSummaryCard"));
        assert!(!tmp.join(".ambervein").exists());

        // Boundary tests: BOM + CRLF, >48 CJK truncation, inline block comment trailing code,
        // `/*/` unclosed comment, Python boilerplate docstring + multiline docstring, Go/CStyle/SQL/Shell.
        let mut bom_crlf = vec![0xEF, 0xBB, 0xBF];
        bom_crlf.extend_from_slice(
            "//! 总览\r\npub fn ignored() {}\r\n".as_bytes(),
        );
        fs::write(tmp.join("src/short_cjk.rs"), bom_crlf).unwrap();
        assert_eq!(
            extract_leaf_auto_subtitle(&p, "src/short_cjk.rs").as_deref(),
            Some("总览")
        );

        let long_cjk = format!("//! {}\n", "核心引擎数据管道与架构状态同步".repeat(5));
        fs::write(tmp.join("src/long_cjk.rs"), long_cjk).unwrap();
        let truncated = extract_leaf_auto_subtitle(&p, "src/long_cjk.rs").unwrap();
        assert!(truncated.ends_with('…'));
        assert!(truncated.chars().count() <= MAX_SUBTITLE_CHARS);

        fs::write(
            tmp.join("src/inline_block.ts"),
            "/* Billing engine */ export const leaked = 1;\n",
        )
        .unwrap();
        assert_eq!(
            extract_leaf_auto_subtitle(&p, "src/inline_block.ts").as_deref(),
            Some("Billing engine")
        );

        fs::write(
            tmp.join("src/multiline_block.ts"),
            "/*/\n * Copyright 2026 Acme\n * Real ledger syncer */ const x = 1;\n",
        )
        .unwrap();
        assert_eq!(
            extract_leaf_auto_subtitle(&p, "src/multiline_block.ts").as_deref(),
            Some("Real ledger syncer")
        );

        fs::write(
            tmp.join("src/py_multi.py"),
            "\"\"\"SPDX-License-Identifier: MIT\"\"\"\n# Batch reconcile worker\ndef run(): pass\n",
        )
        .unwrap();
        assert_eq!(
            extract_leaf_auto_subtitle(&p, "src/py_multi.py").as_deref(),
            Some("Batch reconcile worker")
        );

        fs::write(tmp.join("src/server.go"), "package main\nfunc StartGateway() {}\n").unwrap();
        assert_eq!(
            extract_leaf_auto_subtitle(&p, "src/server.go").as_deref(),
            Some("StartGateway")
        );
        fs::write(tmp.join("src/init.sql"), "-- Bootstrap ledger tables\nCREATE TABLE t(id INT);\n").unwrap();
        assert_eq!(
            extract_leaf_auto_subtitle(&p, "src/init.sql").as_deref(),
            Some("Bootstrap ledger tables")
        );
        fs::write(tmp.join("src/deploy.sh"), "#!/usr/bin/env bash\n# Release artifact bundler\necho ok\n").unwrap();
        assert_eq!(
            extract_leaf_auto_subtitle(&p, "src/deploy.sh").as_deref(),
            Some("Release artifact bundler")
        );
        fs::write(tmp.join("src/Service.java"), "public final class LedgerService {}\n").unwrap();
        assert_eq!(
            extract_leaf_auto_subtitle(&p, "src/Service.java").as_deref(),
            Some("LedgerService")
        );

        // Pure CJK filename with distinct CJK heading succeeds; identical CJK heading deduplicates
        fs::create_dir_all(tmp.join("docs")).unwrap();
        fs::write(tmp.join("docs/架构设计.md"), "# 橙脉系统总览\n").unwrap();
        assert_eq!(
            extract_leaf_auto_subtitle(&p, "docs/架构设计.md").as_deref(),
            Some("橙脉系统总览")
        );
        fs::write(tmp.join("docs/架构设计.md"), "# 架构设计\n").unwrap();
        assert_eq!(extract_leaf_auto_subtitle(&p, "docs/架构设计.md"), None);

        let _ = fs::remove_dir_all(&tmp);
    }
}
