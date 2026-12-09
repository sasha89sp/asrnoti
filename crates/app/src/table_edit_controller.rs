use crate::controller::refresh;
use crate::state::AppState;
use crate::table_controller::{commit_cell_value, mutate_active_sheet};
use crate::table_presenter::project_tables_to_global;
use crate::table_state::VIEWPORT_VISIBLE_ROWS;
use chrono::Local;
use slint::{ComponentHandle, Weak};
use std::sync::{Arc, Mutex};
use voicenote_core::{
    col_to_letters, fill_range_from_anchor, format_cell_ref, parse_tsv_csv_grid, CellNumberFormat,
    MAX_TABLE_COLS, MAX_TABLE_ROWS,
};
use voicenote_platform::{copy_text_to_clipboard, read_text_from_clipboard};
use voicenote_ui::{MainWindow, TablesState};

/// Binds cell clicking, Point-and-Click formula editing, keyboard navigation,
/// Excel clipboard copy/paste, Fill Handle down-fill, and Android accessory keys.
pub fn bind_cell_and_nav_cbs(
    ts: &TablesState<'_>,
    state: &Arc<Mutex<AppState>>,
    weak: &Weak<MainWindow>,
) {
    let (st, w) = (state.clone(), weak.clone());
    ts.on_click_cell(move |row, col, shift, _ctrl| {
        if let Ok(mut s) = st.lock() {
            let r = row.max(0) as u32;
            let c = col.max(0) as u16;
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
            } else {
                if let Some(paint_style) = s.tables.format_painter_style.take() {
                    mutate_active_sheet(&mut s, true, |sh| {
                        let mut cell = sh.get_cell(r, c).cloned().unwrap_or_default();
                        cell.style = paint_style;
                        sh.set_cell(r, c, cell);
                    });
                }
                if shift {
                    s.tables.range_end_row = r;
                    s.tables.range_end_col = c;
                } else {
                    s.tables.active_row = r;
                    s.tables.active_col = c;
                    s.tables.range_end_row = r;
                    s.tables.range_end_col = c;
                    { let app = &mut *s; app.tables.sync_formula_draft(app.store.as_ref()); }
                }
                let root = s.platform.paths().data_root.clone();
                s.tables.record_position(&root);
            }
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_double_click_cell(move |row, col| {
        if let Ok(mut s) = st.lock() {
            s.tables.active_row = row.max(0) as u32;
            s.tables.active_col = col.max(0) as u16;
            s.tables.range_end_row = s.tables.active_row;
            s.tables.range_end_col = s.tables.active_col;
            { let app = &mut *s; app.tables.sync_formula_draft(app.store.as_ref()); }
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_toggle_checkbox_cell(move |row, col| {
        if let Ok(mut s) = st.lock() {
            let r = row.max(0) as u32;
            let c = col.max(0) as u16;
            mutate_active_sheet(&mut s, true, |sh| {
                let mut cell = sh.get_cell(r, c).cloned().unwrap_or_default();
                let is_on = matches!(
                    cell.raw.trim().to_lowercase().as_str(),
                    "true" | "1" | "да" | "☑"
                );
                cell.raw = if is_on { "false" } else { "true" }.into();
                cell.style.format = CellNumberFormat::Checkbox;
                sh.set_cell(r, c, cell);
            });
            s.tables.active_row = r;
            s.tables.active_col = c;
            { let app = &mut *s; app.tables.sync_formula_draft(app.store.as_ref()); }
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
                    s.tables.active_col = (s.tables.active_col + 1).min(MAX_TABLE_COLS - 1);
                    s.tables.range_end_col = s.tables.active_col;
                    { let app = &mut *s; app.tables.sync_formula_draft(app.store.as_ref()); }
                }
                "enter" => {
                    let (r, c, d) = (
                        s.tables.active_row,
                        s.tables.active_col,
                        s.tables.formula_draft.clone(),
                    );
                    commit_cell_value(&mut s, r, c, d, false);
                    s.tables.active_row = (s.tables.active_row + 1).min(MAX_TABLE_ROWS - 1);
                    s.tables.range_end_row = s.tables.active_row;
                    { let app = &mut *s; app.tables.sync_formula_draft(app.store.as_ref()); }
                }
                _ => {
                    s.tables.formula_draft.push_str(tok.as_str());
                }
            }
            s.tables.ensure_cursor_visible();
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_scroll_grid(move |dr, dc| {
        if let Ok(mut s) = st.lock() {
            s.tables.scroll_row =
                (s.tables.scroll_row as i64 + dr as i64).clamp(0, (MAX_TABLE_ROWS - 1) as i64) as u32;
            s.tables.scroll_col =
                (s.tables.scroll_col as i64 + dc as i64).clamp(0, (MAX_TABLE_COLS - 1) as i64) as u16;
            let root = s.platform.paths().data_root.clone();
            s.tables.record_position(&root);
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_jump_home(move || {
        if let Ok(mut s) = st.lock() {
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
                s.tables.range_end_row = (s.tables.range_end_row as i64 + dr as i64)
                    .clamp(0, (MAX_TABLE_ROWS - 1) as i64) as u32;
                s.tables.range_end_col = (s.tables.range_end_col as i64 + dc as i64)
                    .clamp(0, (MAX_TABLE_COLS - 1) as i64) as u16;
            } else {
                s.tables.active_row = (s.tables.active_row as i64 + dr as i64)
                    .clamp(0, (MAX_TABLE_ROWS - 1) as i64) as u32;
                s.tables.active_col = (s.tables.active_col as i64 + dc as i64)
                    .clamp(0, (MAX_TABLE_COLS - 1) as i64) as u16;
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
            let er = if s.tables.range_end_row == ar {
                ar + 1
            } else {
                s.tables.range_end_row
            };
            let ec = s.tables.range_end_col;
            mutate_active_sheet(&mut s, true, |sh| fill_range_from_anchor(sh, ar, ac, er, ec));
            s.set_toast("Диапазон заполнен (формулы сдвинуты)", None);
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_clear_selection(move || {
        if let Ok(mut s) = st.lock() {
            let (r1, c1, r2, c2) = s.tables.selection_bounds();
            mutate_active_sheet(&mut s, true, |sh| {
                for r in r1..=r2 {
                    for c in c1..=c2 {
                        if let Some(mut cell) = sh.get_cell(r, c).cloned() {
                            cell.raw.clear();
                            cell.cached_value = None;
                            cell.cached_num = None;
                            sh.set_cell(r, c, cell);
                        }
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
