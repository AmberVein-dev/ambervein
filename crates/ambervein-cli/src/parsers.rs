use ambervein_core::{
    ReviewDecision, ReviewLifecycle, StageStatus, TodoDispatchMode, TodoHandoffPackage,
    TodoPriority, TodoReviewPin, TodoStatus, VeinLayout, VeinPerspective, VerificationStatus,
};
use anyhow::{bail, Result};

pub(crate) fn parse_cli_pin(raw: &str) -> Result<TodoReviewPin> {
    let Some((target_raw, comment_raw)) = raw.split_once("::") else {
        bail!("Invalid --pin '{}': expected format TARGET::COMMENT", raw);
    };
    let target = target_raw.trim().to_string();
    let comment = comment_raw.trim().to_string();
    if target.is_empty() || comment.is_empty() {
        bail!(
            "Invalid --pin '{}': both TARGET and COMMENT must be non-empty",
            raw
        );
    }
    Ok(TodoReviewPin {
        id: String::new(),
        target,
        comment,
        vein_id: None,
        guardrail_id: None,
        resolved: false,
        created_at: String::new(),
        resolved_at: None,
    })
}

pub(crate) fn format_todo_handoff_human(pkg: &TodoHandoffPackage) -> String {
    let mut lines: Vec<String> = Vec::new();
    let t = &pkg.todo;
    lines.push(format!(
        "[{}] {} ({:?} | {:?} | {})",
        t.id, t.title, t.status, t.priority, t.assignee
    ));
    lines.push(format!("Project: {} ({})", pkg.project_name, pkg.project_id));
    if let Some(ref np) = t.node_path {
        let alias = pkg
            .node_alias
            .as_deref()
            .map(|a| format!(" ({})", a))
            .unwrap_or_default();
        lines.push(format!("Node: {}{}", np, alias));
    }
    if let Some(ref st) = pkg.stage {
        lines.push(format!(
            "Stage: {} [{:?} {}%]",
            st.name, st.status, st.progress
        ));
    }
    if let Some(ref ctx) = t.context {
        lines.push(format!("Context:\n{}", ctx));
    }
    if let Some(ref lr) = pkg.linked_review {
        lines.push(format!(
            "Linked Review: [{}] {} ({:?} / {:?})",
            lr.id, lr.title, lr.lifecycle, lr.decision
        ));
    }

    lines.push(format!(
        "Open Review Pins: {} (total: {})",
        pkg.open_review_pins_count,
        t.review_pins.len()
    ));
    for pin in t.review_pins.iter().filter(|p| !p.resolved) {
        lines.push(format!("  - [{}] {}: {}", pin.id, pin.target, pin.comment));
    }

    if !t.verification_matrix.is_empty() {
        let pass = t
            .verification_matrix
            .iter()
            .filter(|v| v.status == VerificationStatus::Pass)
            .count();
        let fail = t
            .verification_matrix
            .iter()
            .filter(|v| v.status == VerificationStatus::Fail)
            .count();
        let pending = t
            .verification_matrix
            .iter()
            .filter(|v| v.status == VerificationStatus::Pending)
            .count();
        let skipped = t
            .verification_matrix
            .iter()
            .filter(|v| v.status == VerificationStatus::Skipped)
            .count();
        lines.push(format!(
            "Verification Matrix ({} total: {} pass, {} fail, {} pending, {} skipped):",
            t.verification_matrix.len(),
            pass,
            fail,
            pending,
            skipped
        ));
        for v in &t.verification_matrix {
            let status_tag = match v.status {
                VerificationStatus::Pass => "PASS",
                VerificationStatus::Fail => "FAIL",
                VerificationStatus::Pending => "PENDING",
                VerificationStatus::Skipped => "SKIPPED",
            };
            lines.push(format!(
                "  - [{}] ({}) {} => {}",
                status_tag, v.id, v.scenario, v.expected
            ));
            if let Some(ref cmd) = v.command {
                lines.push(format!("      cmd: {}", cmd));
            }
            if let Some(ref note) = v.note {
                lines.push(format!("      note: {}", note));
            }
        }
    }

    if !t.evidences.is_empty() {
        lines.push(format!("Evidences ({}):", t.evidences.len()));
        for ev in &t.evidences {
            let lbl = ev
                .label
                .as_deref()
                .map(|l| format!(" — {}", l))
                .unwrap_or_default();
            lines.push(format!("  - [{:?}] ({}) {}{}", ev.kind, ev.id, ev.path, lbl));
        }
    }

    if let Some(ref card) = pkg.guardrails_card {
        lines.push(format!("Guardrails:\n{}", card));
    }
    if let Some(ref vcard) = pkg.veins_card {
        lines.push(format!("Causal Veins:\n{}", vcard));
    }

    lines.join("\n")
}

pub(crate) fn print_out<T: serde::Serialize>(val: &T, compact_json: bool) -> Result<()> {
    if compact_json {
        println!("{}", serde_json::to_string(val)?);
    } else {
        println!("{}", serde_json::to_string_pretty(val)?);
    }
    Ok(())
}

pub fn parse_priority(s: &str) -> Result<TodoPriority> {
    match s.trim().to_lowercase().as_str() {
        "low" => Ok(TodoPriority::Low),
        "medium" => Ok(TodoPriority::Medium),
        "high" => Ok(TodoPriority::High),
        "urgent" => Ok(TodoPriority::Urgent),
        other => bail!(
            "Invalid priority '{}': expected one of low, medium, high, urgent",
            other
        ),
    }
}

pub fn parse_todo_status(s: &str) -> Result<TodoStatus> {
    match s.trim().to_lowercase().as_str() {
        "todo" => Ok(TodoStatus::Todo),
        "in_progress" | "doing" => Ok(TodoStatus::InProgress),
        "review" => Ok(TodoStatus::Review),
        "done" | "completed" => Ok(TodoStatus::Done),
        other => bail!(
            "Invalid todo status '{}': expected one of todo, in_progress, review, done",
            other
        ),
    }
}

pub fn parse_dispatch_mode(s: &str) -> Result<TodoDispatchMode> {
    TodoDispatchMode::parse_opt(s).ok_or_else(|| {
        anyhow::anyhow!(
            "Invalid dispatch_mode '{}': expected one of manual, open_for_ai, assigned_to_ai",
            s
        )
    })
}

pub fn parse_stage_status(s: &str) -> Result<StageStatus> {
    match s.trim().to_lowercase().as_str() {
        "not_started" => Ok(StageStatus::NotStarted),
        "in_progress" => Ok(StageStatus::InProgress),
        "review" => Ok(StageStatus::Review),
        "done" => Ok(StageStatus::Done),
        "blocked" => Ok(StageStatus::Blocked),
        other => bail!(
            "Invalid stage status '{}': expected one of not_started, in_progress, review, done, blocked",
            other
        ),
    }
}

pub fn parse_decision(s: &str) -> Result<ReviewDecision> {
    match s.trim().to_lowercase().as_str() {
        "pending" => Ok(ReviewDecision::Pending),
        "approved" => Ok(ReviewDecision::Approved),
        "changes_requested" => Ok(ReviewDecision::ChangesRequested),
        other => bail!(
            "Invalid review decision '{}': expected one of pending, approved, changes_requested",
            other
        ),
    }
}

pub fn parse_review_lifecycle(s: &str) -> Result<ReviewLifecycle> {
    ReviewLifecycle::parse_opt(s).ok_or_else(|| {
        anyhow::anyhow!(
            "Invalid review lifecycle '{}': expected one of plan, final",
            s
        )
    })
}

pub fn parse_triage(s: &str) -> Result<String> {
    match s.trim().to_lowercase().as_str() {
        "keep" => Ok("keep".to_string()),
        "reject" => Ok("reject".to_string()),
        other => bail!(
            "Invalid triage status '{}': expected 'keep' or 'reject' (or omit to clear)",
            other
        ),
    }
}

pub fn parse_port(s: &str) -> Result<String> {
    match s.trim().to_lowercase().as_str() {
        "top" => Ok("top".to_string()),
        "right" => Ok("right".to_string()),
        "bottom" => Ok("bottom".to_string()),
        "left" => Ok("left".to_string()),
        other => bail!(
            "Invalid port '{}': expected one of top, right, bottom, left",
            other
        ),
    }
}

pub fn parse_sync_watch(s: &str) -> Result<Option<bool>> {
    match s.trim().to_ascii_lowercase().as_str() {
        "" | "auto" | "default" => Ok(None),
        "watch" | "true" | "on" | "1" => Ok(Some(true)),
        "mute" | "false" | "off" | "0" => Ok(Some(false)),
        other => bail!(
            "Invalid sync_watch '{}': expected one of auto, watch, mute",
            other
        ),
    }
}

pub(crate) fn parse_vein_layout(raw: &str) -> Result<VeinLayout> {
    VeinLayout::parse_opt(raw).ok_or_else(|| {
        anyhow::anyhow!(
            "Invalid vein layout '{}': expected one of logic, bilateral, vertical_axis, horizontal_axis, fishbone",
            raw
        )
    })
}

pub(crate) fn parse_vein_perspective(raw: &str) -> Result<VeinPerspective> {
    VeinPerspective::parse_opt(raw).ok_or_else(|| {
        anyhow::anyhow!(
            "Invalid vein perspective '{}': expected one of flow, data, deps",
            raw
        )
    })
}

