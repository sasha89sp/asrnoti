use crate::audio_controller::trigger_daily_summary;
use crate::controller::refresh;
use crate::editor_controller::{
    delete_active_folder, restore_revision, save_folder, set_active_folder_default,
    set_active_folder_default_tasks, snapshot_selected_revision,
};
use crate::state::{AppState, PendingUndo};
use crate::vault_controller::trigger_webdav_sync;
use slint::ComponentHandle;
use std::sync::{Arc, Mutex};
use voicenote_core::ScopeFilter;
use voicenote_ui::MainWindow;

pub fn bind_modal_and_toast_callbacks(ui: &MainWindow, state: &Arc<Mutex<AppState>>) {
    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_open_create_folder(move || {
        let active_parent = st
            .lock()
            .ok()
            .and_then(|s| s.active_folder.clone())
            .unwrap_or_default();
        if let Some(w) = weak.upgrade() {
            w.set_folder_modal_editing(false);
            w.set_folder_modal_name("".into());
            w.set_folder_modal_parent_id(active_parent.into());
            w.set_folder_modal_open(true);
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_open_edit_folder(move |id, name| {
        let parent = st
            .lock()
            .ok()
            .and_then(|mut s| {
                s.active_folder = Some(id.to_string());
                s.store
                    .list_notebooks()
                    .into_iter()
                    .find(|n| n.id == id.as_str())
                    .and_then(|n| n.parent_id)
            })
            .unwrap_or_default();
        if let Some(w) = weak.upgrade() {
            w.set_folder_modal_editing(true);
            w.set_folder_modal_name(name);
            w.set_folder_modal_parent_id(parent.into());
            w.set_folder_modal_open(true);
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_save_folder_modal(move |name, parent_id| {
        let editing = weak
            .upgrade()
            .map(|w| w.get_folder_modal_editing())
            .unwrap_or(false);
        if let Ok(mut s) = st.lock() {
            let p = if parent_id.trim().is_empty() {
                None
            } else {
                Some(parent_id.to_string())
            };
            save_folder(&mut s, name.to_string(), p, editing);
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_set_active_folder_default(move || {
        if let Ok(mut s) = st.lock() {
            set_active_folder_default(&mut s);
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_set_active_folder_default_tasks(move || {
        if let Ok(mut s) = st.lock() {
            set_active_folder_default_tasks(&mut s);
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_delete_active_folder(move || {
        if let Ok(mut s) = st.lock() {
            delete_active_folder(&mut s);
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_open_revisions(move || {
        if let Ok(mut s) = st.lock() {
            snapshot_selected_revision(&mut s, "manual_view");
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
            restore_revision(&mut s, id.as_str());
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
                if let Some(w) = weak.upgrade() {
                    w.invoke_capture_editor_view();
                    w.set_in_settings(false);
                }
                if let Ok(mut s) = st.lock() {
                    crate::editor_controller::select_note(&mut s, id.as_str());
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
            "table_cell" => {
                if let Some(w) = weak.upgrade() {
                    w.set_in_settings(false);
                }
                if let Ok(mut s) = st.lock() {
                    crate::global_search_controller::try_open_table_cross_link(&mut s, id.as_str());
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
                "import_md" => {
                    if let Some(w) = weak.upgrade() {
                        w.invoke_import_plain_md();
                    }
                    return;
                }
                "global_search" => {
                    if let Some(w) = weak.upgrade() {
                        let g = w.global::<voicenote_ui::GlobalSearchState>();
                        g.set_open(true);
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
    ui.on_run_toast_undo(move || {
        if let Ok(mut s) = st.lock() {
            if let Some(PendingUndo::RestoreTrash(ids)) = s.pending_undo.take() {
                let (mut before, mut after) = (Vec::new(), Vec::new());
                for mut n in s.store.list_notes() {
                    if ids.contains(&n.id) {
                        before.push(n.clone());
                        n.is_trashed = false;
                        n.trashed_at = None;
                        n.touch();
                        after.push(n.clone());
                        let _ = s.store.upsert_note(n);
                    }
                }
                for b in &before {
                    crate::history_sync::push_note_local_snapshot(&mut s, b);
                }
                crate::action_history_controller::record_notes_action(
                    &mut s,
                    "Восстановлено из корзины",
                    before,
                    after,
                    vec![],
                );
                s.mark_note_mutated();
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
