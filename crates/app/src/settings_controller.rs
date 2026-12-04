use crate::audio_controller::trigger_daily_summary;
use crate::controller::refresh;
use crate::state::{AppState, PendingUndo};
use crate::vault_controller::trigger_webdav_sync;
use crate::workers::spawn_gemini_test;
use slint::ComponentHandle;
use std::sync::{Arc, Mutex};
use voicenote_core::{OfflineSttMode, PasteMode, ScopeFilter};
use voicenote_infra::{save_json_atomic, validate_proxy_url};
use voicenote_platform::{save_dpapi_secrets, sync_windows_autostart, StoredSecrets};
use voicenote_ui::MainWindow;

pub fn save_config_from_ui(state: &mut AppState, ui: &MainWindow) {
    let proxy = ui.get_proxy_url().to_string();
    if let Err(err) = validate_proxy_url(&proxy) {
        state.set_toast(err.to_string(), None);
        return;
    }
    state.gemini_api_key = ui.get_gemini_api_key().to_string();
    state.webdav_password = ui.get_webdav_password().to_string();
    state.config.gemini.stt_model = ui.get_gemini_model().to_string();
    state.config.gemini.summary_model = ui.get_gemini_summary_model().to_string();
    state.config.gemini.proxy_url = proxy;
    state.config.gemini.custom_base_url = ui.get_custom_base_url().to_string();
    state.config.gemini.custom_dictionary = ui.get_custom_dictionary().to_string();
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
    ui.on_test_gemini_api(move || {
        if let Some(w) = weak.upgrade() {
            let (api_key, cfg) = if let Ok(mut s) = st.lock() {
                save_config_from_ui(&mut s, &w);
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
            if let Ok(mut s) = st.lock() {
                save_config_from_ui(&mut s, &w);
            }
            refresh(&st, &weak);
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
                s.toast_message = "Действие отменено".into();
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
        }
        refresh(&st, &weak);
    });
}
