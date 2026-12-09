use crate::controller::refresh;
use crate::state::AppState;
use crate::table_controller::{commit_cell_value, mutate_active_sheet};
use crate::table_presenter::{compute_visible_cols, compute_visible_rows, project_tables_to_global};
use crate::table_state::VIEWPORT_VISIBLE_ROWS;
use chrono::Local;
use slint::{ComponentHandle, Weak};
use std::sync::{Arc, Mutex};
use voicenote_core::{
    col_to_letters, evaluate_sheet, fill_range_from_anchor, format_cell_ref, parse_tsv_csv_grid,
    CellNumberFormat, MAX_TABLE_COLS, MAX_TABLE_ROWS,
};
use voicenote_platform::{copy_text_to_clipboard, read_text_from_clipboard};
use voicenote_ui::{MainWindow, TablesState};

/// Maps grid-relative pixel coordinates (x after the 56px row-header column, y from row 0)
/// to `(sheet_row, sheet_col, hit_active_fill_handle)`.
fn hit_test_grid_px(s: &AppState, x_px: f32, y_px: f32) -> Option<(u32, u16, bool)> {
    let sheets = s.store.list_sheets(Some(&s.tables.active_workbook_id));
    let sheet = sheets.iter().find(|x| x.id == s.tables.active_sheet_id)?;
    let vis_cols = compute_visible_cols(sheet, s.tables.scroll_col);
    let eval_map = if s.tables.col_filter_query.trim().is_empty() {
        Default::default()
    } else {
        evaluate_sheet(&sheets, &sheet.id)
    };
    let vis_rows = compute_visible_rows(
        sheet,
        &eval_map,
        s.tables.scroll_row,
        s.tables.active_col,
        &s.tables.col_filter_query,
    );
    if vis_cols.is_empty() || vis_rows.is_empty() {
        return None;
    }

    let mut cx = 0.0f32;
    let mut hit_col = *vis_cols.last()?;
    let mut col_right = 0.0f32;
    for &c in &vis_cols {
        let w = sheet.col_width_px(c) as f32;
        if x_px < cx + w {
            hit_col = c;
            col_right = cx + w;
            break;
        }
        cx += w;
        col_right = cx;
    }
    if x_px < 0.0 {
        hit_col = vis_cols[0];
        col_right = sheet.col_width_px(hit_col) as f32;
    }

    let mut cy = 0.0f32;
    let mut hit_row = vis_rows.last()?.0;
    let mut row_bottom = 0.0f32;
    for &(r, is_frozen) in &vis_rows {
        let h = if is_frozen { 30.0f32 } else { 28.0f32 };
        if y_px < cy + h {
            hit_row = r;
            row_bottom = cy + h;
            break;
        }
        cy += h;
        row_bottom = cy;
    }
    if y_px < 0.0 {
        hit_row = vis_rows[0].0;
        row_bottom = if vis_rows[0].1 { 30.0 } else { 28.0 };
    }

    let hit_handle = hit_row == s.tables.active_row
        && hit_col == s.tables.active_col
        && (col_right - x_px) <= 10.0
        && (row_bottom - y_px) <= 10.0;
    Some((hit_row, hit_col, hit_handle))
}

fn apply_cell_click(
    s: &mut AppState,
    r: u32,
    c: u16,
    shift: bool,
    ctrl: bool,
    allow_checkbox_toggle: bool,
) {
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
        if ends_op {
            s.tables.formula_draft.push_str(&cref);
        } else {
            s.tables.formula_draft.push(':');
            s.tables.formula_draft.push_str(&cref);
        }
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
            s.tables.extra_selected_cells.clear();
            (s.tables.active_row, s.tables.active_col) = (r, c);
            (s.tables.range_end_row, s.tables.range_end_col) = (r, c);
            s.tables.sync_formula_draft(s.store.as_ref());
            let root = s.platform.paths().data_root.clone();
            s.tables.record_position(&root);
            return;
        }
    }

    if ctrl {
        // Persist existing range into multi-selection set, then toggle or add (r, c)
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
    } else if shift {
        (s.tables.range_end_row, s.tables.range_end_col) = (r, c);
    } else {
        s.tables.extra_selected_cells.clear();
        (s.tables.active_row, s.tables.active_col) = (r, c);
        (s.tables.range_end_row, s.tables.range_end_col) = (r, c);
        s.tables.sync_formula_draft(s.store.as_ref());
    }
    let root = s.platform.paths().data_root.clone();
    s.tables.record_position(&root);
}

/// Binds cell clicking, left-drag range selection, Ctrl multi-selection,
/// Point-and-Click formula editing, keyboard navigation, Excel clipboard copy/paste,
/// Fill Handle down-fill, and Android accessory keys.
pub fn bind_cell_and_nav_cbs(
    ts: &TablesState<'_>,
    state: &Arc<Mutex<AppState>>,
    weak: &Weak<MainWindow>,
) {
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
                    let (ar, ac) = (s.tables.active_row, s.tables.active_col);
                    let er = if s.tables.range_end_row == ar { ar + 1 } else { s.tables.range_end_row };
                    let ec = s.tables.range_end_col;
                    mutate_active_sheet(&mut s, true, |sh| fill_range_from_anchor(sh, ar, ac, er, ec));
                    s.set_toast("Диапазон заполнен (формулы сдвинуты)", None);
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
                    s.tables.range_end_row = r;
                    s.tables.range_end_col = c;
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
            if let Some((r, c, _)) = hit_test_grid_px(&s, x_px, y_px) {
                s.tables.extra_selected_cells.clear();
                (s.tables.active_row, s.tables.active_col) = (r, c);
                (s.tables.range_end_row, s.tables.range_end_col) = (r, c);
                { let app = &mut *s; app.tables.sync_formula_draft(app.store.as_ref()); }
            }
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_double_click_cell(move |row, col| {
        if let Ok(mut s) = st.lock() {
            let (r, c) = (row.max(0) as u32, col.max(0) as u16);
            s.tables.extra_selected_cells.clear();
            (s.tables.active_row, s.tables.active_col) = (r, c);
            (s.tables.range_end_row, s.tables.range_end_col) = (r, c);
            { let app = &mut *s; app.tables.sync_formula_draft(app.store.as_ref()); }
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_toggle_checkbox_cell(move |row, col| {
        if let Ok(mut s) = st.lock() {
            apply_cell_click(&mut s, row.max(0) as u32, col.max(0) as u16, false, false, true);
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_formula_bar_changed(move |val| {
        if let Ok(mut s) = st.lock() {
            s.tables.formula_draft = val.to_string();
        }
        if let (Ok(s), Some(ui)) = (st.lock(), w.upgrade()) {
            project_tables_to_global(&s, &ui.global::<TablesState>());
        }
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
        if let Ok(mut s) = st.lock() {
            s.tables.pending_guard_value = None;
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_insert_autosum(move || {
        if let Ok(mut s) = st.lock() {
            let (r, c) = (s.tables.active_row, s.tables.active_col);
            let col_l = col_to_letters(c);
            let start_row = if r > 1 { 2 } else { 1 };
            let end_row = r.max(start_row);
            let formula = format!("=СУММ({col_l}{start_row}:{col_l}{end_row})");
            commit_cell_value(&mut s, r, c, formula, true);
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_insert_android_token(move |tok| {
        if let Ok(mut s) = st.lock() {
            match tok.as_str() {
                "tab" => {
                    s.tables.extra_selected_cells.clear();
                    s.tables.active_col = (s.tables.active_col + 1).min(MAX_TABLE_COLS - 1);
                    s.tables.range_end_col = s.tables.active_col;
                    { let app = &mut *s; app.tables.sync_formula_draft(app.store.as_ref()); }
                }
                "enter" => {
                    let (r, c, d) = (s.tables.active_row, s.tables.active_col, s.tables.formula_draft.clone());
                    commit_cell_value(&mut s, r, c, d, false);
                    s.tables.extra_selected_cells.clear();
                    s.tables.active_row = (s.tables.active_row + 1).min(MAX_TABLE_ROWS - 1);
                    s.tables.range_end_row = s.tables.active_row;
                    { let app = &mut *s; app.tables.sync_formula_draft(app.store.as_ref()); }
                }
                _ => s.tables.formula_draft.push_str(tok.as_str()),
            }
            s.tables.ensure_cursor_visible();
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_scroll_grid(move |dr, dc| {
        if let Ok(mut s) = st.lock() {
            s.tables.scroll_row = (s.tables.scroll_row as i64 + dr as i64).clamp(0, (MAX_TABLE_ROWS - 1) as i64) as u32;
            s.tables.scroll_col = (s.tables.scroll_col as i64 + dc as i64).clamp(0, (MAX_TABLE_COLS - 1) as i64) as u16;
            let root = s.platform.paths().data_root.clone();
            s.tables.record_position(&root);
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_jump_home(move || {
        if let Ok(mut s) = st.lock() {
            s.tables.extra_selected_cells.clear();
            s.tables.active_row = 0;
            s.tables.active_col = 0;
            s.tables.range_end_row = 0;
            s.tables.range_end_col = 0;
            s.tables.scroll_row = 0;
            s.tables.scroll_col = 0;
            { let app = &mut *s; app.tables.sync_formula_draft(app.store.as_ref()); }
            let root = s.platform.paths().data_root.clone();
            s.tables.record_position(&root);
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_jump_end(move || {
        if let Ok(mut s) = st.lock() {
            let max_r = s
                .store
                .list_sheets(Some(&s.tables.active_workbook_id))
                .into_iter()
                .find(|sh| sh.id == s.tables.active_sheet_id)
                .map(|sh| sh.max_used_row())
                .unwrap_or(0);
            s.tables.extra_selected_cells.clear();
            s.tables.active_row = max_r;
            s.tables.range_end_row = max_r;
            s.tables.scroll_row = max_r.saturating_sub(VIEWPORT_VISIBLE_ROWS as u32 / 2);
            { let app = &mut *s; app.tables.sync_formula_draft(app.store.as_ref()); }
            let root = s.platform.paths().data_root.clone();
            s.tables.record_position(&root);
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_move_cursor(move |dr, dc, extend| {
        if let Ok(mut s) = st.lock() {
            if extend {
                s.tables.range_end_row = (s.tables.range_end_row as i64 + dr as i64).clamp(0, (MAX_TABLE_ROWS - 1) as i64) as u32;
                s.tables.range_end_col = (s.tables.range_end_col as i64 + dc as i64).clamp(0, (MAX_TABLE_COLS - 1) as i64) as u16;
            } else {
                s.tables.extra_selected_cells.clear();
                s.tables.active_row = (s.tables.active_row as i64 + dr as i64).clamp(0, (MAX_TABLE_ROWS - 1) as i64) as u32;
                s.tables.active_col = (s.tables.active_col as i64 + dc as i64).clamp(0, (MAX_TABLE_COLS - 1) as i64) as u16;
                s.tables.range_end_row = s.tables.active_row;
                s.tables.range_end_col = s.tables.active_col;
                { let app = &mut *s; app.tables.sync_formula_draft(app.store.as_ref()); }
            }
            s.tables.ensure_cursor_visible();
            let root = s.platform.paths().data_root.clone();
            s.tables.record_position(&root);
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_copy_selection(move || {
        if let Ok(mut s) = st.lock() {
            let (r1, c1, r2, c2) = s.tables.selection_bounds();
            let sheets = s.store.list_sheets(Some(&s.tables.active_workbook_id));
            if let Some(sh) = sheets.iter().find(|x| x.id == s.tables.active_sheet_id) {
                let mut lines = Vec::new();
                for r in r1..=r2 {
                    let row_vals: Vec<String> = (c1..=c2)
                        .map(|c| sh.get_cell(r, c).map(|cell| cell.raw.clone()).unwrap_or_default())
                        .collect();
                    lines.push(row_vals.join("\t"));
                }
                let _ = copy_text_to_clipboard(&lines.join("\n"));
                s.set_toast("Ячейки скопированы в буфер обмена", None);
            }
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_paste_selection(move |values_only| {
        if let Ok(mut s) = st.lock() {
            if let Some(clip) = read_text_from_clipboard() {
                let grid = parse_tsv_csv_grid(&clip);
                let (sr, sc) = (s.tables.active_row, s.tables.active_col);
                mutate_active_sheet(&mut s, true, |sh| {
                    for (dr, row) in grid.iter().enumerate() {
                        for (dc, val) in row.iter().enumerate() {
                            let r = sr + dr as u32;
                            let c = sc + dc as u16;
                            let mut cell = sh.get_cell(r, c).cloned().unwrap_or_default();
                            cell.raw = if values_only && val.starts_with('=') {
                                val.trim_start_matches('=').to_string()
                            } else {
                                val.clone()
                            };
                            sh.set_cell(r, c, cell);
                        }
                    }
                });
                { let app = &mut *s; app.tables.sync_formula_draft(app.store.as_ref()); }
            }
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_fill_down_selection(move || {
        if let Ok(mut s) = st.lock() {
            let (ar, ac) = (s.tables.active_row, s.tables.active_col);
            let er = if s.tables.range_end_row == ar { ar + 1 } else { s.tables.range_end_row };
            let ec = s.tables.range_end_col;
            mutate_active_sheet(&mut s, true, |sh| fill_range_from_anchor(sh, ar, ac, er, ec));
            s.set_toast("Диапазон заполнен (формулы сдвинуты)", None);
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_clear_selection(move || {
        if let Ok(mut s) = st.lock() {
            let coords = s.tables.selected_cells_vec();
            mutate_active_sheet(&mut s, true, |sh| {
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
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_insert_today_date(move || {
        if let Ok(mut s) = st.lock() {
            let (r, c) = (s.tables.active_row, s.tables.active_col);
            let today = Local::now().format("%d.%m.%Y").to_string();
            commit_cell_value(&mut s, r, c, today, true);
        }
        refresh(&st, &w);
    });
}
