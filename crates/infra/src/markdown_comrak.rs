use crate::markdown_preview_shared::{
    apply_quote_or_callout, make_block, push_span, spans_plain, trim_spans_whitespace, InlineStyle,
};
use comrak::nodes::{AstNode, ListType, NodeValue, TableAlignment};
use comrak::{parse_document, Arena, Options};
use voicenote_core::{
    html_to_clean_lines, parse_preview_blocks, MarkdownPreviewEngine, PreviewBlock,
    PreviewBlockKind, PreviewSpan, PreviewTableCell,
};

/// Dispatches Markdown preview parsing between the lightweight built-in parser,
/// `comrak` (AST, default), and `pulldown-cmark` (streaming pull parser).
pub fn parse_preview_blocks_with_engine(
    raw: &str,
    is_html: bool,
    engine: MarkdownPreviewEngine,
) -> Vec<PreviewBlock> {
    if is_html {
        return parse_preview_blocks(raw, true);
    }
    match engine {
        MarkdownPreviewEngine::BuiltIn => parse_preview_blocks(raw, false),
        MarkdownPreviewEngine::Comrak => parse_preview_blocks_comrak(raw),
        MarkdownPreviewEngine::PulldownCmark => {
            crate::markdown_pulldown::parse_preview_blocks_pulldown(raw)
        }
    }
}

/// Parses CommonMark + GFM Markdown into structured `PreviewBlock` items using `comrak`,
/// supporting H1–H6, inline code/`<kbd>`, ordered & nested bullet/task lists, nested blockquotes
/// & GitHub Alerts (`[!NOTE]`/`[!WARNING]`), structured aligned GFM tables, footnotes,
/// `<details>/<summary>` blocks, code blocks, and Joplin `:/<id>` internal links.
pub fn parse_preview_blocks_comrak(raw: &str) -> Vec<PreviewBlock> {
    let mut options = Options::default();
    options.extension.table = true;
    options.extension.strikethrough = true;
    options.extension.tasklist = true;
    options.extension.autolink = true;
    options.extension.footnotes = true;

    let arena = Arena::new();
    let root = parse_document(&arena, raw, &options);
    let mut out = Vec::new();
    walk_blocks(root, 0, &mut out);
    out
}



fn collect_inline<'a>(
    node: &'a AstNode<'a>,
    style: InlineStyle,
    spans: &mut Vec<PreviewSpan>,
    internal_link: &mut Option<(String, String)>,
) {
    let mut cur_style = style;
    for child in node.children() {
        let data = child.data.borrow();
        match &data.value {
            NodeValue::Text(ref t) => push_span(spans, t.as_ref(), cur_style),
            NodeValue::Code(ref c) => {
                let cs = InlineStyle { is_code: true, ..cur_style };
                push_span(spans, c.literal.as_ref(), cs);
            }
            NodeValue::SoftBreak => push_span(spans, " ", cur_style),
            NodeValue::LineBreak => push_span(spans, "\n", cur_style),
            NodeValue::Strong => {
                let next = InlineStyle { bold: true, ..cur_style };
                drop(data);
                collect_inline(child, next, spans, internal_link);
            }
            NodeValue::Emph => {
                let next = InlineStyle { italic: true, ..cur_style };
                drop(data);
                collect_inline(child, next, spans, internal_link);
            }
            NodeValue::Strikethrough => {
                let next = InlineStyle { strike: true, ..cur_style };
                drop(data);
                collect_inline(child, next, spans, internal_link);
            }
            NodeValue::Link(ref link) => {
                let url = link.url.clone();
                let next = InlineStyle { underline: true, ..cur_style };
                drop(data);
                let before_len = spans.len();
                collect_inline(child, next, spans, internal_link);
                let label: String = spans[before_len..].iter().map(|s| s.text.as_str()).collect();
                if let Some(target) = url.strip_prefix(":/") {
                    if internal_link.is_none() && !target.is_empty() {
                        *internal_link = Some((label, target.to_string()));
                    }
                }
            }
            NodeValue::Image(ref img) => {
                let url = img.url.clone();
                drop(data);
                let mut alt_spans = Vec::new();
                collect_inline(child, InlineStyle::default(), &mut alt_spans, internal_link);
                let alt = spans_plain(&alt_spans);
                let label = if alt.trim().is_empty() { url } else { alt };
                if !label.trim().is_empty() {
                    push_span(spans, &format!("[🖼 {}]", label.trim()), cur_style);
                }
            }
            NodeValue::FootnoteReference(ref fr) => {
                let name = fr.name.clone();
                let cs = InlineStyle { bold: true, is_code: true, ..cur_style };
                push_span(spans, &format!("[^{name}]"), cs);
            }
            NodeValue::HtmlInline(ref html) => {
                let tag = html.trim().to_ascii_lowercase();
                if tag == "<u>" || tag == "<ins>" {
                    cur_style.underline = true;
                } else if tag == "</u>" || tag == "</ins>" {
                    cur_style.underline = false;
                } else if tag == "<kbd>" {
                    cur_style.is_code = true;
                } else if tag == "</kbd>" {
                    cur_style.is_code = false;
                } else if tag == "<mark>" {
                    cur_style.bold = true;
                } else if tag == "</mark>" {
                    cur_style.bold = false;
                } else if tag == "<br>" || tag == "<br/>" || tag == "<br />" {
                    push_span(spans, "\n", cur_style);
                }
            }
            _ => {
                drop(data);
                collect_inline(child, cur_style, spans, internal_link);
            }
        }
    }
}



fn walk_blocks<'a>(node: &'a AstNode<'a>, list_depth: usize, out: &mut Vec<PreviewBlock>) {
    for child in node.children() {
        let data = child.data.borrow();
        let line_index = data.sourcepos.start.line.saturating_sub(1);
        match &data.value {
            NodeValue::Heading(ref h) => {
                let kind = match h.level {
                    1 => PreviewBlockKind::H1,
                    2 => PreviewBlockKind::H2,
                    3 => PreviewBlockKind::H3,
                    4 => PreviewBlockKind::H4,
                    5 => PreviewBlockKind::H5,
                    _ => PreviewBlockKind::H6,
                };
                drop(data);
                let mut spans = Vec::new();
                let mut link = None;
                collect_inline(child, InlineStyle::default(), &mut spans, &mut link);
                out.push(make_block(kind, spans, false, line_index, String::new()));
            }
            NodeValue::Paragraph => {
                drop(data);
                let mut spans = Vec::new();
                let mut link = None;
                collect_inline(child, InlineStyle::default(), &mut spans, &mut link);
                let plain = spans_plain(&spans);
                if let Some((lbl, target)) = link {
                    if plain.trim() == lbl.trim() {
                        out.push(PreviewBlock {
                            kind: PreviewBlockKind::InternalLink,
                            text: if lbl.trim().is_empty() { target.clone() } else { lbl },
                            spans: Vec::new(),
                            cells: Vec::new(),
                            indent: 0,
                            marker: String::new(),
                            checked: false,
                            line_index,
                            target_id: target,
                        });
                        continue;
                    }
                }
                if !plain.trim().is_empty() {
                    out.push(make_block(
                        PreviewBlockKind::Paragraph,
                        spans,
                        false,
                        line_index,
                        String::new(),
                    ));
                }
            }
            NodeValue::BlockQuote => {
                drop(data);
                let mut quote_blocks = Vec::new();
                walk_blocks(child, list_depth, &mut quote_blocks);
                apply_quote_or_callout(&mut quote_blocks);
                out.extend(quote_blocks);
            }
            NodeValue::List(ref list) => {
                let ordered = list.list_type == ListType::Ordered;
                let mut counter = list.start;
                drop(data);
                for item in child.children() {
                    emit_list_item(item, list_depth, ordered, counter, out);
                    counter = counter.saturating_add(1);
                }
            }
            NodeValue::CodeBlock(ref cb) => {
                let lang = cb.info.trim().to_string();
                let code = cb.literal.trim_end_matches('\n').to_string();
                drop(data);
                let display = if lang.is_empty() { code } else { format!("[{lang}]\n{code}") };
                out.push(PreviewBlock {
                    kind: PreviewBlockKind::CodeBlock,
                    text: display,
                    spans: Vec::new(),
                    cells: Vec::new(),
                    indent: 0,
                    marker: String::new(),
                    checked: false,
                    line_index,
                    target_id: lang,
                });
            }
            NodeValue::Table(ref tbl) => {
                let alignments = tbl.alignments.clone();
                drop(data);
                for row in child.children() {
                    let row_data = row.data.borrow();
                    let row_line = row_data.sourcepos.start.line.saturating_sub(1);
                    let is_header = matches!(row_data.value, NodeValue::TableRow(true));
                    drop(row_data);
                    let mut cells = Vec::new();
                    let mut plain_parts = Vec::new();
                    for (col_idx, cell) in row.children().enumerate() {
                        let mut cell_spans = Vec::new();
                        let mut link = None;
                        collect_inline(
                            cell,
                            InlineStyle { bold: is_header, ..InlineStyle::default() },
                            &mut cell_spans,
                            &mut link,
                        );
                        trim_spans_whitespace(&mut cell_spans);
                        let cell_text = spans_plain(&cell_spans);
                        plain_parts.push(cell_text.clone());
                        let align = match alignments.get(col_idx) {
                            Some(TableAlignment::Center) => 1,
                            Some(TableAlignment::Right) => 2,
                            _ => 0,
                        };
                        cells.push(PreviewTableCell { spans: cell_spans, text: cell_text, align });
                    }
                    if !cells.is_empty() {
                        let joined = plain_parts.join("  │  ");
                        out.push(PreviewBlock {
                            kind: if is_header {
                                PreviewBlockKind::TableHeader
                            } else {
                                PreviewBlockKind::TableRow
                            },
                            text: joined.clone(),
                            spans: vec![PreviewSpan {
                                text: joined,
                                bold: is_header,
                                italic: false,
                                underline: false,
                                strike: false,
                                is_code: false,
                            }],
                            cells,
                            indent: 0,
                            marker: String::new(),
                            checked: is_header,
                            line_index: row_line,
                            target_id: String::new(),
                        });
                    }
                }
            }
            NodeValue::ThematicBreak => {
                drop(data);
                out.push(make_block(
                    PreviewBlockKind::HorizontalRule,
                    Vec::new(),
                    false,
                    line_index,
                    String::new(),
                ));
            }
            NodeValue::FootnoteDefinition(ref fd) => {
                let name = fd.name.clone();
                drop(data);
                let mut fn_blocks = Vec::new();
                walk_blocks(child, list_depth, &mut fn_blocks);
                if let Some(first) = fn_blocks.first_mut() {
                    let prefix = format!("[^{name}]: ");
                    first.spans.insert(
                        0,
                        PreviewSpan {
                            text: prefix,
                            bold: true,
                            italic: false,
                            underline: false,
                            strike: false,
                            is_code: true,
                        },
                    );
                    first.text = spans_plain(&first.spans);
                    first.indent = first.indent.max(1);
                }
                out.extend(fn_blocks);
            }
            NodeValue::HtmlBlock(ref hb) => {
                let raw_html = hb.literal.clone();
                drop(data);
                let cleaned = html_to_clean_lines(&raw_html);
                for line in cleaned.lines().map(str::trim).filter(|l| !l.is_empty()) {
                    let spans = voicenote_core::parse_inline_spans(line);
                    out.push(make_block(
                        PreviewBlockKind::Paragraph,
                        spans,
                        false,
                        line_index,
                        String::new(),
                    ));
                }
            }
            _ => {
                drop(data);
                walk_blocks(child, list_depth, out);
            }
        }
    }
}

fn emit_list_item<'a>(
    item: &'a AstNode<'a>,
    depth: usize,
    ordered: bool,
    number: usize,
    out: &mut Vec<PreviewBlock>,
) {
    let data = item.data.borrow();
    let line_index = data.sourcepos.start.line.saturating_sub(1);
    let task_checked = match &data.value {
        NodeValue::TaskItem(ref ti) => Some(ti.symbol.is_some()),
        _ => None,
    };
    drop(data);

    let mut item_spans = Vec::new();
    let mut link = None;
    let mut nested_lists = Vec::new();
    for sub in item.children() {
        if matches!(sub.data.borrow().value, NodeValue::List(_)) {
            nested_lists.push(sub);
        } else {
            if !item_spans.is_empty() {
                push_span(&mut item_spans, " ", InlineStyle::default());
            }
            collect_inline(sub, InlineStyle::default(), &mut item_spans, &mut link);
        }
    }

    let indent = depth.min(6) as u8;
    if let Some(checked) = task_checked {
        out.push(PreviewBlock {
            kind: PreviewBlockKind::TodoItem,
            text: spans_plain(&item_spans),
            spans: item_spans,
            cells: Vec::new(),
            indent,
            marker: String::new(),
            checked,
            line_index,
            target_id: String::new(),
        });
    } else if ordered {
        out.push(PreviewBlock {
            kind: PreviewBlockKind::OrderedItem,
            text: spans_plain(&item_spans),
            spans: item_spans,
            cells: Vec::new(),
            indent,
            marker: format!("{number}."),
            checked: false,
            line_index,
            target_id: String::new(),
        });
    } else {
        let marker = match depth % 3 {
            0 => "•",
            1 => "◦",
            _ => "▪",
        };
        out.push(PreviewBlock {
            kind: PreviewBlockKind::BulletItem,
            text: spans_plain(&item_spans),
            spans: item_spans,
            cells: Vec::new(),
            indent,
            marker: marker.to_string(),
            checked: false,
            line_index,
            target_id: String::new(),
        });
    }

    for nested in nested_lists {
        let nl = nested.data.borrow();
        let (sub_ordered, mut sub_counter) = match &nl.value {
            NodeValue::List(ref l) => (l.list_type == ListType::Ordered, l.start),
            _ => (false, 1),
        };
        drop(nl);
        for sub_item in nested.children() {
            emit_list_item(sub_item, depth + 1, sub_ordered, sub_counter, out);
            sub_counter = sub_counter.saturating_add(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comrak_parses_gfm_tables_callouts_footnotes_and_lists() {
        let md = "# H1\n###### H6\n\n- [x] Done\n1. Step **one**\n\n> [!WARNING]\n> Watch out\n\n`inline` [^1]\n\n[^1]: Note text\n\n| Товар | Цена |\n| :--- | ---: |\n| **Хлеб** | 60 |\n";
        let blocks = parse_preview_blocks_comrak(md);
        assert!(blocks.iter().any(|b| b.kind == PreviewBlockKind::H1 && b.text == "H1"));
        assert!(blocks.iter().any(|b| b.kind == PreviewBlockKind::H6 && b.text == "H6"));
        assert!(blocks.iter().any(|b| b.kind == PreviewBlockKind::TodoItem && b.checked));
        assert!(blocks.iter().any(|b| b.kind == PreviewBlockKind::OrderedItem && b.marker == "1."));
        assert!(blocks.iter().any(|b| b.kind == PreviewBlockKind::Callout && b.target_id == "warning"));
        assert!(blocks.iter().any(|b| b.spans.iter().any(|s| s.is_code && s.text == "inline")));
        assert!(blocks.iter().any(|b| b.kind == PreviewBlockKind::TableHeader && b.cells.len() == 2));
        let row = blocks.iter().find(|b| b.kind == PreviewBlockKind::TableRow).unwrap();
        assert_eq!(row.cells[1].align, 2);
        assert!(row.cells[0].spans.iter().any(|s| s.bold && s.text == "Хлеб"));
    }
}
