use crate::controller::refresh;
use crate::state::AppState;
use crate::sync_workers::spawn_integrity_check;
use crate::todo_scheduler::sync_note_alarm_to_os;
use chrono::Utc;
use slint::ComponentHandle;
use std::sync::{Arc, Mutex};
use voicenote_core::{ActionRecord, Note, Notebook, SyncState};
use voicenote_ui::MainWindow;

/// Records a note-level workspace mutation into `ActionHistory` for multi-step Undo/Redo.
pub fn record_notes_action(
    s: &mut AppState,
    label: impl Into<String>,
    before_notes: Vec<Note>,
    after_notes: Vec<Note>,
    created_note_ids: Vec<String>,
) {
    s.action_history.record(
        label,
        before_notes,
        after_notes,
        created_note_ids,
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
    );
}

/// Records a notebook-level workspace mutation into `ActionHistory`.
pub fn record_notebooks_action(
    s: &mut AppState,
    label: impl Into<String>,
    before_notebooks: Vec<Notebook>,
    after_notebooks: Vec<Notebook>,
    created_notebook_ids: Vec<String>,
    deleted_notebook_ids: Vec<String>,
) {
    s.action_history.record(
        label,
        Vec::new(),
        Vec::new(),
        Vec::new(),
        before_notebooks,
        after_notebooks,
        created_notebook_ids,
        deleted_notebook_ids,
    );
}

fn apply_record_direction(s: &mut AppState, rec: &ActionRecord, is_undo: bool) {
    let now = Utc::now().timestamp_millis();
    if is_undo {
        for nb_id in &rec.created_notebook_ids {
            let _ = s.store.delete_notebook(nb_id);
        }
        for nb in &rec.before_notebooks {
            let mut restored = nb.clone();
            restored.user_updated_time = now;
            restored.rev = restored.rev.saturating_add(1);
            restored.seq = restored.seq.saturating_add(1);
            let _ = s.store.upsert_notebook(restored);
        }
        for nid in &rec.created_note_ids {
            if let Some(mut note) = s.store.list_notes().into_iter().find(|n| &n.id == nid) {
                note.is_trashed = true;
                note.trashed_at = Some(now);
                note.rev = note.rev.saturating_add(1);
                note.touch();
                sync_note_alarm_to_os(&note);
                let _ = s.store.upsert_note(note);
            }
        }
        for n in &rec.before_notes {
            let mut restored = n.clone();
            restored.rev = restored.rev.saturating_add(1);
            restored.user_updated_time = now;
            restored.seq = restored.seq.saturating_add(1);
            restored.sync_state = SyncState::PendingUpload;
            sync_note_alarm_to_os(&restored);
            let _ = s.store.upsert_note(restored);
        }
    } else {
        for nb_id in &rec.deleted_notebook_ids {
            let _ = s.store.delete_notebook(nb_id);
        }
        for nb in &rec.after_notebooks {
            let mut redone = nb.clone();
            redone.user_updated_time = now;
            redone.rev = redone.rev.saturating_add(1);
            redone.seq = redone.seq.saturating_add(1);
            let _ = s.store.upsert_notebook(redone);
        }
        for nid in &rec.created_note_ids {
            if let Some(mut note) = s.store.list_notes().into_iter().find(|n| &n.id == nid) {
                note.is_trashed = false;
                note.trashed_at = None;
                note.rev = note.rev.saturating_add(1);
                note.touch();
                sync_note_alarm_to_os(&note);
                let _ = s.store.upsert_note(note);
            }
        }
        for n in &rec.after_notes {
            let mut redone = n.clone();
            redone.rev = redone.rev.saturating_add(1);
            redone.user_updated_time = now;
            redone.seq = redone.seq.saturating_add(1);
            redone.sync_state = SyncState::PendingUpload;
            sync_note_alarm_to_os(&redone);
            let _ = s.store.upsert_note(redone);
        }
    }
    s.mark_note_mutated();
}

pub fn undo_last_app_action(s: &mut AppState) {
    let Some(rec) = s.action_history.pop_undo() else {
        s.set_toast("Нет событий для отката", None);
        return;
    };
    apply_record_direction(s, &rec, true);
    let msg = format!("Откат: {}", rec.label);
    s.push_log(msg.clone());
    s.set_toast(msg, None);
}

pub fn redo_last_app_action(s: &mut AppState) {
    let Some(rec) = s.action_history.pop_redo() else {
        s.set_toast("Нет событий для повтора", None);
        return;
    };
    apply_record_direction(s, &rec, false);
    let msg = format!("Повтор: {}", rec.label);
    s.push_log(msg.clone());
    s.set_toast(msg, None);
}

pub fn rollback_to_action_id(s: &mut AppState, target_id: u64) {
    let mut rolled = 0usize;
    while let Some(rec) = s.action_history.pop_undo() {
        let hit = rec.id == target_id;
        apply_record_direction(s, &rec, true);
        rolled += 1;
        if hit {
            break;
        }
    }
    if rolled > 0 {
        let msg = format!("Откачено событий: {rolled}");
        s.push_log(msg.clone());
        s.set_toast(msg, None);
    }
}

pub fn bind_action_history_callbacks(ui: &MainWindow, state: &Arc<Mutex<AppState>>) {
    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_undo_app_action(move || {
        if let Ok(mut s) = st.lock() {
            undo_last_app_action(&mut s);
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_redo_app_action(move || {
        if let Ok(mut s) = st.lock() {
            redo_last_app_action(&mut s);
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_rollback_to_action_id(move |id_i32| {
        if id_i32 > 0 {
            if let Ok(mut s) = st.lock() {
                rollback_to_action_id(&mut s, id_i32 as u64);
            }
            refresh(&st, &weak);
        }
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_check_and_resync_integrity(move || {
        let payload = if let Ok(mut s) = st.lock() {
            s.recompute_local_integrity();
            if let Some(w) = weak.upgrade() {
                s.webdav_password = w.get_webdav_password().to_string();
            }
            if s.config.webdav.username.trim().is_empty() || s.webdav_password.is_empty() {
                s.set_toast("Укажите логин и пароль WebDAV в «Настройки → WebDAV»", None);
                None
            } else {
                Some((
                    s.config.webdav.clone(),
                    s.webdav_password.clone(),
                    s.config.gemini.proxy_url.clone(),
                    s.vault_manager.vault_arc(),
                ))
            }
        } else {
            None
        };
        refresh(&st, &weak);
        if let Some((cfg, pass, proxy, vault)) = payload {
            spawn_integrity_check(cfg, pass, proxy, vault, true, st.clone(), weak.clone());
        }
    });
}
