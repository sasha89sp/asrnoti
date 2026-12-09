use crate::controller::refresh;
use crate::state::AppState;
use slint::{ComponentHandle, ModelRc, VecModel};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use voicenote_core::{parse_cell_ref_coords, GlobalSearchScope, ScopeFilter};
use voicenote_ui::{GlobalSearchHitUiItem, GlobalSearchState, MainWindow};

fn parse_scope(scope: &str) -> GlobalSearchScope {
    match scope {
        "tables" => GlobalSearchScope::Tables,
        "notes" => GlobalSearchScope::Notes,
        "tasks" => GlobalSearchScope::Tasks,
        "trash" => GlobalSearchScope::Trash,
        _ => GlobalSearchScope::All,
    }
}

fn run_search_into_ui(ui: &MainWindow, state: &Arc<Mutex<AppState>>, query: &str, scope_str: &str) {
    let g = ui.global::<GlobalSearchState>();
    let trimmed = query.trim();
    if trimmed.is_empty() {
        g.set_hits(ModelRc::from(Rc::new(VecModel::from(Vec::<GlobalSearchHitUiItem>::new()))));
        g.set_status_text("".into());
        return;
    }
    let scope = parse_scope(scope_str);
    let results = if let Ok(s) = state.lock() {
        s.store.global_fts_search(trimmed, scope).unwrap_or_default()
    } else {
        Vec::new()
    };
    let count = results.len();
    let items: Vec<GlobalSearchHitUiItem> = results
        .into_iter()
        .map(|r| {
            let is_trashed = r.kind == "trash";
            let visual_kind = if !r.sub_id.is_empty() { "table" } else { r.kind.as_str() };
            GlobalSearchHitUiItem {
                kind: visual_kind.into(),
                title: r.title.into(),
                subtitle: r.subtitle.into(),
                snippet: r.snippet.into(),
                item_id: r.item_id.into(),
                sub_id: r.sub_id.into(),
                cell_ref: r.cell_ref.into(),
                row: r.row as i32,
                col: r.col as i32,
                is_trashed,
            }
        })
        .collect();
    g.set_hits(ModelRc::from(Rc::new(VecModel::from(items))));
    g.set_status_text(
        if count == 0 {
            format!("По запросу «{trimmed}» совпадений нет")
        } else {
            format!("Найдено совпадений: {count}")
        }
        .into(),
    );
}

pub fn jump_to_table_cell(
    s: &mut AppState,
    wb_id: &str,
    sheet_id: &str,
    cell_ref: &str,
    fallback_row: u32,
    fallback_col: u16,
) -> bool {
    let workbooks = s.store.list_workbooks();
    let Some(wb) = workbooks.iter().find(|w| w.id == wb_id) else {
        return false;
    };
    let sheets = s.store.list_sheets(Some(wb_id));
    let target_sheet = if !sheet_id.is_empty() {
        sheets.iter().find(|sh| sh.id == sheet_id)
    } else {
        sheets.iter().find(|sh| sh.deleted_at.is_none()).or_else(|| sheets.first())
    };
    let Some(sh) = target_sheet else {
        return false;
    };

    let (row, col) = parse_cell_ref_coords(cell_ref).unwrap_or((fallback_row, fallback_col));
    s.active_scope = ScopeFilter::Tables;
    s.active_folder = None;
    s.tables.restore_sheet_position(s.store.as_ref(), &wb.id, &sh.id);
    s.tables.active_row = row;
    s.tables.active_col = col;
    s.tables.range_end_row = row;
    s.tables.range_end_col = col;
    s.tables.ensure_cursor_visible();
    s.tables.sync_formula_draft(s.store.as_ref());
    let data_root = s.platform.paths().data_root.clone();
    s.tables.record_position(&data_root);

    let coord_label = if cell_ref.trim().is_empty() {
        voicenote_core::format_cell_ref(row, col)
    } else {
        cell_ref.trim().to_uppercase()
    };
    if wb.deleted_at.is_some() || sh.deleted_at.is_some() {
        s.set_toast(
            format!("Объект в корзине: {} · {} ({coord_label})", wb.title, sh.name),
            None,
        );
    } else {
        s.set_toast(format!("Переход: {} · {} → {coord_label}", wb.title, sh.name), None);
    }
    true
}

/// Parses and navigates cross-links in the format `table_id/sheet_id/cell_ref` (or `table_id/sheet_id`).
pub fn try_open_table_cross_link(s: &mut AppState, target: &str) -> bool {
    let parts: Vec<&str> = target.trim().split('/').filter(|p| !p.is_empty()).collect();
    if parts.len() < 2 {
        return false;
    }
    let wb_id = parts[0];
    let sheet_id = parts[1];
    let cell_ref = parts.get(2).copied().unwrap_or("A1");
    jump_to_table_cell(s, wb_id, sheet_id, cell_ref, 0, 0)
}

pub fn bind_global_search_callbacks(ui: &MainWindow, state: &Arc<Mutex<AppState>>) {
    let g = ui.global::<GlobalSearchState>();

    let st = state.clone();
    let weak = ui.as_weak();
    g.on_open_modal(move || {
        if let Some(w) = weak.upgrade() {
            let gs = w.global::<GlobalSearchState>();
            gs.set_open(true);
            let q = gs.get_query().to_string();
            let sc = gs.get_scope().to_string();
            run_search_into_ui(&w, &st, &q, &sc);
        }
    });

    let st = state.clone();
    let weak = ui.as_weak();
    g.on_query_changed(move |q| {
        if let Some(w) = weak.upgrade() {
            let sc = w.global::<GlobalSearchState>().get_scope().to_string();
            run_search_into_ui(&w, &st, q.as_str(), &sc);
        }
    });

    let st = state.clone();
    let weak = ui.as_weak();
    g.on_set_scope(move |sc| {
        if let Some(w) = weak.upgrade() {
            let gs = w.global::<GlobalSearchState>();
            gs.set_scope(sc.clone());
            let q = gs.get_query().to_string();
            run_search_into_ui(&w, &st, &q, sc.as_str());
        }
    });

    let st = state.clone();
    let weak = ui.as_weak();
    g.on_open_hit(move |kind, item_id, sub_id, cell_ref, row, col| {
        let mut opened_note_mobile = false;
        if let Ok(mut s) = st.lock() {
            let is_table = kind.as_str() == "table" || !sub_id.is_empty();
            if is_table {
                let _ = jump_to_table_cell(
                    &mut s,
                    item_id.as_str(),
                    sub_id.as_str(),
                    cell_ref.as_str(),
                    row.max(0) as u32,
                    col.max(0) as u16,
                );
            } else {
                s.active_folder = None;
                s.active_scope = match kind.as_str() {
                    "task" => ScopeFilter::Todo,
                    "trash" => ScopeFilter::Trash,
                    _ => ScopeFilter::All,
                };
                s.selected_note_id = Some(item_id.to_string());
                opened_note_mobile = s.platform.is_mobile();
            }
        }
        if let Some(w) = weak.upgrade() {
            w.global::<GlobalSearchState>().set_open(false);
            w.set_in_settings(false);
            if opened_note_mobile {
                w.set_mobile_showing_editor(true);
            }
        }
        refresh(&st, &weak);
    });
}
