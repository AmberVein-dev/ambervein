mod checkpoints;
mod cmd;
mod hunks;
mod staging;
mod time_machine;
mod workspace;
#[cfg(test)]
mod tests;

pub use checkpoints::{
    create_git_checkpoint, delete_git_checkpoint, list_git_checkpoints, restore_git_checkpoint,
    scan_git_large_files, CheckpointRestoreMode, CheckpointSource, CreateCheckpointReq,
    GitCheckpoint, GitCheckpointList, GitCheckpointResult, GitLargeFileReport, GitLargeFileWarning,
    GitRestoreCheckpointResult, RestoreCheckpointReq, DEFAULT_LARGE_FILE_THRESHOLD_BYTES,
};
#[cfg(test)]
pub(crate) use cmd::test_run_git_helper;
pub use cmd::{read_current_branch_name, read_head_commit_hash, validate_commit_hash};
pub use hunks::{
    read_git_file_hunks, revert_git_file_hunk, DiffFileAdvisory, DiffHunkRiskLevel,
    DiffHunkRiskReason, DiffLineKind, GitDiffHunk, GitDiffLine, GitFileHunkDiff,
    GitHunkRevertResult,
};
pub use staging::{
    commit_git_staged, stage_git_paths, unstage_git_paths, CommitGitReq, GitCommitResult,
    GitStageResult, StageGitPathsReq,
};
pub use time_machine::{
    list_git_time_machine_frames, read_git_time_machine_snapshot,
    read_git_time_machine_snapshot_with_locale, GitTimeMachineCheckpointBadge,
    GitTimeMachineFrameMeta, GitTimeMachineIndex, GitTimeMachineSnapshot, TimeMachineFrameSummary,
    TimeMachineStageBrief,
};
pub(crate) use workspace::{
    collect_git_audit_changes_detailed, read_git_blob_text_for_symbol_check, GitAuditCollection,
};
pub use workspace::{
    collect_git_audit_changes, collect_git_file_churn, detect_git_summary, git_watch_signature,
    inspect_git_workspace, read_git_commit_diff, read_git_file_diff, read_git_log,
    read_git_node_log, revert_git_tracked_file, GitAuditFileChange, GitCommitDiff, GitCommitEntry,
    GitCommitFileStat, GitFileDiff, GitFileKind, GitFileStatus, GitLogSnapshot, GitRevertResult,
    GitWorkspaceSnapshot,
};

use std::path::Path;
use std::process::{Command, Stdio};

fn make_git_cmd(root: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.current_dir(root);
    cmd.args(["-c", "core.fsmonitor=false", "--literal-pathspecs"]);
    cmd.stdin(Stdio::null());
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    cmd.env("LC_ALL", "C");
    cmd.env("LANGUAGE", "C");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}
