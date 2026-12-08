use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

const MAX_REMEMBERED_NOTES: usize = 500;

/// Persisted scroll position and text selection/cursor offsets for a single note.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PersistedEditorSelection {
    pub scroll_y_px: f32,
    pub sel_start_byte: i32,
    pub sel_end_byte: i32,
    #[serde(default)]
    pub selected_snippet: String,
    #[serde(default)]
    pub updated_at_ms: i64,
}

/// Cross-restart per-note editor state map (`UserData/editor_state.json`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EditorViewMemory {
    #[serde(default)]
    pub entries: HashMap<String, PersistedEditorSelection>,
}

impl EditorViewMemory {
    pub fn get(&self, note_id: &str) -> Option<&PersistedEditorSelection> {
        self.entries.get(note_id)
    }

    pub fn update(
        &mut self,
        note_id: &str,
        scroll_y_px: f32,
        sel_start_byte: i32,
        sel_end_byte: i32,
        selected_snippet: String,
    ) {
        if note_id.trim().is_empty() {
            return;
        }
        let clean_scroll = if scroll_y_px.is_finite() {
            scroll_y_px.min(0.0)
        } else {
            0.0
        };
        let entry = PersistedEditorSelection {
            scroll_y_px: clean_scroll,
            sel_start_byte: sel_start_byte.max(0),
            sel_end_byte: sel_end_byte.max(0),
            selected_snippet,
            updated_at_ms: Utc::now().timestamp_millis(),
        };
        self.entries.insert(note_id.to_string(), entry);
        self.prune_if_needed();
    }

    pub fn resolve_selection_in_text(&self, note_id: &str, body: &str) -> Option<(i32, i32)> {
        let saved = self.entries.get(note_id)?;
        let len = body.len() as i32;
        if len == 0 {
            return None;
        }
        let s = saved.sel_start_byte.clamp(0, len);
        let e = saved.sel_end_byte.clamp(0, len);
        if s != e && body.is_char_boundary(s as usize) && body.is_char_boundary(e as usize) {
            let (lo, hi) = if s <= e { (s, e) } else { (e, s) };
            if saved.selected_snippet.is_empty()
                || &body[lo as usize..hi as usize] == saved.selected_snippet
            {
                return Some((lo, hi));
            }
        }
        if !saved.selected_snippet.is_empty() {
            if let Some(pos) = find_closest_occurrence(body, &saved.selected_snippet, s as usize) {
                let end = (pos + saved.selected_snippet.len()).min(body.len());
                return Some((pos as i32, end as i32));
            }
        }
        if s > 0 && body.is_char_boundary(s as usize) {
            return Some((s, s));
        }
        None
    }

    pub fn remove(&mut self, note_id: &str) {
        self.entries.remove(note_id);
    }

    fn prune_if_needed(&mut self) {
        if self.entries.len() <= MAX_REMEMBERED_NOTES {
            return;
        }
        let mut keys_by_age: Vec<(String, i64)> = self
            .entries
            .iter()
            .map(|(k, v)| (k.clone(), v.updated_at_ms))
            .collect();
        keys_by_age.sort_by_key(|(_, ts)| *ts);
        let to_remove = self.entries.len().saturating_sub(MAX_REMEMBERED_NOTES);
        for (k, _) in keys_by_age.into_iter().take(to_remove) {
            self.entries.remove(&k);
        }
    }
}

/// Finds the byte index of `needle` inside `haystack` closest to `hint_byte`.
pub fn find_closest_occurrence(haystack: &str, needle: &str, hint_byte: usize) -> Option<usize> {
    if needle.is_empty() {
        return None;
    }
    let mut best: Option<(usize, usize)> = None;
    let mut search_from = 0usize;
    while let Some(rel) = haystack[search_from..].find(needle) {
        let abs = search_from + rel;
        let dist = abs.abs_diff(hint_byte);
        if best.map(|(_, d)| dist < d).unwrap_or(true) {
            best = Some((abs, dist));
        }
        let step = haystack[abs..]
            .chars()
            .next()
            .map(|c| c.len_utf8())
            .unwrap_or(1);
        search_from = abs + step;
        if search_from >= haystack.len() {
            break;
        }
    }
    best.map(|(pos, _)| pos)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_and_relocates_selection_across_edits() {
        let mut mem = EditorViewMemory::default();
        let body = "Привет мир, привет снова!";
        let second = body.rfind("привет").unwrap();
        mem.update("n1", -120.0, second as i32, (second + "привет".len()) as i32, "привет".into());

        let (s, e) = mem.resolve_selection_in_text("n1", body).unwrap();
        assert_eq!(&body[s as usize..e as usize], "привет");
        assert_eq!(s as usize, second);

        // Even after prefix insertion, closest match relocates the snippet safely
        let shifted = "Заголовок\nПривет мир, привет снова!";
        let (s2, e2) = mem.resolve_selection_in_text("n1", shifted).unwrap();
        assert_eq!(&shifted[s2 as usize..e2 as usize], "привет");
    }
}
