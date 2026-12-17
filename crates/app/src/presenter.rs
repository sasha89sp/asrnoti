use crate::presenter_editor::project_selected_editor;
use crate::presenter_lists::project_lists_and_palette;
use crate::state::AppState;
use chrono::{Local, TimeZone};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::rc::Rc;
use voicenote_core::{
    AutostartMethod, JoplinImportStrategy, Language, MobileStatusBarPos, NotificationDeliveryMode,
    OfflineSttMode, PasteMode, ThemeMode, UnlockMode,
};
use voicenote_infra::list_vnbak_backups;
use voicenote_ui::{
    AppPrefsState, BackupItem, I18n, I18nTables, I18nWidget, MainWindow, OfflineModelItem,
    TablesState, Theme, EMBEDDED_CHANGELOG,
};

pub fn project_to_ui(state: &AppState, ui: &MainWindow) {
    let en = state.config.language == Language::En;
    let caps = state.platform.capabilities();
    let theme = ui.global::<Theme>();
    theme.set_is_mobile(state.platform.is_mobile());
    theme.set_has_tray(caps.has_system_tray);
    theme.set_has_hotkeys(caps.has_global_hotkeys);
    theme.set_has_autostart(caps.has_autostart_options);
    theme.set_has_windows_ops(
        caps.has_system_tray || caps.has_active_window_paste || caps.has_auto_ducking,
    );
    theme.set_has_android_ops(
        caps.has_foreground_service || caps.has_widget_and_tile || caps.has_android_keystore,
    );
    ui.global::<I18n>().set_lang(if en { "en".into() } else { "ru".into() });
    ui.global::<I18nWidget>().set_en(en);
    ui.global::<I18nTables>().set_lang(if en { "en".into() } else { "ru".into() });
    ui.set_widget_open_on_startup(state.config.windows.tasks_widget.open_on_startup);
    ui.set_widget_placement_mode(state.config.windows.tasks_widget.placement.clone().into());
    ui.set_widget_opacity_pct(i32::from(voicenote_core::clamp_widget_opacity(
        state.config.windows.tasks_widget.opacity_pct,
    )));

    project_lists_and_palette(state, ui);
    project_selected_editor(state, ui);
    crate::presenter_extra::project_integrity_history_and_ai(state, ui);
    crate::local_llm_controller::project_local_llm_to_ui(state, ui);
    if matches!(state.active_scope, voicenote_core::ScopeFilter::Tables) || state.tables.detached_window_open {
        crate::table_presenter::project_tables_to_global(state, &ui.global::<TablesState>());
        crate::table_window_controller::sync_detached_if_open(state);
    }
    crate::ai_panel_controller::project_ai_panel_to_ui(state, ui);
    crate::coding_presenter::project_coding_to_ui(state, ui);
    let prefs = ui.global::<AppPrefsState>();
    prefs.set_show_tasks_in_all_notes(state.config.show_tasks_in_all_notes);
    prefs.set_show_tasks_in_notebooks(state.config.show_tasks_in_notebooks);
    prefs.set_revision_retention_days(i32::from(state.config.revision_retention_days));
    prefs.set_ai_studio_sidebar_captures_context(state.config.ai_studio_sidebar_captures_context);
    let gpu_pref = state.config.local_llm.gpu_backend;
    let models_dir_gpu = &state.platform.paths().models_dir;
    prefs.set_llm_gpu_backend(gpu_pref.as_key().into());
    prefs.set_llm_gpu_status_text(voicenote_infra::describe_installed_backend_badge(models_dir_gpu, gpu_pref).into());
    prefs.set_llm_gpu_needs_reinstall(voicenote_infra::needs_backend_reinstall(models_dir_gpu, gpu_pref));
    crate::bottleneck_monitor::project_diagnostics_state(state, ui);
    crate::prefs_controller::project_engine_badges_to_ui(state, ui);
    crate::display_prefs_controller::project_display_prefs_to_ui(state, ui);
    crate::update_controller::project_update_to_ui(state, ui);

    ui.set_is_recording(state.is_recording);
    ui.set_walk_mode(state.config.audio.walk_mode);
    ui.set_quick_mode(state.config.gemini.active_preset.clone().into());
    ui.set_toast_message(state.toast_message.clone().into());
    ui.set_toast_undoable(state.pending_undo.is_some());

    ui.set_sync_status_text(
        if en {
            format!("Synced · rev #{}", state.sync_rev)
        } else {
            format!("Синхронизировано · rev #{}", state.sync_rev)
        }
        .into(),
    );
    ui.set_mic_status_text(state.config.windows.selected_microphone.clone().into());
    ui.set_app_version(
        voicenote_core::current_version_display(env!("CARGO_PKG_VERSION")).into(),
    );
    ui.set_data_path_display(state.platform.display_data_path().into());
    ui.set_changelog_text(SharedString::from(EMBEDDED_CHANGELOG));
    ui.set_event_log_text(state.event_log.join("\n").into());
    ui.set_crash_log_text(state.crash_log_tail.clone().into());
    ui.set_diag_os_label(state.diagnostics.os_label.clone().into());
    ui.set_diag_ram_label(
        format!(
            "{:.1} {}",
            state.diagnostics.ram_mb,
            if en { "MB" } else { "МБ" }
        )
        .into(),
    );
    ui.set_diag_cpu_label(format!("{:.1}%", state.diagnostics.cpu_pct).into());
    ui.set_diag_uptime_label(format_uptime(state.diagnostics.uptime_secs, en).into());
    ui.set_diag_error_count(state.diagnostics.error_count as i32);
    ui.set_downgrade_warning(state.downgrade_warning.clone().into());
    ui.set_theme_mode(match state.config.theme {
        ThemeMode::Dark => "dark".into(),
        ThemeMode::Light => "light".into(),
        ThemeMode::System => "system".into(),
    });
    ui.set_use_os_accent(state.config.use_os_accent);
    ui.set_hotkey_status_text(state.hotkey_status.summary.clone().into());
    ui.set_hotkey_ok(state.hotkey_status.registered);
    ui.set_hotkey_primary(state.config.windows.hotkeys.primary.clone().into());
    ui.set_hotkey_secondary(state.config.windows.hotkeys.secondary_history.clone().into());
    ui.set_hotkey_paste_last(state.config.windows.hotkeys.paste_last.clone().into());
    ui.set_hotkey_cancel(state.config.windows.hotkeys.cancel.clone().into());
    ui.set_hotkey_push_to_talk(state.config.windows.hotkeys.primary_push_to_talk);
    ui.set_ui_language(if en { "en" } else { "ru" }.into());
    ui.set_config_rev(state.config.config_rev as i32);
    ui.set_mic_testing(state.mic_testing);
    if !state.mic_testing {
        ui.set_mic_test_pct(0);
        ui.set_mic_test_status_text(
            if en {
                "Click «Test level»"
            } else {
                "Нажмите «Проверка уровня»"
            }
            .into(),
        );
    }
    ui.set_urgent_todos_count(state.urgent_todos_count() as i32);
    ui.set_compact_list_mode(state.config.compact_list_mode);
    ui.set_voice_tasks_split(state.config.voice_tasks_as_separate_cards);
    ui.set_trash_originals_on_merge(state.config.trash_originals_on_merge);
    ui.set_notifications_enabled(
        state.config.notifications_enabled && state.config.notifications.enabled,
    );
    ui.set_notif_tasks(state.config.notifications.notify_tasks);
    ui.set_notif_transcription(state.config.notifications.notify_transcription_done);
    ui.set_notif_errors(state.config.notifications.notify_errors);
    ui.set_notif_delivery_mode(
        match state.config.notifications.delivery_mode {
            NotificationDeliveryMode::SystemOs => "system",
            NotificationDeliveryMode::Both => "both",
            NotificationDeliveryMode::Overlay => "overlay",
        }
        .into(),
    );
    ui.set_notif_sound(state.config.notifications.sound_enabled);
    ui.set_notif_duration_secs(i32::from(state.config.notifications.duration_secs));
    ui.set_notif_sticky_tasks(state.config.notifications.sticky_tasks);
    ui.set_data_dir_writable(state.diagnostics.data_dir_writable);
    ui.set_perm_mic_granted(state.android_permissions.record_audio_granted);
    ui.set_perm_notif_granted(state.android_permissions.notifications_granted);
    ui.set_perm_battery_ok(state.android_permissions.battery_unrestricted);

    ui.set_gemini_model(state.config.gemini.stt_model.clone().into());
    ui.set_gemini_summary_model(state.config.gemini.summary_model.clone().into());
    ui.set_proxy_url(state.config.gemini.proxy_url.clone().into());
    ui.set_custom_base_url(state.config.gemini.custom_base_url.clone().into());
    ui.set_custom_dictionary(state.config.gemini.custom_dictionary.clone().into());
    ui.set_compress_audio(state.config.gemini.compress_audio);
    ui.set_include_timestamps(state.config.gemini.include_timestamps);
    ui.set_smart_task_triggers_enabled(state.config.gemini.smart_voice_task_triggers_enabled);
    ui.set_smart_task_triggers(state.config.gemini.smart_voice_task_triggers.clone().into());
    ui.set_auto_stop_silence(state.config.audio.auto_stop_silence);
    ui.set_max_duration_mins(i32::from(state.config.audio.max_duration_minutes));
    ui.set_offline_stt_mode(offline_mode_key(state.config.audio.offline_mode).into());
    ui.set_stop_by_codeword(state.config.audio.stop_by_codeword);
    ui.set_stream_audio_chunks(state.config.audio.stream_chunks_to_disk);
    ui.set_gemini_test_status(state.gemini_test_status.clone().into());
    ui.set_gemini_key_state(state.gemini_key_state);
    let gemini_short = match state.gemini_key_state {
        2 => "Gemini: OK",
        3 => {
            if en {
                "Gemini: error"
            } else {
                "Gemini: ошибка"
            }
        }
        1 => {
            if en {
                "Gemini: checking…"
            } else {
                "Gemini: проверка…"
            }
        }
        _ if !state.gemini_api_key.trim().is_empty() => {
            if en {
                "Gemini: untested"
            } else {
                "Gemini: не проверен"
            }
        }
        _ => {
            if en {
                "Gemini: no key"
            } else {
                "Gemini: нет ключа"
            }
        }
    };
    ui.set_gemini_status_short(gemini_short.into());

    ui.set_webdav_url(state.config.webdav.endpoint_url.clone().into());
    ui.set_webdav_user(state.config.webdav.username.clone().into());
    ui.set_webdav_interval_mins(i32::from(state.config.webdav.interval_minutes));
    ui.set_auto_sync_triggers(state.config.webdav.auto_sync_triggers);
    ui.set_webdav_test_status(state.webdav_test_status.clone().into());
    ui.set_e2ee_enabled(state.config.webdav.e2ee_enabled);
    ui.set_vault_initialized(state.vault_manager.is_initialized());
    ui.set_unlock_mode(match state.config.webdav.unlock_mode {
        UnlockMode::StrictPassword => "strict".into(),
        UnlockMode::OsKeystore => "os".into(),
    });
    ui.set_os_unlock_available(
        state.config.webdav.unlock_mode == UnlockMode::OsKeystore
            && !state.vault_master_hex.is_empty(),
    );

    ui.set_joplin_import_strategy(joplin_strategy_key(state.config.joplin_import_strategy).into());
    ui.set_joplin_report_text(state.joplin_report_text.clone().into());
    ui.set_plain_md_export(state.config.plain_md_export_enabled);
    ui.set_win_minimize_tray(state.config.windows.minimize_to_tray_on_close);
    ui.set_win_autostart(state.config.windows.autostart_enabled);
    ui.set_win_autostart_method(match state.config.windows.autostart_method {
        AutostartMethod::Shortcut => "shortcut".into(),
        AutostartMethod::Registry => "registry".into(),
    });
    ui.set_backup_auto_upload(state.config.webdav.backup_auto_upload);
    ui.set_backup_interval_hours(i32::from(state.config.webdav.backup_interval_hours));
    ui.set_win_auto_ducking(state.config.windows.auto_ducking);
    ui.set_win_protect_clipboard(state.config.windows.protect_clipboard);
    ui.set_win_paste_active(matches!(
        state.config.windows.paste_mode,
        PasteMode::ClipboardCtrlV
    ));
    ui.set_show_mobile_bottom_nav(state.config.android.show_bottom_nav);
    ui.set_android_side_button(state.config.android.side_button_toggle);
    ui.set_android_wakelock_bt(state.config.android.wakelock_and_bt_mic);
    ui.set_android_widget_tile(state.config.android.widget_and_quick_tile);
    ui.set_android_proximity_guard(state.config.android.proximity_pocket_guard);
    ui.set_android_haptics(state.config.android.haptics_enabled);
    ui.set_mobile_statusbar_pos(
        match state.config.android.status_bar_pos {
            MobileStatusBarPos::Top => "top",
            MobileStatusBarPos::Bottom => "bottom",
            MobileStatusBarPos::Hidden => "hidden",
        }
        .into(),
    );

    ui.set_sidebar_mode(
        match state.config.windows.sidebar_mode {
            voicenote_core::SidebarMode::IconsOnly => "icons",
            voicenote_core::SidebarMode::Hidden => "hidden",
            voicenote_core::SidebarMode::Full => "full",
        }
        .into(),
    );
    ui.set_sidebar_width(state.config.windows.sidebar_width.clamp(175, 380) as i32);
    ui.set_notes_split_ratio(
        (f32::from(state.config.windows.notes_list_ratio_pct.clamp(22, 72))) / 100.0,
    );

    let backups: Vec<BackupItem> = list_vnbak_backups(&state.platform.paths().backups_dir)
        .into_iter()
        .map(|b| {
            let dt = Local
                .timestamp_millis_opt(b.created_at_ms)
                .single()
                .unwrap_or_else(Local::now);
            BackupItem {
                file_name: b.file_name.into(),
                size_label: format!("{} {}", (b.size_bytes / 1024).max(1), if en { "KB" } else { "КБ" }).into(),
                date_label: dt.format("%d.%m %H:%M").to_string().into(),
            }
        })
        .collect();
    ui.set_backups(ModelRc::from(Rc::new(VecModel::from(backups))));

    ui.set_model_download_error(state.model_download_error.clone().into());
    let raw_models = state.model_manager.list_models();
    let active_stt_id = voicenote_infra::resolve_active_offline_model_id(
        &raw_models,
        &state.config.audio.preferred_offline_model_id,
    );
    let models: Vec<OfflineModelItem> = raw_models
        .into_iter()
        .map(|m| {
            let active = state.model_download_progress.get(&m.id);
            let is_downloading = active.is_some();
            let live_pct = active.map(|(p, _)| *p).unwrap_or(m.download_progress_pct);
            let progress_label = active.map(|(_, lbl)| lbl.clone()).unwrap_or_default();
            let runtime_prog = state.runtime_download_progress.get(&m.id).copied();
            let size_label = if m.size_mb == 0 {
                if en { "Built-in" } else { "Встроен" }.to_string()
            } else if m.installed && m.installed_bytes > 0 {
                format!(
                    "{:.1} {}",
                    m.installed_bytes as f64 / (1024.0 * 1024.0),
                    if en { "MB on disk" } else { "МБ на диске" }
                )
            } else {
                format!("~{} {}", m.size_mb, if en { "MB" } else { "МБ" })
            };
            let runner_hint = if m.expected_binary.is_empty() {
                if cfg!(target_os = "android") {
                    if en {
                        "Android SpeechRecognizer (on-device)".to_string()
                    } else {
                        "Android SpeechRecognizer (встроен в ОС)".to_string()
                    }
                } else if en {
                    "Windows Speech Recognition (System.Speech)".to_string()
                } else {
                    "Windows Speech Recognition (System.Speech)".to_string()
                }
            } else if m.runner_installed {
                if en {
                    format!("Engine found: {}", m.expected_binary)
                } else {
                    format!("Движок найден: {}", m.expected_binary)
                }
            } else if m.id == "vosk-model-small-ru" {
                if en {
                    "Click «Download engine» to install via Python (pip install vosk)".to_string()
                } else {
                    "Нажмите «Скачать движок» для установки через Python (pip install vosk)".to_string()
                }
            } else if en {
                format!("Needs {} in UserData/models/bin/", m.expected_binary)
            } else {
                format!("Нужен {} в UserData/models/bin/", m.expected_binary)
            };
            let is_active = m.id == active_stt_id;
            OfflineModelItem {
                id: m.id.into(),
                display_name: m.display_name.into(),
                language_hint: m.language_hint.into(),
                size_label: size_label.into(),
                installed: m.installed,
                is_active,
                runner_ok: m.runner_installed,
                runner_hint: runner_hint.into(),
                is_downloading,
                progress_pct: i32::from(live_pct),
                progress_label: progress_label.into(),
                runtime_downloading: runtime_prog.is_some(),
                runtime_progress: i32::from(runtime_prog.unwrap_or(0)),
            }
        })
        .collect();
    ui.set_offline_models(ModelRc::from(Rc::new(VecModel::from(models))));
}

fn joplin_strategy_key(strategy: JoplinImportStrategy) -> &'static str {
    match strategy {
        JoplinImportStrategy::SkipExisting => "skip",
        JoplinImportStrategy::UpdateIfNewer => "update",
        JoplinImportStrategy::SeparateFolder => "folder",
    }
}

fn offline_mode_key(mode: OfflineSttMode) -> &'static str {
    match mode {
        OfflineSttMode::QueueOnly => "queue",
        OfflineSttMode::LocalEngine => "local",
        OfflineSttMode::Hybrid => "hybrid",
    }
}

fn format_uptime(secs: u64, en: bool) -> String {
    if secs < 60 {
        format!("{secs} {}", if en { "s" } else { "сек" })
    } else if secs < 3600 {
        format!("{} {} {} {}", secs / 60, if en { "m" } else { "мин" }, secs % 60, if en { "s" } else { "сек" })
    } else {
        format!("{} {} {} {}", secs / 3600, if en { "h" } else { "ч" }, (secs % 3600) / 60, if en { "m" } else { "мин" })
    }
}
