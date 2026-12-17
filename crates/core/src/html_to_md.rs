//! Converts HTML fragments (including Windows `CF_HTML` clipboard payloads) into clean Markdown.

use crate::html_to_md_helpers::{decode_html_entities, handle_close_tag, handle_open_tag, normalize_markdown_output};

const FRAG_START: &str = "<!--StartFragment-->";
const FRAG_END: &str = "<!--EndFragment-->";

/// Extracts the HTML fragment from a Windows `CF_HTML` clipboard payload when present.
pub fn extract_cf_html_fragment(raw: &str) -> &str {
    if let Some(s) = raw.find(FRAG_START) {
        let after = &raw[s + FRAG_START.len()..];
        if let Some(e) = after.find(FRAG_END) {
            return &after[..e];
        }
        return after;
    }
    if let Some(idx) = raw.find('<') {
        return &raw[idx..];
    }
    raw
}

/// Returns true when `html` contains real rich formatting/structure and `plain` is not already raw Markdown/code.
pub fn is_rich_html_worth_converting(html: &str, plain: Option<&str>) -> bool {
    let frag = extract_cf_html_fragment(html);
    let low = frag.to_ascii_lowercase();
    if low.contains("vscode-editor-data") {
        return false;
    }
    if let Some(txt) = plain {
        let md_lines = txt
            .lines()
            .filter(|l| {
                let t = l.trim_start();
                t.starts_with("# ")
                    || t.starts_with("## ")
                    || t.starts_with("### ")
                    || t.starts_with("```")
                    || t.starts_with("- [ ] ")
                    || t.starts_with("- [x] ")
                    || (t.starts_with('|') && t.matches('|').count() >= 2)
            })
            .count();
        if md_lines >= 2 {
            return false;
        }
    }
    const RICH_TAGS: [&str; 21] = [
        "<h1", "<h2", "<h3", "<h4", "<h5", "<h6", "<p", "<ul", "<ol", "<li", "<table",
        "<blockquote", "<strong", "<b", "<em", "<i", "<del", "<s", "<a ", "<kbd", "<details",
    ];
    RICH_TAGS.iter().any(|t| low.contains(t))
}

#[derive(Clone, Debug)]
pub(crate) struct ListState {
    pub ordered: bool,
    pub next_num: usize,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct TableState {
    pub rows: Vec<(bool, Vec<String>)>,
    pub cur_row: Vec<String>,
    pub cur_is_header: bool,
    pub in_cell: bool,
    pub saved_out: String,
}

pub(crate) struct HtmlMdCtx {
    pub out: String,
    pub in_pre: bool,
    pub in_inline_code: bool,
    pub quote_depth: usize,
    pub lists: Vec<ListState>,
    pub link_stack: Vec<(String, String)>,
    pub table_stack: Vec<TableState>,
    pub skip_tag: Option<String>,
    pub pending_li_prefix: bool,
    pub li_has_checkbox: bool,
    pub in_summary: bool,
}

impl HtmlMdCtx {
    fn new() -> Self {
        Self {
            out: String::new(),
            in_pre: false,
            in_inline_code: false,
            quote_depth: 0,
            lists: Vec::new(),
            link_stack: Vec::new(),
            table_stack: Vec::new(),
            skip_tag: None,
            pending_li_prefix: false,
            li_has_checkbox: false,
            in_summary: false,
        }
    }

    fn active_buf(&mut self) -> &mut String {
        if let Some((_, label)) = self.link_stack.last_mut() {
            label
        } else {
            &mut self.out
        }
    }

    pub(crate) fn push_str(&mut self, s: &str) {
        self.active_buf().push_str(s);
    }

    pub(crate) fn ensure_newlines(&mut self, count: usize) {
        if self.table_stack.last().is_some_and(|t| t.in_cell) || !self.link_stack.is_empty() {
            return;
        }
        let trailing = self.out.chars().rev().take_while(|&c| c == '\n').count();
        for _ in trailing..count {
            self.out.push('\n');
        }
    }

    pub(crate) fn push_quote_prefix_if_line_start(&mut self) {
        if self.quote_depth > 0
            && (self.out.is_empty() || self.out.ends_with('\n'))
            && !self.table_stack.last().is_some_and(|t| t.in_cell)
        {
            for _ in 0..self.quote_depth {
                self.out.push_str("> ");
            }
        }
    }
}

/// Converts an HTML fragment (or Windows `CF_HTML` clipboard payload) into clean Markdown.
pub fn html_to_markdown(raw_html: &str) -> String {
    let frag = extract_cf_html_fragment(raw_html);
    let mut ctx = HtmlMdCtx::new();
    let bytes = frag.as_bytes();
    let mut i = 0usize;

    while i < bytes.len() {
        if bytes[i] == b'<' {
            if frag[i..].starts_with("<!--") {
                if let Some(rel_end) = frag[i + 4..].find("-->") {
                    i += 4 + rel_end + 3;
                    continue;
                }
            }
            if let Some(gt_rel) = find_tag_end(&frag[i..]) {
                let raw_tag = &frag[i + 1..i + gt_rel];
                handle_tag(&mut ctx, raw_tag);
                i += gt_rel + 1;
                continue;
            }
        }
        let next_lt = frag[i..].find('<').map(|r| i + r).unwrap_or(bytes.len());
        let text = decode_html_entities(&frag[i..next_lt]);
        if ctx.skip_tag.is_none() {
            emit_text(&mut ctx, &text);
        }
        i = next_lt;
    }

    normalize_markdown_output(&ctx.out)
}

fn find_tag_end(s: &str) -> Option<usize> {
    let mut quote: Option<u8> = None;
    for (idx, &b) in s.as_bytes().iter().enumerate().skip(1) {
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None if b == b'"' || b == b'\'' => quote = Some(b),
            None if b == b'>' => return Some(idx),
            None => {}
        }
    }
    None
}

fn emit_text(ctx: &mut HtmlMdCtx, text: &str) {
    if ctx.in_pre {
        ctx.push_str(&text.replace("\r\n", "\n"));
        return;
    }
    let collapsed = collapse_inline_whitespace(text);
    if collapsed.is_empty() {
        return;
    }
    let trimmed_only_ws = collapsed == " ";
    if trimmed_only_ws && (ctx.out.is_empty() || ctx.out.ends_with('\n') || ctx.out.ends_with(' ')) {
        return;
    }
    if ctx.pending_li_prefix {
        ctx.pending_li_prefix = false;
    }
    ctx.push_quote_prefix_if_line_start();
    if (ctx.out.is_empty() || ctx.out.ends_with('\n')) && collapsed.starts_with(' ') {
        ctx.push_str(collapsed.trim_start());
    } else {
        ctx.push_str(&collapsed);
    }
}

fn collapse_inline_whitespace(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut prev_ws = false;
    for ch in input.chars() {
        if ch == '\u{00A0}' {
            out.push(' ');
            prev_ws = false;
        } else if ch.is_whitespace() {
            if !prev_ws {
                out.push(' ');
                prev_ws = true;
            }
        } else {
            out.push(ch);
            prev_ws = false;
        }
    }
    out
}

fn handle_tag(ctx: &mut HtmlMdCtx, raw_tag: &str) {
    let trimmed = raw_tag.trim();
    if trimmed.is_empty() || trimmed.starts_with('!') || trimmed.starts_with('?') {
        return;
    }
    let is_close = trimmed.starts_with('/');
    let self_close = trimmed.ends_with('/');
    let body = trimmed.trim_start_matches('/').trim_end_matches('/').trim();
    let name = body
        .split(|c: char| c.is_whitespace())
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();

    if let Some(skip) = &ctx.skip_tag {
        if is_close && *skip == name {
            ctx.skip_tag = None;
        }
        return;
    }
    if !is_close && !self_close && matches!(name.as_str(), "script" | "style" | "noscript" | "svg") {
        ctx.skip_tag = Some(name);
        return;
    }

    if is_close {
        handle_close_tag(ctx, &name);
    } else {
        handle_open_tag(ctx, &name, body);
        if self_close && matches!(name.as_str(), "code" | "strong" | "b" | "em" | "i" | "a") {
            handle_close_tag(ctx, &name);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_cf_html_headings_lists_code_and_tables_to_markdown() {
        let cf = "Version:0.9\r\n<!--StartFragment--><h1>Тест</h1><p>Обычный <strong>жирный</strong> и <a href=\"https://rust-lang.org\">Rust</a></p><ul><li>Пункт</li><li><input type=\"checkbox\" checked>Задача</li></ul><pre><code class=\"language-rust\">let x = 1;</code></pre><table><tr><th>Имя</th><th>Балл</th></tr><tr><td>Алиса</td><td>100</td></tr></table><!--EndFragment-->";
        let md = html_to_markdown(cf);
        assert!(md.contains("# Тест"));
        assert!(md.contains("**жирный**"));
        assert!(md.contains("[Rust](https://rust-lang.org)"));
        assert!(md.contains("- Пункт"));
        assert!(md.contains("- [x] Задача"));
        assert!(md.contains("```rust\nlet x = 1;\n```"));
        assert!(md.contains("| Имя | Балл |\n| --- | --- |\n| Алиса | 100 |"));
    }

    #[test]
    fn skips_converting_when_plain_text_is_already_raw_markdown() {
        let html = "<pre><code># Заголовок\n\n- [ ] Задача\n</code></pre>";
        let plain = "# Заголовок\n\n- [ ] Задача\n";
        assert!(!is_rich_html_worth_converting(html, Some(plain)));
        assert!(is_rich_html_worth_converting("<h1>Title</h1><p>Text</p>", Some("TitleText")));
    }
}
