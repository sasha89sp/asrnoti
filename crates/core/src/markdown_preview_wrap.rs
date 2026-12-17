use crate::markdown_preview::PreviewSpan;

/// Word-wraps styled inline spans into visual lines bounded by `max_cols` characters
/// (and splits on explicit `\n` breaks) so Slint preview rows wrap cleanly without clipping.
pub fn wrap_preview_spans(spans: &[PreviewSpan], max_cols: usize) -> Vec<Vec<PreviewSpan>> {
    let limit = max_cols.max(18);
    let mut lines: Vec<Vec<PreviewSpan>> = vec![Vec::new()];
    let mut cur_len = 0usize;

    let push_piece = |lines: &mut Vec<Vec<PreviewSpan>>, sp: &PreviewSpan, piece: &str| {
        if piece.is_empty() {
            return;
        }
        let row = lines.last_mut().expect("lines never empty");
        if let Some(last) = row.last_mut() {
            if last.bold == sp.bold
                && last.italic == sp.italic
                && last.underline == sp.underline
                && last.strike == sp.strike
                && last.is_code == sp.is_code
            {
                last.text.push_str(piece);
                return;
            }
        }
        row.push(PreviewSpan {
            text: piece.to_string(),
            bold: sp.bold,
            italic: sp.italic,
            underline: sp.underline,
            strike: sp.strike,
            is_code: sp.is_code,
        });
    };

    for sp in spans {
        for (line_idx, seg) in sp.text.split('\n').enumerate() {
            if line_idx > 0 {
                lines.push(Vec::new());
                cur_len = 0;
            }
            if seg.is_empty() {
                continue;
            }
            for token in split_tokens_preserving_spaces(seg) {
                let tok_chars = token.chars().count();
                let is_space_only = token.chars().all(char::is_whitespace);
                if cur_len > 0 && cur_len + tok_chars > limit && !is_space_only {
                    lines.push(Vec::new());
                    cur_len = 0;
                    let trimmed = token.trim_start();
                    if !trimmed.is_empty() {
                        push_piece(&mut lines, sp, trimmed);
                        cur_len += trimmed.chars().count();
                    }
                    continue;
                }
                if cur_len == 0 && is_space_only {
                    continue;
                }
                push_piece(&mut lines, sp, token);
                cur_len += tok_chars;
            }
        }
    }

    lines.retain(|r| !r.is_empty());
    if lines.is_empty() && !spans.is_empty() {
        lines.push(spans.to_vec());
    }
    lines
}

fn split_tokens_preserving_spaces(input: &str) -> Vec<&str> {
    let mut tokens = Vec::new();
    let mut start = 0usize;
    let mut prev_ws = None;
    for (idx, ch) in input.char_indices() {
        let ws = ch.is_whitespace();
        if let Some(p) = prev_ws {
            if p != ws {
                tokens.push(&input[start..idx]);
                start = idx;
            }
        }
        prev_ws = Some(ws);
    }
    if start < input.len() {
        tokens.push(&input[start..]);
    }
    tokens
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_long_mixed_spans_without_losing_styles_or_text() {
        let spans = vec![
            PreviewSpan { text: "Обычный ".into(), bold: false, italic: false, underline: false, strike: false, is_code: false },
            PreviewSpan { text: "жирный текст".into(), bold: true, italic: false, underline: false, strike: false, is_code: false },
            PreviewSpan { text: " и встроенный код".into(), bold: false, italic: false, underline: false, strike: false, is_code: true },
        ];
        let lines = wrap_preview_spans(&spans, 18);
        assert!(lines.len() >= 2);
        let joined: String = lines.iter().flatten().map(|s| s.text.as_str()).collect();
        assert!(joined.contains("Обычный"));
        assert!(joined.contains("жирный текст"));
        assert!(joined.contains("встроенный код"));
    }
}
