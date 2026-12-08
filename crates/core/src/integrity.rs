use crate::models::{Note, Notebook};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Cross-platform deterministic integrity summary of active (non-trashed) vault data.
/// Normalizes `\r\n` / `\r` -> `\n` so Windows and Android always produce identical counts & hashes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntegritySummary {
    pub notes_count: usize,
    pub todos_count: usize,
    pub notebooks_count: usize,
    pub attachments_count: usize,
    pub total_chars: usize,
    /// Uppercase 6-character SHA-256 prefix without leading `#`, e.g. `"8A4F2C"`.
    pub hash6: String,
    #[serde(default)]
    pub computed_at_ms: i64,
}

impl IntegritySummary {
    pub fn matches_manifest(&self, other: &Self) -> bool {
        self.notes_count == other.notes_count
            && self.todos_count == other.todos_count
            && self.notebooks_count == other.notebooks_count
            && self.attachments_count == other.attachments_count
            && self.total_chars == other.total_chars
            && self.hash6 == other.hash6
    }

    pub fn formatted_hash(&self) -> String {
        if self.hash6.is_empty() {
            "#------".into()
        } else {
            format!("#{}", self.hash6)
        }
    }
}

/// Normalizes CRLF and lone CR line endings into LF (`\n`).
pub fn normalize_line_endings(input: &str) -> String {
    if !input.contains('\r') {
        return input.to_string();
    }
    input.replace("\r\n", "\n").replace('\r', "\n")
}

/// Counts normalized Unicode scalar characters across title and primary note body (`body_smart`).
pub fn normalized_note_char_count(note: &Note) -> usize {
    let title = normalize_line_endings(&note.title);
    let body = normalize_line_endings(&note.body_smart);
    title.chars().count() + body.chars().count()
}

/// Computes deterministic cross-platform integrity metrics & SHA-256 fingerprint over active data.
pub fn compute_integrity_summary(notebooks: &[Notebook], notes: &[Note]) -> IntegritySummary {
    let mut active_notes: Vec<&Note> = notes.iter().filter(|n| !n.is_trashed).collect();
    active_notes.sort_by(|a, b| a.id.cmp(&b.id));

    let mut active_notebooks: Vec<&Notebook> = notebooks.iter().collect();
    active_notebooks.sort_by(|a, b| a.id.cmp(&b.id));

    let mut hasher = Sha256::new();
    hasher.update(b"VN_INTEGRITY_V1\n");

    let mut total_chars = 0usize;
    let mut todos_count = 0usize;
    let mut attachments_count = 0usize;

    for nb in &active_notebooks {
        let title_norm = normalize_line_endings(&nb.title);
        hasher.update(b"NB|");
        hasher.update(nb.id.as_bytes());
        hasher.update(b"|");
        hasher.update(title_norm.as_bytes());
        hasher.update(b"\n");
    }

    for n in &active_notes {
        let char_count = normalized_note_char_count(n);
        total_chars = total_chars.saturating_add(char_count);
        if n.is_todo {
            todos_count = todos_count.saturating_add(1);
        }

        let mut att_ids: Vec<&str> = n.resources.iter().map(|r| r.id.as_str()).collect();
        if let Some(blob_id) = n.audio_blob_id.as_deref().filter(|s| !s.trim().is_empty()) {
            att_ids.push(blob_id);
        }
        att_ids.sort_unstable();
        att_ids.dedup();
        attachments_count = attachments_count.saturating_add(att_ids.len());

        hasher.update(b"N|");
        hasher.update(n.id.as_bytes());
        hasher.update(b"|");
        hasher.update(n.rev.to_string().as_bytes());
        hasher.update(b"|");
        hasher.update(char_count.to_string().as_bytes());
        hasher.update(b"|");
        for (idx, aid) in att_ids.iter().enumerate() {
            if idx > 0 {
                hasher.update(b",");
            }
            hasher.update(aid.as_bytes());
        }
        hasher.update(b"\n");
    }

    let digest = hasher.finalize();
    let hex_full = hex::encode_upper(digest);
    let hash6 = hex_full.chars().take(6).collect();

    IntegritySummary {
        notes_count: active_notes.len(),
        todos_count,
        notebooks_count: active_notebooks.len(),
        attachments_count,
        total_chars,
        hash6,
        computed_at_ms: Utc::now().timestamp_millis(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::Resource;

    #[test]
    fn windows_and_unix_line_endings_produce_identical_summary() {
        let nb = Notebook::new("Inbox", None, true);
        let mut n_win = Note::new_text(nb.id.clone(), "Заметка", false);
        n_win.body_smart = "Строка 1\r\nСтрока 2\r\n".into();

        let mut n_unix = n_win.clone();
        n_unix.body_smart = "Строка 1\nСтрока 2\n".into();

        let s1 = compute_integrity_summary(&[nb.clone()], &[n_win]);
        let s2 = compute_integrity_summary(&[nb], &[n_unix]);

        assert_eq!(s1.total_chars, s2.total_chars);
        assert_eq!(s1.hash6, s2.hash6);
        assert_eq!(s1.hash6.len(), 6);
        assert!(s1.matches_manifest(&s2));
    }

    #[test]
    fn trashed_notes_are_excluded_and_attachments_affect_hash() {
        let nb = Notebook::new("Work", None, false);
        let mut n1 = Note::new_text(nb.id.clone(), "Task", true);
        n1.body_smart = "Alpha".into();
        let mut trashed = Note::new_text(nb.id.clone(), "Deleted", false);
        trashed.is_trashed = true;
        trashed.body_smart = "Should not count".into();

        let base = compute_integrity_summary(&[nb.clone()], &[n1.clone(), trashed]);
        assert_eq!(base.notes_count, 1);
        assert_eq!(base.todos_count, 1);
        assert_eq!(base.attachments_count, 0);

        n1.resources.push(Resource {
            id: "a".repeat(32),
            title: "doc.pdf".into(),
            mime: "application/pdf".into(),
            filename: "doc.pdf".into(),
            size_bytes: 120,
            encrypted_blob_path: "blobs/a.enc".into(),
        });
        let with_att = compute_integrity_summary(&[nb], &[n1]);
        assert_eq!(with_att.attachments_count, 1);
        assert_ne!(base.hash6, with_att.hash6);
    }
}
