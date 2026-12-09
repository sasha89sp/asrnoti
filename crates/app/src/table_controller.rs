use crate::controller::refresh;
use crate::state::AppState;
use chrono::{Local, Utc};
use slint::{ComponentHandle, Weak};
use std::sync::{Arc, Mutex};
use voicenote_core::{
    create_new_month_template_sheet, generate_joplin_id, Sheet, SheetRevision, Workbook,
    MAX_TABLE_SHEETS_PER_WORKBOOK,
};
use voicenote_ui::{MainWindow, TablesState};

pub fn mutate_active_sheet<F: FnOnce(&mut Sheet)>(s: &mut AppState, push_undo: bool, f: F) -> bool {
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
    if push_undo {
        s.tables.push_undo_snapshot(&sheet);
    }
    f(&mut sheet);
    sheet.rev = sheet.rev.saturating_add(1);
    sheet.updated_at = Utc::now().to_rfc3339();
    let _ = s.store.upsert_sheet(sheet, &wb_title, wb_trashed);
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
    let draft = raw_val.clone();
    mutate_active_sheet(s, true, |sheet| {
        let mut cell = sheet.get_cell(row, col).cloned().unwrap_or_default();
        cell.raw = raw_val;
        cell.cached_value = None;
        cell.cached_num = None;
        cell.is_cached_excel_formula = false;
        sheet.set_cell(row, col, cell);
    });
    s.tables.formula_draft = draft;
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
    crate::table_edit_controller::bind_cell_and_nav_cbs(ts, state, weak);
    crate::table_format_controller::bind_format_and_ops_cbs(ts, state, weak);
    crate::table_resize_controller::bind_table_resize_cbs(ts, state, weak);
    crate::table_io_controller::bind_table_io_and_links(ts, state, weak);
}

fn bind_workbook_and_sheet_cbs(
    ts: &TablesState<'_>,
    state: &Arc<Mutex<AppState>>,
    weak: &Weak<MainWindow>,
) {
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
            let _ = s.store.upsert_sheet(sheet, &wb.title, false);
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
                    wb.title = trimmed.to_string();
                    wb.rev += 1;
                    wb.updated_at = Utc::now().to_rfc3339();
                    let _ = s.store.upsert_workbook(wb);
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
                wb.deleted_at = Some(Utc::now().to_rfc3339());
                wb.rev += 1;
                let _ = s.store.upsert_workbook(wb.clone());
                for sh in s.store.list_sheets(Some(&id)) {
                    let _ = s.store.upsert_sheet(sh, &wb.title, true);
                }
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
                wb.deleted_at = None;
                wb.rev += 1;
                wb.updated_at = Utc::now().to_rfc3339();
                let _ = s.store.upsert_workbook(wb.clone());
                for sh in s.store.list_sheets(Some(&id)) {
                    let _ = s.store.upsert_sheet(sh, &wb.title, false);
                }
                s.mark_note_mutated();
                s.set_toast("Таблица восстановлена из Корзины", None);
            }
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_add_sheet(move || {
        if let Ok(mut s) = st.lock() {
            let wb_id = s.tables.active_workbook_id.clone();
            let existing: Vec<_> = s
                .store
                .list_sheets(Some(&wb_id))
                .into_iter()
                .filter(|x| x.deleted_at.is_none())
                .collect();
            if existing.len() >= MAX_TABLE_SHEETS_PER_WORKBOOK {
                s.set_toast(
                    format!("Максимум {MAX_TABLE_SHEETS_PER_WORKBOOK} листов в одной книге"),
                    None,
                );
            } else {
                let now = Utc::now().to_rfc3339();
                let sh_id = generate_joplin_id();
                let pos = existing.iter().map(|x| x.position).max().unwrap_or(-1) + 1;
                let sheet = Sheet::new(
                    sh_id.clone(),
                    &wb_id,
                    format!("Лист {}", existing.len() + 1),
                    pos,
                    &now,
                );
                let wb_title = s
                    .store
                    .list_workbooks()
                    .into_iter()
                    .find(|x| x.id == wb_id)
                    .map(|x| x.title)
                    .unwrap_or_default();
                let _ = s.store.upsert_sheet(sheet, &wb_title, false);
                { let app = &mut *s; app.tables.restore_sheet_position(app.store.as_ref(), &wb_id, &sh_id); }
                let root = s.platform.paths().data_root.clone();
                s.tables.record_position(&root);
                s.mark_note_mutated();
            }
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_select_sheet(move |sh_id| {
        if let Ok(mut s) = st.lock() {
            let wb_id = s.tables.active_workbook_id.clone();
            { let app = &mut *s; app.tables.restore_sheet_position(app.store.as_ref(), &wb_id, sh_id.as_str()); }
            let root = s.platform.paths().data_root.clone();
            s.tables.record_position(&root);
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_rename_active_sheet(move |name| {
        if let Ok(mut s) = st.lock() {
            let clean = name.trim().to_string();
            if !clean.is_empty() {
                mutate_active_sheet(&mut s, false, |sh| {
                    sh.name = clean;
                });
            }
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_duplicate_active_sheet(move || {
        if let Ok(mut s) = st.lock() {
            let wb_id = s.tables.active_workbook_id.clone();
            let sheets = s.store.list_sheets(Some(&wb_id));
            if let Some(src) = sheets.iter().find(|x| x.id == s.tables.active_sheet_id) {
                let mut copy = src.clone();
                copy.id = generate_joplin_id();
                copy.name = format!("{} (копия)", src.name);
                copy.position = src.position + 1;
                copy.rev = 1;
                copy.updated_at = Utc::now().to_rfc3339();
                let new_id = copy.id.clone();
                let wb_title = s
                    .store
                    .list_workbooks()
                    .into_iter()
                    .find(|x| x.id == wb_id)
                    .map(|x| x.title)
                    .unwrap_or_default();
                let _ = s.store.upsert_sheet(copy, &wb_title, false);
                { let app = &mut *s; app.tables.restore_sheet_position(app.store.as_ref(), &wb_id, &new_id); }
                s.mark_note_mutated();
                s.set_toast("Лист продублирован", None);
            }
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_create_new_month_sheet(move || {
        if let Ok(mut s) = st.lock() {
            let wb_id = s.tables.active_workbook_id.clone();
            let sheets = s.store.list_sheets(Some(&wb_id));
            if let Some(src) = sheets.iter().find(|x| x.id == s.tables.active_sheet_id) {
                let now = Utc::now().to_rfc3339();
                let month_name = Local::now().format("%m.%Y").to_string();
                let new_id = generate_joplin_id();
                let next = create_new_month_template_sheet(
                    src,
                    new_id.clone(),
                    format!("Новый месяц {month_name}"),
                    src.position + 1,
                    &now,
                );
                let wb_title = s
                    .store
                    .list_workbooks()
                    .into_iter()
                    .find(|x| x.id == wb_id)
                    .map(|x| x.title)
                    .unwrap_or_default();
                let _ = s.store.upsert_sheet(next, &wb_title, false);
                { let app = &mut *s; app.tables.restore_sheet_position(app.store.as_ref(), &wb_id, &new_id); }
                s.mark_note_mutated();
                s.set_toast(
                    "Создан «Новый месяц»: шапка и формулы сохранены, числа очищены",
                    None,
                );
            }
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_move_active_sheet(move |delta| {
        if let Ok(mut s) = st.lock() {
            let wb_id = s.tables.active_workbook_id.clone();
            let mut active: Vec<_> = s
                .store
                .list_sheets(Some(&wb_id))
                .into_iter()
                .filter(|x| x.deleted_at.is_none())
                .collect();
            if let Some(idx) = active.iter().position(|x| x.id == s.tables.active_sheet_id) {
                let target =
                    (idx as i32 + delta).clamp(0, active.len().saturating_sub(1) as i32) as usize;
                if target != idx {
                    active.swap(idx, target);
                    let wb_title = s
                        .store
                        .list_workbooks()
                        .into_iter()
                        .find(|x| x.id == wb_id)
                        .map(|x| x.title)
                        .unwrap_or_default();
                    for (pos, mut sh) in active.into_iter().enumerate() {
                        sh.position = pos as i32;
                        let _ = s.store.upsert_sheet(sh, &wb_title, false);
                    }
                    s.mark_note_mutated();
                }
            }
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_trash_active_sheet(move || {
        if let Ok(mut s) = st.lock() {
            let wb_id = s.tables.active_workbook_id.clone();
            let sheets: Vec<_> = s
                .store
                .list_sheets(Some(&wb_id))
                .into_iter()
                .filter(|x| x.deleted_at.is_none())
                .collect();
            if sheets.len() <= 1 {
                s.set_toast("Нельзя удалить единственный лист в таблице", None);
            } else if let Some(mut cur) =
                sheets.iter().find(|x| x.id == s.tables.active_sheet_id).cloned()
            {
                let snap = serde_json::to_string(&cur).unwrap_or_default();
                let _ = s.store.add_sheet_revision(SheetRevision {
                    id: generate_joplin_id(),
                    sheet_id: cur.id.clone(),
                    workbook_id: wb_id.clone(),
                    created_at: Utc::now().to_rfc3339(),
                    summary: "Перед удалением в корзину".into(),
                    payload_json: snap,
                });
                cur.deleted_at = Some(Utc::now().to_rfc3339());
                cur.rev += 1;
                let wb_title = s
                    .store
                    .list_workbooks()
                    .into_iter()
                    .find(|x| x.id == wb_id)
                    .map(|x| x.title)
                    .unwrap_or_default();
                let _ = s.store.upsert_sheet(cur, &wb_title, false);
                if let Some(next) = sheets.iter().find(|x| x.id != s.tables.active_sheet_id) {
                    { let app = &mut *s; app.tables.restore_sheet_position(app.store.as_ref(), &wb_id, &next.id); }
                }
                s.mark_note_mutated();
                s.set_toast("Лист перемещён в Корзину (можно восстановить)", None);
            }
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_restore_sheet(move |sh_id| {
        if let Ok(mut s) = st.lock() {
            let id = sh_id.to_string();
            if let Some(mut sh) = s.store.list_sheets(None).into_iter().find(|x| x.id == id) {
                sh.deleted_at = None;
                sh.rev += 1;
                sh.updated_at = Utc::now().to_rfc3339();
                let wb_id = sh.workbook_id.clone();
                let wb_title = s
                    .store
                    .list_workbooks()
                    .into_iter()
                    .find(|x| x.id == wb_id)
                    .map(|x| x.title)
                    .unwrap_or_default();
                let _ = s.store.upsert_sheet(sh, &wb_title, false);
                { let app = &mut *s; app.tables.restore_sheet_position(app.store.as_ref(), &wb_id, &id); }
                s.mark_note_mutated();
                s.set_toast("Лист восстановлен из Корзины", None);
            }
        }
        refresh(&st, &w);
    });
}
