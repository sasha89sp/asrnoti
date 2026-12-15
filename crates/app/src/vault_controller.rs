use crate::controller::refresh;
use crate::settings_controller::save_config_from_ui;
use crate::state::AppState;
use crate::sync_workers::{spawn_vnbak_webdav_upload, spawn_webdav_sync, spawn_webdav_test};
use slint::{ComponentHandle, Weak};
use std::sync::{Arc, Mutex};
use voicenote_core::{generate_joplin_id, ScopeFilter, SyncState, UnlockMode};
use voicenote_infra::{create_vnbak_backup, restore_vnbak_backup, save_json_atomic};
use voicenote_ui::MainWindow;

pub fn trigger_webdav_sync(state: &Arc<Mutex<AppState>>, weak: &Weak<MainWindow>) {
    let payload = if let Ok(mut s) = state.lock() {
        if s.sync_in_flight {
            return;
        }
        if let Some(w) = weak.upgrade() {
            s.webdav_password = w.get_webdav_password().to_string();
        }
        if s.config.webdav.username.trim().is_empty() || s.webdav_password.is_empty() {
            s.set_toast("Укажите логин и пароль WebDAV в «Настройки → WebDAV»", None);
            None
        } else {
            s.sync_in_flight = true;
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
                s.store.list_tombstones(),
                voicenote_infra::TableSyncPayload {
                    workbooks: s.store.list_workbooks(),
                    sheets: s.store.list_sheets(None),
                    profiles: s.store.list_ai_profiles(),
                    custom_commands: s.store.list_ai_custom_commands(),
                },
                s.platform.paths().blobs_dir.clone(),
                std::fs::read(s.vault_manager.meta_path()).ok(),
                s.vault_manager.vault_arc(),
            ))
        }
    } else {
        None
    };
    refresh(state, weak);
    if let Some((cfg, pass, proxy, dev_id, rev, p_cfg, nbs, notes, tombs, tables, blobs, meta, vault)) =
        payload
    {
        spawn_webdav_sync(
            cfg,
            pass,
            proxy,
            dev_id,
            rev,
            p_cfg,
            nbs,
            notes,
            tombs,
            tables,
            blobs,
            meta,
            vault,
            state.clone(),
            weak.clone(),
        );
    }
}

fn cache_master_key_if_os_mode(s: &mut AppState) {
    if s.config.webdav.unlock_mode == UnlockMode::OsKeystore {
        if let Some(hex) = s.vault_manager.master_key_hex() {
            s.vault_master_hex = hex;
            s.persist_secrets();
        }
    }
}

pub fn bind_vault_and_sync_callbacks(ui: &MainWindow, state: &Arc<Mutex<AppState>>) {
    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_initialize_vault(move |pw| {
        if let Some(w) = weak.upgrade() {
            if let Ok(mut s) = st.lock() {
                match s.vault_manager.initialize_with_password(pw.as_str()) {
                    Ok(recovery_key) => {
                        cache_master_key_if_os_mode(&mut s);
                        w.set_vault_recovery_display(recovery_key.into());
                        w.set_vault_setup_error("".into());
                        w.set_vault_setup_password("".into());
                        s.push_log("Инициализировано хранилище E2EE (Argon2id + AES-256-GCM)");
                        s.set_toast("Мастер-пароль задан — сохраните ключ восстановления", None);
                    }
                    Err(err) => w.set_vault_setup_error(err.to_string().into()),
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
                        cache_master_key_if_os_mode(&mut s);
                        w.set_is_locked(false);
                        w.set_lock_password_input("".into());
                        w.set_lock_error_message("".into());
                        s.push_log("Хранилище разблокировано мастер-паролем");
                        s.set_toast("AsrQ разблокирован", None);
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
                        cache_master_key_if_os_mode(&mut s);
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

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_unlock_vault_keystore(move || {
        if let Some(w) = weak.upgrade() {
            if let Ok(mut s) = st.lock() {
                let hex = s.vault_master_hex.clone();
                if hex.is_empty() {
                    w.set_lock_error_message("Ключ ОС не сохранён — введите мастер-пароль".into());
                } else if cfg!(target_os = "android") && s.config.android.biometric_keystore {
                    if !voicenote_platform::android::trigger_android_biometric(
                        "AsrQ",
                        "Подтвердите личность для доступа к заметкам",
                    ) {
                        w.set_lock_error_message("Не удалось запустить биометрию — введите пароль".into());
                    }
                } else {
                    match s.vault_manager.unlock_with_raw_key_hex(&hex) {
                        Ok(()) => {
                            w.set_is_locked(false);
                            w.set_lock_error_message("".into());
                            s.push_log("Разблокировано через Keystore/DPAPI ОС");
                            s.set_toast("Хранилище разблокировано через ОС", None);
                        }
                        Err(err) => w.set_lock_error_message(err.to_string().into()),
                    }
                }
            }
            refresh(&st, &weak);
        }
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_change_vault_password(move |new_pw| {
        if let Some(w) = weak.upgrade() {
            if let Ok(mut s) = st.lock() {
                match s.vault_manager.change_password(new_pw.as_str()) {
                    Ok(recovery) => {
                        w.set_change_pw_recovery(recovery.into());
                        w.set_change_pw_error("".into());
                        w.set_change_pw_input("".into());
                        s.push_log("Мастер-пароль обновлён (master_key сохранён)");
                        s.set_toast("Мастер-пароль изменён — сохраните новый Recovery Key", None);
                    }
                    Err(err) => w.set_change_pw_error(err.to_string().into()),
                }
            }
            refresh(&st, &weak);
        }
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_set_unlock_mode(move |mode| {
        if let Ok(mut s) = st.lock() {
            let strict = mode.as_str() == "strict";
            s.config.webdav.unlock_mode = if strict {
                s.vault_master_hex.clear();
                UnlockMode::StrictPassword
            } else {
                if let Some(hex) = s.vault_manager.master_key_hex() {
                    s.vault_master_hex = hex;
                }
                UnlockMode::OsKeystore
            };
            s.persist_secrets();
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
            s.set_toast(
                if strict {
                    "Режим блокировки: строгий мастер-пароль"
                } else {
                    "Режим разблокировки: через DPAPI / Keystore ОС"
                },
                None,
            );
        }
        refresh(&st, &weak);
    });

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
                let before_local = rec.local.clone();
                crate::history_sync::push_note_local_snapshot(&mut s, &before_local);
                match mode.as_str() {
                    "remote" => {
                        let mut accepted = rec.remote;
                        accepted.is_conflict = false;
                        accepted.sync_state = SyncState::Synced;
                        let after = accepted.clone();
                        let _ = s.store.upsert_note(accepted);
                        crate::action_history_controller::record_notes_action(&mut s, "Конфликт: принята серверная", vec![before_local], vec![after], vec![]);
                        s.set_toast("Принята серверная версия", None);
                    }
                    "both" => {
                        let mut local = rec.local;
                        local.is_conflict = false;
                        local.sync_state = SyncState::PendingUpload;
                        local.touch();
                        let after_local = local.clone();
                        let _ = s.store.upsert_note(local);

                        let mut copy = rec.remote;
                        copy.id = generate_joplin_id();
                        copy.title = format!("{} (копия с сервера)", copy.title);
                        copy.is_conflict = false;
                        copy.sync_state = SyncState::PendingUpload;
                        let copy_id = copy.id.clone();
                        let after_copy = copy.clone();
                        let _ = s.store.upsert_note(copy);
                        crate::action_history_controller::record_notes_action(&mut s, "Конфликт: обе версии", vec![before_local], vec![after_local, after_copy], vec![copy_id]);
                        s.set_toast("Сохранены обе версии заметки", None);
                    }
                    _ => {
                        let mut local = rec.local;
                        local.is_conflict = false;
                        local.sync_state = SyncState::PendingUpload;
                        local.rev = local.rev.max(rec.remote.rev).saturating_add(1);
                        local.touch();
                        let after = local.clone();
                        let _ = s.store.upsert_note(local);
                        crate::action_history_controller::record_notes_action(&mut s, "Конфликт: оставлена локальная", vec![before_local], vec![after], vec![]);
                        s.set_toast("Оставлена локальная версия", None);
                    }
                }
                s.mark_note_mutated();
                if s.pending_conflicts.is_empty() && s.active_scope == ScopeFilter::Conflicts {
                    s.active_scope = ScopeFilter::All;
                }
            }
        }
        refresh(&st, &weak);
    });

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
                    let msg = format!(
                        "Создан бэкап {} ({} КБ)",
                        m.file_name,
                        (m.size_bytes / 1024).max(1)
                    );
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
            spawn_vnbak_webdav_upload(dir, fname, cfg, pass, proxy, st.clone(), weak.clone());
        }
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_restore_backup(move |file_name| {
        if let Ok(mut s) = st.lock() {
            let paths = s.platform.paths().clone();
            let db_path = paths.db_dir.join("voicenote.db");
            let _ = s.store.checkpoint_and_flush();
            if let Ok(mem) = voicenote_infra::SqliteNoteStore::open_in_memory() {
                s.store = Box::new(mem);
            }
            let res = restore_vnbak_backup(
                &paths.backups_dir,
                file_name.as_str(),
                &db_path,
                &paths.config_path,
                s.vault_manager.meta_path(),
                s.vault_manager.vault(),
            );
            s.reopen_store();
            match res {
                Ok(ver) => {
                    let msg = format!(
                        "Восстановлен бэкап {file_name} (схема v{ver}): {} зам., {} симв.",
                        s.local_integrity.notes_count, s.local_integrity.total_chars
                    );
                    s.push_log(msg.clone());
                    s.set_toast(msg, None);
                }
                Err(err) => s.set_toast(format!("Ошибка восстановления: {err}"), None),
            }
        }
        refresh(&st, &weak);
    });
}
