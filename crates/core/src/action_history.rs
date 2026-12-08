use crate::models::{Note, Notebook};
use chrono::Utc;
use serde::{Deserialize, Serialize};

const MAX_ACTION_HISTORY: usize = 40;

/// Reversible workspace-level mutation record (trash, restore, batch create/move/merge, notebook edits).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActionRecord {
    pub id: u64,
    pub label: String,
    pub timestamp_ms: i64,
    /// Snapshots of existing notes before the action (restored on Undo).
    pub before_notes: Vec<Note>,
    /// Snapshots of notes after the action (re-applied on Redo).
    pub after_notes: Vec<Note>,
    /// Note IDs newly created by the action (soft-deleted/trashed on Undo, restored on Redo).
    pub created_note_ids: Vec<String>,
    /// Snapshots of existing notebooks before the action.
    pub before_notebooks: Vec<Notebook>,
    /// Snapshots of notebooks after the action.
    pub after_notebooks: Vec<Notebook>,
    /// Notebook IDs newly created by the action (removed on Undo, re-upserted on Redo).
    pub created_notebook_ids: Vec<String>,
    /// Notebook IDs deleted by the action (re-upserted from `before_notebooks` on Undo, removed on Redo).
    pub deleted_notebook_ids: Vec<String>,
}

/// Multi-step Undo/Redo stack for workspace events (distinct from in-editor text Ctrl+Z).
#[derive(Debug, Default, Clone)]
pub struct ActionHistory {
    next_id: u64,
    undo_stack: Vec<ActionRecord>,
    redo_stack: Vec<ActionRecord>,
}

impl ActionHistory {
    pub fn new() -> Self {
        Self::default()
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
        if before_notes.is_empty()
            && after_notes.is_empty()
            && created_note_ids.is_empty()
            && before_notebooks.is_empty()
            && after_notebooks.is_empty()
            && created_notebook_ids.is_empty()
            && deleted_notebook_ids.is_empty()
        {
            return;
        }
        self.next_id = self.next_id.saturating_add(1);
        let rec = ActionRecord {
            id: self.next_id,
            label: label.into(),
            timestamp_ms: Utc::now().timestamp_millis(),
            before_notes,
            after_notes,
            created_note_ids,
            before_notebooks,
            after_notebooks,
            created_notebook_ids,
            deleted_notebook_ids,
        };
        self.undo_stack.push(rec);
        if self.undo_stack.len() > MAX_ACTION_HISTORY {
            self.undo_stack.remove(0);
        }
        self.redo_stack.clear();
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

    /// Pops the latest action for Undo and pushes it onto the Redo stack.
    pub fn pop_undo(&mut self) -> Option<ActionRecord> {
        let rec = self.undo_stack.pop()?;
        self.redo_stack.push(rec.clone());
        Some(rec)
    }

    /// Pops the latest undone action for Redo and pushes it back onto the Undo stack.
    pub fn pop_redo(&mut self) -> Option<ActionRecord> {
        let rec = self.redo_stack.pop()?;
        self.undo_stack.push(rec.clone());
        Some(rec)
    }

    /// Returns undoable actions ordered newest-first for the History modal.
    pub fn entries_newest_first(&self) -> Vec<&ActionRecord> {
        self.undo_stack.iter().rev().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supports_multi_step_undo_and_redo() {
        let mut h = ActionHistory::new();
        let n1 = Note::new_text("f1", "A", false);
        let mut n1_trashed = n1.clone();
        n1_trashed.is_trashed = true;

        h.record(
            "Удалена заметка A",
            vec![n1.clone()],
            vec![n1_trashed.clone()],
            vec![],
            vec![],
            vec![],
            vec![],
            vec![],
        );
        h.record(
            "Создано 3 задачи",
            vec![],
            vec![],
            vec!["id1".into(), "id2".into(), "id3".into()],
            vec![],
            vec![],
            vec![],
            vec![],
        );

        assert_eq!(h.undo_count(), 2);
        assert_eq!(h.undo_label(), Some("Создано 3 задачи"));

        let first = h.pop_undo().unwrap();
        assert_eq!(first.created_note_ids.len(), 3);
        assert_eq!(h.undo_label(), Some("Удалена заметка A"));
        assert_eq!(h.redo_label(), Some("Создано 3 задачи"));

        let redone = h.pop_redo().unwrap();
        assert_eq!(redone.label, "Создано 3 задачи");
        assert!(!h.can_redo());
    }
}
