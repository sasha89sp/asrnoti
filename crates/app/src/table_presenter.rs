use crate::state::AppState;
use crate::table_state::{VIEWPORT_VISIBLE_COLS, VIEWPORT_VISIBLE_ROWS};
use slint::{Color, ModelRc, SharedString, VecModel};
use std::collections::HashMap;
use std::rc::Rc;
use voicenote_core::{
    col_to_letters, collect_column_autocomplete, compute_selection_stats, evaluate_sheet,
    extract_formula_references, format_cell_ref, format_grouped_number, CellNumberFormat,
    EvaluatedCell, SelectionStats, Sheet,
};
use voicenote_ui::{
    ColorSwatchItem, SheetTabUiItem, TableCellUiItem, TableColHeaderItem, TableRowUiItem,
    TablesState, WorkbookUiItem,
};

pub fn compute_visible_cols(sheet: &Sheet, scroll_col: u16) -> Vec<u16> {
    let mut vis = Vec::with_capacity(VIEWPORT_VISIBLE_COLS);
    if sheet.frozen_cols > 0 && !sheet.hidden_cols.contains(&0) {
        vis.push(0u16);
    }
    let mut c = scroll_col;
    while vis.len() < VIEWPORT_VISIBLE_COLS && c < sheet.col_count {
        if !sheet.hidden_cols.contains(&c) && !vis.contains(&c) {
            vis.push(c);
        }
        c += 1;
    }
    vis
}

pub fn compute_visible_rows(
    sheet: &Sheet,
    eval_map: &HashMap<(u32, u16), EvaluatedCell>,
    scroll_row: u32,
    active_col: u16,
    filter_query: &str,
) -> Vec<(u32, bool)> {
    let filter_needle = filter_query.trim().to_lowercase();
    let mut vis = Vec::with_capacity(VIEWPORT_VISIBLE_ROWS + 1);
    if sheet.frozen_rows > 0 && !sheet.hidden_rows.contains(&0) {
        vis.push((0, true));
    }
    let mut r = if sheet.frozen_rows > 0 { scroll_row.max(1) } else { scroll_row };
    while vis.len() < VIEWPORT_VISIBLE_ROWS + 1 && r < sheet.row_count {
        if !sheet.hidden_rows.contains(&r) && !vis.iter().any(|(xr, _)| *xr == r) {
            let pass_filter = if filter_needle.is_empty() {
                true
            } else {
                let txt = eval_map
                    .get(&(r, active_col))
                    .map(|e| e.display.to_lowercase())
                    .or_else(|| sheet.get_cell(r, active_col).map(|x| x.raw.to_lowercase()))
                    .unwrap_or_default();
                txt.contains(&filter_needle)
            };
            if pass_filter {
                vis.push((r, false));
            }
        }
        r += 1;
    }
    vis
}

const REF_PALETTE: [(u8, u8, u8); 6] = [
    (59, 130, 246),  // blue
    (16, 185, 129),  // emerald
    (245, 158, 11),  // amber
    (168, 85, 247),  // purple
    (236, 72, 153),  // pink
    (6, 182, 212),   // cyan
];

pub fn parse_hex_slint_color(hex: &str) -> Option<Color> {
    let clean = hex.trim().trim_start_matches('#');
    if clean.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&clean[0..2], 16).ok()?;
    let g = u8::from_str_radix(&clean[2..4], 16).ok()?;
    let b = u8::from_str_radix(&clean[4..6], 16).ok()?;
    Some(Color::from_rgb_u8(r, g, b))
}

pub fn project_tables_to_global(state: &AppState, ts: &TablesState<'_>) {
    let tbl = &state.tables;
    let all_wbs = state.store.list_workbooks();
    let all_sheets = state.store.list_sheets(None);

    let mut active_wbs = Vec::new();
    let mut trashed_wbs = Vec::new();
    let mut active_wb_title = String::from("Таблица");

    for wb in &all_wbs {
        let sc = all_sheets
            .iter()
            .filter(|s| s.workbook_id == wb.id && s.deleted_at.is_none())
            .count() as i32;
        let is_active = wb.id == tbl.active_workbook_id;
        if is_active {
            active_wb_title = wb.title.clone();
        }
        let item = WorkbookUiItem {
            id: wb.id.clone().into(),
            title: wb.title.clone().into(),
            sheet_count: sc,
            is_active,
            is_trashed: wb.deleted_at.is_some(),
        };
        if wb.deleted_at.is_some() {
            trashed_wbs.push(item);
        } else {
            active_wbs.push(item);
        }
    }

    let wb_sheets: Vec<_> = all_sheets
        .iter()
        .filter(|s| s.workbook_id == tbl.active_workbook_id)
        .cloned()
        .collect();
    let mut active_sheet_tabs = Vec::new();
    let mut trashed_sheet_tabs = Vec::new();
    for s in &all_sheets {
        if s.deleted_at.is_some() {
            trashed_sheet_tabs.push(SheetTabUiItem {
                id: s.id.clone().into(),
                name: s.name.clone().into(),
                is_active: false,
                is_trashed: true,
                cell_count: s.populated_cell_count() as i32,
            });
        } else if s.workbook_id == tbl.active_workbook_id {
            active_sheet_tabs.push(SheetTabUiItem {
                id: s.id.clone().into(),
                name: s.name.clone().into(),
                is_active: s.id == tbl.active_sheet_id,
                is_trashed: false,
                cell_count: s.populated_cell_count() as i32,
            });
        }
    }

    ts.set_workbooks(ModelRc::from(Rc::new(VecModel::from(active_wbs))));
    ts.set_trashed_workbooks(ModelRc::from(Rc::new(VecModel::from(trashed_wbs))));
    ts.set_sheets(ModelRc::from(Rc::new(VecModel::from(active_sheet_tabs))));
    ts.set_trashed_sheets(ModelRc::from(Rc::new(VecModel::from(trashed_sheet_tabs))));
    ts.set_active_workbook_id(tbl.active_workbook_id.clone().into());
    ts.set_active_workbook_title(active_wb_title.into());
    ts.set_active_sheet_id(tbl.active_sheet_id.clone().into());
    ts.set_active_row(tbl.active_row as i32);
    ts.set_active_col(tbl.active_col as i32);
    ts.set_range_end_row(tbl.range_end_row as i32);
    ts.set_range_end_col(tbl.range_end_col as i32);
    ts.set_active_cell_ref(format_cell_ref(tbl.active_row, tbl.active_col).into());
    ts.set_formula_input(tbl.formula_draft.clone().into());
    ts.set_scroll_row(tbl.scroll_row as i32);
    ts.set_scroll_col(tbl.scroll_col as i32);
    ts.set_formula_protection(tbl.formula_protection);
    ts.set_format_painter_active(tbl.format_painter_style.is_some());
    ts.set_import_busy(tbl.import_busy);
    ts.set_import_progress_text(tbl.import_progress_text.clone().into());
    ts.set_import_report_text(tbl.import_report_text.clone().into());
    ts.set_detached_window_open(tbl.detached_window_open);
    ts.set_find_status_text(tbl.find_status.clone().into());
    ts.set_formula_guard_confirm_open(tbl.pending_guard_value.is_some());

    let recent_swatches: Vec<ColorSwatchItem> = tbl
        .view_memory
        .recent_colors
        .iter()
        .filter_map(|hex| {
            parse_hex_slint_color(hex).map(|c| ColorSwatchItem {
                hex: hex.clone().into(),
                swatch_color: c,
            })
        })
        .collect();
    ts.set_recent_colors(ModelRc::from(Rc::new(VecModel::from(recent_swatches))));

    let Some(sheet) = wb_sheets.iter().find(|s| s.id == tbl.active_sheet_id) else {
        ts.set_visible_cols(ModelRc::from(Rc::new(VecModel::<TableColHeaderItem>::default())));
        ts.set_visible_rows(ModelRc::from(Rc::new(VecModel::<TableRowUiItem>::default())));
        return;
    };

    ts.set_active_sheet_name(sheet.name.clone().into());
    ts.set_total_rows(sheet.row_count as i32);
    ts.set_total_cols(sheet.col_count as i32);
    ts.set_freeze_header(sheet.frozen_rows > 0);
    ts.set_freeze_col_a(sheet.frozen_cols > 0);

    let stack = tbl.undo_stacks.get(&sheet.id);
    ts.set_can_undo(stack.map(|u| u.can_undo()).unwrap_or(false));
    ts.set_can_redo(stack.map(|u| u.can_redo()).unwrap_or(false));

    let eval_map = evaluate_sheet(&wb_sheets, &sheet.id);
    let ref_highlights = if tbl.formula_draft.trim_start().starts_with('=') {
        extract_formula_references(&tbl.formula_draft)
    } else {
        Vec::new()
    };

    let active_cell = sheet.get_cell(tbl.active_row, tbl.active_col);
    let cur_style = active_cell.map(|c| &c.style);
    ts.set_cur_bold(cur_style.map(|s| s.bold).unwrap_or(false));
    ts.set_cur_italic(cur_style.map(|s| s.italic).unwrap_or(false));
    ts.set_cur_underline(cur_style.map(|s| s.underline).unwrap_or(false));
    ts.set_cur_strike(cur_style.map(|s| s.strike).unwrap_or(false));
    ts.set_cur_font_size(cur_style.map(|s| if s.font_size > 0 { s.font_size as i32 } else { 13 }).unwrap_or(13));
    ts.set_cur_align(cur_style.map(|s| s.align.as_str()).unwrap_or("auto").into());
    ts.set_cur_wrap(cur_style.map(|s| s.wrap).unwrap_or(false));
    ts.set_cur_format(cur_style.map(|s| s.format.as_str()).unwrap_or("plain").into());
    ts.set_cur_border(cur_style.map(|s| s.border.as_str()).unwrap_or("none").into());

    let active_eval = eval_map.get(&(tbl.active_row, tbl.active_col));
    let is_cached = active_eval.map(|e| e.is_cached_excel).unwrap_or(false);
    ts.set_is_cached_excel_cell(is_cached);
    ts.set_cached_excel_hint(if is_cached { "Формула Excel (кэш)".into() } else { "".into() });

    // Autocomplete hints for active column when typing non-formula text
    let ac: Vec<SharedString> = if !tbl.formula_draft.starts_with('=') && !tbl.formula_draft.trim().is_empty() {
        collect_column_autocomplete(sheet, tbl.active_col, tbl.active_row, &tbl.formula_draft)
            .into_iter()
            .filter(|s| s != tbl.formula_draft.trim())
            .take(5)
            .map(SharedString::from)
            .collect()
    } else {
        Vec::new()
    };
    ts.set_autocomplete_items(ModelRc::from(Rc::new(VecModel::from(ac))));

    // Build visible columns & rows slices using shared viewport helpers
    let vis_cols_idx = compute_visible_cols(sheet, tbl.scroll_col);
    let col_headers: Vec<TableColHeaderItem> = vis_cols_idx
        .iter()
        .map(|&c| TableColHeaderItem {
            col: c as i32,
            label: col_to_letters(c).into(),
            width_px: sheet.col_width_px(c) as i32,
            is_active: c == tbl.active_col,
            is_sorted_asc: tbl.sort_state == Some((c, true)),
            is_sorted_desc: tbl.sort_state == Some((c, false)),
            is_filtered: c == tbl.active_col && !tbl.col_filter_query.trim().is_empty(),
        })
        .collect();
    ts.set_visible_cols(ModelRc::from(Rc::new(VecModel::from(col_headers))));

    let vis_rows_idx = compute_visible_rows(sheet, &eval_map, tbl.scroll_row, tbl.active_col, &tbl.col_filter_query);

    let (sr1, sc1, sr2, sc2) = tbl.selection_bounds();
    let mut row_items = Vec::with_capacity(vis_rows_idx.len());
    for (r, is_frozen) in vis_rows_idx {
        let mut cell_items = Vec::with_capacity(vis_cols_idx.len());
        for &c in &vis_cols_idx {
            let cell = sheet.get_cell(r, c);
            let eval = eval_map.get(&(r, c));
            let ref_hl = ref_highlights.iter().find(|h| {
                h.sheet_name.is_none() && r >= h.r1 && r <= h.r2 && c >= h.c1 && c <= h.c2
            });
            let (has_ref, ref_col) = match ref_hl {
                Some(h) => {
                    let (rr, gg, bb) = REF_PALETTE[(h.color_index as usize) % REF_PALETTE.len()];
                    (true, Color::from_rgb_u8(rr, gg, bb))
                }
                None => (false, Color::from_argb_u8(0, 0, 0, 0)),
            };
            let style = cell.map(|x| &x.style);
            let fg_opt = style.and_then(|s| s.fg_hex.as_deref()).and_then(parse_hex_slint_color);
            let bg_opt = style.and_then(|s| s.bg_hex.as_deref()).and_then(parse_hex_slint_color);
            let is_checkbox = style.map(|s| s.format == CellNumberFormat::Checkbox).unwrap_or(false);
            let raw_str = cell.map(|x| x.raw.as_str()).unwrap_or("");
            let display = eval
                .map(|e| e.display.clone())
                .unwrap_or_else(|| raw_str.to_string());
            let is_checked = is_checkbox && display == "☑";
            let align_str = style
                .map(|s| {
                    if s.align == voicenote_core::CellAlign::Auto {
                        if eval.and_then(|e| e.numeric).is_some() { "right" } else { "left" }
                    } else {
                        s.align.as_str()
                    }
                })
                .unwrap_or("left");

            cell_items.push(TableCellUiItem {
                row: r as i32,
                col: c as i32,
                width_px: sheet.col_width_px(c) as i32,
                display: display.into(),
                raw: raw_str.into(),
                is_active: r == tbl.active_row && c == tbl.active_col,
                is_in_range: tbl.is_cell_selected(r, c),
                has_ref_highlight: has_ref,
                ref_color: ref_col,
                is_formula: eval.map(|e| e.is_formula).unwrap_or(false),
                is_cached_excel: eval.map(|e| e.is_cached_excel).unwrap_or(false),
                is_error: eval.map(|e| e.is_error).unwrap_or(false),
                is_negative: eval.map(|e| e.is_negative).unwrap_or(false),
                is_checkbox,
                is_checked,
                bold: style.map(|s| s.bold).unwrap_or(false),
                italic: style.map(|s| s.italic).unwrap_or(false),
                underline: style.map(|s| s.underline).unwrap_or(false),
                strike: style.map(|s| s.strike).unwrap_or(false),
                font_size_px: style.map(|s| s.font_size as i32).unwrap_or(0),
                has_fg: fg_opt.is_some(),
                fg_color: fg_opt.unwrap_or_else(|| Color::from_rgb_u8(255, 255, 255)),
                has_bg: bg_opt.is_some(),
                bg_color: bg_opt.unwrap_or_else(|| Color::from_argb_u8(0, 0, 0, 0)),
                align: align_str.into(),
                wrap: style.map(|s| s.wrap).unwrap_or(false),
                border_mode: style.map(|s| s.border.as_str()).unwrap_or("none").into(),
            });
        }
        row_items.push(TableRowUiItem {
            row: r as i32,
            row_label: format!("{}", r + 1).into(),
            is_frozen,
            is_active: r == tbl.active_row,
            attachment_count: sheet.row_attachments.get(&r).map(|v| v.len() as i32).unwrap_or(0),
            cells: ModelRc::from(Rc::new(VecModel::from(cell_items))),
        });
    }
    ts.set_visible_rows(ModelRc::from(Rc::new(VecModel::from(row_items))));

    let stats = if tbl.extra_selected_cells.is_empty() {
        compute_selection_stats(sheet, &eval_map, sr1, sc1, sr2, sc2)
    } else {
        let coords = tbl.selected_cells_vec();
        let mut st = SelectionStats { cell_count: coords.len(), ..SelectionStats::default() };
        for (r, c) in coords {
            if sheet.get_cell(r, c).map(|x| !x.raw.trim().is_empty()).unwrap_or(false) {
                st.non_empty_count += 1;
            }
            if let Some(n) = eval_map.get(&(r, c)).and_then(|e| e.numeric) {
                st.numeric_count += 1;
                st.sum += n;
            }
        }
        if st.numeric_count > 0 { st.avg = st.sum / st.numeric_count as f64; }
        st
    };
    let stats_text = if stats.numeric_count > 0 {
        format!(
            "{} · Ячеек: {} · Чисел: {} · Сумма: {} · Среднее: {}",
            format_cell_ref(tbl.active_row, tbl.active_col),
            stats.cell_count,
            stats.numeric_count,
            format_grouped_number(stats.sum, 2),
            format_grouped_number(stats.avg, 2),
        )
    } else {
        format!(
            "{} · Выделено: {} · Заполнено: {} · Лист: {}×{}",
            format_cell_ref(tbl.active_row, tbl.active_col),
            stats.cell_count,
            stats.non_empty_count,
            sheet.row_count,
            sheet.col_count,
        )
    };
    ts.set_selection_stats_text(stats_text.into());
}
