use crate::presenter::project_to_ui;
use crate::state::AppState;
use slint::Weak;
use std::sync::{Arc, Mutex};
use voicenote_core::{Note, Notebook, WebDavConfig};
use voicenote_infra::{run_bidirectional_sync, CryptoVault, WebDavClient};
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

/// Runs bidirectional E2EE WebDAV synchronization with lock/lease and rev/seq merge on a background thread.
#[allow(clippy::too_many_arguments)]
pub fn spawn_webdav_sync(
    config: WebDavConfig,
    password: String,
    proxy_url: String,
    device_id: String,
    local_rev: u64,
    local_notebooks: Vec<Notebook>,
    local_notes: Vec<Note>,
    vault: Option<Arc<CryptoVault>>,
    state: Arc<Mutex<AppState>>,
    weak_ui: Weak<MainWindow>,
) {
    std::thread::spawn(move || {
        let outcome = run_bidirectional_sync(
            &config,
            &password,
            &proxy_url,
            &device_id,
            local_rev,
            &local_notebooks,
            &local_notes,
            vault.as_deref(),
        );

        let _ = slint::invoke_from_event_loop(move || {
            let Ok(mut s) = state.lock() else {
                return;
            };
            match outcome {
                Ok(res) => {
                    for nb in res.updated_notebooks {
                        let _ = s.store.upsert_notebook(nb);
                    }
                    for note in res.updated_notes {
                        let _ = s.store.upsert_note(note);
                    }
                    s.sync_rev = res.new_rev;
                    let _ = s.vault_manager.bump_revision(res.new_rev, res.new_rev);
                    for conflict in res.conflicts {
                        s.pending_conflicts
                            .retain(|c| c.local.id != conflict.local.id);
                        s.pending_conflicts.push(conflict);
                    }
                    let summary = format!(
                        "WebDAV rev #{}: ↑{} ↓{} · конфликтов: {}",
                        res.new_rev,
                        res.pushed_notes,
                        res.pulled_notes,
                        s.pending_conflicts.len()
                    );
                    s.webdav_test_status = summary.clone();
                    s.push_log(summary.clone());
                    s.set_toast(summary, None);
                }
                Err(err) => {
                    let msg = format!("Синхронизация WebDAV: {err}");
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
