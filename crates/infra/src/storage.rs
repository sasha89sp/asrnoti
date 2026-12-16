use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::path::Path;
use thiserror::Error;
use voicenote_core::{
    ActionHistory, MarkupLanguage, Note, NoteRevision, NoteUndoEntry, Notebook, SheetUndoStack,
    SttJob, SttStatus, SyncState,
};

pub const CURRENT_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("Item not found: {0}")]
    NotFound(String),
    #[error("Cannot delete the last remaining notebook")]
    LastNotebookProtected,
    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("Serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("Storage error: {0}")]
    Backend(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultMeta {
    pub vault_id: String,
    pub rev: u64,
    pub seq: u64,
    pub kdf_salt_hex: String,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupManifest {
    pub file_name: String,
    pub created_at_ms: i64,
    pub size_bytes: u64,
    pub uploaded_to_webdav: bool,
    pub schema_version: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FtsHit {
    pub note_id: String,
    pub snippet: String,
}

pub trait NoteStore: Send + Sync {
    fn list_notebooks(&self) -> Vec<Notebook>;
    fn list_notes(&self) -> Vec<Note>;
    fn get_note(&self, note_id: &str) -> Option<Note> {
        self.list_notes().into_iter().find(|n| n.id == note_id)
    }
    fn upsert_notebook(&mut self, notebook: Notebook) -> Result<(), StorageError>;
    fn rename_notebook(&mut self, notebook_id: &str, new_title: &str) -> Result<(), StorageError>;
    fn set_default_voice_notebook(&mut self, notebook_id: &str) -> Result<(), StorageError>;
    fn set_default_tasks_notebook(&mut self, notebook_id: &str) -> Result<(), StorageError>;
    fn delete_notebook(&mut self, notebook_id: &str) -> Result<(), StorageError>;
    fn upsert_note(&mut self, note: Note) -> Result<(), StorageError>;
    fn delete_note_permanently(&mut self, note_id: &str) -> Result<(), StorageError>;
    fn purge_old_trash(&mut self, retention_days: u16) -> Result<usize, StorageError>;
    fn list_revisions(&self, note_id: &str) -> Vec<NoteRevision>;
    fn add_revision(&mut self, revision: NoteRevision) -> Result<(), StorageError>;
    fn prune_revisions_older_than(&mut self, _retention_days: u16) -> Result<usize, StorageError> { Ok(0) }
    fn fts5_search(&self, query: &str) -> Result<Vec<FtsHit>, StorageError>;
    fn enqueue_stt_job(&mut self, job: SttJob) -> Result<(), StorageError>;
    fn list_pending_stt_jobs(&self) -> Vec<SttJob>;
    fn complete_stt_job(&mut self, job_id: &str) -> Result<(), StorageError>;
    fn list_tombstones(&self) -> Vec<(String, i64)>;
    fn record_tombstone(&mut self, id: &str, deleted_at: i64) -> Result<(), StorageError>;
    fn remove_tombstone(&mut self, id: &str) -> Result<(), StorageError>;
    fn list_workbooks(&self) -> Vec<voicenote_core::Workbook>;
    fn upsert_workbook(&mut self, wb: voicenote_core::Workbook) -> Result<(), StorageError>;
    fn delete_workbook_permanently(&mut self, workbook_id: &str) -> Result<(), StorageError>;
    fn list_sheets(&self, workbook_id: Option<&str>) -> Vec<voicenote_core::Sheet>;
    fn get_sheet(&self, sheet_id: &str) -> Option<voicenote_core::Sheet> {
        self.list_sheets(None).into_iter().find(|s| s.id == sheet_id)
    }
    fn cache_stats(&self) -> (usize, usize, u64) {
        (0, 0, 0)
    }
    fn upsert_sheet(&mut self, sheet: voicenote_core::Sheet, wb_title: &str, wb_trashed: bool) -> Result<(), StorageError>;
    fn delete_sheet_permanently(&mut self, sheet_id: &str) -> Result<(), StorageError>;
    fn list_sheet_revisions(&self, sheet_id: &str) -> Vec<voicenote_core::SheetRevision>;
    fn add_sheet_revision(&mut self, rev: voicenote_core::SheetRevision) -> Result<(), StorageError>;
    fn list_ai_profiles(&self) -> Vec<voicenote_core::AiParsingProfile>;
    fn upsert_ai_profile(&mut self, profile: voicenote_core::AiParsingProfile) -> Result<(), StorageError>;
    fn delete_ai_profile(&mut self, profile_id: &str) -> Result<(), StorageError>;
    fn global_fts_search(
        &self,
        query: &str,
        scope: voicenote_core::GlobalSearchScope,
    ) -> Result<Vec<voicenote_core::GlobalSearchResult>, StorageError>;
    fn load_action_history(&self) -> ActionHistory;
    fn save_action_history(&mut self, history: &ActionHistory) -> Result<(), StorageError>;
    fn load_note_undo(&self, note_id: &str) -> NoteUndoEntry;
    fn save_note_undo(&mut self, note_id: &str, entry: &NoteUndoEntry) -> Result<(), StorageError>;
    fn load_sheet_undo(&self, sheet_id: &str) -> SheetUndoStack;
    fn save_sheet_undo(&mut self, sheet_id: &str, stack: &SheetUndoStack) -> Result<(), StorageError>;
    fn list_ai_sessions(&self) -> Vec<voicenote_core::AiStudioSession>;
    fn upsert_ai_session(&mut self, session: &voicenote_core::AiStudioSession) -> Result<(), StorageError>;
    fn delete_ai_session(&mut self, session_id: &str) -> Result<(), StorageError>;
    fn list_ai_custom_commands(&self) -> Vec<voicenote_core::AiCustomCommand>;
    fn upsert_ai_custom_command(&mut self, cmd: &voicenote_core::AiCustomCommand) -> Result<(), StorageError>;
    fn delete_ai_custom_command(&mut self, cmd_id: &str) -> Result<(), StorageError>;
    fn load_ai_studio_prefs(&self) -> voicenote_core::AiStudioPrefs;
    fn save_ai_studio_prefs(&mut self, prefs: &voicenote_core::AiStudioPrefs) -> Result<(), StorageError>;
    fn checkpoint_and_flush(&self) -> Result<(), StorageError> { Ok(()) }
    fn snapshot_to(&self, destination: &Path) -> Result<(), StorageError>;
}

/// Removes unreferenced files in `UserData/blobs/` (skipping active `streams/` sessions).
pub fn cleanup_orphan_blobs(blobs_dir: &Path, store: &dyn NoteStore) -> usize {
    let Ok(entries) = std::fs::read_dir(blobs_dir) else {
        return 0;
    };
    let mut referenced = std::collections::HashSet::new();
    for note in store.list_notes() {
        if let Some(blob) = &note.audio_blob_id {
            referenced.insert(blob.clone());
        }
        for res in &note.resources {
            referenced.insert(res.encrypted_blob_path.clone());
        }
    }
    for sheet in store.list_sheets(None) {
        for blobs in sheet.row_attachments.values() {
            for b in blobs {
                referenced.insert(b.clone());
            }
        }
    }
    let now = std::time::SystemTime::now();
    let mut removed = 0usize;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !referenced.contains(name) {
            let old_enough = entry
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| now.duration_since(t).ok())
                .map(|d| d.as_secs() > 60)
                .unwrap_or(true);
            if old_enough && std::fs::remove_file(&path).is_ok() {
                removed += 1;
            }
        }
    }
    removed
}

/// Starter seed helper used when initializing an empty database on first launch.
pub fn starter_workspace_seed() -> (Vec<Notebook>, Vec<Note>, Vec<NoteRevision>) {
    let now = Utc::now().timestamp_millis();
    let inbox = Notebook::new("Входящие / Голосовые", None, true);
    let mut tasks_nb = Notebook::new("Задачи", None, false);
    tasks_nb.is_default_tasks = true;
    let projects = Notebook::new("Проекты", None, false);
    let rust_sub = Notebook::new("Rust + Slint", Some(projects.id.clone()), false);
    let personal = Notebook::new("Личное", None, false);
    let templates = Notebook::new("Шаблоны", None, false);

    let mut welcome = Note::new_text(
        rust_sub.id.clone(),
        "Архитектура VoiceNote (Rust + Slint)",
        false,
    );
    welcome.body_smart = "# План развития VoiceNote\n\n\
        - [x] Каркас Cargo Workspace (`core`, `infra`, `platform`, `app`, `ui`)\n\
        - [x] SQLite + FTS5 + миграции + история версий\n\
        - [x] Потоковый аудиозахват, Gemini API и офлайн-STT\n\n\
        > Сквозное шифрование Argon2id + AES-256-GCM активно."
        .into();
    welcome.body_verbatim =
        "План развития VoiceNote: каркас, SQLite FTS5, Gemini API и офлайн STT готовы.".into();
    welcome.is_starred = true;
    welcome.sync_state = SyncState::Synced;
    welcome.audio_duration_secs = 42;
    welcome.tags = vec!["rust".into(), "slint".into(), "архитектура".into()];
    welcome.user_created_time = now - 3_600_000;
    welcome.user_updated_time = now - 600_000;

    let mut walk_idea = Note::new_text(inbox.id.clone(), "Идея с прогулки (офлайн-очередь)", false);
    walk_idea.body_smart =
        "Проверить автовыбор Bluetooth-микрофона и датчик приближения в кармане на Android.".into();
    walk_idea.body_verbatim = walk_idea.body_smart.clone();
    walk_idea.sync_state = SyncState::PendingUpload;
    walk_idea.stt_status = SttStatus::Queued;
    walk_idea.audio_duration_secs = 19;
    walk_idea.tags = vec!["android".into(), "голос".into()];
    walk_idea.user_created_time = now - 1_800_000;
    walk_idea.user_updated_time = now - 1_200_000;

    let mut todo_note = Note::new_text(
        tasks_nb.id.clone(),
        "Проверить CI сборку .exe и .apk",
        true,
    );
    todo_note.body_smart =
        "- [ ] Проверить артефакт Windows portable `.exe`\n- [ ] Проверить сборку Android `.apk` (`arm64-v8a`)"
            .into();
    todo_note.todo_priority = 2;
    todo_note.sync_state = SyncState::Synced;
    todo_note.tags = vec!["релиз".into()];
    todo_note.user_created_time = now - 7_200_000;
    todo_note.user_updated_time = now - 3_000_000;

    let mut tpl_note = Note::new_text(templates.id.clone(), "Шаблон: Ежедневный план", false);
    tpl_note.body_smart = "## Главные задачи\n- [ ] \n\n## Идеи за день\n- ".into();
    tpl_note.sync_state = SyncState::Synced;
    tpl_note.markup_language = MarkupLanguage::Markdown;
    tpl_note.tags = vec!["шаблон".into()];
    tpl_note.user_created_time = now - 86_400_000;
    tpl_note.user_updated_time = now - 86_400_000;

    let rev = NoteRevision {
        id: voicenote_core::generate_joplin_id(),
        note_id: welcome.id.clone(),
        title: welcome.title.clone(),
        body: welcome.body_smart.clone(),
        created_at: now - 600_000,
        origin: "initial".into(),
    };

    (
        vec![inbox, tasks_nb, projects, rust_sub, personal, templates],
        vec![welcome, walk_idea, todo_note, tpl_note],
        vec![rev],
    )
}
