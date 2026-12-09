use std::collections::HashMap;
use std::fs;
use std::path::Path;
use voicenote_core::{CellAlign, CellBorderStyle, EvaluatedCell, Sheet};

/// Pure-Rust multi-page styled PDF 1.4 exporter for VoiceNote spreadsheets.
/// Zero native/C dependencies: builds A4 landscape pages with repeated header row,
/// column widths scaled to page margins, cell shading, grid/total borders, alignment,
/// bold headers/totals, negative-number red coloring, and readable Cyrillic transliteration.
pub fn export_sheet_to_pdf(
    workbook_title: &str,
    sheet: &Sheet,
    eval: &HashMap<(u32, u16), EvaluatedCell>,
    dest: &Path,
) -> Result<(), String> {
    let bytes = render_sheet_pdf_bytes(workbook_title, sheet, eval);
    if let Some(parent) = dest.parent() {
        let _ = fs::create_dir_all(parent);
    }
    fs::write(dest, bytes).map_err(|e| format!("Ошибка записи PDF: {e}"))
}

pub fn render_sheet_pdf_bytes(
    workbook_title: &str,
    sheet: &Sheet,
    eval: &HashMap<(u32, u16), EvaluatedCell>,
) -> Vec<u8> {
    const PAGE_W: f32 = 842.0; // A4 Landscape
    const PAGE_H: f32 = 595.0;
    const MARGIN_X: f32 = 28.0;
    const MARGIN_TOP: f32 = 34.0;
    const MARGIN_BOTTOM: f32 = 28.0;
    const ROW_H: f32 = 20.0;

    let max_row = sheet.max_used_row().min(2000);
    let max_col = sheet.max_used_col().min(15);

    let visible_cols: Vec<u16> = (0..=max_col)
        .filter(|c| !sheet.hidden_cols.contains(c))
        .collect();
    let visible_cols = if visible_cols.is_empty() {
        vec![0]
    } else {
        visible_cols
    };

    let raw_widths: Vec<f32> = visible_cols
        .iter()
        .map(|&c| sheet.col_width_px(c) as f32)
        .collect();
    let total_raw: f32 = raw_widths.iter().sum::<f32>().max(1.0);
    let usable_w = PAGE_W - MARGIN_X * 2.0;
    let col_widths: Vec<f32> = raw_widths
        .iter()
        .map(|&w| (w / total_raw) * usable_w)
        .collect();

    let visible_rows: Vec<u32> = (0..=max_row)
        .filter(|r| !sheet.hidden_rows.contains(r))
        .collect();
    let visible_rows = if visible_rows.is_empty() {
        vec![0]
    } else {
        visible_rows
    };

    let header_row = visible_rows[0];
    let body_rows: &[u32] = if visible_rows.len() > 1 {
        &visible_rows[1..]
    } else {
        &[]
    };

    let usable_h = PAGE_H - MARGIN_TOP - MARGIN_BOTTOM - 26.0;
    let rows_per_page = ((usable_h / ROW_H).floor() as usize).saturating_sub(1).max(1);

    let mut page_streams: Vec<String> = Vec::new();
    let chunks: Vec<&[u32]> = if body_rows.is_empty() {
        vec![&[]]
    } else {
        body_rows.chunks(rows_per_page).collect()
    };
    let total_pages = chunks.len();

    for (page_idx, chunk) in chunks.iter().enumerate() {
        let mut s = String::with_capacity(4096);
        let title_str = pdf_escape(&transliterate_cyrillic(&format!(
            "VoiceNote  |  {}  /  {}",
            workbook_title, sheet.name
        )));
        let page_str = format!("Page {} / {}", page_idx + 1, total_pages);

        // Title bar
        s.push_str("0.10 0.14 0.22 rg\n");
        s.push_str(&format!(
            "BT /F2 12 Tf {:.1} {:.1} Td ({}) Tj ET\n",
            MARGIN_X,
            PAGE_H - 22.0,
            title_str
        ));
        s.push_str("0.42 0.48 0.56 rg\n");
        s.push_str(&format!(
            "BT /F1 9 Tf {:.1} {:.1} Td ({}) Tj ET\n",
            PAGE_W - MARGIN_X - 64.0,
            PAGE_H - 22.0,
            page_str
        ));

        let mut y = PAGE_H - MARGIN_TOP - 16.0;

        // Draw repeated header row
        draw_pdf_row(
            &mut s,
            sheet,
            eval,
            header_row,
            &visible_cols,
            &col_widths,
            MARGIN_X,
            y,
            ROW_H,
            true,
        );
        y -= ROW_H;

        for &r in *chunk {
            draw_pdf_row(
                &mut s,
                sheet,
                eval,
                r,
                &visible_cols,
                &col_widths,
                MARGIN_X,
                y,
                ROW_H,
                false,
            );
            y -= ROW_H;
        }
        page_streams.push(s);
    }

    assemble_pdf_document(&page_streams, PAGE_W, PAGE_H)
}

#[allow(clippy::too_many_arguments)]
fn draw_pdf_row(
    out: &mut String,
    sheet: &Sheet,
    eval: &HashMap<(u32, u16), EvaluatedCell>,
    row: u32,
    cols: &[u16],
    widths: &[f32],
    start_x: f32,
    top_y: f32,
    row_h: f32,
    is_header: bool,
) {
    let bottom_y = top_y - row_h;
    let mut x = start_x;
    for (idx, &col) in cols.iter().enumerate() {
        let w = widths[idx];
        let cell_opt = sheet.get_cell(row, col);
        let ev_opt = eval.get(&(row, col));
        let style = cell_opt.map(|c| &c.style);

        // Background shading
        if let Some((r, g, b)) = style
            .and_then(|st| st.bg_hex.as_deref())
            .and_then(parse_hex_rgb)
        {
            out.push_str(&format!(
                "{r:.3} {g:.3} {b:.3} rg {x:.1} {bottom_y:.1} {w:.1} {row_h:.1} re f\n"
            ));
        } else if is_header {
            out.push_str(&format!(
                "0.93 0.95 0.98 rg {x:.1} {bottom_y:.1} {w:.1} {row_h:.1} re f\n"
            ));
        }

        // Cell grid border
        out.push_str(&format!(
            "0.78 0.82 0.88 RG 0.5 w {x:.1} {bottom_y:.1} {w:.1} {row_h:.1} re S\n"
        ));
        if matches!(style.map(|st| st.border), Some(CellBorderStyle::BottomTotal)) {
            out.push_str(&format!(
                "0.18 0.24 0.36 RG 1.4 w {x:.1} {bottom_y:.1} m {:.1} {bottom_y:.1} l S\n",
                x + w
            ));
        }

        // Text
        let display = ev_opt
            .map(|e| e.display.as_str())
            .or_else(|| cell_opt.map(|c| c.raw.as_str()))
            .unwrap_or("");
        if !display.is_empty() {
            let is_neg = ev_opt.map(|e| e.is_negative).unwrap_or(false);
            let is_bold = is_header || style.map(|st| st.bold).unwrap_or(false);
            let font = if is_bold { "/F2" } else { "/F1" };
            let (tr, tg, tb) = if is_neg {
                (0.82, 0.14, 0.16)
            } else if let Some(rgb) = style
                .and_then(|st| st.fg_hex.as_deref())
                .and_then(parse_hex_rgb)
            {
                rgb
            } else {
                (0.10, 0.14, 0.20)
            };

            let ascii = transliterate_cyrillic(display);
            let max_chars = ((w - 8.0) / 5.2).floor().max(3.0) as usize;
            let clipped = if ascii.chars().count() > max_chars {
                let mut s: String = ascii.chars().take(max_chars.saturating_sub(1)).collect();
                s.push('.');
                s
            } else {
                ascii
            };
            let est_w = (clipped.len() as f32) * 5.0;
            let align = style.map(|st| st.align).unwrap_or(CellAlign::Auto);
            let is_num = ev_opt.and_then(|e| e.numeric).is_some();
            let text_x = match align {
                CellAlign::Right => (x + w - est_w - 4.0).max(x + 4.0),
                CellAlign::Center => (x + (w - est_w) * 0.5).max(x + 4.0),
                CellAlign::Auto if is_num && !is_header => (x + w - est_w - 4.0).max(x + 4.0),
                _ => x + 4.0,
            };
            let text_y = bottom_y + 6.0;
            out.push_str(&format!(
                "{tr:.3} {tg:.3} {tb:.3} rg BT {font} 9 Tf {text_x:.1} {text_y:.1} Td ({}) Tj ET\n",
                pdf_escape(&clipped)
            ));
        }

        x += w;
    }
}

fn assemble_pdf_document(page_streams: &[String], page_w: f32, page_h: f32) -> Vec<u8> {
    let mut objects: Vec<String> = Vec::new();
    // 1: Catalog, 2: Pages, 3: Helvetica, 4: Helvetica-Bold
    let page_count = page_streams.len().max(1);
    let mut kids = Vec::new();
    for i in 0..page_count {
        kids.push(format!("{} 0 R", 5 + i * 2));
    }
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

fn parse_hex_rgb(hex: &str) -> Option<(f32, f32, f32)> {
    let h = hex.trim().trim_start_matches('#');
    if h.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&h[0..2], 16).ok()? as f32 / 255.0;
    let g = u8::from_str_radix(&h[2..4], 16).ok()? as f32 / 255.0;
    let b = u8::from_str_radix(&h[4..6], 16).ok()? as f32 / 255.0;
    Some((r, g, b))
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
    use voicenote_core::{evaluate_sheet, TableCell};

    #[test]
    fn renders_valid_multipage_pdf_with_styles() {
        let mut sh = Sheet::new("s1", "wb1", "Бюджет", 0, "2026-01-01T00:00:00Z");
        sh.set_cell(0, 0, TableCell::with_raw("Статья"));
        sh.set_cell(0, 1, TableCell::with_raw("Сумма"));
        for r in 1..=45 {
            sh.set_cell(r, 0, TableCell::with_raw(format!("Расход {r}")));
            sh.set_cell(r, 1, TableCell::with_raw(format!("{}", r * 100)));
        }
        let eval = evaluate_sheet(&[sh.clone()], "s1");
        let pdf = render_sheet_pdf_bytes("Финансы", &sh, &eval);
        let text = String::from_utf8_lossy(&pdf);
        assert!(text.starts_with("%PDF-1.4"));
        assert!(text.contains("Page 2 / 2"));
        assert!(text.ends_with("%%EOF\n"));
    }
}
