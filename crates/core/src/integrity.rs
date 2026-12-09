use crate::models::{Note, Notebook};
use crate::table_models::{Sheet, Workbook};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;

/// Cross-platform deterministic integrity summary of active (non-trashed) vault data.
/// Normalizes `\r\n` / `\r` -> `\n` so Windows and Android always produce identical counts & hashes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntegritySummary {
    pub notes_count: usize,
    pub todos_count: usize,
    pub notebooks_count: usize,
    pub attachments_count: usize,
    pub total_chars: usize,
    #[serde(default)]
    pub workbooks_count: usize,
    #[serde(default)]
    pub sheets_count: usize,
    #[serde(default)]
    pub table_cells_count: usize,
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
            && self.workbooks_count == other.workbooks_count
            && self.sheets_count == other.sheets_count
            && self.table_cells_count == other.table_cells_count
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

/// Computes deterministic cross-platform integrity metrics & SHA-256 fingerprint over active notes/notebooks.
pub fn compute_integrity_summary(notebooks: &[Notebook], notes: &[Note]) -> IntegritySummary {
    compute_integrity_summary_full(notebooks, notes, &[], &[])
}

/// Computes deterministic cross-platform integrity metrics & SHA-256 fingerprint over active notes,
/// notebooks, and table workbooks/sheets/cells.
pub fn compute_integrity_summary_full(
    notebooks: &[Notebook],
    notes: &[Note],
    workbooks: &[Workbook],
    sheets: &[Sheet],
) -> IntegritySummary {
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

    let mut active_wbs: Vec<&Workbook> = workbooks
        .iter()
        .filter(|w| w.deleted_at.is_none())
        .collect();
    active_wbs.sort_by(|a, b| a.id.cmp(&b.id));
    let active_wb_ids: HashSet<&str> = active_wbs.iter().map(|w| w.id.as_str()).collect();

    let mut active_sheets: Vec<&Sheet> = sheets
        .iter()
        .filter(|s| s.deleted_at.is_none() && active_wb_ids.contains(s.workbook_id.as_str()))
        .collect();
    active_sheets.sort_by(|a, b| a.id.cmp(&b.id));

    let mut table_cells_count = 0usize;
    for wb in &active_wbs {
        let title_norm = normalize_line_endings(&wb.title);
        hasher.update(b"WB|");
        hasher.update(wb.id.as_bytes());
        hasher.update(b"|");
        hasher.update(wb.rev.to_string().as_bytes());
        hasher.update(b"|");
        hasher.update(title_norm.as_bytes());
        hasher.update(b"\n");
    }
    for sheet in &active_sheets {
        let name_norm = normalize_line_endings(&sheet.name);
        let non_empty: Vec<((u32, u16), String)> = sheet
            .cells
            .iter()
            .flat_map(|(&r, cols)| {
                cols.iter()
                    .filter(|(_, c)| !c.raw.is_empty())
                    .map(move |(&col, c)| ((r, col), normalize_line_endings(&c.raw)))
            })
            .collect();
        table_cells_count = table_cells_count.saturating_add(non_empty.len());
        hasher.update(b"SH|");
        hasher.update(sheet.id.as_bytes());
        hasher.update(b"|");
        hasher.update(sheet.workbook_id.as_bytes());
        hasher.update(b"|");
        hasher.update(sheet.rev.to_string().as_bytes());
        hasher.update(b"|");
        hasher.update(name_norm.as_bytes());
        hasher.update(b"|");
        hasher.update(non_empty.len().to_string().as_bytes());
        hasher.update(b"\n");
        for ((r, c), raw) in non_empty {
            hasher.update(b"C|");
            hasher.update(r.to_string().as_bytes());
            hasher.update(b",");
            hasher.update(c.to_string().as_bytes());
            hasher.update(b"=");
            hasher.update(raw.as_bytes());
            hasher.update(b"\n");
        }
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
        workbooks_count: active_wbs.len(),
        sheets_count: active_sheets.len(),
        table_cells_count,
        hash6,
        computed_at_ms: Utc::now().timestamp_millis(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::Resource;
    use crate::table_models::TableCell;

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

    #[test]
    fn active_workbooks_sheets_and_cells_affect_integrity_hash() {
        let nb = Notebook::new("Inbox", None, true);
        let wb = Workbook {
            id: "wb1".into(),
            title: "Бюджет".into(),
            created_at: "2026-04-01T00:00:00Z".into(),
            updated_at: "2026-04-01T00:00:00Z".into(),
            deleted_at: None,
            active_sheet_id: Some("sh1".into()),
            rev: 1,
        };
        let mut sh = Sheet::new("sh1".into(), "wb1", "Расходы", 0, "2026-04-01T00:00:00Z");
        sh.set_cell(0, 0, TableCell::with_raw("Сумма"));
        sh.set_cell(1, 0, TableCell::with_raw("1250"));
        let mut deleted_sh = Sheet::new("sh2".into(), "wb1", "Удалён", 1, "2026-04-01T00:00:00Z");
        deleted_sh.deleted_at = Some("2026-04-02T00:00:00Z".into());

        let base = compute_integrity_summary_full(&[nb.clone()], &[], &[], &[]);
        let with_tbl = compute_integrity_summary_full(&[nb], &[], &[wb], &[sh, deleted_sh]);
        assert_eq!(with_tbl.workbooks_count, 1);
        assert_eq!(with_tbl.sheets_count, 1);
        assert_eq!(with_tbl.table_cells_count, 2);
        assert_ne!(base.hash6, with_tbl.hash6);
    }
}
