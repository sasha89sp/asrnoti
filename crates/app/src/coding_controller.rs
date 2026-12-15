use crate::coding_context::{
    apply_pending_code_plan_local, attach_github_log_to_context, refresh_local_workspace_tree,
    toggle_coding_context_file, undo_last_local_code_batch,
};
use crate::coding_ops_worker::{
    spawn_github_commit_plan, spawn_github_load_repo, spawn_github_verify_and_repos,
    spawn_terminal_command,
};
use crate::coding_worker::dispatch_coding_agent_request;
use crate::controller::refresh;
use crate::presenter::project_to_ui;
use crate::state::AppState;
use slint::ComponentHandle;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use voicenote_core::{normalize_github_repo, AiTargetKind};
use voicenote_infra::{github_fetch_run_failure_summary, save_json_atomic, AiPanelContextMode};
use voicenote_platform::{copy_text_to_clipboard, open_directory_in_shell, pick_folder};
use voicenote_ui::{CodingState, MainWindow};

fn save_cfg(s: &AppState) {
    let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
}

/// Binds all `CodingState` callbacks strictly inside AI Studio.
pub fn bind_coding_callbacks(ui: &MainWindow, state: &Arc<Mutex<AppState>>) {
    let g = ui.global::<CodingState>();
    let weak = ui.as_weak();

    let (st, w) = (state.clone(), weak.clone());
    g.on_open_coding_modal(move || {
        if let Ok(mut s) = st.lock() {
            s.coding.modal_open = true;
            if !s.config.ai_coding.workspace_path.trim().is_empty() && s.coding.local_files.is_empty() {
                refresh_local_workspace_tree(&mut s);
            }
            if let Some(u) = w.upgrade() {
                let cg = u.global::<CodingState>();
                cg.set_workspace_path_input(s.config.ai_coding.workspace_path.clone().into());
                cg.set_github_repo_input(s.config.ai_coding.github_repo.clone().into());
                cg.set_github_branch_input(s.config.ai_coding.github_branch.clone().into());
                cg.set_github_token_input(s.github_token.clone().into());
                cg.set_terminal_command_input(s.coding.terminal_command_input.clone().into());
            }
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_close_coding_modal(move || {
        if let Ok(mut s) = st.lock() {
            s.coding.modal_open = false;
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_set_modal_tab(move |tab| {
        if let Ok(mut s) = st.lock() {
            s.coding.modal_tab = tab.to_string();
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_activate_coding_mode(move || {
        if let Ok(mut s) = st.lock() {
            s.ai_panel.context_mode = AiPanelContextMode::Coding;
            s.ai_panel.active_target = AiTargetKind::CodingWorkspace;
            s.coding.modal_open = false;
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_pick_local_folder(move || {
        let Some(dir) = pick_folder("Выберите папку проекта для ИИ-разработки") else {
            return;
        };
        let dir_str = dir.to_string_lossy().to_string();
        if let Ok(mut s) = st.lock() {
            s.config.ai_coding.workspace_path = dir_str.clone();
            s.ai_panel.context_mode = AiPanelContextMode::Coding;
            s.ai_panel.active_target = AiTargetKind::CodingWorkspace;
            save_cfg(&s);
            refresh_local_workspace_tree(&mut s);
            if let Some(u) = w.upgrade() {
                u.global::<CodingState>().set_workspace_path_input(dir_str.into());
            }
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_apply_local_path(move |raw| {
        if let Ok(mut s) = st.lock() {
            s.config.ai_coding.workspace_path = raw.trim().to_string();
            s.ai_panel.context_mode = AiPanelContextMode::Coding;
            s.ai_panel.active_target = AiTargetKind::CodingWorkspace;
            save_cfg(&s);
            refresh_local_workspace_tree(&mut s);
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_clear_local_folder(move || {
        if let Ok(mut s) = st.lock() {
            s.config.ai_coding.workspace_path.clear();
            s.coding.local_files.clear();
            save_cfg(&s);
            if let Some(u) = w.upgrade() {
                u.global::<CodingState>().set_workspace_path_input("".into());
            }
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_open_local_folder(move || {
        if let Ok(mut s) = st.lock() {
            let p = s.config.ai_coding.workspace_path.trim().to_string();
            if !p.is_empty() {
                if let Err(e) = open_directory_in_shell(Path::new(&p)) {
                    s.coding.error_text = e;
                }
            }
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_refresh_local_tree(move || {
        if let Ok(mut s) = st.lock() {
            refresh_local_workspace_tree(&mut s);
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_set_file_filter(move |q| {
        if let Ok(mut s) = st.lock() {
            s.coding.file_filter = q.to_string();
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_toggle_context_file(move |is_gh, path| {
        if let Ok(mut s) = st.lock() {
            toggle_coding_context_file(&mut s, is_gh, path.as_str());
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_save_and_test_github_token(move |tok| {
        let clean = tok.trim().to_string();
        if let Ok(mut s) = st.lock() {
            s.github_token = clean.clone();
            s.persist_secrets();
            if clean.is_empty() {
                s.coding.github_user.clear();
                s.coding.repos.clear();
                s.coding.github_auth_status = "GitHub PAT очищен".into();
                return;
            }
        }
        if !clean.is_empty() {
            spawn_github_verify_and_repos(&st, &w, clean);
        } else {
            refresh(&st, &w);
        }
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_select_github_repo(move |repo_raw, default_br| {
        let ok = if let Ok(mut s) = st.lock() {
            match normalize_github_repo(repo_raw.as_str()) {
                Ok(slug) if !slug.is_empty() => {
                    s.config.ai_coding.github_repo = slug.clone();
                    if !default_br.trim().is_empty() {
                        s.config.ai_coding.github_branch = default_br.trim().to_string();
                    }
                    s.ai_panel.context_mode = AiPanelContextMode::Coding;
                    s.ai_panel.active_target = AiTargetKind::CodingWorkspace;
                    save_cfg(&s);
                    if let Some(u) = w.upgrade() {
                        let cg = u.global::<CodingState>();
                        cg.set_github_repo_input(slug.into());
                        cg.set_github_branch_input(s.config.ai_coding.github_branch.clone().into());
                    }
                    true
                }
                Ok(_) => {
                    s.coding.error_text = "Укажите репозиторий owner/repo".into();
                    false
                }
                Err(e) => {
                    s.coding.error_text = e;
                    false
                }
            }
        } else {
            false
        };
        if ok {
            spawn_github_load_repo(&st, &w);
        } else {
            refresh(&st, &w);
        }
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_select_github_branch(move |br| {
        let clean = br.trim().to_string();
        if clean.is_empty() {
            return;
        }
        if let Ok(mut s) = st.lock() {
            s.config.ai_coding.github_branch = clean.clone();
            save_cfg(&s);
            if let Some(u) = w.upgrade() {
                u.global::<CodingState>().set_github_branch_input(clean.into());
            }
        }
        spawn_github_load_repo(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_refresh_github_tree(move || {
        spawn_github_load_repo(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_attach_actions_run_log(move |run_id_str, title| {
        let Ok(run_id) = run_id_str.trim().parse::<u64>() else {
            return;
        };
        let params = st.lock().ok().map(|mut s| {
            s.coding.busy_op = true;
            s.coding.status_text = format!("Загрузка лога GitHub Actions #{run_id}…");
            (
                s.config.ai_coding.github_repo.clone(),
                s.github_token.clone(),
                s.config.gemini.proxy_url.clone(),
                title.to_string(),
            )
        });
        refresh(&st, &w);
        let Some((repo, tok, proxy, run_title)) = params else { return };
        let (st2, w2) = (st.clone(), w.clone());
        std::thread::spawn(move || {
            let res = github_fetch_run_failure_summary(&repo, run_id, &tok, &proxy);
            let _ = slint::invoke_from_event_loop(move || {
                if let Ok(mut s) = st2.lock() {
                    s.coding.busy_op = false;
                    match res {
                        Ok(summary) => {
                            attach_github_log_to_context(&mut s, run_id, &run_title, summary);
                            let msg = format!("Лог Actions #{run_id} добавлен в контекст ИИ");
                            s.coding.status_text = msg.clone();
                            s.set_toast(msg, None);
                        }
                        Err(e) => {
                            s.coding.error_text = e;
                        }
                    }
                    if let Some(ui) = w2.upgrade() { project_to_ui(&s, &ui); }
                }
            });
        });
    });

    bind_coding_preview_and_terminal_callbacks(&g, state, &weak);
}

fn bind_coding_preview_and_terminal_callbacks(
    g: &CodingState<'_>,
    state: &Arc<Mutex<AppState>>,
    weak: &slint::Weak<MainWindow>,
) {
    let (st, w) = (state.clone(), weak.clone());
    g.on_toggle_allow_command_exec(move || {
        if let Ok(mut s) = st.lock() {
            s.config.ai_coding.allow_command_exec = !s.config.ai_coding.allow_command_exec;
            save_cfg(&s);
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_toggle_auto_include_tree(move || {
        if let Ok(mut s) = st.lock() {
            s.config.ai_coding.auto_include_tree = !s.config.ai_coding.auto_include_tree;
            save_cfg(&s);
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_select_preview_file(move |idx| {
        if let Ok(mut s) = st.lock() {
            s.coding.selected_preview_idx = idx.max(0) as usize;
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_toggle_proposed_file(move |idx| {
        if let Ok(mut s) = st.lock() {
            if let Some(f) = s.coding.pending_plan.as_mut().and_then(|p| p.files.get_mut(idx.max(0) as usize)) {
                f.selected = !f.selected;
            }
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_set_preview_diff_tab(move |tab| {
        if let Ok(mut s) = st.lock() {
            s.coding.preview_diff_tab = tab.to_string();
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_copy_active_code_file(move || {
        if let Ok(mut s) = st.lock() {
            if let Some((content, path)) = s
                .coding
                .pending_plan
                .as_ref()
                .and_then(|p| p.files.get(s.coding.selected_preview_idx))
                .map(|f| (f.content.clone(), f.path.clone()))
            {
                let _ = copy_text_to_clipboard(&content);
                s.set_toast(format!("Код {path} скопирован"), None);
            }
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_apply_code_local(move || {
        if let Ok(mut s) = st.lock() {
            let _ = apply_pending_code_plan_local(&mut s);
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_undo_code_local(move || {
        if let Ok(mut s) = st.lock() {
            undo_last_local_code_batch(&mut s);
        }
        refresh(&st, &w);
    });

    let st = state.clone();
    g.on_set_commit_message(move |msg| {
        if let Ok(mut s) = st.lock() {
            if let Some(plan) = s.coding.pending_plan.as_mut() {
                plan.commit_message = msg.to_string();
            }
        }
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_commit_github_files(move |msg| {
        spawn_github_commit_plan(&st, &w, msg.to_string());
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_clear_code_preview(move || {
        if let Ok(mut s) = st.lock() {
            s.coding.pending_plan = None;
            s.coding.selected_preview_idx = 0;
            s.ai_panel.right_pane_mode = "overview".into();
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_run_terminal_command(move |cmd| {
        spawn_terminal_command(&st, &w, cmd.to_string());
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_stop_terminal_command(move || {
        if let Ok(s) = st.lock() {
            s.coding.terminal_cancel.store(true, Ordering::SeqCst);
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_send_terminal_to_ai(move || {
        let prompt = st.lock().ok().map(|mut s| {
            s.coding.modal_open = false;
            s.ai_panel.context_mode = AiPanelContextMode::Coding;
            s.ai_panel.active_target = AiTargetKind::CodingWorkspace;
            let out_tail: String = s.coding.terminal_output.chars().rev().take(4000).collect::<String>().chars().rev().collect();
            format!("Исправь ошибку по выводу терминала и обнови нужные файлы проекта:\n```\n{out_tail}\n```")
        });
        if let Some(p) = prompt {
            dispatch_coding_agent_request(&st, &w, p, Some("fix_errors".into()), true, false);
        }
    });
}
