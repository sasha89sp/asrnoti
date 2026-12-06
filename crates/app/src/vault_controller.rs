use crate::controller::refresh;
use crate::settings_controller::save_config_from_ui;
use crate::state::AppState;
use crate::sync_workers::{spawn_webdav_sync, spawn_webdav_test};
use slint::{ComponentHandle, Weak};
use std::sync::{Arc, Mutex};
use voicenote_core::{generate_joplin_id, JoplinImportStrategy, ScopeFilter, SyncState};
use voicenote_infra::{
    create_vnbak_backup, export_jex_archive, export_plain_markdown_dir, import_jex_archive,
    restore_vnbak_backup,
};
use voicenote_ui::MainWindow;

pub fn trigger_webdav_sync(state: &Arc<Mutex<AppState>>, weak: &Weak<MainWindow>) {
    let payload = if let Ok(mut s) = state.lock() {
        if let Some(w) = weak.upgrade() {
            s.webdav_password = w.get_webdav_password().to_string();
        }
        if s.config.webdav.username.trim().is_empty() || s.webdav_password.is_empty() {
            s.set_toast("Укажите логин и пароль WebDAV в «Настройки → WebDAV»", None);
            None
        } else {
            s.webdav_test_status = "Синхронизация WebDAV (lock/lease + rev/seq)…".into();
            Some((
                s.config.webdav.clone(),
                s.webdav_password.clone(),
                s.config.gemini.proxy_url.clone(),
                s.device_id.clone(),
                s.sync_rev,
                s.config.to_portable_sync(),
                s.store.list_notebooks(),
                s.store.list_notes(),
                s.vault_manager.vault_arc(),
            ))
        }
    } else {
        None
    };
    refresh(state, weak);
    if let Some((cfg, pass, proxy, dev_id, rev, p_cfg, nbs, notes, vault)) = payload {
        spawn_webdav_sync(cfg, pass, proxy, dev_id, rev, p_cfg, nbs, notes, vault, state.clone(), weak.clone());
    }
}

pub fn bind_vault_sync_and_joplin(ui: &MainWindow, state: &Arc<Mutex<AppState>>) {
    // 1. E2EE Vault Setup, Lock, Unlock (Password & Recovery Key)
    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_initialize_vault(move |pw| {
        if let Some(w) = weak.upgrade() {
            if let Ok(mut s) = st.lock() {
                match s.vault_manager.initialize_with_password(pw.as_str()) {
                    Ok(recovery_key) => {
                        w.set_vault_recovery_display(recovery_key.into());
                        w.set_vault_setup_error("".into());
                        w.set_vault_setup_password("".into());
                        s.push_log("Инициализировано хранилище E2EE (Argon2id + AES-256-GCM)");
                        s.set_toast("Мастер-пароль задан — сохраните ключ восстановления", None);
                    }
                    Err(err) => {
                        w.set_vault_setup_error(err.to_string().into());
                    }
                }
            }
            refresh(&st, &weak);
        }
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_lock_vault(move || {
        if let Some(w) = weak.upgrade() {
            if let Ok(mut s) = st.lock() {
                if !s.vault_manager.is_initialized() {
                    w.set_vault_setup_error("Сначала задайте мастер-пароль для блокировки".into());
                    w.set_vault_setup_open(true);
                } else {
                    s.vault_manager.lock();
                    w.set_lock_error_message("".into());
                    w.set_lock_password_input("".into());
                    w.set_is_locked(true);
                    s.push_log("Хранилище заблокировано (ключи очищены из памяти)");
                }
            }
            refresh(&st, &weak);
        }
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_unlock_vault_password(move |pw| {
        if let Some(w) = weak.upgrade() {
            if let Ok(mut s) = st.lock() {
                match s.vault_manager.unlock_with_password(pw.as_str()) {
                    Ok(()) => {
                        w.set_is_locked(false);
                        w.set_lock_password_input("".into());
                        w.set_lock_error_message("".into());
                        s.push_log("Хранилище разблокировано мастер-паролем");
                        s.set_toast("VoiceNote разблокирован", None);
                    }
                    Err(err) => w.set_lock_error_message(err.to_string().into()),
                }
            }
            refresh(&st, &weak);
        }
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_unlock_vault_recovery(move |rk| {
        if let Some(w) = weak.upgrade() {
            if let Ok(mut s) = st.lock() {
                match s.vault_manager.unlock_with_recovery_key(rk.as_str()) {
                    Ok(()) => {
                        w.set_is_locked(false);
                        w.set_lock_password_input("".into());
                        w.set_lock_error_message("".into());
                        s.push_log("Хранилище разблокировано по Recovery Key");
                        s.set_toast("Доступ восстановлен по ключу", None);
                    }
                    Err(err) => w.set_lock_error_message(err.to_string().into()),
                }
            }
            refresh(&st, &weak);
        }
    });

    // 2. WebDAV Test, Sync & Conflict Resolution
    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_test_webdav(move || {
        if let Some(w) = weak.upgrade() {
            let payload = if let Ok(mut s) = st.lock() {
                save_config_from_ui(&mut s, &w);
                s.webdav_password = w.get_webdav_password().to_string();
                s.webdav_test_status = "Проверка подключения к WebDAV…".into();
                (
                    s.config.webdav.clone(),
                    s.webdav_password.clone(),
                    s.config.gemini.proxy_url.clone(),
                )
            } else {
                return;
            };
            refresh(&st, &weak);
            spawn_webdav_test(payload.0, payload.1, payload.2, st.clone(), weak.clone());
        }
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_trigger_sync(move || trigger_webdav_sync(&st, &weak));

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_resolve_conflict(move |note_id, mode| {
        if let Ok(mut s) = st.lock() {
            let id_str = note_id.to_string();
            if let Some(pos) = s.pending_conflicts.iter().position(|c| c.local.id == id_str) {
                let rec = s.pending_conflicts.remove(pos);
                match mode.as_str() {
                    "remote" => {
                        let mut accepted = rec.remote;
                        accepted.is_conflict = false;
                        accepted.sync_state = SyncState::Synced;
                        let _ = s.store.upsert_note(accepted);
                        s.set_toast("Принята серверная версия", None);
                    }
                    "both" => {
                        let mut local = rec.local;
                        local.is_conflict = false;
                        local.sync_state = SyncState::PendingUpload;
                        local.touch();
                        let _ = s.store.upsert_note(local);

                        let mut copy = rec.remote;
                        copy.id = generate_joplin_id();
                        copy.title = format!("{} (копия с сервера)", copy.title);
                        copy.is_conflict = false;
                        copy.sync_state = SyncState::PendingUpload;
                        let _ = s.store.upsert_note(copy);
                        s.set_toast("Сохранены обе версии заметки", None);
                    }
                    _ => {
                        let mut local = rec.local;
                        local.is_conflict = false;
                        local.sync_state = SyncState::PendingUpload;
                        local.rev = local.rev.max(rec.remote.rev).saturating_add(1);
                        local.touch();
                        let _ = s.store.upsert_note(local);
                        s.set_toast("Оставлена локальная версия", None);
                    }
                }
                if s.pending_conflicts.is_empty() && s.active_scope == ScopeFilter::Conflicts {
                    s.active_scope = ScopeFilter::All;
                }
            }
        }
        refresh(&st, &weak);
    });

    // 3. Encrypted .vnbak Backups (Create & Restore)
    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_create_backup(move || {
        let upload_task = if let Ok(mut s) = st.lock() {
            let paths = s.platform.paths().clone();
            let max_keep = usize::from(s.config.webdav.backup_retention_count);
            let res = create_vnbak_backup(
                s.store.as_ref(),
                &paths.backups_dir,
                &paths.config_path,
                s.vault_manager.meta_path(),
                s.vault_manager.vault(),
                max_keep,
            );
            match res {
                Ok(m) => {
                    let msg = format!("Создан бэкап {} ({} КБ)", m.file_name, (m.size_bytes / 1024).max(1));
                    s.push_log(msg.clone());
                    s.set_toast(msg, None);
                    if s.config.webdav.backup_auto_upload
                        && !s.config.webdav.endpoint_url.trim().is_empty()
                        && !s.config.webdav.username.trim().is_empty()
                        && !s.webdav_password.is_empty()
                    {
                        Some((
                            paths.backups_dir,
                            m.file_name,
                            s.config.webdav.clone(),
                            s.webdav_password.clone(),
                            s.config.gemini.proxy_url.clone(),
                        ))
                    } else {
                        None
                    }
                }
                Err(err) => {
                    s.set_toast(format!("Ошибка бэкапа: {err}"), None);
                    None
                }
            }
        } else {
            None
        };
        refresh(&st, &weak);
        if let Some((dir, fname, cfg, pass, proxy)) = upload_task {
            crate::sync_workers::spawn_vnbak_webdav_upload(
                dir, fname, cfg, pass, proxy, st.clone(), weak.clone(),
            );
        }
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_restore_backup(move |file_name| {
        if let Ok(mut s) = st.lock() {
            let paths = s.platform.paths().clone();
            let db_path = paths.db_dir.join("voicenote.db");
            let res = restore_vnbak_backup(
                &paths.backups_dir,
                file_name.as_str(),
                &db_path,
                &paths.config_path,
                s.vault_manager.meta_path(),
                s.vault_manager.vault(),
            );
            match res {
                Ok(ver) => {
                    s.reopen_store();
                    let msg = format!("Восстановлен бэкап {file_name} (схема v{ver})");
                    s.push_log(msg.clone());
                    s.set_toast(msg, None);
                }
                Err(err) => s.set_toast(format!("Ошибка восстановления: {err}"), None),
            }
        }
        refresh(&st, &weak);
    });

    // 4. Joplin .jex / .md Import & Export + Internal Links (:/<id>)
    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_set_joplin_strategy(move |key| {
        if let Ok(mut s) = st.lock() {
            s.config.joplin_import_strategy = match key.as_str() {
                "skip" => JoplinImportStrategy::SkipExisting,
                "folder" => JoplinImportStrategy::SeparateFolder,
                _ => JoplinImportStrategy::UpdateIfNewer,
            };
            s.config.bump_config_rev(&s.device_id);
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_export_jex(move || {
        let chosen = voicenote_platform::pick_save_file(
            "Экспорт базы в формат Joplin (.jex)",
            "voicenote_export.jex",
            "Joplin Archive (*.jex)",
            "*.jex",
            "jex",
        );
        if let Ok(mut s) = st.lock() {
            let paths = s.platform.paths().clone();
            let dest = match chosen {
                Some(p) => p,
                None if cfg!(target_os = "windows") => return,
                None => paths.backups_dir.join("voicenote_export.jex"),
            };
            match export_jex_archive(s.store.as_ref(), &paths.blobs_dir, &dest, s.vault_manager.vault()) {
                Ok(rep) => {
                    let msg = format!(
                        "Экспорт .jex готов: заметок {}, блокнотов {}, вложений {} → {}",
                        rep.inserted, rep.folders_created, rep.resources_imported, dest.display()
                    );
                    s.joplin_report_text = msg.clone();
                    s.push_log(msg.clone());
                    s.set_toast("Экспорт Joplin (.jex) завершён", None);
                }
                Err(err) => s.set_toast(format!("Ошибка экспорта .jex: {err}"), None),
            }
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_import_jex(move || {
        let chosen = voicenote_platform::pick_open_file(
            "Импорт архива Joplin (.jex)",
            "Joplin Archive (*.jex)",
            "*.jex",
        );
        if let Ok(mut s) = st.lock() {
            let paths = s.platform.paths().clone();
            let src = match chosen {
                Some(p) => p,
                None if cfg!(target_os = "windows") => return,
                None => paths.backups_dir.join("voicenote_export.jex"),
            };
            let strategy = s.config.joplin_import_strategy;
            let vault = s.vault_manager.vault_arc();
            match import_jex_archive(s.store.as_mut(), &paths.blobs_dir, &src, strategy, vault.as_deref()) {
                Ok(rep) => {
                    let msg = format!(
                        "Импорт .jex: добавлено {}, обновлено {}, пропущено {}, папок {}, вложений {}",
                        rep.inserted, rep.updated, rep.skipped, rep.folders_created, rep.resources_imported
                    );
                    s.joplin_report_text = msg.clone();
                    s.push_log(msg.clone());
                    s.set_toast("Импорт Joplin (.jex) выполнен", None);
                }
                Err(err) => {
                    let msg = format!("Импорт .jex ({}): {err}", src.display());
                    s.joplin_report_text = msg.clone();
                    s.set_toast(msg, None);
                }
            }
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_export_plain_md(move || {
        if let Ok(mut s) = st.lock() {
            let dest = s.platform.paths().backups_dir.join("markdown_export");
            match export_plain_markdown_dir(s.store.as_ref(), &dest) {
                Ok(count) => {
                    let msg = format!("Выгружено открытых .md файлов: {count} → {}", dest.display());
                    s.joplin_report_text = msg.clone();
                    s.push_log(msg.clone());
                    s.set_toast(format!("Экспортировано {count} .md файлов"), None);
                }
                Err(err) => s.set_toast(format!("Ошибка экспорта .md: {err}"), None),
            }
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_open_internal_link(move |target_id| {
        if let Ok(mut s) = st.lock() {
            let tid = target_id.to_string();
            if s.store.list_notes().iter().any(|n| n.id == tid) {
                s.selected_note_id = Some(tid);
                s.set_toast("Переход по внутренней ссылке :/<id>", None);
            } else {
                s.set_toast("Связанный объект не найден среди заметок", None);
            }
        }
        refresh(&st, &weak);
    });
}
