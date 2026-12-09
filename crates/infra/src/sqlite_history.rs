use crate::sqlite_tables::{compress_json_bytes, decompress_json_bytes};
use crate::storage::StorageError;
use chrono::Utc;
use rusqlite::{params, Connection, OptionalExtension};
use voicenote_core::{ActionHistory, NoteUndoEntry, SheetUndoStack};

pub const MIGRATION_HISTORY_V3_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS app_action_history (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    updated_at INTEGER NOT NULL,
    payload_blob BLOB NOT NULL
);

CREATE TABLE IF NOT EXISTS note_undo_history (
    note_id TEXT PRIMARY KEY,
    updated_at INTEGER NOT NULL,
    payload_blob BLOB NOT NULL
);

CREATE TABLE IF NOT EXISTS table_undo_history (
    sheet_id TEXT PRIMARY KEY,
    updated_at INTEGER NOT NULL,
    payload_blob BLOB NOT NULL
);
"#;

pub fn load_action_history_sql(conn: &Connection) -> ActionHistory {
    let row: Option<Vec<u8>> = conn
        .query_row(
            "SELECT payload_blob FROM app_action_history WHERE id = 1",
            [],
            |r| r.get(0),
        )
        .optional()
        .unwrap_or(None);
    let Some(blob) = row else {
        return ActionHistory::new();
    };
    let Ok(plain) = decompress_json_bytes(&blob) else {
        return ActionHistory::new();
    };
    let mut history: ActionHistory = serde_json::from_slice(&plain).unwrap_or_default();
    history.trim_to_cap();
    history
}

pub fn save_action_history_sql(
    conn: &Connection,
    history: &ActionHistory,
) -> Result<(), StorageError> {
    let json = serde_json::to_vec(history)?;
    let blob = compress_json_bytes(&json)?;
    conn.execute(
        "INSERT INTO app_action_history (id, updated_at, payload_blob)
         VALUES (1, ?1, ?2)
         ON CONFLICT(id) DO UPDATE SET
           updated_at = excluded.updated_at,
           payload_blob = excluded.payload_blob",
        params![Utc::now().timestamp_millis(), blob],
    )?;
    Ok(())
}

pub fn load_note_undo_sql(conn: &Connection, note_id: &str) -> NoteUndoEntry {
    let row: Option<Vec<u8>> = conn
        .query_row(
            "SELECT payload_blob FROM note_undo_history WHERE note_id = ?1",
            params![note_id],
            |r| r.get(0),
        )
        .optional()
        .unwrap_or(None);
    let Some(blob) = row else {
        return NoteUndoEntry::default();
    };
    let Ok(plain) = decompress_json_bytes(&blob) else {
        return NoteUndoEntry::default();
    };
    serde_json::from_slice(&plain).unwrap_or_default()
}

pub fn save_note_undo_sql(
    conn: &Connection,
    note_id: &str,
    entry: &NoteUndoEntry,
) -> Result<(), StorageError> {
    if entry.undo.is_empty() && entry.redo.is_empty() {
        conn.execute(
            "DELETE FROM note_undo_history WHERE note_id = ?1",
            params![note_id],
        )?;
        return Ok(());
    }
    let json = serde_json::to_vec(entry)?;
    let blob = compress_json_bytes(&json)?;
    conn.execute(
        "INSERT INTO note_undo_history (note_id, updated_at, payload_blob)
         VALUES (?1, ?2, ?3)
         ON CONFLICT(note_id) DO UPDATE SET
           updated_at = excluded.updated_at,
           payload_blob = excluded.payload_blob",
        params![note_id, Utc::now().timestamp_millis(), blob],
    )?;
    Ok(())
}

pub fn delete_note_undo_sql(conn: &Connection, note_id: &str) -> Result<(), StorageError> {
    conn.execute(
        "DELETE FROM note_undo_history WHERE note_id = ?1",
        params![note_id],
    )?;
    Ok(())
}

pub fn load_sheet_undo_sql(conn: &Connection, sheet_id: &str) -> SheetUndoStack {
    let row: Option<Vec<u8>> = conn
        .query_row(
            "SELECT payload_blob FROM table_undo_history WHERE sheet_id = ?1",
            params![sheet_id],
            |r| r.get(0),
        )
        .optional()
        .unwrap_or(None);
    let Some(blob) = row else {
        return SheetUndoStack::default();
    };
    let Ok(plain) = decompress_json_bytes(&blob) else {
        return SheetUndoStack::default();
    };
    serde_json::from_slice(&plain).unwrap_or_default()
}

pub fn save_sheet_undo_sql(
    conn: &Connection,
    sheet_id: &str,
    stack: &SheetUndoStack,
) -> Result<(), StorageError> {
    if stack.undo.is_empty() && stack.redo.is_empty() {
        conn.execute(
            "DELETE FROM table_undo_history WHERE sheet_id = ?1",
            params![sheet_id],
        )?;
        return Ok(());
    }
    let json = serde_json::to_vec(stack)?;
    let blob = compress_json_bytes(&json)?;
    conn.execute(
        "INSERT INTO table_undo_history (sheet_id, updated_at, payload_blob)
         VALUES (?1, ?2, ?3)
         ON CONFLICT(sheet_id) DO UPDATE SET
           updated_at = excluded.updated_at,
           payload_blob = excluded.payload_blob",
        params![sheet_id, Utc::now().timestamp_millis(), blob],
    )?;
    Ok(())
}

pub fn delete_sheet_undo_sql(conn: &Connection, sheet_id: &str) -> Result<(), StorageError> {
    conn.execute(
        "DELETE FROM table_undo_history WHERE sheet_id = ?1",
        params![sheet_id],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use voicenote_core::{Note, NoteLocalSnapshot, Sheet, SheetSnapshot};

    #[test]
    fn persists_compressed_history_stacks_in_sqlite() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(MIGRATION_HISTORY_V3_SQL).unwrap();

        let mut note = Note::new_text("f1", "Заметка", false);
        let mut hist = ActionHistory::new();
        let mut after = note.clone();
        after.title = "После".into();
        hist.record(
            "Правка",
            vec![note.clone()],
            vec![after],
            vec![],
            vec![],
            vec![],
            vec![],
            vec![],
        );
        save_action_history_sql(&conn, &hist).unwrap();
        let loaded_hist = load_action_history_sql(&conn);
        assert_eq!(loaded_hist.undo_count(), 1);
        assert_eq!(loaded_hist.undo_label(), Some("Правка"));

        let mut entry = NoteUndoEntry::default();
        entry.undo.push(NoteLocalSnapshot::from_note(&note));
        note.body_smart = "новый".into();
        entry.redo.push(NoteLocalSnapshot::from_note(&note));
        save_note_undo_sql(&conn, &note.id, &entry).unwrap();
        let loaded_entry = load_note_undo_sql(&conn, &note.id);
        assert_eq!(loaded_entry.undo.len(), 1);
        assert_eq!(loaded_entry.redo.len(), 1);

        let sheet = Sheet::new("sh1", "wb1", "Лист 1", 0, "2026-12-09T00:00:00Z");
        let mut stack = SheetUndoStack::default();
        stack.undo.push(SheetSnapshot::from_sheet(&sheet));
        save_sheet_undo_sql(&conn, &sheet.id, &stack).unwrap();
        let loaded_stack = load_sheet_undo_sql(&conn, &sheet.id);
        assert_eq!(loaded_stack.undo.len(), 1);
    }
}
