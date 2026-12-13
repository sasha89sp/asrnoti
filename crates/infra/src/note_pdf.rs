//! Pure-Rust multi-page A4 Portrait PDF 1.4 exporter for Notes (Markdown headings,
//! checkboxes, bullet lists, blockquotes, metadata header, and page footers).

use chrono::{Local, TimeZone};
use std::path::Path;
use voicenote_core::Note;

struct PdfLine {
    text: String,
    font_size: f32,
    bold: bool,
    indent_pt: f32,
    gap_before: f32,
    is_quote: bool,
    is_rule: bool,
}

/// Renders a Note into a valid multi-page A4 Portrait PDF 1.4 document.
pub fn render_note_pdf_bytes(note: &Note, folder_name: &str) -> Vec<u8> {
    let page_w: f32 = 595.0; // A4 Portrait
    let page_h: f32 = 842.0;
    let margin_x: f32 = 44.0;
    let top_y: f32 = page_h - 46.0;
    let bottom_y: f32 = 44.0;
    let content_w = page_w - margin_x * 2.0;

    let mut lines: Vec<PdfLine> = Vec::new();
    let title = if note.title.trim().is_empty() {
        "Untitled Note"
    } else {
        note.title.trim()
    };
    for part in wrap_text(&transliterate_cyrillic(title), 46) {
        lines.push(PdfLine {
            text: part,
            font_size: 16.0,
            bold: true,
            indent_pt: 0.0,
            gap_before: 0.0,
            is_quote: false,
            is_rule: false,
        });
    }

    let dt = Local
        .timestamp_millis_opt(note.user_updated_time)
        .single()
        .unwrap_or_else(Local::now);
    let mut meta_parts = vec![dt.format("%d.%m.%Y %H:%M").to_string()];
    if !folder_name.trim().is_empty() {
        meta_parts.push(transliterate_cyrillic(folder_name.trim()));
    }
    if note.is_todo {
        meta_parts.push(if note.todo_completed.is_some() {
            "Task: Done".into()
        } else {
            "Task: Active".into()
        });
    }
    if !note.tags.is_empty() {
        let tags = note
            .tags
            .iter()
            .map(|t| format!("#{}", transliterate_cyrillic(t)))
            .collect::<Vec<_>>()
            .join(" ");
        meta_parts.push(tags);
    }
    for part in wrap_text(&meta_parts.join("  |  "), 92) {
        lines.push(PdfLine {
            text: part,
            font_size: 8.5,
            bold: false,
            indent_pt: 0.0,
            gap_before: 2.0,
            is_quote: false,
            is_rule: false,
        });
    }
    lines.push(PdfLine {
        text: String::new(),
        font_size: 6.0,
        bold: false,
        indent_pt: 0.0,
        gap_before: 4.0,
        is_quote: false,
        is_rule: true,
    });

    for raw in note.body_smart.lines() {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            lines.push(PdfLine {
                text: String::new(),
                font_size: 8.0,
                bold: false,
                indent_pt: 0.0,
                gap_before: 4.0,
                is_quote: false,
                is_rule: false,
            });
            continue;
        }
        if trimmed == "---" || trimmed == "***" || trimmed == "___" {
            lines.push(PdfLine {
                text: String::new(),
                font_size: 6.0,
                bold: false,
                indent_pt: 0.0,
                gap_before: 5.0,
                is_quote: false,
                is_rule: true,
            });
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("### ") {
            push_wrapped(&mut lines, rest, 11.5, true, 0.0, 7.0, false, 68);
        } else if let Some(rest) = trimmed.strip_prefix("## ") {
            push_wrapped(&mut lines, rest, 13.0, true, 0.0, 9.0, false, 60);
        } else if let Some(rest) = trimmed.strip_prefix("# ") {
            push_wrapped(&mut lines, rest, 14.5, true, 0.0, 10.0, false, 52);
        } else if let Some(rest) = trimmed.strip_prefix("> ") {
            push_wrapped(&mut lines, rest, 10.0, false, 14.0, 2.0, true, 76);
        } else if let Some(rest) = trimmed
            .strip_prefix("- [x] ")
            .or_else(|| trimmed.strip_prefix("- [X] "))
            .or_else(|| trimmed.strip_prefix("* [x] "))
        {
            push_wrapped(&mut lines, &format!("[x] {rest}"), 10.2, false, 10.0, 2.0, false, 78);
        } else if let Some(rest) = trimmed
            .strip_prefix("- [ ] ")
            .or_else(|| trimmed.strip_prefix("* [ ] "))
        {
            push_wrapped(&mut lines, &format!("[ ] {rest}"), 10.2, false, 10.0, 2.0, false, 78);
        } else if let Some(rest) = trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix("* ")) {
            push_wrapped(&mut lines, &format!("- {rest}"), 10.2, false, 10.0, 1.5, false, 78);
        } else {
            push_wrapped(&mut lines, trimmed, 10.2, false, 0.0, 1.5, false, 84);
        }
    }

    if !note.resources.is_empty() {
        lines.push(PdfLine {
            text: String::new(),
            font_size: 6.0,
            bold: false,
            indent_pt: 0.0,
            gap_before: 8.0,
            is_quote: false,
            is_rule: true,
        });
        lines.push(PdfLine {
            text: format!("Attachments ({}):", note.resources.len()),
            font_size: 9.5,
            bold: true,
            indent_pt: 0.0,
            gap_before: 4.0,
            is_quote: false,
            is_rule: false,
        });
        for r in &note.resources {
            let entry = format!("- {} ({}, {} B)", r.filename, r.mime, r.size_bytes);
            push_wrapped(&mut lines, &entry, 8.8, false, 8.0, 1.0, false, 86);
        }
    }

    // Paginate lines onto A4 pages
    let mut pages: Vec<Vec<&PdfLine>> = vec![Vec::new()];
    let mut cur_y = top_y;
    for line in &lines {
        let step = line.gap_before + line.font_size * 1.38;
        if cur_y - step < bottom_y && !pages.last().map(|p| p.is_empty()).unwrap_or(true) {
            pages.push(Vec::new());
            cur_y = top_y;
        }
        cur_y -= step;
        if let Some(p) = pages.last_mut() {
            p.push(line);
        }
    }

    let total_pages = pages.len().max(1);
    let mut streams: Vec<String> = Vec::with_capacity(total_pages);
    for (idx, page_lines) in pages.iter().enumerate() {
        let mut s = String::with_capacity(4096);
        let mut y = top_y;
        for line in page_lines {
            y -= line.gap_before;
            if line.is_rule {
                y -= 4.0;
                s.push_str(&format!(
                    "0.78 0.80 0.85 RG 0.6 w {:.1} {:.1} m {:.1} {:.1} l S\n",
                    margin_x,
                    y,
                    margin_x + content_w,
                    y
                ));
                y -= 5.0;
                continue;
            }
            if line.text.is_empty() {
                y -= line.font_size * 0.9;
                continue;
            }
            let x = margin_x + line.indent_pt;
            let baseline = y - line.font_size;
            if line.is_quote {
                s.push_str(&format!(
                    "0.35 0.50 0.78 RG 1.8 w {:.1} {:.1} m {:.1} {:.1} l S\n",
                    margin_x + 4.0,
                    y,
                    margin_x + 4.0,
                    baseline - 2.0
                ));
            }
            let font = if line.bold { "/F2" } else { "/F1" };
            let color = if line.font_size <= 8.8 {
                "0.38 0.41 0.48 rg"
            } else if line.is_quote {
                "0.22 0.27 0.36 rg"
            } else {
                "0.09 0.10 0.14 rg"
            };
            s.push_str(&format!(
                "BT {font} {:.1} Tf {color} {:.1} {:.1} Td ({}) Tj ET\n",
                line.font_size,
                x,
                baseline,
                pdf_escape(&line.text)
            ));
            y -= line.font_size * 1.38;
        }
        let footer = format!("AsrQ Note Export  |  Page {} / {}", idx + 1, total_pages);
        s.push_str(&format!(
            "BT /F1 8 Tf 0.45 0.47 0.53 rg {:.1} 22 Td ({}) Tj ET\n",
            margin_x,
            pdf_escape(&footer)
        ));
        streams.push(s);
    }

    assemble_pdf_document(page_w, page_h, &streams)
}

/// Writes the rendered PDF document for a note to `dest`.
pub fn export_note_to_pdf(note: &Note, folder_name: &str, dest: &Path) -> Result<(), String> {
    let bytes = render_note_pdf_bytes(note, folder_name);
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("Ошибка создания папки PDF: {e}"))?;
    }
    std::fs::write(dest, bytes).map_err(|e| format!("Ошибка записи PDF: {e}"))
}

fn push_wrapped(
    out: &mut Vec<PdfLine>,
    raw: &str,
    font_size: f32,
    bold: bool,
    indent_pt: f32,
    gap_before: f32,
    is_quote: bool,
    max_chars: usize,
) {
    let clean = strip_inline_markdown(&transliterate_cyrillic(raw));
    for (i, part) in wrap_text(&clean, max_chars).into_iter().enumerate() {
        out.push(PdfLine {
            text: part,
            font_size,
            bold,
            indent_pt,
            gap_before: if i == 0 { gap_before } else { 0.0 },
            is_quote,
            is_rule: false,
        });
    }
}

fn strip_inline_markdown(s: &str) -> String {
    s.replace("**", "")
        .replace("__", "")
        .replace("~~", "")
        .replace('`', "'")
}

fn wrap_text(s: &str, max_chars: usize) -> Vec<String> {
    let max_c = max_chars.max(16);
    let mut out = Vec::new();
    let mut current = String::new();
    for word in s.split_whitespace() {
        if current.is_empty() {
            if word.chars().count() <= max_c {
                current.push_str(word);
            } else {
                let mut chunk = String::new();
                for ch in word.chars() {
                    chunk.push(ch);
                    if chunk.chars().count() >= max_c {
                        out.push(std::mem::take(&mut chunk));
                    }
                }
                current = chunk;
            }
        } else if current.chars().count() + 1 + word.chars().count() <= max_c {
            current.push(' ');
            current.push_str(word);
        } else {
            out.push(std::mem::take(&mut current));
            current.push_str(word);
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    if out.is_empty() {
        out.push(String::new());
    }
    out
}

fn assemble_pdf_document(page_w: f32, page_h: f32, page_streams: &[String]) -> Vec<u8> {
    let page_count = page_streams.len().max(1);
    let mut objects: Vec<String> = Vec::with_capacity(4 + page_count * 2);
    let kids: Vec<String> = (0..page_count).map(|i| format!("{} 0 R", 5 + i * 2)).collect();
    objects.push("1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n".into());
    objects.push(format!(
        "2 0 obj << /Type /Pages /Kids [{}] /Count {} >> endobj\n",
        kids.join(" "),
        page_count
    ));
    objects.push(
        "3 0 obj << /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >> endobj\n"
            .into(),
    );
    objects.push(
        "4 0 obj << /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold /Encoding /WinAnsiEncoding >> endobj\n"
            .into(),
    );
    for (i, stream) in page_streams.iter().enumerate() {
        let page_id = 5 + i * 2;
        let content_id = page_id + 1;
        objects.push(format!(
            "{page_id} 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 {page_w:.0} {page_h:.0}] /Contents {content_id} 0 R /Resources << /Font << /F1 3 0 R /F2 4 0 R >> >> >> endobj\n"
        ));
        objects.push(format!(
            "{content_id} 0 obj << /Length {} >> stream\n{}endstream endobj\n",
            stream.len(),
            stream
        ));
    }
    let mut pdf = Vec::new();
    let mut offsets = Vec::with_capacity(objects.len());
    pdf.extend_from_slice(b"%PDF-1.4\n");
    for obj in &objects {
        offsets.push(pdf.len());
        pdf.extend_from_slice(obj.as_bytes());
    }
    let xref_offset = pdf.len();
    pdf.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
    );
    for off in offsets {
        pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(
        format!(
            "trailer << /Size {} /Root 1 0 R >>\nstartxref\n{}\n%%EOF\n",
            objects.len() + 1,
            xref_offset
        )
        .as_bytes(),
    );
    pdf
}

fn pdf_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '(' => out.push_str("\\("),
            ')' => out.push_str("\\)"),
            '\\' => out.push_str("\\\\"),
            c if c.is_ascii() && !c.is_ascii_control() => out.push(c),
            _ => out.push(' '),
        }
    }
    out
}

fn transliterate_cyrillic(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 8);
    for ch in input.chars() {
        match ch {
            '₽' => out.push_str("RUB"),
            '☑' => out.push_str("[x]"),
            '☐' => out.push_str("[ ]"),
            '—' | '–' => out.push('-'),
            '«' | '»' | '“' | '”' => out.push('"'),
            'А' => out.push('A'), 'а' => out.push('a'),
            'Б' => out.push('B'), 'б' => out.push('b'),
            'В' => out.push('V'), 'в' => out.push('v'),
            'Г' => out.push('G'), 'г' => out.push('g'),
            'Д' => out.push('D'), 'д' => out.push('d'),
            'Е' | 'Ё' => out.push('E'), 'е' | 'ё' => out.push('e'),
            'Ж' => out.push_str("Zh"), 'ж' => out.push_str("zh"),
            'З' => out.push('Z'), 'з' => out.push('z'),
            'И' => out.push('I'), 'и' => out.push('i'),
            'Й' => out.push('Y'), 'й' => out.push('y'),
            'К' => out.push('K'), 'к' => out.push('k'),
            'Л' => out.push('L'), 'л' => out.push('l'),
            'М' => out.push('M'), 'м' => out.push('m'),
            'Н' => out.push('N'), 'н' => out.push('n'),
            'О' => out.push('O'), 'о' => out.push('o'),
            'П' => out.push('P'), 'п' => out.push('p'),
            'Р' => out.push('R'), 'р' => out.push('r'),
            'С' => out.push('S'), 'с' => out.push('s'),
            'Т' => out.push('T'), 'т' => out.push('t'),
            'У' => out.push('U'), 'у' => out.push('u'),
            'Ф' => out.push('F'), 'ф' => out.push('f'),
            'Х' => out.push_str("Kh"), 'х' => out.push_str("kh"),
            'Ц' => out.push_str("Ts"), 'ц' => out.push_str("ts"),
            'Ч' => out.push_str("Ch"), 'ч' => out.push_str("ch"),
            'Ш' => out.push_str("Sh"), 'ш' => out.push_str("sh"),
            'Щ' => out.push_str("Sch"), 'щ' => out.push_str("sch"),
            'Ъ' | 'ъ' | 'Ь' | 'ь' => {}
            'Ы' => out.push('Y'), 'ы' => out.push('y'),
            'Э' => out.push('E'), 'э' => out.push('e'),
            'Ю' => out.push_str("Yu"), 'ю' => out.push_str("yu"),
            'Я' => out.push_str("Ya"), 'я' => out.push_str("ya"),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_valid_note_pdf() {
        let mut n = Note::new_text("nb1".into(), "Встреча по проекту".into(), true);
        n.body_smart = "# План\n\n- [ ] Проверить смету\n- [x] Отправить отчёт\n\n> Важное замечание".into();
        n.tags = vec!["работа".into()];
        let pdf = render_note_pdf_bytes(&n, "Проекты");
        let text = String::from_utf8_lossy(&pdf);
        assert!(text.starts_with("%PDF-1.4"));
        assert!(text.contains("Page 1 / 1"));
        assert!(text.ends_with("%%EOF\n"));
    }
}
