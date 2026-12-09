use calamine::{open_workbook_auto, Data, Reader};
use chrono::Utc;
use rust_xlsxwriter::{Color as XlsxColor, Format, FormatAlign, FormatBorder, Workbook as XlsxWorkbook};
use std::collections::HashMap;
use std::path::Path;
use voicenote_core::{
    evaluate_sheet, excel_serial_to_ru_date, generate_joplin_id, parse_tsv_csv_grid, CellAlign,
    CellBorderStyle, CellNumberFormat, EvaluatedCell, ExcelImportReport, Sheet, SheetMergeRange,
    TableCell, Workbook, MAX_TABLE_COLS, MAX_TABLE_ROWS, MAX_TABLE_SHEETS_PER_WORKBOOK,
};

/// Imports an `.xlsx` / `.xls` / `.ods` workbook (via `calamine`) or `.csv` file
/// into VoiceNote's sparse Sheet model, preserving cached values for unsupported Excel formulas.
pub fn import_excel_or_csv(path: &Path) -> Result<(Workbook, Vec<Sheet>, ExcelImportReport), String> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();
    let title = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Импорт таблицы")
        .to_string();
    let now = Utc::now().to_rfc3339();
    let wb_id = generate_joplin_id();

    if ext == "csv" || ext == "tsv" {
        let raw_text = std::fs::read_to_string(path).map_err(|e| format!("Ошибка чтения CSV: {e}"))?;
        let cleaned = raw_text.trim_start_matches('\u{FEFF}');
        let grid = parse_tsv_csv_grid(cleaned);
        let sheet_id = generate_joplin_id();
        let mut sheet = Sheet::new(sheet_id.clone(), &wb_id, "Лист 1", 0, &now);
        let mut cells_imported = 0usize;
        for (r_idx, row) in grid.into_iter().take(MAX_TABLE_ROWS as usize).enumerate() {
            for (c_idx, val) in row.into_iter().take(MAX_TABLE_COLS as usize).enumerate() {
                if val.is_empty() { continue; }
                let mut cell = TableCell::with_raw(val);
                if r_idx == 0 { cell.style.bold = true; }
                sheet.set_cell(r_idx as u32, c_idx as u16, cell);
                cells_imported += 1;
            }
        }
        let wb = Workbook {
            id: wb_id.clone(),
            title: title.clone(),
            created_at: now.clone(),
            updated_at: now,
            deleted_at: None,
            active_sheet_id: Some(sheet_id),
            rev: 1,
        };
        let report = ExcelImportReport {
            workbook_id: wb_id,
            workbook_title: title,
            sheets_imported: 1,
            cells_imported,
            formulas_imported: 0,
            cached_complex_formulas: 0,
            warnings: Vec::new(),
        };
        return Ok((wb, vec![sheet], report));
    }

    let mut excel = open_workbook_auto(path).map_err(|e| format!("Не удалось открыть Excel: {e}"))?;
    let sheet_names: Vec<String> = excel.sheet_names().into_iter().take(MAX_TABLE_SHEETS_PER_WORKBOOK).collect();
    if sheet_names.is_empty() {
        return Err("В файле Excel нет листов".into());
    }

    let mut sheets = Vec::new();
    let mut cells_imported = 0usize;
    let mut formulas_imported = 0usize;
    let mut warnings = Vec::new();

    for (pos, name) in sheet_names.iter().enumerate() {
        let sheet_id = generate_joplin_id();
        let mut sheet = Sheet::new(sheet_id, &wb_id, name, pos as i32, &now);

        let val_range = excel.worksheet_range(name).ok();
        let formula_range = excel.worksheet_formula(name).ok();

        if let Some(range) = val_range {
            let (r_off, c_off) = range.start().unwrap_or((0, 0));
            for (rel_r, row) in range.rows().enumerate() {
                let r = r_off + rel_r as u32;
                if r >= MAX_TABLE_ROWS {
                    warnings.push(format!("Лист '{name}' обрезан до {MAX_TABLE_ROWS} строк"));
                    break;
                }
                for (rel_c, data) in row.iter().enumerate() {
                    let c = (c_off as u16).saturating_add(rel_c as u16);
                    if c >= MAX_TABLE_COLS || matches!(data, Data::Empty) {
                        continue;
                    }
                    let mut cell = TableCell::default();
                    match data {
                        Data::Int(i) => {
                            cell.raw = i.to_string();
                            cell.cached_num = Some(*i as f64);
                            cell.cached_value = Some(cell.raw.clone());
                        }
                        Data::Float(f) => {
                            cell.raw = format!("{f}");
                            cell.cached_num = Some(*f);
                            cell.cached_value = Some(cell.raw.clone());
                        }
                        Data::String(s) => {
                            cell.raw = s.clone();
                            cell.cached_value = Some(s.clone());
                        }
                        Data::Bool(b) => {
                            cell.raw = if *b { "true" } else { "false" }.into();
                            cell.style.format = CellNumberFormat::Checkbox;
                        }
                        Data::DateTime(dt) => {
                            let formatted = excel_serial_to_ru_date(dt.as_f64());
                            cell.raw = formatted.clone();
                            cell.cached_value = Some(formatted);
                            cell.style.format = CellNumberFormat::DateRu;
                        }
                        Data::DateTimeIso(iso) => {
                            let ru = iso_to_ru_date(iso);
                            cell.raw = ru.clone();
                            cell.cached_value = Some(ru);
                            cell.style.format = CellNumberFormat::DateRu;
                        }
                        Data::DurationIso(d) => {
                            cell.raw = d.clone();
                        }
                        Data::Error(e) => {
                            cell.raw = format!("{e:?}");
                        }
                        Data::Empty => continue,
                    }
                    if r == 0 {
                        cell.style.bold = true;
                    }
                    sheet.set_cell(r, c, cell);
                    cells_imported += 1;
                }
            }
        }

        if let Some(frange) = formula_range {
            let (r_off, c_off) = frange.start().unwrap_or((0, 0));
            for (rel_r, row) in frange.rows().enumerate() {
                let r = r_off + rel_r as u32;
                if r >= MAX_TABLE_ROWS { break; }
                for (rel_c, f_str) in row.iter().enumerate() {
                    let c = (c_off as u16).saturating_add(rel_c as u16);
                    if c >= MAX_TABLE_COLS || f_str.trim().is_empty() { continue; }
                    let mut cell = sheet.get_cell(r, c).cloned().unwrap_or_default();
                    let formula = if f_str.starts_with('=') {
                        f_str.clone()
                    } else {
                        format!("={f_str}")
                    };
                    cell.raw = formula;
                    sheet.set_cell(r, c, cell);
                    formulas_imported += 1;
                }
            }
        }
        sheets.push(sheet);
    }

    // Detect complex Excel formulas that our native evaluator marks as cached
    let mut cached_complex_formulas = 0usize;
    let snapshot_sheets = sheets.clone();
    for sheet in &mut sheets {
        let eval = evaluate_sheet(&snapshot_sheets, &sheet.id);
        for (&r, cols) in &mut sheet.cells {
            for (&c, cell) in cols {
                if cell.raw.starts_with('=') {
                    if let Some(ev) = eval.get(&(r, c)) {
                        if ev.is_cached_excel {
                            cell.is_cached_excel_formula = true;
                            cached_complex_formulas += 1;
                        }
                    }
                }
            }
        }
    }

    let first_sheet_id = sheets.first().map(|s| s.id.clone());
    let wb = Workbook {
        id: wb_id.clone(),
        title: title.clone(),
        created_at: now.clone(),
        updated_at: now,
        deleted_at: None,
        active_sheet_id: first_sheet_id,
        rev: 1,
    };
    let report = ExcelImportReport {
        workbook_id: wb_id,
        workbook_title: title,
        sheets_imported: sheets.len(),
        cells_imported,
        formulas_imported,
        cached_complex_formulas,
        warnings,
    };
    Ok((wb, sheets, report))
}

fn iso_to_ru_date(iso: &str) -> String {
    let date_part = iso.split('T').next().unwrap_or(iso);
    let parts: Vec<&str> = date_part.split('-').collect();
    if parts.len() == 3 {
        format!("{}.{}.{}", parts[2], parts[1], parts[0])
    } else {
        iso.to_string()
    }
}

/// Exports a VoiceNote workbook (all active sheets, styles, merges, hidden rows/cols, widths, and formulas) to `.xlsx`.
pub fn export_workbook_to_xlsx(
    _workbook: &Workbook,
    sheets: &[Sheet],
    dest: &Path,
) -> Result<(), String> {
    let mut xlsx = XlsxWorkbook::new();
    let active_sheets: Vec<&Sheet> = sheets.iter().filter(|s| s.deleted_at.is_none()).collect();
    for sheet in active_sheets {
        let ws = xlsx.add_worksheet();
        let safe_name: String = sheet
            .name
            .chars()
            .filter(|c| !matches!(c, ':' | '\\' | '/' | '?' | '*' | '[' | ']'))
            .take(31)
            .collect();
        let _ = ws.set_name(if safe_name.is_empty() { "Лист" } else { &safe_name });

        if sheet.frozen_rows > 0 || sheet.frozen_cols > 0 {
            let _ = ws.set_freeze_panes(sheet.frozen_rows, sheet.frozen_cols);
        }
        for (&col, &px) in &sheet.col_widths {
            let chars = (px as f64 / 7.2).clamp(6.0, 80.0);
            let _ = ws.set_column_width(col, chars);
        }
        for &col in &sheet.hidden_cols {
            let _ = ws.set_column_hidden(col);
        }
        for &row in &sheet.hidden_rows {
            let _ = ws.set_row_hidden(row);
        }

        for (&r, cols) in &sheet.cells {
            for (&c, cell) in cols {
                let fmt = build_xlsx_format(&cell.style);
                let raw = cell.raw.trim();
                if raw.starts_with('=') {
                    let _ = ws.write_formula_with_format(r, c, raw, &fmt);
                } else if let Some(n) = voicenote_core::parse_localized_number(raw) {
                    if cell.style.format != CellNumberFormat::DateRu && cell.style.format != CellNumberFormat::Checkbox {
                        let _ = ws.write_number_with_format(r, c, n, &fmt);
                    } else {
                        let _ = ws.write_string_with_format(r, c, raw, &fmt);
                    }
                } else {
                    let _ = ws.write_string_with_format(r, c, &cell.raw, &fmt);
                }
            }
        }
        for m in &sheet.merges {
            let text = sheet.get_cell(m.r1, m.c1).map(|c| c.raw.as_str()).unwrap_or("");
            let fmt = sheet
                .get_cell(m.r1, m.c1)
                .map(|c| build_xlsx_format(&c.style))
                .unwrap_or_default();
            let _ = ws.merge_range(m.r1, m.c1, m.r2, m.c2, text, &fmt);
        }
    }
    if let Some(parent) = dest.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    xlsx.save(dest).map_err(|e| format!("Ошибка экспорта Excel: {e}"))
}

fn build_xlsx_format(style: &voicenote_core::CellStyle) -> Format {
    let mut f = Format::new();
    if style.bold { f = f.set_bold(); }
    if style.italic { f = f.set_italic(); }
    if style.underline { f = f.set_underline(rust_xlsxwriter::FormatUnderline::Single); }
    if style.strike { f = f.set_font_strikethrough(); }
    if style.font_size >= 8 { f = f.set_font_size(style.font_size as f64); }
    if style.wrap { f = f.set_text_wrap(); }
    if let Some(hex) = style.fg_hex.as_deref().and_then(parse_hex_rgb) {
        f = f.set_font_color(XlsxColor::RGB(hex));
    }
    if let Some(hex) = style.bg_hex.as_deref().and_then(parse_hex_rgb) {
        f = f.set_background_color(XlsxColor::RGB(hex));
    }
    match style.align {
        CellAlign::Left => { f = f.set_align(FormatAlign::Left); }
        CellAlign::Center => { f = f.set_align(FormatAlign::Center); }
        CellAlign::Right => { f = f.set_align(FormatAlign::Right); }
        CellAlign::Auto => {}
    }
    match style.border {
        CellBorderStyle::All => { f = f.set_border(FormatBorder::Thin); }
        CellBorderStyle::Outer => { f = f.set_border(FormatBorder::Medium); }
        CellBorderStyle::BottomTotal => { f = f.set_border_bottom(FormatBorder::Double); }
        CellBorderStyle::None => {}
    }
    match style.format {
        CellNumberFormat::CurrencyRub => { f = f.set_num_format("#,##0.00 \"₽\""); }
        CellNumberFormat::Percent => { f = f.set_num_format("0.0%"); }
        CellNumberFormat::Decimal2 => { f = f.set_num_format("#,##0.00"); }
        CellNumberFormat::DateRu => { f = f.set_num_format("dd.mm.yyyy"); }
        CellNumberFormat::Plain | CellNumberFormat::Checkbox => {}
    }
    f
}

fn parse_hex_rgb(hex: &str) -> Option<u32> {
    let clean = hex.trim().trim_start_matches('#');
    if clean.len() == 6 {
        u32::from_str_radix(clean, 16).ok()
    } else {
        None
    }
}

pub fn export_sheet_to_csv(
    sheet: &Sheet,
    evaluated: &HashMap<(u32, u16), EvaluatedCell>,
    dest: &Path,
) -> Result<(), String> {
    let max_r = sheet.max_used_row();
    let max_c = sheet.max_used_col();
    let mut out = String::from("\u{FEFF}");
    for r in 0..=max_r {
        for c in 0..=max_c {
            if c > 0 { out.push(';'); }
            let val = evaluated
                .get(&(r, c))
                .map(|e| e.display.as_str())
                .or_else(|| sheet.get_cell(r, c).map(|cell| cell.raw.as_str()))
                .unwrap_or("");
            if val.contains(';') || val.contains('"') || val.contains('\n') {
                out.push('"');
                out.push_str(&val.replace('"', "\"\""));
                out.push('"');
            } else {
                out.push_str(val);
            }
        }
        out.push('\n');
    }
    if let Some(parent) = dest.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    std::fs::write(dest, out).map_err(|e| format!("Ошибка экспорта CSV: {e}"))
}

#[allow(dead_code)]
fn _keep_merge_type(_m: SheetMergeRange) {}
