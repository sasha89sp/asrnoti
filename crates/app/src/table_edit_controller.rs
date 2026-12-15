use crate::controller::refresh;
use crate::state::AppState;
use crate::table_controller::{commit_cell_value, mutate_active_sheet};
use crate::table_presenter::{
    compute_row_height_px, compute_visible_cols, compute_visible_rows, project_tables_to_global,
    scaled_px,
};
use crate::table_state::VIEWPORT_VISIBLE_ROWS;
use slint::{ComponentHandle, Weak};
use std::sync::{Arc, Mutex};
use voicenote_core::{
    clamp_table_zoom, fill_range_from_anchor, format_cell_ref,
    format_clipboard_tsv, parse_clipboard_html_table, parse_clipboard_table_grid, CellNumberFormat,
    MAX_TABLE_COLS, MAX_TABLE_ROWS,
};
use voicenote_platform::{copy_text_to_clipboard, read_table_clipboard_payload};
use voicenote_ui::{MainWindow, TablesState};

/// Maps zoomed grid-relative pixel coordinates (x after the row-header column, y from row 0)
/// to `(sheet_row, sheet_col, hit_active_fill_handle)`. Resolves merged cells to their anchor.
fn hit_test_grid_px(s: &AppState, x_px: f32, y_px: f32) -> Option<(u32, u16, bool)> {
    let sheets = s.store.list_sheets(Some(&s.tables.active_workbook_id));
    let sheet = sheets.iter().find(|x| x.id == s.tables.active_sheet_id)?;
    let zoom = clamp_table_zoom(i32::from(s.tables.zoom_pct));
    let vis_cols = compute_visible_cols(sheet, s.tables.scroll_col);
    let eval_map = voicenote_infra::evaluate_sheet_with_engine(
        &sheets,
        &sheet.id,
        s.config.engines.table_formula,
    );
    let vis_rows = compute_visible_rows(sheet, &eval_map, s.tables.scroll_row, s.tables.active_col, &s.tables.col_filter_query);
    if vis_cols.is_empty() || vis_rows.is_empty() { return None; }

    let (mut cx, mut hit_col, mut col_right) = (0.0f32, *vis_cols.last()?, 0.0f32);
    for &c in &vis_cols {
        let w = scaled_px(sheet.col_width_px(c) as f32, zoom) as f32;
        col_right = cx + w;
        if x_px < col_right { hit_col = c; break; }
        cx = col_right;
    }
    if x_px < 0.0 {
        hit_col = vis_cols[0];
        col_right = scaled_px(sheet.col_width_px(hit_col) as f32, zoom) as f32;
    }

    let (mut cy, mut hit_row, mut row_bottom) = (0.0f32, vis_rows.last()?.0, 0.0f32);
    for &(r, is_frozen) in &vis_rows {
        let h = compute_row_height_px(sheet, r, is_frozen, &vis_cols, &eval_map, zoom) as f32;
        row_bottom = cy + h;
        if y_px < row_bottom { hit_row = r; break; }
        cy = row_bottom;
    }
    if y_px < 0.0 {
        hit_row = vis_rows[0].0;
        row_bottom = compute_row_height_px(sheet, hit_row, vis_rows[0].1, &vis_cols, &eval_map, zoom) as f32;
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

fn fill_down_active(s: &mut AppState) {
    let (ar, ac) = (s.tables.active_row, s.tables.active_col);
    let er = if s.tables.range_end_row == ar { ar + 1 } else { s.tables.range_end_row };
    let ec = s.tables.range_end_col;
    mutate_active_sheet(s, true, |sh| fill_range_from_anchor(sh, ar, ac, er, ec));
    s.set_toast("Диапазон заполнен (формулы сдвинуты)", None);
}

fn select_single_cell(s: &mut AppState, r: u32, c: u16, ensure_vis: bool, save_pos: bool) {
    s.tables.extra_selected_cells.clear();
    (s.tables.active_row, s.tables.active_col) = (r, c);
    (s.tables.range_end_row, s.tables.range_end_col) = (r, c);
    if ensure_vis {
        s.tables.ensure_cursor_visible();
    }
    s.tables.sync_formula_draft(s.store.as_ref());
    if save_pos {
        let root = s.platform.paths().data_root.clone();
        s.tables.record_position(&root);
    }
}

fn save_view_pos(s: &mut AppState) {
    let root = s.platform.paths().data_root.clone();
    s.tables.record_position(&root);
}

fn copy_selection_to_clipboard(s: &mut AppState) {
    let (r1, c1, r2, c2) = s.tables.selection_bounds();
    let sheets = s.store.list_sheets(Some(&s.tables.active_workbook_id));
    if let Some(sh) = sheets.iter().find(|x| x.id == s.tables.active_sheet_id) {
        let rows: Vec<Vec<String>> = (r1..=r2)
            .map(|r| {
                (c1..=c2)
                    .map(|c| sh.get_cell(r, c).map(|cell| cell.raw.clone()).unwrap_or_default())
                    .collect()
            })
            .collect();
        let tsv = format_clipboard_tsv(&rows);
        s.tables.last_copied_tsv = Some(tsv.clone());
        let _ = copy_text_to_clipboard(&tsv);
    }
}

fn clear_selected_cells(s: &mut AppState) {
    let coords = s.tables.selected_cells_vec();
    mutate_active_sheet(s, true, |sh| {
        for (r, c) in coords {
            if let Some(mut cell) = sh.get_cell(r, c).cloned() {
                cell.raw.clear();
                cell.cached_value = None;
                cell.cached_num = None;
                sh.set_cell(r, c, cell);
            }
        }
    });
    s.tables.formula_draft.clear();
}

fn apply_cell_click(s: &mut AppState, r: u32, c: u16, shift: bool, ctrl: bool, allow_checkbox_toggle: bool) {
    if let Some(formula) = s.tables.pending_autosum_formula.take() {
        s.tables.extra_selected_cells.clear();
        (s.tables.active_row, s.tables.active_col, s.tables.range_end_row, s.tables.range_end_col) = (r, c, r, c);
        commit_cell_value(s, r, c, formula, true);
        s.set_toast(format!("Сумма вставлена в {}", format_cell_ref(r, c)), None);
        return;
    }
    if s.tables.formula_draft.trim_start().starts_with('=')
        && (r != s.tables.active_row || c != s.tables.active_col)
    {
        let cref = format_cell_ref(r, c);
        let ends_op = s
            .tables
            .formula_draft
            .chars()
            .last()
            .map(|ch| matches!(ch, '=' | '(' | '+' | '-' | '*' | '/' | ';' | ',' | ':'))
            .unwrap_or(false);
        if !ends_op {
            s.tables.formula_draft.push(if shift { ':' } else { ';' });
        }
        s.tables.formula_draft.push_str(&cref);
        return;
    }

    if let Some(paint_style) = s.tables.format_painter_style.take() {
        mutate_active_sheet(s, true, |sh| {
            let mut cell = sh.get_cell(r, c).cloned().unwrap_or_default();
            cell.style = paint_style;
            sh.set_cell(r, c, cell);
        });
    }

    if allow_checkbox_toggle && !shift && !ctrl {
        let is_cb = s
            .store
            .list_sheets(Some(&s.tables.active_workbook_id))
            .into_iter()
            .find(|sh| sh.id == s.tables.active_sheet_id)
            .and_then(|sh| sh.get_cell(r, c).map(|cell| cell.style.format == CellNumberFormat::Checkbox))
            .unwrap_or(false);
        if is_cb {
            mutate_active_sheet(s, true, |sh| {
                let mut cell = sh.get_cell(r, c).cloned().unwrap_or_default();
                let is_on = matches!(cell.raw.trim().to_lowercase().as_str(), "true" | "1" | "да" | "☑");
                cell.raw = if is_on { "false" } else { "true" }.into();
                cell.style.format = CellNumberFormat::Checkbox;
                sh.set_cell(r, c, cell);
            });
            select_single_cell(s, r, c, false, true);
            return;
        }
    }

    if ctrl {
        let (r1, c1, r2, c2) = s.tables.selection_bounds();
        for rr in r1..=r2 {
            for cc in c1..=c2 {
                s.tables.extra_selected_cells.insert((rr, cc));
            }
        }
        if s.tables.extra_selected_cells.contains(&(r, c)) && s.tables.extra_selected_cells.len() > 1 {
            s.tables.extra_selected_cells.remove(&(r, c));
            if let Some(&(nr, nc)) = s.tables.extra_selected_cells.iter().next_back() {
                (s.tables.active_row, s.tables.active_col) = (nr, nc);
                (s.tables.range_end_row, s.tables.range_end_col) = (nr, nc);
            }
        } else {
            s.tables.extra_selected_cells.insert((r, c));
            (s.tables.active_row, s.tables.active_col) = (r, c);
            (s.tables.range_end_row, s.tables.range_end_col) = (r, c);
        }
        s.tables.sync_formula_draft(s.store.as_ref());
        save_view_pos(s);
    } else if shift {
        (s.tables.range_end_row, s.tables.range_end_col) = (r, c);
        save_view_pos(s);
    } else {
        select_single_cell(s, r, c, false, true);
    }
}

/// Binds cell clicking, left-drag range selection, Ctrl multi-selection, right-click selection,
/// inline cell commit, zoom controls, keyboard navigation, Excel clipboard, and Fill Handle.
pub fn bind_cell_and_nav_cbs(
    ts: &TablesState<'_>,
    state: &Arc<Mutex<AppState>>,
    weak: &Weak<MainWindow>,
) {
    ts.on_is_printable_key(|txt| {
        let mut chars = txt.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) => !c.is_control() && !('\u{E000}'..='\u{F8FF}').contains(&c),
            _ => false,
        }
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_click_cell(move |row, col, shift, ctrl| {
        if let Ok(mut s) = st.lock() {
            apply_cell_click(&mut s, row.max(0) as u32, col.max(0) as u16, shift, ctrl, false);
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_pointer_down_grid(move |x_px, y_px, shift, ctrl| {
        if let Ok(mut s) = st.lock() {
            if let Some((r, c, hit_handle)) = hit_test_grid_px(&s, x_px, y_px) {
                if hit_handle && !shift && !ctrl {
                    fill_down_active(&mut s);
                } else {
                    apply_cell_click(&mut s, r, c, shift, ctrl, true);
                }
            }
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_pointer_drag_grid(move |x_px, y_px| {
        let mut changed = false;
        if let Ok(mut s) = st.lock() {
            if let Some((r, c, _)) = hit_test_grid_px(&s, x_px, y_px) {
                if s.tables.range_end_row != r || s.tables.range_end_col != c {
                    (s.tables.range_end_row, s.tables.range_end_col) = (r, c);
                    changed = true;
                }
            }
        }
        if changed {
            if let (Ok(s), Some(ui)) = (st.lock(), w.upgrade()) {
                project_tables_to_global(&s, &ui.global::<TablesState>());
            }
        }
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_pointer_double_click_grid(move |x_px, y_px| {
        if let Ok(mut s) = st.lock() {
            if let Some((r, c, _)) = hit_test_grid_px(&s, x_px, y_px) { select_single_cell(&mut s, r, c, false, false); }
        }
        refresh(&st, &w);
    });
    let (st, w) = (state.clone(), weak.clone());
    ts.on_pointer_right_click_grid(move |x_px, y_px| {
        if let Ok(mut s) = st.lock() {
            if let Some((r, c, _)) = hit_test_grid_px(&s, x_px, y_px) {
                if !s.tables.is_cell_selected(r, c) { select_single_cell(&mut s, r, c, false, true); }
            }
        }
        refresh(&st, &w);
    });
    let (st, w) = (state.clone(), weak.clone());
    ts.on_double_click_cell(move |row, col| {
        if let Ok(mut s) = st.lock() { select_single_cell(&mut s, row.max(0) as u32, col.max(0) as u16, false, false); }
        refresh(&st, &w);
    });
    let (st, w) = (state.clone(), weak.clone());
    ts.on_toggle_checkbox_cell(move |row, col| {
        if let Ok(mut s) = st.lock() { apply_cell_click(&mut s, row.max(0) as u32, col.max(0) as u16, false, false, true); }
        refresh(&st, &w);
    });
    let (st, w) = (state.clone(), weak.clone());
    ts.on_formula_bar_changed(move |val| {
        if let Ok(mut s) = st.lock() { s.tables.formula_draft = val.to_string(); }
        if let (Ok(s), Some(ui)) = (st.lock(), w.upgrade()) { project_tables_to_global(&s, &ui.global::<TablesState>()); }
    });
    let (st, w) = (state.clone(), weak.clone());
    ts.on_commit_formula_bar(move |val| {
        if let Ok(mut s) = st.lock() {
            let (r, c) = (s.tables.active_row, s.tables.active_col);
            commit_cell_value(&mut s, r, c, val.to_string(), false);
        }
        refresh(&st, &w);
    });
    let (st, w) = (state.clone(), weak.clone());
    ts.on_commit_inline_edit(move |val, dr, dc| {
        if let Ok(mut s) = st.lock() {
            let (r, c) = (s.tables.active_row, s.tables.active_col);
            commit_cell_value(&mut s, r, c, val.to_string(), false);
            if dr != 0 || dc != 0 {
                let nr = (r as i64 + dr as i64).clamp(0, (MAX_TABLE_ROWS - 1) as i64) as u32;
                let nc = (c as i64 + dc as i64).clamp(0, (MAX_TABLE_COLS - 1) as i64) as u16;
                select_single_cell(&mut s, nr, nc, true, true);
            }
        }
        refresh(&st, &w);
    });
    let (st, w) = (state.clone(), weak.clone());
    ts.on_confirm_formula_guard_edit(move || {
        if let Ok(mut s) = st.lock() {
            if let Some(val) = s.tables.pending_guard_value.take() {
                let (r, c) = (s.tables.active_row, s.tables.active_col);
                commit_cell_value(&mut s, r, c, val, true);
            }
        }
        refresh(&st, &w);
    });
    let (st, w) = (state.clone(), weak.clone());
    ts.on_cancel_formula_guard(move || {
        if let Ok(mut s) = st.lock() { s.tables.pending_guard_value = None; }
        refresh(&st, &w);
    });
    let (st, w) = (state.clone(), weak.clone());
    ts.on_insert_autosum(move || {
        if let Ok(mut s) = st.lock() { crate::table_controller::handle_smart_autosum(&mut s); }
        refresh(&st, &w);
    });
    let (st, w) = (state.clone(), weak.clone());
    ts.on_cancel_autosum_pick(move || {
        if let Ok(mut s) = st.lock() { s.tables.pending_autosum_formula = None; }
        refresh(&st, &w);
    });
    let (st, w) = (state.clone(), weak.clone());
    ts.on_insert_android_token(move |tok| {
        if let Ok(mut s) = st.lock() {
            match tok.as_str() {
                "tab" => {
                    let (r, nc) = (s.tables.active_row, (s.tables.active_col + 1).min(MAX_TABLE_COLS - 1));
                    select_single_cell(&mut s, r, nc, true, false);
                }
                "enter" => {
                    let (r, c, d) = (s.tables.active_row, s.tables.active_col, s.tables.formula_draft.clone());
                    commit_cell_value(&mut s, r, c, d, false);
                    select_single_cell(&mut s, (r + 1).min(MAX_TABLE_ROWS - 1), c, true, false);
                }
                _ => { s.tables.formula_draft.push_str(tok.as_str()); s.tables.ensure_cursor_visible(); }
            }
        }
        refresh(&st, &w);
    });
    let (st, w) = (state.clone(), weak.clone());
    ts.on_scroll_grid(move |dr, dc| {
        if let Ok(mut s) = st.lock() {
            let (max_r, max_c) = s.store.list_sheets(Some(&s.tables.active_workbook_id)).into_iter()
                .find(|sh| sh.id == s.tables.active_sheet_id)
                .map(|sh| (sh.row_count.saturating_sub(1), sh.col_count.saturating_sub(1)))
                .unwrap_or((MAX_TABLE_ROWS - 1, MAX_TABLE_COLS - 1));
            s.tables.scroll_row = (s.tables.scroll_row as i64 + dr as i64).clamp(0, max_r as i64) as u32;
            s.tables.scroll_col = (s.tables.scroll_col as i64 + dc as i64).clamp(0, max_c as i64) as u16;
            save_view_pos(&mut s);
        }
        refresh(&st, &w);
    });
    let (st, w) = (state.clone(), weak.clone());
    ts.on_adjust_zoom(move |delta| {
        if let Ok(mut s) = st.lock() { s.tables.zoom_pct = clamp_table_zoom(i32::from(s.tables.zoom_pct) + delta); save_view_pos(&mut s); }
        refresh(&st, &w);
    });
    let (st, w) = (state.clone(), weak.clone());
    ts.on_reset_zoom(move || {
        if let Ok(mut s) = st.lock() { s.tables.zoom_pct = 100; save_view_pos(&mut s); }
        refresh(&st, &w);
    });
    let (st, w) = (state.clone(), weak.clone());
    ts.on_jump_home(move || {
        if let Ok(mut s) = st.lock() { (s.tables.scroll_row, s.tables.scroll_col) = (0, 0); select_single_cell(&mut s, 0, 0, false, true); }
        refresh(&st, &w);
    });
    let (st, w) = (state.clone(), weak.clone());
    ts.on_jump_end(move || {
        if let Ok(mut s) = st.lock() {
            let max_r = s.store.list_sheets(Some(&s.tables.active_workbook_id))
                .into_iter().find(|sh| sh.id == s.tables.active_sheet_id).map(|sh| sh.max_used_row()).unwrap_or(0);
            let col = s.tables.active_col;
            s.tables.scroll_row = max_r.saturating_sub(VIEWPORT_VISIBLE_ROWS as u32 / 2);
            select_single_cell(&mut s, max_r, col, false, true);
        }
        refresh(&st, &w);
    });
    let (st, w) = (state.clone(), weak.clone());
    ts.on_move_cursor(move |dr, dc, extend| {
        if let Ok(mut s) = st.lock() {
            if extend {
                s.tables.range_end_row = (s.tables.range_end_row as i64 + dr as i64).clamp(0, (MAX_TABLE_ROWS - 1) as i64) as u32;
                s.tables.range_end_col = (s.tables.range_end_col as i64 + dc as i64).clamp(0, (MAX_TABLE_COLS - 1) as i64) as u16;
                s.tables.ensure_cursor_visible();
                save_view_pos(&mut s);
            } else {
                let nr = (s.tables.active_row as i64 + dr as i64).clamp(0, (MAX_TABLE_ROWS - 1) as i64) as u32;
                let nc = (s.tables.active_col as i64 + dc as i64).clamp(0, (MAX_TABLE_COLS - 1) as i64) as u16;
                select_single_cell(&mut s, nr, nc, true, true);
            }
        }
        refresh(&st, &w);
    });
    let (st, w) = (state.clone(), weak.clone());
    ts.on_copy_selection(move || {
        if let Ok(mut s) = st.lock() { copy_selection_to_clipboard(&mut s); s.set_toast("Ячейки скопированы в буфер обмена", None); }
        refresh(&st, &w);
    });
    let (st, w) = (state.clone(), weak.clone());
    ts.on_cut_selection(move || {
        if let Ok(mut s) = st.lock() { copy_selection_to_clipboard(&mut s); clear_selected_cells(&mut s); s.set_toast("Ячейки вырезаны в буфер обмена", None); }
        refresh(&st, &w);
    });
    let (st, w) = (state.clone(), weak.clone());
    ts.on_paste_selection(move |values_only| {
        if let Ok(mut s) = st.lock() {
            let payload = read_table_clipboard_payload();
            let is_internal = payload.text.is_some()
                && s.tables.last_copied_tsv.as_deref() == payload.text.as_deref();
            let grid = if !is_internal && payload.is_spreadsheet_source {
                payload.html.as_deref().and_then(parse_clipboard_html_table).unwrap_or_else(|| {
                    payload.text.as_deref().map(|t| parse_clipboard_table_grid(t, true)).unwrap_or_default()
                })
            } else {
                payload.text.as_deref().map(|t| parse_clipboard_table_grid(t, is_internal)).unwrap_or_default()
            };
            if !grid.is_empty() {
                let (r1, c1, r2, c2) = s.tables.selection_bounds();
                let selected_coords = s.tables.selected_cells_vec();
                let is_single = grid.len() == 1 && grid[0].len() == 1;
                mutate_active_sheet(&mut s, true, |sh| {
                    let apply_val = |sh: &mut voicenote_core::Sheet, r: u32, c: u16, val: &str| {
                        let mut cell = sh.get_cell(r, c).cloned().unwrap_or_default();
                        cell.raw = if values_only && val.starts_with('=') { val.trim_start_matches('=').to_string() } else { val.to_string() };
                        cell.cached_value = None; cell.cached_num = None; cell.is_cached_excel_formula = false;
                        sh.set_cell(r, c, cell);
                    };
                    if is_single {
                        let val = &grid[0][0];
                        for (r, c) in selected_coords { apply_val(sh, r, c, val); }
                    } else {
                        let (gh, gw) = (grid.len() as u32, grid.iter().map(Vec::len).max().unwrap_or(1) as u16);
                        let (sel_h, sel_w) = (r2 - r1 + 1, c2 - c1 + 1);
                        let (tile_rows, tile_cols) = (if sel_h > gh && sel_h % gh == 0 { sel_h } else { gh }, if sel_w > gw && sel_w % gw == 0 { sel_w } else { gw });
                        for dr in 0..tile_rows {
                            let src_row = &grid[(dr % gh) as usize];
                            for dc in 0..tile_cols {
                                if let Some(val) = src_row.get((dc % gw) as usize) { apply_val(sh, r1 + dr, c1 + dc, val); }
                            }
                        }
                    }
                });
                { let app = &mut *s; app.tables.sync_formula_draft(app.store.as_ref()); }
            }
        }
        refresh(&st, &w);
    });
    let (st, w) = (state.clone(), weak.clone());
    ts.on_fill_down_selection(move || { if let Ok(mut s) = st.lock() { fill_down_active(&mut s); } refresh(&st, &w); });
    let (st, w) = (state.clone(), weak.clone());
    ts.on_clear_selection(move || { if let Ok(mut s) = st.lock() { clear_selected_cells(&mut s); } refresh(&st, &w); });
    let (st, w) = (state.clone(), weak.clone());
    ts.on_insert_today_date(move || {
        if let Ok(mut s) = st.lock() {
            crate::table_controller::smart_insert_or_append_today_date(&mut s, "");
        }
        refresh(&st, &w);
    });
    let (st, w) = (state.clone(), weak.clone());
    ts.on_insert_or_append_date(move |live_draft| {
        if let Ok(mut s) = st.lock() {
            crate::table_controller::smart_insert_or_append_today_date(&mut s, live_draft.as_str());
        }
        refresh(&st, &w);
    });
    let w = weak.clone();
    ts.on_toggle_voice_dictation(move || { if let Some(ui) = w.upgrade() { ui.invoke_toggle_table_voice_dictation(); } });
}
