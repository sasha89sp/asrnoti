use crate::state::AppState;
use crate::table_state::TableAppState;
use crate::todo_scheduler::sync_note_alarm_to_os;
use chrono::Utc;
use voicenote_core::{Note, NoteLocalSnapshot, Sheet, Workbook};
use voicenote_infra::NoteStore;

/// Saves global 80-step ActionHistory to SQLite.
pub fn persist_action_history(s: &mut AppState) {
    let _ = s.store.save_action_history(&s.action_history);
}

pub fn bootstrap_undo_history(
    store: &dyn NoteStore,
    selected_note_id: Option<&str>,
) -> (voicenote_core::ActionHistory, voicenote_core::UndoRedoHistory) {
    let action_history = store.load_action_history();
    let mut undo_history = voicenote_core::UndoRedoHistory::new(voicenote_core::MAX_NOTE_UNDO_STEPS);
    if let Some(nid) = selected_note_id {
        undo_history.restore_entry(nid, store.load_note_undo(nid));
    }
    (action_history, undo_history)
}

pub fn record_note_edit_coalesced(
    s: &mut AppState,
    label: String,
    before: Note,
    after: Note,
    coalesce: bool,
) {
    let ckey = if coalesce {
        Some(format!("note_edit:{}", after.id))
    } else {
        None
    };
    s.action_history.record_full(
        label,
        vec![before],
        vec![after],
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        ckey,
    );
    persist_action_history(s);
}

#[allow(clippy::too_many_arguments)]
pub fn record_tables_action(
    s: &mut AppState,
    label: impl Into<String>,
    before_workbooks: Vec<Workbook>,
    after_workbooks: Vec<Workbook>,
    created_workbook_ids: Vec<String>,
    before_sheets: Vec<Sheet>,
    after_sheets: Vec<Sheet>,
    created_sheet_ids: Vec<String>,
    coalesce_key: Option<String>,
) {
    s.action_history.record_full(
        label,
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        before_workbooks,
        after_workbooks,
        created_workbook_ids,
        before_sheets,
        after_sheets,
        created_sheet_ids,
        coalesce_key,
    );
    persist_action_history(s);
}

pub fn ensure_note_undo_loaded(s: &mut AppState, note_id: &str) {
    if note_id.is_empty() || s.undo_history.has_note(note_id) {
        return;
    }
    let entry = s.store.load_note_undo(note_id);
    s.undo_history.restore_entry(note_id, entry);
}

pub fn persist_note_undo(s: &mut AppState, note_id: &str) {
    if note_id.is_empty() {
        return;
    }
    if let Some(entry) = s.undo_history.entry(note_id).cloned() {
        let _ = s.store.save_note_undo(note_id, &entry);
    }
}

pub fn push_note_local_snapshot(s: &mut AppState, before_note: &Note) {
    ensure_note_undo_loaded(s, &before_note.id);
    s.undo_history
        .push_snapshot(&before_note.id, NoteLocalSnapshot::from_note(before_note));
    persist_note_undo(s, &before_note.id);
}

pub fn can_undo_selected_note(s: &AppState) -> bool {
    s.selected_note_id
        .as_deref()
        .map(|id| s.undo_history.can_undo(id))
        .unwrap_or(false)
}

pub fn can_redo_selected_note(s: &AppState) -> bool {
    s.selected_note_id
        .as_deref()
        .map(|id| s.undo_history.can_redo(id))
        .unwrap_or(false)
}

pub fn undo_note_edit(s: &mut AppState) {
    let Some(mut note) = s.selected_note() else {
        return;
    };
    let nid = note.id.clone();
    ensure_note_undo_loaded(s, &nid);
    let current = NoteLocalSnapshot::from_note(&note);
    let Some(prev) = s.undo_history.undo(&nid, current) else {
        s.set_toast("Нечего отменять в этой заметке", None);
        return;
    };
    prev.apply_to(&mut note);
    note.user_updated_time = Utc::now().timestamp_millis();
    sync_note_alarm_to_os(&note);
    s.cursor_memory.save(&nid, note.body_smart.len(), 0.0);
    s.last_undo_snapshot_at = None;
    let _ = s.store.upsert_note(note);
    persist_note_undo(s, &nid);
    s.mark_note_mutated();
}

pub fn redo_note_edit(s: &mut AppState) {
    let Some(mut note) = s.selected_note() else {
        return;
    };
    let nid = note.id.clone();
    ensure_note_undo_loaded(s, &nid);
    let current = NoteLocalSnapshot::from_note(&note);
    let Some(next) = s.undo_history.redo(&nid, current) else {
        s.set_toast("Нечего возвращать в этой заметке", None);
        return;
    };
    next.apply_to(&mut note);
    note.user_updated_time = Utc::now().timestamp_millis();
    sync_note_alarm_to_os(&note);
    s.cursor_memory.save(&nid, note.body_smart.len(), 0.0);
    s.last_undo_snapshot_at = None;
    let _ = s.store.upsert_note(note);
    persist_note_undo(s, &nid);
    s.mark_note_mutated();
}

pub fn ensure_sheet_undo_loaded_raw(
    tables: &mut TableAppState,
    store: &dyn NoteStore,
    sheet_id: &str,
) {
    if sheet_id.is_empty() || tables.undo_stacks.contains_key(sheet_id) {
        return;
    }
    let stack = store.load_sheet_undo(sheet_id);
    tables.undo_stacks.insert(sheet_id.to_string(), stack);
}

pub fn ensure_sheet_undo_loaded(s: &mut AppState, sheet_id: &str) {
    ensure_sheet_undo_loaded_raw(&mut s.tables, s.store.as_ref(), sheet_id);
}

pub fn persist_sheet_undo(s: &mut AppState, sheet_id: &str) {
    if sheet_id.is_empty() {
        return;
    }
    if let Some(stack) = s.tables.undo_stacks.get(sheet_id).cloned() {
        let _ = s.store.save_sheet_undo(sheet_id, &stack);
    }
}

pub fn push_sheet_local_snapshot(s: &mut AppState, before_sheet: &Sheet) {
    ensure_sheet_undo_loaded(s, &before_sheet.id);
    s.tables.push_undo_snapshot(before_sheet);
    persist_sheet_undo(s, &before_sheet.id);
}

/// Records notebook/note diffs produced by bulk import helpers into global ActionHistory.
pub fn record_bulk_import_diff(
    s: &mut AppState,
    label: String,
    before_notes: &[Note],
    before_nbs: &[voicenote_core::Notebook],
) {
    use std::collections::HashMap;
    let b_notes: HashMap<&str, &Note> = before_notes.iter().map(|n| (n.id.as_str(), n)).collect();
    let b_nbs: HashMap<&str, &voicenote_core::Notebook> =
        before_nbs.iter().map(|nb| (nb.id.as_str(), nb)).collect();

    let after_all_notes = s.store.list_notes();
    let after_all_nbs = s.store.list_notebooks();

    let mut chg_before_notes = Vec::new();
    let mut chg_after_notes = Vec::new();
    let mut created_note_ids = Vec::new();
    for an in after_all_notes {
        if let Some(bn) = b_notes.get(an.id.as_str()) {
            if *bn != &an {
                chg_before_notes.push((*bn).clone());
                chg_after_notes.push(an);
            }
        } else {
            created_note_ids.push(an.id.clone());
            chg_after_notes.push(an);
        }
    }

    let mut chg_before_nbs = Vec::new();
    let mut chg_after_nbs = Vec::new();
    let mut created_nb_ids = Vec::new();
    for anb in after_all_nbs {
        if let Some(bnb) = b_nbs.get(anb.id.as_str()) {
            if *bnb != &anb {
                chg_before_nbs.push((*bnb).clone());
                chg_after_nbs.push(anb);
            }
        } else {
            created_nb_ids.push(anb.id.clone());
            chg_after_nbs.push(anb);
        }
    }

    s.action_history.record(
        label,
        chg_before_notes,
        chg_after_notes,
        created_note_ids,
        chg_before_nbs,
        chg_after_nbs,
        created_nb_ids,
        Vec::new(),
    );
    persist_action_history(s);
}
