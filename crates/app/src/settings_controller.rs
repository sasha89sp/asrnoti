use crate::controller::refresh;
use crate::model_download_workers::{spawn_model_download, spawn_runtime_binary_download};
use crate::state::AppState;
use crate::workers::spawn_gemini_test;
use slint::ComponentHandle;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use voicenote_core::{
    AutostartMethod, HotkeyConfig, Language, MobileStatusBarPos, NotificationDeliveryMode,
    OfflineSttMode, PasteMode,
};
use voicenote_infra::{save_json_atomic, validate_proxy_url, AudioCaptureController};
use voicenote_platform::{
    open_directory_in_shell, parse_hotkey_chord, show_os_notification_ex, start_windows_hotkeys,
    sync_windows_autostart,
};
use voicenote_ui::MainWindow;

pub fn save_config_from_ui(state: &mut AppState, ui: &MainWindow) {
    save_config_from_ui_inner(state, ui, true);
}

pub fn save_config_from_ui_silent(state: &mut AppState, ui: &MainWindow) {
    save_config_from_ui_inner(state, ui, false);
}

fn save_config_from_ui_inner(state: &mut AppState, ui: &MainWindow, show_toast: bool) {
    let proxy = ui.get_proxy_url().to_string();
    if let Err(err) = validate_proxy_url(&proxy) {
        state.set_toast(err.to_string(), None);
        return;
    }
    let prev_portable = state.config.to_portable_sync();
    state.gemini_api_key = ui.get_gemini_api_key().trim().to_string();
    state.webdav_password = ui.get_webdav_password().to_string();
    state.config.gemini.stt_model = ui.get_gemini_model().trim().to_string();
    state.config.gemini.summary_model = ui.get_gemini_summary_model().trim().to_string();
    state.config.gemini.proxy_url = proxy;
    state.config.gemini.custom_base_url = ui.get_custom_base_url().trim().to_string();
    state.config.gemini.custom_dictionary = ui.get_custom_dictionary().to_string();
    state.config.gemini.compress_audio = ui.get_compress_audio();
    state.config.gemini.include_timestamps = ui.get_include_timestamps();
    state.config.gemini.smart_voice_task_triggers_enabled = ui.get_smart_task_triggers_enabled();
    state.config.gemini.smart_voice_task_triggers = ui.get_smart_task_triggers().to_string();
    crate::local_llm_controller::save_local_llm_from_ui(state, ui);
    state.config.audio.auto_stop_silence = ui.get_auto_stop_silence();
    state.config.audio.max_duration_minutes = ui.get_max_duration_mins().clamp(1, 240) as u16;
    state.config.audio.stop_by_codeword = ui.get_stop_by_codeword();
    state.config.audio.stream_chunks_to_disk = ui.get_stream_audio_chunks();
    state.config.compact_list_mode = ui.get_compact_list_mode();
    state.config.voice_tasks_as_separate_cards = ui.get_voice_tasks_split();
    state.config.trash_originals_on_merge = ui.get_trash_originals_on_merge();
    let notif_enabled = ui.get_notifications_enabled();
    state.config.notifications_enabled = notif_enabled;
    state.config.notifications.enabled = notif_enabled;
    state.config.notifications.notify_tasks = ui.get_notif_tasks();
    state.config.notifications.notify_transcription_done = ui.get_notif_transcription();
    state.config.notifications.notify_errors = ui.get_notif_errors();
    state.config.notifications.delivery_mode = match ui.get_notif_delivery_mode().as_str() {
        "system" => NotificationDeliveryMode::SystemOs,
        "both" => NotificationDeliveryMode::Both,
        _ => NotificationDeliveryMode::Overlay,
    };
    state.config.notifications.sound_enabled = ui.get_notif_sound();
    state.config.notifications.duration_secs = ui.get_notif_duration_secs().clamp(3, 60) as u16;
    state.config.notifications.sticky_tasks = ui.get_notif_sticky_tasks();
    state.config.audio.offline_mode = match ui.get_offline_stt_mode().as_str() {
        "queue" => OfflineSttMode::QueueOnly,
        "local" => OfflineSttMode::LocalEngine,
        _ => OfflineSttMode::Hybrid,
    };
    state.config.webdav.endpoint_url = ui.get_webdav_url().to_string();
    state.config.webdav.username = ui.get_webdav_user().to_string();
    state.config.webdav.auto_sync_triggers = ui.get_auto_sync_triggers();
    state.config.webdav.interval_minutes = ui.get_webdav_interval_mins().clamp(1, 240) as u16;
    state.config.webdav.e2ee_enabled = ui.get_e2ee_enabled();
    state.config.webdav.backup_auto_upload = ui.get_backup_auto_upload();
    state.config.plain_md_export_enabled = ui.get_plain_md_export();
    state.config.windows.minimize_to_tray_on_close = ui.get_win_minimize_tray();
    state.config.windows.autostart_enabled = ui.get_win_autostart();
    state.config.windows.auto_ducking = ui.get_win_auto_ducking();
    state.config.windows.protect_clipboard = ui.get_win_protect_clipboard();
    state.config.windows.clipboard_dictation_auto_paste = ui.get_clipboard_dictation_auto_paste();
    state.config.windows.clipboard_history_retention_days = {
        let d = ui.get_clipboard_history_retention_days();
        if d <= 0 { 0 } else { (d as u32).max(7) }
    };
    state.config.windows.paste_mode = if ui.get_win_paste_active() {
        PasteMode::ClipboardCtrlV
    } else {
        PasteMode::DirectInput
    };
    state.config.windows.hotkeys.primary = ui.get_hotkey_primary().to_string();
    state.config.windows.hotkeys.primary_push_to_talk = ui.get_hotkey_push_to_talk();
    state.config.windows.hotkeys.secondary_history = ui.get_hotkey_secondary().to_string();
    state.config.windows.hotkeys.paste_last = ui.get_hotkey_paste_last().to_string();
    state.config.windows.hotkeys.cancel = ui.get_hotkey_cancel().to_string();
    state.config.windows.hotkeys.dictate_clipboard = ui.get_hotkey_dictate_clip().to_string();
    state.config.windows.hotkeys.dictate_clipboard_push_to_talk = ui.get_hotkey_clip_push_to_talk();
    state.config.language = if ui.get_ui_language().as_str() == "en" {
        Language::En
    } else {
        Language::Ru
    };
    state.config.android.show_bottom_nav = ui.get_show_mobile_bottom_nav();
    state.config.android.side_button_toggle = ui.get_android_side_button();
    state.config.android.wakelock_and_bt_mic = ui.get_android_wakelock_bt();
    state.config.android.widget_and_quick_tile = ui.get_android_widget_tile();
    state.config.android.proximity_pocket_guard = ui.get_android_proximity_guard();
    state.config.android.haptics_enabled = ui.get_android_haptics();
    state.config.android.status_bar_pos = match ui.get_mobile_statusbar_pos().as_str() {
        "bottom" => MobileStatusBarPos::Bottom,
        "hidden" => MobileStatusBarPos::Hidden,
        _ => MobileStatusBarPos::Top,
    };
    let _ = crate::update_controller::sync_repo_from_ui(state, ui, show_toast);
    if state.config.to_portable_sync() != prev_portable {
        state.config.bump_config_rev(&state.device_id);
    }

    let use_shortcut = state.config.windows.autostart_method == AutostartMethod::Shortcut;
    let _ = sync_windows_autostart(
        state.config.windows.autostart_enabled,
        state.config.windows.autostart_minimized,
        use_shortcut,
    );
    state.persist_secrets();

    match save_json_atomic(&state.platform.paths().config_path, &state.config) {
        Ok(()) => {
            state.settings_dirty_at = None;
            if show_toast {
                state.push_log("Настройки сохранены атомарно (config.json + DPAPI/Keystore)");
                state.set_toast("Настройки сохранены", None);
            }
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
    ui.on_gemini_key_edited(move |val| {
        let trimmed = val.trim().to_string();
        let en = st
            .lock()
            .map(|mut s| {
                s.gemini_api_key = trimmed.clone();
                s.gemini_key_state = 0;
                s.settings_dirty_at = Some(Instant::now());
                if trimmed.is_empty() {
                    s.gemini_test_status.clear();
                }
                s.config.language == Language::En
            })
            .unwrap_or(false);
        if let Some(w) = weak.upgrade() {
            w.set_gemini_key_state(0);
            let msg = match (trimmed.is_empty(), en) {
                (true, true) => "Gemini: no key",
                (true, false) => "Gemini: нет ключа",
                (false, true) => "Gemini: untested",
                (false, false) => "Gemini: не проверен",
            };
            w.set_gemini_status_short(msg.into());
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
            s.bump_config_rev();
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_set_max_duration_mins(move |mins| {
        if let Ok(mut s) = st.lock() {
            s.config.audio.max_duration_minutes = mins.clamp(1, 240) as u16;
            s.bump_config_rev();
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_set_language(move |lang| {
        if let Ok(mut s) = st.lock() {
            s.config.language = if lang.as_str() == "en" { Language::En } else { Language::Ru };
            s.bump_config_rev();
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
                let c = w.get_hotkey_cancel().to_string();
                let d = w.get_hotkey_dictate_clip().to_string();
                if parse_hotkey_chord(&p).is_none()
                    || parse_hotkey_chord(&h).is_none()
                    || parse_hotkey_chord(&v).is_none()
                    || (!c.trim().is_empty() && parse_hotkey_chord(&c).is_none())
                    || (!d.trim().is_empty() && parse_hotkey_chord(&d).is_none())
                {
                    s.set_toast("Неверный формат комбинации (пример: Ctrl + Alt + Space)", None);
                } else {
                    s.config.windows.hotkeys.primary = p;
                    s.config.windows.hotkeys.primary_push_to_talk = w.get_hotkey_push_to_talk();
                    s.config.windows.hotkeys.secondary_history = h;
                    s.config.windows.hotkeys.paste_last = v;
                    s.config.windows.hotkeys.cancel = c;
                    s.config.windows.hotkeys.dictate_clipboard = d;
                    s.config.windows.hotkeys.dictate_clipboard_push_to_talk =
                        w.get_hotkey_clip_push_to_talk();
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
            } else if let Some(info) = s.model_manager.list_models().into_iter().find(|m| m.id == id_str) {
                if info.download_url.is_empty() {
                    s.set_toast("Системный движок уже встроен в ОС", None);
                    None
                } else {
                    s.model_download_error.clear();
                    s.model_download_progress.insert(id_str.clone(), (1, "Подключение к серверу…".into()));
                    s.push_log(format!("Запущена загрузка модели: {}", info.display_name));
                    s.set_toast(format!("Загрузка {}…", info.display_name), None);
                    Some((id_str, info.display_name, info.download_url, info.size_mb, s.config.gemini.proxy_url.clone(), s.platform.paths().models_dir.clone()))
                }
            } else {
                None
            }
        } else {
            None
        };
        refresh(&st, &weak);
        if let Some((mid, name, url, size_mb, proxy, models_dir)) = task {
            spawn_model_download(mid, name, url, size_mb, proxy, models_dir, st.clone(), weak.clone());
        }
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_select_offline_model(move |id| {
        if let Ok(mut s) = st.lock() {
            let id_str = id.to_string();
            let en = s.config.language == Language::En;
            if let Some(info) = s.model_manager.list_models().into_iter().find(|m| m.id == id_str) {
                s.config.audio.preferred_offline_model_id = id_str.clone();
                s.bump_config_rev();
                let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
                let msg = if info.runner_installed {
                    if en { format!("Active offline STT: {}", info.display_name) } else { format!("Активный офлайн-STT: {}", info.display_name) }
                } else if en {
                    format!("Selected {} — click «Download engine» ({}) to run", info.display_name, info.expected_binary)
                } else {
                    format!("Выбрана {} — нажмите «Скачать движок» ({})", info.display_name, info.expected_binary)
                };
                s.push_log(msg.clone());
                s.set_toast(msg, None);
            }
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_delete_offline_model(move |id| {
        if let Ok(mut s) = st.lock() {
            s.model_download_error.clear();
            let id_str = id.to_string();
            match s.model_manager.delete_model(&id_str) {
                Ok(()) => {
                    if s.config.audio.preferred_offline_model_id == id_str {
                        s.config.audio.preferred_offline_model_id.clear();
                        s.bump_config_rev();
                        let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
                    }
                    s.set_toast(format!("Модель {id_str} удалена"), None);
                }
                Err(err) => s.set_toast(err.to_string(), None),
            }
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_download_offline_runtime(move |id| {
        let task = if let Ok(mut s) = st.lock() {
            let id_str = id.to_string();
            if s.runtime_download_progress.contains_key(&id_str) {
                s.set_toast("Установка движка уже выполняется…", None);
                None
            } else {
                s.model_download_error.clear();
                s.runtime_download_progress.insert(id_str.clone(), 1);
                s.push_log(format!("Запущена установка .exe движка для {id_str}"));
                s.set_toast("Поиск и загрузка движка (.exe)…", None);
                Some((
                    id_str,
                    s.config.gemini.proxy_url.clone(),
                    s.platform.paths().models_dir.clone(),
                ))
            }
        } else {
            None
        };
        refresh(&st, &weak);
        if let Some((mid, proxy, models_dir)) = task {
            spawn_runtime_binary_download(mid, proxy, models_dir, st.clone(), weak.clone());
        }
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
    ui.on_schedule_settings_autosave(move || {
        if let Ok(mut s) = st.lock() {
            s.settings_dirty_at = Some(Instant::now());
        }
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_flush_settings_autosave(move || {
        if let Some(w) = weak.upgrade() {
            if let Ok(mut s) = st.lock() {
                save_config_from_ui_silent(&mut s, &w);
                w.set_config_rev(s.config.config_rev as i32);
            }
        }
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_test_notification(move || {
        if let Some(w) = weak.upgrade() {
            let payload = if let Ok(mut s) = st.lock() {
                save_config_from_ui_silent(&mut s, &w);
                let en = s.config.language == Language::En;
                let opts = s.notification_options(true);
                let title = if en { "AsrQ · Test reminder" } else { "AsrQ · Тестовое уведомление" };
                let body = if en { "Always-on-top alert works over all windows." } else { "Уведомление поверх всех окон работает корректно." };
                Some((title.to_string(), body.to_string(), opts))
            } else {
                None
            };
            if let Some((title, body, opts)) = payload {
                show_os_notification_ex(&title, &body, "", false, &opts);
            }
        }
    });
}
