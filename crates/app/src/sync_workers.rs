use crate::appearance_controller::apply_theme_and_accent_to_ui;
use crate::presenter::project_to_ui;
use crate::state::AppState;
use slint::Weak;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use voicenote_core::{Note, Notebook, PortableSyncConfig, WebDavConfig};
use voicenote_infra::{
    fetch_remote_integrity, run_bidirectional_sync, save_json_atomic, upload_vnbak_to_webdav,
    CryptoVault, TableSyncPayload, WebDavClient,
};
use voicenote_ui::MainWindow;

/// Tests WebDAV connectivity & directory creation on a background thread without blocking Slint UI.
pub fn spawn_webdav_test(
    config: WebDavConfig,
    password: String,
    proxy_url: String,
    state: Arc<Mutex<AppState>>,
    weak_ui: Weak<MainWindow>,
) {
    std::thread::spawn(move || {
        let outcome = match WebDavClient::new(&config, password, &proxy_url) {
            Ok(client) => client.test_connection(),
            Err(err) => Err(err),
        };

        let _ = slint::invoke_from_event_loop(move || {
            let Ok(mut s) = state.lock() else {
                return;
            };
            match outcome {
                Ok(msg) => {
                    s.webdav_test_status = msg.clone();
                    s.push_log(msg.clone());
                    s.set_toast(msg, None);
                }
                Err(err) => {
                    let msg = format!("Ошибка WebDAV: {err}");
                    s.webdav_test_status = msg.clone();
                    s.push_log(msg.clone());
                    s.set_toast(msg, None);
                }
            }
            if let Some(ui) = weak_ui.upgrade() {
                project_to_ui(&s, &ui);
            }
        });
    });
}

/// Runs bidirectional E2EE WebDAV synchronization with lock/lease, blobs, tombstones, and rev/seq merge.
#[allow(clippy::too_many_arguments)]
pub fn spawn_webdav_sync(
    config: WebDavConfig,
    password: String,
    proxy_url: String,
    device_id: String,
    local_rev: u64,
    local_config: PortableSyncConfig,
    local_notebooks: Vec<Notebook>,
    local_notes: Vec<Note>,
    local_tombstones: Vec<(String, i64)>,
    local_tables: TableSyncPayload,
    blobs_dir: PathBuf,
    local_vault_meta: Option<Vec<u8>>,
    vault: Option<Arc<CryptoVault>>,
    state: Arc<Mutex<AppState>>,
    weak_ui: Weak<MainWindow>,
) {
    std::thread::spawn(move || {
        let t0 = Instant::now();
        let outcome = run_bidirectional_sync(
            &config,
            &password,
            &proxy_url,
            &device_id,
            local_rev,
            &local_config,
            &local_notebooks,
            &local_notes,
            &local_tombstones,
            &local_tables,
            &blobs_dir,
            local_vault_meta.as_deref(),
            vault.as_deref(),
        );
        let elapsed_ms = t0.elapsed().as_millis() as u64;

        let _ = slint::invoke_from_event_loop(move || {
            let Ok(mut s) = state.lock() else {
                return;
            };
            s.sync_in_flight = false;
            s.bottleneck.record_if_slow("Синхронизация WebDAV", elapsed_ms);
            match outcome {
                Ok(res) => {
                    s.last_sync_error_at = None;
                    if let Some(meta) = res.adopted_vault_meta {
                        if matches!(s.vault_manager.adopt_remote_header(&meta), Ok(true)) {
                            s.push_log("Загружен заголовок хранилища E2EE (vault.meta) с сервера");
                            s.set_toast("Обнаружено E2EE-хранилище WebDAV — введите мастер-пароль", None);
                            if let Some(ui) = weak_ui.upgrade() {
                                ui.set_is_locked(true);
                                project_to_ui(&s, &ui);
                            }
                            return;
                        }
                    }
                    for nb in res.updated_notebooks {
                        let _ = s.store.upsert_notebook(nb);
                    }
                    for note in res.updated_notes {
                        let _ = s.store.upsert_note(note);
                    }
                    for del_id in res.deleted_note_ids {
                        let _ = s.store.delete_note_permanently(&del_id);
                    }
                    for wb in res.table_sync.updated_workbooks {
                        let _ = s.store.upsert_workbook(wb);
                    }
                    let all_wbs = s.store.list_workbooks();
                    for sheet in res.table_sync.updated_sheets {
                        let (wb_t, wb_tr) = all_wbs
                            .iter()
                            .find(|w| w.id == sheet.workbook_id)
                            .map(|w| (w.title.as_str(), w.deleted_at.is_some()))
                            .unwrap_or(("Таблица", false));
                        let _ = s.store.upsert_sheet(sheet, wb_t, wb_tr);
                    }
                    for prof in res.table_sync.updated_profiles {
                        let _ = s.store.upsert_ai_profile(prof);
                    }
                    for cmd in res.table_sync.updated_custom_commands {
                        let _ = s.store.upsert_ai_custom_command(&cmd);
                    }
                    s.ai_panel.custom_commands = s.store.list_ai_custom_commands();
                    if let Some(remote_cfg) = res.updated_config {
                        s.config.apply_portable_sync(&remote_cfg);
                        let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
                        let rev = s.config.config_rev;
                        s.push_log(format!("Настройки обновлены с сервера (cfg rev #{rev})"));
                    }
                    s.sync_rev = res.new_rev;
                    s.recompute_local_integrity();
                    if let Some(rem_int) = res.remote_integrity {
                        s.remote_integrity = Some(rem_int);
                    }
                    let local_int = s.local_integrity.clone();
                    let _ = s.vault_manager.bump_revision(res.new_rev, res.new_rev);
                    let _ = s.vault_manager.update_integrity(&local_int);
                    for conflict in res.conflicts {
                        s.pending_conflicts
                            .retain(|c| c.local.id != conflict.local.id);
                        s.pending_conflicts.push(conflict);
                    }
                    let cfg_mark = if res.pulled_config {
                        " · cfg↓"
                    } else if res.pushed_config {
                        " · cfg↑"
                    } else {
                        ""
                    };
                    let tbl_mark = if res.table_sync.pushed_sheets > 0 || res.table_sync.pulled_sheets > 0 || res.table_sync.sheet_conflicts > 0 {
                        format!(
                            " · листы ↑{} ↓{}{}",
                            res.table_sync.pushed_sheets,
                            res.table_sync.pulled_sheets,
                            if res.table_sync.sheet_conflicts > 0 {
                                format!(" ⚠{}", res.table_sync.sheet_conflicts)
                            } else {
                                String::new()
                            }
                        )
                    } else {
                        String::new()
                    };
                    let summary = format!(
                        "WebDAV rev #{}: ↑{} ↓{} · blobs: {} · #{}{}{}",
                        res.new_rev,
                        res.pushed_notes,
                        res.pulled_notes,
                        res.synced_blobs,
                        s.local_integrity.hash6,
                        cfg_mark,
                        tbl_mark
                    );
                    s.webdav_test_status = summary.clone();
                    s.push_log(summary.clone());
                    s.set_toast(summary, None);
                }
                Err(err) => {
                    s.last_sync_error_at = Some(Instant::now());
                    let msg = format!("Синхронизация WebDAV: {err}");
                    s.webdav_test_status = msg.clone();
                    s.push_log(msg.clone());
                    s.set_toast(msg.clone(), None);
                    if s.should_notify_event("error") {
                        let opts = s.notification_options(false);
                        voicenote_platform::show_os_notification_ex(
                            "VoiceNote · Ошибка WebDAV",
                            &msg,
                            "",
                            false,
                            &opts,
                        );
                    }
                }
            }
            if let Some(ui) = weak_ui.upgrade() {
                apply_theme_and_accent_to_ui(&s, &ui);
                project_to_ui(&s, &ui);
            }
        });
    });
}

/// Uploads a `.vnbak` backup file to WebDAV in the background without blocking UI.
pub fn spawn_vnbak_webdav_upload(
    backups_dir: PathBuf,
    file_name: String,
    config: WebDavConfig,
    password: String,
    proxy_url: String,
    state: Arc<Mutex<AppState>>,
    weak_ui: Weak<MainWindow>,
) {
    std::thread::spawn(move || {
        let outcome = upload_vnbak_to_webdav(&backups_dir, &file_name, &config, &password, &proxy_url);
        let _ = slint::invoke_from_event_loop(move || {
            let Ok(mut s) = state.lock() else {
                return;
            };
            match outcome {
                Ok(()) => s.push_log(format!("Бэкап {file_name} загружен в WebDAV")),
                Err(err) => s.record_error(format!("Ошибка выгрузки бэкапа в WebDAV: {err}")),
            }
            if let Some(ui) = weak_ui.upgrade() {
                project_to_ui(&s, &ui);
            }
        });
    });
}

/// Checks remote `db/vault.meta` integrity digest and optionally triggers full sync if mismatched.
pub fn spawn_integrity_check(
    config: WebDavConfig,
    password: String,
    proxy_url: String,
    vault: Option<Arc<CryptoVault>>,
    resync_if_mismatch: bool,
    state: Arc<Mutex<AppState>>,
    weak_ui: Weak<MainWindow>,
) {
    std::thread::spawn(move || {
        let outcome = fetch_remote_integrity(&config, &password, &proxy_url, vault.as_deref());
        let _ = slint::invoke_from_event_loop(move || {
            let mut should_resync = false;
            if let Ok(mut s) = state.lock() {
                s.recompute_local_integrity();
                match outcome {
                    Ok(Some(remote)) => {
                        let matched = s.local_integrity.matches_manifest(&remote);
                        s.remote_integrity = Some(remote.clone());
                        if matched {
                            let msg = format!(
                                "Целостность подтверждена ✓ #{} ({} зам. · {} симв.)",
                                s.local_integrity.hash6,
                                s.local_integrity.notes_count,
                                s.local_integrity.total_chars
                            );
                            s.webdav_test_status = msg.clone();
                            s.push_log(msg.clone());
                            s.set_toast(msg, None);
                        } else {
                            let msg = format!(
                                "Расхождение ⚠ Локально #{} ≠ WebDAV #{} — запускаю досинхронизацию…",
                                s.local_integrity.hash6, remote.hash6
                            );
                            s.webdav_test_status = msg.clone();
                            s.push_log(msg.clone());
                            s.set_toast(msg, None);
                            should_resync = resync_if_mismatch;
                        }
                    }
                    Ok(None) => {
                        s.remote_integrity = None;
                        s.set_toast("Манифест на WebDAV ещё не создан — выполняю синхронизацию…", None);
                        should_resync = resync_if_mismatch;
                    }
                    Err(err) => {
                        let msg = format!("Проверка целостности: {err}");
                        s.webdav_test_status = msg.clone();
                        s.record_error(msg.clone());
                        s.set_toast(msg, None);
                    }
                }
                if let Some(ui) = weak_ui.upgrade() {
                    project_to_ui(&s, &ui);
                }
            }
            if should_resync {
                crate::vault_controller::trigger_webdav_sync(&state, &weak_ui);
            }
        });
    });
}
