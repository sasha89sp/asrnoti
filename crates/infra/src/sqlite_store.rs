use crate::sqlite_schema::{
    row_to_note, row_to_notebook, sanitize_fts_query, stt_status_to_str, sync_state_to_str,
    MIGRATION_V1_SQL,
};
use crate::storage::{
    starter_workspace_seed, FtsHit, NoteStore, StorageError, CURRENT_SCHEMA_VERSION,
};
use chrono::Utc;
use rusqlite::{params, Connection};
use std::fs;
use std::path::Path;
use std::sync::Mutex;
use voicenote_core::{Note, NoteRevision, Notebook, SttJob};

/// Persistent SQLite/SQLCipher note repository with FTS5 full-text search and safe snapshots.
pub struct SqliteNoteStore {
    conn: Mutex<Connection>,
}

impl SqliteNoteStore {
    pub fn open(db_path: &Path, encryption_key_hex: Option<&str>) -> Result<Self, StorageError> {
        if let Some(parent) = db_path.parent() {
            fs::create_dir_all(parent).map_err(|e| StorageError::Backend(e.to_string()))?;
        }
        #[cfg(feature = "sqlcipher")]
        if let Some(hex_key) = encryption_key_hex {
            if db_path.exists()
                && hex_key.len() == 64
                && hex_key.bytes().all(|b| b.is_ascii_hexdigit())
            {
                let _ = crate::sqlite_schema::migrate_plaintext_to_sqlcipher(db_path, hex_key);
            }
        }
        let conn = Connection::open(db_path)?;
        Self::initialize(conn, encryption_key_hex)
    }

    pub fn open_in_memory() -> Result<Self, StorageError> {
        let conn = Connection::open_in_memory()?;
        Self::initialize(conn, None)
    }

    fn initialize(
        conn: Connection,
        encryption_key_hex: Option<&str>,
    ) -> Result<Self, StorageError> {
        #[cfg(feature = "sqlcipher")]
        if let Some(hex_key) = encryption_key_hex {
            if hex_key.len() == 64 && hex_key.bytes().all(|b| b.is_ascii_hexdigit()) {
                conn.execute_batch(&format!("PRAGMA key = \"x'{hex_key}'\";"))?;
            }
        }
        #[cfg(not(feature = "sqlcipher"))]
        let _ = encryption_key_hex;

        conn.execute_batch(
            "PRAGMA journal_mode = WAL; PRAGMA foreign_keys = ON; PRAGMA busy_timeout = 5000;",
        )?;
        conn.execute_batch(MIGRATION_V1_SQL)?;
        let _ = conn.execute("ALTER TABLE notes ADD COLUMN audio_blob_id TEXT", []);

        let applied: i64 = conn.query_row(
            "SELECT COUNT(*) FROM schema_migrations WHERE version = ?1",
            params![CURRENT_SCHEMA_VERSION],
            |row| row.get(0),
        )?;
        if applied == 0 {
            conn.execute(
                "INSERT INTO schema_migrations (version, applied_at) VALUES (?1, ?2)",
                params![CURRENT_SCHEMA_VERSION, Utc::now().timestamp_millis()],
            )?;
        }

        let mut store = Self {
            conn: Mutex::new(conn),
        };
        if store.list_notebooks().is_empty() {
            let (notebooks, notes, revisions) = starter_workspace_seed();
            for nb in notebooks {
                store.upsert_notebook(nb)?;
            }
            for note in notes {
                store.upsert_note(note)?;
            }
            for rev in revisions {
                store.add_revision(rev)?;
            }
        }
        Ok(store)
    }

    fn rebuild_fts_entry(conn: &Connection, note: &Note) -> Result<(), StorageError> {
        conn.execute("DELETE FROM notes_fts WHERE note_id = ?1", params![note.id])?;
        let tags_joined = note.tags.join(" ");
        conn.execute(
            "INSERT INTO notes_fts (note_id, title, body_smart, body_verbatim, tags) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![note.id, note.title, note.body_smart, note.body_verbatim, tags_joined],
        )?;
        Ok(())
    }
}

impl NoteStore for SqliteNoteStore {
    fn list_notebooks(&self) -> Vec<Notebook> {
        let Ok(conn) = self.conn.lock() else {
            return Vec::new();
        };
        let Ok(mut stmt) = conn.prepare(
            "SELECT id, parent_id, title, is_default_voice, user_created_time, user_updated_time, rev, seq
             FROM notebooks ORDER BY user_created_time ASC",
        ) else {
            return Vec::new();
        };
        stmt.query_map([], row_to_notebook)
            .map(|rows| rows.filter_map(Result::ok).collect())
            .unwrap_or_default()
    }

    fn list_notes(&self) -> Vec<Note> {
        let Ok(conn) = self.conn.lock() else {
            return Vec::new();
        };
        let Ok(mut stmt) = conn.prepare(
            "SELECT id, folder_id, title, body_smart, body_verbatim, markup_language,
                    is_todo, todo_completed, todo_due, is_starred, is_trashed, trashed_at,
                    is_conflict, sync_state, stt_status, audio_duration_secs,
                    tags_json, resources_json, source_note_ids_json,
                    user_created_time, user_updated_time, extra_meta_json, rev, seq, audio_blob_id
             FROM notes ORDER BY user_updated_time DESC",
        ) else {
            return Vec::new();
        };
        stmt.query_map([], row_to_note)
            .map(|rows| rows.filter_map(Result::ok).collect())
            .unwrap_or_default()
    }

    fn upsert_notebook(&mut self, nb: Notebook) -> Result<(), StorageError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| StorageError::Backend("DB mutex poisoned".into()))?;
        if nb.is_default_voice {
            conn.execute("UPDATE notebooks SET is_default_voice = 0", [])?;
        }
        conn.execute(
            "INSERT INTO notebooks (id, parent_id, title, is_default_voice, user_created_time, user_updated_time, rev, seq)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(id) DO UPDATE SET
               parent_id = excluded.parent_id,
               title = excluded.title,
               is_default_voice = excluded.is_default_voice,
               user_updated_time = excluded.user_updated_time,
               rev = excluded.rev,
               seq = excluded.seq",
            params![
                nb.id,
                nb.parent_id,
                nb.title,
                i64::from(nb.is_default_voice),
                nb.user_created_time,
                nb.user_updated_time,
                nb.rev as i64,
                nb.seq as i64,
            ],
        )?;
        Ok(())
    }

    fn rename_notebook(&mut self, notebook_id: &str, new_title: &str) -> Result<(), StorageError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| StorageError::Backend("DB mutex poisoned".into()))?;
        let changed = conn.execute(
            "UPDATE notebooks SET title = ?1, user_updated_time = ?2, seq = seq + 1 WHERE id = ?3",
            params![new_title.trim(), Utc::now().timestamp_millis(), notebook_id],
        )?;
        if changed == 0 {
            return Err(StorageError::NotFound(notebook_id.to_string()));
        }
        Ok(())
    }

    fn set_default_voice_notebook(&mut self, notebook_id: &str) -> Result<(), StorageError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| StorageError::Backend("DB mutex poisoned".into()))?;
        conn.execute("UPDATE notebooks SET is_default_voice = 0", [])?;
        let changed = conn.execute(
            "UPDATE notebooks SET is_default_voice = 1, seq = seq + 1 WHERE id = ?1",
            params![notebook_id],
        )?;
        if changed == 0 {
            return Err(StorageError::NotFound(notebook_id.to_string()));
        }
        Ok(())
    }

    fn delete_notebook(&mut self, notebook_id: &str) -> Result<(), StorageError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| StorageError::Backend("DB mutex poisoned".into()))?;
        let count: i64 = conn.query_row("SELECT COUNT(*) FROM notebooks", [], |r| r.get(0))?;
        if count <= 1 {
            return Err(StorageError::LastNotebookProtected);
        }
        let fallback_id: String = conn.query_row(
            "SELECT id FROM notebooks WHERE id != ?1 ORDER BY user_created_time ASC LIMIT 1",
            params![notebook_id],
            |r| r.get(0),
        )?;
        conn.execute(
            "UPDATE notes SET folder_id = ?1 WHERE folder_id = ?2 OR folder_id IN (SELECT id FROM notebooks WHERE parent_id = ?2)",
            params![fallback_id, notebook_id],
        )?;
        conn.execute(
            "DELETE FROM notebooks WHERE id = ?1 OR parent_id = ?1",
            params![notebook_id],
        )?;
        Ok(())
    }

    fn upsert_note(&mut self, note: Note) -> Result<(), StorageError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| StorageError::Backend("DB mutex poisoned".into()))?;
        let tags_json = serde_json::to_string(&note.tags)?;
        let resources_json = serde_json::to_string(&note.resources)?;
        let sources_json = serde_json::to_string(&note.source_note_ids)?;
        let meta_json = serde_json::to_string(&note.extra_meta)?;
        conn.execute(
            "INSERT INTO notes (
                id, folder_id, title, body_smart, body_verbatim, markup_language,
                is_todo, todo_completed, todo_due, is_starred, is_trashed, trashed_at,
                is_conflict, sync_state, stt_status, audio_duration_secs,
                tags_json, resources_json, source_note_ids_json,
                user_created_time, user_updated_time, extra_meta_json, rev, seq, audio_blob_id
             ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12,
                ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25
             )
             ON CONFLICT(id) DO UPDATE SET
                folder_id = excluded.folder_id, title = excluded.title,
                body_smart = excluded.body_smart, body_verbatim = excluded.body_verbatim,
                markup_language = excluded.markup_language, is_todo = excluded.is_todo,
                todo_completed = excluded.todo_completed, todo_due = excluded.todo_due,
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
                note.id, note.folder_id, note.title, note.body_smart, note.body_verbatim,
                note.markup_language as i64, i64::from(note.is_todo), note.todo_completed,
                note.todo_due, i64::from(note.is_starred), i64::from(note.is_trashed),
                note.trashed_at, i64::from(note.is_conflict), sync_state_to_str(note.sync_state),
                stt_status_to_str(note.stt_status), i64::from(note.audio_duration_secs),
                tags_json, resources_json, sources_json, note.user_created_time,
                note.user_updated_time, meta_json, note.rev as i64, note.seq as i64,
                note.audio_blob_id,
            ],
        )?;
        Self::rebuild_fts_entry(&conn, &note)?;
        Ok(())
    }

    fn delete_note_permanently(&mut self, note_id: &str) -> Result<(), StorageError> {
        let now = Utc::now().timestamp_millis();
        let conn = self
            .conn
            .lock()
            .map_err(|_| StorageError::Backend("DB mutex poisoned".into()))?;
        conn.execute("DELETE FROM notes WHERE id = ?1", params![note_id])?;
        conn.execute("DELETE FROM notes_fts WHERE note_id = ?1", params![note_id])?;
        conn.execute("DELETE FROM note_revisions WHERE note_id = ?1", params![note_id])?;
        conn.execute(
            "INSERT OR REPLACE INTO deleted_tombstones (id, deleted_at) VALUES (?1, ?2)",
            params![note_id, now],
        )?;
        Ok(())
    }

    fn purge_old_trash(&mut self, retention_days: u16) -> Result<usize, StorageError> {
        let now = Utc::now().timestamp_millis();
        let cutoff = now - i64::from(retention_days) * 86_400_000;
        let conn = self
            .conn
            .lock()
            .map_err(|_| StorageError::Backend("DB mutex poisoned".into()))?;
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

    fn list_revisions(&self, note_id: &str) -> Vec<NoteRevision> {
        let Ok(conn) = self.conn.lock() else {
            return Vec::new();
        };
        let Ok(mut stmt) = conn.prepare(
            "SELECT id, note_id, title, body, created_at, origin
             FROM note_revisions WHERE note_id = ?1 ORDER BY created_at DESC LIMIT 30",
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

    fn add_revision(&mut self, rev: NoteRevision) -> Result<(), StorageError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| StorageError::Backend("DB mutex poisoned".into()))?;
        conn.execute(
            "INSERT OR REPLACE INTO note_revisions (id, note_id, title, body, created_at, origin)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![rev.id, rev.note_id, rev.title, rev.body, rev.created_at, rev.origin],
        )?;
        Ok(())
    }

    fn fts5_search(&self, query: &str) -> Result<Vec<FtsHit>, StorageError> {
        let safe = sanitize_fts_query(query);
        if safe.is_empty() {
            return Ok(Vec::new());
        }
        let conn = self
            .conn
            .lock()
            .map_err(|_| StorageError::Backend("DB mutex poisoned".into()))?;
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

    fn enqueue_stt_job(&mut self, job: SttJob) -> Result<(), StorageError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| StorageError::Backend("DB mutex poisoned".into()))?;
        conn.execute(
            "INSERT OR REPLACE INTO stt_jobs (id, note_id, encrypted_audio_blob, mode, attempts, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                job.id, job.note_id, job.encrypted_audio_blob, job.mode,
                i64::from(job.attempts), job.created_at,
            ],
        )?;
        Ok(())
    }

    fn list_pending_stt_jobs(&self) -> Vec<SttJob> {
        let Ok(conn) = self.conn.lock() else {
            return Vec::new();
        };
        let Ok(mut stmt) = conn.prepare(
            "SELECT id, note_id, encrypted_audio_blob, mode, attempts, created_at
             FROM stt_jobs ORDER BY created_at ASC",
        ) else {
            return Vec::new();
        };
        stmt.query_map([], |row| {
            Ok(SttJob {
                id: row.get(0)?,
                note_id: row.get(1)?,
                encrypted_audio_blob: row.get(2)?,
                mode: row.get(3)?,
                attempts: row.get::<_, i64>(4)?.max(0) as u32,
                created_at: row.get(5)?,
            })
        })
        .map(|rows| rows.filter_map(Result::ok).collect())
        .unwrap_or_default()
    }

    fn complete_stt_job(&mut self, job_id: &str) -> Result<(), StorageError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| StorageError::Backend("DB mutex poisoned".into()))?;
        conn.execute("DELETE FROM stt_jobs WHERE id = ?1", params![job_id])?;
        Ok(())
    }

    fn list_tombstones(&self) -> Vec<(String, i64)> {
        let Ok(conn) = self.conn.lock() else {
            return Vec::new();
        };
        let Ok(mut stmt) = conn.prepare("SELECT id, deleted_at FROM deleted_tombstones") else {
            return Vec::new();
        };
        stmt.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)))
            .map(|rows| rows.filter_map(Result::ok).collect())
            .unwrap_or_default()
    }

    fn record_tombstone(&mut self, id: &str, deleted_at: i64) -> Result<(), StorageError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| StorageError::Backend("DB mutex poisoned".into()))?;
        conn.execute(
            "INSERT OR REPLACE INTO deleted_tombstones (id, deleted_at) VALUES (?1, ?2)",
            params![id, deleted_at],
        )?;
        Ok(())
    }

    fn remove_tombstone(&mut self, id: &str) -> Result<(), StorageError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| StorageError::Backend("DB mutex poisoned".into()))?;
        conn.execute("DELETE FROM deleted_tombstones WHERE id = ?1", params![id])?;
        Ok(())
    }

    fn snapshot_to(&self, destination: &Path) -> Result<(), StorageError> {
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent).map_err(|e| StorageError::Backend(e.to_string()))?;
        }
        if destination.exists() {
            fs::remove_file(destination).map_err(|e| StorageError::Backend(e.to_string()))?;
        }
        let conn = self
            .conn
            .lock()
            .map_err(|_| StorageError::Backend("DB mutex poisoned".into()))?;
        conn.execute("VACUUM INTO ?1", params![destination.to_string_lossy().as_ref()])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persists_notes_and_runs_fts5_search() {
        let mut store = SqliteNoteStore::open_in_memory().unwrap();
        let nb = store.list_notebooks().remove(0);
        let mut note = Note::new_text(nb.id, "Квантовая заметка", false);
        note.body_smart = "Исследование алгоритма Argon2id и FTS5 индексации".into();
        let note_id = note.id.clone();
        store.upsert_note(note).unwrap();

        let hits = store.fts5_search("Argon2id").unwrap();
        assert!(hits.iter().any(|h| h.note_id == note_id));
    }
}
