use crate::controller::refresh;
use crate::presenter::project_to_ui;
use crate::state::AppState;
use crate::update_controller::{
    close_tasks_widget_on_ui_thread, project_update_to_ui, stop_active_capture_on_ui_thread,
};
use slint::{ComponentHandle, Weak};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use voicenote_core::{
    current_version_display, AutostartMethod, CurrentBuildInfo, Language, LatestReleaseInfo,
    UpdateCheckOutcome, UpdatePhase, UpdatePlatform,
};
use voicenote_infra::{
    check_latest_github_release, create_vnbak_backup, download_and_verify_update, save_json_atomic,
    shutdown_local_llm_server, SqliteNoteStore, UpdateError,
};
use voicenote_platform::{
    append_update_log, apply_verified_update, shutdown_windows_tray, start_windows_tray,
    ApplyUpdateOutcome,
};
use voicenote_ui::{AppUpdateState, MainWindow};

pub(crate) fn spawn_check_release(
    repo: String,
    build: CurrentBuildInfo,
    include_prereleases: bool,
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
                &build,
                include_prereleases,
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
                            let dev_tag = if info.is_prerelease { " (dev)" } else { "" };
                            s.update.phase = UpdatePhase::Available;
                            s.update.error_text.clear();
                            s.update.verified_artifact = None;
                            s.update.latest_release = Some(info);
                            s.update.status_text = if en {
                                format!("Update available: {ver}{dev_tag}")
                            } else {
                                format!("Доступно обновление: {ver}{dev_tag}")
                            };
                            s.push_log(format!("[update] Доступно обновление AsrQ {ver}{dev_tag}"));
                            s.set_toast(
                                if en {
                                    format!("AsrQ {ver} is available")
                                } else {
                                    format!("Доступно обновление AsrQ {ver}")
                                },
                                None,
                            );
                        }
                        Ok(UpdateCheckOutcome::UpToDate { latest_version, .. }) => {
                            let cur_disp = current_version_display(env!("CARGO_PKG_VERSION"));
                            s.update.phase = UpdatePhase::UpToDate;
                            s.update.error_text.clear();
                            s.update.latest_release = None;
                            s.update.verified_artifact = None;
                            s.update.status_text = if en {
                                format!("AsrQ {cur_disp} is up to date")
                            } else {
                                format!("Установлена актуальная версия {cur_disp}")
                            };
                            if !silent {
                                s.set_toast(
                                    if en {
                                        format!("Up to date (latest {latest_version})")
                                    } else {
                                        format!("Обновлений нет (актуальная {latest_version})")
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

pub(crate) fn spawn_download_and_apply(
    release: LatestReleaseInfo,
    updates_dir: PathBuf,
    proxy: String,
    cancel_flag: Arc<AtomicBool>,
    state: Arc<Mutex<AppState>>,
    weak: Weak<MainWindow>,
) {
    let _ = std::thread::Builder::new()
        .name("asrq-update-dl".into())
        .spawn(move || {
            let st_prog = state.clone();
            let w_prog = weak.clone();
            let asset_name = release.asset_name.clone();
            let cancel_prog = cancel_flag.clone();
            let res = download_and_verify_update(
                &release,
                &updates_dir,
                &proxy,
                &cancel_flag,
                move |dl, total| {
                    if cancel_prog.load(Ordering::Relaxed) {
                        return;
                    }
                    let is_finished_dl = total > 0 && dl >= total;
                    let pct = if is_finished_dl {
                        96
                    } else if total > 0 {
                        ((dl.saturating_mul(94)) / total).clamp(1, 94) as u8
                    } else {
                        15
                    };
                    let st_inner = st_prog.clone();
                    let w_inner = w_prog.clone();
                    let name_inner = asset_name.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let (Ok(mut s), Some(win)) = (st_inner.lock(), w_inner.upgrade()) {
                            s.update.phase = if is_finished_dl {
                                UpdatePhase::Verifying
                            } else {
                                UpdatePhase::Downloading
                            };
                            s.update.progress_pct = pct;
                            let lbl = if is_finished_dl {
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
                },
            );

            let _ = slint::invoke_from_event_loop(move || match res {
                Ok(verified_path) => finish_apply_verified_update(verified_path, &state, &weak),
                Err(UpdateError::Cancelled) => {
                    if let Ok(mut s) = state.lock() {
                        let en = s.config.language == Language::En;
                        s.update.install_in_flight = false;
                        s.update.cancel_flag = None;
                        s.update.progress_pct = 0;
                        s.update.error_text.clear();
                        s.update.phase = if s.update.latest_release.is_some() {
                            UpdatePhase::Available
                        } else {
                            UpdatePhase::Idle
                        };
                        s.update.status_text = if en {
                            "Download cancelled"
                        } else {
                            "Загрузка обновления отменена"
                        }
                        .into();
                        let msg = s.update.status_text.clone();
                        s.set_toast(msg, None);
                    }
                    refresh(&state, &weak);
                }
                Err(err) => {
                    if let Ok(mut s) = state.lock() {
                        let msg = err.to_string();
                        s.update.install_in_flight = false;
                        s.update.cancel_flag = None;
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
) {
    // Must run outside `state.lock()`: `capture-editor-view` synchronously invokes
    // `begin-md-selection-capture` / `save-editor-view-state`, both of which lock `AppState`.
    if let Some(w) = weak.upgrade() {
        w.invoke_capture_editor_view();
    }

    let mut need_stop_capture = false;
    let ok_ui_prep = if let Ok(mut s) = state.lock() {
        s.update.cancel_flag = None;
        s.update.phase = UpdatePhase::Applying;
        s.update.progress_pct = 98;
        s.update.verified_artifact = Some(verified_path.clone());
        s.update.status_text = "Резервная копия и установка обновления…".into();
        if let Some(w) = weak.upgrade() {
            crate::appearance_controller::capture_and_save_window_geometry(&w, &mut s);
            project_update_to_ui(&s, &w);
        }
        s.playback.stop();
        if s.is_recording {
            s.is_recording = false;
            s.recording_started_at = None;
            need_stop_capture = true;
        }
        s.persist_editor_memory();
        crate::widget_controller::capture_widget_geometry(&mut s);
        true
    } else {
        false
    };
    if !ok_ui_prep {
        return;
    }

    if need_stop_capture {
        stop_active_capture_on_ui_thread();
    }

    if !cfg!(target_os = "android") {
        close_tasks_widget_on_ui_thread();
        crate::table_window_controller::close_detached_table_window();
    }

    let st_bg = state.clone();
    let w_bg = weak.clone();
    let _ = std::thread::Builder::new()
        .name("asrq-update-apply".into())
        .spawn(move || {
            let prep = if let Ok(mut s) = st_bg.lock() {
                let paths = s.platform.paths().clone();
                let max_keep = usize::from(s.config.webdav.backup_retention_count);
                let vault_arc = s.vault_manager.vault_arc();
                let vault_meta_path = s.vault_manager.meta_path().to_path_buf();
                let sqlcipher_key_hex = s.sqlcipher_key_hex.clone();
                let _ = save_json_atomic(&paths.config_path, &s.config);
                let _ = s.store.checkpoint_and_flush();
                if !cfg!(target_os = "android") {
                    if let Ok(mem) = SqliteNoteStore::open_in_memory() {
                        s.store = Box::new(mem);
                    }
                }
                let rel_id = s
                    .update
                    .latest_release
                    .as_ref()
                    .map(|r| r.release_identity.clone())
                    .unwrap_or_default();
                let mut cfg_after = s.config.clone();
                if !rel_id.is_empty() {
                    cfg_after.last_installed_update_id = rel_id.clone();
                }
                Some((
                    paths,
                    max_keep,
                    vault_arc,
                    vault_meta_path,
                    sqlcipher_key_hex,
                    s.config.windows.autostart_enabled,
                    s.config.windows.autostart_minimized,
                    s.config.windows.autostart_method == AutostartMethod::Shortcut,
                    cfg_after,
                    rel_id,
                ))
            } else {
                None
            };

            let Some((
                paths, max_keep, vault_arc, vault_meta_path, sqlcipher_key_hex,
                auto_en, auto_min, auto_lnk, cfg_after, rel_id,
            )) = prep else {
                return;
            };

            append_update_log(&paths.data_root, "Подготовка к установке: создаём резервную копию вне блокировки UI");
            if !cfg!(target_os = "android") {
                let db_path = paths.db_dir.join("voicenote.db");
                match SqliteNoteStore::open_with_retry(&db_path, Some(&sqlcipher_key_hex), 4) {
                    Ok(tmp_store) => {
                        match create_vnbak_backup(
                            &tmp_store,
                            &paths.backups_dir,
                            &paths.config_path,
                            &vault_meta_path,
                            vault_arc.as_deref(),
                            max_keep,
                        ) {
                            Ok(b) => append_update_log(&paths.data_root, &format!("Бэкап создан: {}", b.file_name)),
                            Err(err) => append_update_log(&paths.data_root, &format!("Ошибка бэкапа (продолжаем): {err}")),
                        }
                        drop(tmp_store);
                    }
                    Err(err) => append_update_log(&paths.data_root, &format!("Не удалось открыть БД для бэкапа: {err}")),
                }
                shutdown_local_llm_server();
                shutdown_windows_tray();
            }

            let updates_dir = paths.data_root.join("updates");
            let apply_res =
                apply_verified_update(&verified_path, &updates_dir, auto_en, auto_min, auto_lnk);

            if matches!(apply_res, Ok(ApplyUpdateOutcome::RestartLaunched)) {
                if !rel_id.is_empty() {
                    let _ = save_json_atomic(&paths.config_path, &cfg_after);
                }
                append_update_log(&paths.data_root, "Запрашиваем завершение UI-цикла и выход старого процесса");
                let _ = slint::invoke_from_event_loop(|| {
                    let _ = slint::quit_event_loop();
                });
                for _ in 0..75 {
                    if crate::is_event_loop_exited() {
                        std::thread::sleep(std::time::Duration::from_millis(120));
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                std::process::exit(0);
            }

            if !cfg!(target_os = "android") {
                let _ = start_windows_tray();
            }

            let cfg_path = paths.config_path;
            let _ = slint::invoke_from_event_loop(move || {
                match apply_res {
                    Ok(ApplyUpdateOutcome::RestartLaunched) => {}
                    Ok(ApplyUpdateOutcome::PermissionRequired(msg)) => {
                        if let Ok(mut s) = st_bg.lock() {
                            if !cfg!(target_os = "android") { s.reopen_store(); }
                            s.update.install_in_flight = false;
                            s.update.phase = UpdatePhase::Available;
                            s.update.progress_pct = 0;
                            s.update.status_text = msg.clone();
                            s.set_toast(msg, None);
                            if let Some(w) = w_bg.upgrade() { project_to_ui(&s, &w); }
                        }
                    }
                    Ok(ApplyUpdateOutcome::HandedOffToSystemInstaller(msg)) => {
                        let _ = save_json_atomic(&cfg_path, &cfg_after);
                        if let Ok(mut s) = st_bg.lock() {
                            if !cfg!(target_os = "android") { s.reopen_store(); }
                            if !rel_id.is_empty() {
                                s.config.last_installed_update_id = rel_id;
                            }
                            s.update.install_in_flight = false;
                            s.update.phase = UpdatePhase::UpToDate;
                            s.update.progress_pct = 100;
                            s.update.verified_artifact = None;
                            s.update.status_text = msg.clone();
                            s.push_log(format!("[update] {msg}"));
                            s.set_toast(msg, None);
                            if let Some(w) = w_bg.upgrade() { project_to_ui(&s, &w); }
                        }
                    }
                    Err(err) => {
                        if let Ok(mut s) = st_bg.lock() {
                            if !cfg!(target_os = "android") { s.reopen_store(); }
                            s.update.install_in_flight = false;
                            s.update.phase = UpdatePhase::Error;
                            s.update.progress_pct = 0;
                            s.update.error_text = err.clone();
                            s.update.status_text = "Ошибка установки обновления".into();
                            s.record_error(format!("[update] {err}"));
                            s.set_toast(err, None);
                            if let Some(w) = w_bg.upgrade() { project_to_ui(&s, &w); }
                        }
                    }
                }
            });
        });
}
