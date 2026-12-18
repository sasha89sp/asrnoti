use crate::controller::refresh;
use crate::state::AppState;
use crate::table_controller::{commit_cell_value, mutate_active_sheet};
use chrono::Local;
use slint::{ComponentHandle, Weak};
use std::sync::{Arc, Mutex};
use voicenote_core::{
    col_to_letters, delete_col, delete_row, find_matches_in_sheet, format_cell_ref, insert_col,
    insert_rows_bulk, normalize_ru_date_text, sort_sheet_rows, toggle_merge_range, CellAlign,
    CellBorderStyle, CellNumberFormat, SheetSnapshot, MAX_TABLE_COLS,
};
use voicenote_ui::{MainWindow, TablesState};

fn apply_sheet_undo_redo(s: &mut AppState, is_undo: bool) {
    let wb_id = s.tables.active_workbook_id.clone();
    let sh_id = s.tables.active_sheet_id.clone();
    crate::history_sync::ensure_sheet_undo_loaded(s, &sh_id);
    if let Some(mut sh) = s.store.get_sheet(&sh_id) {
        let cur = SheetSnapshot::from_sheet(&sh);
        let stack = s.tables.undo_stacks.entry(sh_id.clone()).or_default();
        let snap = if is_undo { stack.undo(cur) } else { stack.redo(cur) };
        if let Some(target) = snap {
            target.apply_to(&mut sh);
            sh.rev += 1;
            let wb_title = s.store.list_workbooks().into_iter().find(|x| x.id == wb_id).map(|x| x.title).unwrap_or_default();
            let _ = s.store.upsert_sheet(sh, &wb_title, false);
            crate::history_sync::persist_sheet_undo(s, &sh_id);
            s.tables.sync_formula_draft(s.store.as_ref());
            s.mark_note_mutated_deferred();
        }
    }
}

/// Binds per-sheet Undo/Redo, full cell formatting, color palette, merge,
/// column sizing, row/col operations, atomic bulk row insert, sort/filter,
/// in-sheet Find & Replace, and column autocomplete.
pub fn bind_format_and_ops_cbs(
    ts: &TablesState<'_>,
    state: &Arc<Mutex<AppState>>,
    weak: &Weak<MainWindow>,
) {
    let (st, w) = (state.clone(), weak.clone());
    ts.on_undo(move || {
        if let Ok(mut s) = st.lock() { apply_sheet_undo_redo(&mut s, true); }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_redo(move || {
        if let Ok(mut s) = st.lock() { apply_sheet_undo_redo(&mut s, false); }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_toggle_style(move |kind| {
        if let Ok(mut s) = st.lock() {
            let coords = s.tables.selected_cells_vec();
            let (ar, ac) = (s.tables.active_row, s.tables.active_col);
            let k = kind.to_string();
            mutate_active_sheet(&mut s, true, |sh| {
                let cur = sh.get_cell(ar, ac).map(|x| x.style.clone()).unwrap_or_default();
                for (r, c) in coords {
                    let mut cell = sh.get_cell(r, c).cloned().unwrap_or_default();
                    match k.as_str() {
                        "bold" => cell.style.bold = !cur.bold,
                        "italic" => cell.style.italic = !cur.italic,
                        "underline" => cell.style.underline = !cur.underline,
                        "strike" => cell.style.strike = !cur.strike,
                        "wrap" => cell.style.wrap = !cur.wrap,
                        _ => {}
                    }
                    sh.set_cell(r, c, cell);
                }
            });
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_adjust_font_size(move |delta| {
        if let Ok(mut s) = st.lock() {
            let coords = s.tables.selected_cells_vec();
            let def_sz = s.config.display.tables_font_size.max(6);
            mutate_active_sheet(&mut s, true, |sh| {
                for (r, c) in coords {
                    let mut cell = sh.get_cell(r, c).cloned().unwrap_or_default();
                    let base = if cell.style.font_size == 0 { def_sz } else { cell.style.font_size };
                    cell.style.font_size = (base as i32 + delta).clamp(6, 48) as u8;
                    sh.set_cell(r, c, cell);
                }
            });
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_set_align(move |a| {
        if let Ok(mut s) = st.lock() {
            let coords = s.tables.selected_cells_vec();
            let align = CellAlign::from_str(a.as_str());
            mutate_active_sheet(&mut s, true, |sh| {
                for (r, c) in coords {
                    let mut cell = sh.get_cell(r, c).cloned().unwrap_or_default();
                    cell.style.align = align;
                    sh.set_cell(r, c, cell);
                }
            });
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_set_number_format(move |fmt_s| {
        if let Ok(mut s) = st.lock() {
            let coords = s.tables.selected_cells_vec();
            let (ar, ac) = (s.tables.active_row, s.tables.active_col);
            let fmt = CellNumberFormat::from_str(fmt_s.as_str());
            let today = Local::now().format("%d.%m.%Y").to_string();
            mutate_active_sheet(&mut s, true, |sh| {
                let active_fmt = sh
                    .get_cell(ar, ac)
                    .map(|x| x.style.format)
                    .unwrap_or(CellNumberFormat::Plain);
                let active_empty = sh
                    .get_cell(ar, ac)
                    .map(|x| x.raw.trim().is_empty())
                    .unwrap_or(true);
                let target_fmt = if active_fmt == fmt && !(fmt == CellNumberFormat::DateRu && active_empty) {
                    CellNumberFormat::Plain
                } else {
                    fmt
                };
                for (r, c) in coords {
                    let mut cell = sh.get_cell(r, c).cloned().unwrap_or_default();
                    cell.style.format = target_fmt;
                    if target_fmt == CellNumberFormat::DateRu {
                        if cell.raw.trim().is_empty() {
                            cell.raw = today.clone();
                        } else if let Some(norm) = normalize_ru_date_text(&cell.raw) {
                            cell.raw = norm;
                        }
                    } else if target_fmt == CellNumberFormat::Checkbox && cell.raw.trim().is_empty() {
                        cell.raw = "false".into();
                    }
                    sh.set_cell(r, c, cell);
                }
            });
            { let app = &mut *s; app.tables.sync_formula_draft(app.store.as_ref()); }
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_set_border_style(move |b_s| {
        if let Ok(mut s) = st.lock() {
            let coords = s.tables.selected_cells_vec();
            let border = CellBorderStyle::from_str(b_s.as_str());
            mutate_active_sheet(&mut s, true, |sh| {
                for (r, c) in coords {
                    let mut cell = sh.get_cell(r, c).cloned().unwrap_or_default();
                    cell.style.border = border;
                    sh.set_cell(r, c, cell);
                }
            });
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_apply_color(move |target, hex| {
        if let Ok(mut s) = st.lock() {
            let coords = s.tables.selected_cells_vec();
            let raw_h = hex.trim();
            let h = if raw_h.is_empty() {
                String::new()
            } else if raw_h.starts_with('#') {
                raw_h.to_uppercase()
            } else {
                format!("#{}", raw_h.to_uppercase())
            };
            let opt = if h.is_empty() { None } else { Some(h.clone()) };
            let is_bg = target.as_str() == "bg";
            mutate_active_sheet(&mut s, true, |sh| {
                for (r, c) in coords {
                    let mut cell = sh.get_cell(r, c).cloned().unwrap_or_default();
                    if is_bg { cell.style.bg_hex = opt.clone(); } else { cell.style.fg_hex = opt.clone(); }
                    sh.set_cell(r, c, cell);
                }
            });
            if !h.is_empty() {
                let root = s.platform.paths().data_root.clone();
                s.tables.push_recent_color(&h, &root);
            }
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_toggle_format_painter(move || {
        if let Ok(mut s) = st.lock() {
            if s.tables.format_painter_style.is_some() {
                s.tables.format_painter_style = None;
            } else {
                let (r, c) = (s.tables.active_row, s.tables.active_col);
                let style = s
                    .store
                    .get_sheet(&s.tables.active_sheet_id)
                    .and_then(|x| x.get_cell(r, c).map(|cell| cell.style.clone()))
                    .unwrap_or_default();
                s.tables.format_painter_style = Some(style);
                s.set_toast("Формат скопирован — кликните по целевой ячейке", None);
            }
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_clear_formatting(move || {
        if let Ok(mut s) = st.lock() {
            let coords = s.tables.selected_cells_vec();
            mutate_active_sheet(&mut s, true, |sh| {
                for (r, c) in coords {
                    if let Some(mut cell) = sh.get_cell(r, c).cloned() {
                        cell.style = Default::default();
                        sh.set_cell(r, c, cell);
                    }
                }
            });
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_toggle_merge_selection(move || {
        if let Ok(mut s) = st.lock() {
            let (r1, c1, r2, c2) = s.tables.selection_bounds();
            mutate_active_sheet(&mut s, true, |sh| toggle_merge_range(sh, r1, c1, r2, c2));
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_resize_col(move |col, delta| {
        if let Ok(mut s) = st.lock() {
            let c = col.max(0) as u16;
            mutate_active_sheet(&mut s, true, |sh| {
                let cur = sh.col_width_px(c) as i32;
                let next = (cur + delta).clamp(48, 600);
                sh.col_widths.insert(c, next as u16);
            });
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_autofit_col(move |col| {
        if let Ok(mut s) = st.lock() {
            let c = col.max(0) as u16;
            mutate_active_sheet(&mut s, true, |sh| {
                let max_len = sh
                    .cells
                    .values()
                    .filter_map(|row| row.get(&c))
                    .map(|cell| cell.raw.lines().map(|l| l.chars().count()).max().unwrap_or(0))
                    .max()
                    .unwrap_or(8);
                sh.col_widths.insert(c, ((max_len * 8 + 26) as u16).clamp(72, 520));
            });
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_toggle_freeze_header(move || {
        if let Ok(mut s) = st.lock() {
            mutate_active_sheet(&mut s, true, |sh| {
                sh.frozen_rows = if sh.frozen_rows > 0 { 0 } else { 1 };
            });
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_toggle_freeze_col_a(move || {
        if let Ok(mut s) = st.lock() {
            mutate_active_sheet(&mut s, true, |sh| {
                sh.frozen_cols = if sh.frozen_cols > 0 { 0 } else { 1 };
            });
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_toggle_formula_protection(move || {
        if let Ok(mut s) = st.lock() {
            s.tables.formula_protection = !s.tables.formula_protection;
            let root = s.platform.paths().data_root.clone();
            s.tables.record_position(&root);
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_hide_row(move |r| {
        if let Ok(mut s) = st.lock() {
            mutate_active_sheet(&mut s, true, |sh| { sh.hidden_rows.insert(r.max(0) as u32); });
        }
        refresh(&st, &w);
    });
    let (st, w) = (state.clone(), weak.clone());
    ts.on_hide_col(move |c| {
        if let Ok(mut s) = st.lock() {
            mutate_active_sheet(&mut s, true, |sh| { sh.hidden_cols.insert(c.max(0) as u16); });
        }
        refresh(&st, &w);
    });
    let (st, w) = (state.clone(), weak.clone());
    ts.on_unhide_all(move || {
        if let Ok(mut s) = st.lock() {
            mutate_active_sheet(&mut s, true, |sh| {
                sh.hidden_rows.clear();
                sh.hidden_cols.clear();
            });
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_insert_row_above(move || {
        if let Ok(mut s) = st.lock() {
            let r = s.tables.active_row;
            mutate_active_sheet(&mut s, true, |sh| insert_rows_bulk(sh, r, 1));
        }
        refresh(&st, &w);
    });
    let (st, w) = (state.clone(), weak.clone());
    ts.on_insert_row_below(move || {
        if let Ok(mut s) = st.lock() {
            let r = s.tables.active_row + 1;
            mutate_active_sheet(&mut s, true, |sh| insert_rows_bulk(sh, r, 1));
        }
        refresh(&st, &w);
    });
    let (st, w) = (state.clone(), weak.clone());
    ts.on_delete_active_row(move || {
        if let Ok(mut s) = st.lock() {
            let r = s.tables.active_row;
            mutate_active_sheet(&mut s, true, |sh| delete_row(sh, r));
            { let app = &mut *s; app.tables.sync_formula_draft(app.store.as_ref()); }
        }
        refresh(&st, &w);
    });
    let (st, w) = (state.clone(), weak.clone());
    ts.on_insert_col_after(move || {
        if let Ok(mut s) = st.lock() {
            let c = (s.tables.active_col + 1).min(MAX_TABLE_COLS - 1);
            let mut total_cols = 0u16;
            mutate_active_sheet(&mut s, true, |sh| {
                insert_col(sh, c);
                total_cols = sh.col_count;
            });
            s.tables.extra_selected_cells.clear();
            s.tables.active_col = c;
            s.tables.range_end_col = c;
            s.tables.ensure_cursor_visible();
            { let app = &mut *s; app.tables.sync_formula_draft(app.store.as_ref()); }
            s.set_toast(format!("Добавлен столбец {} (всего {})", col_to_letters(c), total_cols), None);
        }
        refresh(&st, &w);
    });
    let (st, w) = (state.clone(), weak.clone());
    ts.on_delete_active_col(move || {
        if let Ok(mut s) = st.lock() {
            let c = s.tables.active_col;
            let mut total_cols = 1u16;
            mutate_active_sheet(&mut s, true, |sh| {
                delete_col(sh, c);
                total_cols = sh.col_count;
            });
            s.tables.extra_selected_cells.clear();
            s.tables.active_col = s.tables.active_col.min(total_cols.saturating_sub(1));
            s.tables.range_end_col = s.tables.active_col;
            s.tables.ensure_cursor_visible();
            { let app = &mut *s; app.tables.sync_formula_draft(app.store.as_ref()); }
            s.set_toast(format!("Столбец {} удалён (осталось {})", col_to_letters(c), total_cols), None);
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_execute_bulk_insert_rows(move |count, pos| {
        if let Ok(mut s) = st.lock() {
            let n = count.clamp(1, 2000) as u32;
            let cur_r = s.tables.active_row;
            let mode = pos.to_string();
            mutate_active_sheet(&mut s, true, |sh| {
                let at = match mode.as_str() {
                    "above" => cur_r,
                    "end" => sh.max_used_row() + 1,
                    _ => cur_r + 1,
                };
                insert_rows_bulk(sh, at, n);
            });
            s.set_toast(format!("Добавлено {n} строк (1 шаг Отмены ↶)"), None);
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_sort_by_col(move |col, asc| {
        if let Ok(mut s) = st.lock() {
            let c = col.max(0) as u16;
            let wb_id = s.tables.active_workbook_id.clone();
            let sh_id = s.tables.active_sheet_id.clone();
            let eval = s.store.get_sheet(&sh_id).and_then(|sh| {
                s.tables.eval_cache.lock().ok().map(|mut cache| {
                    cache.get_or_eval(s.store.as_ref(), &wb_id, &sh, s.config.engines.table_formula)
                })
            }).unwrap_or_default();
            mutate_active_sheet(&mut s, true, |sh| sort_sheet_rows(sh, c, asc, &eval));
            s.tables.sort_state = Some((c, asc));
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_filter_col_changed(move |q| {
        if let Ok(mut s) = st.lock() {
            s.tables.col_filter_query = q.to_string();
            s.tables.scroll_row = 0;
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_find_next(move || {
        if let (Ok(mut s), Some(ui)) = (st.lock(), w.upgrade()) {
            let q = ui.global::<TablesState>().get_find_query().to_string();
            let sh_opt = s.store.get_sheet(&s.tables.active_sheet_id);
            if let Some(sh) = sh_opt {
                let eval = s.tables.eval_cache.lock().ok().map(|mut cache| {
                    cache.get_or_eval(s.store.as_ref(), &s.tables.active_workbook_id, &sh, s.config.engines.table_formula)
                }).unwrap_or_default();
                let hits = find_matches_in_sheet(&sh, &eval, &q);
                if hits.is_empty() {
                    s.tables.find_status = "Совпадений не найдено".into();
                } else {
                    let idx = s.tables.find_cursor % hits.len();
                    let (r, c) = hits[idx];
                    s.tables.active_row = r;
                    s.tables.active_col = c;
                    s.tables.range_end_row = r;
                    s.tables.range_end_col = c;
                    s.tables.ensure_cursor_visible();
                    { let app = &mut *s; app.tables.sync_formula_draft(app.store.as_ref()); }
                    s.tables.find_cursor = (idx + 1) % hits.len();
                    s.tables.find_status = format!("{} / {} ({})", idx + 1, hits.len(), format_cell_ref(r, c));
                }
            }
        }
        crate::table_presenter::refresh_tables_fast(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_replace_all(move || {
        if let (Ok(mut s), Some(ui)) = (st.lock(), w.upgrade()) {
            let ts_g = ui.global::<TablesState>();
            let find_q = ts_g.get_find_query().to_string();
            let rep_q = ts_g.get_replace_query().to_string();
            if !find_q.is_empty() {
                let mut count = 0usize;
                mutate_active_sheet(&mut s, true, |sh| {
                    for cols in sh.cells.values_mut() {
                        for cell in cols.values_mut() {
                            if cell.raw.contains(&find_q) {
                                cell.raw = cell.raw.replace(&find_q, &rep_q);
                                count += 1;
                            }
                        }
                    }
                });
                s.tables.find_status = format!("Заменено: {count}");
                { let app = &mut *s; app.tables.sync_formula_draft(app.store.as_ref()); }
            }
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_apply_autocomplete(move |val| {
        if let Ok(mut s) = st.lock() {
            let (r, c) = (s.tables.active_row, s.tables.active_col);
            commit_cell_value(&mut s, r, c, val.to_string(), false);
        }
        refresh(&st, &w);
    });
}
