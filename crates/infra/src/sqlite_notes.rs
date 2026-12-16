use crate::sqlite_schema::{
    row_to_note, sanitize_fts_query, stt_status_to_str, sync_state_to_str,
};
use crate::storage::{FtsHit, StorageError};
use chrono::Utc;
use rusqlite::{params, Connection};
use voicenote_core::{Note, NoteRevision};

pub fn list_notes_sql(conn: &Connection) -> Vec<Note> {
    let Ok(mut stmt) = conn.prepare(
        "SELECT id, folder_id, title, body_smart, body_verbatim, markup_language,
                is_todo, todo_completed, todo_due, is_starred, is_trashed, trashed_at,
                is_conflict, sync_state, stt_status, audio_duration_secs,
                tags_json, resources_json, source_note_ids_json,
                user_created_time, user_updated_time, extra_meta_json, rev, seq, audio_blob_id,
                todo_repeat, todo_priority
         FROM notes ORDER BY user_updated_time DESC",
    ) else {
        return Vec::new();
    };
    stmt.query_map([], row_to_note)
        .map(|rows| rows.filter_map(Result::ok).collect())
        .unwrap_or_default()
}

pub fn upsert_note_sql(conn: &Connection, note: &Note) -> Result<(), StorageError> {
    let tags_json = serde_json::to_string(&note.tags)?;
    let resources_json = serde_json::to_string(&note.resources)?;
    let sources_json = serde_json::to_string(&note.source_note_ids)?;
    let meta_json = serde_json::to_string(&note.extra_meta)?;
    conn.execute_batch("SAVEPOINT sp_upsert_note;")?;
    let res: Result<(), StorageError> = (|| {
        conn.execute(
            "INSERT INTO notes (
                id, folder_id, title, body_smart, body_verbatim, markup_language,
                is_todo, todo_completed, todo_due, todo_repeat, todo_priority,
                is_starred, is_trashed, trashed_at,
                is_conflict, sync_state, stt_status, audio_duration_secs,
                tags_json, resources_json, source_note_ids_json,
                user_created_time, user_updated_time, extra_meta_json, rev, seq, audio_blob_id
             ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12,
                ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27
             )
             ON CONFLICT(id) DO UPDATE SET
                folder_id = excluded.folder_id, title = excluded.title,
                body_smart = excluded.body_smart, body_verbatim = excluded.body_verbatim,
                markup_language = excluded.markup_language, is_todo = excluded.is_todo,
                todo_completed = excluded.todo_completed, todo_due = excluded.todo_due,
                todo_repeat = excluded.todo_repeat, todo_priority = excluded.todo_priority,
                is_starred = excluded.is_starred, is_trashed = excluded.is_trashed,
                trashed_at = excluded.trashed_at, is_conflict = excluded.is_conflict,
                sync_state = excluded.sync_state, stt_status = excluded.stt_status,
                audio_duration_secs = excluded.audio_duration_secs,
                tags_json = excluded.tags_json, resources_json = excluded.resources_json,
                source_note_ids_json = excluded.source_note_ids_json,
                user_updated_time = excluded.user_updated_time,
                extra_meta_json = excluded.extra_meta_json,
                rev = excluded.rev, seq = excluded.seq,
                audio_blob_id = excluded.audio_blob_id",
            params![
                note.id,
                note.folder_id,
                note.title,
                note.body_smart,
                note.body_verbatim,
                note.markup_language as i64,
                i64::from(note.is_todo),
                note.todo_completed,
                note.todo_due,
                note.todo_repeat,
                i64::from(note.todo_priority),
                i64::from(note.is_starred),
                i64::from(note.is_trashed),
                note.trashed_at,
                i64::from(note.is_conflict),
                sync_state_to_str(note.sync_state),
                stt_status_to_str(note.stt_status),
                i64::from(note.audio_duration_secs),
                tags_json,
                resources_json,
                sources_json,
                note.user_created_time,
                note.user_updated_time,
                meta_json,
                note.rev as i64,
                note.seq as i64,
                note.audio_blob_id,
            ],
        )?;
        rebuild_fts_entry(conn, note)
    })();
    match res {
        Ok(()) => {
            conn.execute_batch("RELEASE SAVEPOINT sp_upsert_note;")?;
            Ok(())
        }
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK TO SAVEPOINT sp_upsert_note; RELEASE SAVEPOINT sp_upsert_note;");
            Err(e)
        }
    }
}

pub fn rebuild_fts_entry(conn: &Connection, note: &Note) -> Result<(), StorageError> {
    conn.execute("DELETE FROM notes_fts WHERE note_id = ?1", params![note.id])?;
    let tags_joined = note.tags.join(" ");
    conn.execute(
        "INSERT INTO notes_fts (note_id, title, body_smart, body_verbatim, tags) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![note.id, note.title, note.body_smart, note.body_verbatim, tags_joined],
    )?;
    Ok(())
}

pub fn delete_note_permanently_sql(conn: &Connection, note_id: &str) -> Result<(), StorageError> {
    let now = Utc::now().timestamp_millis();
    conn.execute_batch("SAVEPOINT sp_del_note;")?;
    let res: Result<(), StorageError> = (|| {
        conn.execute("DELETE FROM notes WHERE id = ?1", params![note_id])?;
        conn.execute("DELETE FROM notes_fts WHERE note_id = ?1", params![note_id])?;
        conn.execute("DELETE FROM note_revisions WHERE note_id = ?1", params![note_id])?;
        conn.execute(
            "INSERT OR REPLACE INTO deleted_tombstones (id, deleted_at) VALUES (?1, ?2)",
            params![note_id, now],
        )?;
        Ok(())
    })();
    match res {
        Ok(()) => {
            conn.execute_batch("RELEASE SAVEPOINT sp_del_note;")?;
            Ok(())
        }
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK TO SAVEPOINT sp_del_note; RELEASE SAVEPOINT sp_del_note;");
            Err(e)
        }
    }
}

pub fn purge_old_trash_sql(conn: &Connection, retention_days: u16) -> Result<usize, StorageError> {
    let now = Utc::now().timestamp_millis();
    let cutoff = now - i64::from(retention_days) * 86_400_000;
    let ids: Vec<String> = {
        let mut stmt = conn.prepare(
            "SELECT id FROM notes WHERE is_trashed = 1 AND trashed_at IS NOT NULL AND trashed_at < ?1",
        )?;
        let mapped = stmt.query_map(params![cutoff], |row| row.get(0))?;
        mapped.filter_map(Result::ok).collect()
    };
    for id in &ids {
        conn.execute("DELETE FROM notes_fts WHERE note_id = ?1", params![id])?;
        conn.execute("DELETE FROM note_revisions WHERE note_id = ?1", params![id])?;
        conn.execute(
            "INSERT OR REPLACE INTO deleted_tombstones (id, deleted_at) VALUES (?1, ?2)",
            params![id, now],
        )?;
    }
    let deleted = conn.execute(
        "DELETE FROM notes WHERE is_trashed = 1 AND trashed_at IS NOT NULL AND trashed_at < ?1",
        params![cutoff],
    )?;
    Ok(deleted)
}

pub fn list_revisions_sql(conn: &Connection, note_id: &str) -> Vec<NoteRevision> {
    let Ok(mut stmt) = conn.prepare(
        "SELECT id, note_id, title, body, created_at, origin
         FROM note_revisions WHERE note_id = ?1 ORDER BY created_at DESC LIMIT 200",
    ) else {
        return Vec::new();
    };
    stmt.query_map(params![note_id], |row| {
        Ok(NoteRevision {
            id: row.get(0)?,
            note_id: row.get(1)?,
            title: row.get(2)?,
            body: row.get(3)?,
            created_at: row.get(4)?,
            origin: row.get(5)?,
        })
    })
    .map(|rows| rows.filter_map(Result::ok).collect())
    .unwrap_or_default()
}

pub fn prune_revisions_older_than_sql(conn: &Connection, retention_days: u16) -> Result<usize, StorageError> {
    let cutoff = Utc::now().timestamp_millis() - i64::from(retention_days.max(1)) * 86_400_000;
    let deleted = conn.execute("DELETE FROM note_revisions WHERE created_at < ?1", params![cutoff])?;
    Ok(deleted)
}

pub fn fts5_search_sql(conn: &Connection, query: &str) -> Result<Vec<FtsHit>, StorageError> {
    let safe = sanitize_fts_query(query);
    if safe.is_empty() {
        return Ok(Vec::new());
    }
    let mut stmt = conn.prepare(
        "SELECT note_id, snippet(notes_fts, 2, '[', ']', '…', 14)
         FROM notes_fts WHERE notes_fts MATCH ?1 ORDER BY bm25(notes_fts) LIMIT 100",
    )?;
    let hits = stmt
        .query_map(params![safe], |row| {
            Ok(FtsHit {
                note_id: row.get(0)?,
                snippet: row.get(1)?,
            })
        })?
        .filter_map(Result::ok)
        .collect();
    Ok(hits)
}

#[cfg(test)]
mod tests {
    use crate::sqlite_store::SqliteNoteStore;
    use crate::storage::NoteStore;
    use voicenote_core::Note;

    #[test]
    fn persists_notes_and_runs_fts5_search() {
        let mut store = SqliteNoteStore::open_in_memory().unwrap();
        let nb = store.list_notebooks().remove(0);
        let mut note = Note::new_text(nb.id, "Квантовая заметка", false);
        note.body_smart = "Исследование алгоритма Argon2id и FTS5 индексации".into();
        note.todo_repeat = Some("weekly".into());
        note.todo_priority = 2;
        let note_id = note.id.clone();
        store.upsert_note(note).unwrap();

        let hits = store.fts5_search("Argon2id").unwrap();
        assert!(hits.iter().any(|h| h.note_id == note_id));
        let loaded = store.list_notes().into_iter().find(|n| n.id == note_id).unwrap();
        assert_eq!(loaded.todo_repeat.as_deref(), Some("weekly"));
        assert_eq!(loaded.todo_priority, 2);
    }
}
