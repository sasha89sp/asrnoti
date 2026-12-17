use voicenote_core::{PreviewBlock, PreviewBlockKind, PreviewSpan};

#[derive(Clone, Copy, Default)]
pub(crate) struct InlineStyle {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub is_code: bool,
}

pub(crate) fn push_span(spans: &mut Vec<PreviewSpan>, text: &str, style: InlineStyle) {
    if text.is_empty() {
        return;
    }
    if let Some(last) = spans.last_mut() {
        if last.bold == style.bold
            && last.italic == style.italic
            && last.underline == style.underline
            && last.strike == style.strike
            && last.is_code == style.is_code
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
        is_code: style.is_code,
    });
}

pub(crate) fn spans_plain(spans: &[PreviewSpan]) -> String {
    spans.iter().map(|s| s.text.as_str()).collect()
}

pub(crate) fn trim_spans_whitespace(spans: &mut Vec<PreviewSpan>) {
    while let Some(first) = spans.first_mut() {
        let trimmed = first.text.trim_start().to_string();
        if trimmed.is_empty() {
            spans.remove(0);
        } else {
            first.text = trimmed;
            break;
        }
    }
    while let Some(last) = spans.last_mut() {
        let trimmed = last.text.trim_end().to_string();
        if trimmed.is_empty() {
            spans.pop();
        } else {
            last.text = trimmed;
            break;
        }
    }
}

pub(crate) fn make_block(
    kind: PreviewBlockKind,
    spans: Vec<PreviewSpan>,
    checked: bool,
    line_index: usize,
    target_id: String,
) -> PreviewBlock {
    let text = spans_plain(&spans);
    PreviewBlock {
        kind,
        text,
        spans,
        cells: Vec::new(),
        indent: 0,
        marker: if kind == PreviewBlockKind::BulletItem { "•".into() } else { String::new() },
        checked,
        line_index,
        target_id,
    }
}

pub(crate) fn detect_callout_marker(text: &str) -> Option<(&'static str, usize)> {
    let trimmed = text.trim_start();
    let offset = text.len() - trimmed.len();
    for (tag, key) in [
        ("[!NOTE]", "note"),
        ("[!TIP]", "tip"),
        ("[!IMPORTANT]", "important"),
        ("[!WARNING]", "warning"),
        ("[!CAUTION]", "caution"),
    ] {
        if trimmed
            .get(..tag.len())
            .is_some_and(|p| p.eq_ignore_ascii_case(tag))
        {
            return Some((key, offset + tag.len()));
        }
    }
    None
}

pub(crate) fn apply_quote_or_callout(blocks: &mut Vec<PreviewBlock>) {
    if blocks.is_empty() {
        return;
    }
    if let Some((callout_key, strip_len)) = detect_callout_marker(&blocks[0].text) {
        if let Some(first_span) = blocks[0].spans.first_mut() {
            if first_span.text.len() >= strip_len && first_span.text.is_char_boundary(strip_len) {
                first_span.text = first_span.text[strip_len..].trim_start().to_string();
            }
        }
        trim_spans_whitespace(&mut blocks[0].spans);
        blocks[0].text = spans_plain(&blocks[0].spans);
        if blocks[0].text.trim().is_empty() && blocks.len() > 1 {
            blocks.remove(0);
        }
        for b in blocks.iter_mut() {
            b.kind = PreviewBlockKind::Callout;
            b.target_id = callout_key.to_string();
            b.indent = b.indent.saturating_add(1).min(4);
        }
        return;
    }
    for b in blocks.iter_mut() {
        if b.kind != PreviewBlockKind::Callout {
            b.kind = PreviewBlockKind::Quote;
        }
        b.indent = b.indent.saturating_add(1).min(4);
    }
}
