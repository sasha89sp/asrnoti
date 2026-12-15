use std::collections::HashMap;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use voicenote_core::CodingAiPlan;
use voicenote_infra::{
    CodingRollbackBatch, GitHubRepoInfo, GitHubTreeEntry, GitHubWorkflowRun, WorkspaceFileEntry,
};

#[derive(Debug, Default)]
pub struct CodingRuntimeState {
    pub modal_open: bool,
    pub modal_tab: String, // "local" | "github"
    pub file_filter: String,
    pub busy_op: bool,
    pub status_text: String,
    pub error_text: String,

    pub github_user: String,
    pub github_auth_status: String,
    pub repos: Vec<GitHubRepoInfo>,
    pub branches: Vec<String>,
    pub local_files: Vec<WorkspaceFileEntry>,
    pub github_files: Vec<GitHubTreeEntry>,
    pub actions_runs: Vec<GitHubWorkflowRun>,

    /// Cached text content of GitHub files (`"owner/repo@branch:path"` -> content) and workflow logs (`"run:<id>"` -> summary).
    pub remote_cache: HashMap<String, String>,

    pub pending_plan: Option<CodingAiPlan>,
    pub selected_preview_idx: usize,
    pub preview_diff_tab: String, // "after" | "before"
    pub rollback_batches: Vec<CodingRollbackBatch>,

    pub terminal_command_input: String,
    pub terminal_output: String,
    pub terminal_busy: bool,
    pub last_exit_code: Option<i32>,
    pub terminal_cancel: Arc<AtomicBool>,
}

impl CodingRuntimeState {
    pub fn new() -> Self {
        Self {
            modal_tab: "local".into(),
            preview_diff_tab: "after".into(),
            terminal_cancel: Arc::new(AtomicBool::new(false)),
            ..Default::default()
        }
    }
}
