use crate::models::{MarkupLanguage, Note};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

pub const MAX_NOTE_UNDO_STEPS: usize = 80;

/// Captures editable content & metadata of a note or task for local per-item Undo/Redo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteLocalSnapshot {
    pub title: String,
    pub body_smart: String,
    pub body_verbatim: String,
    pub folder_id: String,
    pub tags: Vec<String>,
    pub is_starred: bool,
    pub is_todo: bool,
    #[serde(default)]
    pub todo_completed: Option<i64>,
    #[serde(default)]
    pub todo_due: Option<i64>,
    #[serde(default)]
    pub todo_repeat: Option<String>,
    #[serde(default)]
    pub todo_priority: u8,
    pub markup_language: MarkupLanguage,
}

impl NoteLocalSnapshot {
    pub fn from_note(note: &Note) -> Self {
        Self {
            title: note.title.clone(),
            body_smart: note.body_smart.clone(),
            body_verbatim: note.body_verbatim.clone(),
            folder_id: note.folder_id.clone(),
            tags: note.tags.clone(),
            is_starred: note.is_starred,
            is_todo: note.is_todo,
            todo_completed: note.todo_completed,
            todo_due: note.todo_due,
            todo_repeat: note.todo_repeat.clone(),
            todo_priority: note.todo_priority,
            markup_language: note.markup_language,
        }
    }

    pub fn apply_to(&self, note: &mut Note) {
        note.title = self.title.clone();
        note.body_smart = self.body_smart.clone();
        note.body_verbatim = self.body_verbatim.clone();
        note.folder_id = self.folder_id.clone();
        note.tags = self.tags.clone();
        note.is_starred = self.is_starred;
        note.is_todo = self.is_todo;
        note.todo_completed = self.todo_completed;
        note.todo_due = self.todo_due;
        note.todo_repeat = self.todo_repeat.clone();
        note.todo_priority = self.todo_priority;
        note.markup_language = self.markup_language;
        note.touch();
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteUndoEntry {
    pub undo: Vec<NoteLocalSnapshot>,
    pub redo: Vec<NoteLocalSnapshot>,
}

#[derive(Debug)]
pub struct UndoRedoHistory {
    entries: HashMap<String, NoteUndoEntry>,
    max_depth: usize,
}

impl Default for UndoRedoHistory {
    fn default() -> Self {
        Self::new(MAX_NOTE_UNDO_STEPS)
    }
}

impl UndoRedoHistory {
    pub fn new(max_depth: usize) -> Self {
        Self {
            entries: HashMap::new(),
            max_depth: max_depth.max(10),
        }
    }

    pub fn push_snapshot(&mut self, note_id: &str, previous: NoteLocalSnapshot) {
        let entry = self.entries.entry(note_id.to_string()).or_default();
        if entry.undo.last() == Some(&previous) {
            return;
        }
        entry.undo.push(previous);
        if entry.undo.len() > self.max_depth {
            let excess = entry.undo.len() - self.max_depth;
            entry.undo.drain(0..excess);
        }
        entry.redo.clear();
    }

    pub fn undo(&mut self, note_id: &str, current: NoteLocalSnapshot) -> Option<NoteLocalSnapshot> {
        let entry = self.entries.get_mut(note_id)?;
        let prev = entry.undo.pop()?;
        entry.redo.push(current);
        if entry.redo.len() > self.max_depth {
            let excess = entry.redo.len() - self.max_depth;
            entry.redo.drain(0..excess);
        }
        Some(prev)
    }

    pub fn redo(&mut self, note_id: &str, current: NoteLocalSnapshot) -> Option<NoteLocalSnapshot> {
        let entry = self.entries.get_mut(note_id)?;
        let next = entry.redo.pop()?;
        entry.undo.push(current);
        if entry.undo.len() > self.max_depth {
            let excess = entry.undo.len() - self.max_depth;
            entry.undo.drain(0..excess);
        }
        Some(next)
    }

    pub fn can_undo(&self, note_id: &str) -> bool {
        self.entries
            .get(note_id)
            .map(|e| !e.undo.is_empty())
            .unwrap_or(false)
    }

    pub fn can_redo(&self, note_id: &str) -> bool {
        self.entries
            .get(note_id)
            .map(|e| !e.redo.is_empty())
            .unwrap_or(false)
    }

    pub fn has_note(&self, note_id: &str) -> bool {
        self.entries.contains_key(note_id)
    }

    pub fn entry(&self, note_id: &str) -> Option<&NoteUndoEntry> {
        self.entries.get(note_id)
    }

    pub fn restore_entry(&mut self, note_id: &str, mut entry: NoteUndoEntry) {
        if entry.undo.len() > self.max_depth {
            let excess = entry.undo.len() - self.max_depth;
            entry.undo.drain(0..excess);
        }
        if entry.redo.len() > self.max_depth {
            let excess = entry.redo.len() - self.max_depth;
            entry.redo.drain(0..excess);
        }
        self.entries.insert(note_id.to_string(), entry);
    }

    pub fn remove_note(&mut self, note_id: &str) {
        self.entries.remove(note_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn note_undo_caps_at_80_and_preserves_redo() {
        let mut hist = UndoRedoHistory::new(80);
        let mut note = Note::new_text("f1", "Заголовок", true);
        for i in 0..85 {
            note.title = format!("Версия {i}");
            hist.push_snapshot(&note.id, NoteLocalSnapshot::from_note(&note));
        }
        let entry = hist.entry(&note.id).unwrap();
        assert_eq!(entry.undo.len(), 80);
        assert_eq!(entry.undo[0].title, "Версия 5");

        note.title = "Текущая".into();
        let prev = hist.undo(&note.id, NoteLocalSnapshot::from_note(&note)).unwrap();
        assert_eq!(prev.title, "Версия 84");
        assert!(hist.can_redo(&note.id));

        let roundtrip: NoteUndoEntry =
            serde_json::from_slice(&serde_json::to_vec(hist.entry(&note.id).unwrap()).unwrap())
                .unwrap();
        let mut hist2 = UndoRedoHistory::new(80);
        hist2.restore_entry(&note.id, roundtrip);
        assert!(hist2.can_undo(&note.id));
        assert!(hist2.can_redo(&note.id));
        let redone = hist2.redo(&note.id, prev).unwrap();
        assert_eq!(redone.title, "Текущая");
    }
}
