use crate::state::AppState;
use chrono::{Local, TimeZone};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::collections::{BTreeMap, HashSet};
use std::rc::Rc;
use voicenote_core::{
    compute_stats, extract_internal_links, extract_toc, filter_and_sort_notes, AutostartMethod,
    JoplinImportStrategy, Language, MarkupLanguage, MobileStatusBarPos, Note, NoteVariant,
    Notebook, OfflineSttMode, ScopeFilter, SortOrder, SttStatus, SyncState, ThemeMode,
};
use voicenote_infra::list_vnbak_backups;
use voicenote_ui::{
    BackupItem, CmdPaletteItem, ConflictItem, FolderItem, I18n, InternalLinkItem, MainWindow,
    NoteCardItem, OfflineModelItem, ResourceItem, RevisionItem, TagItem, Theme, TocItem,
    EMBEDDED_CHANGELOG,
};

pub fn project_to_ui(state: &AppState, ui: &MainWindow) {
    let en = state.config.language == Language::En;
    let caps = state.platform.capabilities();
    let theme = ui.global::<Theme>();
    theme.set_is_mobile(state.platform.is_mobile());
    theme.set_has_tray(caps.has_system_tray);
    theme.set_has_hotkeys(caps.has_global_hotkeys);
    theme.set_has_autostart(caps.has_autostart_options);
    theme.set_has_windows_ops(caps.has_system_tray || caps.has_active_window_paste || caps.has_auto_ducking);
    theme.set_has_android_ops(caps.has_foreground_service || caps.has_widget_and_tile || caps.has_android_keystore);
    ui.global::<I18n>().set_lang(if en { "en".into() } else { "ru".into() });

    let notebooks = state.store.list_notebooks();
    let all_notes = state.store.list_notes();
    let active_notes: Vec<&Note> = all_notes.iter().filter(|n| !n.is_trashed).collect();

    let folder_items: Vec<FolderItem> = notebooks
        .iter()
        .map(|f| {
            let child_ids: Vec<&str> = notebooks
                .iter()
                .filter(|c| c.parent_id.as_deref() == Some(f.id.as_str()))
                .map(|c| c.id.as_str())
                .collect();
            let count = active_notes
                .iter()
                .filter(|n| n.folder_id == f.id || child_ids.iter().any(|cid| *cid == n.folder_id))
                .count() as i32;
            FolderItem {
                id: f.id.clone().into(),
                name: f.title.clone().into(),
                is_nested: f.parent_id.is_some(),
                is_default_voice: f.is_default_voice,
                note_count: count,
                is_active: state.active_folder.as_deref() == Some(f.id.as_str()),
            }
        })
        .collect();
    ui.set_folders(ModelRc::from(Rc::new(VecModel::from(folder_items))));

    let mut tag_counts: BTreeMap<String, i32> = BTreeMap::new();
    for note in &active_notes {
        for tag in &note.tags {
            *tag_counts.entry(tag.clone()).or_default() += 1;
        }
    }
    let tag_items: Vec<TagItem> = tag_counts
        .into_iter()
        .map(|(name, count)| TagItem {
            is_active: state.active_tag.as_deref() == Some(name.as_str()),
            name: name.into(),
            count,
        })
        .collect();
    ui.set_tags(ModelRc::from(Rc::new(VecModel::from(tag_items))));

    // Use SQLite FTS5 when searching, then apply scope/folder/tag/sort rules.
    let fts_ids: Option<HashSet<String>> = if state.search_query.trim().is_empty() {
        None
    } else {
        state
            .store
            .fts5_search(&state.search_query)
            .ok()
            .map(|hits| hits.into_iter().map(|h| h.note_id).collect())
    };
    let search_fallback = if fts_ids.is_some() {
        ""
    } else {
        state.search_query.as_str()
    };
    let filtered: Vec<&Note> = filter_and_sort_notes(
        &all_notes,
        &notebooks,
        state.active_scope,
        state.active_folder.as_deref(),
        state.active_tag.as_deref(),
        search_fallback,
        state.sort_order,
    )
    .into_iter()
    .filter(|n| match &fts_ids {
        Some(ids) => ids.contains(&n.id),
        None => true,
    })
    .collect();

    let today_date = Local::now().date_naive();
    let mut prev_day_label = String::new();
    let note_cards: Vec<NoteCardItem> = filtered
        .iter()
        .map(|n| {
            let dt = Local
                .timestamp_millis_opt(n.user_updated_time)
                .single()
                .unwrap_or_else(Local::now);
            let note_date = dt.date_naive();
            let day_label = if note_date == today_date {
                if en { "Today" } else { "Сегодня" }.to_string()
            } else if today_date.signed_duration_since(note_date).num_days() == 1 {
                if en { "Yesterday" } else { "Вчера" }.to_string()
            } else {
                dt.format("%d.%m.%Y").to_string()
            };
            let show_day_header = day_label != prev_day_label;
            prev_day_label = day_label.clone();

            let (status_badge, status_is_queue) = match n.stt_status {
                SttStatus::Queued | SttStatus::Processing => (if en { "STT Queue" } else { "Очередь STT" }.into(), true),
                SttStatus::OfflineDraft => (if en { "Offline" } else { "Офлайн" }.into(), true),
                SttStatus::Ready => match n.sync_state {
                    SyncState::PendingUpload => (if en { "Pending" } else { "Не синхр." }.into(), false),
                    _ => (String::new(), false),
                },
            };
            let audio_label = if n.audio_duration_secs > 0 {
                format!(
                    "{:02}:{:02}",
                    n.audio_duration_secs / 60,
                    n.audio_duration_secs % 60
                )
            } else {
                String::new()
            };
            NoteCardItem {
                id: n.id.clone().into(),
                title: n.title.clone().into(),
                preview: n.preview_text().into(),
                day_label: day_label.into(),
                show_day_header,
                time_label: dt.format("%H:%M").to_string().into(),
                is_starred: n.is_starred,
                is_todo: n.is_todo,
                is_done: n.todo_completed.is_some(),
                is_selected: state.selected_note_id.as_deref() == Some(n.id.as_str()),
                is_checked: state.checked_ids.contains(&n.id),
                is_conflict: n.is_conflict,
                status_badge: status_badge.into(),
                status_is_queue,
                audio_label: audio_label.into(),
            }
        })
        .collect();
    ui.set_notes(ModelRc::from(Rc::new(VecModel::from(note_cards))));

    let conflict_items: Vec<ConflictItem> = state
        .pending_conflicts
        .iter()
        .map(|c| ConflictItem {
            note_id: c.local.id.clone().into(),
            title: c.local.title.clone().into(),
            local_rev: format!("rev #{} · seq #{}", c.local.rev, c.local.seq).into(),
            remote_rev: format!("rev #{} · seq #{}", c.remote.rev, c.remote.seq).into(),
            local_preview: c.local.body_smart.chars().take(240).collect::<String>().into(),
            remote_preview: c.remote.body_smart.chars().take(240).collect::<String>().into(),
        })
        .collect();
    let conflicts_count = conflict_items.len().max(
        all_notes
            .iter()
            .filter(|n| !n.is_trashed && n.is_conflict)
            .count(),
    ) as i32;
    ui.set_conflicts(ModelRc::from(Rc::new(VecModel::from(conflict_items))));
    ui.set_conflict_count(conflicts_count);
    ui.set_checked_count(state.checked_ids.len() as i32);
    ui.set_interrupted_sessions_count(state.interrupted_sessions.len() as i32);
    ui.set_active_scope(scope_to_key(state.active_scope).into());
    ui.set_active_scope_label(resolve_scope_label(state, &notebooks).into());
    ui.set_active_tag_label(state.active_tag.clone().unwrap_or_default().into());
    ui.set_sort_mode(sort_to_key(state.sort_order).into());
    ui.set_is_recording(state.is_recording);
    ui.set_toast_message(state.toast_message.clone().into());
    ui.set_toast_undoable(state.pending_undo.is_some());

    if let Some(note) = state.selected_note() {
        let body = match state.note_variant {
            NoteVariant::Smart => &note.body_smart,
            NoteVariant::Verbatim => &note.body_verbatim,
        };
        let stats = compute_stats(body);
        let toc: Vec<TocItem> = extract_toc(body)
            .into_iter()
            .map(|h| TocItem {
                title: h.title.into(),
                level: i32::from(h.level),
            })
            .collect();
        ui.set_toc_items(ModelRc::from(Rc::new(VecModel::from(toc))));

        let revs: Vec<RevisionItem> = state
            .store
            .list_revisions(&note.id)
            .into_iter()
            .map(|r| {
                let dt = Local
                    .timestamp_millis_opt(r.created_at)
                    .single()
                    .unwrap_or_else(Local::now);
                RevisionItem {
                    id: r.id.into(),
                    title: r.title.into(),
                    time_label: dt.format("%d.%m %H:%M").to_string().into(),
                    origin: r.origin.into(),
                    preview: r.body.lines().next().unwrap_or("").to_string().into(),
                }
            })
            .collect();
        ui.set_revisions(ModelRc::from(Rc::new(VecModel::from(revs))));

        let resources: Vec<ResourceItem> = note
            .resources
            .iter()
            .map(|r| ResourceItem {
                id: r.id.clone().into(),
                filename: r.filename.clone().into(),
                mime: r.mime.clone().into(),
                size_label: format!("{} {}", (r.size_bytes / 1024).max(1), if en { "KB" } else { "КБ" }).into(),
            })
            .collect();
        ui.set_resources(ModelRc::from(Rc::new(VecModel::from(resources))));

        let links: Vec<InternalLinkItem> = extract_internal_links(body)
            .into_iter()
            .filter_map(|(_link_label, target_id)| {
                all_notes
                    .iter()
                    .find(|n| n.id == target_id)
                    .map(|target| InternalLinkItem {
                        target_id: target.id.clone().into(),
                        label: target.title.clone().into(),
                    })
            })
            .collect();
        ui.set_internal_links(ModelRc::from(Rc::new(VecModel::from(links))));

        ui.set_selected_title(note.title.clone().into());
        ui.set_selected_body(body.clone().into());
        ui.set_selected_starred(note.is_starred);
        ui.set_selected_is_todo(note.is_todo);
        ui.set_selected_is_trashed(note.is_trashed);
        ui.set_selected_is_html(note.markup_language == MarkupLanguage::Html);
        ui.set_selected_is_conflict(note.is_conflict);
        ui.set_selected_has_audio(note.audio_duration_secs > 0 || note.audio_blob_id.is_some());
        ui.set_is_audio_playing(state.playback.is_playing());
        ui.set_audio_play_progress(state.playback.progress_fraction());
        ui.set_selected_has_summary_sources(!note.source_note_ids.is_empty());
        ui.set_selected_summary_source_count(note.source_note_ids.len() as i32);
        ui.set_word_char_stats(if en {
            format!("{} words · {} chars", stats.words, stats.chars)
        } else {
            format!("{} слов · {} симв.", stats.words, stats.chars)
        }.into());
        ui.set_audio_duration_label(format!("{}: {:02}:{:02}", if en { "Audio" } else { "Аудио" }, note.audio_duration_secs / 60, note.audio_duration_secs % 60).into());
    }
    ui.set_autosave_label(if en { "Saved" } else { "Сохранено" }.into());

    let cmd_q = state.cmd_palette_query.trim().to_lowercase();
    let mut cmd_items = vec![
        CmdPaletteItem { id: "new_note".into(), kind: "cmd".into(), label: if en { "New Note" } else { "Создать новую заметку" }.into(), hint: if en { "Cmd" } else { "Команда" }.into() },
        CmdPaletteItem { id: "new_todo".into(), kind: "cmd".into(), label: if en { "New To-Do Task" } else { "Создать новую задачу (To-Do)" }.into(), hint: if en { "Cmd" } else { "Команда" }.into() },
        CmdPaletteItem { id: "daily_summary".into(), kind: "cmd".into(), label: if en { "Generate Daily Summary (Gemini)" } else { "Сформировать Итоги дня (Gemini)" }.into(), hint: "AI".into() },
        CmdPaletteItem { id: "open_settings".into(), kind: "cmd".into(), label: if en { "Open Settings" } else { "Открыть Настройки" }.into(), hint: if en { "View" } else { "Экран" }.into() },
        CmdPaletteItem { id: "sync".into(), kind: "cmd".into(), label: if en { "Run WebDAV Sync" } else { "Запустить синхронизацию WebDAV" }.into(), hint: if en { "Net" } else { "Сеть" }.into() },
    ];
    for nb in &notebooks {
        cmd_items.push(CmdPaletteItem { id: nb.id.clone().into(), kind: "folder".into(), label: nb.title.clone().into(), hint: if en { "Notebook" } else { "Блокнот" }.into() });
    }
    for n in &active_notes {
        cmd_items.push(CmdPaletteItem { id: n.id.clone().into(), kind: "note".into(), label: n.title.clone().into(), hint: if en { "Note" } else { "Заметка" }.into() });
    }
    if !cmd_q.is_empty() {
        cmd_items.retain(|i| i.label.to_lowercase().contains(&cmd_q));
    }
    cmd_items.truncate(20);
    ui.set_cmd_items(ModelRc::from(Rc::new(VecModel::from(cmd_items))));

    ui.set_sync_status_text(if en { format!("Synced · rev #{}", state.sync_rev) } else { format!("Синхронизировано · rev #{}", state.sync_rev) }.into());
    ui.set_mic_status_text(state.config.windows.selected_microphone.clone().into());
    ui.set_app_version(format!("v{}", env!("CARGO_PKG_VERSION")).into());
    ui.set_data_path_display(state.platform.display_data_path().into());
    ui.set_changelog_text(SharedString::from(EMBEDDED_CHANGELOG));
    ui.set_event_log_text(state.event_log.join("\n").into());
    ui.set_crash_log_text(state.crash_log_tail.clone().into());
    ui.set_diag_os_label(state.diagnostics.os_label.clone().into());
    ui.set_diag_ram_label(format!("{:.1} {}", state.diagnostics.ram_mb, if en { "MB" } else { "МБ" }).into());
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
    ui.set_ui_language(if en { "en" } else { "ru" }.into());
    ui.set_config_rev(state.config.config_rev as i32);
    ui.set_mic_testing(state.mic_testing);
    ui.set_data_dir_writable(state.diagnostics.data_dir_writable);
    ui.set_perm_mic_granted(state.android_permissions.record_audio_granted);
    ui.set_perm_notif_granted(state.android_permissions.notifications_granted);
    ui.set_perm_battery_ok(state.android_permissions.battery_unrestricted);
    ui.set_gemini_model(state.config.gemini.stt_model.clone().into());
    ui.set_gemini_summary_model(state.config.gemini.summary_model.clone().into());
    ui.set_proxy_url(state.config.gemini.proxy_url.clone().into());
    ui.set_custom_base_url(state.config.gemini.custom_base_url.clone().into());
    ui.set_custom_dictionary(state.config.gemini.custom_dictionary.clone().into());
    ui.set_offline_stt_mode(offline_mode_key(state.config.audio.offline_mode).into());
    ui.set_stop_by_codeword(state.config.audio.stop_by_codeword);
    ui.set_stream_audio_chunks(state.config.audio.stream_chunks_to_disk);
    ui.set_gemini_test_status(state.gemini_test_status.clone().into());
    ui.set_gemini_key_state(state.gemini_key_state);
    let gemini_short = match state.gemini_key_state {
        2 => "Gemini: OK",
        3 => if en { "Gemini: error" } else { "Gemini: ошибка" },
        1 => if en { "Gemini: checking…" } else { "Gemini: проверка…" },
        _ if !state.gemini_api_key.trim().is_empty() => if en { "Gemini: untested" } else { "Gemini: не проверен" },
        _ => if en { "Gemini: no key" } else { "Gemini: нет ключа" },
    };
    ui.set_gemini_status_short(gemini_short.into());
    ui.set_webdav_url(state.config.webdav.endpoint_url.clone().into());
    ui.set_webdav_user(state.config.webdav.username.clone().into());
    ui.set_webdav_interval_mins(i32::from(state.config.webdav.interval_minutes));
    ui.set_webdav_test_status(state.webdav_test_status.clone().into());
    ui.set_e2ee_enabled(state.config.webdav.e2ee_enabled);
    ui.set_vault_initialized(state.vault_manager.is_initialized());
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
    ui.set_win_paste_active(matches!(
        state.config.windows.paste_mode,
        voicenote_core::PasteMode::ClipboardCtrlV
    ));
    ui.set_show_mobile_bottom_nav(state.config.android.show_bottom_nav);
    ui.set_mobile_statusbar_pos(match state.config.android.status_bar_pos {
        MobileStatusBarPos::Top => "top",
        MobileStatusBarPos::Bottom => "bottom",
        MobileStatusBarPos::Hidden => "hidden",
    }.into());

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
    let models: Vec<OfflineModelItem> = state
        .model_manager
        .list_models()
        .into_iter()
        .map(|m| {
            let active = state.model_download_progress.get(&m.id);
            let is_downloading = active.is_some();
            let live_pct = active.map(|(p, _)| *p).unwrap_or(m.download_progress_pct);
            let progress_label = active
                .map(|(_, lbl)| lbl.clone())
                .unwrap_or_default();
            let size_label = if m.size_mb == 0 {
                if en { "Built-in" } else { "Встроен" }.to_string()
            } else if m.installed && m.installed_bytes > 0 {
                format!("{:.1} {}", m.installed_bytes as f64 / (1024.0 * 1024.0), if en { "MB on disk" } else { "МБ на диске" })
            } else {
                format!("~{} {}", m.size_mb, if en { "MB" } else { "МБ" })
            };
            OfflineModelItem {
                id: m.id.into(),
                display_name: m.display_name.into(),
                language_hint: m.language_hint.into(),
                size_label: size_label.into(),
                installed: m.installed,
                is_downloading,
                progress_pct: i32::from(live_pct),
                progress_label: progress_label.into(),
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

fn resolve_scope_label(state: &AppState, notebooks: &[Notebook]) -> String {
    if let Some(fid) = &state.active_folder {
        if let Some(nb) = notebooks.iter().find(|n| &n.id == fid) {
            return nb.title.clone();
        }
    }
    let en = state.config.language == Language::En;
    match state.active_scope {
        ScopeFilter::All => if en { "All Notes" } else { "Все заметки" }.into(),
        ScopeFilter::Starred => if en { "Starred" } else { "Избранное" }.into(),
        ScopeFilter::Todo => if en { "Tasks" } else { "Задачи" }.into(),
        ScopeFilter::Conflicts => if en { "Conflicts" } else { "Конфликты" }.into(),
        ScopeFilter::Trash => if en { "Trash" } else { "Корзина" }.into(),
    }
}

fn scope_to_key(scope: ScopeFilter) -> &'static str {
    match scope {
        ScopeFilter::All => "all",
        ScopeFilter::Starred => "starred",
        ScopeFilter::Todo => "todo",
        ScopeFilter::Conflicts => "conflicts",
        ScopeFilter::Trash => "trash",
    }
}

fn sort_to_key(sort: SortOrder) -> &'static str {
    match sort {
        SortOrder::UpdatedDesc => "updated",
        SortOrder::CreatedDesc => "created",
        SortOrder::TitleAsc => "alpha",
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
