use crate::controller::refresh;
use crate::state::AppState;
use crate::update_worker::{
    finish_apply_verified_update, spawn_check_release, spawn_download_and_apply,
};
use crate::widget_controller::TasksWidgetHandle;
use slint::{ComponentHandle, Timer, TimerMode};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use voicenote_core::{
    current_version_display, default_github_update_repo, normalize_github_repo, CurrentBuildInfo,
    Language, LatestReleaseInfo, UpdatePhase,
};
use voicenote_infra::{save_json_atomic, AudioCaptureController, StreamingRecorder};
use voicenote_platform::{copy_text_to_clipboard, open_url_in_browser};
use voicenote_ui::{AppUpdateState, MainWindow};

struct UiUpdateHandles {
    capture: Rc<RefCell<AudioCaptureController>>,
    recorder: Rc<RefCell<Option<StreamingRecorder>>>,
    widget_handle: TasksWidgetHandle,
}

thread_local! {
    static LAST_PROJECTED_REPO: RefCell<Option<String>> = const { RefCell::new(None) };
    static UI_UPDATE_HANDLES: RefCell<Option<UiUpdateHandles>> = const { RefCell::new(None) };
}

pub(crate) fn stop_active_capture_on_ui_thread() {
    UI_UPDATE_HANDLES.with(|cell| {
        if let Some(h) = cell.borrow().as_ref() {
            let _ = h.capture.borrow_mut().stop();
            if let Some(rec) = h.recorder.borrow_mut().take() {
                rec.cancel();
            }
        }
    });
}

pub(crate) fn close_tasks_widget_on_ui_thread() {
    UI_UPDATE_HANDLES.with(|cell| {
        if let Some(h) = cell.borrow().as_ref() {
            *h.widget_handle.borrow_mut() = None;
        }
    });
}

#[derive(Debug, Clone)]
pub struct UpdateRuntimeState {
    pub phase: UpdatePhase,
    pub latest_release: Option<LatestReleaseInfo>,
    pub verified_artifact: Option<PathBuf>,
    pub status_text: String,
    pub error_text: String,
    pub progress_pct: u8,
    pub check_in_flight: bool,
    pub install_in_flight: bool,
    pub cancel_flag: Option<Arc<AtomicBool>>,
}

impl Default for UpdateRuntimeState {
    fn default() -> Self {
        Self {
            phase: UpdatePhase::Idle,
            latest_release: None,
            verified_artifact: None,
            status_text: String::new(),
            error_text: String::new(),
            progress_pct: 0,
            check_in_flight: false,
            install_in_flight: false,
            cancel_flag: None,
        }
    }
}

pub fn project_update_to_ui(state: &AppState, ui: &MainWindow) {
    let en = state.config.language == Language::En;
    let g = ui.global::<AppUpdateState>();

    LAST_PROJECTED_REPO.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.as_deref() != Some(state.config.github_update_repo.as_str()) {
            *slot = Some(state.config.github_update_repo.clone());
            g.set_repo_input(state.config.github_update_repo.clone().into());
        }
    });

    g.set_default_repo(default_github_update_repo().into());
    g.set_current_version(current_version_display(env!("CARGO_PKG_VERSION")).into());
    g.set_include_prereleases(state.config.github_update_include_prereleases);
    g.set_is_en(en);
    g.set_phase(effective_phase(state).as_str().into());
    g.set_error_text(state.update.error_text.clone().into());
    g.set_progress_pct(i32::from(state.update.progress_pct));
    g.set_has_update(state.update.latest_release.is_some());
    g.set_busy(state.update.check_in_flight || state.update.install_in_flight);

    if let Some(ref rel) = state.update.latest_release {
        g.set_latest_version(rel.version.clone().into());
        g.set_latest_is_prerelease(rel.is_prerelease);
        g.set_release_notes(rel.notes_markdown.trim().into());
        g.set_release_url(rel.release_url.clone().into());
    } else {
        g.set_latest_version("".into());
        g.set_latest_is_prerelease(false);
        g.set_release_notes("".into());
        let fallback_url = if state.config.github_update_repo.trim().is_empty() {
            String::new()
        } else {
            format!(
                "https://github.com/{}/releases",
                state.config.github_update_repo.trim()
            )
        };
        g.set_release_url(fallback_url.into());
    }

    let status = if !state.update.status_text.is_empty() {
        state.update.status_text.clone()
    } else if state.config.github_update_repo.trim().is_empty() {
        if en {
            "Update checks disabled (repo field cleared)"
        } else {
            "Проверка отключена (поле репозитория очищено)"
        }
        .into()
    } else if en {
        "Ready to check GitHub Releases".into()
    } else {
        "Готово к проверке обновлений GitHub".into()
    };
    g.set_status_text(status.into());
}

fn effective_phase(state: &AppState) -> UpdatePhase {
    if state.config.github_update_repo.trim().is_empty()
        && !matches!(state.update.phase, UpdatePhase::Error)
    {
        UpdatePhase::Disabled
    } else {
        state.update.phase
    }
}

pub fn sync_repo_from_ui(state: &mut AppState, ui: &MainWindow, show_error_toast: bool) -> bool {
    let raw = ui.global::<AppUpdateState>().get_repo_input().to_string();
    match normalize_github_repo(&raw) {
        Ok(norm) => {
            if state.config.github_update_repo != norm {
                state.config.github_update_repo = norm.clone();
                state.update.latest_release = None;
                state.update.verified_artifact = None;
                state.update.error_text.clear();
                state.update.status_text.clear();
                state.update.phase = if norm.is_empty() {
                    UpdatePhase::Disabled
                } else {
                    UpdatePhase::Idle
                };
            }
            LAST_PROJECTED_REPO.with(|c| *c.borrow_mut() = Some(norm.clone()));
            ui.global::<AppUpdateState>().set_repo_input(norm.into());
            true
        }
        Err(err) => {
            if show_error_toast {
                state.update.phase = UpdatePhase::Error;
                state.update.error_text = err.clone();
                state.set_toast(err, None);
            }
            false
        }
    }
}

pub fn bind_update_callbacks(
    ui: &MainWindow,
    state: Arc<Mutex<AppState>>,
    capture: Rc<RefCell<AudioCaptureController>>,
    recorder: Rc<RefCell<Option<StreamingRecorder>>>,
    widget_handle: TasksWidgetHandle,
) {
    UI_UPDATE_HANDLES.with(|cell| {
        *cell.borrow_mut() = Some(UiUpdateHandles {
            capture,
            recorder,
            widget_handle,
        });
    });

    let g = ui.global::<AppUpdateState>();
    let weak = ui.as_weak();

    let (st, w) = (state.clone(), weak.clone());
    g.on_save_repo(move |raw| {
        if let Ok(mut s) = st.lock() {
            let en = s.config.language == Language::En;
            match normalize_github_repo(raw.as_str()) {
                Ok(norm) => {
                    s.config.github_update_repo = norm.clone();
                    s.bump_config_rev();
                    let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
                    s.update = UpdateRuntimeState {
                        phase: if norm.is_empty() {
                            UpdatePhase::Disabled
                        } else {
                            UpdatePhase::Idle
                        },
                        status_text: if norm.is_empty() {
                            if en {
                                "Update checks disabled"
                            } else {
                                "Автопроверка обновлений отключена"
                            }
                            .into()
                        } else if en {
                            format!("Saved repository: {norm}")
                        } else {
                            format!("Сохранён репозиторий: {norm}")
                        },
                        ..UpdateRuntimeState::default()
                    };
                    LAST_PROJECTED_REPO.with(|c| *c.borrow_mut() = Some(norm.clone()));
                    if let Some(win) = w.upgrade() {
                        win.global::<AppUpdateState>().set_repo_input(norm.into());
                    }
                    let msg = s.update.status_text.clone();
                    s.set_toast(msg, None);
                }
                Err(err) => {
                    s.update.phase = UpdatePhase::Error;
                    s.update.error_text = err.clone();
                    s.set_toast(err, None);
                }
            }
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_reset_repo(move || {
        if let Ok(mut s) = st.lock() {
            let en = s.config.language == Language::En;
            let def = default_github_update_repo().to_string();
            s.config.github_update_repo = def.clone();
            s.bump_config_rev();
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
            s.update = UpdateRuntimeState {
                phase: UpdatePhase::Idle,
                status_text: if en {
                    format!("Reset to default: {def}")
                } else {
                    format!("Сброшено по умолчанию: {def}")
                },
                ..UpdateRuntimeState::default()
            };
            LAST_PROJECTED_REPO.with(|c| *c.borrow_mut() = Some(def.clone()));
            if let Some(win) = w.upgrade() {
                win.global::<AppUpdateState>().set_repo_input(def.into());
            }
            let msg = s.update.status_text.clone();
            s.set_toast(msg, None);
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_check_updates(move || {
        let Some(win) = w.upgrade() else { return; };
        let task = if let Ok(mut s) = st.lock() {
            if s.update.check_in_flight || s.update.install_in_flight {
                None
            } else if !sync_repo_from_ui(&mut s, &win, true) {
                None
            } else {
                let en = s.config.language == Language::En;
                let prev_repo_empty = s.config.github_update_repo.trim().is_empty();
                let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
                if prev_repo_empty {
                    s.update.phase = UpdatePhase::Disabled;
                    s.update.status_text = if en {
                        "Enter GitHub repo to check updates"
                    } else {
                        "Укажите репозиторий GitHub для проверки обновлений"
                    }
                    .into();
                    let msg = s.update.status_text.clone();
                    s.set_toast(msg, None);
                    None
                } else {
                    s.update.check_in_flight = true;
                    s.update.phase = UpdatePhase::Checking;
                    s.update.error_text.clear();
                    s.update.status_text = if en {
                        "Checking GitHub Releases…"
                    } else {
                        "Проверка обновлений GitHub…"
                    }
                    .into();
                    Some((
                        s.config.github_update_repo.clone(),
                        CurrentBuildInfo::from_compile_env(
                            env!("CARGO_PKG_VERSION"),
                            &s.config.last_installed_update_id,
                        ),
                        s.config.github_update_include_prereleases,
                        s.config.gemini.proxy_url.clone(),
                    ))
                }
            }
        } else {
            None
        };
        refresh(&st, &w);
        if let Some((repo, build, inc_pre, proxy)) = task {
            spawn_check_release(repo, build, inc_pre, proxy, false, st.clone(), w.clone());
        }
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_set_include_prereleases(move |include| {
        if let Ok(mut s) = st.lock() {
            let en = s.config.language == Language::En;
            s.config.github_update_include_prereleases = include;
            s.bump_config_rev();
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
            s.update.latest_release = None;
            s.update.verified_artifact = None;
            s.update.error_text.clear();
            s.update.phase = UpdatePhase::Idle;
            let msg = if include {
                if en { "Update channel: Releases + Dev builds" } else { "Канал обновлений: Релизы + промежуточные (Dev)" }
            } else if en {
                "Update channel: Stable releases only"
            } else {
                "Канал обновлений: Только стабильные релизы"
            };
            s.update.status_text = msg.into();
            s.set_toast(msg, None);
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_apply_update(move || {
        let payload = if let Ok(mut s) = st.lock() {
            let en = s.config.language == Language::En;
            if s.is_recording {
                s.set_toast(
                    if en {
                        "Stop recording before installing the update"
                    } else {
                        "Остановите запись перед установкой обновления"
                    },
                    None,
                );
                None
            } else if s.update.install_in_flight || s.update.check_in_flight {
                None
            } else if let Some(rel) = s.update.latest_release.clone() {
                if let Some(existing) = s.update.verified_artifact.clone().filter(|p| p.is_file()) {
                    s.update.install_in_flight = true;
                    s.update.phase = UpdatePhase::Applying;
                    s.update.error_text.clear();
                    s.update.progress_pct = 98;
                    s.update.status_text = if en {
                        "Preparing update…"
                    } else {
                        "Подготовка к установке…"
                    }
                    .into();
                    Some(Err(existing))
                } else {
                    let cancel_flag = Arc::new(AtomicBool::new(false));
                    s.update.install_in_flight = true;
                    s.update.cancel_flag = Some(cancel_flag.clone());
                    s.update.phase = UpdatePhase::Downloading;
                    s.update.error_text.clear();
                    s.update.progress_pct = 1;
                    s.update.status_text = if en {
                        format!("Downloading {}…", rel.asset_name)
                    } else {
                        format!("Загрузка {}…", rel.asset_name)
                    };
                    let updates_dir = s.platform.paths().data_root.join("updates");
                    Some(Ok((
                        rel,
                        updates_dir,
                        s.config.gemini.proxy_url.clone(),
                        cancel_flag,
                    )))
                }
            } else {
                None
            }
        } else {
            None
        };
        refresh(&st, &w);
        match payload {
            Some(Err(artifact)) => finish_apply_verified_update(artifact, &st, &w),
            Some(Ok((rel, updates_dir, proxy, cancel_flag))) => spawn_download_and_apply(
                rel, updates_dir, proxy, cancel_flag, st.clone(), w.clone(),
            ),
            None => {}
        }
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_cancel_download(move || {
        if let Ok(mut s) = st.lock() {
            if let Some(ref flag) = s.update.cancel_flag {
                flag.store(true, Ordering::SeqCst);
                let en = s.config.language == Language::En;
                s.update.status_text = if en {
                    "Cancelling download…"
                } else {
                    "Отмена загрузки…"
                }
                .into();
            }
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_open_release_url(move || {
        if let Ok(mut s) = st.lock() {
            let en = s.config.language == Language::En;
            let url = s
                .update
                .latest_release
                .as_ref()
                .map(|r| r.release_url.clone())
                .filter(|u| !u.is_empty())
                .or_else(|| {
                    let repo = s.config.github_update_repo.trim();
                    if repo.is_empty() {
                        None
                    } else {
                        Some(format!("https://github.com/{repo}/releases"))
                    }
                });
            if let Some(url) = url {
                if open_url_in_browser(&url).is_err() {
                    let _ = copy_text_to_clipboard(&url);
                    s.set_toast(
                        if en {
                            "Release URL copied to clipboard"
                        } else {
                            "Ссылка на релиз скопирована в буфер обмена"
                        },
                        None,
                    );
                }
            }
        }
        refresh(&st, &w);
    });

    schedule_silent_startup_check(ui, state);
}

fn schedule_silent_startup_check(ui: &MainWindow, state: Arc<Mutex<AppState>>) {
    let weak = ui.as_weak();
    let timer = Timer::default();
    timer.start(TimerMode::SingleShot, Duration::from_millis(2500), move || {
        let task = state.lock().ok().and_then(|s| {
            let repo = s.config.github_update_repo.trim().to_string();
            if repo.is_empty() || s.update.check_in_flight || s.update.install_in_flight {
                None
            } else {
                Some((
                    repo,
                    CurrentBuildInfo::from_compile_env(
                        env!("CARGO_PKG_VERSION"),
                        &s.config.last_installed_update_id,
                    ),
                    s.config.github_update_include_prereleases,
                    s.config.gemini.proxy_url.clone(),
                ))
            }
        });
        if let Some((repo, build, inc_pre, proxy)) = task {
            spawn_check_release(repo, build, inc_pre, proxy, true, state.clone(), weak.clone());
        }
    });
    std::mem::forget(timer);
}
