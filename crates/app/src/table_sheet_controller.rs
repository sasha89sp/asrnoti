use crate::controller::refresh;
use crate::state::AppState;
use crate::table_controller::mutate_active_sheet_labeled;
use chrono::{Local, Utc};
use slint::Weak;
use std::sync::{Arc, Mutex};
use voicenote_core::{
    create_new_month_template_sheet, generate_joplin_id, Sheet, SheetRevision,
    MAX_TABLE_SHEETS_PER_WORKBOOK,
};
use voicenote_ui::{MainWindow, TablesState};

pub fn bind_sheet_cbs(
    ts: &TablesState<'_>,
    state: &Arc<Mutex<AppState>>,
    weak: &Weak<MainWindow>,
) {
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
                let sh_snap = sheet.clone();
                let _ = s.store.upsert_sheet(sheet, &wb_title, false);
                crate::history_sync::record_tables_action(
                    &mut s,
                    format!("Добавлен лист «{}»", sh_snap.name),
                    vec![],
                    vec![],
                    vec![],
                    vec![],
                    vec![sh_snap],
                    vec![sh_id.clone()],
                    None,
                );
                {
                    let app = &mut *s;
                    app.tables.restore_sheet_position(app.store.as_ref(), &wb_id, &sh_id);
                }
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
            {
                let app = &mut *s;
                app.tables.restore_sheet_position(app.store.as_ref(), &wb_id, sh_id.as_str());
            }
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
                mutate_active_sheet_labeled(&mut s, true, "Переименован лист", |sh| {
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
                let copy_snap = copy.clone();
                let _ = s.store.upsert_sheet(copy, &wb_title, false);
                crate::history_sync::record_tables_action(
                    &mut s,
                    format!("Дублирован лист «{}»", copy_snap.name),
                    vec![],
                    vec![],
                    vec![],
                    vec![],
                    vec![copy_snap],
                    vec![new_id.clone()],
                    None,
                );
                {
                    let app = &mut *s;
                    app.tables.restore_sheet_position(app.store.as_ref(), &wb_id, &new_id);
                }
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
                let next_snap = next.clone();
                let _ = s.store.upsert_sheet(next, &wb_title, false);
                crate::history_sync::record_tables_action(
                    &mut s,
                    format!("Создан лист «{}»", next_snap.name),
                    vec![],
                    vec![],
                    vec![],
                    vec![],
                    vec![next_snap],
                    vec![new_id.clone()],
                    None,
                );
                {
                    let app = &mut *s;
                    app.tables.restore_sheet_position(app.store.as_ref(), &wb_id, &new_id);
                }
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
                    let before_sh = active.clone();
                    active.swap(idx, target);
                    let wb_title = s
                        .store
                        .list_workbooks()
                        .into_iter()
                        .find(|x| x.id == wb_id)
                        .map(|x| x.title)
                        .unwrap_or_default();
                    let mut after_sh = Vec::with_capacity(active.len());
                    for (pos, mut sh) in active.into_iter().enumerate() {
                        sh.position = pos as i32;
                        after_sh.push(sh.clone());
                        let _ = s.store.upsert_sheet(sh, &wb_title, false);
                    }
                    crate::history_sync::record_tables_action(
                        &mut s,
                        "Порядок листов",
                        vec![],
                        vec![],
                        vec![],
                        before_sh,
                        after_sh,
                        vec![],
                        None,
                    );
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
                let before_sh = cur.clone();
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
                let after_sh = cur.clone();
                let wb_title = s
                    .store
                    .list_workbooks()
                    .into_iter()
                    .find(|x| x.id == wb_id)
                    .map(|x| x.title)
                    .unwrap_or_default();
                let _ = s.store.upsert_sheet(cur, &wb_title, false);
                crate::history_sync::record_tables_action(
                    &mut s,
                    format!("Лист «{}» в корзину", before_sh.name),
                    vec![],
                    vec![],
                    vec![],
                    vec![before_sh],
                    vec![after_sh],
                    vec![],
                    None,
                );
                if let Some(next) = sheets.iter().find(|x| x.id != s.tables.active_sheet_id) {
                    {
                        let app = &mut *s;
                        app.tables.restore_sheet_position(app.store.as_ref(), &wb_id, &next.id);
                    }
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
                let before_sh = sh.clone();
                sh.deleted_at = None;
                sh.rev += 1;
                sh.updated_at = Utc::now().to_rfc3339();
                let after_sh = sh.clone();
                let wb_id = sh.workbook_id.clone();
                let wb_title = s
                    .store
                    .list_workbooks()
                    .into_iter()
                    .find(|x| x.id == wb_id)
                    .map(|x| x.title)
                    .unwrap_or_default();
                let _ = s.store.upsert_sheet(sh, &wb_title, false);
                crate::history_sync::record_tables_action(
                    &mut s,
                    format!("Восстановлен лист «{}»", after_sh.name),
                    vec![],
                    vec![],
                    vec![],
                    vec![before_sh],
                    vec![after_sh],
                    vec![],
                    None,
                );
                {
                    let app = &mut *s;
                    app.tables.restore_sheet_position(app.store.as_ref(), &wb_id, &id);
                }
                s.mark_note_mutated();
                s.set_toast("Лист восстановлен из Корзины", None);
            }
        }
        refresh(&st, &w);
    });
}
