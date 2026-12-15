use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use voicenote_core::{PreviewBlock, PreviewBlockKind, PreviewSpan};

/// Parses CommonMark + GFM Markdown into `PreviewBlock` items using `pulldown-cmark`,
/// supporting headings, lists, interactive task checkboxes with 0-based line indices,
/// fenced/indented code blocks, quotes, GFM tables, inline styles, and Joplin `:/<id>` links.
pub fn parse_preview_blocks_pulldown(raw: &str) -> Vec<PreviewBlock> {
    let mut opts = Options::empty();
    opts.insert(Options::ENABLE_TABLES);
    opts.insert(Options::ENABLE_STRIKETHROUGH);
    opts.insert(Options::ENABLE_TASKLISTS);

    let mut out = Vec::new();
    let mut style = InlineStyle::default();
    let mut in_quote = false;
    let mut heading_kind: Option<PreviewBlockKind> = None;
    let mut in_paragraph = false;
    let mut in_code_block = false;
    let mut code_lang = String::new();
    let mut code_buf = String::new();
    let mut block_line: usize = 0;

    let mut list_stack: Vec<ListCtx> = Vec::new();
    let mut item_depth: usize = 0;
    let mut item_line: usize = 0;
    let mut item_task_checked: Option<bool> = None;
    let mut item_emitted_top = false;

    let mut in_table_head = false;
    let mut in_table_row = false;
    let mut in_table_cell = false;
    let mut row_line: usize = 0;
    let mut row_cells: Vec<String> = Vec::new();
    let mut cell_buf = String::new();

    let mut cur_spans: Vec<PreviewSpan> = Vec::new();
    let mut active_link: Option<LinkAcc> = None;
    let mut block_link: Option<(String, String)> = None;

    for (ev, range) in Parser::new_ext(raw, opts).into_offset_iter() {
        let ev_line = byte_offset_to_line(raw, range.start);
        match ev {
            Event::Start(tag) => match tag {
                Tag::Heading { level, .. } => {
                    heading_kind = Some(match level {
                        HeadingLevel::H1 => PreviewBlockKind::H1,
                        HeadingLevel::H2 => PreviewBlockKind::H2,
                        _ => PreviewBlockKind::H3,
                    });
                    block_line = ev_line;
                    cur_spans.clear();
                    block_link = None;
                }
                Tag::Paragraph => {
                    if item_depth == 0 {
                        in_paragraph = true;
                        block_line = ev_line;
                        cur_spans.clear();
                        block_link = None;
                    } else if !cur_spans.is_empty() {
                        push_span(&mut cur_spans, " ", InlineStyle::default());
                    }
                }
                Tag::BlockQuote(..) => {
                    in_quote = true;
                }
                Tag::CodeBlock(kind) => {
                    in_code_block = true;
                    block_line = ev_line;
                    code_buf.clear();
                    code_lang = match kind {
                        CodeBlockKind::Fenced(lang) => lang.trim().to_string(),
                        CodeBlockKind::Indented => String::new(),
                    };
                }
                Tag::List(start_num) => {
                    if item_depth > 0 && !cur_spans.is_empty() && !item_emitted_top {
                        emit_list_item(
                            &mut out,
                            &list_stack,
                            item_task_checked,
                            item_line,
                            &mut cur_spans,
                            &mut block_link,
                        );
                        item_emitted_top = true;
                    }
                    list_stack.push(ListCtx {
                        ordered: start_num.is_some(),
                        next_num: start_num.unwrap_or(1),
                    });
                }
                Tag::Item => {
                    item_depth = item_depth.saturating_add(1);
                    item_line = ev_line;
                    item_task_checked = None;
                    item_emitted_top = false;
                    cur_spans.clear();
                    block_link = None;
                }
                Tag::TableHead => {
                    in_table_head = true;
                    row_line = ev_line;
                    row_cells.clear();
                }
                Tag::TableRow => {
                    in_table_row = true;
                    row_line = ev_line;
                    row_cells.clear();
                }
                Tag::TableCell => {
                    in_table_cell = true;
                    cell_buf.clear();
                }
                Tag::Strong => style.bold = true,
                Tag::Emphasis => style.italic = true,
                Tag::Strikethrough => style.strike = true,
                Tag::Link { dest_url, .. } => {
                    active_link = Some(LinkAcc {
                        url: dest_url.to_string(),
                        label: String::new(),
                    });
                }
                Tag::Image { dest_url, .. } => {
                    active_link = Some(LinkAcc {
                        url: dest_url.to_string(),
                        label: String::new(),
                    });
                }
                _ => {}
            },
            Event::End(tag_end) => match tag_end {
                TagEnd::Heading(_) => {
                    let kind = heading_kind.take().unwrap_or(PreviewBlockKind::H3);
                    let spans = std::mem::take(&mut cur_spans);
                    if !spans_plain(&spans).trim().is_empty() {
                        out.push(make_block(kind, spans, false, block_line, String::new()));
                    }
                    block_link = None;
                }
                TagEnd::Paragraph => {
                    if in_paragraph {
                        in_paragraph = false;
                        let spans = std::mem::take(&mut cur_spans);
                        let link = block_link.take();
                        emit_paragraph_or_link(&mut out, spans, link, in_quote, block_line);
                    }
                }
                TagEnd::BlockQuote(..) => {
                    in_quote = false;
                }
                TagEnd::CodeBlock => {
                    in_code_block = false;
                    let code = code_buf.trim_end_matches('\n').to_string();
                    let lang = std::mem::take(&mut code_lang);
                    let display = if lang.is_empty() {
                        code
                    } else {
                        format!("[{lang}]\n{code}")
                    };
                    out.push(PreviewBlock {
                        kind: PreviewBlockKind::CodeBlock,
                        text: display,
                        spans: Vec::new(),
                        checked: false,
                        line_index: block_line,
                        target_id: lang,
                    });
                    code_buf.clear();
                }
                TagEnd::List(_) => {
                    list_stack.pop();
                }
                TagEnd::Item => {
                    if !item_emitted_top && (!cur_spans.is_empty() || item_task_checked.is_some()) {
                        emit_list_item(
                            &mut out,
                            &list_stack,
                            item_task_checked,
                            item_line,
                            &mut cur_spans,
                            &mut block_link,
                        );
                    }
                    if let Some(top) = list_stack.last_mut() {
                        top.next_num = top.next_num.saturating_add(1);
                    }
                    item_depth = item_depth.saturating_sub(1);
                    item_task_checked = None;
                    item_emitted_top = false;
                }
                TagEnd::TableCell => {
                    in_table_cell = false;
                    row_cells.push(std::mem::take(&mut cell_buf).trim().to_string());
                }
                TagEnd::TableHead => {
                    in_table_head = false;
                    emit_table_row(&mut out, &mut row_cells, true, row_line);
                }
                TagEnd::TableRow => {
                    in_table_row = false;
                    emit_table_row(&mut out, &mut row_cells, false, row_line);
                }
                TagEnd::Strong => style.bold = false,
                TagEnd::Emphasis => style.italic = false,
                TagEnd::Strikethrough => style.strike = false,
                TagEnd::Link => {
                    if let Some(acc) = active_link.take() {
                        if let Some(id) = extract_joplin_target(&acc.url) {
                            block_link = Some((acc.label.clone(), id));
                        }
                        if in_table_cell {
                            cell_buf.push_str(&acc.label);
                        } else {
                            let mut ls = style;
                            ls.underline = true;
                            let txt = if acc.label.is_empty() { acc.url } else { acc.label };
                            push_span(&mut cur_spans, &txt, ls);
                        }
                    }
                }
                TagEnd::Image => {
                    if let Some(acc) = active_link.take() {
                        if let Some(id) = extract_joplin_target(&acc.url) {
                            let lbl = if acc.label.trim().is_empty() {
                                "Вложение".to_string()
                            } else {
                                acc.label
                            };
                            block_link = Some((lbl.clone(), id));
                            if in_table_cell {
                                cell_buf.push_str(&lbl);
                            } else {
                                push_span(&mut cur_spans, &lbl, style);
                            }
                        } else {
                            let lbl = if acc.label.is_empty() { acc.url } else { acc.label };
                            if in_table_cell {
                                cell_buf.push_str(&lbl);
                            } else {
                                push_span(&mut cur_spans, &lbl, style);
                            }
                        }
                    }
                }
                _ => {}
            },
            Event::Text(t) => {
                if in_code_block {
                    code_buf.push_str(&t);
                } else if let Some(acc) = active_link.as_mut() {
                    acc.label.push_str(&t);
                } else if in_table_cell {
                    cell_buf.push_str(&t);
                } else {
                    push_span(&mut cur_spans, &t, style);
                }
            }
            Event::Code(c) => {
                if in_code_block {
                    code_buf.push_str(&c);
                } else if let Some(acc) = active_link.as_mut() {
                    acc.label.push_str(&c);
                } else if in_table_cell {
                    cell_buf.push_str(&c);
                } else {
                    let mut cs = style;
                    cs.bold = true;
                    push_span(&mut cur_spans, &c, cs);
                }
            }
            Event::InlineHtml(h) | Event::Html(h) => {
                let lower = h.trim().to_ascii_lowercase();
                if lower == "<u>" {
                    style.underline = true;
                } else if lower == "</u>" {
                    style.underline = false;
                } else if lower == "<br>" || lower == "<br/>" || lower == "<br />" {
                    if !in_table_cell {
                        push_span(&mut cur_spans, "\n", style);
                    }
                }
            }
            Event::SoftBreak => {
                if in_table_cell {
                    cell_buf.push(' ');
                } else if in_code_block {
                    code_buf.push('\n');
                } else {
                    push_span(&mut cur_spans, " ", style);
                }
            }
            Event::HardBreak => {
                if in_table_cell {
                    cell_buf.push(' ');
                } else {
                    push_span(&mut cur_spans, "\n", style);
                }
            }
            Event::Rule => {
                out.push(PreviewBlock {
                    kind: PreviewBlockKind::HorizontalRule,
                    text: String::new(),
                    spans: Vec::new(),
                    checked: false,
                    line_index: ev_line,
                    target_id: String::new(),
                });
            }
            Event::TaskListMarker(checked) => {
                item_task_checked = Some(checked);
            }
            _ => {}
        }
    }

    let _ = (in_table_head, in_table_row);
    out
}

#[derive(Clone, Copy, Default)]
struct InlineStyle {
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
}

struct ListCtx {
    ordered: bool,
    next_num: u64,
}

struct LinkAcc {
    url: String,
    label: String,
}

fn byte_offset_to_line(raw: &str, offset: usize) -> usize {
    let clamped = offset.min(raw.len());
    raw.as_bytes()[..clamped].iter().filter(|&&b| b == b'\n').count()
}

fn extract_joplin_target(url: &str) -> Option<String> {
    let rest = url.trim().strip_prefix(":/")?;
    let id = rest.trim();
    if id.is_empty() { None } else { Some(id.to_string()) }
}

fn push_span(spans: &mut Vec<PreviewSpan>, text: &str, style: InlineStyle) {
    if text.is_empty() {
        return;
    }
    if let Some(last) = spans.last_mut() {
        if last.bold == style.bold
            && last.italic == style.italic
            && last.underline == style.underline
            && last.strike == style.strike
        {
            last.text.push_str(text);
            return;
        }
    }
    spans.push(PreviewSpan {
        text: text.to_string(),
        bold: style.bold,
        italic: style.italic,
        underline: style.underline,
        strike: style.strike,
    });
}

fn spans_plain(spans: &[PreviewSpan]) -> String {
    let mut s = String::new();
    for sp in spans {
        s.push_str(&sp.text);
    }
    s
}

fn make_block(
    kind: PreviewBlockKind,
    spans: Vec<PreviewSpan>,
    checked: bool,
    line_index: usize,
    target_id: String,
) -> PreviewBlock {
    let text = spans_plain(&spans);
    PreviewBlock { kind, text, spans, checked, line_index, target_id }
}

fn emit_paragraph_or_link(
    out: &mut Vec<PreviewBlock>,
    spans: Vec<PreviewSpan>,
    link: Option<(String, String)>,
    in_quote: bool,
    line_index: usize,
) {
    let plain = spans_plain(&spans);
    if !in_quote {
        if let Some((lbl, target)) = link {
            if plain.trim() == lbl.trim() {
                out.push(PreviewBlock {
                    kind: PreviewBlockKind::InternalLink,
                    text: if lbl.trim().is_empty() { target.clone() } else { lbl },
                    spans: Vec::new(),
                    checked: false,
                    line_index,
                    target_id: target,
                });
                return;
            }
        }
    }
    if !plain.trim().is_empty() {
        let kind = if in_quote { PreviewBlockKind::Quote } else { PreviewBlockKind::Paragraph };
        out.push(make_block(kind, spans, false, line_index, String::new()));
    }
}

fn emit_list_item(
    out: &mut Vec<PreviewBlock>,
    list_stack: &[ListCtx],
    task_checked: Option<bool>,
    line_index: usize,
    cur_spans: &mut Vec<PreviewSpan>,
    block_link: &mut Option<(String, String)>,
) {
    let mut spans = std::mem::take(cur_spans);
    let _ = block_link.take();
    let depth = list_stack.len().saturating_sub(1);
    let indent = "  ".repeat(depth);
    let ordered = list_stack.last().map(|l| l.ordered).unwrap_or(false);
    let num = list_stack.last().map(|l| l.next_num).unwrap_or(1);

    if let Some(checked) = task_checked {
        if !indent.is_empty() {
            spans.insert(0, PreviewSpan { text: indent, bold: false, italic: false, underline: false, strike: false });
        }
        out.push(make_block(PreviewBlockKind::TodoItem, spans, checked, line_index, String::new()));
    } else {
        let prefix = if ordered { format!("{indent}{num}. ") } else { indent };
        if !prefix.is_empty() {
            spans.insert(0, PreviewSpan { text: prefix, bold: false, italic: false, underline: false, strike: false });
        }
        if !spans_plain(&spans).trim().is_empty() {
            out.push(make_block(PreviewBlockKind::BulletItem, spans, false, line_index, String::new()));
        }
    }
}

fn emit_table_row(
    out: &mut Vec<PreviewBlock>,
    cells: &mut Vec<String>,
    is_header: bool,
    line_index: usize,
) {
    let taken = std::mem::take(cells);
    if taken.is_empty() {
        return;
    }
    let joined = taken.join("  │  ");
    let spans = vec![PreviewSpan {
        text: joined.clone(),
        bold: is_header,
        italic: false,
        underline: false,
        strike: false,
    }];
    out.push(PreviewBlock {
        kind: if is_header { PreviewBlockKind::TableHeader } else { PreviewBlockKind::TableRow },
        text: joined,
        spans,
        checked: is_header,
        line_index,
        target_id: String::new(),
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pulldown_parses_headings_tasks_code_tables_and_links() {
        let md = "# Заголовок\n\n- [x] Готово\n- [ ] Сделать\n\n| Товар | Сумма |\n| --- | --- |\n| Кофе | 250 |\n\n```rust\nlet x = 1;\n```\n\n[Ссылка](:/abc123)\n";
        let blocks = parse_preview_blocks_pulldown(md);
        assert!(blocks.iter().any(|b| b.kind == PreviewBlockKind::H1 && b.text == "Заголовок"));
        assert!(blocks.iter().any(|b| b.kind == PreviewBlockKind::TodoItem && b.checked && b.line_index == 2));
        assert!(blocks.iter().any(|b| b.kind == PreviewBlockKind::TodoItem && !b.checked && b.line_index == 3));
        assert!(blocks.iter().any(|b| b.kind == PreviewBlockKind::TableHeader && b.text.contains("Товар")));
        assert!(blocks.iter().any(|b| b.kind == PreviewBlockKind::TableRow && b.text.contains("250")));
        assert!(blocks.iter().any(|b| b.kind == PreviewBlockKind::CodeBlock && b.target_id == "rust"));
        assert!(blocks.iter().any(|b| b.kind == PreviewBlockKind::InternalLink && b.target_id == "abc123"));
    }
}
