use crate::markdown::extract_internal_links;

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
pub struct PreviewSpan {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewBlock {
    pub kind: PreviewBlockKind,
    pub text: String,
    pub spans: Vec<PreviewSpan>,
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
        .replace("<hr/>", "\n---\n")
        .replace("<strong>", "**")
        .replace("</strong>", "**")
        .replace("<b>", "**")
        .replace("</b>", "**")
        .replace("<em>", "*")
        .replace("</em>", "*")
        .replace("<i>", "*")
        .replace("</i>", "*")
        .replace("<del>", "~~")
        .replace("</del>", "~~")
        .replace("<s>", "~~")
        .replace("</s>", "~~")
        .replace("<u>", "\x01U_START\x01")
        .replace("</u>", "\x01U_END\x01");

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
        .replace("\x01U_START\x01", "<u>")
        .replace("\x01U_END\x01", "</u>")
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"");
    s
}

/// Parses inline Markdown/underline formatting (`**bold**`, `*italic*`, `~~strike~~`, `<u>underline</u>`)
/// into styled spans for Slint preview rendering.
pub fn parse_inline_spans(raw: &str) -> Vec<PreviewSpan> {
    #[derive(Clone, Copy, Default, PartialEq, Eq)]
    struct Style {
        bold: bool,
        italic: bool,
        underline: bool,
        strike: bool,
    }

    let mut spans: Vec<PreviewSpan> = Vec::new();
    let mut cur = String::new();
    let mut st = Style::default();
    let mut i = 0usize;

    let flush = |cur: &mut String, st: Style, spans: &mut Vec<PreviewSpan>| {
        if cur.is_empty() {
            return;
        }
        if let Some(last) = spans.last_mut() {
            if last.bold == st.bold
                && last.italic == st.italic
                && last.underline == st.underline
                && last.strike == st.strike
            {
                last.text.push_str(cur);
                cur.clear();
                return;
            }
        }
        spans.push(PreviewSpan {
            text: std::mem::take(cur),
            bold: st.bold,
            italic: st.italic,
            underline: st.underline,
            strike: st.strike,
        });
    };

    while i < raw.len() {
        let rest = &raw[i..];
        if rest.starts_with("***") {
            flush(&mut cur, st, &mut spans);
            st.bold = !st.bold;
            st.italic = !st.italic;
            i += 3;
        } else if rest.starts_with("**") {
            flush(&mut cur, st, &mut spans);
            st.bold = !st.bold;
            i += 2;
        } else if rest.starts_with("~~") {
            flush(&mut cur, st, &mut spans);
            st.strike = !st.strike;
            i += 2;
        } else if rest.starts_with("<u>") {
            flush(&mut cur, st, &mut spans);
            st.underline = true;
            i += 3;
        } else if rest.starts_with("</u>") {
            flush(&mut cur, st, &mut spans);
            st.underline = false;
            i += 4;
        } else if rest.starts_with('*') {
            flush(&mut cur, st, &mut spans);
            st.italic = !st.italic;
            i += 1;
        } else if rest.starts_with('`') {
            cur.push('`');
            i += 1;
        } else if let Some(ch) = rest.chars().next() {
            cur.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    flush(&mut cur, st, &mut spans);
    if spans.is_empty() {
        spans.push(PreviewSpan {
            text: String::new(),
            bold: false,
            italic: false,
            underline: false,
            strike: false,
        });
    }
    spans
}

fn block_with_spans(kind: PreviewBlockKind, raw_text: &str, checked: bool, line_index: usize) -> PreviewBlock {
    let spans = parse_inline_spans(raw_text);
    let plain = spans.iter().map(|s| s.text.as_str()).collect::<String>();
    PreviewBlock {
        kind,
        text: plain,
        spans,
        checked,
        line_index,
        target_id: String::new(),
    }
}

/// Parses Markdown (or Joplin HTML) into structured native preview blocks with inline rich-text spans.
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
                spans: Vec::new(),
                checked: false,
                line_index: idx,
                target_id: String::new(),
            });
        } else if let Some(rest) = trimmed.strip_prefix("### ") {
            blocks.push(block_with_spans(PreviewBlockKind::H3, rest.trim(), false, idx));
        } else if let Some(rest) = trimmed.strip_prefix("## ") {
            blocks.push(block_with_spans(PreviewBlockKind::H2, rest.trim(), false, idx));
        } else if let Some(rest) = trimmed.strip_prefix("# ") {
            blocks.push(block_with_spans(PreviewBlockKind::H1, rest.trim(), false, idx));
        } else if let Some(rest) = trimmed.strip_prefix("> ") {
            blocks.push(block_with_spans(PreviewBlockKind::Quote, rest.trim(), false, idx));
        } else if let Some(rest) = trimmed.strip_prefix("- [ ] ") {
            blocks.push(block_with_spans(PreviewBlockKind::TodoItem, rest.trim(), false, idx));
        } else if let Some(rest) = trimmed
            .strip_prefix("- [x] ")
            .or_else(|| trimmed.strip_prefix("- [X] "))
        {
            blocks.push(block_with_spans(PreviewBlockKind::TodoItem, rest.trim(), true, idx));
        } else if let Some(rest) = trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix("* ")) {
            blocks.push(block_with_spans(PreviewBlockKind::BulletItem, rest.trim(), false, idx));
        } else if let Some((label, target_id)) = extract_internal_links(trimmed).into_iter().next() {
            let display = if label.is_empty() { target_id.clone() } else { label };
            blocks.push(PreviewBlock {
                kind: PreviewBlockKind::InternalLink,
                text: display.clone(),
                spans: vec![PreviewSpan {
                    text: display,
                    bold: false,
                    italic: false,
                    underline: true,
                    strike: false,
                }],
                checked: false,
                line_index: idx,
                target_id,
            });
        } else {
            blocks.push(block_with_spans(PreviewBlockKind::Paragraph, trimmed, false, idx));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_inline_bold_italic_underline_strike_spans() {
        let spans = parse_inline_spans("Обычный **жирный** *курсив* <u>подч</u> ~~зачерк~~");
        assert_eq!(spans.len(), 8);
        assert!(spans[1].bold);
        assert!(spans[3].italic);
        assert!(spans[5].underline);
        assert!(spans[7].strike);
    }
}
