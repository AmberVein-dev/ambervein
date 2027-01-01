use clap::Subcommand;

#[derive(Subcommand)]
pub(crate) enum TodoAction {
    List {
        project: String,
        #[arg(long)]
        status: Option<String>,
        #[arg(long)]
        stage: Option<String>,
    },
    /// Get a low-token live handoff package for a single todo (context + mechanical metadata + resume prompt)
    Get {
        project: String,
        todo_id: String,
    },
    Add {
        project: String,
        #[arg(long)]
        title: String,
        #[arg(long)]
        node: Option<String>,
        #[arg(long)]
        stage: Option<String>,
        #[arg(long, default_value = "medium")]
        priority: String,
        #[arg(long, default_value = "Unassigned")]
        assignee: String,
        #[arg(long)]
        start: Option<String>,
        #[arg(long)]
        due: Option<String>,
        #[arg(long)]
        tags: Vec<String>,
        /// Compact <=120-char 3-line handoff telegram (共识：/不做：/断点：)
        #[arg(long)]
        context: Option<String>,
        /// Optional Git commit hash (short or full hex) to associate with this todo
        #[arg(long)]
        commit: Option<String>,
        /// Optional bound living plan / final review id (`rev-...`)
        #[arg(long = "review-id")]
        review_id: Option<String>,
        /// AI dispatch mode: manual | open_for_ai | assigned_to_ai
        #[arg(long = "dispatch-mode")]
        dispatch_mode: Option<String>,
        /// Optional repeatable documentation/spec relative paths linked to this todo
        #[arg(long = "related-doc")]
        related_docs: Vec<String>,
        /// Optional JSON array of TodoVerificationItem objects (O3)
        #[arg(long = "verification-json")]
        verification_json: Option<String>,
        /// Optional JSON array of TodoReviewPin objects (O4-Full)
        #[arg(long = "review-pins-json")]
        review_pins_json: Option<String>,
        /// Optional repeatable review pin shorthand `TARGET::COMMENT`
        #[arg(long = "pin", value_name = "TARGET::COMMENT")]
        pins: Vec<String>,
        /// Optional JSON array of TodoEvidenceItem objects (O5)
        #[arg(long = "evidences-json")]
        evidences_json: Option<String>,
        /// Optional repeatable local relative path shorthand for evidence artifacts
        #[arg(long = "evidence", value_name = "PATH")]
        evidences: Vec<String>,
    },
    Update {
        project: String,
        todo_id: String,
        #[arg(long)]
        status: Option<String>,
        #[arg(long)]
        priority: Option<String>,
        #[arg(long)]
        assignee: Option<String>,
        #[arg(long)]
        title: Option<String>,
        /// Relocate bound node relative path
        #[arg(long)]
        node: Option<String>,
        #[arg(long)]
        start: Option<String>,
        #[arg(long)]
        due: Option<String>,
        #[arg(long)]
        stage: Option<String>,
        /// Compact <=120-char 3-line handoff telegram (共识：/不做：/断点：)
        #[arg(long)]
        context: Option<String>,
        /// Optional Git commit hash (short or full hex) to bind to this todo
        #[arg(long)]
        commit: Option<String>,
        /// Bind or switch the linked living plan / review id (`rev-...`)
        #[arg(long = "review-id")]
        review_id: Option<String>,
        /// AI dispatch mode: manual | open_for_ai | assigned_to_ai
        #[arg(long = "dispatch-mode")]
        dispatch_mode: Option<String>,
        /// Set or update the worktree/git branch recorded on this todo
        #[arg(long = "worktree-branch")]
        worktree_branch: Option<String>,
        /// Optional repeatable documentation/spec relative paths linked to this todo
        #[arg(long = "related-doc")]
        related_docs: Option<Vec<String>>,
        /// Clear all related_docs on this todo
        #[arg(long)]
        clear_related_docs: bool,
        /// Optional repeatable tags replacing existing tags (omit to leave unchanged)
        #[arg(long = "tag")]
        tags: Option<Vec<String>>,
        /// Clear all tags on this todo
        #[arg(long)]
        clear_tags: bool,
        /// Optional JSON array replacing verification_matrix (omit to leave unchanged)
        #[arg(long = "verification-json")]
        verification_json: Option<String>,
        /// Clear all verification_matrix items on this todo
        #[arg(long)]
        clear_verification: bool,
        /// Optional JSON array replacing review_pins (omit to leave unchanged)
        #[arg(long = "review-pins-json")]
        review_pins_json: Option<String>,
        /// Clear all review_pins on this todo
        #[arg(long)]
        clear_pins: bool,
        /// Optional JSON array replacing evidences (omit to leave unchanged)
        #[arg(long = "evidences-json")]
        evidences_json: Option<String>,
        /// Clear all evidences on this todo
        #[arg(long)]
        clear_evidences: bool,
        /// Optional repeatable pin IDs to mark resolved without overwriting other pins
        #[arg(long = "resolve-pin", value_name = "PIN_ID")]
        resolve_pins: Vec<String>,
        #[arg(long)]
        clear_start: bool,
        /// Clear bound node_path
        #[arg(long)]
        clear_node: bool,
        #[arg(long)]
        clear_due: bool,
        #[arg(long)]
        clear_stage: bool,
        /// Clear the todo's handoff context
        #[arg(long)]
        clear_context: bool,
        /// Clear the todo's linked Git commit hash
        #[arg(long)]
        clear_commit: bool,
        /// Unlink the bound living plan / review id
        #[arg(long)]
        clear_review: bool,
        /// Clear worktree_branch
        #[arg(long)]
        clear_worktree_branch: bool,
    },
    /// List AI-claimable todos and currently occupied in_progress node paths
    Claimable {
        project: String,
        /// Optional agent label to filter assigned_to_ai todos
        #[arg(long)]
        agent: Option<String>,
        /// Optional tag filter
        #[arg(long)]
        tag: Option<String>,
        /// Exclude todos whose node_path overlaps with an active in_progress todo
        #[arg(long)]
        exclude_conflicts: bool,
    },
    /// Atomically claim a specific todo or auto-pick the highest-priority non-conflicting open todo
    Claim {
        project: String,
        /// Specific todo id to claim (omit to auto-pick)
        #[arg(long)]
        todo_id: Option<String>,
        /// Agent identity label recorded in claimed_by
        #[arg(long)]
        agent: String,
        /// Optional Git worktree or branch name (auto-detected from HEAD if omitted)
        #[arg(long)]
        branch: Option<String>,
        /// Optional tag filter when auto-picking
        #[arg(long)]
        tag: Option<String>,
        /// Allow auto-picking a todo whose node_path overlaps an active in_progress todo
        #[arg(long)]
        allow_path_conflict: bool,
        /// Force claim / takeover even if already claimed or manual/assigned to another agent
        #[arg(long)]
        force: bool,
    },
    /// Release a claimed todo back to todo status
    Release {
        project: String,
        todo_id: String,
        /// Agent label requesting release (must match claimed_by unless --force is passed)
        #[arg(long)]
        agent: Option<String>,
        /// Optional updated handoff breakpoint context
        #[arg(long)]
        context: Option<String>,
        /// Force release regardless of current claimed_by owner
        #[arg(long)]
        force: bool,
    },
    Delete {
        project: String,
        todo_id: String,
    },
}

#[derive(Subcommand)]
pub(crate) enum StageAction {
    List {
        project: String,
    },
    Add {
        project: String,
        #[arg(long)]
        name: String,
        #[arg(long)]
        status: Option<String>,
        #[arg(long)]
        progress: Option<u8>,
        #[arg(long)]
        owner: Option<String>,
        #[arg(long)]
        start: Option<String>,
        #[arg(long)]
        due: Option<String>,
        #[arg(long)]
        color: Option<String>,
    },
    Update {
        project: String,
        stage_id: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        status: Option<String>,
        #[arg(long)]
        progress: Option<u8>,
        #[arg(long)]
        owner: Option<String>,
        #[arg(long)]
        start: Option<String>,
        #[arg(long)]
        due: Option<String>,
        #[arg(long)]
        color: Option<String>,
        #[arg(long)]
        clear_start: bool,
        #[arg(long)]
        clear_due: bool,
    },
}

#[derive(Subcommand)]
pub(crate) enum ReviewAction {
    List {
        project: String,
        /// Optional lifecycle filter (plan | final)
        #[arg(long)]
        lifecycle: Option<String>,
    },
    Add {
        project: String,
        #[arg(long)]
        title: String,
        #[arg(long)]
        conclusion: String,
        #[arg(long)]
        stage: Option<String>,
        #[arg(long)]
        node: Option<String>,
        #[arg(long)]
        participants: Vec<String>,
        #[arg(long, default_value = "approved")]
        decision: String,
        /// Lifecycle phase: `plan` (active living spec) or `final` (published review)
        #[arg(long, default_value = "final")]
        lifecycle: String,
        #[arg(long)]
        category: Option<String>,
        #[arg(long)]
        tag: Vec<String>,
        /// Optional Git commit hash (omit to auto-capture HEAD for final; pass "" to leave unlinked)
        #[arg(long)]
        commit_hash: Option<String>,
    },
    /// Update an existing review's content, lifecycle, category, tags, and/or linked commit hash
    Update {
        project: String,
        review_id: String,
        #[arg(long)]
        category: Option<String>,
        #[arg(long)]
        tag: Vec<String>,
        /// Explicitly clear all tags on this review
        #[arg(long)]
        clear_tags: bool,
        /// Bind or change linked Git commit hash
        #[arg(long)]
        commit_hash: Option<String>,
        /// Explicitly unlink commit hash
        #[arg(long)]
        clear_commit: bool,
        /// Revise review title
        #[arg(long)]
        title: Option<String>,
        /// Revise review conclusion body
        #[arg(long)]
        conclusion: Option<String>,
        /// Revise review decision (pending / approved / changes_requested)
        #[arg(long)]
        decision: Option<String>,
        /// Transition review lifecycle (plan | final)
        #[arg(long)]
        lifecycle: Option<String>,
    },
}

#[derive(Subcommand)]
pub(crate) enum NodeAction {
    Note {
        project: String,
        path: String,
        note: String,
    },
    LinkStage {
        project: String,
        path: String,
        /// Business stage ID to bind (omit or pass --clear to unbind)
        stage_id: Option<String>,
        #[arg(long)]
        clear: bool,
    },
    MarkFinal {
        project: String,
        group_key: String,
        path: String,
    },
    Alias {
        project: String,
        path: String,
        alias: String,
    },
    /// Set or clear a custom highlight color hex tag (e.g. #f59e0b)
    Color {
        project: String,
        path: String,
        color: Option<String>,
    },
    /// Set or clear asset triage status ("keep" | "reject"; omit to clear)
    Triage {
        project: String,
        path: String,
        status: Option<String>,
    },
    Move {
        project: String,
        path: String,
        target_parent: String,
        #[arg(long)]
        reason: Option<String>,
    },
    Add {
        project: String,
        parent_path: String,
        name: String,
        #[arg(long)]
        alias: Option<String>,
        #[arg(long)]
        dir: bool,
    },
    Delete {
        project: String,
        path: String,
    },
    /// Set custom sibling order under a parent path (pass empty children to reset to default)
    Reorder {
        project: String,
        /// Parent relative path (empty string for project root)
        #[arg(long, default_value = "")]
        parent_path: String,
        /// Ordered child relative paths (omit to reset to default order)
        children: Vec<String>,
    },
}

#[derive(Subcommand)]
pub(crate) enum LinkAction {
    List {
        project: String,
    },
    Add {
        project: String,
        from_path: String,
        to_path: String,
        #[arg(long, default_value = "")]
        label: String,
        #[arg(long)]
        note: Option<String>,
        #[arg(long)]
        color: Option<String>,
        /// Anchor port on source node: top | right | bottom | left
        #[arg(long)]
        from_port: Option<String>,
        /// Anchor port on target node: top | right | bottom | left
        #[arg(long)]
        to_port: Option<String>,
        /// Doc-Drift Radar watch toggle: auto | watch | mute
        #[arg(long)]
        sync_watch: Option<String>,
    },
    Update {
        project: String,
        link_id: String,
        #[arg(long)]
        label: Option<String>,
        #[arg(long)]
        note: Option<String>,
        #[arg(long)]
        color: Option<String>,
        #[arg(long)]
        from_port: Option<String>,
        #[arg(long)]
        to_port: Option<String>,
        /// Doc-Drift Radar watch toggle: auto | watch | mute
        #[arg(long)]
        sync_watch: Option<String>,
        #[arg(long)]
        swap_direction: bool,
    },
    Delete {
        project: String,
        link_id: String,
    },
}

#[derive(Subcommand)]
pub(crate) enum SubCanvasAction {
    List {
        project: String,
    },
    Add {
        project: String,
        #[arg(long)]
        name: String,
        #[arg(long)]
        root: String,
        #[arg(long)]
        color: Option<String>,
    },
    Rename {
        project: String,
        canvas_id: String,
        #[arg(long)]
        name: String,
    },
    Delete {
        project: String,
        canvas_id: String,
    },
}
