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

/// Appends or wraps a Markdown snippet in the note body.
pub fn apply_markdown_action(body: &str, action: MarkdownAction) -> String {
    let snippet = match action {
        MarkdownAction::Bold => "**жирный текст**",
        MarkdownAction::Italic => "*курсив*",
        MarkdownAction::Strikethrough => "~~зачёркнуто~~",
        MarkdownAction::Heading2 => "\n## Заголовок\n",
        MarkdownAction::Quote => "\n> Цитата\n",
        MarkdownAction::HorizontalRule => "\n---\n",
        MarkdownAction::TodoCheckbox => "\n- [ ] Новая задача",
    };
    if body.is_empty() {
        snippet.trim_start_matches('\n').to_string()
    } else {
        format!("{body}{snippet}")
    }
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewBlockKind {
    H1,
    H2,
    H3,
    Paragraph,
    Quote,
    BulletItem,
    TodoItem,
    HorizontalRule,
    InternalLink,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewBlock {
    pub kind: PreviewBlockKind,
    pub text: String,
    pub checked: bool,
    pub line_index: usize,
    pub target_id: String,
}

/// Converts HTML fragments imported from Joplin into clean Markdown-like lines for safe native preview.
pub fn html_to_clean_lines(html: &str) -> String {
    let mut s = html
        .replace("\r\n", "\n")
        .replace("<br>", "\n")
        .replace("<br/>", "\n")
        .replace("<br />", "\n")
        .replace("</p>", "\n")
        .replace("</div>", "\n")
        .replace("</li>", "\n")
        .replace("<h1>", "\n# ")
        .replace("</h1>", "\n")
        .replace("<h2>", "\n## ")
        .replace("</h2>", "\n")
        .replace("<h3>", "\n### ")
        .replace("</h3>", "\n")
        .replace("<li>", "- ")
        .replace("<blockquote>", "\n> ")
        .replace("</blockquote>", "\n")
        .replace("<hr>", "\n---\n")
        .replace("<hr/>", "\n---\n");

    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for ch in s.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    s = out
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"");
    s
}

/// Parses Markdown (or Joplin HTML) into structured native preview blocks for Slint.
pub fn parse_preview_blocks(raw: &str, is_html: bool) -> Vec<PreviewBlock> {
    let normalized = if is_html {
        html_to_clean_lines(raw)
    } else {
        raw.to_string()
    };
    let mut blocks = Vec::new();
    for (idx, line) in normalized.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed == "---" || trimmed == "***" || trimmed == "___" {
            blocks.push(PreviewBlock {
                kind: PreviewBlockKind::HorizontalRule,
                text: String::new(),
                checked: false,
                line_index: idx,
                target_id: String::new(),
            });
        } else if let Some(rest) = trimmed.strip_prefix("### ") {
            blocks.push(PreviewBlock {
                kind: PreviewBlockKind::H3,
                text: rest.trim().to_string(),
                checked: false,
                line_index: idx,
                target_id: String::new(),
            });
        } else if let Some(rest) = trimmed.strip_prefix("## ") {
            blocks.push(PreviewBlock {
                kind: PreviewBlockKind::H2,
                text: rest.trim().to_string(),
                checked: false,
                line_index: idx,
                target_id: String::new(),
            });
        } else if let Some(rest) = trimmed.strip_prefix("# ") {
            blocks.push(PreviewBlock {
                kind: PreviewBlockKind::H1,
                text: rest.trim().to_string(),
                checked: false,
                line_index: idx,
                target_id: String::new(),
            });
        } else if let Some(rest) = trimmed.strip_prefix("> ") {
            blocks.push(PreviewBlock {
                kind: PreviewBlockKind::Quote,
                text: rest.trim().to_string(),
                checked: false,
                line_index: idx,
                target_id: String::new(),
            });
        } else if let Some(rest) = trimmed.strip_prefix("- [ ] ") {
            blocks.push(PreviewBlock {
                kind: PreviewBlockKind::TodoItem,
                text: rest.trim().to_string(),
                checked: false,
                line_index: idx,
                target_id: String::new(),
            });
        } else if let Some(rest) = trimmed
            .strip_prefix("- [x] ")
            .or_else(|| trimmed.strip_prefix("- [X] "))
        {
            blocks.push(PreviewBlock {
                kind: PreviewBlockKind::TodoItem,
                text: rest.trim().to_string(),
                checked: true,
                line_index: idx,
                target_id: String::new(),
            });
        } else if let Some(rest) = trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix("* ")) {
            blocks.push(PreviewBlock {
                kind: PreviewBlockKind::BulletItem,
                text: rest.trim().to_string(),
                checked: false,
                line_index: idx,
                target_id: String::new(),
            });
        } else if let Some((label, target_id)) = extract_internal_links(trimmed).into_iter().next() {
            blocks.push(PreviewBlock {
                kind: PreviewBlockKind::InternalLink,
                text: if label.is_empty() { target_id.clone() } else { label },
                checked: false,
                line_index: idx,
                target_id,
            });
        } else {
            blocks.push(PreviewBlock {
                kind: PreviewBlockKind::Paragraph,
                text: trimmed.replace("**", "").replace("~~", ""),
                checked: false,
                line_index: idx,
                target_id: String::new(),
            });
        }
    }
    blocks
}

/// Toggles `- [ ] ` <-> `- [x] ` at the exact 0-based `line_index`.
pub fn toggle_markdown_checkbox_at_line(body: &str, line_index: usize) -> Option<String> {
    let mut lines: Vec<String> = body.lines().map(ToString::to_string).collect();
    let line = lines.get_mut(line_index)?;
    let indent_len = line.len() - line.trim_start().len();
    let indent = &line[..indent_len];
    let rest = &line[indent_len..];
    if let Some(tail) = rest.strip_prefix("- [ ] ") {
        *line = format!("{indent}- [x] {tail}");
    } else if let Some(tail) = rest
        .strip_prefix("- [x] ")
        .or_else(|| rest.strip_prefix("- [X] "))
    {
        *line = format!("{indent}- [ ] {tail}");
    } else {
        return None;
    }
    let mut rebuilt = lines.join("\n");
    if body.ends_with('\n') {
        rebuilt.push('\n');
    }
    Some(rebuilt)
}
