use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TocHeading {
    pub level: u8,
    pub title: String,
    pub line_index: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextStats {
    pub words: usize,
    pub chars: usize,
    pub lines: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkdownAction {
    Bold,
    Italic,
    Underline,
    Strikethrough,
    Heading2,
    Quote,
    HorizontalRule,
    TodoCheckbox,
}

/// Extracts Markdown headings (#, ##, ###) for the document table of contents.
pub fn extract_toc(markdown: &str) -> Vec<TocHeading> {
    let mut out = Vec::new();
    for (idx, line) in markdown.lines().enumerate() {
        let trimmed = line.trim_start();
        let hashes = trimmed.bytes().take_while(|b| *b == b'#').count();
        if (1..=3).contains(&hashes) && trimmed.as_bytes().get(hashes) == Some(&b' ') {
            let title = trimmed[hashes + 1..].trim();
            if !title.is_empty() {
                out.push(TocHeading {
                    level: hashes as u8,
                    title: title.to_string(),
                    line_index: idx,
                });
            }
        }
    }
    out
}

/// Computes word, character, and line counters for the editor footer.
pub fn compute_stats(text: &str) -> TextStats {
    TextStats {
        words: text.split_whitespace().count(),
        chars: text.chars().count(),
        lines: text.lines().count().max(1),
    }
}

/// Extracts Joplin internal links `[Title](:/<32-hex-id>)` from Markdown text.
pub fn extract_internal_links(markdown: &str) -> Vec<(String, String)> {
    let mut links = Vec::new();
    let bytes = markdown.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'[' {
            if let Some(close_bracket) = markdown[i + 1..].find("](:/") {
                let title_start = i + 1;
                let title_end = title_start + close_bracket;
                let id_start = title_end + 4;
                if let Some(close_paren) = markdown[id_start..].find(')') {
                    let target_id = &markdown[id_start..id_start + close_paren];
                    if !target_id.is_empty() {
                        links.push((
                            markdown[title_start..title_end].to_string(),
                            target_id.to_string(),
                        ));
                    }
                    i = id_start + close_paren + 1;
                    continue;
                }
            }
        }
        i += 1;
    }
    links
}

/// Auto-continues Markdown lists and checklists when pressing Enter on the current line.
/// Returns `Some(next_prefix)` to insert after `\n`, or `None` for normal newlines.
pub fn auto_continue_list(current_line: &str) -> Option<String> {
    let indent_len = current_line.len() - current_line.trim_start().len();
    let indent = &current_line[..indent_len];
    let rest = &current_line[indent_len..];

    if let Some(content) = rest.strip_prefix("- [ ] ").or_else(|| rest.strip_prefix("- [x] ")) {
        return if content.trim().is_empty() {
            None
        } else {
            Some(format!("{indent}- [ ] "))
        };
    }

    if let Some(content) = rest.strip_prefix("- ").or_else(|| rest.strip_prefix("* ")) {
        let marker = &rest[..2];
        return if content.trim().is_empty() {
            None
        } else {
            Some(format!("{indent}{marker}"))
        };
    }

    let digits_len = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits_len > 0 && rest[digits_len..].starts_with(". ") {
        let content = &rest[digits_len + 2..];
        if content.trim().is_empty() {
            return None;
        }
        if let Ok(num) = rest[..digits_len].parse::<u32>() {
            return Some(format!("{indent}{}. ", num.saturating_add(1)));
        }
    }

    None
}

/// Appends or wraps a Markdown snippet in the note body (at end of text).
pub fn apply_markdown_action(body: &str, action: MarkdownAction) -> String {
    apply_markdown_action_at(body, body.len(), action).0
}

fn clamp_char_boundary(s: &str, idx: usize) -> usize {
    let mut pos = idx.min(s.len());
    while pos > 0 && !s.is_char_boundary(pos) {
        pos -= 1;
    }
    pos
}

/// Estimates the byte offset right after the edited region by diffing common prefix and suffix.
pub fn estimate_edit_cursor(prev: &str, next: &str) -> usize {
    let prev_chars: Vec<(usize, char)> = prev.char_indices().collect();
    let next_chars: Vec<(usize, char)> = next.char_indices().collect();

    let mut prefix = 0usize;
    while prefix < prev_chars.len()
        && prefix < next_chars.len()
        && prev_chars[prefix].1 == next_chars[prefix].1
    {
        prefix += 1;
    }

    let mut suffix = 0usize;
    while suffix + prefix < prev_chars.len()
        && suffix + prefix < next_chars.len()
        && prev_chars[prev_chars.len() - 1 - suffix].1
            == next_chars[next_chars.len() - 1 - suffix].1
    {
        suffix += 1;
    }

    let end_char_idx = next_chars.len().saturating_sub(suffix);
    if end_char_idx >= next_chars.len() {
        next.len()
    } else {
        next_chars[end_char_idx].0
    }
}

fn is_empty_list_marker_line(line: &str) -> bool {
    let rest = line.trim_start();
    if matches!(rest, "- [ ]" | "- [ ] " | "- [x]" | "- [x] " | "- [X]" | "- [X] " | "-" | "- " | "*" | "* ") {
        return true;
    }
    let digits_len = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits_len > 0 {
        let tail = &rest[digits_len..];
        if tail == "." || tail == ". " {
            return true;
        }
    }
    false
}

/// Detects a single Enter (`\n`) insertion between `prev` and `next` and either auto-continues
/// the active bullet/checkbox/numbered list or exits an empty list item cleanly.
pub fn apply_auto_list_continuation(prev: &str, next: &str) -> Option<(String, usize)> {
    if next.len() != prev.len() + 1 {
        return None;
    }
    let mut diff_byte = 0usize;
    for (a, b) in prev.chars().zip(next.chars()) {
        if a != b {
            break;
        }
        diff_byte += a.len_utf8();
    }
    let inserted_pos = clamp_char_boundary(next, diff_byte);
    if !next[inserted_pos..].starts_with('\n') {
        return None;
    }
    if &prev[..inserted_pos] != &next[..inserted_pos]
        || &prev[inserted_pos..] != &next[inserted_pos + 1..]
    {
        return None;
    }

    let before = &next[..inserted_pos];
    let after = &next[inserted_pos + 1..];
    let line_start = before.rfind('\n').map(|i| i + 1).unwrap_or(0);
    let current_line = &before[line_start..];

    if let Some(prefix) = auto_continue_list(current_line) {
        let mut out = String::with_capacity(next.len() + prefix.len());
        out.push_str(before);
        out.push('\n');
        out.push_str(&prefix);
        out.push_str(after);
        let new_cursor = inserted_pos + 1 + prefix.len();
        return Some((out, new_cursor));
    }

    if is_empty_list_marker_line(current_line) {
        let mut out = String::with_capacity(next.len());
        out.push_str(&before[..line_start]);
        out.push_str(after);
        return Some((out, line_start));
    }

    None
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '-'
}

/// Applies a Markdown toolbar action around `cursor_byte` (wrapping the word under cursor for inline
/// styles when present, or inserting at the cursor / line boundary). Returns `(new_body, new_cursor_byte)`.
pub fn apply_markdown_action_at(
    body: &str,
    cursor_byte: usize,
    action: MarkdownAction,
) -> (String, usize) {
    let pos = clamp_char_boundary(body, cursor_byte);
    let inline_wrap = match action {
        MarkdownAction::Bold => Some(("**", "**", "жирный текст")),
        MarkdownAction::Italic => Some(("*", "*", "курсив")),
        MarkdownAction::Underline => Some(("<u>", "</u>", "подчёркнуто")),
        MarkdownAction::Strikethrough => Some(("~~", "~~", "зачёркнуто")),
        _ => None,
    };

    if let Some((open, close, placeholder)) = inline_wrap {
        // Check if cursor sits inside or right at the end of a word.
        let mut word_start = pos;
        for (idx, ch) in body[..pos].char_indices().rev() {
            if is_word_char(ch) {
                word_start = idx;
            } else {
                break;
            }
        }
        let mut word_end = pos;
        for (rel, ch) in body[pos..].char_indices() {
            if is_word_char(ch) {
                word_end = pos + rel + ch.len_utf8();
            } else {
                break;
            }
        }
        if word_end > word_start {
            let word = &body[word_start..word_end];
            let mut out = String::with_capacity(body.len() + open.len() + close.len());
            out.push_str(&body[..word_start]);
            out.push_str(open);
            out.push_str(word);
            out.push_str(close);
            out.push_str(&body[word_end..]);
            let new_cursor = word_start + open.len() + word.len() + close.len();
            return (out, new_cursor);
        }

        let need_space = pos > 0 && !body[..pos].ends_with(['\n', ' ', '\t']);
        let snippet = format!("{open}{placeholder}{close}");
        let mut out = String::with_capacity(body.len() + snippet.len() + 1);
        out.push_str(&body[..pos]);
        if need_space {
            out.push(' ');
        }
        out.push_str(&snippet);
        out.push_str(&body[pos..]);
        let new_cursor = pos + usize::from(need_space) + snippet.len();
        return (out, new_cursor);
    }

    let block_snippet = match action {
        MarkdownAction::Heading2 => "## Заголовок",
        MarkdownAction::Quote => "> Цитата",
        MarkdownAction::HorizontalRule => "---",
        MarkdownAction::TodoCheckbox => "- [ ] Новая задача",
        _ => unreachable!(),
    };
    let before = &body[..pos];
    let after = &body[pos..];
    let lead_nl = if before.is_empty() || before.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    let trail_nl = if after.is_empty() || after.starts_with('\n') {
        ""
    } else {
        "\n"
    };
    let mut out = String::with_capacity(body.len() + block_snippet.len() + 2);
    out.push_str(before);
    out.push_str(lead_nl);
    out.push_str(block_snippet);
    let new_cursor = out.len();
    out.push_str(trail_nl);
    out.push_str(after);
    (out, new_cursor)
}

/// Formats an explicitly selected text range (or returns an insertion snippet when nothing is selected).
/// Preserves outer whitespace and toggles off markers when the selection is already wrapped.
pub fn format_markdown_selection(selected: Option<&str>, action: MarkdownAction) -> String {
    let raw = selected.unwrap_or("");
    let has_sel = !raw.is_empty();
    let inline = match action {
        MarkdownAction::Bold => Some(("**", "**", "жирный текст")),
        MarkdownAction::Italic => Some(("*", "*", "курсив")),
        MarkdownAction::Underline => Some(("<u>", "</u>", "подчёркнуто")),
        MarkdownAction::Strikethrough => Some(("~~", "~~", "зачёркнуто")),
        _ => None,
    };
    if let Some((open, close, ph)) = inline {
        if !has_sel {
            return format!("{open}{ph}{close}");
        }
        let lead_len = raw.len() - raw.trim_start().len();
        let trail_start = raw.trim_end().len().max(lead_len);
        let (lead, core, trail) = (&raw[..lead_len], &raw[lead_len..trail_start], &raw[trail_start..]);
        if core.is_empty() {
            return format!("{lead}{open}{ph}{close}{trail}");
        }
        let already = core.len() > open.len() + close.len()
            && core.starts_with(open)
            && core.ends_with(close)
            && !(action == MarkdownAction::Italic && core.starts_with("**") && core.ends_with("**") && !core.starts_with("***"));
        return if already {
            format!("{lead}{}{trail}", &core[open.len()..core.len() - close.len()])
        } else {
            format!("{lead}{open}{core}{close}{trail}")
        };
    }
    match action {
        MarkdownAction::HorizontalRule => {
            if has_sel { format!("{raw}\n---\n") } else { "\n---\n".into() }
        }
        MarkdownAction::Heading2 => toggle_lines_prefix(raw, "## ", "## Заголовок"),
        MarkdownAction::Quote => toggle_lines_prefix(raw, "> ", "> Цитата"),
        MarkdownAction::TodoCheckbox => toggle_lines_prefix(raw, "- [ ] ", "- [ ] "),
        _ => unreachable!(),
    }
}

fn toggle_lines_prefix(raw: &str, prefix: &str, empty_fallback: &str) -> String {
    if raw.trim().is_empty() {
        return empty_fallback.into();
    }
    raw.split('\n')
        .map(|line| {
            if line.trim().is_empty() {
                line.to_string()
            } else if let Some(rest) = line.strip_prefix(prefix) {
                rest.to_string()
            } else {
                format!("{prefix}{line}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Performs case-sensitive find-and-replace within a note body and returns `(new_body, replacements)`.
pub fn replace_all_in_note(body: &str, find: &str, replace_with: &str) -> (String, usize) {
    if find.is_empty() {
        return (body.to_string(), 0);
    }
    let count = body.matches(find).count();
    if count == 0 {
        return (body.to_string(), 0);
    }
    (body.replace(find, replace_with), count)
}

#[derive(Debug, Default)]
pub struct UndoRedoHistory {
    undo_stacks: HashMap<String, Vec<String>>,
    redo_stacks: HashMap<String, Vec<String>>,
    max_depth: usize,
}

impl UndoRedoHistory {
    pub fn new(max_depth: usize) -> Self {
        Self {
            undo_stacks: HashMap::new(),
            redo_stacks: HashMap::new(),
            max_depth: max_depth.max(10),
        }
    }

    pub fn push_snapshot(&mut self, note_id: &str, previous_body: String) {
        let stack = self.undo_stacks.entry(note_id.to_string()).or_default();
        if stack.last().map(String::as_str) == Some(previous_body.as_str()) {
            return;
        }
        stack.push(previous_body);
        if stack.len() > self.max_depth {
            stack.remove(0);
        }
        self.redo_stacks.remove(note_id);
    }

    pub fn undo(&mut self, note_id: &str, current_body: String) -> Option<String> {
        let prev = self.undo_stacks.get_mut(note_id)?.pop()?;
        self.redo_stacks
            .entry(note_id.to_string())
            .or_default()
            .push(current_body);
        Some(prev)
    }

    pub fn redo(&mut self, note_id: &str, current_body: String) -> Option<String> {
        let next = self.redo_stacks.get_mut(note_id)?.pop()?;
        self.undo_stacks
            .entry(note_id.to_string())
            .or_default()
            .push(current_body);
        Some(next)
    }
}

#[derive(Debug, Default)]
pub struct CursorMemory {
    positions: HashMap<String, (usize, f32)>,
}

impl CursorMemory {
    pub fn save(&mut self, note_id: &str, cursor_offset: usize, scroll_y: f32) {
        self.positions
            .insert(note_id.to_string(), (cursor_offset, scroll_y));
    }

    pub fn restore(&self, note_id: &str) -> (usize, f32) {
        self.positions.get(note_id).copied().unwrap_or((0, 0.0))
    }

    pub fn get(&self, note_id: &str) -> Option<(usize, f32)> {
        self.positions.get(note_id).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn continues_checklists_and_numbered_lists() {
        assert_eq!(
            auto_continue_list("- [ ] Купить молоко"),
            Some("- [ ] ".to_string())
        );
        assert_eq!(auto_continue_list("2. Шаг два"), Some("3. ".to_string()));
        assert_eq!(auto_continue_list("- [ ] "), None);
        let cont = apply_auto_list_continuation("- [ ] Пункт", "- [ ] Пункт\n");
        assert_eq!(cont.as_ref().map(|(s, _)| s.as_str()), Some("- [ ] Пункт\n- [ ] "));
        let exited = apply_auto_list_continuation("- [ ] ", "- [ ] \n");
        assert_eq!(exited.as_ref().map(|(s, _)| s.as_str()), Some(""));
    }

    #[test]
    fn wraps_word_at_cursor_for_inline_action() {
        let text = "Привет мир сегодня";
        let pos = "Привет ми".len();
        let (out, _) = apply_markdown_action_at(text, pos, MarkdownAction::Bold);
        assert_eq!(out, "Привет **мир** сегодня");
    }

    #[test]
    fn extracts_toc_and_internal_links() {
        let md = "# Главная\nТекст [Идея](:/b2c3d4e5f6a789012345678901234567)\n## План";
        let toc = extract_toc(md);
        assert_eq!(toc.len(), 2);
        assert_eq!(toc[1].level, 2);
        let links = extract_internal_links(md);
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].1, "b2c3d4e5f6a789012345678901234567");
    }
}
