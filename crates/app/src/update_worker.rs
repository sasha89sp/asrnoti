use crate::controller::refresh;
use crate::presenter::project_to_ui;
use crate::state::AppState;
use crate::update_controller::project_update_to_ui;
use crate::widget_controller::TasksWidgetHandle;
use slint::{ComponentHandle, Weak};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use voicenote_core::{
    AutostartMethod, Language, LatestReleaseInfo, UpdateCheckOutcome, UpdatePhase, UpdatePlatform,
};
use voicenote_infra::{
    check_latest_github_release, create_vnbak_backup, download_and_verify_update, save_json_atomic,
    shutdown_local_llm_server, AudioCaptureController, StreamingRecorder,
};
use voicenote_platform::{apply_verified_update, ApplyUpdateOutcome};
use voicenote_ui::{AppUpdateState, MainWindow};

pub(crate) fn spawn_check_release(
    repo: String,
    proxy: String,
    silent: bool,
    state: Arc<Mutex<AppState>>,
    weak: Weak<MainWindow>,
) {
    let _ = std::thread::Builder::new()
        .name("asrq-update-check".into())
        .spawn(move || {
            let res = check_latest_github_release(
                &repo,
                env!("CARGO_PKG_VERSION"),
                &proxy,
                UpdatePlatform::current(),
            );
            let _ = slint::invoke_from_event_loop(move || {
                if let Ok(mut s) = state.lock() {
                    let en = s.config.language == Language::En;
                    s.update.check_in_flight = false;
                    match res {
                        Ok(UpdateCheckOutcome::Available(info)) => {
                            let ver = info.version.clone();
                            s.update.phase = UpdatePhase::Available;
                            s.update.error_text.clear();
                            s.update.verified_artifact = None;
                            s.update.latest_release = Some(info);
                            s.update.status_text = if en {
                                format!("Update available: v{ver}")
                            } else {
                                format!("Доступно обновление: v{ver}")
                            };
                            s.push_log(format!("[update] Доступно обновление AsrQ v{ver}"));
                            s.set_toast(
                                if en {
                                    format!("AsrQ v{ver} is available")
                                } else {
                                    format!("Доступно обновление AsrQ v{ver}")
                                },
                                None,
                            );
                        }
                        Ok(UpdateCheckOutcome::UpToDate { latest_version, .. }) => {
                            s.update.phase = UpdatePhase::UpToDate;
                            s.update.error_text.clear();
                            s.update.latest_release = None;
                            s.update.verified_artifact = None;
                            s.update.status_text = if en {
                                format!("AsrQ v{} is up to date", env!("CARGO_PKG_VERSION"))
                            } else {
                                format!("Установлена актуальная версия v{}", env!("CARGO_PKG_VERSION"))
                            };
                            if !silent {
                                s.set_toast(
                                    if en {
                                        format!("Up to date (latest v{latest_version})")
                                    } else {
                                        format!("Обновлений нет (актуальная v{latest_version})")
                                    },
                                    None,
                                );
                            }
                        }
                        Ok(UpdateCheckOutcome::Disabled) => {
                            s.update.phase = UpdatePhase::Disabled;
                            s.update.status_text.clear();
                        }
                        Err(err) => {
                            if !silent {
                                let msg = err.to_string();
                                s.update.phase = UpdatePhase::Error;
                                s.update.error_text = msg.clone();
                                s.update.status_text = if en {
                                    "Update check failed"
                                } else {
                                    "Не удалось проверить обновления"
                                }
                                .into();
                                s.set_toast(msg, None);
                            } else {
                                s.update.phase = UpdatePhase::Idle;
                                s.update.error_text.clear();
                            }
                        }
                    }
                }
                refresh(&state, &weak);
            });
        });
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn spawn_download_and_apply(
    release: LatestReleaseInfo,
    updates_dir: PathBuf,
    proxy: String,
    state: Arc<Mutex<AppState>>,
    weak: Weak<MainWindow>,
    capture: Rc<RefCell<AudioCaptureController>>,
    recorder: Rc<RefCell<Option<StreamingRecorder>>>,
    widget_handle: TasksWidgetHandle,
) {
    let _ = std::thread::Builder::new()
        .name("asrq-update-dl".into())
        .spawn(move || {
            let st_prog = state.clone();
            let w_prog = weak.clone();
            let asset_name = release.asset_name.clone();
            let res = download_and_verify_update(&release, &updates_dir, &proxy, move |dl, total| {
                let pct = if total > 0 {
                    ((dl.saturating_mul(95)) / total).clamp(1, 95) as u8
                } else {
                    15
                };
                let st_inner = st_prog.clone();
                let w_inner = w_prog.clone();
                let name_inner = asset_name.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let (Ok(mut s), Some(win)) = (st_inner.lock(), w_inner.upgrade()) {
                        s.update.phase = if pct >= 95 {
                            UpdatePhase::Verifying
                        } else {
                            UpdatePhase::Downloading
                        };
                        s.update.progress_pct = pct;
                        let lbl = if s.update.phase == UpdatePhase::Verifying {
                            format!("SHA-256 проверка {name_inner}…")
                        } else {
                            format!("Загрузка {name_inner}: {pct}%")
                        };
                        s.update.status_text = lbl.clone();
                        let g = win.global::<AppUpdateState>();
                        g.set_phase(s.update.phase.as_str().into());
                        g.set_progress_pct(i32::from(pct));
                        g.set_status_text(lbl.into());
                    }
                });
            });

            let _ = slint::invoke_from_event_loop(move || match res {
                Ok(verified_path) => finish_apply_verified_update(
                    verified_path, &state, &weak, &capture, &recorder, &widget_handle,
                ),
                Err(err) => {
                    if let Ok(mut s) = state.lock() {
                        let msg = err.to_string();
                        s.update.install_in_flight = false;
                        s.update.phase = UpdatePhase::Error;
                        s.update.progress_pct = 0;
                        s.update.error_text = msg.clone();
                        s.update.status_text = "Ошибка загрузки или проверки SHA-256".into();
                        s.record_error(format!("[update] {msg}"));
                        s.set_toast(msg, None);
                    }
                    refresh(&state, &weak);
                }
            });
        });
}

pub(crate) fn finish_apply_verified_update(
    verified_path: PathBuf,
    state: &Arc<Mutex<AppState>>,
    weak: &Weak<MainWindow>,
    capture: &Rc<RefCell<AudioCaptureController>>,
    recorder: &Rc<RefCell<Option<StreamingRecorder>>>,
    widget_handle: &TasksWidgetHandle,
) {
    let prep = if let Ok(mut s) = state.lock() {
        s.update.phase = UpdatePhase::Applying;
        s.update.progress_pct = 98;
        s.update.verified_artifact = Some(verified_path.clone());
        s.update.status_text = "Резервная копия и установка обновления…".into();
        if let Some(w) = weak.upgrade() {
            w.invoke_capture_editor_view();
            crate::appearance_controller::capture_and_save_window_geometry(&w, &mut s);
            project_update_to_ui(&s, &w);
        }
        s.playback.stop();
        if s.is_recording {
            s.is_recording = false;
            s.recording_started_at = None;
            let _ = capture.borrow_mut().stop();
            if let Some(mut rec) = recorder.borrow_mut().take() {
                rec.cancel();
            }
        }
        s.persist_editor_memory();
        crate::widget_controller::capture_widget_geometry(&mut s);

        let paths = s.platform.paths().clone();
        let max_keep = usize::from(s.config.webdav.backup_retention_count);
        match create_vnbak_backup(
            s.store.as_ref(),
            &paths.backups_dir,
            &paths.config_path,
            s.vault_manager.meta_path(),
            s.vault_manager.vault(),
            max_keep,
        ) {
            Ok(b) => s.push_log(format!("[update] Бэкап перед обновлением: {}", b.file_name)),
            Err(err) => s.push_log(format!(
                "[update] Предупреждение: бэкап перед обновлением не создан ({err})"
            )),
        }
        let _ = save_json_atomic(&paths.config_path, &s.config);
        Some((
            paths.data_root.join("updates"),
            s.config.windows.autostart_enabled,
            s.config.windows.autostart_minimized,
            s.config.windows.autostart_method == AutostartMethod::Shortcut,
        ))
    } else {
        None
    };

    let Some((updates_dir, auto_en, auto_min, auto_lnk)) = prep else {
        return;
    };

    if !cfg!(target_os = "android") {
        *widget_handle.borrow_mut() = None;
        crate::table_window_controller::close_detached_table_window();
        shutdown_local_llm_server();
    }

    match apply_verified_update(&verified_path, &updates_dir, auto_en, auto_min, auto_lnk) {
        Ok(ApplyUpdateOutcome::RestartLaunched) => {
            let _ = slint::quit_event_loop();
            std::process::exit(0);
        }
        Ok(ApplyUpdateOutcome::PermissionRequired(msg)) => {
            if let Ok(mut s) = state.lock() {
                s.update.install_in_flight = false;
                s.update.phase = UpdatePhase::Available;
                s.update.progress_pct = 0;
                s.update.status_text = msg.clone();
                s.set_toast(msg, None);
                if let Some(w) = weak.upgrade() {
                    project_to_ui(&s, &w);
                }
            }
        }
        Ok(ApplyUpdateOutcome::HandedOffToSystemInstaller(msg)) => {
            if let Ok(mut s) = state.lock() {
                s.update.install_in_flight = false;
                s.update.phase = UpdatePhase::UpToDate;
                s.update.progress_pct = 100;
                s.update.verified_artifact = None;
                s.update.status_text = msg.clone();
                s.push_log(format!("[update] {msg}"));
                s.set_toast(msg, None);
                if let Some(w) = weak.upgrade() {
                    project_to_ui(&s, &w);
                }
            }
        }
        Err(err) => {
            if let Ok(mut s) = state.lock() {
                s.update.install_in_flight = false;
                s.update.phase = UpdatePhase::Error;
                s.update.progress_pct = 0;
                s.update.error_text = err.clone();
                s.update.status_text = "Ошибка установки обновления".into();
                s.record_error(format!("[update] {err}"));
                s.set_toast(err, None);
                if let Some(w) = weak.upgrade() {
                    project_to_ui(&s, &w);
                }
            }
        }
    }
}
