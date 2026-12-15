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
    CodeBlock,
    TableHeader,
    TableRow,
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

fn strip_tag_blocks(input: &str, tag: &str) -> String {
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut out = String::with_capacity(input.len());
    let lower = input.to_ascii_lowercase();
    let mut pos = 0usize;
    while pos < input.len() {
        if let Some(rel_start) = lower[pos..].find(&open) {
            let start = pos + rel_start;
            out.push_str(&input[pos..start]);
            if let Some(rel_end) = lower[start..].find(&close) {
                pos = start + rel_end + close.len();
            } else {
                break;
            }
        } else {
            out.push_str(&input[pos..]);
            break;
        }
    }
    out
}

fn convert_html_internal_anchors(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let lower = input.to_ascii_lowercase();
    let mut pos = 0usize;
    while pos < input.len() {
        let Some(rel_a) = lower[pos..].find("<a ") else {
            out.push_str(&input[pos..]);
            break;
        };
        let a_start = pos + rel_a;
        out.push_str(&input[pos..a_start]);
        let Some(rel_gt) = input[a_start..].find('>') else {
            out.push_str(&input[a_start..]);
            break;
        };
        let tag_end = a_start + rel_gt + 1;
        let open_tag = &input[a_start..tag_end];
        let Some(rel_close) = lower[tag_end..].find("</a>") else {
            out.push_str(&input[a_start..]);
            break;
        };
        let inner = &input[tag_end..tag_end + rel_close];
        let after = tag_end + rel_close + 4;
        if let Some(href_pos) = open_tag.to_ascii_lowercase().find("href=") {
            let val_rest = open_tag[href_pos + 5..].trim_start();
            let quote = val_rest.chars().next();
            let href = if matches!(quote, Some('"') | Some('\'')) {
                let q = quote.unwrap();
                val_rest[1..].split(q).next().unwrap_or("")
            } else {
                val_rest.split_whitespace().next().unwrap_or("")
            };
            if let Some(target_id) = href.strip_prefix(":/") {
                let clean_label = inner.trim();
                let label = if clean_label.is_empty() { target_id } else { clean_label };
                out.push_str(&format!("\n[{label}](:/{target_id})\n"));
                pos = after;
                continue;
            }
        }
        out.push_str(inner);
        pos = after;
    }
    out
}

fn convert_html_checkboxes(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let lower = input.to_ascii_lowercase();
    let mut pos = 0usize;
    while pos < input.len() {
        let Some(rel) = lower[pos..].find("<input") else {
            out.push_str(&input[pos..]);
            break;
        };
        let start = pos + rel;
        out.push_str(&input[pos..start]);
        let Some(rel_gt) = input[start..].find('>') else {
            out.push_str(&input[start..]);
            break;
        };
        let end = start + rel_gt + 1;
        let tag_low = &lower[start..end];
        if tag_low.contains("checkbox") {
            if tag_low.contains("checked") {
                out.push_str("\n- [x] ");
            } else {
                out.push_str("\n- [ ] ");
            }
        }
        pos = end;
    }
    out
}

/// Converts HTML fragments imported from Joplin into clean Markdown-like lines for safe native preview.
pub fn html_to_clean_lines(html: &str) -> String {
    let cleaned = strip_tag_blocks(&strip_tag_blocks(html, "script"), "style");
    let cleaned = convert_html_checkboxes(&convert_html_internal_anchors(&cleaned));
    let mut s = cleaned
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
        .replace("<h4>", "\n### ")
        .replace("</h4>", "\n")
        .replace("<h5>", "\n### ")
        .replace("</h5>", "\n")
        .replace("<h6>", "\n### ")
        .replace("</h6>", "\n")
        .replace("<li>", "\n- ")
        .replace("<blockquote>", "\n> ")
        .replace("</blockquote>", "\n")
        .replace("<hr>", "\n---\n")
        .replace("<hr/>", "\n---\n")
        .replace("<hr />", "\n---\n")
        .replace("<code>", "`")
        .replace("</code>", "`")
        .replace("<pre>", "\n")
        .replace("</pre>", "\n")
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
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'");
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
