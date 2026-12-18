use crate::state::AppState;
use crate::table_eval_cache::format_selection_stats_text;
use crate::table_state::{VIEWPORT_VISIBLE_COLS, VIEWPORT_VISIBLE_ROWS};
use slint::{Color, ComponentHandle, ModelRc, SharedString, VecModel, Weak};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use voicenote_core::{
    clamp_table_text_scale, clamp_table_zoom, col_to_letters, collect_column_autocomplete,
    extract_formula_references, format_cell_ref, CellNumberFormat, EvaluatedCell, Sheet,
};
use voicenote_ui::{
    ColorSwatchItem, MainWindow, SheetTabUiItem, TableCellUiItem, TableColHeaderItem,
    TableRowUiItem, TablesState, WorkbookUiItem,
};

pub fn scaled_px(base: f32, zoom_pct: u16) -> i32 {
    let z = clamp_table_zoom(i32::from(zoom_pct)) as f32;
    ((base * z) / 100.0).round().max(1.0) as i32
}

pub fn scaled_text_px(base_fs: f32, zoom_pct: u16, text_scale_pct: u16) -> i32 {
    let z = clamp_table_zoom(i32::from(zoom_pct)) as f32 / 100.0;
    let t = clamp_table_text_scale(i32::from(text_scale_pct)) as f32 / 100.0;
    (base_fs * z * t).round().clamp(7.0, 56.0) as i32
}

pub fn compute_row_height_px(
    sheet: &Sheet,
    row: u32,
    is_frozen: bool,
    vis_cols: &[u16],
    eval_map: &HashMap<(u32, u16), EvaluatedCell>,
    zoom_pct: u16,
    text_scale_pct: u16,
    default_font_size: u8,
) -> i32 {
    let ts = clamp_table_text_scale(i32::from(text_scale_pct)) as f32 / 100.0;
    let def_fs = f32::from(default_font_size.max(6));
    let mut base = sheet
        .row_heights
        .get(&row)
        .copied()
        .map(f32::from)
        .unwrap_or(if is_frozen { 30.0 } else { 28.0 });
    if def_fs * ts > 14.0 {
        base = base.max(def_fs * ts * 1.85 + 4.0);
    }
    for &c in vis_cols {
        if let Some(cell) = sheet.get_cell(row, c) {
            let fs = (if cell.style.font_size > 0 { f32::from(cell.style.font_size) } else { def_fs }) * ts;
            if fs > 14.0 {
                base = base.max(fs * 1.85 + 4.0);
            }
            if cell.style.wrap {
                let text = eval_map.get(&(row, c)).map(|e| e.display.as_str()).unwrap_or(&cell.raw);
                let chars = text.chars().count();
                let col_w = sheet.col_width_px(c) as f32;
                let per_line = ((col_w - 14.0) / (fs * 0.58)).max(5.0);
                let lines = ((chars as f32 / per_line).ceil() as usize).clamp(1, 5);
                if lines > 1 {
                    base = base.max(lines as f32 * (fs * 1.38) + 10.0);
                }
            }
        }
    }
    let max_h = if sheet.row_heights.contains_key(&row) { 360.0 } else { 140.0 };
    scaled_px(base.min(max_h), zoom_pct)
}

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
    (59, 130, 246),
    (16, 185, 129),
    (245, 158, 11),
    (168, 85, 247),
    (236, 72, 153),
    (6, 182, 212),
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

/// Fast path refresh for Tables-only UI updates (scroll, selection, drag, typing, zoom, text scale).
pub fn refresh_tables_fast(state: &Arc<Mutex<AppState>>, weak: &Weak<MainWindow>) {
    if let (Ok(mut s), Some(ui)) = (state.lock(), weak.upgrade()) {
        let t0 = std::time::Instant::now();
        project_tables_to_global(&s, &ui.global::<TablesState>());
        crate::table_window_controller::sync_detached_if_open(&s);
        ui.set_toast_message(s.toast_message.clone().into());
        ui.set_toast_undoable(s.pending_undo.is_some());
        s.bottleneck.record_if_slow("Быстрое обновление таблицы", t0.elapsed().as_millis() as u64);
    }
}

/// Fallback grid hit-test when the cached viewport geometry is not yet populated.
pub fn hit_grid_fallback(s: &AppState, x_px: f32, y_px: f32) -> Option<(u32, u16, bool)> {
    let sheet = s.store.get_sheet(&s.tables.active_sheet_id)?;
    let zoom = clamp_table_zoom(i32::from(s.tables.zoom_pct));
    let text_scale = clamp_table_text_scale(i32::from(s.tables.text_scale_pct));
    let vis_cols = compute_visible_cols(&sheet, s.tables.scroll_col);
    let eval_map = s
        .tables
        .eval_cache
        .lock()
        .ok()
        .map(|mut c| c.get_or_eval(s.store.as_ref(), &s.tables.active_workbook_id, &sheet, s.config.engines.table_formula))
        .unwrap_or_default();
    let vis_rows = compute_visible_rows(&sheet, &eval_map, s.tables.scroll_row, s.tables.active_col, &s.tables.col_filter_query);
    if vis_cols.is_empty() || vis_rows.is_empty() { return None; }

    let (mut cx, mut hit_col, mut col_right) = (0.0f32, *vis_cols.last()?, 0.0f32);
    for &c in &vis_cols {
        col_right = cx + scaled_px(sheet.col_width_px(c) as f32, zoom) as f32;
        if x_px < col_right { hit_col = c; break; }
        cx = col_right;
    }
    if x_px < 0.0 {
        hit_col = vis_cols[0];
        col_right = scaled_px(sheet.col_width_px(hit_col) as f32, zoom) as f32;
    }

    let def_fs_u8 = s.config.display.tables_font_size;
    let (mut cy, mut hit_row, mut row_bottom) = (0.0f32, vis_rows.last()?.0, 0.0f32);
    for &(r, is_frozen) in &vis_rows {
        row_bottom = cy + compute_row_height_px(&sheet, r, is_frozen, &vis_cols, &eval_map, zoom, text_scale, def_fs_u8) as f32;
        if y_px < row_bottom { hit_row = r; break; }
        cy = row_bottom;
    }
    if y_px < 0.0 {
        hit_row = vis_rows[0].0;
        row_bottom = compute_row_height_px(&sheet, hit_row, vis_rows[0].1, &vis_cols, &eval_map, zoom, text_scale, def_fs_u8) as f32;
    }

    if let Some(m) = sheet.merges.iter().find(|m| m.contains(hit_row, hit_col)) {
        (hit_row, hit_col) = (m.r1, m.c1);
    }
    let hit_handle = hit_row == s.tables.active_row
        && hit_col == s.tables.active_col
        && (col_right - x_px) <= 10.0
        && (row_bottom - y_px) <= 10.0;
    Some((hit_row, hit_col, hit_handle))
}

pub fn project_tables_to_global(state: &AppState, ts: &TablesState<'_>) {
    let tbl = &state.tables;
    let zoom = clamp_table_zoom(i32::from(tbl.zoom_pct));
    let text_scale = clamp_table_text_scale(i32::from(tbl.text_scale_pct));
    let all_wbs = state.store.list_workbooks();
    let sheet_metas = tbl
        .eval_cache
        .lock()
        .map(|mut c| c.get_sheet_summaries(state.store.as_ref()))
        .unwrap_or_default();

    let mut active_wbs = Vec::new();
    let mut trashed_wbs = Vec::new();
    let mut active_wb_title = String::from("Таблица");
    for wb in &all_wbs {
        let sc = sheet_metas.iter().filter(|s| s.workbook_id == wb.id && !s.is_trashed).count() as i32;
        let is_active = wb.id == tbl.active_workbook_id;
        if is_active { active_wb_title = wb.title.clone(); }
        let item = WorkbookUiItem {
            id: wb.id.clone().into(),
            title: wb.title.clone().into(),
            sheet_count: sc,
            is_active,
            is_checked: tbl.checked_workbook_ids.contains(&wb.id),
            is_trashed: wb.deleted_at.is_some(),
        };
        if wb.deleted_at.is_some() { trashed_wbs.push(item); } else { active_wbs.push(item); }
    }
    if !tbl.view_memory.workbook_order.is_empty() {
        let ord = &tbl.view_memory.workbook_order;
        active_wbs.sort_by_key(|item| ord.iter().position(|id| id == item.id.as_str()).unwrap_or(usize::MAX));
    }

    let mut active_sheet_tabs = Vec::new();
    let mut trashed_sheet_tabs = Vec::new();
    for s in &sheet_metas {
        if s.is_trashed {
            trashed_sheet_tabs.push(SheetTabUiItem {
                id: s.id.clone().into(),
                name: s.name.clone().into(),
                is_active: false,
                is_checked: false,
                is_trashed: true,
                cell_count: s.cell_count,
            });
        } else if s.workbook_id == tbl.active_workbook_id {
            active_sheet_tabs.push(SheetTabUiItem {
                id: s.id.clone().into(),
                name: s.name.clone().into(),
                is_active: s.id == tbl.active_sheet_id,
                is_checked: tbl.checked_sheet_ids.contains(&s.id),
                is_trashed: false,
                cell_count: s.cell_count,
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
    ts.set_zoom_pct(i32::from(zoom));
    ts.set_text_scale_pct(i32::from(text_scale));
    ts.set_row_header_w_px(scaled_px(56.0, zoom));
    ts.set_col_header_h_px(scaled_px(28.0, zoom));
    let voice_active = state.is_recording && tbl.voice_target_cell.is_some();
    ts.set_voice_dictating(voice_active);
    ts.set_voice_target_ref(tbl.voice_target_cell.as_ref().map(|(_, _, r, c)| format_cell_ref(*r, *c)).unwrap_or_default().into());
    ts.set_selection_mode(tbl.selection_mode);
    ts.set_checked_tables_count(tbl.checked_tables_count() as i32);
    crate::display_prefs_controller::project_table_display_to_global(
        state,
        ts,
        state.config.language == voicenote_core::Language::En,
    );

    let recent_swatches: Vec<ColorSwatchItem> = tbl.view_memory.recent_colors.iter().filter_map(|hex| {
        parse_hex_slint_color(hex).map(|c| ColorSwatchItem { hex: hex.clone().into(), swatch_color: c })
    }).collect();
    ts.set_recent_colors(ModelRc::from(Rc::new(VecModel::from(recent_swatches))));

    let preview_sheet = tbl.eval_cache.lock().ok()
        .and_then(|c| c.drag_preview_sheet.clone())
        .filter(|sh| sh.id == tbl.active_sheet_id);
    let cached_arc = if preview_sheet.is_none() {
        tbl.eval_cache.lock().ok().and_then(|mut c| c.get_active_sheet(state.store.as_ref(), &tbl.active_sheet_id))
    } else {
        None
    };
    let sheet_opt: Option<&Sheet> = preview_sheet.as_ref().or(cached_arc.as_deref());
    let Some(sheet) = sheet_opt else {
        ts.set_visible_cols(ModelRc::from(Rc::new(VecModel::<TableColHeaderItem>::default())));
        ts.set_visible_rows(ModelRc::from(Rc::new(VecModel::<TableRowUiItem>::default())));
        ts.set_active_cell_visible(false);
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

    let (eval_map, eng_short, eng_tt, eng_fb) = match tbl.eval_cache.lock() {
        Ok(mut c) => {
            let map = c.get_or_eval(state.store.as_ref(), &tbl.active_workbook_id, sheet, state.config.engines.table_formula);
            let badge = c.format_engine_badge(state.config.engines.excel_import, &tbl.last_import_engine_status);
            (map, badge.0, badge.1, badge.2)
        }
        Err(_) => (Arc::new(HashMap::new()), "Встроенный".into(), String::new(), false),
    };
    ts.set_engine_status_text(eng_short.into());
    ts.set_engine_status_tooltip(eng_tt.into());
    ts.set_engine_fallback_active(eng_fb);

    let ref_highlights = if tbl.formula_draft.trim_start().starts_with('=') {
        extract_formula_references(&tbl.formula_draft)
    } else {
        Vec::new()
    };

    let cur_style = sheet.get_cell(tbl.active_row, tbl.active_col).map(|c| &c.style);
    ts.set_cur_bold(cur_style.map(|s| s.bold).unwrap_or(false));
    ts.set_cur_italic(cur_style.map(|s| s.italic).unwrap_or(false));
    ts.set_cur_underline(cur_style.map(|s| s.underline).unwrap_or(false));
    ts.set_cur_strike(cur_style.map(|s| s.strike).unwrap_or(false));
    let def_sz = state.config.display.tables_font_size.max(8) as i32;
    ts.set_cur_font_size(cur_style.map(|s| if s.font_size > 0 { s.font_size as i32 } else { def_sz }).unwrap_or(def_sz));
    ts.set_cur_align(cur_style.map(|s| s.align.as_str()).unwrap_or("auto").into());
    ts.set_cur_wrap(cur_style.map(|s| s.wrap).unwrap_or(false));
    ts.set_cur_format(cur_style.map(|s| s.format.as_str()).unwrap_or("plain").into());
    ts.set_cur_border(cur_style.map(|s| s.border.as_str()).unwrap_or("none").into());
    ts.set_is_formula_editing(tbl.formula_draft.trim_start().starts_with('='));
    ts.set_active_cell_is_checkbox(cur_style.map(|s| s.format == CellNumberFormat::Checkbox).unwrap_or(false));

    let is_cached = eval_map.get(&(tbl.active_row, tbl.active_col)).map(|e| e.is_cached_excel).unwrap_or(false);
    ts.set_is_cached_excel_cell(is_cached);
    ts.set_cached_excel_hint(if is_cached { "Формула Excel (кэш)".into() } else { "".into() });

    let ac: Vec<SharedString> = if !tbl.formula_draft.starts_with('=') && !tbl.formula_draft.trim().is_empty() {
        collect_column_autocomplete(sheet, tbl.active_col, tbl.active_row, &tbl.formula_draft)
            .into_iter().filter(|s| s != tbl.formula_draft.trim()).take(5).map(SharedString::from).collect()
    } else {
        Vec::new()
    };
    ts.set_autocomplete_items(ModelRc::from(Rc::new(VecModel::from(ac))));

    let vis_cols_idx = compute_visible_cols(sheet, tbl.scroll_col);
    let col_widths_scaled: Vec<i32> = vis_cols_idx.iter().map(|&c| scaled_px(sheet.col_width_px(c) as f32, zoom)).collect();
    let mut col_bounds = Vec::with_capacity(vis_cols_idx.len());
    let mut bx = 0.0f32;
    let col_headers: Vec<TableColHeaderItem> = vis_cols_idx.iter().zip(col_widths_scaled.iter()).map(|(&c, &w)| {
        let left = bx;
        bx += w as f32;
        col_bounds.push((c, left, bx));
        TableColHeaderItem {
            col: c as i32,
            label: col_to_letters(c).into(),
            width_px: w,
            is_active: c == tbl.active_col,
            is_sorted_asc: tbl.sort_state == Some((c, true)),
            is_sorted_desc: tbl.sort_state == Some((c, false)),
            is_filtered: c == tbl.active_col && !tbl.col_filter_query.trim().is_empty(),
        }
    }).collect();
    ts.set_visible_cols(ModelRc::from(Rc::new(VecModel::from(col_headers))));

    let vis_rows_idx = compute_visible_rows(sheet, &eval_map, tbl.scroll_row, tbl.active_col, &tbl.col_filter_query);
    let mut row_items = Vec::with_capacity(vis_rows_idx.len());
    let mut row_bounds = Vec::with_capacity(vis_rows_idx.len());
    let mut cur_y_px = 0i32;
    let mut found_active_rect = None::<(i32, i32, i32, i32)>;
    let def_fs_u8 = state.config.display.tables_font_size;
    let def_fs = f32::from(def_fs_u8.max(6));

    for (r, is_frozen) in vis_rows_idx {
        let row_h = compute_row_height_px(sheet, r, is_frozen, &vis_cols_idx, &eval_map, zoom, text_scale, def_fs_u8);
        let att_count = sheet.row_attachments.get(&r).map(|v| v.len() as i32).unwrap_or(0);
        row_bounds.push((r, cur_y_px as f32, (cur_y_px + row_h) as f32, att_count > 0));
        let mut cell_items = Vec::with_capacity(vis_cols_idx.len());
        let mut cur_x_px = 0i32;

        for (ci, &c) in vis_cols_idx.iter().enumerate() {
            let base_w = col_widths_scaled[ci];
            let merge_opt = sheet.merges.iter().find(|m| m.contains(r, c));
            let (cell_w, is_merge_cont, style_src_rc) = if let Some(m) = merge_opt {
                if c == m.c1 {
                    let span_w: i32 = vis_cols_idx.iter().zip(col_widths_scaled.iter())
                        .filter(|(&vc, _)| vc >= m.c1 && vc <= m.c2).map(|(_, &w)| w).sum();
                    (span_w.max(base_w), r > m.r1, (m.r1, m.c1))
                } else { (0, true, (m.r1, m.c1)) }
            } else { (base_w, false, (r, c)) };

            let is_active = r == tbl.active_row && c == tbl.active_col;
            if is_active { found_active_rect = Some((cur_x_px, cur_y_px, cell_w.max(base_w), row_h)); }
            cur_x_px += cell_w;

            let cell = sheet.get_cell(r, c);
            let style_cell = if style_src_rc == (r, c) { cell } else { sheet.get_cell(style_src_rc.0, style_src_rc.1) };
            let eval = eval_map.get(&(r, c));
            let ref_hl = ref_highlights.iter().find(|h| h.sheet_name.is_none() && r >= h.r1 && r <= h.r2 && c >= h.c1 && c <= h.c2);
            let (has_ref, ref_col) = match ref_hl {
                Some(h) => {
                    let (rr, gg, bb) = REF_PALETTE[(h.color_index as usize) % REF_PALETTE.len()];
                    (true, Color::from_rgb_u8(rr, gg, bb))
                }
                None => (false, Color::from_argb_u8(0, 0, 0, 0)),
            };
            let style = style_cell.map(|x| &x.style);
            let fg_opt = style.and_then(|s| s.fg_hex.as_deref()).and_then(parse_hex_slint_color);
            let bg_opt = style.and_then(|s| s.bg_hex.as_deref()).and_then(parse_hex_slint_color);
            let is_checkbox = !is_merge_cont && style.map(|s| s.format == CellNumberFormat::Checkbox).unwrap_or(false);
            let raw_str = if is_merge_cont { "" } else { cell.map(|x| x.raw.as_str()).unwrap_or("") };
            let display = if is_merge_cont { String::new() } else { eval.map(|e| e.display.clone()).unwrap_or_else(|| raw_str.to_string()) };
            let align_str = style.map(|s| {
                if s.align == voicenote_core::CellAlign::Auto {
                    if eval.and_then(|e| e.numeric).is_some() { "right" } else { "left" }
                } else { s.align.as_str() }
            }).unwrap_or("left");
            let base_fs = style.map(|s| if s.font_size > 0 { f32::from(s.font_size) } else { def_fs }).unwrap_or(def_fs);

            cell_items.push(TableCellUiItem {
                row: r as i32, col: c as i32, width_px: cell_w,
                display: display.clone().into(), raw: raw_str.into(), is_active,
                is_in_range: tbl.is_cell_selected(r, c), has_ref_highlight: has_ref, ref_color: ref_col,
                is_formula: eval.map(|e| e.is_formula).unwrap_or(false),
                is_cached_excel: eval.map(|e| e.is_cached_excel).unwrap_or(false),
                is_error: eval.map(|e| e.is_error).unwrap_or(false),
                is_negative: eval.map(|e| e.is_negative).unwrap_or(false),
                is_checkbox, is_checked: is_checkbox && display == "☑",
                bold: style.map(|s| s.bold).unwrap_or(false),
                italic: style.map(|s| s.italic).unwrap_or(false),
                underline: style.map(|s| s.underline).unwrap_or(false),
                strike: style.map(|s| s.strike).unwrap_or(false),
                font_size_px: scaled_text_px(base_fs, zoom, text_scale),
                has_fg: fg_opt.is_some(), fg_color: fg_opt.unwrap_or_else(|| Color::from_rgb_u8(255, 255, 255)),
                has_bg: bg_opt.is_some(), bg_color: bg_opt.unwrap_or_else(|| Color::from_argb_u8(0, 0, 0, 0)),
                align: align_str.into(), wrap: style.map(|s| s.wrap).unwrap_or(false),
                border_mode: style.map(|s| s.border.as_str()).unwrap_or("none").into(),
                is_merge_continuation: is_merge_cont,
                overflow_w_px: cell_w,
                overflow_covered: false,
            });
        }
        crate::table_presenter_overflow::apply_horizontal_overflow(
            &mut cell_items,
            state.config.display.tables_text_overflow,
        );
        cur_y_px += row_h;
        row_items.push(TableRowUiItem {
            row: r as i32, row_label: format!("{}", r + 1).into(), height_px: row_h,
            is_frozen, is_active: r == tbl.active_row, attachment_count: att_count,
            cells: ModelRc::from(Rc::new(VecModel::from(cell_items))),
        });
    }
    if let Ok(mut c) = tbl.eval_cache.lock() {
        c.record_viewport(&sheet.id, zoom, col_bounds, row_bounds, sheet.merges.clone());
    }
    ts.set_visible_rows(ModelRc::from(Rc::new(VecModel::from(row_items))));

    if let Some((ax, ay, aw, ah)) = found_active_rect {
        ts.set_active_cell_visible(true);
        ts.set_active_cell_x_px(ax); ts.set_active_cell_y_px(ay);
        ts.set_active_cell_w_px(aw); ts.set_active_cell_h_px(ah);
    } else {
        ts.set_active_cell_visible(false);
    }

    let extra = if tbl.extra_selected_cells.is_empty() { None } else { Some(tbl.selected_cells_vec()) };
    let stats_text = format_selection_stats_text(sheet, &eval_map, tbl.active_row, tbl.active_col, tbl.selection_bounds(), extra);
    ts.set_selection_stats_text(stats_text.into());
    ts.set_autosum_pick_mode(tbl.pending_autosum_formula.is_some());
    ts.set_autosum_pick_formula(tbl.pending_autosum_formula.clone().unwrap_or_default().into());
}
