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
    crate::history_sync::persist_action_history(s);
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
    crate::history_sync::persist_action_history(s);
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
    apply_table_record_direction(s, rec, is_undo);
    s.mark_note_mutated();
}

fn apply_table_record_direction(s: &mut AppState, rec: &ActionRecord, is_undo: bool) {
    let now_rfc = Utc::now().to_rfc3339();
    if is_undo {
        for wb_id in &rec.created_workbook_ids {
            if let Some(mut wb) = s.store.list_workbooks().into_iter().find(|w| &w.id == wb_id) {
                wb.deleted_at = Some(now_rfc.clone());
                wb.updated_at = now_rfc.clone();
                wb.rev = wb.rev.saturating_add(1);
                let _ = s.store.upsert_workbook(wb);
            }
        }
        for wb in &rec.before_workbooks {
            let mut restored = wb.clone();
            restored.updated_at = now_rfc.clone();
            restored.rev = restored.rev.saturating_add(1);
            let _ = s.store.upsert_workbook(restored);
        }
        for sid in &rec.created_sheet_ids {
            if let Some(mut sh) = s.store.list_sheets(None).into_iter().find(|sh| &sh.id == sid) {
                sh.deleted_at = Some(now_rfc.clone());
                sh.updated_at = now_rfc.clone();
                sh.rev = sh.rev.saturating_add(1);
                let (wt, wt_tr) = wb_meta(s, &sh.workbook_id);
                let _ = s.store.upsert_sheet(sh, &wt, wt_tr);
            }
        }
        for sh in &rec.before_sheets {
            let mut restored = sh.clone();
            restored.updated_at = now_rfc.clone();
            restored.rev = restored.rev.saturating_add(1);
            let (wt, wt_tr) = wb_meta(s, &restored.workbook_id);
            let _ = s.store.upsert_sheet(restored, &wt, wt_tr);
        }
    } else {
        for wb in &rec.after_workbooks {
            let mut redone = wb.clone();
            redone.updated_at = now_rfc.clone();
            redone.rev = redone.rev.saturating_add(1);
            let _ = s.store.upsert_workbook(redone);
        }
        for sh in &rec.after_sheets {
            let mut redone = sh.clone();
            redone.updated_at = now_rfc.clone();
            redone.rev = redone.rev.saturating_add(1);
            let (wt, wt_tr) = wb_meta(s, &redone.workbook_id);
            let _ = s.store.upsert_sheet(redone, &wt, wt_tr);
        }
    }
    ensure_valid_active_table(s);
}

fn wb_meta(s: &AppState, wb_id: &str) -> (String, bool) {
    s.store
        .list_workbooks()
        .into_iter()
        .find(|w| w.id == wb_id)
        .map(|w| (w.title, w.deleted_at.is_some()))
        .unwrap_or_else(|| ("Таблица".into(), false))
}

fn ensure_valid_active_table(s: &mut AppState) {
    let wbs = s.store.list_workbooks();
    let active_wb_ok = wbs.iter().any(|w| w.id == s.tables.active_workbook_id && w.deleted_at.is_none());
    if !active_wb_ok {
        if let Some(first_wb) = wbs.iter().find(|w| w.deleted_at.is_none()) {
            s.tables.active_workbook_id = first_wb.id.clone();
        }
    }
    let sheets = s.store.list_sheets(Some(&s.tables.active_workbook_id));
    let active_sh_ok = sheets.iter().any(|sh| sh.id == s.tables.active_sheet_id && sh.deleted_at.is_none());
    if !active_sh_ok {
        if let Some(first_sh) = sheets.iter().find(|sh| sh.deleted_at.is_none()) {
            s.tables.restore_sheet_position(s.store.as_ref(), &s.tables.active_workbook_id.clone(), &first_sh.id);
        }
    } else {
        s.tables.sync_formula_draft(s.store.as_ref());
    }
    let sid = s.tables.active_sheet_id.clone();
    crate::history_sync::ensure_sheet_undo_loaded(s, &sid);
}

pub fn undo_last_app_action(s: &mut AppState) {
    let Some(rec) = s.action_history.pop_undo() else {
        s.set_toast("Нет событий для отката", None);
        return;
    };
    apply_record_direction(s, &rec, true);
    crate::history_sync::persist_action_history(s);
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
    crate::history_sync::persist_action_history(s);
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
        crate::history_sync::persist_action_history(s);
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
