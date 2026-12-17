use crate::html_to_md::{HtmlMdCtx, ListState, TableState};

pub(crate) fn handle_open_tag(ctx: &mut HtmlMdCtx, name: &str, body: &str) {
    match name {
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            let level = name[1..].parse::<usize>().unwrap_or(1).clamp(1, 6);
            ctx.ensure_newlines(2);
            ctx.push_quote_prefix_if_line_start();
            ctx.out.push_str(&"#".repeat(level));
            ctx.out.push(' ');
        }
        "p" | "section" | "article" | "header" | "footer" => {
            if ctx.lists.is_empty() && !ctx.table_stack.last().is_some_and(|t| t.in_cell) {
                ctx.ensure_newlines(2);
            } else if !ctx.out.ends_with('\n') && !ctx.out.ends_with(' ') && ctx.lists.is_empty() {
                ctx.out.push(' ');
            }
        }
        "div" => {
            if !ctx.in_pre
                && !ctx.table_stack.last().is_some_and(|t| t.in_cell)
                && !ctx.out.is_empty()
                && !ctx.out.ends_with('\n')
            {
                ctx.ensure_newlines(1);
            }
        }
        "br" => {
            if ctx.table_stack.last().is_some_and(|t| t.in_cell) {
                ctx.push_str(" ");
            } else {
                ctx.ensure_newlines(1);
                ctx.push_quote_prefix_if_line_start();
            }
        }
        "hr" => {
            ctx.ensure_newlines(2);
            ctx.out.push_str("---\n\n");
        }
        "blockquote" => {
            ctx.ensure_newlines(2);
            ctx.quote_depth += 1;
        }
        "pre" => {
            ctx.ensure_newlines(2);
            let lang = extract_attr(body, "data-lang")
                .or_else(|| extract_code_lang(body))
                .unwrap_or_default();
            ctx.in_pre = true;
            ctx.out.push_str("```");
            ctx.out.push_str(&lang);
            ctx.out.push('\n');
        }
        "code" | "kbd" => {
            if ctx.in_pre {
                if let Some(lang) = extract_code_lang(body) {
                    if ctx.out.ends_with("```\n") {
                        ctx.out.pop();
                        ctx.out.push_str(&lang);
                        ctx.out.push('\n');
                    }
                }
            } else if !ctx.in_inline_code {
                ctx.in_inline_code = true;
                ctx.push_str("`");
            }
        }
        "strong" | "b" => ctx.push_str("**"),
        "em" | "i" => ctx.push_str("*"),
        "del" | "s" | "strike" => ctx.push_str("~~"),
        "u" | "ins" => ctx.push_str("<u>"),
        "ul" => {
            if ctx.lists.is_empty() {
                ctx.ensure_newlines(2);
            } else {
                ctx.ensure_newlines(1);
            }
            ctx.lists.push(ListState { ordered: false, next_num: 1 });
        }
        "ol" => {
            if ctx.lists.is_empty() {
                ctx.ensure_newlines(2);
            } else {
                ctx.ensure_newlines(1);
            }
            let start = extract_attr(body, "start")
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(1);
            ctx.lists.push(ListState { ordered: true, next_num: start });
        }
        "li" => {
            ctx.ensure_newlines(1);
            ctx.push_quote_prefix_if_line_start();
            let depth = ctx.lists.len().saturating_sub(1);
            for _ in 0..depth {
                ctx.out.push_str("  ");
            }
            if let Some(top) = ctx.lists.last_mut() {
                if top.ordered {
                    ctx.out.push_str(&format!("{}. ", top.next_num));
                    top.next_num += 1;
                } else {
                    ctx.out.push_str("- ");
                }
            } else {
                ctx.out.push_str("- ");
            }
            ctx.pending_li_prefix = true;
            ctx.li_has_checkbox = false;
        }
        "input" => {
            let low = body.to_ascii_lowercase();
            if low.contains("checkbox") && !ctx.li_has_checkbox {
                ctx.li_has_checkbox = true;
                let checked = low.contains("checked");
                if ctx.out.ends_with("- ") {
                    ctx.out.truncate(ctx.out.len() - 2);
                }
                ctx.out.push_str(if checked { "- [x] " } else { "- [ ] " });
            }
        }
        "a" => {
            let href = extract_attr(body, "href").unwrap_or_default();
            ctx.link_stack.push((href, String::new()));
        }
        "img" => {
            let src = extract_attr(body, "src").unwrap_or_default();
            let alt = extract_attr(body, "alt").unwrap_or_default();
            if !src.is_empty() {
                ctx.push_str(&format!("![{alt}]({src})"));
            }
        }
        "table" => {
            ctx.ensure_newlines(2);
            ctx.table_stack.push(TableState::default());
        }
        "tr" => {
            if let Some(tbl) = ctx.table_stack.last_mut() {
                tbl.cur_row.clear();
                tbl.cur_is_header = false;
            }
        }
        "th" | "td" => {
            if let Some(tbl) = ctx.table_stack.last_mut() {
                if name == "th" {
                    tbl.cur_is_header = true;
                }
                tbl.in_cell = true;
                tbl.saved_out = std::mem::take(&mut ctx.out);
            }
        }
        "details" => ctx.ensure_newlines(2),
        "summary" => {
            ctx.ensure_newlines(1);
            ctx.in_summary = true;
            ctx.out.push_str("**");
        }
        _ => {}
    }
}

pub(crate) fn handle_close_tag(ctx: &mut HtmlMdCtx, name: &str) {
    match name {
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "p" | "section" | "article" => {
            if ctx.lists.is_empty() && !ctx.table_stack.last().is_some_and(|t| t.in_cell) {
                ctx.ensure_newlines(2);
            } else if ctx.lists.is_empty() && ctx.table_stack.last().is_some_and(|t| t.in_cell) {
                ctx.push_str(" ");
            }
        }
        "blockquote" => {
            ctx.quote_depth = ctx.quote_depth.saturating_sub(1);
            ctx.ensure_newlines(2);
        }
        "pre" => {
            if ctx.in_pre {
                ctx.in_pre = false;
                if !ctx.out.ends_with('\n') {
                    ctx.out.push('\n');
                }
                ctx.out.push_str("```\n\n");
            }
        }
        "code" | "kbd" => {
            if !ctx.in_pre && ctx.in_inline_code {
                ctx.in_inline_code = false;
                ctx.push_str("`");
            }
        }
        "strong" | "b" => ctx.push_str("**"),
        "em" | "i" => ctx.push_str("*"),
        "del" | "s" | "strike" => ctx.push_str("~~"),
        "u" | "ins" => ctx.push_str("</u>"),
        "ul" | "ol" => {
            ctx.lists.pop();
            if ctx.lists.is_empty() {
                ctx.ensure_newlines(2);
            }
        }
        "li" => {
            ctx.pending_li_prefix = false;
            ctx.ensure_newlines(1);
        }
        "a" => {
            if let Some((href, label)) = ctx.link_stack.pop() {
                let lbl = label.trim();
                let url = href.trim();
                if url.is_empty() || url.starts_with('#') {
                    ctx.push_str(lbl);
                } else if lbl.is_empty() || lbl == url {
                    ctx.push_str(url);
                } else {
                    ctx.push_str(&format!("[{lbl}]({url})"));
                }
            }
        }
        "th" | "td" => {
            if let Some(tbl) = ctx.table_stack.last_mut() {
                if tbl.in_cell {
                    let cell = ctx.out.trim().replace('\n', " ").replace('|', "\\|");
                    ctx.out = std::mem::take(&mut tbl.saved_out);
                    tbl.cur_row.push(cell);
                    tbl.in_cell = false;
                }
            }
        }
        "tr" => {
            if let Some(tbl) = ctx.table_stack.last_mut() {
                if !tbl.cur_row.is_empty() {
                    let is_hdr = tbl.cur_is_header && tbl.rows.is_empty();
                    let row = std::mem::take(&mut tbl.cur_row);
                    tbl.rows.push((is_hdr, row));
                }
            }
        }
        "table" => {
            if let Some(tbl) = ctx.table_stack.pop() {
                render_gfm_table(&mut ctx.out, &tbl.rows);
                ctx.ensure_newlines(2);
            }
        }
        "summary" => {
            if ctx.in_summary {
                ctx.in_summary = false;
                ctx.out.push_str("**\n\n");
            }
        }
        "details" => ctx.ensure_newlines(2),
        _ => {}
    }
}

pub(crate) fn render_gfm_table(out: &mut String, rows: &[(bool, Vec<String>)]) {
    let cols = rows.iter().map(|(_, r)| r.len()).max().unwrap_or(0);
    if cols == 0 {
        return;
    }
    for (idx, (_, row)) in rows.iter().enumerate() {
        out.push('|');
        for c in 0..cols {
            let cell = row.get(c).map(String::as_str).unwrap_or("");
            out.push(' ');
            out.push_str(cell);
            out.push_str(" |");
        }
        out.push('\n');
        if idx == 0 {
            out.push('|');
            for _ in 0..cols {
                out.push_str(" --- |");
            }
            out.push('\n');
        }
    }
}

fn extract_code_lang(body: &str) -> Option<String> {
    let cls = extract_attr(body, "class")?;
    for tok in cls.split_whitespace() {
        if let Some(lang) = tok.strip_prefix("language-").or_else(|| tok.strip_prefix("lang-")) {
            let clean = lang.trim();
            if !clean.is_empty() {
                return Some(clean.to_string());
            }
        }
    }
    None
}

fn extract_attr(tag_body: &str, attr_name: &str) -> Option<String> {
    let low = tag_body.to_ascii_lowercase();
    let needle = format!("{attr_name}=");
    let pos = low.find(&needle)?;
    let rest = tag_body[pos + needle.len()..].trim_start();
    let first = rest.chars().next()?;
    if first == '"' || first == '\'' {
        let end = rest[1..].find(first)?;
        Some(decode_html_entities(&rest[1..1 + end]))
    } else {
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        Some(decode_html_entities(&rest[..end]))
    }
}

pub(crate) fn decode_html_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    while i < input.len() {
        let rest = &input[i..];
        if rest.starts_with('&') {
            if let Some(semi) = rest.find(';').filter(|&p| p <= 10) {
                let ent = &rest[1..semi];
                let decoded = match ent {
                    "nbsp" => Some(" ".to_string()),
                    "amp" => Some("&".to_string()),
                    "lt" => Some("<".to_string()),
                    "gt" => Some(">".to_string()),
                    "quot" => Some("\"".to_string()),
                    "apos" | "#39" => Some("'".to_string()),
                    "mdash" => Some("—".to_string()),
                    "ndash" => Some("–".to_string()),
                    "laquo" => Some("«".to_string()),
                    "raquo" => Some("»".to_string()),
                    "hellip" => Some("…".to_string()),
                    _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                        u32::from_str_radix(&ent[2..], 16)
                            .ok()
                            .and_then(char::from_u32)
                            .map(|c| c.to_string())
                    }
                    _ if ent.starts_with('#') => ent[1..]
                        .parse::<u32>()
                        .ok()
                        .and_then(char::from_u32)
                        .map(|c| c.to_string()),
                    _ => None,
                };
                if let Some(rep) = decoded {
                    out.push_str(&rep);
                    i += semi + 1;
                    continue;
                }
            }
        }
        if let Some(ch) = rest.chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

pub(crate) fn normalize_markdown_output(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut blank_run = 0usize;
    for line in raw.replace("\r\n", "\n").lines() {
        let cleaned = line.trim_end();
        if cleaned.is_empty() {
            blank_run += 1;
            if blank_run <= 1 && !out.is_empty() {
                out.push('\n');
            }
        } else {
            blank_run = 0;
            out.push_str(cleaned);
            out.push('\n');
        }
    }
    out.trim().to_string()
}
