use rusqlite::{params, Connection};
use voicenote_core::{AiCustomCommand, AiStudioMessage, AiStudioPrefs, AiStudioSession};

use crate::storage::StorageError;

pub const MIGRATION_AI_STUDIO_V4_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS ai_studio_sessions (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    section_key TEXT NOT NULL DEFAULT 'free',
    engine_key TEXT NOT NULL DEFAULT 'flash',
    messages_json TEXT NOT NULL DEFAULT '[]'
);
CREATE TABLE IF NOT EXISTS ai_custom_commands (
    id TEXT PRIMARY KEY,
    label TEXT NOT NULL,
    prompt TEXT NOT NULL,
    scope_hint TEXT NOT NULL DEFAULT 'all',
    rev INTEGER NOT NULL DEFAULT 1,
    updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS ai_studio_prefs (
    key TEXT PRIMARY KEY,
    value_json TEXT NOT NULL
);
"#;

pub fn list_ai_sessions_sql(conn: &Connection) -> Vec<AiStudioSession> {
    let mut stmt = match conn.prepare(
        "SELECT id, title, updated_at, section_key, engine_key, messages_json
         FROM ai_studio_sessions ORDER BY updated_at DESC LIMIT 10",
    ) {
        Ok(s) => s,
        Err(_) => return Vec::new(),
    };
    let rows = match stmt.query_map([], |r| {
        let msgs_json: String = r.get(5)?;
        let messages: Vec<AiStudioMessage> = serde_json::from_str(&msgs_json).unwrap_or_default();
        Ok(AiStudioSession {
            id: r.get(0)?,
            title: r.get(1)?,
            updated_at: r.get(2)?,
            section_key: r.get(3)?,
            engine_key: r.get(4)?,
            messages,
        })
    }) {
        Ok(r) => r,
        Err(_) => return Vec::new(),
    };
    rows.filter_map(Result::ok).collect()
}

pub fn upsert_ai_session_sql(
    conn: &Connection,
    session: &AiStudioSession,
) -> Result<(), StorageError> {
    let msgs_json = serde_json::to_string(&session.messages)?;
    conn.execute(
        "INSERT INTO ai_studio_sessions (id, title, updated_at, section_key, engine_key, messages_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(id) DO UPDATE SET
           title = excluded.title,
           updated_at = excluded.updated_at,
           section_key = excluded.section_key,
           engine_key = excluded.engine_key,
           messages_json = excluded.messages_json",
        params![
            session.id,
            session.title,
            session.updated_at,
            session.section_key,
            session.engine_key,
            msgs_json
        ],
    )?;
    // Keep only the latest 10 sessions to keep DB compact.
    let _ = conn.execute(
        "DELETE FROM ai_studio_sessions WHERE id NOT IN (
            SELECT id FROM ai_studio_sessions ORDER BY updated_at DESC LIMIT 10
        )",
        [],
    );
    Ok(())
}

pub fn delete_ai_session_sql(conn: &Connection, id: &str) -> Result<(), StorageError> {
    conn.execute("DELETE FROM ai_studio_sessions WHERE id = ?1", params![id])?;
    Ok(())
}

pub fn list_ai_custom_commands_sql(conn: &Connection) -> Vec<AiCustomCommand> {
    let mut stmt = match conn.prepare(
        "SELECT id, label, prompt, scope_hint, rev, updated_at
         FROM ai_custom_commands ORDER BY updated_at DESC",
    ) {
        Ok(s) => s,
        Err(_) => return Vec::new(),
    };
    let rows = match stmt.query_map([], |r| {
        Ok(AiCustomCommand {
            id: r.get(0)?,
            label: r.get(1)?,
            prompt: r.get(2)?,
            scope_hint: r.get(3)?,
            rev: r.get::<_, i64>(4)?.max(1) as u64,
            updated_at: r.get(5)?,
        })
    }) {
        Ok(r) => r,
        Err(_) => return Vec::new(),
    };
    rows.filter_map(Result::ok).collect()
}

pub fn upsert_ai_custom_command_sql(
    conn: &Connection,
    cmd: &AiCustomCommand,
) -> Result<(), StorageError> {
    conn.execute(
        "INSERT INTO ai_custom_commands (id, label, prompt, scope_hint, rev, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(id) DO UPDATE SET
           label = excluded.label,
           prompt = excluded.prompt,
           scope_hint = excluded.scope_hint,
           rev = excluded.rev,
           updated_at = excluded.updated_at",
        params![
            cmd.id,
            cmd.label,
            cmd.prompt,
            cmd.scope_hint,
            cmd.rev as i64,
            cmd.updated_at
        ],
    )?;
    Ok(())
}

pub fn delete_ai_custom_command_sql(conn: &Connection, id: &str) -> Result<(), StorageError> {
    conn.execute("DELETE FROM ai_custom_commands WHERE id = ?1", params![id])?;
    Ok(())
}

pub fn load_ai_studio_prefs_sql(conn: &Connection) -> AiStudioPrefs {
    let raw: Result<String, _> = conn.query_row(
        "SELECT value_json FROM ai_studio_prefs WHERE key = 'default'",
        [],
        |r| r.get(0),
    );
    match raw {
        Ok(json) => serde_json::from_str(&json).unwrap_or_default(),
        Err(_) => AiStudioPrefs::default(),
    }
}

pub fn save_ai_studio_prefs_sql(
    conn: &Connection,
    prefs: &AiStudioPrefs,
) -> Result<(), StorageError> {
    let json = serde_json::to_string(prefs)?;
    conn.execute(
        "INSERT INTO ai_studio_prefs (key, value_json) VALUES ('default', ?1)
         ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json",
        params![json],
    )?;
    Ok(())
}
