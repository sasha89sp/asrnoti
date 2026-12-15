use crate::state::AppState;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::rc::Rc;
use voicenote_core::{AiContextItemKind, CodingFileAction};
use voicenote_ui::{
    CodingCommandUiItem, CodingProposedFileUiItem, CodingRepoUiItem, CodingRunUiItem, CodingState,
    CodingTreeFileUiItem, MainWindow,
};

/// Projects `state.coding` and `state.config.ai_coding` into Slint `CodingState` global.
pub fn project_coding_to_ui(state: &AppState, ui: &MainWindow) {
    let g = ui.global::<CodingState>();
    let c = &state.coding;
    let cfg = &state.config.ai_coding;

    g.set_modal_open(c.modal_open);
    g.set_modal_tab(c.modal_tab.clone().into());
    g.set_busy_op(c.busy_op);
    g.set_status_text(c.status_text.clone().into());
    g.set_error_text(c.error_text.clone().into());

    g.set_workspace_path(cfg.workspace_path.clone().into());
    g.set_has_local_workspace(!cfg.workspace_path.trim().is_empty());
    g.set_github_repo(cfg.github_repo.clone().into());
    g.set_github_branch(cfg.github_branch.clone().into());
    g.set_has_github_repo(!cfg.github_repo.trim().is_empty());
    g.set_has_github_token(!state.github_token.trim().is_empty());
    g.set_github_user(c.github_user.clone().into());
    g.set_github_auth_status(c.github_auth_status.clone().into());
    g.set_allow_command_exec(cfg.allow_command_exec);
    g.set_auto_include_tree(cfg.auto_include_tree);

    let q = c.file_filter.trim().to_ascii_lowercase();
    let local_ui: Vec<CodingTreeFileUiItem> = c
        .local_files
        .iter()
        .filter(|f| q.is_empty() || f.rel_path.to_ascii_lowercase().contains(&q))
        .take(250)
        .map(|f| {
            let checked = state.ai_panel.context_items.iter().any(|ci| {
                ci.kind == AiContextItemKind::ProjectFile && ci.entity_id == f.rel_path
            });
            CodingTreeFileUiItem {
                path: f.rel_path.clone().into(),
                meta: format!("{} строк · {} Б", f.line_count, f.size_bytes).into(),
                is_checked: checked,
            }
        })
        .collect();
    g.set_local_files(ModelRc::from(Rc::new(VecModel::from(local_ui))));

    let gh_ui: Vec<CodingTreeFileUiItem> = c
        .github_files
        .iter()
        .filter(|f| q.is_empty() || f.path.to_ascii_lowercase().contains(&q))
        .take(250)
        .map(|f| {
            let checked = state.ai_panel.context_items.iter().any(|ci| {
                ci.kind == AiContextItemKind::GitHubFile && ci.entity_id == f.path
            });
            CodingTreeFileUiItem {
                path: f.path.clone().into(),
                meta: format!("{} Б", f.size).into(),
                is_checked: checked,
            }
        })
        .collect();
    g.set_github_files(ModelRc::from(Rc::new(VecModel::from(gh_ui))));

    let repos_ui: Vec<CodingRepoUiItem> = c
        .repos
        .iter()
        .map(|r| CodingRepoUiItem {
            full_name: r.full_name.clone().into(),
            default_branch: r.default_branch.clone().into(),
            is_private: r.private,
            is_active: r.full_name.eq_ignore_ascii_case(cfg.github_repo.trim()),
        })
        .collect();
    g.set_github_repos(ModelRc::from(Rc::new(VecModel::from(repos_ui))));

    let branches_ui: Vec<SharedString> = c.branches.iter().map(|b| b.clone().into()).collect();
    g.set_github_branches(ModelRc::from(Rc::new(VecModel::from(branches_ui))));

    let runs_ui: Vec<CodingRunUiItem> = c
        .actions_runs
        .iter()
        .map(|r| CodingRunUiItem {
            id: r.id.to_string().into(),
            name: r.name.clone().into(),
            branch: r.head_branch.clone().into(),
            conclusion: if r.conclusion.is_empty() { r.status.clone() } else { r.conclusion.clone() }.into(),
            is_failure: r.conclusion == "failure",
        })
        .collect();
    g.set_actions_runs(ModelRc::from(Rc::new(VecModel::from(runs_ui))));

    if let Some(plan) = &c.pending_plan {
        let has_code = !plan.files.is_empty() || !plan.commands.is_empty();
        g.set_has_code_preview(has_code);
        g.set_preview_reply(plan.reply.clone().into());
        g.set_commit_message(plan.commit_message.clone().into());
        let files_ui: Vec<CodingProposedFileUiItem> = plan
            .files
            .iter()
            .enumerate()
            .map(|(i, f)| CodingProposedFileUiItem {
                index: i as i32,
                path: f.path.clone().into(),
                action: f.action.as_key().into(),
                badge: f.action.badge_label().into(),
                summary: f.summary.clone().into(),
                selected: f.selected,
                is_active: i == c.selected_preview_idx,
            })
            .collect();
        g.set_proposed_files(ModelRc::from(Rc::new(VecModel::from(files_ui))));

        if let Some(active) = plan.files.get(c.selected_preview_idx) {
            g.set_active_file_path(active.path.clone().into());
            g.set_active_file_after(active.content.clone().into());
            g.set_active_file_before(active.before_snippet.clone().into());
            g.set_active_file_is_delete(active.action == CodingFileAction::Delete);
        } else {
            g.set_active_file_path(SharedString::new());
            g.set_active_file_after(SharedString::new());
            g.set_active_file_before(SharedString::new());
            g.set_active_file_is_delete(false);
        }
        g.set_preview_diff_tab(c.preview_diff_tab.clone().into());

        let cmds_ui: Vec<CodingCommandUiItem> = plan
            .commands
            .iter()
            .map(|cmd| CodingCommandUiItem {
                command: cmd.command.clone().into(),
                reason: cmd.reason.clone().into(),
            })
            .collect();
        g.set_proposed_commands(ModelRc::from(Rc::new(VecModel::from(cmds_ui))));
    } else {
        g.set_has_code_preview(false);
        g.set_preview_reply(SharedString::new());
        g.set_commit_message(SharedString::new());
        g.set_proposed_files(ModelRc::from(Rc::new(VecModel::from(Vec::new()))));
        g.set_proposed_commands(ModelRc::from(Rc::new(VecModel::from(Vec::new()))));
        g.set_active_file_path(SharedString::new());
        g.set_active_file_after(SharedString::new());
        g.set_active_file_before(SharedString::new());
        g.set_active_file_is_delete(false);
    }

    g.set_can_undo_local(!c.rollback_batches.is_empty());
    g.set_terminal_busy(c.terminal_busy);
    g.set_terminal_output(c.terminal_output.clone().into());
    g.set_terminal_has_error(c.last_exit_code.map(|code| code != 0).unwrap_or(false));
}
