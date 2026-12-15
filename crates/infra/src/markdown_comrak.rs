use comrak::nodes::{AstNode, ListType, NodeValue};
use comrak::{parse_document, Arena, Options};
use voicenote_core::{
    parse_preview_blocks, MarkdownPreviewEngine, PreviewBlock, PreviewBlockKind, PreviewSpan,
};

/// Dispatches Markdown preview parsing between the lightweight built-in parser
/// (default), `comrak` (AST), and `pulldown-cmark` (streaming pull parser).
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

/// Parses CommonMark + GitHub Flavored Markdown into `PreviewBlock` items using `comrak`,
/// supporting GFM tables, fenced code blocks, task lists with source line indices,
/// nested lists, strikethrough, autolinks, and Joplin `:/<id>` internal links.
pub fn parse_preview_blocks_comrak(raw: &str) -> Vec<PreviewBlock> {
    let mut options = Options::default();
    options.extension.table = true;
    options.extension.strikethrough = true;
    options.extension.tasklist = true;
    options.extension.autolink = true;

    let arena = Arena::new();
    let root = parse_document(&arena, raw, &options);
    let mut out = Vec::new();
    walk_blocks(root, 0, &mut out);
    out
}

#[derive(Clone, Copy, Default)]
struct InlineStyle {
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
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
            NodeValue::Text(ref t) => {
                let s: &str = t.as_ref();
                push_span(spans, s, cur_style);
            }
            NodeValue::Code(ref c) => {
                let lit: &str = c.literal.as_ref();
                push_span(spans, &format!("`{lit}`"), cur_style);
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
                let alt_fallback = img.url.clone();
                drop(data);
                let before_len = spans.len();
                collect_inline(child, cur_style, spans, internal_link);
                if spans.len() == before_len && !alt_fallback.is_empty() {
                    push_span(spans, &format!("[{alt_fallback}]"), cur_style);
                }
            }
            NodeValue::HtmlInline(ref html) => {
                let tag = html.trim().to_ascii_lowercase();
                if tag == "<u>" || tag == "<ins>" {
                    cur_style.underline = true;
                } else if tag == "</u>" || tag == "</ins>" {
                    cur_style.underline = false;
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

fn spans_plain_text(spans: &[PreviewSpan]) -> String {
    spans.iter().map(|s| s.text.as_str()).collect()
}

fn make_block(
    kind: PreviewBlockKind,
    spans: Vec<PreviewSpan>,
    checked: bool,
    line_index: usize,
    target_id: String,
) -> PreviewBlock {
    let text = spans_plain_text(&spans);
    PreviewBlock { kind, text, spans, checked, line_index, target_id }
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
                    _ => PreviewBlockKind::H3,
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
                let plain = spans_plain_text(&spans);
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
                for mut qb in quote_blocks {
                    qb.kind = PreviewBlockKind::Quote;
                    out.push(qb);
                }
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
                    line_index,
                    target_id: lang,
                });
            }
            NodeValue::Table(_) => {
                drop(data);
                for row in child.children() {
                    let row_data = row.data.borrow();
                    let row_line = row_data.sourcepos.start.line.saturating_sub(1);
                    let is_header = matches!(row_data.value, NodeValue::TableRow(true));
                    drop(row_data);
                    let mut cells = Vec::new();
                    for cell in row.children() {
                        let mut cell_spans = Vec::new();
                        let mut link = None;
                        collect_inline(cell, InlineStyle::default(), &mut cell_spans, &mut link);
                        cells.push(spans_plain_text(&cell_spans).trim().to_string());
                    }
                    if !cells.is_empty() {
                        let joined = cells.join("  │  ");
                        let spans = vec![PreviewSpan {
                            text: joined.clone(),
                            bold: is_header,
                            italic: false,
                            underline: false,
                            strike: false,
                        }];
                        out.push(PreviewBlock {
                            kind: if is_header {
                                PreviewBlockKind::TableHeader
                            } else {
                                PreviewBlockKind::TableRow
                            },
                            text: joined,
                            spans,
                            checked: is_header,
                            line_index: row_line,
                            target_id: String::new(),
                        });
                    }
                }
            }
            NodeValue::ThematicBreak => {
                drop(data);
                out.push(PreviewBlock {
                    kind: PreviewBlockKind::HorizontalRule,
                    text: String::new(),
                    spans: Vec::new(),
                    checked: false,
                    line_index,
                    target_id: String::new(),
                });
            }
            NodeValue::HtmlBlock(ref hb) => {
                let txt = hb.literal.trim().to_string();
                drop(data);
                if !txt.is_empty() {
                    out.push(PreviewBlock {
                        kind: PreviewBlockKind::Paragraph,
                        text: txt,
                        spans: Vec::new(),
                        checked: false,
                        line_index,
                        target_id: String::new(),
                    });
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

    let indent = "  ".repeat(depth);
    let mut item_spans = Vec::new();
    let mut link = None;
    let mut nested_lists = Vec::new();

    for sub in item.children() {
        let is_list = matches!(sub.data.borrow().value, NodeValue::List(_));
        if is_list {
            nested_lists.push(sub);
        } else {
            if !item_spans.is_empty() {
                push_span(&mut item_spans, " ", InlineStyle::default());
            }
            collect_inline(sub, InlineStyle::default(), &mut item_spans, &mut link);
        }
    }

    if let Some(checked) = task_checked {
        let text = if indent.is_empty() {
            spans_plain_text(&item_spans)
        } else {
            format!("{indent}{}", spans_plain_text(&item_spans))
        };
        out.push(PreviewBlock {
            kind: PreviewBlockKind::TodoItem,
            text,
            spans: item_spans,
            checked,
            line_index,
            target_id: String::new(),
        });
    } else {
        let prefix = if ordered {
            format!("{indent}{number}. ")
        } else {
            indent
        };
        if !prefix.is_empty() {
            item_spans.insert(
                0,
                PreviewSpan {
                    text: prefix,
                    bold: ordered,
                    italic: false,
                    underline: false,
                    strike: false,
                },
            );
        }
        out.push(make_block(
            PreviewBlockKind::BulletItem,
            item_spans,
            false,
            line_index,
            String::new(),
        ));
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
    fn comrak_parses_gfm_tables_code_and_tasks() {
        let md = "# Заголовок\n\n- [x] Готово\n- [ ] Сделать\n\n```rust\nlet x = 1;\n```\n\n| Товар | Цена |\n|---|---|\n| Хлеб | 60 |\n";
        let blocks = parse_preview_blocks_comrak(md);
        assert!(blocks.iter().any(|b| b.kind == PreviewBlockKind::H1 && b.text == "Заголовок"));
        assert!(blocks.iter().any(|b| b.kind == PreviewBlockKind::TodoItem && b.checked && b.line_index == 2));
        assert!(blocks.iter().any(|b| b.kind == PreviewBlockKind::TodoItem && !b.checked && b.line_index == 3));
        assert!(blocks.iter().any(|b| b.kind == PreviewBlockKind::CodeBlock && b.text.contains("let x = 1;")));
        assert!(blocks.iter().any(|b| b.kind == PreviewBlockKind::TableHeader && b.text.contains("Товар")));
        assert!(blocks.iter().any(|b| b.kind == PreviewBlockKind::TableRow && b.text.contains("Хлеб")));
    }
}
