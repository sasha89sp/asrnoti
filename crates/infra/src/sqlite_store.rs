use crate::sqlite_cache::StoreCache;
use crate::sqlite_notes::{
    delete_note_permanently_sql, fts5_search_sql, list_notes_sql, list_revisions_sql,
    prune_revisions_older_than_sql, purge_old_trash_sql, upsert_note_sql,
};
use crate::sqlite_schema::{row_to_notebook, MIGRATION_V1_SQL};
use crate::storage::{
    starter_workspace_seed, FtsHit, NoteStore, StorageError, CURRENT_SCHEMA_VERSION,
};
use chrono::Utc;
use rusqlite::{params, Connection};
use std::fs;
use std::path::Path;
use std::sync::Mutex;
use voicenote_core::{
    ActionHistory, Note, NoteRevision, NoteUndoEntry, Notebook, SheetUndoStack, SttJob,
};

/// Persistent SQLite/SQLCipher note repository with FTS5 full-text search, RAM cache, and safe snapshots.
pub struct SqliteNoteStore {
    conn: Mutex<Connection>,
    cache: Mutex<StoreCache>,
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

    pub fn open_with_retry(db_path: &Path, encryption_key_hex: Option<&str>, attempts: usize) -> Result<Self, StorageError> {
        let max_try = attempts.max(1);
        let mut last_err = None;
        for idx in 0..max_try {
            match Self::open(db_path, encryption_key_hex) {
                Ok(store) => return Ok(store),
                Err(err) => {
                    last_err = Some(err);
                    if idx + 1 < max_try {
                        std::thread::sleep(std::time::Duration::from_millis(150));
                    }
                }
            }
        }
        Err(last_err.unwrap_or_else(|| StorageError::Backend("SQLite open failed".into())))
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
        conn.execute_batch(crate::sqlite_tables::MIGRATION_TABLES_V2_SQL)?;
        conn.execute_batch(crate::sqlite_history::MIGRATION_HISTORY_V3_SQL)?;
        conn.execute_batch(crate::sqlite_ai_studio::MIGRATION_AI_STUDIO_V4_SQL)?;
        let _ = conn.execute("ALTER TABLE notes ADD COLUMN audio_blob_id TEXT", []);
        let _ = conn.execute("ALTER TABLE notes ADD COLUMN todo_repeat TEXT", []);
        let _ = conn.execute(
            "ALTER TABLE notes ADD COLUMN todo_priority INTEGER NOT NULL DEFAULT 0",
            [],
        );
        let _ = conn.execute(
            "ALTER TABLE notebooks ADD COLUMN is_default_tasks INTEGER NOT NULL DEFAULT 0",
            [],
        );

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
            cache: Mutex::new(StoreCache::default()),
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

    fn lock_conn(&self) -> Result<std::sync::MutexGuard<'_, Connection>, StorageError> {
        self.conn.lock().map_err(|_| StorageError::Backend("DB mutex poisoned".into()))
    }
}

impl NoteStore for SqliteNoteStore {
    fn list_notebooks(&self) -> Vec<Notebook> {
        if let Ok(c) = self.cache.lock() {
            if let Some(cached) = &c.notebooks { return cached.clone(); }
        }
        let loaded: Vec<Notebook> = {
            let Ok(conn) = self.conn.lock() else { return Vec::new(); };
            let Ok(mut stmt) = conn.prepare(
                "SELECT id, parent_id, title, is_default_voice, user_created_time, user_updated_time, rev, seq, is_default_tasks
                 FROM notebooks ORDER BY user_created_time ASC",
            ) else { return Vec::new(); };
            stmt.query_map([], row_to_notebook).map(|r| r.filter_map(Result::ok).collect()).unwrap_or_default()
        };
        if let Ok(mut c) = self.cache.lock() { c.notebooks = Some(loaded.clone()); }
        loaded
    }

    fn list_notes(&self) -> Vec<Note> {
        if let Ok(c) = self.cache.lock() {
            if let Some(cached) = &c.notes { return cached.clone(); }
        }
        let loaded = self.conn.lock().map(|conn| list_notes_sql(&conn)).unwrap_or_default();
        if let Ok(mut c) = self.cache.lock() { c.notes = Some(loaded.clone()); }
        loaded
    }

    fn get_note(&self, note_id: &str) -> Option<Note> {
        if let Ok(c) = self.cache.lock() {
            if c.notes.is_some() { return c.get_note(note_id); }
        }
        self.list_notes().into_iter().find(|n| n.id == note_id)
    }

    fn upsert_notebook(&mut self, nb: Notebook) -> Result<(), StorageError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| StorageError::Backend("DB mutex poisoned".into()))?;
        if nb.is_default_voice {
            conn.execute("UPDATE notebooks SET is_default_voice = 0", [])?;
        }
        if nb.is_default_tasks {
            conn.execute("UPDATE notebooks SET is_default_tasks = 0", [])?;
        }
        conn.execute(
            "INSERT INTO notebooks (id, parent_id, title, is_default_voice, is_default_tasks, user_created_time, user_updated_time, rev, seq)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(id) DO UPDATE SET
               parent_id = excluded.parent_id,
               title = excluded.title,
               is_default_voice = excluded.is_default_voice,
               is_default_tasks = excluded.is_default_tasks,
               user_updated_time = excluded.user_updated_time,
               rev = excluded.rev,
               seq = excluded.seq",
            params![
                nb.id, nb.parent_id, nb.title, i64::from(nb.is_default_voice), i64::from(nb.is_default_tasks),
                nb.user_created_time, nb.user_updated_time, nb.rev as i64, nb.seq as i64,
            ],
        )?;
        if let Ok(mut c) = self.cache.lock() { c.notebooks = None; c.bump_rev(); }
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
        if let Ok(mut c) = self.cache.lock() { c.notebooks = None; c.bump_rev(); }
        Ok(())
    }

    fn set_default_voice_notebook(&mut self, notebook_id: &str) -> Result<(), StorageError> {
        let conn = self.conn.lock().map_err(|_| StorageError::Backend("DB mutex poisoned".into()))?;
        conn.execute("UPDATE notebooks SET is_default_voice = 0", [])?;
        let changed = conn.execute("UPDATE notebooks SET is_default_voice = 1, seq = seq + 1 WHERE id = ?1", params![notebook_id])?;
        if changed == 0 { return Err(StorageError::NotFound(notebook_id.to_string())); }
        if let Ok(mut c) = self.cache.lock() { c.notebooks = None; c.bump_rev(); }
        Ok(())
    }

    fn set_default_tasks_notebook(&mut self, notebook_id: &str) -> Result<(), StorageError> {
        let conn = self.conn.lock().map_err(|_| StorageError::Backend("DB mutex poisoned".into()))?;
        conn.execute("UPDATE notebooks SET is_default_tasks = 0", [])?;
        let changed = conn.execute("UPDATE notebooks SET is_default_tasks = 1, seq = seq + 1 WHERE id = ?1", params![notebook_id])?;
        if changed == 0 { return Err(StorageError::NotFound(notebook_id.to_string())); }
        if let Ok(mut c) = self.cache.lock() { c.notebooks = None; c.bump_rev(); }
        Ok(())
    }

    fn delete_notebook(&mut self, notebook_id: &str) -> Result<(), StorageError> {
        let conn = self.conn.lock().map_err(|_| StorageError::Backend("DB mutex poisoned".into()))?;
        let count: i64 = conn.query_row("SELECT COUNT(*) FROM notebooks", [], |r| r.get(0))?;
        if count <= 1 { return Err(StorageError::LastNotebookProtected); }
        let fallback_id: String = conn.query_row("SELECT id FROM notebooks WHERE id != ?1 ORDER BY user_created_time ASC LIMIT 1", params![notebook_id], |r| r.get(0))?;
        conn.execute("UPDATE notes SET folder_id = ?1 WHERE folder_id = ?2 OR folder_id IN (SELECT id FROM notebooks WHERE parent_id = ?2)", params![fallback_id, notebook_id])?;
        conn.execute("DELETE FROM notebooks WHERE id = ?1 OR parent_id = ?1", params![notebook_id])?;
        if let Ok(mut c) = self.cache.lock() { c.notebooks = None; c.notes = None; c.bump_rev(); }
        Ok(())
    }

    fn upsert_note(&mut self, note: Note) -> Result<(), StorageError> {
        {
            let conn = self.conn.lock().map_err(|_| StorageError::Backend("DB mutex poisoned".into()))?;
            upsert_note_sql(&conn, &note)?;
        }
        if let Ok(mut c) = self.cache.lock() { c.upsert_note_cached(note); }
        Ok(())
    }

    fn delete_note_permanently(&mut self, note_id: &str) -> Result<(), StorageError> {
        {
            let conn = self.conn.lock().map_err(|_| StorageError::Backend("DB mutex poisoned".into()))?;
            let _ = crate::sqlite_history::delete_note_undo_sql(&conn, note_id);
            delete_note_permanently_sql(&conn, note_id)?;
        }
        if let Ok(mut c) = self.cache.lock() { c.remove_note_cached(note_id); }
        Ok(())
    }

    fn purge_old_trash(&mut self, retention_days: u16) -> Result<usize, StorageError> {
        let deleted = {
            let conn = self.conn.lock().map_err(|_| StorageError::Backend("DB mutex poisoned".into()))?;
            purge_old_trash_sql(&conn, retention_days)?
        };
        if deleted > 0 {
            if let Ok(mut c) = self.cache.lock() { c.notes = None; c.bump_rev(); }
        }
        Ok(deleted)
    }

    fn list_revisions(&self, note_id: &str) -> Vec<NoteRevision> {
        let Ok(conn) = self.conn.lock() else {
            return Vec::new();
        };
        list_revisions_sql(&conn, note_id)
    }

    fn add_revision(&mut self, rev: NoteRevision) -> Result<(), StorageError> {
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT OR REPLACE INTO note_revisions (id, note_id, title, body, created_at, origin)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![rev.id, rev.note_id, rev.title, rev.body, rev.created_at, rev.origin],
        )?;
        Ok(())
    }

    fn prune_revisions_older_than(&mut self, retention_days: u16) -> Result<usize, StorageError> {
        let conn = self.lock_conn()?;
        prune_revisions_older_than_sql(&conn, retention_days)
    }

    fn fts5_search(&self, query: &str) -> Result<Vec<FtsHit>, StorageError> {
        let conn = self.lock_conn()?;
        fts5_search_sql(&conn, query)
    }

    fn enqueue_stt_job(&mut self, job: SttJob) -> Result<(), StorageError> {
        self.lock_conn()?.execute(
            "INSERT OR REPLACE INTO stt_jobs (id, note_id, encrypted_audio_blob, mode, attempts, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![job.id, job.note_id, job.encrypted_audio_blob, job.mode, i64::from(job.attempts), job.created_at],
        )?;
        Ok(())
    }

    fn list_pending_stt_jobs(&self) -> Vec<SttJob> {
        let Ok(conn) = self.conn.lock() else { return Vec::new(); };
        let Ok(mut stmt) = conn.prepare(
            "SELECT id, note_id, encrypted_audio_blob, mode, attempts, created_at FROM stt_jobs ORDER BY created_at ASC",
        ) else { return Vec::new(); };
        stmt.query_map([], |row| {
            Ok(SttJob {
                id: row.get(0)?, note_id: row.get(1)?, encrypted_audio_blob: row.get(2)?,
                mode: row.get(3)?, attempts: row.get::<_, i64>(4)?.max(0) as u32, created_at: row.get(5)?,
            })
        })
        .map(|rows| rows.filter_map(Result::ok).collect())
        .unwrap_or_default()
    }

    fn complete_stt_job(&mut self, job_id: &str) -> Result<(), StorageError> {
        self.lock_conn()?.execute("DELETE FROM stt_jobs WHERE id = ?1", params![job_id])?;
        Ok(())
    }

    fn list_tombstones(&self) -> Vec<(String, i64)> {
        let Ok(conn) = self.conn.lock() else { return Vec::new(); };
        let Ok(mut stmt) = conn.prepare("SELECT id, deleted_at FROM deleted_tombstones") else { return Vec::new(); };
        stmt.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)))
            .map(|rows| rows.filter_map(Result::ok).collect())
            .unwrap_or_default()
    }

    fn record_tombstone(&mut self, id: &str, deleted_at: i64) -> Result<(), StorageError> {
        self.lock_conn()?.execute(
            "INSERT OR REPLACE INTO deleted_tombstones (id, deleted_at) VALUES (?1, ?2)",
            params![id, deleted_at],
        )?;
        Ok(())
    }

    fn remove_tombstone(&mut self, id: &str) -> Result<(), StorageError> {
        self.lock_conn()?.execute("DELETE FROM deleted_tombstones WHERE id = ?1", params![id])?;
        Ok(())
    }

    fn list_workbooks(&self) -> Vec<voicenote_core::Workbook> {
        if let Ok(c) = self.cache.lock() {
            if let Some(cached) = &c.workbooks { return cached.clone(); }
        }
        let loaded = self.conn.lock().map(|c| crate::sqlite_tables::list_workbooks_sql(&c)).unwrap_or_default();
        if let Ok(mut c) = self.cache.lock() { c.workbooks = Some(loaded.clone()); }
        loaded
    }

    fn upsert_workbook(&mut self, wb: voicenote_core::Workbook) -> Result<(), StorageError> {
        {
            let conn = self.conn.lock().map_err(|_| StorageError::Backend("DB mutex poisoned".into()))?;
            crate::sqlite_tables::upsert_workbook_sql(&conn, &wb)?;
        }
        if let Ok(mut c) = self.cache.lock() { c.workbooks = None; c.bump_rev(); }
        Ok(())
    }

    fn delete_workbook_permanently(&mut self, workbook_id: &str) -> Result<(), StorageError> {
        {
            let conn = self.conn.lock().map_err(|_| StorageError::Backend("DB mutex poisoned".into()))?;
            crate::sqlite_tables::delete_workbook_permanently_sql(&conn, workbook_id)?;
        }
        if let Ok(mut c) = self.cache.lock() { c.remove_workbook_cached(workbook_id); }
        Ok(())
    }

    fn list_sheets(&self, workbook_id: Option<&str>) -> Vec<voicenote_core::Sheet> {
        if let Ok(c) = self.cache.lock() {
            if let Some(all) = &c.sheets {
                return match workbook_id {
                    Some(wb) => all.iter().filter(|s| s.workbook_id == wb).cloned().collect(),
                    None => all.clone(),
                };
            }
        }
        let loaded = self.conn.lock().map(|c| crate::sqlite_tables::list_sheets_sql(&c, None)).unwrap_or_default();
        if let Ok(mut c) = self.cache.lock() { c.sheets = Some(loaded.clone()); }
        match workbook_id {
            Some(wb) => loaded.into_iter().filter(|s| s.workbook_id == wb).collect(),
            None => loaded,
        }
    }

    fn get_sheet(&self, sheet_id: &str) -> Option<voicenote_core::Sheet> {
        if let Ok(c) = self.cache.lock() {
            if c.sheets.is_some() { return c.get_sheet(sheet_id); }
        }
        self.list_sheets(None).into_iter().find(|s| s.id == sheet_id)
    }

    fn cache_stats(&self) -> (usize, usize, u64) {
        self.cache.lock().map(|c| c.stats()).unwrap_or((0, 0, 0))
    }

    fn upsert_sheet(&mut self, sheet: voicenote_core::Sheet, wb_title: &str, wb_trashed: bool) -> Result<(), StorageError> {
        let is_trashed = wb_trashed || sheet.deleted_at.is_some();
        let plan = self.cache.lock().ok().map(|c| c.plan_sheet_fts(&sheet, wb_title, is_trashed));
        {
            let conn = self.conn.lock().map_err(|_| StorageError::Backend("DB mutex poisoned".into()))?;
            crate::sqlite_tables::upsert_sheet_with_plan_sql(&conn, &sheet, wb_title, wb_trashed, plan)?;
        }
        if let Ok(mut c) = self.cache.lock() { c.upsert_sheet_cached(sheet, wb_title, is_trashed); }
        Ok(())
    }

    fn delete_sheet_permanently(&mut self, sheet_id: &str) -> Result<(), StorageError> {
        {
            let conn = self.conn.lock().map_err(|_| StorageError::Backend("DB mutex poisoned".into()))?;
            let _ = crate::sqlite_history::delete_sheet_undo_sql(&conn, sheet_id);
            crate::sqlite_tables::delete_sheet_permanently_sql(&conn, sheet_id)?;
        }
        if let Ok(mut c) = self.cache.lock() { c.remove_sheet_cached(sheet_id); }
        Ok(())
    }

    fn list_sheet_revisions(&self, sheet_id: &str) -> Vec<voicenote_core::SheetRevision> {
        self.conn.lock().map(|c| crate::sqlite_tables::list_sheet_revisions_sql(&c, sheet_id)).unwrap_or_default()
    }

    fn add_sheet_revision(&mut self, rev: voicenote_core::SheetRevision) -> Result<(), StorageError> {
        let conn = self.conn.lock().map_err(|_| StorageError::Backend("DB mutex poisoned".into()))?;
        crate::sqlite_tables::add_sheet_revision_sql(&conn, &rev)
    }

    fn list_ai_profiles(&self) -> Vec<voicenote_core::AiParsingProfile> {
        self.conn.lock().map(|c| crate::sqlite_tables::list_ai_profiles_sql(&c)).unwrap_or_default()
    }

    fn upsert_ai_profile(&mut self, profile: voicenote_core::AiParsingProfile) -> Result<(), StorageError> {
        let conn = self.conn.lock().map_err(|_| StorageError::Backend("DB mutex poisoned".into()))?;
        crate::sqlite_tables::upsert_ai_profile_sql(&conn, &profile)
    }

    fn delete_ai_profile(&mut self, profile_id: &str) -> Result<(), StorageError> {
        let conn = self.conn.lock().map_err(|_| StorageError::Backend("DB mutex poisoned".into()))?;
        crate::sqlite_tables::delete_ai_profile_sql(&conn, profile_id)
    }

    fn global_fts_search(
        &self,
        query: &str,
        scope: voicenote_core::GlobalSearchScope,
    ) -> Result<Vec<voicenote_core::GlobalSearchResult>, StorageError> {
        let conn = self.conn.lock().map_err(|_| StorageError::Backend("DB mutex poisoned".into()))?;
        crate::sqlite_global_search::global_fts_search_sql(&conn, query, scope)
    }

    fn load_action_history(&self) -> ActionHistory { self.conn.lock().map(|c| crate::sqlite_history::load_action_history_sql(&c)).unwrap_or_default() }
    fn save_action_history(&mut self, history: &ActionHistory) -> Result<(), StorageError> { let c = self.conn.lock().map_err(|_| StorageError::Backend("DB mutex poisoned".into()))?; crate::sqlite_history::save_action_history_sql(&c, history) }
    fn load_note_undo(&self, note_id: &str) -> NoteUndoEntry { self.conn.lock().map(|c| crate::sqlite_history::load_note_undo_sql(&c, note_id)).unwrap_or_default() }
    fn save_note_undo(&mut self, note_id: &str, entry: &NoteUndoEntry) -> Result<(), StorageError> { let c = self.conn.lock().map_err(|_| StorageError::Backend("DB mutex poisoned".into()))?; crate::sqlite_history::save_note_undo_sql(&c, note_id, entry) }
    fn load_sheet_undo(&self, sheet_id: &str) -> SheetUndoStack { self.conn.lock().map(|c| crate::sqlite_history::load_sheet_undo_sql(&c, sheet_id)).unwrap_or_default() }
    fn save_sheet_undo(&mut self, sheet_id: &str, stack: &SheetUndoStack) -> Result<(), StorageError> { let c = self.conn.lock().map_err(|_| StorageError::Backend("DB mutex poisoned".into()))?; crate::sqlite_history::save_sheet_undo_sql(&c, sheet_id, stack) }
    fn list_ai_sessions(&self) -> Vec<voicenote_core::AiStudioSession> { self.conn.lock().map(|c| crate::sqlite_ai_studio::list_ai_sessions_sql(&c)).unwrap_or_default() }
    fn upsert_ai_session(&mut self, session: &voicenote_core::AiStudioSession) -> Result<(), StorageError> { let c = self.conn.lock().map_err(|_| StorageError::Backend("DB mutex poisoned".into()))?; crate::sqlite_ai_studio::upsert_ai_session_sql(&c, session) }
    fn delete_ai_session(&mut self, session_id: &str) -> Result<(), StorageError> { let c = self.conn.lock().map_err(|_| StorageError::Backend("DB mutex poisoned".into()))?; crate::sqlite_ai_studio::delete_ai_session_sql(&c, session_id) }
    fn list_ai_custom_commands(&self) -> Vec<voicenote_core::AiCustomCommand> { self.conn.lock().map(|c| crate::sqlite_ai_studio::list_ai_custom_commands_sql(&c)).unwrap_or_default() }
    fn upsert_ai_custom_command(&mut self, cmd: &voicenote_core::AiCustomCommand) -> Result<(), StorageError> { let c = self.conn.lock().map_err(|_| StorageError::Backend("DB mutex poisoned".into()))?; crate::sqlite_ai_studio::upsert_ai_custom_command_sql(&c, cmd) }
    fn delete_ai_custom_command(&mut self, cmd_id: &str) -> Result<(), StorageError> { let c = self.conn.lock().map_err(|_| StorageError::Backend("DB mutex poisoned".into()))?; crate::sqlite_ai_studio::delete_ai_custom_command_sql(&c, cmd_id) }
    fn load_ai_studio_prefs(&self) -> voicenote_core::AiStudioPrefs { self.conn.lock().map(|c| crate::sqlite_ai_studio::load_ai_studio_prefs_sql(&c)).unwrap_or_default() }
    fn save_ai_studio_prefs(&mut self, prefs: &voicenote_core::AiStudioPrefs) -> Result<(), StorageError> { let c = self.conn.lock().map_err(|_| StorageError::Backend("DB mutex poisoned".into()))?; crate::sqlite_ai_studio::save_ai_studio_prefs_sql(&c, prefs) }

    fn checkpoint_and_flush(&self) -> Result<(), StorageError> {
        let conn = self.conn.lock().map_err(|_| StorageError::Backend("DB mutex poisoned".into()))?;
        let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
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
