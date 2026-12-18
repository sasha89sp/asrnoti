use crate::controller::refresh;
use crate::state::AppState;
use crate::table_controller::mutate_active_sheet_labeled;
use crate::table_presenter::{
    compute_row_height_px, compute_visible_cols, compute_visible_rows, refresh_tables_fast,
    scaled_px,
};
use slint::{ComponentHandle, Weak};
use std::sync::{Arc, Mutex};
use voicenote_core::{clamp_table_text_scale, clamp_table_zoom, sort_sheet_rows};
use voicenote_ui::{MainWindow, TablesState};

fn hit_col_edge(s: &AppState, x_px: f32) -> i32 {
    if let Ok(cache) = s.tables.eval_cache.lock() {
        if let Some(hit) = cache.hit_col_edge(&s.tables.active_sheet_id, x_px) {
            return hit;
        }
    }
    let Some(sheet) = s.store.get_sheet(&s.tables.active_sheet_id) else { return -1 };
    let zoom = clamp_table_zoom(i32::from(s.tables.zoom_pct));
    let mut cx = 0.0f32;
    for c in compute_visible_cols(&sheet, s.tables.scroll_col) {
        cx += scaled_px(sheet.col_width_px(c) as f32, zoom) as f32;
        if (x_px - cx).abs() <= 6.0 {
            return i32::from(c);
        }
    }
    -1
}

fn hit_col_body(s: &AppState, x_px: f32) -> Option<u16> {
    if let Ok(cache) = s.tables.eval_cache.lock() {
        if let Some(hit) = cache.hit_col_body(&s.tables.active_sheet_id, x_px) {
            return hit;
        }
    }
    let sheet = s.store.get_sheet(&s.tables.active_sheet_id)?;
    let zoom = clamp_table_zoom(i32::from(s.tables.zoom_pct));
    let mut cx = 0.0f32;
    for c in compute_visible_cols(&sheet, s.tables.scroll_col) {
        cx += scaled_px(sheet.col_width_px(c) as f32, zoom) as f32;
        if x_px < cx {
            return Some(c);
        }
    }
    None
}

fn hit_row_edge(s: &AppState, y_px: f32) -> i32 {
    if let Ok(cache) = s.tables.eval_cache.lock() {
        if let Some(hit) = cache.hit_row_edge(&s.tables.active_sheet_id, y_px) {
            return hit;
        }
    }
    let Some(sheet) = s.store.get_sheet(&s.tables.active_sheet_id) else { return -1 };
    let zoom = clamp_table_zoom(i32::from(s.tables.zoom_pct));
    let ts = clamp_table_text_scale(i32::from(s.tables.text_scale_pct));
    let def_fs = s.config.display.tables_font_size;
    let vis_cols = compute_visible_cols(&sheet, s.tables.scroll_col);
    let eval_map = s
        .tables
        .eval_cache
        .lock()
        .ok()
        .map(|mut c| c.get_or_eval(s.store.as_ref(), &s.tables.active_workbook_id, &sheet, s.config.engines.table_formula))
        .unwrap_or_default();
    let vis_rows = compute_visible_rows(&sheet, &eval_map, s.tables.scroll_row, s.tables.active_col, &s.tables.col_filter_query);
    let mut cy = 0.0f32;
    for &(r, is_frozen) in &vis_rows {
        cy += compute_row_height_px(&sheet, r, is_frozen, &vis_cols, &eval_map, zoom, ts, def_fs) as f32;
        if (y_px - cy).abs() <= 5.0 {
            return r as i32;
        }
    }
    -1
}

fn hit_row_body(s: &AppState, y_px: f32) -> Option<(u32, bool)> {
    if let Ok(cache) = s.tables.eval_cache.lock() {
        if let Some(hit) = cache.hit_row_body(&s.tables.active_sheet_id, y_px) {
            return hit;
        }
    }
    let sheet = s.store.get_sheet(&s.tables.active_sheet_id)?;
    let zoom = clamp_table_zoom(i32::from(s.tables.zoom_pct));
    let ts = clamp_table_text_scale(i32::from(s.tables.text_scale_pct));
    let def_fs = s.config.display.tables_font_size;
    let vis_cols = compute_visible_cols(&sheet, s.tables.scroll_col);
    let eval_map = s
        .tables
        .eval_cache
        .lock()
        .ok()
        .map(|mut c| c.get_or_eval(s.store.as_ref(), &s.tables.active_workbook_id, &sheet, s.config.engines.table_formula))
        .unwrap_or_default();
    let vis_rows = compute_visible_rows(&sheet, &eval_map, s.tables.scroll_row, s.tables.active_col, &s.tables.col_filter_query);
    let mut cy = 0.0f32;
    for &(r, is_frozen) in &vis_rows {
        cy += compute_row_height_px(&sheet, r, is_frozen, &vis_cols, &eval_map, zoom, ts, def_fs) as f32;
        if y_px < cy {
            let has_att = sheet.row_attachments.get(&r).map(|v| !v.is_empty()).unwrap_or(false);
            return Some((r, has_att));
        }
    }
    None
}

/// Binds O(1) hit-test and zero-SQLite drag-to-resize for columns and rows (persists on release),
/// header click-to-sort, row-header click (attachments / context bar), and row height auto-fit.
pub fn bind_table_resize_cbs(
    ts: &TablesState<'_>,
    state: &Arc<Mutex<AppState>>,
    weak: &Weak<MainWindow>,
) {
    let st = state.clone();
    ts.on_hit_col_resize_edge(move |x_px| {
        st.lock().map(|s| hit_col_edge(&s, x_px)).unwrap_or(-1)
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_click_col_header(move |x_px| {
        if let Ok(mut s) = st.lock() {
            if let Some(c) = hit_col_body(&s, x_px) {
                let asc = s.tables.sort_state != Some((c, true));
                if let Some(sh) = s.store.get_sheet(&s.tables.active_sheet_id) {
                    let eval = s
                        .tables
                        .eval_cache
                        .lock()
                        .ok()
                        .map(|mut cache| cache.get_or_eval(s.store.as_ref(), &s.tables.active_workbook_id, &sh, s.config.engines.table_formula))
                        .unwrap_or_default();
                    mutate_active_sheet_labeled(&mut s, true, "Сортировка", |sheet| sort_sheet_rows(sheet, c, asc, &eval));
                    s.tables.sort_state = Some((c, asc));
                }
            }
        }
        refresh_tables_fast(&st, &w);
    });

    let st = state.clone();
    ts.on_begin_col_resize(move |col| {
        if let Ok(mut s) = st.lock() {
            let c = col.max(0) as u16;
            if let Some(sh) = s.store.get_sheet(&s.tables.active_sheet_id) {
                s.tables.resizing_col_start = Some((c, sh.col_width_px(c)));
                s.tables.pre_resize_sheet = Some(sh.clone());
                if let Ok(mut cache) = s.tables.eval_cache.lock() {
                    cache.drag_preview_sheet = Some(sh);
                }
            }
        }
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_drag_col_resize(move |col, delta_px| {
        let mut changed = false;
        if let Ok(s) = st.lock() {
            let c = col.max(0) as u16;
            let zoom = f32::from(clamp_table_zoom(i32::from(s.tables.zoom_pct)));
            let base_w = s.tables.resizing_col_start.filter(|(rc, _)| *rc == c).map(|(_, w0)| w0).unwrap_or(116);
            let next_w = (f32::from(base_w) + delta_px * 100.0 / zoom).round().clamp(48.0, 600.0) as u16;
            if let Ok(mut cache) = s.tables.eval_cache.lock() {
                if let Some(sh) = cache.drag_preview_sheet.as_mut() {
                    if sh.col_width_px(c) != next_w {
                        sh.col_widths.insert(c, next_w);
                        changed = true;
                    }
                }
            }
        }
        if changed {
            refresh_tables_fast(&st, &w);
        }
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_end_col_resize(move || {
        let mut committed = false;
        if let Ok(mut s) = st.lock() {
            s.tables.resizing_col_start = None;
            let preview = s.tables.eval_cache.lock().ok().and_then(|mut c| c.drag_preview_sheet.take());
            if let (Some(before), Some(after)) = (s.tables.pre_resize_sheet.take(), preview) {
                if before.col_widths != after.col_widths {
                    let widths = after.col_widths;
                    committed = mutate_active_sheet_labeled(&mut s, true, "Ширина столбца", |sh| {
                        sh.col_widths = widths;
                    });
                }
            }
        }
        if committed { refresh(&st, &w); } else { refresh_tables_fast(&st, &w); }
    });

    let st = state.clone();
    ts.on_hit_row_resize_edge(move |y_px| {
        st.lock().map(|s| hit_row_edge(&s, y_px)).unwrap_or(-1)
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_click_row_header(move |x_px, y_px| {
        let (mut open_att_row, mut toggle_ctx_row) = (None::<i32>, None::<i32>);
        if let Ok(mut s) = st.lock() {
            let hdr_w = scaled_px(56.0, s.tables.zoom_pct) as f32;
            if let Some((r, has_att)) = hit_row_body(&s, y_px) {
                s.tables.active_row = r;
                s.tables.range_end_row = r;
                s.tables.extra_selected_cells.clear();
                { let app = &mut *s; app.tables.sync_formula_draft(app.store.as_ref()); }
                if has_att && x_px >= (hdr_w - 22.0) { open_att_row = Some(r as i32); } else { toggle_ctx_row = Some(r as i32); }
            }
        }
        refresh_tables_fast(&st, &w);
        if let Some(ui) = w.upgrade() {
            let ts_g = ui.global::<TablesState>();
            if let Some(r) = open_att_row {
                ts_g.invoke_open_row_attachments(r);
            } else if let Some(r) = toggle_ctx_row {
                let cur = ts_g.get_context_row();
                ts_g.set_context_row(if cur == r { -1 } else { r });
            }
        }
    });

    let st = state.clone();
    ts.on_begin_row_resize(move |row| {
        if let Ok(mut s) = st.lock() {
            let r = row.max(0) as u32;
            if let Some(sh) = s.store.get_sheet(&s.tables.active_sheet_id) {
                let vis_cols = compute_visible_cols(&sh, s.tables.scroll_col);
                let ts_pct = clamp_table_text_scale(i32::from(s.tables.text_scale_pct));
                let def_fs = s.config.display.tables_font_size;
                let eval_map = s
                    .tables
                    .eval_cache
                    .lock()
                    .ok()
                    .map(|mut cache| cache.get_or_eval(s.store.as_ref(), &s.tables.active_workbook_id, &sh, s.config.engines.table_formula))
                    .unwrap_or_default();
                let is_frozen = sh.frozen_rows > 0 && r == 0;
                let cur_h = compute_row_height_px(&sh, r, is_frozen, &vis_cols, &eval_map, 100, ts_pct, def_fs) as u16;
                s.tables.resizing_row_start = Some((r, cur_h));
                s.tables.pre_resize_sheet = Some(sh.clone());
                if let Ok(mut cache) = s.tables.eval_cache.lock() {
                    cache.drag_preview_sheet = Some(sh);
                }
            }
        }
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_drag_row_resize(move |row, delta_px| {
        let mut changed = false;
        if let Ok(s) = st.lock() {
            let r = row.max(0) as u32;
            let zoom = f32::from(clamp_table_zoom(i32::from(s.tables.zoom_pct)));
            let base_h = s.tables.resizing_row_start.filter(|(rr, _)| *rr == r).map(|(_, h0)| h0).unwrap_or(28);
            let next_h = (f32::from(base_h) + delta_px * 100.0 / zoom).round().clamp(20.0, 360.0) as u16;
            if let Ok(mut cache) = s.tables.eval_cache.lock() {
                if let Some(sh) = cache.drag_preview_sheet.as_mut() {
                    if sh.row_heights.get(&r).copied() != Some(next_h) {
                        sh.row_heights.insert(r, next_h);
                        changed = true;
                    }
                }
            }
        }
        if changed {
            refresh_tables_fast(&st, &w);
        }
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_end_row_resize(move || {
        let mut committed = false;
        if let Ok(mut s) = st.lock() {
            s.tables.resizing_row_start = None;
            let preview = s.tables.eval_cache.lock().ok().and_then(|mut c| c.drag_preview_sheet.take());
            if let (Some(before), Some(after)) = (s.tables.pre_resize_sheet.take(), preview) {
                if before.row_heights != after.row_heights {
                    let heights = after.row_heights;
                    committed = mutate_active_sheet_labeled(&mut s, true, "Высота строки", |sh| {
                        sh.row_heights = heights;
                    });
                }
            }
        }
        if committed { refresh(&st, &w); } else { refresh_tables_fast(&st, &w); }
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_autofit_row(move |row| {
        if let Ok(mut s) = st.lock() {
            let r = row.max(0) as u32;
            mutate_active_sheet_labeled(&mut s, true, "Автовысота строки", |sh| {
                sh.row_heights.remove(&r);
            });
        }
        refresh_tables_fast(&st, &w);
    });
}
