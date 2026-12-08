use chrono::{Datelike, Days, Local, Months, TimeZone, Utc};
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
    #[serde(default)]
    pub is_default_tasks: bool,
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
            is_default_tasks: false,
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
    #[serde(default)]
    pub todo_repeat: Option<String>,
    #[serde(default)]
    pub todo_priority: u8,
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
            todo_repeat: None,
            todo_priority: 0,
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
            .map(|raw| {
                let mut t = raw.trim();
                for p in ["### ", "## ", "# ", "- [ ] ", "- [x] ", "- [X] ", "> ", "- ", "* "] {
                    if let Some(rest) = t.strip_prefix(p) {
                        t = rest.trim_start();
                        break;
                    }
                }
                t.replace("<u>", "")
                    .replace("</u>", "")
                    .replace("<b>", "")
                    .replace("</b>", "")
                    .replace("**", "")
                    .replace("~~", "")
                    .replace('*', "")
                    .replace('`', "")
                    .trim()
                    .to_string()
            })
            .filter(|l| !l.is_empty() && l != "---")
            .take(2)
            .collect::<Vec<_>>()
            .join(" · ")
    }

    pub fn internal_link(&self) -> String {
        format!("[{}](:/{})", self.title, self.id)
    }
}

/// Computes the next due timestamp (local wall-clock preserved) for a repeating To-Do.
pub fn next_repeat_due_ms(current_due_ms: Option<i64>, repeat: &str, now_ms: i64) -> Option<i64> {
    let clean = repeat.trim().to_ascii_lowercase();
    if !matches!(clean.as_str(), "daily" | "weekly" | "monthly" | "yearly") {
        return None;
    }
    let anchor_ms = current_due_ms.unwrap_or(now_ms);
    let mut dt = Local
        .timestamp_millis_opt(anchor_ms)
        .single()
        .unwrap_or_else(Local::now);
    let orig_day = dt.day();

    for _ in 0..400 {
        dt = match clean.as_str() {
            "daily" => dt.checked_add_days(Days::new(1))?,
            "weekly" => dt.checked_add_days(Days::new(7))?,
            "monthly" | "yearly" => {
                let months = if clean == "yearly" { 12 } else { 1 };
                let next_naive = dt.date_naive().checked_add_months(Months::new(months))?;
                let clamped_day = orig_day.min(days_in_month(next_naive.year(), next_naive.month()));
                let target_date = next_naive.with_day(clamped_day).unwrap_or(next_naive);
                let target_naive = target_date.and_time(dt.time());
                Local
                    .from_local_datetime(&target_naive)
                    .earliest()
                    .unwrap_or(dt)
            }
            _ => return None,
        };
        if dt.timestamp_millis() > now_ms {
            break;
        }
    }
    Some(dt.timestamp_millis())
}

fn days_in_month(year: i32, month: u32) -> u32 {
    let next_m = if month == 12 { 1 } else { month + 1 };
    let next_y = if month == 12 { year + 1 } else { year };
    chrono::NaiveDate::from_ymd_opt(next_y, next_m, 1)
        .and_then(|d| d.pred_opt())
        .map(|d| d.day())
        .unwrap_or(28)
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

/// Returns true if the note title is still an auto-generated voice/draft placeholder.
pub fn is_placeholder_note_title(title: &str) -> bool {
    let t = title.trim();
    t.is_empty()
        || t.starts_with("Голосовая заметка")
        || t.starts_with("Voice note")
        || t == "Восстановленная запись"
        || t == "Recovered recording"
        || t == "Новая заметка"
        || t == "New note"
}

/// Derives a concise, meaningful single-line title from recognized voice transcription text.
pub fn derive_voice_note_title(text: &str) -> Option<String> {
    for raw in text.lines() {
        let mut s = raw.trim();
        if s.is_empty() || s == "---" || s.starts_with("```") {
            continue;
        }
        loop {
            let before = s;
            for p in ["### ", "## ", "# ", "- [ ] ", "- [x] ", "- [X] ", "> ", "- ", "* "] {
                if let Some(rest) = s.strip_prefix(p) {
                    s = rest.trim_start();
                    break;
                }
            }
            if s.starts_with('[') {
                if let Some(close) = s.find(']') {
                    let inside = &s[1..close];
                    if !inside.is_empty()
                        && inside.len() <= 8
                        && inside.bytes().all(|b| b.is_ascii_digit() || b == b':')
                    {
                        s = s[close + 1..].trim_start();
                    }
                }
            }
            if s == before {
                break;
            }
        }
        let cleaned = s
            .replace("<u>", "")
            .replace("</u>", "")
            .replace("<b>", "")
            .replace("</b>", "")
            .replace("**", "")
            .replace("~~", "")
            .replace('*', "")
            .replace('`', "");
        let collapsed: String = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
        let trimmed = collapsed.trim_matches(|c: char| matches!(c, ' ' | ',' | ';' | ':'));
        if trimmed.is_empty()
            || trimmed.starts_with("Распознавание")
            || trimmed.starts_with("Аудио сохранено")
            || trimmed.starts_with("Ошибка распознавания")
            || trimmed.starts_with("Не удалось выполнить")
        {
            continue;
        }
        let max_chars = 52;
        if trimmed.chars().count() <= max_chars {
            return Some(trimmed.to_string());
        }
        let cut_byte = trimmed
            .char_indices()
            .nth(max_chars)
            .map(|(idx, _)| idx)
            .unwrap_or(trimmed.len());
        let slice = &trimmed[..cut_byte];
        let best_end = slice
            .rfind(' ')
            .filter(|&pos| slice[..pos].chars().count() >= 20)
            .unwrap_or(cut_byte);
        let head = trimmed[..best_end]
            .trim_end_matches(|c: char| matches!(c, ' ' | ',' | ';' | ':' | '-' | '—'));
        if !head.is_empty() {
            return Some(format!("{head}…"));
        }
    }
    None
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

    #[test]
    fn advances_repeating_due_dates() {
        let base = 1_700_000_000_000i64;
        let daily = next_repeat_due_ms(Some(base), "daily", base).unwrap();
        assert!(daily > base);
        let weekly = next_repeat_due_ms(Some(base), "weekly", base).unwrap();
        assert!(weekly > daily);
        assert!(next_repeat_due_ms(Some(base), "none", base).is_none());
    }

    #[test]
    fn derives_meaningful_voice_note_titles() {
        assert!(is_placeholder_note_title("Голосовая заметка 16:47"));
        assert!(!is_placeholder_note_title("План на вторник"));
        assert_eq!(
            derive_voice_note_title("[00:02] ## Позвонить врачу завтра\nДетали"),
            Some("Позвонить врачу завтра".to_string())
        );
        let long = "Привет. Что ты умеешь, как дела? Расскажи, пожалуйста, расставь запятые и точки";
        let derived = derive_voice_note_title(long).unwrap();
        assert!(derived.ends_with('…'));
        assert!(derived.chars().count() <= 54);
        assert_eq!(derive_voice_note_title("Аудио сохранено, нет ключа"), None);
    }
}
