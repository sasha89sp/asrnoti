use crate::controller::refresh;
use crate::state::AppState;
use chrono::Utc;
use slint::{ComponentHandle, Weak};
use std::sync::{Arc, Mutex};
use voicenote_core::{generate_joplin_id, Sheet, Workbook};
use voicenote_ui::{MainWindow, TablesState};

pub fn mutate_active_sheet<F: FnOnce(&mut Sheet)>(s: &mut AppState, push_undo: bool, f: F) -> bool {
    mutate_active_sheet_labeled(s, push_undo, "Таблица", f)
}

pub fn mutate_active_sheet_labeled<F: FnOnce(&mut Sheet)>(
    s: &mut AppState,
    push_undo: bool,
    label: &str,
    f: F,
) -> bool {
    let wb_id = s.tables.active_workbook_id.clone();
    let sheet_id = s.tables.active_sheet_id.clone();
    let wbs = s.store.list_workbooks();
    let (wb_title, wb_trashed) = wbs
        .iter()
        .find(|w| w.id == wb_id)
        .map(|w| (w.title.clone(), w.deleted_at.is_some()))
        .unwrap_or_else(|| ("Таблица".into(), false));
    let Some(mut sheet) = s
        .store
        .list_sheets(Some(&wb_id))
        .into_iter()
        .find(|sh| sh.id == sheet_id)
    else {
        return false;
    };
    let before_sheet = sheet.clone();
    if push_undo {
        crate::history_sync::push_sheet_local_snapshot(s, &before_sheet);
    }
    f(&mut sheet);
    sheet.rev = sheet.rev.saturating_add(1);
    sheet.updated_at = Utc::now().to_rfc3339();
    let after_sheet = sheet.clone();
    let _ = s.store.upsert_sheet(sheet, &wb_title, wb_trashed);
    if push_undo {
        let msg = format!("{label}: «{wb_title} / {}»", after_sheet.name);
        crate::history_sync::record_tables_action(
            s, msg, vec![], vec![], vec![], vec![before_sheet], vec![after_sheet], vec![], None,
        );
    }
    s.mark_note_mutated();
    let root = s.platform.paths().data_root.clone();
    s.tables.record_position(&root);
    true
}

pub fn commit_cell_value(s: &mut AppState, row: u32, col: u16, raw_val: String, force: bool) {
    let wb_id = s.tables.active_workbook_id.clone();
    let sheet_id = s.tables.active_sheet_id.clone();
    let existing_is_formula = s
        .store
        .list_sheets(Some(&wb_id))
        .into_iter()
        .find(|sh| sh.id == sheet_id)
        .and_then(|sh| {
            sh.get_cell(row, col)
                .map(|c| c.raw.trim_start().starts_with('='))
        })
        .unwrap_or(false);

    if s.tables.formula_protection && existing_is_formula && !force {
        s.tables.pending_guard_value = Some(raw_val);
        return;
    }
    s.tables.pending_guard_value = None;
    let has_newline = raw_val.contains('\n');
    let draft = raw_val.clone();
    let cref = voicenote_core::format_cell_ref(row, col);
    mutate_active_sheet_labeled(s, true, &format!("Ячейка {cref}"), |sheet| {
        let mut cell = sheet.get_cell(row, col).cloned().unwrap_or_default();
        cell.raw = raw_val;
        if has_newline {
            cell.style.wrap = true;
        }
        cell.cached_value = None;
        cell.cached_num = None;
        cell.is_cached_excel_formula = false;
        sheet.set_cell(row, col, cell);
    });
    s.tables.formula_draft = draft;
}

/// Appends or inserts today's date (`DD.MM.YYYY`) into the active/selected table cell(s).
/// - Empty cell -> inserts today's date with `DateRu` format.
/// - Pure date in another format -> normalizes to `DD.MM.YYYY` with `DateRu` format.
/// - Cell with existing text (or live typing draft) -> appends today's date with a smart space separator,
///   preserving existing text and `Plain` format.
pub fn smart_insert_or_append_today_date(s: &mut AppState, live_draft: &str) {
    let today = chrono::Local::now().format("%d.%m.%Y").to_string();
    let (ar, ac) = (s.tables.active_row, s.tables.active_col);
    let coords = s.tables.selected_cells_vec();
    let active_draft = if !live_draft.is_empty() {
        Some(live_draft.to_string())
    } else {
        None
    };

    let merge_date = |base: &str| -> (String, bool) {
        if base.trim().is_empty() {
            return (today.clone(), true);
        }
        if let Some(norm) = voicenote_core::normalize_ru_date_text(base) {
            return (norm, true);
        }
        let needs_space = base
            .chars()
            .last()
            .map(|ch| !ch.is_whitespace() && !matches!(ch, '(' | '[' | '{' | '/' | '\\'))
            .unwrap_or(false);
        let merged = if needs_space {
            format!("{base} {today}")
        } else {
            format!("{base}{today}")
        };
        (merged, false)
    };

    let mut active_result = String::new();
    mutate_active_sheet_labeled(s, true, "Вставка даты", |sheet| {
        for (r, c) in coords {
            let mut cell = sheet.get_cell(r, c).cloned().unwrap_or_default();
            let base = if r == ar && c == ac {
                active_draft.as_deref().unwrap_or(cell.raw.as_str())
            } else {
                cell.raw.as_str()
            };
            let (new_val, is_pure_date) = merge_date(base);
            cell.raw = new_val.clone();
            if is_pure_date {
                cell.style.format = voicenote_core::CellNumberFormat::DateRu;
            } else if cell.style.format == voicenote_core::CellNumberFormat::DateRu {
                cell.style.format = voicenote_core::CellNumberFormat::Plain;
            }
            if cell.raw.contains('\n') {
                cell.style.wrap = true;
            }
            cell.cached_value = None;
            cell.cached_num = None;
            cell.is_cached_excel_formula = false;
            sheet.set_cell(r, c, cell);
            if r == ar && c == ac {
                active_result = new_val;
            }
        }
    });
    if !active_result.is_empty() {
        s.tables.formula_draft = active_result;
    } else {
        let app = &mut *s;
        app.tables.sync_formula_draft(app.store.as_ref());
    }
}

pub fn bind_table_callbacks(ui: &MainWindow, state: &Arc<Mutex<AppState>>) {
    let ts = ui.global::<TablesState>();
    let weak = ui.as_weak();
    bind_table_callbacks_on_global(&ts, state, &weak);
}

pub fn bind_table_callbacks_on_global(
    ts: &TablesState<'_>,
    state: &Arc<Mutex<AppState>>,
    weak: &Weak<MainWindow>,
) {
    bind_workbook_and_sheet_cbs(ts, state, weak);
    crate::table_sheet_controller::bind_sheet_cbs(ts, state, weak);
    crate::table_edit_controller::bind_cell_and_nav_cbs(ts, state, weak);
    crate::table_format_controller::bind_format_and_ops_cbs(ts, state, weak);
    crate::table_resize_controller::bind_table_resize_cbs(ts, state, weak);
    crate::table_io_controller::bind_table_io_and_links(ts, state, weak);
    crate::table_workbook_ops::bind_workbook_menu_cbs(ts, state, weak);
}

fn bind_workbook_and_sheet_cbs(
    ts: &TablesState<'_>,
    state: &Arc<Mutex<AppState>>,
    weak: &Weak<MainWindow>,
) {
    let (st, w) = (state.clone(), weak.clone());
    ts.on_toggle_selection_mode(move || {
        if let Ok(mut s) = st.lock() {
            if s.tables.selection_mode && s.tables.checked_tables_count() > 0 {
                s.tables.clear_selection_checks();
            } else {
                s.tables.selection_mode = !s.tables.selection_mode;
            }
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_toggle_workbook_checked(move |wb_id| {
        if let Ok(mut s) = st.lock() {
            let key = wb_id.to_string();
            if !s.tables.checked_workbook_ids.remove(&key) {
                s.tables.checked_workbook_ids.insert(key);
            }
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_toggle_sheet_checked(move |sh_id| {
        if let Ok(mut s) = st.lock() {
            let key = sh_id.to_string();
            if !s.tables.checked_sheet_ids.remove(&key) {
                s.tables.checked_sheet_ids.insert(key);
            }
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_create_workbook(move || {
        if let Ok(mut s) = st.lock() {
            let now = Utc::now().to_rfc3339();
            let wb_id = generate_joplin_id();
            let sh_id = generate_joplin_id();
            let n = s.store.list_workbooks().len() + 1;
            let wb = Workbook {
                id: wb_id.clone(),
                title: format!("Таблица {n}"),
                created_at: now.clone(),
                updated_at: now.clone(),
                deleted_at: None,
                active_sheet_id: Some(sh_id.clone()),
                rev: 1,
            };
            let sheet = Sheet::new(sh_id.clone(), &wb_id, "Лист 1", 0, &now);
            let _ = s.store.upsert_workbook(wb.clone());
            let _ = s.store.upsert_sheet(sheet.clone(), &wb.title, false);
            crate::history_sync::record_tables_action(
                &mut s, format!("Создана таблица «{}»", wb.title),
                vec![], vec![wb.clone()], vec![wb_id.clone()], vec![], vec![sheet], vec![sh_id.clone()], None,
            );
            { let app = &mut *s; app.tables.restore_sheet_position(app.store.as_ref(), &wb_id, &sh_id); }
            let root = s.platform.paths().data_root.clone();
            s.tables.record_position(&root);
            s.mark_note_mutated();
            s.set_toast(format!("Создана таблица «{}»", wb.title), None);
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_select_workbook(move |wb_id| {
        if let Ok(mut s) = st.lock() {
            let wb_s = wb_id.to_string();
            let sheets = s.store.list_sheets(Some(&wb_s));
            let remembered = s
                .tables
                .view_memory
                .workbooks
                .get(&wb_s)
                .and_then(|m| m.active_sheet_id.clone());
            let target_sh = remembered
                .filter(|sid| sheets.iter().any(|sh| sh.id == *sid && sh.deleted_at.is_none()))
                .or_else(|| {
                    sheets
                        .iter()
                        .find(|sh| sh.deleted_at.is_none())
                        .map(|sh| sh.id.clone())
                })
                .unwrap_or_default();
            { let app = &mut *s; app.tables.restore_sheet_position(app.store.as_ref(), &wb_s, &target_sh); }
            let root = s.platform.paths().data_root.clone();
            s.tables.record_position(&root);
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_rename_workbook(move |new_name| {
        if let Ok(mut s) = st.lock() {
            let trimmed = new_name.trim();
            if !trimmed.is_empty() {
                if let Some(mut wb) = s
                    .store
                    .list_workbooks()
                    .into_iter()
                    .find(|x| x.id == s.tables.active_workbook_id)
                {
                    let before_wb = wb.clone();
                    wb.title = trimmed.to_string();
                    wb.rev += 1;
                    wb.updated_at = Utc::now().to_rfc3339();
                    let after_wb = wb.clone();
                    let _ = s.store.upsert_workbook(wb);
                    crate::history_sync::record_tables_action(
                        &mut s, format!("Переименована таблица «{trimmed}»"),
                        vec![before_wb], vec![after_wb], vec![], vec![], vec![], vec![], None,
                    );
                    s.mark_note_mutated();
                    s.set_toast("Название таблицы обновлено", None);
                }
            }
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_trash_workbook(move |wb_id| {
        if let Ok(mut s) = st.lock() {
            let id = wb_id.to_string();
            if let Some(mut wb) = s.store.list_workbooks().into_iter().find(|x| x.id == id) {
                let before_wb = wb.clone();
                let before_sh = s.store.list_sheets(Some(&id));
                wb.deleted_at = Some(Utc::now().to_rfc3339());
                wb.rev += 1;
                let after_wb = wb.clone();
                let _ = s.store.upsert_workbook(wb.clone());
                for sh in before_sh.clone() {
                    let _ = s.store.upsert_sheet(sh, &wb.title, true);
                }
                let after_sh = s.store.list_sheets(Some(&id));
                crate::history_sync::record_tables_action(
                    &mut s, format!("Таблица «{}» в корзину", wb.title),
                    vec![before_wb], vec![after_wb], vec![], before_sh, after_sh, vec![], None,
                );
                s.mark_note_mutated();
                s.set_toast("Таблица перемещена в Корзину", None);
            }
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_restore_workbook(move |wb_id| {
        if let Ok(mut s) = st.lock() {
            let id = wb_id.to_string();
            if let Some(mut wb) = s.store.list_workbooks().into_iter().find(|x| x.id == id) {
                let before_wb = wb.clone();
                let before_sh = s.store.list_sheets(Some(&id));
                wb.deleted_at = None;
                wb.rev += 1;
                wb.updated_at = Utc::now().to_rfc3339();
                let after_wb = wb.clone();
                let _ = s.store.upsert_workbook(wb.clone());
                for sh in before_sh.clone() {
                    let _ = s.store.upsert_sheet(sh, &wb.title, false);
                }
                let after_sh = s.store.list_sheets(Some(&id));
                crate::history_sync::record_tables_action(
                    &mut s, format!("Восстановлена таблица «{}»", wb.title),
                    vec![before_wb], vec![after_wb], vec![], before_sh, after_sh, vec![], None,
                );
                s.mark_note_mutated();
                s.set_toast("Таблица восстановлена из Корзины", None);
            }
        }
        refresh(&st, &w);
    });
}
