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
            scroll_y_px.max(0.0)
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

/// Estimates a UTF-8 byte offset inside `body` from Slint `TextInput` pixel coordinates `(x, y)`
/// when the user clicks or moves the cursor without creating a text selection.
pub fn estimate_byte_offset_from_cursor_px(
    body: &str,
    cursor_x_px: f32,
    cursor_y_px: f32,
    text_width_px: f32,
    font_size_px: f32,
) -> usize {
    if body.is_empty() {
        return 0;
    }
    let font_px = if font_size_px.is_finite() && font_size_px >= 8.0 {
        font_size_px
    } else {
        12.5
    };
    let line_h = (font_px * 1.32).max(12.0);
    let char_w = (font_px * 0.56).max(5.0);
    let max_cols = ((text_width_px.max(80.0)) / char_w).floor().max(8.0) as usize;
    let target_visual_line = (cursor_y_px.max(0.0) / line_h).floor() as usize;
    let target_col = (cursor_x_px.max(0.0) / char_w).round() as usize;

    let mut visual_lines: Vec<(usize, usize)> = Vec::new();
    let mut offset = 0usize;
    for raw_line in body.split('\n') {
        let line_start = offset;
        let line_end = line_start + raw_line.len();
        if raw_line.is_empty() {
            visual_lines.push((line_start, line_start));
        } else {
            let mut seg_start = line_start;
            let mut col = 0usize;
            let mut last_space: Option<(usize, usize)> = None;
            for (rel_idx, ch) in raw_line.char_indices() {
                let abs_idx = line_start + rel_idx;
                if ch.is_whitespace() {
                    last_space = Some((abs_idx + ch.len_utf8(), col + 1));
                }
                col += 1;
                if col > max_cols {
                    if let Some((wrap_at, _)) = last_space.filter(|(pos, _)| *pos > seg_start) {
                        visual_lines.push((seg_start, wrap_at));
                        seg_start = wrap_at;
                        let seg_rel = seg_start.saturating_sub(line_start);
                        let char_end = (rel_idx + ch.len_utf8()).min(raw_line.len());
                        col = raw_line
                            .get(seg_rel..char_end)
                            .map(|s| s.chars().count())
                            .unwrap_or(1);
                        last_space = None;
                    } else if abs_idx > seg_start {
                        visual_lines.push((seg_start, abs_idx));
                        seg_start = abs_idx;
                        col = 1;
                        last_space = None;
                    }
                }
            }
            visual_lines.push((seg_start, line_end));
        }
        offset = (line_end + 1).min(body.len());
    }
    if body.ends_with('\n') {
        visual_lines.push((body.len(), body.len()));
    }

    if visual_lines.is_empty() {
        return 0;
    }
    let chosen_idx = target_visual_line.min(visual_lines.len() - 1);
    let (v_start, v_end) = visual_lines[chosen_idx];
    if target_visual_line >= visual_lines.len() {
        return body.len();
    }
    let Some(slice) = body.get(v_start..v_end) else {
        return v_start.min(body.len());
    };
    let mut col_idx = 0usize;
    for (rel_byte, _) in slice.char_indices() {
        if col_idx >= target_col {
            return v_start + rel_byte;
        }
        col_idx += 1;
    }
    v_end.min(body.len())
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
        mem.update("n1", 120.0, second as i32, (second + "привет".len()) as i32, "привет".into());

        assert_eq!(mem.get("n1").unwrap().scroll_y_px, 120.0);
        let (s, e) = mem.resolve_selection_in_text("n1", body).unwrap();
        assert_eq!(&body[s as usize..e as usize], "привет");
        assert_eq!(s as usize, second);

        // Even after prefix insertion, closest match relocates the snippet safely
        let shifted = "Заголовок\nПривет мир, привет снова!";
        let (s2, e2) = mem.resolve_selection_in_text("n1", shifted).unwrap();
        assert_eq!(&shifted[s2 as usize..e2 as usize], "привет");
    }

    #[test]
    fn estimates_cursor_offset_from_pixel_coordinates() {
        let body = "Первая строка\nВторая строка текста\nТретья";
        let pos = estimate_byte_offset_from_cursor_px(body, 28.0, 20.0, 500.0, 12.5);
        let second_line = body.find("Вторая").unwrap();
        assert!(pos >= second_line && pos <= body.find('\n').unwrap_or(body.len()) + 20);
        assert!(body.is_char_boundary(pos));
    }

    #[test]
    fn handles_cyrillic_word_wrap_without_utf8_boundary_panic() {
        let body = "Длинная строка на русском языке с кириллическими символами т к в для проверки переноса слов при оценке позиции курсора в узком окне редактора";
        for y in [0.0, 20.0, 40.0, 60.0, 120.0] {
            for x in [0.0, 40.0, 120.0, 300.0] {
                let pos = estimate_byte_offset_from_cursor_px(body, x, y, 180.0, 12.5);
                assert!(pos <= body.len());
                assert!(body.is_char_boundary(pos));
            }
        }
    }
}
