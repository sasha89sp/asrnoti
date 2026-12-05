use crate::audio_controller::trigger_daily_summary;
use crate::controller::refresh;
use crate::state::{AppState, PendingUndo};
use crate::vault_controller::trigger_webdav_sync;
use crate::workers::{spawn_gemini_test, spawn_model_download};
use slint::ComponentHandle;
use std::sync::{Arc, Mutex};
use voicenote_core::{HotkeyConfig, Language, OfflineSttMode, PasteMode, ScopeFilter};
use voicenote_infra::{save_json_atomic, validate_proxy_url, AudioCaptureController};
use voicenote_platform::{
    open_directory_in_shell, parse_hotkey_chord, save_dpapi_secrets, start_windows_hotkeys,
    sync_windows_autostart, StoredSecrets,
};
use voicenote_ui::MainWindow;

pub fn save_config_from_ui(state: &mut AppState, ui: &MainWindow) {
    let proxy = ui.get_proxy_url().to_string();
    if let Err(err) = validate_proxy_url(&proxy) {
        state.set_toast(err.to_string(), None);
        return;
    }
    state.gemini_api_key = ui.get_gemini_api_key().trim().to_string();
    state.webdav_password = ui.get_webdav_password().to_string();
    state.config.gemini.stt_model = ui.get_gemini_model().trim().to_string();
    state.config.gemini.summary_model = ui.get_gemini_summary_model().trim().to_string();
    state.config.gemini.proxy_url = proxy;
    state.config.gemini.custom_base_url = ui.get_custom_base_url().trim().to_string();
    state.config.gemini.custom_dictionary = ui.get_custom_dictionary().to_string();
    state.config.audio.stop_by_codeword = ui.get_stop_by_codeword();
    state.config.audio.stream_chunks_to_disk = ui.get_stream_audio_chunks();
    state.config.audio.offline_mode = match ui.get_offline_stt_mode().as_str() {
        "queue" => OfflineSttMode::QueueOnly,
        "local" => OfflineSttMode::LocalEngine,
        _ => OfflineSttMode::Hybrid,
    };
    state.config.webdav.endpoint_url = ui.get_webdav_url().to_string();
    state.config.webdav.username = ui.get_webdav_user().to_string();
    state.config.webdav.interval_minutes = ui.get_webdav_interval_mins().clamp(1, 240) as u16;
    state.config.webdav.e2ee_enabled = ui.get_e2ee_enabled();
    state.config.plain_md_export_enabled = ui.get_plain_md_export();
    state.config.windows.minimize_to_tray_on_close = ui.get_win_minimize_tray();
    state.config.windows.autostart_enabled = ui.get_win_autostart();
    state.config.windows.auto_ducking = ui.get_win_auto_ducking();
    state.config.windows.paste_mode = if ui.get_win_paste_active() {
        PasteMode::ClipboardCtrlV
    } else {
        PasteMode::DirectInput
    };
    state.config.windows.hotkeys.primary = ui.get_hotkey_primary().to_string();
    state.config.windows.hotkeys.secondary_history = ui.get_hotkey_secondary().to_string();
    state.config.windows.hotkeys.paste_last = ui.get_hotkey_paste_last().to_string();
    state.config.language = if ui.get_ui_language().as_str() == "en" {
        Language::En
    } else {
        Language::Ru
    };
    state.config.android.show_bottom_nav = ui.get_show_mobile_bottom_nav();

    let _ = sync_windows_autostart(
        state.config.windows.autostart_enabled,
        state.config.windows.autostart_minimized,
    );
    let secrets = StoredSecrets {
        gemini_api_key: state.gemini_api_key.clone(),
        webdav_password: state.webdav_password.clone(),
    };
    let _ = save_dpapi_secrets(&state.platform.paths().secrets_path, &secrets);

    match save_json_atomic(&state.platform.paths().config_path, &state.config) {
        Ok(()) => {
            state.push_log("Настройки сохранены атомарно (config.json + DPAPI)");
            state.set_toast("Настройки сохранены", None);
        }
        Err(err) => {
            state.push_log(format!("Ошибка сохранения настроек: {err}"));
            state.set_toast(format!("Ошибка сохранения: {err}"), None);
        }
    }
}

pub fn bind_settings_and_modals(ui: &MainWindow, state: &Arc<Mutex<AppState>>) {
    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_open_create_folder(move || {
        if let Some(w) = weak.upgrade() {
            w.set_folder_modal_editing(false);
            w.set_folder_modal_name("".into());
            w.set_folder_modal_open(true);
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_open_edit_folder(move |id, name| {
        if let Ok(mut s) = st.lock() {
            s.active_folder = Some(id.to_string());
        }
        if let Some(w) = weak.upgrade() {
            w.set_folder_modal_editing(true);
            w.set_folder_modal_name(name);
            w.set_folder_modal_open(true);
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_save_folder_modal(move |name| {
        let editing = weak.upgrade().map(|w| w.get_folder_modal_editing()).unwrap_or(false);
        if let Ok(mut s) = st.lock() {
            s.save_folder(name.to_string(), editing);
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_set_active_folder_default(move || {
        if let Ok(mut s) = st.lock() {
            s.set_active_folder_default();
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_delete_active_folder(move || {
        if let Ok(mut s) = st.lock() {
            s.delete_active_folder();
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_open_revisions(move || {
        if let Ok(mut s) = st.lock() {
            s.snapshot_selected_revision("manual_view");
        }
        if let Some(w) = weak.upgrade() {
            w.set_revisions_modal_open(true);
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_restore_revision(move |id| {
        if let Ok(mut s) = st.lock() {
            s.restore_revision(id.as_str());
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_open_cmd_palette(move || {
        if let Ok(mut s) = st.lock() {
            s.cmd_palette_query.clear();
        }
        if let Some(w) = weak.upgrade() {
            w.set_cmd_palette_query("".into());
            w.set_cmd_palette_open(true);
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_cmd_palette_query_changed(move |q| {
        if let Ok(mut s) = st.lock() {
            s.cmd_palette_query = q.to_string();
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_cmd_palette_execute(move |kind, id| {
        match kind.as_str() {
            "note" => {
                if let Ok(mut s) = st.lock() {
                    s.selected_note_id = Some(id.to_string());
                }
                if let Some(w) = weak.upgrade() {
                    w.set_in_settings(false);
                }
            }
            "folder" => {
                if let Ok(mut s) = st.lock() {
                    s.active_folder = Some(id.to_string());
                    s.active_scope = ScopeFilter::All;
                }
                if let Some(w) = weak.upgrade() {
                    w.set_in_settings(false);
                }
            }
            "cmd" => match id.as_str() {
                "new_note" => {
                    if let Ok(mut s) = st.lock() {
                        s.create_note(false, false);
                    }
                }
                "new_todo" => {
                    if let Ok(mut s) = st.lock() {
                        s.create_note(true, false);
                    }
                }
                "daily_summary" => {
                    trigger_daily_summary(&st, &weak);
                    return;
                }
                "open_settings" => {
                    if let Some(w) = weak.upgrade() {
                        w.set_in_settings(true);
                    }
                }
                "sync" => {
                    trigger_webdav_sync(&st, &weak);
                    return;
                }
                _ => {}
            },
            _ => {}
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_gemini_key_edited(move |val| {
        let trimmed = val.trim().to_string();
        if let Ok(mut s) = st.lock() {
            s.gemini_api_key = trimmed.clone();
            s.gemini_key_state = 0;
            if trimmed.is_empty() {
                s.gemini_test_status.clear();
            }
        }
        if let Some(w) = weak.upgrade() {
            w.set_gemini_key_state(0);
            w.set_gemini_status_short(if trimmed.is_empty() {
                "Gemini: нет ключа".into()
            } else {
                "Gemini: не проверен".into()
            });
        }
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_test_gemini_api(move || {
        if let Some(w) = weak.upgrade() {
            let (api_key, cfg) = if let Ok(mut s) = st.lock() {
                save_config_from_ui(&mut s, &w);
                s.gemini_key_state = 1;
                s.gemini_test_status = "Проверка соединения с Gemini API…".into();
                (s.gemini_api_key.clone(), s.config.gemini.clone())
            } else {
                return;
            };
            refresh(&st, &weak);
            spawn_gemini_test(api_key, cfg, st.clone(), weak.clone());
        }
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_set_offline_mode(move |m| {
        if let Ok(mut s) = st.lock() {
            s.config.audio.offline_mode = match m.as_str() {
                "queue" => OfflineSttMode::QueueOnly,
                "local" => OfflineSttMode::LocalEngine,
                _ => OfflineSttMode::Hybrid,
            };
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_set_language(move |lang| {
        if let Ok(mut s) = st.lock() {
            s.config.language = if lang.as_str() == "en" {
                Language::En
            } else {
                Language::Ru
            };
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
            let msg = if s.config.language == Language::En {
                "Interface language set to English"
            } else {
                "Язык интерфейса: Русский"
            };
            s.set_toast(msg, None);
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_cycle_microphone(move || {
        if let Ok(mut s) = st.lock() {
            let devices = AudioCaptureController::list_input_devices();
            if !devices.is_empty() {
                s.available_mics = devices;
            }
            if !s.available_mics.is_empty() {
                let idx = s
                    .available_mics
                    .iter()
                    .position(|d| d == &s.config.windows.selected_microphone)
                    .map(|i| (i + 1) % s.available_mics.len())
                    .unwrap_or(0);
                let chosen = s.available_mics[idx].clone();
                s.config.windows.selected_microphone = chosen.clone();
                let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
                s.set_toast(format!("Микрофон: {chosen}"), None);
            }
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_apply_hotkeys(move || {
        if let Some(w) = weak.upgrade() {
            if let Ok(mut s) = st.lock() {
                let p = w.get_hotkey_primary().to_string();
                let h = w.get_hotkey_secondary().to_string();
                let v = w.get_hotkey_paste_last().to_string();
                if parse_hotkey_chord(&p).is_none()
                    || parse_hotkey_chord(&h).is_none()
                    || parse_hotkey_chord(&v).is_none()
                {
                    s.set_toast(
                        "Неверный формат комбинации (пример: Ctrl + Alt + Space)",
                        None,
                    );
                } else {
                    s.config.windows.hotkeys.primary = p;
                    s.config.windows.hotkeys.secondary_history = h;
                    s.config.windows.hotkeys.paste_last = v;
                    let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
                    if !s.platform.is_mobile() {
                        s.hotkey_status = start_windows_hotkeys(&s.config.windows.hotkeys);
                    }
                    let summary = s.hotkey_status.summary.clone();
                    s.push_log(format!("Горячие клавиши обновлены: {summary}"));
                    s.set_toast(format!("Применено: {summary}"), None);
                }
            }
            refresh(&st, &weak);
        }
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_reset_hotkeys(move || {
        if let Ok(mut s) = st.lock() {
            s.config.windows.hotkeys = HotkeyConfig::default();
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
            if !s.platform.is_mobile() {
                s.hotkey_status = start_windows_hotkeys(&s.config.windows.hotkeys);
            }
            s.set_toast("Горячие клавиши сброшены по умолчанию", None);
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_open_data_dir(move || {
        if let Ok(mut s) = st.lock() {
            let root = s.platform.paths().data_root.clone();
            match open_directory_in_shell(&root) {
                Ok(()) => s.set_toast(format!("Открыта папка: {}", root.display()), None),
                Err(err) => s.set_toast(err, None),
            }
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_download_offline_model(move |id| {
        let task = if let Ok(mut s) = st.lock() {
            let id_str = id.to_string();
            if s.model_download_progress.contains_key(&id_str) {
                s.set_toast("Эта модель уже скачивается…", None);
                None
            } else if let Some(info) = s
                .model_manager
                .list_models()
                .into_iter()
                .find(|m| m.id == id_str)
            {
                if info.download_url.is_empty() {
                    s.set_toast("Системный движок уже встроен в ОС", None);
                    None
                } else {
                    s.model_download_progress.insert(id_str.clone(), 1);
                    s.push_log(format!("Запущена загрузка модели: {}", info.display_name));
                    s.set_toast(format!("Загрузка {}…", info.display_name), None);
                    Some((
                        id_str,
                        info.display_name,
                        info.download_url,
                        s.config.gemini.proxy_url.clone(),
                        s.platform.paths().models_dir.clone(),
                    ))
                }
            } else {
                None
            }
        } else {
            None
        };
        refresh(&st, &weak);
        if let Some((mid, name, url, proxy, models_dir)) = task {
            spawn_model_download(mid, name, url, proxy, models_dir, st.clone(), weak.clone());
        }
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_delete_offline_model(move |id| {
        if let Ok(mut s) = st.lock() {
            match s.model_manager.delete_model(id.as_str()) {
                Ok(()) => s.set_toast(format!("Модель {id} удалена"), None),
                Err(err) => s.set_toast(err.to_string(), None),
            }
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_save_settings(move || {
        if let Some(w) = weak.upgrade() {
            let auto_test = if let Ok(mut s) = st.lock() {
                save_config_from_ui(&mut s, &w);
                if !s.gemini_api_key.is_empty() && s.gemini_key_state != 2 {
                    s.gemini_key_state = 1;
                    s.gemini_test_status = "Настройки сохранены. Проверка ключа Gemini API…".into();
                    Some((s.gemini_api_key.clone(), s.config.gemini.clone()))
                } else {
                    if s.gemini_api_key.is_empty() {
                        s.gemini_key_state = 0;
                        s.gemini_test_status.clear();
                    }
                    None
                }
            } else {
                None
            };
            refresh(&st, &weak);
            if let Some((key, cfg)) = auto_test {
                spawn_gemini_test(key, cfg, st.clone(), weak.clone());
            }
        }
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_run_toast_undo(move || {
        if let Ok(mut s) = st.lock() {
            if let Some(PendingUndo::RestoreTrash(ids)) = s.pending_undo.take() {
                for mut n in s.store.list_notes() {
                    if ids.contains(&n.id) {
                        n.is_trashed = false;
                        n.trashed_at = None;
                        n.touch();
                        let _ = s.store.upsert_note(n);
                    }
                }
                s.set_toast("Действие отменено", None);
                s.push_log("Отменено перемещение заметок в корзину");
            }
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_dismiss_toast(move || {
        if let Ok(mut s) = st.lock() {
            s.toast_message.clear();
            s.pending_undo = None;
            s.toast_expires_at = None;
        }
        refresh(&st, &weak);
    });
}
