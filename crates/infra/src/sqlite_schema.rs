use rusqlite::Row;
use std::collections::BTreeMap;
use voicenote_core::{MarkupLanguage, Note, Notebook, Resource, SttStatus, SyncState};

pub const MIGRATION_V1_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS schema_migrations (
    version INTEGER PRIMARY KEY,
    applied_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS notebooks (
    id TEXT PRIMARY KEY,
    parent_id TEXT,
    title TEXT NOT NULL,
    is_default_voice INTEGER NOT NULL DEFAULT 0,
    is_default_tasks INTEGER NOT NULL DEFAULT 0,
    user_created_time INTEGER NOT NULL,
    user_updated_time INTEGER NOT NULL,
    rev INTEGER NOT NULL DEFAULT 1,
    seq INTEGER NOT NULL DEFAULT 1
);

CREATE TABLE IF NOT EXISTS notes (
    id TEXT PRIMARY KEY,
    folder_id TEXT NOT NULL,
    title TEXT NOT NULL,
    body_smart TEXT NOT NULL,
    body_verbatim TEXT NOT NULL,
    markup_language INTEGER NOT NULL DEFAULT 1,
    is_todo INTEGER NOT NULL DEFAULT 0,
    todo_completed INTEGER,
    todo_due INTEGER,
    todo_repeat TEXT,
    todo_priority INTEGER NOT NULL DEFAULT 0,
    is_starred INTEGER NOT NULL DEFAULT 0,
    is_trashed INTEGER NOT NULL DEFAULT 0,
    trashed_at INTEGER,
    is_conflict INTEGER NOT NULL DEFAULT 0,
    sync_state TEXT NOT NULL DEFAULT 'PendingUpload',
    stt_status TEXT NOT NULL DEFAULT 'Ready',
    audio_duration_secs INTEGER NOT NULL DEFAULT 0,
    tags_json TEXT NOT NULL DEFAULT '[]',
    resources_json TEXT NOT NULL DEFAULT '[]',
    source_note_ids_json TEXT NOT NULL DEFAULT '[]',
    user_created_time INTEGER NOT NULL,
    user_updated_time INTEGER NOT NULL,
    extra_meta_json TEXT NOT NULL DEFAULT '{}',
    rev INTEGER NOT NULL DEFAULT 1,
    seq INTEGER NOT NULL DEFAULT 1,
    audio_blob_id TEXT
);

CREATE TABLE IF NOT EXISTS note_revisions (
    id TEXT PRIMARY KEY,
    note_id TEXT NOT NULL,
    title TEXT NOT NULL,
    body TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    origin TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS stt_jobs (
    id TEXT PRIMARY KEY,
    note_id TEXT NOT NULL,
    encrypted_audio_blob TEXT NOT NULL,
    mode TEXT NOT NULL,
    attempts INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL
);

CREATE VIRTUAL TABLE IF NOT EXISTS notes_fts USING fts5(
    note_id UNINDEXED,
    title,
    body_smart,
    body_verbatim,
    tags,
    tokenize='unicode61'
);

CREATE TABLE IF NOT EXISTS deleted_tombstones (
    id TEXT PRIMARY KEY,
    deleted_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_notes_folder ON notes(folder_id);
CREATE INDEX IF NOT EXISTS idx_notes_updated ON notes(user_updated_time DESC);
CREATE INDEX IF NOT EXISTS idx_revisions_note ON note_revisions(note_id, created_at DESC);
"#;

/// Escapes arbitrary user input into safe FTS5 prefix tokens to prevent syntax injection.
pub fn sanitize_fts_query(raw: &str) -> String {
    raw.split_whitespace()
        .map(|tok| {
            let cleaned: String = tok
                .chars()
                .filter(|c| c.is_alphanumeric() || *c == '_' || *c == '-')
                .collect();
            if cleaned.is_empty() {
                String::new()
            } else {
                format!("\"{cleaned}\"*")
            }
        })
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn sync_state_to_str(state: SyncState) -> &'static str {
    match state {
        SyncState::Synced => "Synced",
        SyncState::PendingUpload => "PendingUpload",
        SyncState::Conflict => "Conflict",
    }
}

pub fn str_to_sync_state(raw: &str) -> SyncState {
    match raw {
        "Synced" => SyncState::Synced,
        "Conflict" => SyncState::Conflict,
        _ => SyncState::PendingUpload,
    }
}

pub fn stt_status_to_str(status: SttStatus) -> &'static str {
    match status {
        SttStatus::Ready => "Ready",
        SttStatus::Queued => "Queued",
        SttStatus::Processing => "Processing",
        SttStatus::OfflineDraft => "OfflineDraft",
    }
}

pub fn str_to_stt_status(raw: &str) -> SttStatus {
    match raw {
        "Queued" => SttStatus::Queued,
        "Processing" => SttStatus::Processing,
        "OfflineDraft" => SttStatus::OfflineDraft,
        _ => SttStatus::Ready,
    }
}

pub fn row_to_notebook(row: &Row<'_>) -> rusqlite::Result<Notebook> {
    Ok(Notebook {
        id: row.get(0)?,
        parent_id: row.get(1)?,
        title: row.get(2)?,
        is_default_voice: row.get::<_, i64>(3)? != 0,
        is_default_tasks: row.get::<_, i64>(8).unwrap_or(0) != 0,
        user_created_time: row.get(4)?,
        user_updated_time: row.get(5)?,
        rev: row.get::<_, i64>(6)?.max(0) as u64,
        seq: row.get::<_, i64>(7)?.max(0) as u64,
    })
}

pub fn row_to_note(row: &Row<'_>) -> rusqlite::Result<Note> {
    let markup = if row.get::<_, i64>(5)? == 2 {
        MarkupLanguage::Html
    } else {
        MarkupLanguage::Markdown
    };
    let tags_json: String = row.get(16)?;
    let res_json: String = row.get(17)?;
    let src_json: String = row.get(18)?;
    let meta_json: String = row.get(21)?;
    Ok(Note {
        id: row.get(0)?,
        folder_id: row.get(1)?,
        title: row.get(2)?,
        body_smart: row.get(3)?,
        body_verbatim: row.get(4)?,
        markup_language: markup,
        is_todo: row.get::<_, i64>(6)? != 0,
        todo_completed: row.get(7)?,
        todo_due: row.get(8)?,
        todo_repeat: row.get(25).ok().flatten(),
        todo_priority: row.get::<_, i64>(26).unwrap_or(0).clamp(0, 3) as u8,
        is_starred: row.get::<_, i64>(9)? != 0,
        is_trashed: row.get::<_, i64>(10)? != 0,
        trashed_at: row.get(11)?,
        is_conflict: row.get::<_, i64>(12)? != 0,
        sync_state: str_to_sync_state(&row.get::<_, String>(13)?),
        stt_status: str_to_stt_status(&row.get::<_, String>(14)?),
        audio_duration_secs: row.get::<_, i64>(15)?.max(0) as u32,
        audio_blob_id: row.get(24).ok().flatten(),
        tags: serde_json::from_str::<Vec<String>>(&tags_json).unwrap_or_default(),
        resources: serde_json::from_str::<Vec<Resource>>(&res_json).unwrap_or_default(),
        source_note_ids: serde_json::from_str::<Vec<String>>(&src_json).unwrap_or_default(),
        user_created_time: row.get(19)?,
        user_updated_time: row.get(20)?,
        extra_meta: serde_json::from_str::<BTreeMap<String, String>>(&meta_json).unwrap_or_default(),
        rev: row.get::<_, i64>(22)?.max(0) as u64,
        seq: row.get::<_, i64>(23)?.max(0) as u64,
    })
}

#[cfg(feature = "sqlcipher")]
pub fn migrate_plaintext_to_sqlcipher(
    db_path: &std::path::Path,
    hex_key: &str,
) -> Result<(), crate::storage::StorageError> {
    use rusqlite::Connection;
    use std::fs;
    use std::io::Read;

    let mut head = [0u8; 16];
    {
        let Ok(mut f) = fs::File::open(db_path) else {
            return Ok(());
        };
        if f.read_exact(&mut head).is_err() {
            return Ok(());
        }
    }
    if &head != b"SQLite format 3\0" {
        return Ok(());
    }
    let enc_tmp = db_path.with_extension("db.enc.tmp");
    let _ = fs::remove_file(&enc_tmp);
    {
        let plain = Connection::open(db_path)?;
        let esc = enc_tmp.to_string_lossy().replace('\'', "''");
        plain.execute_batch(&format!(
            "ATTACH DATABASE '{esc}' AS encrypted KEY \"x'{hex_key}'\";
             SELECT sqlcipher_export('encrypted');
             DETACH DATABASE encrypted;"
        ))?;
    }
    let _ = fs::remove_file(db_path.with_extension("db-wal"));
    let _ = fs::remove_file(db_path.with_extension("db-shm"));
    fs::rename(&enc_tmp, db_path)
        .map_err(|e| crate::storage::StorageError::Backend(e.to_string()))?;
    Ok(())
}
