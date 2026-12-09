use crate::models::{Note, Notebook};
use crate::table_models::{Sheet, Workbook};
use chrono::Utc;
use serde::{Deserialize, Serialize};

pub const MAX_ACTION_HISTORY: usize = 80;
pub const ACTION_COALESCE_WINDOW_MS: i64 = 4_000;

/// Reversible workspace-level mutation record across notes, tasks, notebooks, and tables.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActionRecord {
    pub id: u64,
    pub label: String,
    pub timestamp_ms: i64,
    #[serde(default)]
    pub before_notes: Vec<Note>,
    #[serde(default)]
    pub after_notes: Vec<Note>,
    #[serde(default)]
    pub created_note_ids: Vec<String>,
    #[serde(default)]
    pub before_notebooks: Vec<Notebook>,
    #[serde(default)]
    pub after_notebooks: Vec<Notebook>,
    #[serde(default)]
    pub created_notebook_ids: Vec<String>,
    #[serde(default)]
    pub deleted_notebook_ids: Vec<String>,
    #[serde(default)]
    pub before_workbooks: Vec<Workbook>,
    #[serde(default)]
    pub after_workbooks: Vec<Workbook>,
    #[serde(default)]
    pub created_workbook_ids: Vec<String>,
    #[serde(default)]
    pub before_sheets: Vec<Sheet>,
    #[serde(default)]
    pub after_sheets: Vec<Sheet>,
    #[serde(default)]
    pub created_sheet_ids: Vec<String>,
    #[serde(default)]
    pub coalesce_key: Option<String>,
}

/// Persistent 80-step Undo/Redo stack for global workspace events.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct ActionHistory {
    #[serde(default)]
    next_id: u64,
    #[serde(default)]
    undo_stack: Vec<ActionRecord>,
    #[serde(default)]
    redo_stack: Vec<ActionRecord>,
}

impl ActionHistory {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn trim_to_cap(&mut self) {
        if self.undo_stack.len() > MAX_ACTION_HISTORY {
            let excess = self.undo_stack.len() - MAX_ACTION_HISTORY;
            self.undo_stack.drain(0..excess);
        }
        if self.redo_stack.len() > MAX_ACTION_HISTORY {
            let excess = self.redo_stack.len() - MAX_ACTION_HISTORY;
            self.redo_stack.drain(0..excess);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record(
        &mut self,
        label: impl Into<String>,
        before_notes: Vec<Note>,
        after_notes: Vec<Note>,
        created_note_ids: Vec<String>,
        before_notebooks: Vec<Notebook>,
        after_notebooks: Vec<Notebook>,
        created_notebook_ids: Vec<String>,
        deleted_notebook_ids: Vec<String>,
    ) {
        self.record_full(
            label,
            before_notes,
            after_notes,
            created_note_ids,
            before_notebooks,
            after_notebooks,
            created_notebook_ids,
            deleted_notebook_ids,
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            None,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_full(
        &mut self,
        label: impl Into<String>,
        before_notes: Vec<Note>,
        after_notes: Vec<Note>,
        created_note_ids: Vec<String>,
        before_notebooks: Vec<Notebook>,
        after_notebooks: Vec<Notebook>,
        created_notebook_ids: Vec<String>,
        deleted_notebook_ids: Vec<String>,
        before_workbooks: Vec<Workbook>,
        after_workbooks: Vec<Workbook>,
        created_workbook_ids: Vec<String>,
        before_sheets: Vec<Sheet>,
        after_sheets: Vec<Sheet>,
        created_sheet_ids: Vec<String>,
        coalesce_key: Option<String>,
    ) {
        let is_empty = before_notes.is_empty()
            && after_notes.is_empty()
            && created_note_ids.is_empty()
            && before_notebooks.is_empty()
            && after_notebooks.is_empty()
            && created_notebook_ids.is_empty()
            && deleted_notebook_ids.is_empty()
            && before_workbooks.is_empty()
            && after_workbooks.is_empty()
            && created_workbook_ids.is_empty()
            && before_sheets.is_empty()
            && after_sheets.is_empty()
            && created_sheet_ids.is_empty();
        if is_empty {
            return;
        }
        let now_ms = Utc::now().timestamp_millis();
        let label = label.into();
        if let (Some(ref key), Some(last)) = (&coalesce_key, self.undo_stack.last_mut()) {
            if last.coalesce_key.as_deref() == Some(key.as_str())
                && now_ms.saturating_sub(last.timestamp_ms) <= ACTION_COALESCE_WINDOW_MS
            {
                last.label = label;
                last.timestamp_ms = now_ms;
                last.after_notes = after_notes;
                last.after_notebooks = after_notebooks;
                last.after_workbooks = after_workbooks;
                last.after_sheets = after_sheets;
                self.redo_stack.clear();
                return;
            }
        }
        self.next_id = self.next_id.saturating_add(1);
        let rec = ActionRecord {
            id: self.next_id,
            label,
            timestamp_ms: now_ms,
            before_notes,
            after_notes,
            created_note_ids,
            before_notebooks,
            after_notebooks,
            created_notebook_ids,
            deleted_notebook_ids,
            before_workbooks,
            after_workbooks,
            created_workbook_ids,
            before_sheets,
            after_sheets,
            created_sheet_ids,
            coalesce_key,
        };
        self.undo_stack.push(rec);
        self.redo_stack.clear();
        self.trim_to_cap();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub fn undo_count(&self) -> usize {
        self.undo_stack.len()
    }

    pub fn redo_count(&self) -> usize {
        self.redo_stack.len()
    }

    pub fn undo_label(&self) -> Option<&str> {
        self.undo_stack.last().map(|r| r.label.as_str())
    }

    pub fn redo_label(&self) -> Option<&str> {
        self.redo_stack.last().map(|r| r.label.as_str())
    }

    pub fn pop_undo(&mut self) -> Option<ActionRecord> {
        let rec = self.undo_stack.pop()?;
        self.redo_stack.push(rec.clone());
        self.trim_to_cap();
        Some(rec)
    }

    pub fn pop_redo(&mut self) -> Option<ActionRecord> {
        let rec = self.redo_stack.pop()?;
        self.undo_stack.push(rec.clone());
        self.trim_to_cap();
        Some(rec)
    }

    pub fn entries_newest_first(&self) -> Vec<&ActionRecord> {
        self.undo_stack.iter().rev().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supports_multi_step_undo_redo_and_coalesce() {
        let mut h = ActionHistory::new();
        let mut n1 = Note::new_text("f1", "A", false);
        let mut n1_b = n1.clone();
        n1_b.body_smart = "abc".into();
        h.record_full(
            "Правка текста",
            vec![n1.clone()],
            vec![n1_b.clone()],
            vec![], vec![], vec![], vec![], vec![],
            vec![], vec![], vec![], vec![], vec![], vec![],
            Some(format!("note:{}", n1.id)),
        );
        n1_b.body_smart = "abcdef".into();
        h.record_full(
            "Правка текста",
            vec![n1_b.clone()],
            vec![n1_b.clone()],
            vec![], vec![], vec![], vec![], vec![],
            vec![], vec![], vec![], vec![], vec![], vec![],
            Some(format!("note:{}", n1.id)),
        );
        assert_eq!(h.undo_count(), 1);
        n1.body_smart = "".into();
        assert_eq!(h.entries_newest_first()[0].before_notes[0].body_smart, "");
        assert_eq!(h.entries_newest_first()[0].after_notes[0].body_smart, "abcdef");

        let json = serde_json::to_vec(&h).unwrap();
        let h2: ActionHistory = serde_json::from_slice(&json).unwrap();
        assert_eq!(h2.undo_count(), 1);
    }
}
