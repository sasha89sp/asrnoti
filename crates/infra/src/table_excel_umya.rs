use chrono::Utc;
use std::path::Path;
use umya_spreadsheet::HorizontalAlignmentValues;
use voicenote_core::{
    generate_joplin_id, parse_cell_ref_coords, parse_localized_number, CellAlign, CellBorderStyle,
    CellStyle, ExcelImportEngine, ExcelImportReport, Sheet, SheetMergeRange, TableCell, Workbook,
    DEFAULT_TABLE_COLS, DEFAULT_TABLE_ROWS, MAX_TABLE_COLS, MAX_TABLE_ROWS,
    MAX_TABLE_SHEETS_PER_WORKBOOK,
};

use crate::table_excel::import_excel_or_csv;

/// Dispatches Excel/CSV import using either the fast `calamine` reader (default)
/// or `umya-spreadsheet` for styled `.xlsx` import (colors, fonts, borders, widths, merges).
/// Non-`.xlsx` formats (`.csv`, `.tsv`, `.xls`, `.ods`) automatically use `calamine`.
pub fn import_excel_or_csv_with_engine(
    path: &Path,
    engine: ExcelImportEngine,
) -> Result<(Workbook, Vec<Sheet>, ExcelImportReport), String> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if engine == ExcelImportEngine::StyledUmya && (ext == "xlsx" || ext == "xlsm") {
        match import_excel_styled_umya(path) {
            Ok(res) => Ok(res),
            Err(err) => {
                let mut res = import_excel_or_csv(path)?;
                res.2.warnings.push(format!(
                    "umya-spreadsheet не смог прочитать файл ({err}); выполнен резервный импорт calamine"
                ));
                Ok(res)
            }
        }
    } else {
        let mut res = import_excel_or_csv(path)?;
        if engine == ExcelImportEngine::StyledUmya && !ext.is_empty() {
            res.2.warnings.push(format!(
                "Формат .{ext} импортирован через calamine (umya-spreadsheet поддерживает .xlsx/.xlsm)"
            ));
        }
        Ok(res)
    }
}

/// Imports an `.xlsx` workbook via `umya-spreadsheet`, preserving cell values, formulas,
/// cached values, background fills, font colors, bold/italic/underline/strike, font sizes,
/// alignment, text wrap, borders, merged cell ranges, and column widths.
pub fn import_excel_styled_umya(
    path: &Path,
) -> Result<(Workbook, Vec<Sheet>, ExcelImportReport), String> {
    let book = umya_spreadsheet::reader::xlsx::read(path)
        .map_err(|e| format!("Не удалось открыть .xlsx (umya-spreadsheet): {e}"))?;

    let now = Utc::now().to_rfc3339();
    let wb_id = generate_joplin_id();
    let title = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Импорт Excel")
        .to_string();

    let mut report = ExcelImportReport::default();
    let mut sheets = Vec::new();

    for (pos, ws) in book
        .get_sheet_collection()
        .iter()
        .take(MAX_TABLE_SHEETS_PER_WORKBOOK)
        .enumerate()
    {
        let mut sheet = Sheet::new(
            generate_joplin_id(),
            &wb_id,
            ws.get_name(),
            pos as i32,
            &now,
        );

        let mut max_r: u32 = 0;
        let mut max_c: u16 = 0;

        for cell in ws.get_cell_collection() {
            let coord = cell.get_coordinate();
            let row_1 = *coord.get_row_num();
            let col_1 = *coord.get_col_num();
            if row_1 == 0 || col_1 == 0 {
                continue;
            }
            let r = row_1 - 1;
            let c_u32 = col_1 - 1;
            if r >= MAX_TABLE_ROWS || c_u32 >= u32::from(MAX_TABLE_COLS) {
                continue;
            }
            let c = c_u32 as u16;
            max_r = max_r.max(r + 1);
            max_c = max_c.max(c + 1);

            let style = extract_cell_style(cell.get_style());
            let display_val = cell.get_value().to_string();

            let tc = if cell.is_formula() {
                report.formulas_imported += 1;
                let formula_raw = cell.get_formula();
                let raw = if formula_raw.starts_with('=') {
                    formula_raw.to_string()
                } else {
                    format!("={formula_raw}")
                };
                let cached_num = parse_localized_number(&display_val);
                let cached_val = if display_val.is_empty() {
                    None
                } else {
                    Some(display_val)
                };
                TableCell {
                    raw,
                    style,
                    cached_value: cached_val,
                    cached_num,
                    is_cached_excel_formula: false,
                }
            } else if !display_val.is_empty() || !style.is_default() {
                TableCell {
                    raw: display_val,
                    style,
                    cached_value: None,
                    cached_num: None,
                    is_cached_excel_formula: false,
                }
            } else {
                continue;
            };

            sheet.set_cell(r, c, tc);
            report.cells_imported += 1;
        }

        // Import merged cell ranges (e.g. "A1:C2").
        for rng in ws.get_merge_cells() {
            let range_str = rng.get_range();
            if let Some(m) = parse_merge_range_str(&range_str) {
                if m.r2 < MAX_TABLE_ROWS && m.c2 < MAX_TABLE_COLS {
                    sheet.merges.push(m);
                }
            }
        }

        // Import explicit column widths (convert Excel char width → approximate pixels).
        for col_dim in ws.get_column_dimensions() {
            let col_1 = *col_dim.get_col_num();
            let width_chars = *col_dim.get_width();
            if col_1 > 0 && width_chars > 0.5 {
                let c_u32 = col_1 - 1;
                if c_u32 < u32::from(MAX_TABLE_COLS) {
                    let px = (width_chars * 8.0 + 12.0).round().clamp(48.0, 480.0) as u16;
                    sheet.col_widths.insert(c_u32 as u16, px);
                }
            }
        }

        sheet.row_count = (max_r + 20).clamp(DEFAULT_TABLE_ROWS, MAX_TABLE_ROWS);
        sheet.col_count = (max_c + 4).clamp(DEFAULT_TABLE_COLS, MAX_TABLE_COLS);
        sheets.push(sheet);
        report.sheets_imported += 1;
    }

    if sheets.is_empty() {
        sheets.push(Sheet::new(generate_joplin_id(), &wb_id, "Лист 1", 0, &now));
        report.sheets_imported = 1;
    }

    let wb = Workbook {
        id: wb_id.clone(),
        title: title.clone(),
        created_at: now.clone(),
        updated_at: now,
        deleted_at: None,
        active_sheet_id: sheets.first().map(|s| s.id.clone()),
        rev: 1,
    };
    report.workbook_id = wb_id;
    report.workbook_title = title;
    Ok((wb, sheets, report))
}

fn extract_cell_style(st: &umya_spreadsheet::Style) -> CellStyle {
    let mut out = CellStyle::default();

    // Background color (check solid pattern foreground color first, then style background helper).
    let bg_argb = st
        .get_fill()
        .and_then(|f| f.get_pattern_fill())
        .and_then(|pf| pf.get_foreground_color())
        .map(|c| c.get_argb())
        .and_then(|a| normalize_argb_hex(a, false))
        .or_else(|| {
            st.get_background_color()
                .and_then(|c| normalize_argb_hex(c.get_argb(), false))
        });
    out.bg_hex = bg_argb;

    if let Some(font) = st.get_font() {
        out.bold = *font.get_bold();
        out.italic = *font.get_italic();
        out.strike = *font.get_strikethrough();
        let ul = font.get_underline().trim().to_ascii_lowercase();
        out.underline = is_explicit_underline(&ul);
        let sz = *font.get_size();
        if sz >= 7.0 && sz <= 36.0 && (sz - 11.0).abs() > 0.4 {
            out.font_size = sz.round().clamp(8.0, 32.0) as u8;
        }
        out.fg_hex = normalize_argb_hex(font.get_color().get_argb(), true);
    }

    if let Some(al) = st.get_alignment() {
        out.align = match al.get_horizontal() {
            HorizontalAlignmentValues::Left => CellAlign::Left,
            HorizontalAlignmentValues::Center
            | HorizontalAlignmentValues::CenterContinuous => CellAlign::Center,
            HorizontalAlignmentValues::Right => CellAlign::Right,
            _ => CellAlign::Auto,
        };
        out.wrap = *al.get_wrap_text();
    }

    if let Some(borders) = st.get_borders() {
        let has_top = has_border_style(borders.get_top().get_border_style());
        let has_bot = has_border_style(borders.get_bottom().get_border_style());
        let has_left = has_border_style(borders.get_left().get_border_style());
        let has_right = has_border_style(borders.get_right().get_border_style());
        if has_top && has_bot && has_left && has_right {
            out.border = CellBorderStyle::All;
        } else if has_bot && !has_top && !has_left && !has_right {
            out.border = CellBorderStyle::BottomTotal;
        } else if has_top || has_bot || has_left || has_right {
            out.border = CellBorderStyle::Outer;
        }
    }

    out
}

fn is_explicit_underline(val: &str) -> bool {
    matches!(
        val.trim().to_ascii_lowercase().as_str(),
        "single" | "double" | "singleaccounting" | "doubleaccounting" | "true" | "1"
    )
}

fn has_border_style(s: &str) -> bool {
    let t = s.trim();
    !t.is_empty() && !t.eq_ignore_ascii_case("none")
}

fn normalize_argb_hex(raw: &str, skip_default_black: bool) -> Option<String> {
    let clean = raw.trim().trim_start_matches('#').to_ascii_uppercase();
    let rgb = if clean.len() == 8 {
        if &clean[0..2] == "00" {
            return None;
        }
        &clean[2..8]
    } else if clean.len() == 6 {
        clean.as_str()
    } else {
        return None;
    };
    if !rgb.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    if skip_default_black && rgb == "000000" {
        return None;
    }
    Some(format!("#{rgb}"))
}

fn parse_merge_range_str(range_str: &str) -> Option<SheetMergeRange> {
    let (a, b) = range_str.trim().split_once(':')?;
    let (r1, c1) = parse_cell_ref_coords(a.trim())?;
    let (r2, c2) = parse_cell_ref_coords(b.trim())?;
    Some(SheetMergeRange::normalized(r1, c1, r2, c2))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_argb_colors_and_merge_ranges() {
        assert_eq!(normalize_argb_hex("FFFFE066", false), Some("#FFE066".into()));
        assert_eq!(normalize_argb_hex("00000000", false), None);
        assert_eq!(normalize_argb_hex("FF000000", true), None);
        assert_eq!(normalize_argb_hex("FFDC2626", true), Some("#DC2626".into()));
        assert_eq!(
            parse_merge_range_str("A1:C3"),
            Some(SheetMergeRange { r1: 0, c1: 0, r2: 2, c2: 2 })
        );
        assert!(!is_explicit_underline("none"));
        assert!(!is_explicit_underline("false"));
        assert!(!is_explicit_underline("0"));
        assert!(is_explicit_underline("single"));
        assert!(is_explicit_underline("Double"));
    }
}
