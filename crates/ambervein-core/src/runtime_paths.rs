//! Shared runtime directories, canonical token estimation, closure advisory arbitration,
//! and orthogonal in-memory analysis cache foundations (PR-00).
//!
//! Strict physical isolation invariant:
//! - Runtime/cache artifacts MUST NEVER be written inside `<store_dir>` or `<repo>/data/`,
//!   preventing development-mode `ambervein-git-changed` 1.5s self-trigger refresh loops.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Hard cap on non-blocking passive advisories emitted on closure write paths
/// (`todo(done)` / `review(final)` / `stage(done)`).
pub const ADVISORY_MAX_ITEMS: usize = 2;

/// Hard canonical-token budget for closure passive advisories to prevent Turn Tax cascades.
pub const ADVISORY_MAX_CANONICAL_TOKENS: usize = 150;

/// Persistent OS-local runtime state directory (not auto-purged by OS cache cleaners).
/// Stores non-Git-sync sidecars (`sidecars/<proj_id>/`) and lightweight local indexes.
/// Supports `AMBERVEIN_STATE_DIR` override for isolated tests and custom setups.
pub fn runtime_state_dir() -> PathBuf {
    if let Ok(env_dir) = std::env::var("AMBERVEIN_STATE_DIR") {
        let trimmed = env_dir.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    #[cfg(target_os = "windows")]
    if let Ok(app_data) = std::env::var("LOCALAPPDATA") {
        if !app_data.trim().is_empty() {
            return PathBuf::from(app_data).join("AmberVein").join("state");
        }
    }
    #[cfg(target_os = "macos")]
    if let Ok(home) = std::env::var("HOME") {
        if !home.trim().is_empty() {
            return PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("AmberVein")
                .join("state");
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Ok(xdg_state) = std::env::var("XDG_STATE_HOME") {
            if !xdg_state.trim().is_empty() {
                return PathBuf::from(xdg_state).join("ambervein");
            }
        }
        if let Ok(home) = std::env::var("HOME") {
            if !home.trim().is_empty() {
                return PathBuf::from(home)
                    .join(".local")
                    .join("state")
                    .join("ambervein");
            }
        }
    }
    std::env::temp_dir().join("ambervein-state")
}

/// Disposable OS-local runtime cache directory (safe to delete & rebuild at any time).
/// Stores derived Agent Context Graph caches (`neural/hist-*.json`, `neural/wt-*.json`),
/// hook session dedup logs (`seen/`), and cross-process MCP seed stamps.
/// Supports `AMBERVEIN_CACHE_DIR` override for isolated tests and benchmarks.
pub fn runtime_cache_dir() -> PathBuf {
    if let Ok(env_dir) = std::env::var("AMBERVEIN_CACHE_DIR") {
        let trimmed = env_dir.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    #[cfg(target_os = "windows")]
    if let Ok(app_data) = std::env::var("LOCALAPPDATA") {
        if !app_data.trim().is_empty() {
            return PathBuf::from(app_data).join("AmberVein").join("cache");
        }
    }
    #[cfg(target_os = "macos")]
    if let Ok(home) = std::env::var("HOME") {
        if !home.trim().is_empty() {
            return PathBuf::from(home)
                .join("Library")
                .join("Caches")
                .join("AmberVein");
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Ok(xdg_cache) = std::env::var("XDG_CACHE_HOME") {
            if !xdg_cache.trim().is_empty() {
                return PathBuf::from(xdg_cache).join("ambervein");
            }
        }
        if let Ok(home) = std::env::var("HOME") {
            if !home.trim().is_empty() {
                return PathBuf::from(home).join(".cache").join("ambervein");
            }
        }
    }
    std::env::temp_dir().join("ambervein-cache")
}

fn is_cjk_hanzi(ch: char) -> bool {
    let cp = ch as u32;
    matches!(
        cp,
        0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xF900..=0xFAFF
            | 0x20000..=0x2A6DF
            | 0x2A700..=0x2B73F
            | 0x2B740..=0x2B81F
            | 0x2B820..=0x2CEAF
    )
}

fn is_cjk_punct_or_kana(ch: char) -> bool {
    let cp = ch as u32;
    matches!(
        cp,
        0x3000..=0x303F | 0x3040..=0x30FF | 0xFF00..=0xFFEF
    )
}

/// Single canonical zero-float token estimator across Core, CLI, MCP, and Web:
/// `ceil(ascii_alnum * 0.28 + ascii_other * 0.45 + cjk_hanzi * 1.50 + cjk_punct * 1.00 + other_utf8_bytes * 0.60)`.
///
/// Uses exact fixed-point integer arithmetic (scaled by 100) for cross-platform determinism.
fn char_canonical_scaled(ch: char) -> u128 {
    if ch.is_ascii_alphanumeric() {
        28
    } else if ch.is_ascii() {
        45
    } else if is_cjk_hanzi(ch) {
        150
    } else if is_cjk_punct_or_kana(ch) {
        100
    } else {
        60 * (ch.len_utf8() as u128)
    }
}

pub fn estimate_tokens_canonical(text: &str) -> usize {
    if text.is_empty() {
        return 0;
    }
    let mut scaled: u128 = 0;
    for ch in text.chars() {
        scaled += char_canonical_scaled(ch);
    }
    scaled.div_ceil(100) as usize
}

/// Passive non-blocking advisory item emitted on closure write paths.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AdvisoryItem {
    pub code: String,
    pub message: String,
    /// Lower numeric value = higher priority when arbitrating within the 2-item / 150-token cap.
    #[serde(default, skip_serializing)]
    pub priority: u8,
}

/// Bounded closure advisory envelope (`<= 2` items, `<= 150` canonical tokens, `passive: true`).
/// Explicitly instructs AI hosts NOT to spawn follow-up tool calls (preventing Turn Tax).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AdvisorySlot {
    pub passive: bool,
    pub items: Vec<AdvisoryItem>,
    pub estimated_tokens: usize,
    #[serde(skip_serializing_if = "is_zero")]
    pub omitted_count: usize,
}

fn is_zero(v: &usize) -> bool {
    *v == 0
}

impl AdvisorySlot {
    /// Arbitrate candidate passive advisories into a strictly bounded slot:
    /// sorted deterministically by `(priority ASC, code ASC)`, capped at `ADVISORY_MAX_ITEMS`
    /// and `ADVISORY_MAX_CANONICAL_TOKENS`. Returns `None` when empty.
    pub fn arbitrate(mut candidates: Vec<AdvisoryItem>) -> Option<Self> {
        candidates.retain(|c| !c.message.trim().is_empty());
        if candidates.is_empty() {
            return None;
        }
        candidates.sort_by(|a, b| a.priority.cmp(&b.priority).then_with(|| a.code.cmp(&b.code)));
        let total = candidates.len();
        let mut kept: Vec<AdvisoryItem> = Vec::with_capacity(ADVISORY_MAX_ITEMS);
        let mut used_tokens = 0usize;

        for item in candidates {
            if kept.len() >= ADVISORY_MAX_ITEMS {
                break;
            }
            let cost = estimate_tokens_canonical(&item.message);
            if !kept.is_empty() && used_tokens + cost > ADVISORY_MAX_CANONICAL_TOKENS {
                continue;
            }
            if kept.is_empty() && cost > ADVISORY_MAX_CANONICAL_TOKENS {
                // Single-pass O(L) trim keeping total canonical tokens (including `…`) within budget.
                const ELLIPSIS_SCALED: u128 = 60 * 3; // '…' is 3 UTF-8 bytes
                let max_scaled = (ADVISORY_MAX_CANONICAL_TOKENS as u128) * 100;
                let mut trimmed = String::new();
                let mut acc_scaled: u128 = 0;
                for ch in item.message.chars() {
                    let ch_scaled = char_canonical_scaled(ch);
                    if acc_scaled + ch_scaled + ELLIPSIS_SCALED > max_scaled {
                        break;
                    }
                    acc_scaled += ch_scaled;
                    trimmed.push(ch);
                }
                trimmed.push('…');
                let final_cost = estimate_tokens_canonical(&trimmed);
                kept.push(AdvisoryItem {
                    code: item.code,
                    message: trimmed,
                    priority: item.priority,
                });
                used_tokens = final_cost;
                break;
            }
            used_tokens += cost;
            kept.push(item);
        }

        if kept.is_empty() {
            return None;
        }
        let omitted_count = total.saturating_sub(kept.len());
        Some(Self {
            passive: true,
            items: kept,
            estimated_tokens: used_tokens,
            omitted_count,
        })
    }
}

/// Cache key for immutable commit-scoped Git analysis (shared by co-change, discover, doctor).
/// Strictly decoupled from `ProjectStore::watch_signature()` so store writes never thrash Git caches.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct GitCommitBucketKey {
    pub canonical_root: PathBuf,
    pub head_oid: String,
    pub shallow_grafts_sig: u64,
}

/// Cache key for worktree raw diff snapshots (shared across CLI/MCP/Server/Desktop).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct WorktreeRawDiffKey {
    pub wt_top_level: PathBuf,
    pub prefix: String,
    pub wt_head: String,
    pub wt_index_sig: u64,
    pub base_oid: String,
}

#[derive(Debug, Clone)]
pub struct CachedBytesEntry {
    pub payload: Vec<u8>,
    pub inserted_at: Instant,
}

/// Pure in-memory two-boundary analysis cache hung orthogonally on `ProjectStore`
/// (never nested inside `StoreState` mutex; zero disk writes; zero OS file locks).
#[derive(Debug, Default)]
pub struct AnalysisCache {
    pub git_commit_buckets: HashMap<GitCommitBucketKey, CachedBytesEntry>,
    pub worktree_raw_diffs: HashMap<WorktreeRawDiffKey, CachedBytesEntry>,
}

const MAX_ANALYSIS_CACHE_ENTRIES: usize = 32;

impl AnalysisCache {
    pub fn get_commit_bucket(&self, key: &GitCommitBucketKey, ttl: Option<Duration>) -> Option<&[u8]> {
        let entry = self.git_commit_buckets.get(key)?;
        if let Some(max_age) = ttl {
            if entry.inserted_at.elapsed() > max_age {
                return None;
            }
        }
        Some(&entry.payload)
    }

    pub fn insert_commit_bucket(&mut self, key: GitCommitBucketKey, payload: Vec<u8>) {
        if self.git_commit_buckets.len() >= MAX_ANALYSIS_CACHE_ENTRIES
            && !self.git_commit_buckets.contains_key(&key)
        {
            if let Some(oldest_key) = self
                .git_commit_buckets
                .iter()
                .min_by_key(|(_, v)| v.inserted_at)
                .map(|(k, _)| k.clone())
            {
                self.git_commit_buckets.remove(&oldest_key);
            }
        }
        self.git_commit_buckets.insert(
            key,
            CachedBytesEntry {
                payload,
                inserted_at: Instant::now(),
            },
        );
    }

    pub fn get_worktree_diff(&self, key: &WorktreeRawDiffKey, ttl: Option<Duration>) -> Option<&[u8]> {
        let entry = self.worktree_raw_diffs.get(key)?;
        if let Some(max_age) = ttl {
            if entry.inserted_at.elapsed() > max_age {
                return None;
            }
        }
        Some(&entry.payload)
    }

    pub fn insert_worktree_diff(&mut self, key: WorktreeRawDiffKey, payload: Vec<u8>) {
        if self.worktree_raw_diffs.len() >= MAX_ANALYSIS_CACHE_ENTRIES
            && !self.worktree_raw_diffs.contains_key(&key)
        {
            if let Some(oldest_key) = self
                .worktree_raw_diffs
                .iter()
                .min_by_key(|(_, v)| v.inserted_at)
                .map(|(k, _)| k.clone())
            {
                self.worktree_raw_diffs.remove(&oldest_key);
            }
        }
        self.worktree_raw_diffs.insert(
            key,
            CachedBytesEntry {
                payload,
                inserted_at: Instant::now(),
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_token_estimator_is_deterministic_for_ascii_and_cjk() {
        assert_eq!(estimate_tokens_canonical(""), 0);
        // 10 ASCII alnum -> ceil(2.80) = 3
        assert_eq!(estimate_tokens_canonical("ambervein1"), 3);
        // 10 CJK hanzi -> ceil(15.0) = 15
        assert_eq!(estimate_tokens_canonical("架构护栏因果脉络总览"), 15);
        // Mixed CJK + punctuation + ASCII
        let mixed = "核心护栏：crates/ambervein-core/src/store.rs";
        let est = estimate_tokens_canonical(mixed);
        assert!(
            (15..=25).contains(&est),
            "unexpected mixed token estimate: {}",
            est
        );
    }

    #[test]
    fn advisory_slot_enforces_max_two_items_and_150_token_cap_with_passive_flag() {
        let slot = AdvisorySlot::arbitrate(vec![
            AdvisoryItem {
                code: "z_low".into(),
                message: "Low priority hint.".into(),
                priority: 10,
            },
            AdvisoryItem {
                code: "a_high".into(),
                message: "High priority passive notice.".into(),
                priority: 1,
            },
            AdvisoryItem {
                code: "b_mid".into(),
                message: "Medium priority notice.".into(),
                priority: 5,
            },
        ])
        .unwrap();

        assert!(slot.passive);
        assert_eq!(slot.items.len(), 2);
        assert_eq!(slot.items[0].code, "a_high");
        assert_eq!(slot.items[1].code, "b_mid");
        assert_eq!(slot.omitted_count, 1);
        assert!(slot.estimated_tokens <= ADVISORY_MAX_CANONICAL_TOKENS);

        // Oversized single item is truncated inside 150 canonical tokens
        let huge = AdvisorySlot::arbitrate(vec![AdvisoryItem {
            code: "huge".into(),
            message: "架构护栏提醒".repeat(80),
            priority: 1,
        }])
        .unwrap();
        assert_eq!(huge.items.len(), 1);
        assert!(huge.estimated_tokens <= ADVISORY_MAX_CANONICAL_TOKENS);

        // Serde JSON round-trip must succeed even though `priority` is skip_serializing
        let json_str = serde_json::to_string(&slot).expect("serialize AdvisorySlot");
        assert!(!json_str.contains("\"priority\":"));
        let decoded: AdvisorySlot =
            serde_json::from_str(&json_str).expect("deserialize AdvisorySlot round-trip");
        assert!(decoded.passive);
        assert_eq!(decoded.items.len(), 2);
        assert_eq!(decoded.items[0].priority, 0);
    }

    #[test]
    fn runtime_dirs_resolve_non_empty_paths() {
        assert!(!runtime_state_dir().as_os_str().is_empty());
        assert!(!runtime_cache_dir().as_os_str().is_empty());
    }
}
