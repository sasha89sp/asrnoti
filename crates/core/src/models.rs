use chrono::Utc;
use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Generates a Joplin-compatible 32-character lowercase hexadecimal ID.
pub fn generate_joplin_id() -> String {
    let mut bytes = [0u8; 16];
    OsRng.fill_bytes(&mut bytes);
    hex::encode(bytes)
}

/// Validates that an ID matches Joplin's 32-character lowercase hex specification.
pub fn is_valid_joplin_id(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MarkupLanguage {
    Markdown = 1,
    Html = 2,
}

impl Default for MarkupLanguage {
    fn default() -> Self {
        Self::Markdown
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SyncState {
    Synced,
    PendingUpload,
    Conflict,
}

impl Default for SyncState {
    fn default() -> Self {
        Self::PendingUpload
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SttStatus {
    Ready,
    Queued,
    Processing,
    OfflineDraft,
}

impl Default for SttStatus {
    fn default() -> Self {
        Self::Ready
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notebook {
    pub id: String,
    pub parent_id: Option<String>,
    pub title: String,
    pub is_default_voice: bool,
    pub user_created_time: i64,
    pub user_updated_time: i64,
    pub rev: u64,
    pub seq: u64,
}

impl Notebook {
    pub fn new(title: impl Into<String>, parent_id: Option<String>, is_default_voice: bool) -> Self {
        let now = Utc::now().timestamp_millis();
        Self {
            id: generate_joplin_id(),
            parent_id,
            title: title.into(),
            is_default_voice,
            user_created_time: now,
            user_updated_time: now,
            rev: 1,
            seq: 1,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resource {
    pub id: String,
    pub title: String,
    pub mime: String,
    pub filename: String,
    pub size_bytes: u64,
    pub encrypted_blob_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteRevision {
    pub id: String,
    pub note_id: String,
    pub title: String,
    pub body: String,
    pub created_at: i64,
    pub origin: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    pub id: String,
    pub folder_id: String,
    pub title: String,
    pub body_smart: String,
    pub body_verbatim: String,
    pub markup_language: MarkupLanguage,
    pub is_todo: bool,
    pub todo_completed: Option<i64>,
    pub todo_due: Option<i64>,
    pub is_starred: bool,
    pub is_trashed: bool,
    pub trashed_at: Option<i64>,
    pub is_conflict: bool,
    pub sync_state: SyncState,
    pub stt_status: SttStatus,
    pub audio_duration_secs: u32,
    #[serde(default)]
    pub audio_blob_id: Option<String>,
    pub tags: Vec<String>,
    pub resources: Vec<Resource>,
    pub source_note_ids: Vec<String>,
    pub user_created_time: i64,
    pub user_updated_time: i64,
    pub extra_meta: BTreeMap<String, String>,
    pub rev: u64,
    pub seq: u64,
}

impl Note {
    pub fn new_text(folder_id: impl Into<String>, title: impl Into<String>, is_todo: bool) -> Self {
        let now = Utc::now().timestamp_millis();
        Self {
            id: generate_joplin_id(),
            folder_id: folder_id.into(),
            title: title.into(),
            body_smart: String::new(),
            body_verbatim: String::new(),
            markup_language: MarkupLanguage::Markdown,
            is_todo,
            todo_completed: None,
            todo_due: None,
            is_starred: false,
            is_trashed: false,
            trashed_at: None,
            is_conflict: false,
            sync_state: SyncState::PendingUpload,
            stt_status: SttStatus::Ready,
            audio_duration_secs: 0,
            audio_blob_id: None,
            tags: Vec::new(),
            resources: Vec::new(),
            source_note_ids: Vec::new(),
            user_created_time: now,
            user_updated_time: now,
            extra_meta: BTreeMap::new(),
            rev: 1,
            seq: 1,
        }
    }

    pub fn touch(&mut self) {
        self.user_updated_time = Utc::now().timestamp_millis();
        self.seq = self.seq.saturating_add(1);
        self.sync_state = SyncState::PendingUpload;
    }

    pub fn preview_text(&self) -> String {
        let source = if self.body_smart.trim().is_empty() {
            &self.body_verbatim
        } else {
            &self.body_smart
        };
        source
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .take(2)
            .collect::<Vec<_>>()
            .join(" ")
    }

    pub fn internal_link(&self) -> String {
        format!("[{}](:/{})", self.title, self.id)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SttJob {
    pub id: String,
    pub note_id: String,
    pub encrypted_audio_blob: String,
    pub mode: String,
    pub attempts: u32,
    pub created_at: i64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_valid_32_char_joplin_ids() {
        let id = generate_joplin_id();
        assert!(is_valid_joplin_id(&id));
        assert!(!is_valid_joplin_id("short"));
        assert!(!is_valid_joplin_id("ZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZ"));
    }
}
