use crate::coding_context::refresh_local_workspace_tree;
use crate::controller::refresh;
use crate::presenter::project_to_ui;
use crate::state::AppState;
use slint::Weak;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use voicenote_infra::{
    github_commit_files, github_fetch_tree, github_list_branches, github_list_workflow_runs,
    github_verify_and_list_repos, run_sandboxed_command,
};
use voicenote_ui::MainWindow;

/// Spawns GitHub verification + repository listing on a background thread.
pub fn spawn_github_verify_and_repos(state: &Arc<Mutex<AppState>>, weak: &Weak<MainWindow>, token: String) {
    let proxy = state.lock().map(|s| s.config.gemini.proxy_url.clone()).unwrap_or_default();
    if let Ok(mut s) = state.lock() {
        s.coding.busy_op = true;
        s.coding.error_text.clear();
        s.coding.status_text = "Проверка GitHub PAT и загрузка репозиториев…".into();
    }
    refresh(state, weak);
    let (st, w) = (state.clone(), weak.clone());
    std::thread::spawn(move || {
        let res = github_verify_and_list_repos(&token, &proxy);
        let _ = slint::invoke_from_event_loop(move || {
            if let Ok(mut s) = st.lock() {
                s.coding.busy_op = false;
                match res {
                    Ok((login, repos)) => {
                        s.coding.github_user = login.clone();
                        s.coding.github_auth_status = format!("Подключён @{login} (репозиториев: {})", repos.len());
                        s.coding.repos = repos;
                        s.coding.status_text = s.coding.github_auth_status.clone();
                    }
                    Err(e) => {
                        s.coding.github_auth_status = format!("Ошибка: {e}");
                        s.coding.error_text = e;
                    }
                }
                if let Some(ui) = w.upgrade() { project_to_ui(&s, &ui); }
            }
        });
    });
}

/// Spawns GitHub branches, file tree, and recent workflow runs refresh on a background thread.
pub fn spawn_github_load_repo(state: &Arc<Mutex<AppState>>, weak: &Weak<MainWindow>) {
    let params = state.lock().ok().map(|mut s| {
        s.coding.busy_op = true;
        s.coding.error_text.clear();
        s.coding.status_text = format!("Загрузка {}@{}…", s.config.ai_coding.github_repo, s.config.ai_coding.github_branch);
        (
            s.config.ai_coding.github_repo.clone(),
            s.config.ai_coding.github_branch.clone(),
            s.github_token.clone(),
            s.config.gemini.proxy_url.clone(),
        )
    });
    refresh(state, weak);
    let Some((repo, br, tok, proxy)) = params else { return };
    let (st, w) = (state.clone(), weak.clone());
    std::thread::spawn(move || {
        let branches_res = github_list_branches(&repo, &tok, &proxy);
        let eff_branch = if br.trim().is_empty() {
            branches_res.as_ref().ok().and_then(|v| v.first().cloned()).unwrap_or_else(|| "main".into())
        } else {
            br
        };
        let tree_res = github_fetch_tree(&repo, &eff_branch, &tok, &proxy);
        let runs_res = github_list_workflow_runs(&repo, &eff_branch, &tok, &proxy).unwrap_or_default();
        let _ = slint::invoke_from_event_loop(move || {
            if let Ok(mut s) = st.lock() {
                s.coding.busy_op = false;
                if let Ok(branches) = branches_res {
                    s.coding.branches = branches;
                    if !s.coding.branches.contains(&s.config.ai_coding.github_branch) {
                        if let Some(first) = s.coding.branches.first() {
                            s.config.ai_coding.github_branch = first.clone();
                        }
                    }
                }
                match tree_res {
                    Ok(tree) => {
                        s.coding.actions_runs = runs_res;
                        s.coding.status_text = format!(
                            "GitHub {}: файлов {}, CI-запусков {}",
                            s.config.ai_coding.github_repo,
                            tree.len(),
                            s.coding.actions_runs.len()
                        );
                        s.coding.github_files = tree;
                    }
                    Err(e) => {
                        s.coding.error_text = e;
                    }
                }
                if let Some(ui) = w.upgrade() { project_to_ui(&s, &ui); }
            }
        });
    });
}

/// Spawns atomic Git Data commit & push for `s.coding.pending_plan` onto GitHub.
pub fn spawn_github_commit_plan(state: &Arc<Mutex<AppState>>, weak: &Weak<MainWindow>, commit_msg: String) {
    let job = state.lock().ok().and_then(|mut s| {
        let plan = s.coding.pending_plan.clone()?;
        s.coding.busy_op = true;
        s.coding.error_text.clear();
        s.coding.status_text = "Отправка коммита в GitHub…".into();
        Some((
            s.config.ai_coding.github_repo.clone(),
            s.config.ai_coding.github_branch.clone(),
            if commit_msg.trim().is_empty() { plan.commit_message.clone() } else { commit_msg },
            plan.files,
            s.github_token.clone(),
            s.config.gemini.proxy_url.clone(),
        ))
    });
    refresh(state, weak);
    let Some((repo, br, msg, files, tok, proxy)) = job else { return };
    let (st, w) = (state.clone(), weak.clone());
    std::thread::spawn(move || {
        let res = github_commit_files(&repo, &br, &msg, &files, &tok, &proxy);
        let _ = slint::invoke_from_event_loop(move || {
            if let Ok(mut s) = st.lock() {
                s.coding.busy_op = false;
                match res {
                    Ok(out) => {
                        let short_sha: String = out.sha.chars().take(7).collect();
                        let ok_msg = format!("Commit & Push в {} ({short_sha}, файлов: {})", out.branch, out.files_count);
                        s.coding.status_text = ok_msg.clone();
                        let active_mid = s.ai_panel.active_preview_msg_id.clone();
                        if let Some(m) = s.ai_panel.messages.iter_mut().find(|x| x.id == active_mid) {
                            m.tool_status = "applied".into();
                        }
                        s.set_toast(ok_msg, None);
                    }
                    Err(e) => {
                        s.coding.error_text = e.clone();
                        s.set_toast(e, None);
                    }
                }
                if let Some(ui) = w.upgrade() { project_to_ui(&s, &ui); }
            }
        });
    });
}

/// Spawns sandboxed terminal execution inside local `workspace_path` (desktop only).
pub fn spawn_terminal_command(state: &Arc<Mutex<AppState>>, weak: &Weak<MainWindow>, command: String) {
    let job = state.lock().ok().and_then(|mut s| {
        if s.coding.terminal_busy { return None; }
        let root = s.config.ai_coding.workspace_path.trim().to_string();
        if root.is_empty() {
            s.coding.error_text = "Сначала выберите локальную папку проекта для запуска команд.".into();
            return None;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        s.coding.terminal_cancel = cancel.clone();
        s.coding.terminal_busy = true;
        s.coding.terminal_command_input = command.clone();
        s.coding.error_text.clear();
        s.coding.terminal_output = format!("$ {command}\nВыполнение…");
        Some((PathBuf::from(root), command, cancel))
    });
    refresh(state, weak);
    let Some((root, cmd, cancel)) = job else { return };
    let (st, w) = (state.clone(), weak.clone());
    std::thread::spawn(move || {
        let res = run_sandboxed_command(&root, &cmd, &cancel, 45);
        let _ = slint::invoke_from_event_loop(move || {
            if let Ok(mut s) = st.lock() {
                s.coding.terminal_busy = false;
                match res {
                    Ok(r) => {
                        s.coding.last_exit_code = r.exit_code;
                        s.coding.terminal_output = format!("$ {}\n{}", r.command, r.combined_output);
                        s.coding.status_text = format!(
                            "Команда завершена (код {})",
                            r.exit_code.map(|c| c.to_string()).unwrap_or_else(|| "?".into())
                        );
                        refresh_local_workspace_tree(&mut s);
                    }
                    Err(e) => {
                        s.coding.last_exit_code = Some(-1);
                        s.coding.terminal_output = format!("Ошибка запуска: {e}");
                        s.coding.error_text = e;
                    }
                }
                if let Some(ui) = w.upgrade() { project_to_ui(&s, &ui); }
            }
        });
    });
}
