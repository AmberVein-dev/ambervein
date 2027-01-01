//! BACE-Lite zero-token semantic drift probe (`v1.1.5 PR-09`).
//!
//! Strictly adheres to `V1_1_ACTIVE_SPEC.md` §3.6:
//! 1. 45-LOC streaming LF-normalized `git_blob_oid` (SHA-1 over `"blob <lf_len>\0" || lf_bytes`).
//! 2. Dual-channel asymmetric probe reusing `source_lex.rs`:
//!    - Channel `S`: canonical exported/public signature set hash (`sig_set_hash`).
//!    - Channel `B`: 32-slot Bottom-K FNV-1a production-line sketch (`sketch`) + `prod_lines`
//!      (comments, string literals, and Rust `#[cfg(test)]` blocks stripped).
//! 3. Dual-track lazy Sidecar `vein_anchors.json`:
//!    - `git_sync_enabled == true` -> `<root>/.ambervein/vein_anchors.json`
//!    - `git_sync_enabled == false` -> `<runtime_state_dir()>/sidecars/<proj_id>/vein_anchors.json`
//!    - NEVER creates `.ambervein/` when `git_sync_enabled == false`, NEVER writes `root_path`,
//!      and NEVER uses OS-locked Stat-Caches or injects dynamic `[DRIFT?]` into `.mdc`/`CLAUDE.md`.

use crate::git_ops::read_head_commit_hash;
use crate::models::{CausalVein, CausalVeinNode, Project, VeinSemanticDriftItem};
use crate::runtime_paths::runtime_state_dir;
use crate::scanner::{normalize_rel, resolve_node_path, validate_rel_path};
use crate::source_lex::{detect_source_lang, strip_comments_and_strings, SourceLang};
use crate::storage_lock::{companion_lock_path, FileLockGuard};
use crate::store::StoreError;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;
use uuid::Uuid;

pub const VEIN_ANCHORS_FILENAME: &str = "vein_anchors.json";
const BACE_ANCHORS_VERSION: u32 = 1;
const BACE_SKETCH_K: usize = 32;
const BACE_MIN_PROD_LINES: u32 = 8;
const BACE_MIN_SKETCH_UNION: usize = 8;
const BACE_JACCARD_DRIFT_BP: u16 = 6_500; // < 0.65 similarity -> semantic body shift
const BACE_MIN_LINE_DELTA: u32 = 20;
const BACE_LINE_DELTA_PCT: u128 = 35; // >= 35% line delta + >= 20 lines
const MAX_BACE_FILE_BYTES: usize = 512 * 1024;
const ANCHOR_LOCK_TIMEOUT: Duration = Duration::from_secs(5);

const FNV1A_OFFSET: u64 = 0xcbf29ce484222325;
const FNV1A_PRIME: u64 = 0x100000001b3;

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut h = FNV1A_OFFSET;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(FNV1A_PRIME);
    }
    h
}

/// Minimal FIPS-180-4 SHA-1 streaming LF-normalized `git_blob_oid` (~45 LOC, zero external deps).
/// Normalizes `\r\n` -> `\n` so Windows CRLF checkouts match Linux/macOS LF blob OIDs identically.
pub fn compute_git_blob_oid_lf(raw: &[u8]) -> String {
    struct Sha1 {
        h: [u32; 5],
        buf: [u8; 64],
        buf_len: usize,
        total_bits: u64,
    }
    impl Sha1 {
        fn new() -> Self {
            Self {
                h: [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0],
                buf: [0; 64],
                buf_len: 0,
                total_bits: 0,
            }
        }
        fn compress(h: &mut [u32; 5], block: &[u8; 64]) {
            let mut w = [0u32; 80];
            for i in 0..16 {
                w[i] = u32::from_be_bytes([
                    block[i * 4],
                    block[i * 4 + 1],
                    block[i * 4 + 2],
                    block[i * 4 + 3],
                ]);
            }
            for i in 16..80 {
                w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
            }
            let [mut a, mut b, mut c, mut d, mut e] = *h;
            for (i, &wi) in w.iter().enumerate() {
                let (f, k) = match i {
                    0..=19 => ((b & c) | ((!b) & d), 0x5A827999),
                    20..=39 => (b ^ c ^ d, 0x6ED9EBA1),
                    40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
                    _ => (b ^ c ^ d, 0xCA62C1D6),
                };
                let t = a
                    .rotate_left(5)
                    .wrapping_add(f)
                    .wrapping_add(e)
                    .wrapping_add(k)
                    .wrapping_add(wi);
                e = d;
                d = c;
                c = b.rotate_left(30);
                b = a;
                a = t;
            }
            h[0] = h[0].wrapping_add(a);
            h[1] = h[1].wrapping_add(b);
            h[2] = h[2].wrapping_add(c);
            h[3] = h[3].wrapping_add(d);
            h[4] = h[4].wrapping_add(e);
        }
        fn update(&mut self, data: &[u8]) {
            self.total_bits = self.total_bits.wrapping_add((data.len() as u64) * 8);
            let mut idx = 0;
            while idx < data.len() {
                let take = (64 - self.buf_len).min(data.len() - idx);
                self.buf[self.buf_len..self.buf_len + take]
                    .copy_from_slice(&data[idx..idx + take]);
                self.buf_len += take;
                idx += take;
                if self.buf_len == 64 {
                    let blk = self.buf;
                    Self::compress(&mut self.h, &blk);
                    self.buf_len = 0;
                }
            }
        }
        fn finish_hex(mut self) -> String {
            let bits = self.total_bits;
            self.update(&[0x80]);
            if self.buf_len > 56 {
                let pad = [0u8; 64];
                let rem = 64 - self.buf_len;
                self.buf[self.buf_len..].copy_from_slice(&pad[..rem]);
                let blk = self.buf;
                Self::compress(&mut self.h, &blk);
                self.buf_len = 0;
            }
            for b in &mut self.buf[self.buf_len..56] {
                *b = 0;
            }
            self.buf[56..64].copy_from_slice(&bits.to_be_bytes());
            let blk = self.buf;
            Self::compress(&mut self.h, &blk);
            format!(
                "{:08x}{:08x}{:08x}{:08x}{:08x}",
                self.h[0], self.h[1], self.h[2], self.h[3], self.h[4]
            )
        }
    }

    let crlf_count = raw.windows(2).filter(|w| w == b"\r\n").count();
    let lf_len = raw.len() - crlf_count;
    let header = format!("blob {}\0", lf_len);
    let mut sha = Sha1::new();
    sha.update(header.as_bytes());
    let mut chunk_start = 0usize;
    let mut i = 0usize;
    while i < raw.len() {
        if raw[i] == b'\r' && i + 1 < raw.len() && raw[i + 1] == b'\n' {
            if i > chunk_start {
                sha.update(&raw[chunk_start..i]);
            }
            chunk_start = i + 1;
        }
        i += 1;
    }
    if chunk_start < raw.len() {
        sha.update(&raw[chunk_start..]);
    }
    sha.finish_hex()
}

/// Dual-channel S/B fingerprint stored per `(vein_id, rel_path)` inside `vein_anchors.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VeinNodeAnchor {
    pub blob_oid: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sig_set_hash: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sketch: Vec<u64>,
    #[serde(default)]
    pub prod_lines: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor_commit: Option<String>,
    pub anchored_at: String,
}

/// Deterministic lazy sidecar container (`vein_anchors.json`). Never stores `root_path`.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct VeinAnchorsFile {
    #[serde(default = "default_bace_version")]
    pub version: u32,
    /// `vein_id -> (normalized_rel_path -> VeinNodeAnchor)`
    #[serde(default)]
    pub veins: BTreeMap<String, BTreeMap<String, VeinNodeAnchor>>,
}

fn default_bace_version() -> u32 {
    BACE_ANCHORS_VERSION
}

fn sidecar_safe_project_id(project: &Project) -> String {
    project
        .id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Resolve the dual-track lazy sidecar path for `vein_anchors.json`.
/// Mirrors `guardrail_inbox_path`: NEVER creates `.ambervein/` when `git_sync_enabled == false`.
pub fn vein_anchors_path(project: &Project) -> PathBuf {
    if project.git_sync_enabled {
        PathBuf::from(&project.root_path)
            .join(".ambervein")
            .join(VEIN_ANCHORS_FILENAME)
    } else {
        runtime_state_dir()
            .join("sidecars")
            .join(sidecar_safe_project_id(project))
            .join(VEIN_ANCHORS_FILENAME)
    }
}

/// Always place the companion lock file outside the repository under `runtime_state_dir()` so
/// Git-synced repositories NEVER accumulate untracked `.ambervein/vein_anchors.json.lock` files.
fn vein_anchors_lock_path(project: &Project) -> PathBuf {
    companion_lock_path(
        &runtime_state_dir()
            .join("sidecars")
            .join(sidecar_safe_project_id(project))
            .join(VEIN_ANCHORS_FILENAME),
    )
}

/// Pure read-only loader for `vein_anchors.json`. Fail-open to empty when missing or corrupt.
pub fn load_vein_anchors(project: &Project) -> VeinAnchorsFile {
    let path = vein_anchors_path(project);
    let Ok(raw) = fs::read_to_string(&path) else {
        return VeinAnchorsFile::default();
    };
    if raw.trim().is_empty() {
        return VeinAnchorsFile::default();
    }
    serde_json::from_str(&raw).unwrap_or_default()
}

fn write_anchors_atomic(path: &Path, data: &VeinAnchorsFile) -> Result<(), StoreError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(data)?;
    let tmp_name = format!(".vein_anchors.{}.tmp", &Uuid::new_v4().to_string()[..8]);
    let tmp_path = path.with_file_name(tmp_name);
    fs::write(&tmp_path, json)?;
    if let Err(err) = fs::rename(&tmp_path, path) {
        if path.exists() {
            let _ = fs::remove_file(path);
            fs::rename(&tmp_path, path)?;
        } else {
            let _ = fs::remove_file(&tmp_path);
            return Err(StoreError::Io(err));
        }
    }
    Ok(())
}

fn normalize_sig_line(raw: &str) -> String {
    let head = raw.split('{').next().unwrap_or(raw);
    head.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn extract_sig_set_hash(lang: SourceLang, stripped_comments_only: &str) -> String {
    let mut sigs: BTreeSet<String> = BTreeSet::new();
    for line in stripped_comments_only.lines() {
        let trimmed = line.trim_start();
        if trimmed.is_empty() {
            continue;
        }
        let is_export = match lang {
            SourceLang::Rust => {
                trimmed.starts_with("pub fn ")
                    || trimmed.starts_with("pub async fn ")
                    || trimmed.starts_with("pub unsafe fn ")
                    || trimmed.starts_with("pub struct ")
                    || trimmed.starts_with("pub enum ")
                    || trimmed.starts_with("pub trait ")
                    || trimmed.starts_with("pub type ")
                    || trimmed.starts_with("pub const ")
                    || trimmed.starts_with("pub use ")
            }
            SourceLang::JsTs => trimmed.starts_with("export "),
            SourceLang::Python => {
                if line.starts_with(' ') || line.starts_with('\t') {
                    false
                } else {
                    let rest = trimmed.strip_prefix("async ").unwrap_or(trimmed);
                    (rest.starts_with("def ") && !rest.starts_with("def _"))
                        || (rest.starts_with("class ") && !rest.starts_with("class _"))
                }
            }
            SourceLang::CLike => {
                let top = !(line.starts_with(' ') || line.starts_with('\t'));
                trimmed.starts_with("public ")
                    || (top
                        && (trimmed
                            .strip_prefix("func ")
                            .and_then(|r| r.chars().next())
                            .is_some_and(|c| c.is_ascii_uppercase())
                            || trimmed
                                .strip_prefix("type ")
                                .and_then(|r| r.chars().next())
                                .is_some_and(|c| c.is_ascii_uppercase())))
            }
        };
        if is_export {
            let norm = normalize_sig_line(trimmed);
            if !norm.is_empty() {
                sigs.insert(norm);
            }
        }
    }
    if sigs.is_empty() {
        return String::new();
    }
    let mut joined = String::new();
    for s in sigs {
        joined.push_str(&s);
        joined.push('\n');
    }
    format!("{:016x}", fnv1a_64(joined.as_bytes()))
}

fn is_trivial_syntax_line(norm: &str) -> bool {
    norm.bytes()
        .all(|b| matches!(b, b'{' | b'}' | b'(' | b')' | b'[' | b']' | b';' | b',' | b' '))
}

fn extract_body_sketch(stripped_code: &str) -> (Vec<u64>, u32) {
    let mut prod_lines: u32 = 0;
    let mut hashes: BTreeSet<u64> = BTreeSet::new();
    for line in stripped_code.lines() {
        let norm: String = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if norm.is_empty() || is_trivial_syntax_line(&norm) {
            continue;
        }
        prod_lines = prod_lines.saturating_add(1);
        hashes.insert(fnv1a_64(norm.as_bytes()));
    }
    let sketch: Vec<u64> = hashes.into_iter().take(BACE_SKETCH_K).collect();
    (sketch, prod_lines)
}

/// Pure read-only BACE-Lite fingerprint of a single source file inside `project.root_path`.
pub fn fingerprint_source_file(
    project: &Project,
    rel_path: &str,
    anchor_commit: Option<String>,
) -> Option<VeinNodeAnchor> {
    let norm = normalize_rel(rel_path);
    if norm.is_empty() {
        return None;
    }
    let lang = detect_source_lang(&norm)?;
    let validated = validate_rel_path(&norm).ok()?;
    let resolved = resolve_node_path(project, &validated).ok()?;
    let meta = fs::metadata(&resolved).ok()?;
    if !meta.is_file() || meta.len() > MAX_BACE_FILE_BYTES as u64 {
        return None;
    }
    let file = File::open(&resolved).ok()?;
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take((MAX_BACE_FILE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.is_empty() || bytes.len() > MAX_BACE_FILE_BYTES || bytes.contains(&0) {
        return None;
    }

    let blob_oid = compute_git_blob_oid_lf(&bytes);
    let src = String::from_utf8_lossy(&bytes);
    let stripped = strip_comments_and_strings(lang, &src, true);
    let sig_set_hash = extract_sig_set_hash(lang, &stripped);
    let (sketch, prod_lines) = extract_body_sketch(&stripped);

    Some(VeinNodeAnchor {
        blob_oid,
        sig_set_hash,
        sketch,
        prod_lines,
        anchor_commit,
        anchored_at: Utc::now().to_rfc3339(),
    })
}

/// Unbiased KMV Bottom-K Jaccard estimator (`|A ∩ B ∩ U_K| / |U_K|` where `U_K = Bottom_K(A ∪ B)`),
/// computed strictly in 0-float `u128` basis points (`0..=10_000`).
fn compute_sketch_jaccard_bp(a: &[u64], b: &[u64]) -> Option<u16> {
    let set_a: BTreeSet<u64> = a.iter().copied().collect();
    let set_b: BTreeSet<u64> = b.iter().copied().collect();
    let union_k: BTreeSet<u64> = set_a.union(&set_b).copied().take(BACE_SKETCH_K).collect();
    if union_k.len() < BACE_MIN_SKETCH_UNION {
        return None;
    }
    let inter = union_k
        .iter()
        .filter(|h| set_a.contains(h) && set_b.contains(h))
        .count();
    let bp = ((inter as u128) * 10_000) / (union_k.len() as u128);
    Some(bp.min(10_000) as u16)
}

/// Compare a stored `VeinNodeAnchor` against the current live file fingerprint using asymmetric
/// Channel S (export signatures) + Channel B (production-line sketch & line delta) rules.
pub fn compare_anchor_drift(
    rel_path: &str,
    anchor: &VeinNodeAnchor,
    current: &VeinNodeAnchor,
) -> Option<VeinSemanticDriftItem> {
    if anchor.blob_oid == current.blob_oid {
        return None;
    }
    let jaccard_bp = compute_sketch_jaccard_bp(&anchor.sketch, &current.sketch);
    // Channel S: exported signature set changed
    if (!anchor.sig_set_hash.is_empty() || !current.sig_set_hash.is_empty())
        && anchor.sig_set_hash != current.sig_set_hash
    {
        return Some(VeinSemanticDriftItem {
            path: rel_path.to_string(),
            reason: "export_signature_changed".to_string(),
            anchor_commit: anchor.anchor_commit.clone(),
            jaccard_bp,
            prod_lines_before: anchor.prod_lines,
            prod_lines_after: current.prod_lines,
        });
    }
    // Channel B: asymmetric production-line body shift (0-float u128 math; covers gutted files too)
    if anchor.prod_lines.max(current.prod_lines) >= BACE_MIN_PROD_LINES {
        let delta = current.prod_lines.abs_diff(anchor.prod_lines);
        let denom = anchor.prod_lines.max(1) as u128;
        let line_shift =
            delta >= BACE_MIN_LINE_DELTA && (delta as u128) * 100 >= denom * BACE_LINE_DELTA_PCT;
        let sketch_shift = jaccard_bp.is_some_and(|j| j < BACE_JACCARD_DRIFT_BP);
        if line_shift || sketch_shift {
            return Some(VeinSemanticDriftItem {
                path: rel_path.to_string(),
                reason: "prod_body_shifted".to_string(),
                anchor_commit: anchor.anchor_commit.clone(),
                jaccard_bp,
                prod_lines_before: anchor.prod_lines,
                prod_lines_after: current.prod_lines,
            });
        }
    }
    None
}

fn collect_vein_unique_paths(vein: &CausalVein) -> BTreeSet<String> {
    fn walk(node: &CausalVeinNode, out: &mut BTreeSet<String>) {
        let norm = normalize_rel(&node.path);
        if !norm.is_empty() {
            out.insert(norm);
        }
        for child in &node.branches {
            walk(child, out);
        }
    }
    let mut out = BTreeSet::new();
    for n in &vein.spine {
        walk(n, &mut out);
    }
    for cl in &vein.cross_links {
        let f = normalize_rel(&cl.from_path);
        let t = normalize_rel(&cl.to_path);
        if !f.is_empty() {
            out.insert(f);
        }
        if !t.is_empty() {
            out.insert(t);
        }
    }
    out
}

/// Lazily snapshot BACE-Lite anchors for a newly created or updated `CausalVein`.
/// When a vein no longer references any fingerprintable source files, prunes any stale anchor
/// entry for that vein (without creating a new sidecar file if none exists).
pub fn refresh_vein_anchors(project: &Project, vein: &CausalVein) -> Result<(), StoreError> {
    let paths = collect_vein_unique_paths(vein);
    let head_commit = read_head_commit_hash(Path::new(&project.root_path));
    let mut entries: BTreeMap<String, VeinNodeAnchor> = BTreeMap::new();
    for rel in paths {
        if let Some(fp) = fingerprint_source_file(project, &rel, head_commit.clone()) {
            entries.insert(rel, fp);
        }
    }
    if entries.is_empty() {
        return prune_vein_anchors(project, &vein.id);
    }

    let sidecar_path = vein_anchors_path(project);
    let lock_path = vein_anchors_lock_path(project);
    let _lock = FileLockGuard::lock_exclusive_with_timeout(&lock_path, ANCHOR_LOCK_TIMEOUT)?;
    let mut file = load_vein_anchors(project);
    file.version = BACE_ANCHORS_VERSION;
    file.veins.insert(vein.id.clone(), entries);
    write_anchors_atomic(&sidecar_path, &file)
}

/// Remove anchors for a deleted `CausalVein` without creating any file if none exists.
pub fn prune_vein_anchors(project: &Project, vein_id: &str) -> Result<(), StoreError> {
    let sidecar_path = vein_anchors_path(project);
    if !sidecar_path.exists() {
        return Ok(());
    }
    let lock_path = vein_anchors_lock_path(project);
    let _lock = FileLockGuard::lock_exclusive_with_timeout(&lock_path, ANCHOR_LOCK_TIMEOUT)?;
    let mut file = load_vein_anchors(project);
    if file.veins.remove(vein_id).is_some() {
        write_anchors_atomic(&sidecar_path, &file)?;
    }
    Ok(())
}

/// Evaluate BACE-Lite semantic drift (`[DRIFT?]`) for a single `CausalVein` purely read-only.
/// Only evaluates paths still present in `vein` so stale sidecar entries never produce ghost drift.
pub fn evaluate_vein_semantic_drift(
    project: &Project,
    vein: &CausalVein,
    anchors: &VeinAnchorsFile,
) -> Vec<VeinSemanticDriftItem> {
    let Some(stored) = anchors.veins.get(&vein.id) else {
        return Vec::new();
    };
    let live_paths = collect_vein_unique_paths(vein);
    let mut items = Vec::new();
    for (rel_path, anchor) in stored {
        if !live_paths.contains(rel_path) {
            continue;
        }
        let Some(current) = fingerprint_source_file(project, rel_path, None) else {
            continue;
        };
        if let Some(drift) = compare_anchor_drift(rel_path, anchor, &current) {
            items.push(drift);
        }
    }
    items.sort_by(|a, b| a.path.cmp(&b.path));
    items
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{IdeSyncConfig, VeinLayout};
    use std::collections::HashMap;
    use uuid::Uuid;

    fn mk_project(root: &Path, git_sync: bool) -> Project {
        Project {
            id: format!("bace_test_{}", &Uuid::new_v4().to_string()[..8]),
            name: "BaceTest".to_string(),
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
            git_sync_enabled: git_sync,
        }
    }

    #[test]
    fn streaming_lf_git_blob_oid_matches_git_sha1_across_lf_and_crlf() {
        // Canonical Git test vector: `printf 'hello\n' | git hash-object --stdin`
        let lf = compute_git_blob_oid_lf(b"hello\n");
        let crlf = compute_git_blob_oid_lf(b"hello\r\n");
        assert_eq!(lf, "ce013625030ba8dba906f756967f9e9ca394464a");
        assert_eq!(crlf, lf);
        // Empty blob vector: `git hash-object -t blob /dev/null`
        assert_eq!(
            compute_git_blob_oid_lf(b""),
            "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391"
        );
        // Multi-block & 55/56/64-byte padding boundary FIPS-180-4 Git blob SHA-1 vectors
        assert_eq!(
            compute_git_blob_oid_lf("a".repeat(48).as_bytes()),
            "12d42395b020f44bb7710113b31f688d0ebeda7c"
        );
        assert_eq!(
            compute_git_blob_oid_lf("b".repeat(55).as_bytes()),
            "13836c2549eab2ac757d0279ebbb2641a6a6e1ac"
        );
        assert_eq!(
            compute_git_blob_oid_lf("c".repeat(56).as_bytes()),
            "2552a3ee0dd9dac5879746710447042a16855821"
        );
        let crlf_cross_block = format!("{}\r\n{}\r\n", "x".repeat(63), "y".repeat(70));
        assert_eq!(
            compute_git_blob_oid_lf(crlf_cross_block.as_bytes()),
            "f15501af5fd6231505b0cc763c707890ba5e50c9"
        );
    }

    #[test]
    fn dual_channel_s_and_b_probes_ignore_comments_strings_tests_and_catch_real_drift() {
        let tmp = std::env::temp_dir().join(format!("ambervein_bace_{}", Uuid::new_v4()));
        fs::create_dir_all(tmp.join("src")).unwrap();
        let initial_src = "\
            pub fn compute_total(a: i64, b: i64) -> i64 {\n\
                let step1 = a + 1;\n\
                let step2 = b + 2;\n\
                let step3 = step1 * 3;\n\
                let step4 = step2 * 4;\n\
                let step5 = step3 + step4;\n\
                let step6 = step5 - 5;\n\
                let step7 = step6 ^ 7;\n\
                let step8 = step7 + 8;\n\
                let step9 = step8 * 2;\n\
                step9\n\
            }\n";
        fs::write(tmp.join("src/engine.rs"), initial_src).unwrap();

        let p = mk_project(&tmp, false);
        let vein = CausalVein {
            id: "vein-bace1".to_string(),
            title: "Engine Flow".to_string(),
            title_alias: None,
            rationale: String::new(),
            rationale_alias: None,
            layout: VeinLayout::Logic,
            perspective: None,
            spine: vec![CausalVeinNode {
                id: None,
                path: "src/engine.rs".to_string(),
                symbol: Some("compute_total".to_string()),
                label: None,
                relation: None,
                relation_alias: None,
                note: None,
                note_alias: None,
                side: None,
                branches: vec![],
            }],
            cross_links: vec![],
            color: None,
            pin_to_ide_rules: true,
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        };

        // Refresh sidecar: must NOT create `.ambervein/` when `git_sync_enabled == false`
        refresh_vein_anchors(&p, &vein).unwrap();
        assert!(!tmp.join(".ambervein").exists());
        let sidecar = vein_anchors_path(&p);
        assert!(sidecar.exists());
        let anchors = load_vein_anchors(&p);
        assert!(evaluate_vein_semantic_drift(&p, &vein, &anchors).is_empty());

        // 1) Comment + string literal + #[cfg(test)] changes -> ZERO semantic drift
        let with_comments_strings_tests = format!(
            "// Added doc comment\npub const BANNER: &str = \"v1\";\n{}\n#[cfg(test)]\nmod tests {{\n    #[test] fn t() {{ assert_eq!(1, 1); }}\n}}\n",
            initial_src
        );
        fs::write(tmp.join("src/engine.rs"), &with_comments_strings_tests).unwrap();
        refresh_vein_anchors(&p, &vein).unwrap();
        let anchors_str = load_vein_anchors(&p);
        let edited_string_only = with_comments_strings_tests.replace("\"v1\"", "\"v2\"");
        fs::write(tmp.join("src/engine.rs"), &edited_string_only).unwrap();
        assert!(
            evaluate_vein_semantic_drift(&p, &vein, &anchors_str).is_empty(),
            "Comments, string literal edits, and #[cfg(test)] must not trigger BACE-Lite semantic drift"
        );
        // Restore baseline anchors on `initial_src` for Channel S & B assertions
        fs::write(tmp.join("src/engine.rs"), initial_src).unwrap();
        refresh_vein_anchors(&p, &vein).unwrap();
        let anchors = load_vein_anchors(&p);

        // 2) Channel S: exported signature change -> triggers `export_signature_changed`
        let sig_changed = initial_src.replace(
            "pub fn compute_total(a: i64, b: i64) -> i64",
            "pub fn compute_total(a: i64, b: i64, tax: i64) -> i64",
        );
        fs::write(tmp.join("src/engine.rs"), sig_changed).unwrap();
        let drifts_s = evaluate_vein_semantic_drift(&p, &vein, &anchors);
        assert_eq!(drifts_s.len(), 1);
        assert_eq!(drifts_s[0].reason, "export_signature_changed");

        // 3) Channel B: same export signature, completely rewritten production body -> `prod_body_shifted`
        let body_rewritten = "\
            pub fn compute_total(a: i64, b: i64) -> i64 {\n\
                let alpha = a.saturating_mul(11);\n\
                let beta = b.saturating_mul(13);\n\
                let gamma = alpha.wrapping_sub(beta);\n\
                let delta = gamma.rotate_left(3);\n\
                let eps = delta ^ 0x55;\n\
                let zeta = eps.saturating_add(99);\n\
                let eta = zeta / 3;\n\
                let theta = eta.max(0);\n\
                let iota = theta.min(1000);\n\
                iota\n\
            }\n";
        fs::write(tmp.join("src/engine.rs"), body_rewritten).unwrap();
        let drifts_b = evaluate_vein_semantic_drift(&p, &vein, &anchors);
        assert_eq!(drifts_b.len(), 1);
        assert_eq!(drifts_b[0].reason, "prod_body_shifted");
        assert!(drifts_b[0].jaccard_bp.unwrap() < BACE_JACCARD_DRIFT_BP);

        // 3b) Channel B gutted file (30 prod lines -> 3 prod lines) MUST be caught!
        let big_src: String = (0..30)
            .map(|i| format!("let v{} = a + {};\n", i, i))
            .collect();
        let big_file = format!("pub fn compute_total(a: i64, b: i64) -> i64 {{\n{}b\n}}\n", big_src);
        fs::write(tmp.join("src/engine.rs"), &big_file).unwrap();
        refresh_vein_anchors(&p, &vein).unwrap();
        let big_anchors = load_vein_anchors(&p);
        // Appending 10 lines to a 32-line file keeps KMV Bottom-K Jaccard >= 65% and delta < 20 -> NO false positive
        let appended: String = (30..40)
            .map(|i| format!("let v{} = a + {};\n", i, i))
            .collect();
        fs::write(
            tmp.join("src/engine.rs"),
            format!("pub fn compute_total(a: i64, b: i64) -> i64 {{\n{}{}b\n}}\n", big_src, appended),
        )
        .unwrap();
        assert!(
            evaluate_vein_semantic_drift(&p, &vein, &big_anchors).is_empty(),
            "KMV Bottom-K Jaccard must not falsely flag small additive appends on larger files"
        );
        // Gutting to 2 lines triggers `prod_body_shifted`
        fs::write(
            tmp.join("src/engine.rs"),
            "pub fn compute_total(a: i64, b: i64) -> i64 {\n a + b\n}\n",
        )
        .unwrap();
        let gutted = evaluate_vein_semantic_drift(&p, &vein, &big_anchors);
        assert_eq!(gutted.len(), 1);
        assert_eq!(gutted[0].reason, "prod_body_shifted");

        // 3c) Deleted file, non-source `.md`, and removed vein path produce ZERO ghost `[DRIFT?]`
        fs::remove_file(tmp.join("src/engine.rs")).unwrap();
        assert!(evaluate_vein_semantic_drift(&p, &vein, &big_anchors).is_empty());
        fs::write(tmp.join("src/engine.rs"), initial_src).unwrap();
        fs::write(tmp.join("README.md"), "# Doc\n").unwrap();
        let mut doc_only_vein = vein.clone();
        doc_only_vein.spine = vec![CausalVeinNode {
            id: None,
            path: "README.md".to_string(),
            symbol: None,
            label: None,
            relation: None,
            relation_alias: None,
            note: None,
            note_alias: None,
            side: None,
            branches: vec![],
        }];
        // Even before refresh, stale `src/engine.rs` anchor is filtered out by live vein paths
        assert!(evaluate_vein_semantic_drift(&p, &doc_only_vein, &big_anchors).is_empty());
        // Refreshing doc-only vein prunes its old anchors cleanly
        refresh_vein_anchors(&p, &doc_only_vein).unwrap();
        assert!(!load_vein_anchors(&p).veins.contains_key(&vein.id));

        // 4) Prune removes vein entry cleanly
        prune_vein_anchors(&p, &vein.id).unwrap();
        assert!(load_vein_anchors(&p).veins.is_empty());

        // 5) Git-sync enabled routes to `<root>/.ambervein/vein_anchors.json` without `root_path`
        //    and NEVER creates `.ambervein/vein_anchors.json.lock` inside the repo!
        let p_git = mk_project(&tmp, true);
        refresh_vein_anchors(&p_git, &vein).unwrap();
        let git_sidecar = tmp.join(".ambervein").join(VEIN_ANCHORS_FILENAME);
        assert!(git_sidecar.exists());
        assert!(!tmp.join(".ambervein/vein_anchors.json.lock").exists());
        let raw_json = fs::read_to_string(&git_sidecar).unwrap();
        assert!(!raw_json.contains(&p_git.root_path));

        // 6) Integration: `evaluate_project_causal_veins` keeps `freshness == Fresh` while exposing amber `drift_items`,
        //    AND static IDE rule cards (`preview_ide_sync` / `format_vein_detail_card`) contain ZERO `[DRIFT?]`!
        let mut p_eval = mk_project(&tmp, true);
        p_eval.ide_sync.enabled = true;
        p_eval.ide_sync.targets = vec![
            crate::models::IdeSyncTarget::ClaudeMd,
            crate::models::IdeSyncTarget::Cursor,
        ];
        p_eval.causal_veins.push(vein.clone());
        fs::write(tmp.join("src/engine.rs"), initial_src).unwrap();
        refresh_vein_anchors(&p_eval, &vein).unwrap();
        fs::write(
            tmp.join("src/engine.rs"),
            initial_src.replace("b: i64) -> i64", "b: i64, extra: bool) -> i64"),
        )
        .unwrap();
        let eval = crate::veins::evaluate_project_causal_veins(&p_eval);
        assert_eq!(eval.items.len(), 1);
        assert_eq!(eval.items[0].freshness, crate::models::VeinFreshness::Fresh);
        assert_eq!(eval.items[0].drift_items.len(), 1);
        assert_eq!(eval.items[0].drift_items[0].reason, "export_signature_changed");
        let card = crate::veins::format_vein_detail_card(&p_eval, &vein);
        assert!(!card.contains("[DRIFT?]"));
        assert!(!eval.items[0].l1_line.as_deref().unwrap_or("").contains("[DRIFT?]"));
        let preview = crate::guardrails_compiler::preview_ide_sync(&p_eval, None).unwrap();
        assert!(!preview.files.is_empty());
        for f in &preview.files {
            assert!(
                !f.diff_preview.contains("[DRIFT?]")
                    && !f.content_preview.as_deref().unwrap_or("").contains("[DRIFT?]"),
                "Static IDE rule file {} must never contain dynamic [DRIFT?]",
                f.relative_path
            );
        }

        // 7) `read_git_file_diff_with_options` reuses `commit_hash` & `limit` safely on a real Git repo
        use crate::git_ops::{
            read_git_file_diff_with_options, read_head_commit_hash, test_run_git_helper as run_git,
        };
        let git_tmp = std::env::temp_dir().join(format!("ambervein_bace_git_{}", Uuid::new_v4()));
        fs::create_dir_all(git_tmp.join("src")).unwrap();
        fs::write(git_tmp.join("src/engine.rs"), initial_src).unwrap();
        run_git(&git_tmp, &["init", "-q"]);
        run_git(&git_tmp, &["config", "user.email", "test@example.com"]);
        run_git(&git_tmp, &["config", "user.name", "Test"]);
        run_git(&git_tmp, &["add", "."]);
        run_git(&git_tmp, &["commit", "-q", "-m", "v1"]);
        let p_repo = mk_project(&git_tmp, false);
        let c1 = read_head_commit_hash(&git_tmp).expect("head hash");
        let v2_src = format!("{}// extra line 1\n// extra line 2\n// extra line 3\n", initial_src);
        fs::write(git_tmp.join("src/engine.rs"), &v2_src).unwrap();
        run_git(&git_tmp, &["add", "."]);
        run_git(&git_tmp, &["commit", "-q", "-m", "v2"]);

        let hist_diff = read_git_file_diff_with_options(&p_repo, "src/engine.rs", Some(&c1), Some(4))
            .expect("historical file_diff against anchor_commit");
        assert!(hist_diff.diff_text.contains("diff truncated to 4"));
        assert!(hist_diff.insertions.unwrap_or(0) >= 3);
        let limit_zero = read_git_file_diff_with_options(&p_repo, "src/engine.rs", Some(&c1), Some(0))
            .expect("limit=0 clamps safely to 1");
        assert!(limit_zero.diff_text.contains("diff truncated to 1"));
        assert!(read_git_file_diff_with_options(&p_repo, "src/engine.rs", Some("deadbeef"), None).is_err());
        assert!(read_git_file_diff_with_options(&p_repo, "src/engine.rs", Some("--evil"), None).is_err());

        let _ = fs::remove_dir_all(&git_tmp);
        let _ = fs::remove_dir_all(&tmp);
        if let Some(parent) = sidecar.parent() {
            let _ = fs::remove_dir_all(parent);
        }
    }
}
