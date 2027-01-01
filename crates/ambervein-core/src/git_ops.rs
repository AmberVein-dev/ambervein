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
#[cfg(test)]
pub(crate) use workspace::parse_neural_git_log_z;
pub use cmd::{
    probe_git_dirs, read_current_branch_name, read_git_head_fast, read_head_commit_hash,
    validate_commit_hash, GitDirProbe, GitHeadFast, GitRepoContext,
};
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
    collect_git_audit_changes_detailed, collect_git_audit_changes_with_snapshot,
    read_git_blob_text_for_symbol_check, GitAuditCollection,
};
pub use workspace::{
    collect_git_audit_changes, collect_git_file_churn, collect_neural_git_history,
    detect_git_summary, git_watch_signature, inspect_git_workspace,
    inspect_git_workspace_with_context, read_git_commit_diff,
    read_git_file_diff, read_git_file_diff_with_options, read_git_log, read_git_node_log,
    revert_git_tracked_file,
    GitAuditFileChange, GitCommitDiff, GitCommitEntry, GitCommitFileStat, GitFileDiff,
    GitFileKind, GitFileStatus, GitLogSnapshot, GitRevertResult, GitWorkspaceSnapshot,
    NeuralGitCommit,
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

/// Strictly read-only Git command builder: sets `GIT_OPTIONAL_LOCKS=0` so read-only queries
/// never contend on `.git/index.lock` and removes `GIT_EXTERNAL_DIFF` (never sets it to empty
/// string, which causes Exit 128 on Git 2.44+) to prevent user diff wrappers from corrupting output.
pub(crate) fn make_git_readonly_cmd(root: &Path) -> Command {
    let mut cmd = make_git_cmd(root);
    cmd.env("GIT_OPTIONAL_LOCKS", "0");
    cmd.env_remove("GIT_EXTERNAL_DIFF");
    cmd
}
