use crate::markdown_preview_shared::{
    apply_quote_or_callout, make_block, push_span, spans_plain, trim_spans_whitespace, InlineStyle,
};
use pulldown_cmark::{Alignment, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use voicenote_core::{
    html_to_clean_lines, parse_inline_spans, PreviewBlock, PreviewBlockKind, PreviewSpan,
    PreviewTableCell,
};

/// Parses CommonMark + GFM Markdown into structured `PreviewBlock` items using `pulldown-cmark`,
/// supporting H1–H6, inline code/`<kbd>`, ordered & nested lists, blockquotes & GitHub Alerts,
/// structured aligned GFM tables, footnotes, `<details>/<summary>`, tasks, and Joplin `:/<id>` links.
pub fn parse_preview_blocks_pulldown(raw: &str) -> Vec<PreviewBlock> {
    let mut opts = Options::empty();
    opts.insert(Options::ENABLE_TABLES);
    opts.insert(Options::ENABLE_STRIKETHROUGH);
    opts.insert(Options::ENABLE_TASKLISTS);
    opts.insert(Options::ENABLE_FOOTNOTES);

    let mut out = Vec::new();
    let mut style = InlineStyle::default();
    let mut quote_stack: Vec<usize> = Vec::new();
    let mut footnote_stack: Vec<(String, usize)> = Vec::new();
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

    let mut table_alignments: Vec<Alignment> = Vec::new();
    let mut in_table_head = false;
    let mut in_table_cell = false;
    let mut row_line: usize = 0;
    let mut row_cells: Vec<PreviewTableCell> = Vec::new();
    let mut cell_spans: Vec<PreviewSpan> = Vec::new();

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
                        HeadingLevel::H3 => PreviewBlockKind::H3,
                        HeadingLevel::H4 => PreviewBlockKind::H4,
                        HeadingLevel::H5 => PreviewBlockKind::H5,
                        HeadingLevel::H6 => PreviewBlockKind::H6,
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
                Tag::BlockQuote(..) => quote_stack.push(out.len()),
                Tag::FootnoteDefinition(label) => footnote_stack.push((label.to_string(), out.len())),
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
                            &mut out, &list_stack, item_task_checked, item_line,
                            &mut cur_spans, &mut block_link,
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
                Tag::Table(aligns) => table_alignments = aligns,
                Tag::TableHead => {
                    in_table_head = true;
                    row_line = ev_line;
                    row_cells.clear();
                }
                Tag::TableRow => {
                    row_line = ev_line;
                    row_cells.clear();
                }
                Tag::TableCell => {
                    in_table_cell = true;
                    cell_spans.clear();
                }
                Tag::Strong => style.bold = true,
                Tag::Emphasis => style.italic = true,
                Tag::Strikethrough => style.strike = true,
                Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. } => {
                    active_link = Some(LinkAcc { url: dest_url.to_string(), label: String::new() });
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
                        emit_paragraph_or_link(&mut out, spans, link, !quote_stack.is_empty(), block_line);
                    }
                }
                TagEnd::BlockQuote(..) => {
                    if let Some(start_idx) = quote_stack.pop() {
                        if start_idx < out.len() {
                            let mut slice = out.split_off(start_idx);
                            apply_quote_or_callout(&mut slice);
                            out.extend(slice);
                        }
                    }
                }
                TagEnd::FootnoteDefinition => {
                    if let Some((lbl, start_idx)) = footnote_stack.pop() {
                        if let Some(first) = out.get_mut(start_idx) {
                            first.spans.insert(0, PreviewSpan {
                                text: format!("[^{lbl}]: "),
                                bold: true, italic: false, underline: false, strike: false, is_code: true,
                            });
                            first.text = spans_plain(&first.spans);
                            first.indent = first.indent.max(1);
                        }
                    }
                }
                TagEnd::CodeBlock => {
                    in_code_block = false;
                    let code = code_buf.trim_end_matches('\n').to_string();
                    let lang = std::mem::take(&mut code_lang);
                    let display = if lang.is_empty() { code } else { format!("[{lang}]\n{code}") };
                    out.push(PreviewBlock {
                        kind: PreviewBlockKind::CodeBlock,
                        text: display,
                        spans: Vec::new(),
                        cells: Vec::new(),
                        indent: 0,
                        marker: String::new(),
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
                            &mut out, &list_stack, item_task_checked, item_line,
                            &mut cur_spans, &mut block_link,
                        );
                    }
                    if let Some(top) = list_stack.last_mut() {
                        top.next_num = top.next_num.saturating_add(1);
                    }
                    item_depth = item_depth.saturating_sub(1);
                    item_task_checked = None;
                    item_emitted_top = false;
                }
                TagEnd::Table(_) => table_alignments.clear(),
                TagEnd::TableCell => {
                    in_table_cell = false;
                    let mut spans = std::mem::take(&mut cell_spans);
                    trim_spans_whitespace(&mut spans);
                    let text = spans_plain(&spans);
                    let align = match table_alignments.get(row_cells.len()) {
                        Some(Alignment::Center) => 1,
                        Some(Alignment::Right) => 2,
                        _ => 0,
                    };
                    row_cells.push(PreviewTableCell { spans, text, align });
                }
                TagEnd::TableHead => {
                    in_table_head = false;
                    emit_table_row(&mut out, &mut row_cells, true, row_line);
                }
                TagEnd::TableRow => emit_table_row(&mut out, &mut row_cells, false, row_line),
                TagEnd::Strong => style.bold = false,
                TagEnd::Emphasis => style.italic = false,
                TagEnd::Strikethrough => style.strike = false,
                TagEnd::Link => {
                    if let Some(acc) = active_link.take() {
                        if let Some(id) = extract_joplin_target(&acc.url) {
                            block_link = Some((acc.label.clone(), id));
                        }
                        let ls = InlineStyle { underline: true, bold: style.bold || in_table_head, ..style };
                        let txt = if acc.label.is_empty() { acc.url } else { acc.label };
                        let target = if in_table_cell { &mut cell_spans } else { &mut cur_spans };
                        push_span(target, &txt, ls);
                    }
                }
                TagEnd::Image => {
                    if let Some(acc) = active_link.take() {
                        let st = InlineStyle { bold: style.bold || in_table_head, ..style };
                        if let Some(id) = extract_joplin_target(&acc.url) {
                            let lbl = if acc.label.trim().is_empty() { "Вложение".to_string() } else { acc.label };
                            block_link = Some((lbl.clone(), id));
                            let target = if in_table_cell { &mut cell_spans } else { &mut cur_spans };
                            push_span(target, &lbl, st);
                        } else {
                            let raw_lbl = if acc.label.trim().is_empty() { acc.url } else { acc.label };
                            let lbl = format!("[🖼 {}]", raw_lbl.trim());
                            let target = if in_table_cell { &mut cell_spans } else { &mut cur_spans };
                            push_span(target, &lbl, st);
                        }
                    }
                }
                _ => {}
            },
            Event::Text(t) => {
                let st = InlineStyle { bold: style.bold || in_table_head, ..style };
                if in_code_block {
                    code_buf.push_str(&t);
                } else if let Some(acc) = active_link.as_mut() {
                    acc.label.push_str(&t);
                } else if in_table_cell {
                    push_span(&mut cell_spans, &t, st);
                } else {
                    push_span(&mut cur_spans, &t, style);
                }
            }
            Event::Code(c) => {
                let cs = InlineStyle { is_code: true, bold: style.bold || in_table_head, ..style };
                if in_code_block {
                    code_buf.push_str(&c);
                } else if let Some(acc) = active_link.as_mut() {
                    acc.label.push_str(&c);
                } else if in_table_cell {
                    push_span(&mut cell_spans, &c, cs);
                } else {
                    push_span(&mut cur_spans, &c, cs);
                }
            }
            Event::FootnoteReference(label) => {
                let cs = InlineStyle { bold: true, is_code: true, ..style };
                let target = if in_table_cell { &mut cell_spans } else { &mut cur_spans };
                push_span(target, &format!("[^{label}]"), cs);
            }
            Event::InlineHtml(h) => {
                let lower = h.trim().to_ascii_lowercase();
                if lower == "<u>" || lower == "<ins>" {
                    style.underline = true;
                } else if lower == "</u>" || lower == "</ins>" {
                    style.underline = false;
                } else if lower == "<kbd>" {
                    style.is_code = true;
                } else if lower == "</kbd>" {
                    style.is_code = false;
                } else if (lower == "<br>" || lower == "<br/>" || lower == "<br />") && !in_table_cell {
                    push_span(&mut cur_spans, "\n", style);
                }
            }
            Event::Html(h) => {
                let cleaned = html_to_clean_lines(&h);
                for line in cleaned.lines().map(str::trim).filter(|l| !l.is_empty()) {
                    let spans = parse_inline_spans(line);
                    out.push(make_block(PreviewBlockKind::Paragraph, spans, false, ev_line, String::new()));
                }
            }
            Event::SoftBreak => {
                if in_table_cell {
                    push_span(&mut cell_spans, " ", InlineStyle { bold: style.bold || in_table_head, ..style });
                } else if in_code_block {
                    code_buf.push('\n');
                } else {
                    push_span(&mut cur_spans, " ", style);
                }
            }
            Event::HardBreak => {
                if in_table_cell {
                    push_span(&mut cell_spans, " ", InlineStyle { bold: style.bold || in_table_head, ..style });
                } else {
                    push_span(&mut cur_spans, "\n", style);
                }
            }
            Event::Rule => {
                out.push(make_block(PreviewBlockKind::HorizontalRule, Vec::new(), false, ev_line, String::new()));
            }
            Event::TaskListMarker(checked) => item_task_checked = Some(checked),
            _ => {}
        }
    }
    out
}

struct ListCtx { ordered: bool, next_num: u64 }
struct LinkAcc { url: String, label: String }

fn byte_offset_to_line(raw: &str, offset: usize) -> usize {
    raw.as_bytes()[..offset.min(raw.len())].iter().filter(|&&b| b == b'\n').count()
}

fn extract_joplin_target(url: &str) -> Option<String> {
    let id = url.trim().strip_prefix(":/")?.trim();
    if id.is_empty() { None } else { Some(id.to_string()) }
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
                    spans: Vec::new(), cells: Vec::new(), indent: 0, marker: String::new(),
                    checked: false, line_index, target_id: target,
                });
                return;
            }
        }
    }
    if !plain.trim().is_empty() {
        out.push(make_block(PreviewBlockKind::Paragraph, spans, false, line_index, String::new()));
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
    let spans = std::mem::take(cur_spans);
    let _ = block_link.take();
    let depth = list_stack.len().saturating_sub(1);
    let indent = depth.min(6) as u8;
    let ordered = list_stack.last().map(|l| l.ordered).unwrap_or(false);
    let num = list_stack.last().map(|l| l.next_num).unwrap_or(1);
    if let Some(checked) = task_checked {
        out.push(PreviewBlock {
            kind: PreviewBlockKind::TodoItem, text: spans_plain(&spans), spans,
            cells: Vec::new(), indent, marker: String::new(), checked, line_index, target_id: String::new(),
        });
    } else if ordered {
        out.push(PreviewBlock {
            kind: PreviewBlockKind::OrderedItem, text: spans_plain(&spans), spans,
            cells: Vec::new(), indent, marker: format!("{num}."), checked: false, line_index, target_id: String::new(),
        });
    } else if !spans_plain(&spans).trim().is_empty() {
        let marker = match depth % 3 { 0 => "•", 1 => "◦", _ => "▪" };
        out.push(PreviewBlock {
            kind: PreviewBlockKind::BulletItem, text: spans_plain(&spans), spans,
            cells: Vec::new(), indent, marker: marker.into(), checked: false, line_index, target_id: String::new(),
        });
    }
}

fn emit_table_row(
    out: &mut Vec<PreviewBlock>,
    cells: &mut Vec<PreviewTableCell>,
    is_header: bool,
    line_index: usize,
) {
    let taken = std::mem::take(cells);
    if taken.is_empty() { return; }
    let joined = taken.iter().map(|c| c.text.as_str()).collect::<Vec<_>>().join("  │  ");
    out.push(PreviewBlock {
        kind: if is_header { PreviewBlockKind::TableHeader } else { PreviewBlockKind::TableRow },
        text: joined.clone(),
        spans: vec![PreviewSpan { text: joined, bold: is_header, italic: false, underline: false, strike: false, is_code: false }],
        cells: taken, indent: 0, marker: String::new(), checked: is_header, line_index, target_id: String::new(),
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pulldown_parses_headings_tasks_code_tables_callouts_and_links() {
        let md = "# Заголовок\n#### H4\n\n- [x] Готово\n1. Пункт\n\n> [!NOTE]\n> Заметка `код`\n\n| Товар | Сумма |\n| --- | ---: |\n| **Кофе** | 250 |\n\n```rust\nlet x = 1;\n```\n\n[Ссылка](:/abc123)\n";
        let blocks = parse_preview_blocks_pulldown(md);
        assert!(blocks.iter().any(|b| b.kind == PreviewBlockKind::H1 && b.text == "Заголовок"));
        assert!(blocks.iter().any(|b| b.kind == PreviewBlockKind::H4 && b.text == "H4"));
        assert!(blocks.iter().any(|b| b.kind == PreviewBlockKind::TodoItem && b.checked));
        assert!(blocks.iter().any(|b| b.kind == PreviewBlockKind::OrderedItem && b.marker == "1."));
        assert!(blocks.iter().any(|b| b.kind == PreviewBlockKind::Callout && b.target_id == "note"));
        assert!(blocks.iter().any(|b| b.kind == PreviewBlockKind::TableHeader && b.cells.len() == 2));
        let row = blocks.iter().find(|b| b.kind == PreviewBlockKind::TableRow).unwrap();
        assert_eq!(row.cells[1].align, 2);
        assert!(row.cells[0].spans.iter().any(|s| s.bold && s.text == "Кофе"));
        assert!(blocks.iter().any(|b| b.kind == PreviewBlockKind::CodeBlock && b.target_id == "rust"));
        assert!(blocks.iter().any(|b| b.kind == PreviewBlockKind::InternalLink && b.target_id == "abc123"));
    }
}
