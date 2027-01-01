use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum StageStatus {
    NotStarted,
    InProgress,
    Review,
    Done,
    Blocked,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TodoStatus {
    Todo,
    InProgress,
    Review,
    Done,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TodoPriority {
    Low,
    Medium,
    High,
    Urgent,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum TodoDispatchMode {
    #[default]
    Manual,
    OpenForAi,
    AssignedToAi,
}

impl TodoDispatchMode {
    pub fn parse_opt(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "manual" => Some(Self::Manual),
            "open_for_ai" | "open" => Some(Self::OpenForAi),
            "assigned_to_ai" | "assigned" => Some(Self::AssignedToAi),
            _ => None,
        }
    }

    pub fn is_manual(&self) -> bool {
        matches!(self, Self::Manual)
    }

    pub fn normalize_opt(mode: Option<Self>) -> Option<Self> {
        match mode {
            Some(Self::Manual) | None => None,
            other => other,
        }
    }

    pub fn is_none_or_manual(opt: &Option<Self>) -> bool {
        matches!(opt, None | Some(Self::Manual))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ReviewDecision {
    Pending,
    Approved,
    ChangesRequested,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum ReviewLifecycle {
    /// Active living design/implementation plan attached to a todo (isolated from finalized reviews by default)
    Plan,
    /// Finalized / published milestone or deliverable review (default for legacy records)
    #[default]
    Final,
}

impl ReviewLifecycle {
    pub fn parse_opt(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "plan" => Some(Self::Plan),
            "final" => Some(Self::Final),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BusinessStage {
    pub id: String,
    pub name: String,
    pub order: u32,
    pub status: StageStatus,
    pub owner: String,
    pub start_date: Option<String>,
    pub due_date: Option<String>,
    pub progress: u8,
    pub color: String,
    pub deliverables: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewRecord {
    pub id: String,
    pub stage_id: Option<String>,
    pub node_path: Option<String>,
    pub title: String,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    pub participants: Vec<String>,
    pub conclusion: String,
    pub decision: ReviewDecision,
    /// Lifecycle phase: `plan` (active living spec) vs `final` (published deliverable review)
    #[serde(default)]
    pub lifecycle: ReviewLifecycle,
    /// Optional Git commit hash (short or full hex) associated with this review.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_hash: Option<String>,
    pub created_at: String,
    /// Set when the review's title, conclusion, or decision is revised after creation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum VerificationStatus {
    #[default]
    Pending,
    Pass,
    Fail,
    Skipped,
}

impl VerificationStatus {
    pub fn parse_opt(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "pending" => Some(Self::Pending),
            "pass" => Some(Self::Pass),
            "fail" => Some(Self::Fail),
            "skipped" => Some(Self::Skipped),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TodoVerificationItem {
    #[serde(default)]
    pub id: String,
    pub scenario: String,
    pub expected: String,
    /// Display-only suggested verification command (never executed automatically).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default)]
    pub status: VerificationStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TodoReviewPin {
    #[serde(default)]
    pub id: String,
    pub target: String,
    pub comment: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vein_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guardrail_id: Option<String>,
    #[serde(default)]
    pub resolved: bool,
    #[serde(default)]
    pub created_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_at: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum TodoEvidenceKind {
    Image,
    Video,
    Audio,
    Log,
    Report,
    #[default]
    Other,
}

impl TodoEvidenceKind {
    pub fn infer_from_path(path: &str) -> Self {
        let ext = std::path::Path::new(path.trim())
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        match ext.as_str() {
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "avif" | "bmp" | "svg" | "ico" => Self::Image,
            "mp4" | "m4v" | "webm" | "mov" | "mkv" | "avi" => Self::Video,
            "mp3" | "wav" | "ogg" | "opus" | "m4a" | "aac" | "flac" => Self::Audio,
            "log" | "txt" | "out" | "err" => Self::Log,
            "md" | "mdx" | "json" | "html" | "htm" | "pdf" | "csv" | "xml" | "junit" => {
                Self::Report
            }
            _ => Self::Other,
        }
    }

    pub fn parse_opt(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "image" => Some(Self::Image),
            "video" => Some(Self::Video),
            "audio" => Some(Self::Audio),
            "log" => Some(Self::Log),
            "report" => Some(Self::Report),
            "other" => Some(Self::Other),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TodoEvidenceItem {
    #[serde(default)]
    pub id: String,
    pub path: String,
    #[serde(default)]
    pub kind: TodoEvidenceKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default)]
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TodoItem {
    pub id: String,
    pub title: String,
    pub node_path: Option<String>,
    pub stage_id: Option<String>,
    pub status: TodoStatus,
    pub priority: TodoPriority,
    pub assignee: String,
    pub start_date: Option<String>,
    pub due_date: Option<String>,
    pub tags: Vec<String>,
    /// Lightweight telegram-style handoff context (e.g. 共识 / 不做 / 断点)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
    /// Optional bound living plan / final review id (`rev-...`) accompanying this todo across its lifecycle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_id: Option<String>,
    /// Optional Git commit hash (short or full hex) associated with this todo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_hash: Option<String>,
    /// AI dispatch mode (`None` / `Manual`, `OpenForAi`, `AssignedToAi`). `Manual` is normalized to `None`.
    #[serde(default, skip_serializing_if = "TodoDispatchMode::is_none_or_manual")]
    pub dispatch_mode: Option<TodoDispatchMode>,
    /// Agent label currently holding an atomic claim on this todo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claimed_by: Option<String>,
    /// RFC 3339 timestamp when this todo was claimed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claimed_at: Option<String>,
    /// Optional Git branch or worktree branch captured when claimed or updated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_branch: Option<String>,
    /// Optional documentation/spec relative paths linked to this todo for ActiveTodo doc-drift radar (auto-exits when done).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub related_docs: Vec<String>,
    /// Structured verification matrix items for Review Workbench (O3).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub verification_matrix: Vec<TodoVerificationItem>,
    /// Structured line/symbol review pins attached to this todo (O4-Full).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub review_pins: Vec<TodoReviewPin>,
    /// Local relative paths to verification evidence artifacts (screenshots/videos/logs/reports) (O5).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidences: Vec<TodoEvidenceItem>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OccupiedNodePath {
    pub node_path: String,
    pub todo_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claimed_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_branch: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClaimableTodoBrief {
    pub id: String,
    pub title: String,
    pub priority: TodoPriority,
    pub status: TodoStatus,
    pub dispatch_mode: TodoDispatchMode,
    pub assignee: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage_id: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    pub has_linked_plan: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_preview: Option<String>,
    pub conflict_with_active_path: bool,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClaimableTodosResult {
    pub project_id: String,
    pub project_name: String,
    pub claimable: Vec<ClaimableTodoBrief>,
    pub occupied_paths: Vec<OccupiedNodePath>,
    pub total_claimable: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClaimTodoInput {
    #[serde(default)]
    pub todo_id: Option<String>,
    pub agent_label: String,
    #[serde(default)]
    pub worktree_branch: Option<String>,
    #[serde(default)]
    pub tag: Option<String>,
    #[serde(default)]
    pub allow_path_conflict: bool,
    #[serde(default)]
    pub force: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClaimTodoOutcome {
    pub claimed: bool,
    pub todo: TodoItem,
    pub handoff: TodoHandoffPackage,
    pub occupied_paths: Vec<OccupiedNodePath>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub took_over_from: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReleaseTodoInput {
    pub todo_id: String,
    #[serde(default)]
    pub agent_label: Option<String>,
    #[serde(default)]
    pub context: Option<String>,
    #[serde(default)]
    pub force: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TodoStageBrief {
    pub id: String,
    pub name: String,
    pub status: StageStatus,
    pub progress: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TodoReviewBrief {
    pub id: String,
    pub title: String,
    pub decision: ReviewDecision,
    #[serde(default)]
    pub lifecycle: ReviewLifecycle,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TodoGitBrief {
    pub branch: Option<String>,
    pub head_short: Option<String>,
    pub dirty_files: Vec<String>,
}

fn is_zero_usize(v: &usize) -> bool {
    *v == 0
}

pub const GUARDRAIL_SOFT_LIMIT: usize = 12;
pub const GUARDRAIL_CHANGELOG_LIMIT: usize = 50;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum GuardrailOrigin {
    #[default]
    AiDiscovered,
    HumanLocked,
}

impl GuardrailOrigin {
    pub fn parse_opt(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "ai_discovered" => Some(Self::AiDiscovered),
            "human_locked" => Some(Self::HumanLocked),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum GuardrailFreshness {
    Fresh,
    Stale,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum GuardrailRetireKind {
    Migrated,
    Removed,
}

impl GuardrailRetireKind {
    pub fn parse_opt(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "migrated" => Some(Self::Migrated),
            "removed" => Some(Self::Removed),
            _ => None,
        }
    }
}

/// Lightweight archived change entry recorded when a guardrail is migrated or removed.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GuardrailChangeEntry {
    pub id: String,
    pub title: String,
    pub old_path: String,
    pub action: GuardrailRetireKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaced_by: Option<String>,
    pub reason: String,
    pub archived_at: String,
}

/// High-risk architectural guardrail (dual-layer: human approval prose + AI/Rust mechanical anchor).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArchGuardrail {
    pub id: String,
    /// Plain-language capability name readable in <10s during human review
    pub title: String,
    /// Plain-language consequence if AI forgets or bypasses this guardrail
    pub why_it_matters: String,
    /// Relative file or directory anchor inside the project root
    pub path: String,
    /// Optional key symbols/anchors verified zero-token by Rust (empty for directory/non-code rules)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub symbols: Vec<String>,
    /// Optional scope path prefix (None = global; Some("packages/billing") = scoped)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    /// Trigger scenario / keywords
    pub when_to_use: String,
    /// Forbidden downgrade / bypass / tempting shortcut (`⛔` prohibition)
    pub anti_pattern: String,
    /// Optional zero-AST forbidden literal or `re:<regex>` patterns scanned against Git Diff `+` lines
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub forbidden_patterns: Vec<String>,
    #[serde(default)]
    pub origin: GuardrailOrigin,
    /// Optional IDs of old guardrails superseded by this guardrail during refactoring
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub supersedes: Vec<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuardrailStatusView {
    #[serde(flatten)]
    pub guardrail: ArchGuardrail,
    pub freshness: GuardrailFreshness,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stale_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing_symbols: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuardrailsEvaluation {
    pub project_id: String,
    pub project_name: String,
    pub total_count: usize,
    pub matched_count: usize,
    pub stale_count: usize,
    #[serde(default)]
    pub expired_count: usize,
    #[serde(default)]
    pub pending_proposal_count: usize,
    pub soft_limit: usize,
    pub over_soft_limit: bool,
    pub card_markdown: String,
    #[serde(default)]
    pub items: Vec<GuardrailStatusView>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changelog: Vec<GuardrailChangeEntry>,
    #[serde(default)]
    pub ide_sync: IdeSyncConfig,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "snake_case")]
pub enum IdeSyncTarget {
    Cursor,
    ClaudeMd,
    AgentsMd,
    GeminiMd,
    AgentsRules,
}

impl IdeSyncTarget {
    pub fn parse_opt(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "cursor" => Some(Self::Cursor),
            "claude_md" | "claude" | "claude.md" => Some(Self::ClaudeMd),
            "agents_md" | "agents" | "agents.md" | "codex" => Some(Self::AgentsMd),
            "gemini_md" | "gemini" | "gemini.md" => Some(Self::GeminiMd),
            "agents_rules" | "antigravity" | ".agents" => Some(Self::AgentsRules),
            _ => None,
        }
    }

    pub fn all() -> &'static [Self] {
        &[
            Self::Cursor,
            Self::ClaudeMd,
            Self::AgentsMd,
            Self::GeminiMd,
            Self::AgentsRules,
        ]
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum IdeGitMode {
    /// Local-only mode: append managed rule paths to `.git/info/exclude` (no repo pollution)
    #[default]
    LocalExclude,
    /// Team shared mode: track compiled IDE rule files in Git so teammates share them zero-config
    TeamShared,
}

impl IdeGitMode {
    pub fn parse_opt(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "local_exclude" | "local" => Some(Self::LocalExclude),
            "team_shared" | "team" | "shared" => Some(Self::TeamShared),
            _ => None,
        }
    }
}

fn is_true(v: &bool) -> bool {
    *v
}

fn is_false(v: &bool) -> bool {
    !*v
}

pub const CAUSAL_VEIN_MAX_DEPTH: usize = 8;
pub const CAUSAL_VEIN_MAX_NODES: usize = 64;
pub const IMPACT_RADIUS_MAX_NODES: usize = 60;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum VeinPerspective {
    Flow,
    Data,
    Deps,
}

impl VeinPerspective {
    pub fn parse_opt(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "flow" => Some(Self::Flow),
            "data" => Some(Self::Data),
            "deps" => Some(Self::Deps),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Flow => "flow",
            Self::Data => "data",
            Self::Deps => "deps",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum VeinLayout {
    Logic,
    Bilateral,
    VerticalAxis,
    HorizontalAxis,
    Fishbone,
}

impl VeinLayout {
    pub fn parse_opt(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "logic" | "right_logic" => Some(Self::Logic),
            "bilateral" | "center_bilateral" => Some(Self::Bilateral),
            "vertical_axis" | "vertical" => Some(Self::VerticalAxis),
            "horizontal_axis" | "horizontal" => Some(Self::HorizontalAxis),
            "fishbone" | "ishikawa" => Some(Self::Fishbone),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Logic => "logic",
            Self::Bilateral => "bilateral",
            Self::VerticalAxis => "vertical_axis",
            Self::HorizontalAxis => "horizontal_axis",
            Self::Fishbone => "fishbone",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum VeinSide {
    Upstream,
    Downstream,
}

impl VeinSide {
    pub fn parse_opt(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "upstream" | "left" => Some(Self::Upstream),
            "downstream" | "right" => Some(Self::Downstream),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum VeinFreshness {
    Fresh,
    Stale,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CausalVeinNode {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symbol: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relation_alias: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note_alias: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side: Option<VeinSide>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub branches: Vec<CausalVeinNode>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CausalVeinCrossLink {
    pub from_path: String,
    pub to_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label_alias: Option<String>,
}

/// First-class declarative causal blueprint carrying AI layout choice, ordered spine, recursive branches,
/// optional cross-branch DAG edges, and Rust zero-token `[STALE]` liveness checks.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CausalVein {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title_alias: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub rationale: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rationale_alias: Option<String>,
    pub layout: VeinLayout,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub perspective: Option<VeinPerspective>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spine: Vec<CausalVeinNode>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cross_links: Vec<CausalVeinCrossLink>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Controls whether this vein compiles into the L1 global IDE hot index (default true).
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub pin_to_ide_rules: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VeinSemanticDriftItem {
    pub path: String,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor_commit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jaccard_bp: Option<u16>,
    #[serde(default)]
    pub prod_lines_before: u32,
    #[serde(default)]
    pub prod_lines_after: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CausalVeinStatusView {
    #[serde(flatten)]
    pub vein: CausalVein,
    pub freshness: VeinFreshness,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stale_paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stale_symbols: Vec<String>,
    /// Amber BACE-Lite semantic drift items (`[DRIFT?]`); strictly orthogonal to physical `[STALE]`
    /// and NEVER injected into static `.mdc`/`CLAUDE.md` IDE rules.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub drift_items: Vec<VeinSemanticDriftItem>,
    /// Code file nodes in this vein verified by path existence only (no bound `#symbol` anchor).
    /// Always serialized as a JSON array (anti-fake-green honest gray badge).
    #[serde(default)]
    pub path_only_paths: Vec<String>,
    #[serde(default)]
    pub verified_symbol_count: usize,
    #[serde(default)]
    pub path_only_node_count: usize,
    pub total_nodes: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub covered_paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub l1_line: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CausalVeinsEvaluation {
    pub project_id: String,
    pub project_name: String,
    pub total_count: usize,
    pub stale_count: usize,
    #[serde(default)]
    pub items: Vec<CausalVeinStatusView>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CausalVeinMatchItem {
    pub vein_id: String,
    pub title: String,
    pub layout: VeinLayout,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub perspective: Option<VeinPerspective>,
    pub freshness: VeinFreshness,
    pub exact_match: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub matched_paths: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub card_markdown: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CausalVeinMatchResult {
    pub project_id: String,
    pub project_name: String,
    pub query_path: String,
    pub matched_count: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub matches: Vec<CausalVeinMatchItem>,
    pub card_markdown: String,
}

#[derive(Debug, Clone)]
pub struct AddCausalVeinInput {
    pub title: String,
    pub title_alias: Option<String>,
    pub rationale: String,
    pub rationale_alias: Option<String>,
    pub layout: VeinLayout,
    pub perspective: Option<VeinPerspective>,
    pub spine: Vec<CausalVeinNode>,
    pub cross_links: Vec<CausalVeinCrossLink>,
    pub color: Option<String>,
    pub pin_to_ide_rules: bool,
}

#[derive(Debug, Clone, Default)]
pub struct UpdateCausalVeinInput {
    pub title: Option<String>,
    pub title_alias: Option<Option<String>>,
    pub rationale: Option<String>,
    pub rationale_alias: Option<Option<String>>,
    pub layout: Option<VeinLayout>,
    pub perspective: Option<Option<VeinPerspective>>,
    pub spine: Option<Vec<CausalVeinNode>>,
    pub cross_links: Option<Vec<CausalVeinCrossLink>>,
    pub color: Option<Option<String>>,
    pub pin_to_ide_rules: Option<bool>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum ImpactSourceKind {
    CausalVein,
    NodeLink,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ImpactEdgeSource {
    pub kind: ImpactSourceKind,
    pub source_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relation: Option<String>,
    pub from_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ImpactRadiusNode {
    pub path: String,
    pub hop: u8,
    #[serde(default)]
    pub via_sources: Vec<ImpactEdgeSource>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub touches_guardrail: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub guardrail_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ImpactRadiusReport {
    pub project_id: String,
    pub seed_paths: Vec<String>,
    pub max_hops: u8,
    #[serde(default)]
    pub hop1_nodes: Vec<ImpactRadiusNode>,
    #[serde(default)]
    pub hop2_nodes: Vec<ImpactRadiusNode>,
    #[serde(default)]
    pub affected_vein_ids: Vec<String>,
    #[serde(default)]
    pub affected_guardrail_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub truncated: bool,
    pub total_impacted_count: usize,
}

/// Per-project opt-in Compile-to-IDE configuration (default disabled = zero disk writes).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IdeSyncConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub targets: Vec<IdeSyncTarget>,
    /// When false (default), only `human_locked` + `Fresh` (non-retiring) guardrails compile.
    /// When true, `ai_discovered` Fresh guardrails are also compiled and explicitly tagged.
    #[serde(default)]
    pub include_pending: bool,
    /// When true (default), also compile verified non-converge architecture logic links (`Core Logic Map`)
    /// alongside guardrails (broken links are filtered out automatically).
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub include_logic_map: bool,
    #[serde(default)]
    pub git_mode: IdeGitMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_synced_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_fingerprint: Option<String>,
}

impl Default for IdeSyncConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            targets: Vec::new(),
            include_pending: false,
            include_logic_map: true,
            git_mode: IdeGitMode::LocalExclude,
            last_synced_at: None,
            last_fingerprint: None,
        }
    }
}

impl IdeSyncConfig {
    pub fn is_default(&self) -> bool {
        !self.enabled
            && self.targets.is_empty()
            && !self.include_pending
            && self.include_logic_map
            && self.git_mode == IdeGitMode::LocalExclude
            && self.last_synced_at.is_none()
            && self.last_fingerprint.is_none()
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum IdeSyncFileAction {
    Create,
    Update,
    Unchanged,
    Delete,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IdeSyncSkippedItem {
    pub id: String,
    pub title: String,
    pub path: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BrokenLogicLinkItem {
    pub id: String,
    pub from_path: String,
    pub to_path: String,
    #[serde(default)]
    pub label: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IdeSyncFilePlan {
    pub relative_path: String,
    pub target_label: String,
    pub action: IdeSyncFileAction,
    pub managed_block_only: bool,
    pub guardrail_count: usize,
    pub diff_preview: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_preview: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IdeSyncPreview {
    pub project_id: String,
    pub project_name: String,
    pub config: IdeSyncConfig,
    pub compiled_guardrail_count: usize,
    #[serde(default)]
    pub compiled_logic_link_count: usize,
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub compiled_vein_count: usize,
    pub skipped_pending_count: usize,
    #[serde(default)]
    pub skipped_stale_locked: Vec<IdeSyncSkippedItem>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped_stale_veins: Vec<IdeSyncSkippedItem>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub broken_logic_links: Vec<BrokenLogicLinkItem>,
    pub fingerprint: String,
    pub has_changes: bool,
    #[serde(default)]
    pub files: Vec<IdeSyncFilePlan>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IdeSyncResult {
    pub project_id: String,
    pub config: IdeSyncConfig,
    pub fingerprint: String,
    pub compiled_guardrail_count: usize,
    #[serde(default)]
    pub compiled_logic_link_count: usize,
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub compiled_vein_count: usize,
    pub written_count: usize,
    pub unchanged_count: usize,
    pub deleted_count: usize,
    #[serde(default)]
    pub skipped_stale_locked: Vec<IdeSyncSkippedItem>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped_stale_veins: Vec<IdeSyncSkippedItem>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub broken_logic_links: Vec<BrokenLogicLinkItem>,
    #[serde(default)]
    pub touched_files: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IdeUninstallResult {
    pub project_id: String,
    pub removed_files: Vec<String>,
    pub cleaned_files: Vec<String>,
    pub git_exclude_cleaned: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum LinkReviewRecommendation {
    KeepAuto,
    Mute,
    Delete,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LinkReviewHint {
    pub link_id: String,
    pub from_path: String,
    pub to_path: String,
    #[serde(default)]
    pub label: String,
    pub doc_path: String,
    pub code_anchor: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_sync_watch: Option<bool>,
    pub recommended_action: LinkReviewRecommendation,
    pub reason: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Default)]
#[serde(rename_all = "snake_case")]
pub enum HygieneSeverity {
    #[default]
    Issue,
    Advisory,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum HygieneCategory {
    OrphanNote,
    OrphanAlias,
    OrphanColor,
    OrphanTriage,
    OrphanStageLink,
    OrphanOrder,
    OrphanParentOverride,
    OrphanHiddenNode,
    OrphanNodeRole,
    BrokenLogicLink,
    NoisyLogicLink,
    StaleGuardrail,
    StaleCausalVein,
    StaleTodoPath,
    StaleTodoRelatedDoc,
    OrphanPlanReview,
    TokenBudgetExceeded,
    BloatedHotFile,
    SymbolDriftAdvisory,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HygieneIssue {
    pub category: HygieneCategory,
    #[serde(default)]
    pub severity: HygieneSeverity,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub reason: String,
    pub auto_cleanable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommended_action: Option<LinkReviewRecommendation>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DoctorFactKind {
    PhysicalStale,
    ChannelMissingL2,
    UncoveredCoreHub,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DoctorFactItem {
    pub kind: DoctorFactKind,
    pub count: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sample_paths: Vec<String>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TokenBudgetCheck {
    pub id: String,
    pub actual_tokens: usize,
    pub budget_tokens: usize,
    pub exceeded: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DoctorTokenBudgetReport {
    pub total_budget: usize,
    pub vein_budget: usize,
    pub link_budget: usize,
    pub exceeded_count: usize,
    pub checks: Vec<TokenBudgetCheck>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct HygieneSummary {
    pub total_issues: usize,
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub total_advisories: usize,
    pub orphan_metadata_count: usize,
    pub broken_link_count: usize,
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub noisy_link_count: usize,
    pub stale_guardrail_count: usize,
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub stale_vein_count: usize,
    pub stale_todo_count: usize,
    pub orphan_plan_count: usize,
    pub auto_cleanable_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectHygieneReport {
    pub project_id: String,
    pub project_name: String,
    pub root_exists: bool,
    pub summary: HygieneSummary,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub issues: Vec<HygieneIssue>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub advisories: Vec<HygieneIssue>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub doctor_facts: Vec<DoctorFactItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_budget: Option<DoctorTokenBudgetReport>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub doc_l0_facts: Vec<DocL0Fact>,
    pub checked_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HygienePurgeResult {
    pub project_id: String,
    pub purged_count: usize,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub purged_by_field: std::collections::BTreeMap<String, usize>,
    pub remaining_issues: usize,
}

#[derive(Debug, Clone)]
pub struct AddGuardrailInput {
    pub title: String,
    pub why_it_matters: String,
    pub path: String,
    pub symbols: Vec<String>,
    pub scope: Option<String>,
    pub when_to_use: String,
    pub anti_pattern: String,
    pub forbidden_patterns: Vec<String>,
    pub supersedes: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct UpdateGuardrailInput {
    pub title: Option<String>,
    pub why_it_matters: Option<String>,
    pub path: Option<String>,
    pub symbols: Option<Vec<String>>,
    /// `Some(None)` clears scope to global; `Some(Some(s))` sets scope; `None` leaves unchanged.
    pub scope: Option<Option<String>>,
    pub when_to_use: Option<String>,
    pub anti_pattern: Option<String>,
    pub forbidden_patterns: Option<Vec<String>>,
    pub supersedes: Option<Vec<String>>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum GuardrailAuditSeverity {
    Info,
    Warning,
    High,
    Critical,
}

impl GuardrailAuditSeverity {
    pub fn parse_opt(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "info" => Some(Self::Info),
            "warning" | "warn" => Some(Self::Warning),
            "high" => Some(Self::High),
            "critical" => Some(Self::Critical),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum GuardrailAuditLevel {
    L1SymbolBroken,
    L2ForbiddenPattern,
    L3CoreAnchorTouched,
    L4CrossScopeDrift,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum GuardrailAuditTarget {
    #[default]
    Workspace,
    Staged,
    Commit,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuardrailAuditFinding {
    pub level: GuardrailAuditLevel,
    pub severity: GuardrailAuditSeverity,
    pub guardrail_id: String,
    pub guardrail_title: String,
    pub file_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renamed_to: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_number: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched_pattern: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_snippet: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GuardrailAuditSummary {
    /// True when zero blocking violations (`critical + high == 0`). L3/L4 advisories do NOT fail audit.
    #[serde(default = "default_true")]
    pub passed: bool,
    /// Count of blocking violations (`critical + high`).
    #[serde(default)]
    pub blocking_count: usize,
    pub total: usize,
    pub critical: usize,
    pub high: usize,
    pub warning: usize,
    pub info: usize,
}

fn default_true() -> bool {
    true
}

impl Default for GuardrailAuditSummary {
    fn default() -> Self {
        Self {
            passed: true,
            blocking_count: 0,
            total: 0,
            critical: 0,
            high: 0,
            warning: 0,
            info: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum DocDriftTriggerKind {
    /// Structural file add / delete / rename / untracked file in the linked code subtree
    StructuralFileChange,
    /// A `human_locked` architectural guardrail anchor file in the linked code subtree was modified
    GuardrailAnchorTouched,
    /// Total changed lines (insertions + deletions) across the linked code subtree met or exceeded threshold
    DiffThresholdExceeded,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Default)]
#[serde(rename_all = "snake_case")]
pub enum DocDriftSource {
    CausalVein,
    #[default]
    NodeLink,
    ActiveTodo,
    ProximityDoc,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum DocTruthTier {
    Normative,
    Descriptive,
    Progress,
    ArchiveOrHistorical,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DocSectionCoord {
    pub doc_path: String,
    pub heading: String,
    pub line_range: [usize; 2],
    pub truth_tier: DocTruthTier,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum DocL0FactKind {
    BrokenPathRef,
    AllDoneTodoRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DocL0Fact {
    pub kind: DocL0FactKind,
    pub section: DocSectionCoord,
    pub line: usize,
    pub target: String,
    pub detail: String,
}

/// Non-blocking reverse documentation drift advisory triggered when downstream code undergoes
/// structural changes while a linked documentation/planning node was not updated alongside it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DocDriftAdvisory {
    pub link_id: String,
    #[serde(default)]
    pub link_label: String,
    /// Origin source of this drift advisory (`causal_vein` | `node_link` | `active_todo` | `proximity_doc`)
    #[serde(default)]
    pub source: DocDriftSource,
    /// Optional underlying source identifier (`vein-xxxx` / `lnk-xxxx` / `todo-xxxx` / proximity doc path)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_id: Option<String>,
    /// True when attached as a folded low-priority root-doc reference by Stop-at-First-Doc tiering
    #[serde(default, skip_serializing_if = "is_false")]
    pub is_low_priority_reference: bool,
    /// Documentation/planning node (file, directory, or virtual doc node) that was not modified
    pub doc_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doc_alias: Option<String>,
    /// Downstream code/config anchor linked to `doc_path`
    pub code_anchor: String,
    /// Structural trigger reasons that passed the anti-noise gate
    pub triggers: Vec<DocDriftTriggerKind>,
    /// Sample of changed downstream files (capped to keep output compact)
    pub changed_files: Vec<String>,
    pub changed_file_count: usize,
    pub added_file_count: usize,
    pub deleted_file_count: usize,
    pub total_changed_lines: usize,
    /// Whether `NodeLink.sync_watch` was explicitly enabled (`Some(true)`)
    #[serde(default)]
    pub explicit_watch: bool,
    /// Actionable human/AI reminder (strictly advisory; never silently rewrites specs)
    pub message: String,
    /// Minimal section coordinates `{doc_path, heading, line_range, truth_tier}` for targeted review
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub section_coords: Vec<DocSectionCoord>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum UnmappedVeinReason {
    NewCoreModule,
    HighChurnProdFile,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UnmappedVeinCandidate {
    pub path: String,
    pub reason: UnmappedVeinReason,
    pub file_count: usize,
    pub changed_lines: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuardrailAuditReport {
    pub project_id: String,
    pub project_name: String,
    pub is_git_repo: bool,
    pub target: GuardrailAuditTarget,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_hash: Option<String>,
    pub scanned_file_count: usize,
    pub summary: GuardrailAuditSummary,
    #[serde(default)]
    pub findings: Vec<GuardrailAuditFinding>,
    /// Non-blocking reverse doc-drift advisories from `node_links` (never affects `summary.passed`)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub doc_drift_advisories: Vec<DocDriftAdvisory>,
    /// L0 deterministic documentation facts (broken path refs & all-done `todo-*` citations)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub doc_l0_facts: Vec<DocL0Fact>,
    /// Deterministic uncovered core modules / high-churn production files outside all CausalVeins
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unmapped_vein_candidates: Vec<UnmappedVeinCandidate>,
    /// Compact passive closure advisory slot (`<= 2` items, `<= 150` canonical tokens, `passive: true`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub advisory_slot: Option<crate::runtime_paths::AdvisorySlot>,
    /// True when Git diff output or untracked file scan hit safety byte/file caps (L2 scan may be partial).
    #[serde(default, skip_serializing_if = "is_false")]
    pub diff_truncated: bool,
    pub audited_at: String,
}

/// Single sample hit returned by read-only L2 pattern dry-run scanning.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GuardrailPatternDryRunMatch {
    pub file_path: String,
    pub line_number: usize,
    pub line_snippet: String,
}

/// Per-pattern dry-run result including `Anchor Self-Verified ✓` check on the anchor file itself.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GuardrailPatternDryRunItem {
    pub pattern: String,
    pub anchor_self_verified: bool,
    pub anchor_hit_count: usize,
    pub scope_hit_count: usize,
    pub scope_file_count: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sample_matches: Vec<GuardrailPatternDryRunMatch>,
}

/// Read-only dry-run report for validating candidate L2 `forbidden_patterns` before locking.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GuardrailPatternDryRunReport {
    pub anchor_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    pub scanned_file_count: usize,
    pub items: Vec<GuardrailPatternDryRunItem>,
}

/// Lifecycle status for an AI-proposed guardrail awaiting human review in the Focus Deck.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum GuardrailProposalStatus {
    Pending,
    Approved,
    Rejected,
}

/// Candidate architectural guardrail queued in the sidecar `guardrail_inbox.json`
/// (`grp-*` immutable ID). Agents can only propose; humans approve into `human_locked` or reject.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GuardrailProposal {
    pub id: String,
    pub status: GuardrailProposalStatus,
    pub title: String,
    pub why_it_matters: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub symbols: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    pub when_to_use: String,
    pub anti_pattern: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub forbidden_patterns: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub supersedes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposed_by: Option<String>,
    pub created_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved_guardrail_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision_note: Option<String>,
}

/// On-disk sidecar container (`guardrail_inbox.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuardrailProposalsFile {
    #[serde(default = "default_guardrail_inbox_version")]
    pub version: u32,
    #[serde(default)]
    pub proposals: Vec<GuardrailProposal>,
}

impl Default for GuardrailProposalsFile {
    fn default() -> Self {
        Self {
            version: default_guardrail_inbox_version(),
            proposals: Vec::new(),
        }
    }
}

fn default_guardrail_inbox_version() -> u32 {
    1
}

/// Atomic human-approved resolution action when a guardrail collision (L1 broken anchor/symbol) occurs.
/// Intentionally exposes ZERO `allowed_paths` bypass or L2 pattern stripping.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum GuardrailCollisionAction {
    UpdateAnchor,
    DeleteGuardrail,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolveGuardrailCollisionInput {
    pub action: GuardrailCollisionAction,
    #[serde(default)]
    pub new_path: Option<String>,
    #[serde(default)]
    pub new_symbols: Option<Vec<String>>,
    #[serde(default)]
    pub new_title: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolveGuardrailCollisionResult {
    pub action: GuardrailCollisionAction,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guardrail: Option<ArchGuardrail>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deleted_guardrail_id: Option<String>,
}

/// Ranked candidate replacement symbol for 1-click collision repair.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SuggestedGuardrailSymbol {
    pub symbol: String,
    pub from_diff: bool,
}

/// Read-only symbol suggestion response for a guardrail anchor path (including Git rename detection).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GuardrailSymbolSuggestions {
    pub anchor_path: String,
    pub effective_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detected_renamed_path: Option<String>,
    pub file_exists: bool,
    #[serde(default)]
    pub suggestions: Vec<SuggestedGuardrailSymbol>,
}

/// Single line inside a compact Focus Deck code preview window (~12 lines).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GuardrailCodeLine {
    pub line_no: usize,
    pub text: String,
    pub highlighted: bool,
}

/// Compact ~12-line code window centered on an anchor file's first bound symbol.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GuardrailCodeWindow {
    pub path: String,
    pub file_exists: bool,
    pub total_lines: usize,
    pub anchor_line: usize,
    #[serde(default)]
    pub lines: Vec<GuardrailCodeLine>,
}

/// Read-only response returned by desktop/server `get_neural_slice` (AI X-Ray white-box view).
/// Reuses `project_neural_slice` + SWR `wt`/`hist` caches so `slice.slice_hash` is byte-identical
/// to CLI/MCP output.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NeuralSliceResponse {
    pub slice: crate::neural::NeuralSliceIR,
    pub has_wt_cache: bool,
    pub has_hist_cache: bool,
    pub hist_is_stale: bool,
    #[serde(default)]
    pub node_degrees: HashMap<String, usize>,
}

/// Batch CausalVein story matching for workspace dirty paths (used by AiChangeStoryBanner & AiHandoffBriefCard).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchVeinMatchResponse {
    #[serde(default)]
    pub matched_veins: Vec<CausalVeinMatchItem>,
    #[serde(default)]
    pub matched_paths_by_vein: HashMap<String, Vec<String>>,
    #[serde(default)]
    pub unmapped_paths: Vec<String>,
    #[serde(default)]
    pub node_degrees: HashMap<String, usize>,
    pub hub_threshold: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PurgeGuardrailsResult {
    pub purged_count: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub purged_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changelog_entries: Vec<GuardrailChangeEntry>,
}

/// Low-token live handoff package returned by `get_todo` for seamless Agent continuation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TodoHandoffPackage {
    pub project_id: String,
    pub project_name: String,
    pub root_path: String,
    pub todo: TodoItem,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stage: Option<TodoStageBrief>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node_alias: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node_note: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub related_links: Vec<NodeLink>,
    /// Full bound plan/review record automatically inlined when `todo.review_id` is set
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked_review: Option<ReviewRecord>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recent_reviews: Vec<TodoReviewBrief>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub git: Option<TodoGitBrief>,
    /// Scoped compact architecture redline card matching this todo's `node_path`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guardrails_card: Option<String>,
    /// Total guardrails registered on this project
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub guardrails_total: usize,
    /// Number of matched guardrails currently marked `[STALE]`
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub guardrails_stale: usize,
    /// Matched CausalVein L2 detail card automatically inlined for this todo's `node_path` / `related_docs`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub veins_card: Option<String>,
    /// IDs of matched CausalVeins inlined in `veins_card`
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub matched_vein_ids: Vec<String>,
    /// Number of unresolved review pins attached to this todo (omitted when 0 for zero-token parity)
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub open_review_pins_count: usize,
    pub resume_prompt: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ChangeActor {
    Human,
    Agent,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum NodeRole {
    #[default]
    Normal,
    Converge,
    Blocker,
}

impl NodeRole {
    pub fn parse_opt(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "converge" => Some(Self::Converge),
            "blocker" => Some(Self::Blocker),
            "normal" => Some(Self::Normal),
            _ => None,
        }
    }

    pub fn is_special(self) -> bool {
        !matches!(self, Self::Normal)
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum LinkKind {
    #[default]
    Logic,
    Converge,
}

impl LinkKind {
    pub fn parse_opt(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "converge" => Some(Self::Converge),
            "logic" => Some(Self::Logic),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ConvergeLineState {
    Idle,
    Active,
    Blocked,
    Done,
}

impl ConvergeLineState {
    pub fn parse_opt(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "idle" => Some(Self::Idle),
            "active" => Some(Self::Active),
            "blocked" => Some(Self::Blocked),
            "done" => Some(Self::Done),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VirtualNode {
    pub id: String,
    pub parent_path: String,
    pub name: String,
    pub display_name: Option<String>,
    pub is_dir: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<NodeRole>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeLink {
    pub id: String,
    pub from_path: String,
    pub to_path: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub from_port: Option<String>,
    #[serde(default)]
    pub to_port: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<LinkKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow_state: Option<ConvergeLineState>,
    /// Optional Doc-Drift Radar watch toggle (`None` = auto-detect doc<->code, `Some(true)` = force watch, `Some(false)` = mute)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync_watch: Option<bool>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubCanvas {
    pub id: String,
    pub name: String,
    pub root_path: String,
    #[serde(default)]
    pub color: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub root_path: String,
    pub template_id: String,
    pub description: String,
    pub created_at: String,
    pub updated_at: String,
    pub ignore_patterns: Vec<String>,
    pub stages: Vec<BusinessStage>,
    pub reviews: Vec<ReviewRecord>,
    pub todos: Vec<TodoItem>,
    /// Maps version group key (dir::base) -> relative path pinned as final (定稿)
    pub version_finals: HashMap<String, String>,
    /// Maps relative file/folder path -> stage_id
    pub node_stage_links: HashMap<String, String>,
    /// Maps relative file/folder path -> user/AI note
    pub node_notes: HashMap<String, String>,
    /// Custom project ledger fields (key -> value)
    pub custom_fields: HashMap<String, String>,
    /// Logical canvas parent override: node relative_path -> target parent relative_path ("" = root)
    #[serde(default)]
    pub node_parent_overrides: HashMap<String, String>,
    /// Custom sibling ordering per logical parent: parent relative_path ("" = root) -> ordered child relative_paths
    #[serde(default)]
    pub node_orders: HashMap<String, Vec<String>>,
    /// Non-destructive Chinese/friendly display aliases: relative_path -> display_name
    #[serde(default)]
    pub node_aliases: HashMap<String, String>,
    /// Logical nodes added on canvas (not yet materialized on disk)
    #[serde(default)]
    pub virtual_nodes: Vec<VirtualNode>,
    /// Nodes logically removed/hidden from canvas (safe non-destructive delete)
    #[serde(default)]
    pub hidden_nodes: Vec<String>,
    /// Cross-branch semantic/logic dashed links between any two nodes
    #[serde(default)]
    pub node_links: Vec<NodeLink>,
    /// Custom highlight color tags per node: relative_path -> hex color
    #[serde(default)]
    pub node_colors: HashMap<String, String>,
    /// Media/asset triage status per node: relative_path -> "keep" | "reject"
    #[serde(default)]
    pub node_triage: HashMap<String, String>,
    /// Special canvas node roles: relative_path -> "converge" | "blocker"
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub node_roles: HashMap<String, NodeRole>,
    /// Focused sub-canvases pinned to specific folder / virtual-group nodes
    #[serde(default)]
    pub sub_canvases: Vec<SubCanvas>,
    /// High-risk architectural guardrails maintained by AI and locked by humans
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub arch_guardrails: Vec<ArchGuardrail>,
    /// Declarative causal blueprints (5 layout archetypes + Rust zero-token `[STALE]` checks)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub causal_veins: Vec<CausalVein>,
    /// Lightweight changelog of migrated or removed architectural guardrails (capped at GUARDRAIL_CHANGELOG_LIMIT)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub guardrail_changelog: Vec<GuardrailChangeEntry>,
    /// Optional opt-in Compile-to-IDE rule sync configuration (default disabled = zero disk writes)
    #[serde(default, skip_serializing_if = "IdeSyncConfig::is_default")]
    pub ide_sync: IdeSyncConfig,
    /// Optional project-level semantic alias language override (e.g. "en", "zh-CN").
    /// When `None`, automatically follows the user's app locale.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias_language: Option<String>,
    /// Whether this project's metadata is mirrored in `<root_path>/.ambervein/` for Git-native collaboration
    #[serde(default)]
    pub git_sync_enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectSummary {
    pub id: String,
    pub name: String,
    pub root_path: String,
    pub template_id: String,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias_language: Option<String>,
    pub stage_count: usize,
    pub stage_progress_avg: u8,
    pub todo_count: usize,
    pub todo_done_count: usize,
    pub review_count: usize,
    pub playable_entry: Option<String>,
    pub git_branch: Option<String>,
    pub git_dirty_count: usize,
    #[serde(default)]
    pub git_sync_enabled: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub needs_cold_start: bool,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileNode {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub display_name: Option<String>,
    /// Ephemeral zero-token subtitle derived from header comment or primary export when unaliased.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_subtitle: Option<String>,
    pub relative_path: String,
    #[serde(default)]
    pub logical_parent: Option<String>,
    #[serde(default)]
    pub is_virtual: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_role: Option<NodeRole>,
    pub is_dir: bool,
    pub size: u64,
    pub modified_at: Option<String>,
    pub extension: Option<String>,
    pub version_group: Option<String>,
    pub version_tag: Option<String>,
    pub is_final: bool,
    pub stage_id: Option<String>,
    pub note: Option<String>,
    pub todo_count: usize,
    pub todo_done_count: usize,
    pub children: Vec<FileNode>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VersionEntry {
    pub relative_path: String,
    pub name: String,
    pub version_tag: String,
    pub size: u64,
    pub modified_at: Option<String>,
    pub is_final: bool,
    pub is_dir: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VersionGroupSummary {
    pub group_key: String,
    pub base_name: String,
    pub directory: String,
    pub files: Vec<VersionEntry>,
    pub final_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectStats {
    pub total_files: usize,
    pub total_dirs: usize,
    pub total_size: u64,
    pub version_groups: usize,
    pub extensions: HashMap<String, usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectScanResult {
    pub project: Project,
    pub root: FileNode,
    pub version_groups: Vec<VersionGroupSummary>,
    pub stats: ProjectStats,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SheetPreview {
    pub name: String,
    pub rows: Vec<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SlidePreview {
    pub index: usize,
    pub lines: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FilePreview {
    pub relative_path: String,
    pub absolute_path: String,
    pub name: String,
    pub size: u64,
    /// "text" | "markdown" | "html" | "image" | "audio" | "video" | "pdf" | "docx" | "xlsx" | "pptx" | "csv" | "binary" | "directory"
    pub kind: String,
    pub mime_type: Option<String>,
    pub content: Option<String>,
    pub data_url: Option<String>,
    pub sheets: Option<Vec<SheetPreview>>,
    pub slides: Option<Vec<SlidePreview>>,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectTemplate {
    pub id: String,
    pub name: String,
    pub description: String,
    pub default_fields: Vec<(String, String)>,
}

pub const CURRENT_SCHEMA_VERSION: u32 = 3;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoreData {
    #[serde(default)]
    pub schema_version: u32,
    #[serde(default)]
    pub projects: Vec<Project>,
}

impl Default for StoreData {
    fn default() -> Self {
        Self {
            schema_version: CURRENT_SCHEMA_VERSION,
            projects: Vec::new(),
        }
    }
}
