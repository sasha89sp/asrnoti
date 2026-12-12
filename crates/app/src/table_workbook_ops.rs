use crate::controller::refresh;
use crate::state::AppState;
use chrono::Utc;
use slint::Weak;
use std::sync::{Arc, Mutex};
use voicenote_core::{generate_joplin_id, Workbook};
use voicenote_infra::export_workbook_to_xlsx;
use voicenote_platform::pick_save_file;
use voicenote_ui::{MainWindow, TablesState};

/// Binds right-click workbook tab context menu actions: duplicate, reorder,
/// open in detached window, and export specific workbook to Excel.
pub fn bind_workbook_menu_cbs(
    ts: &TablesState<'_>,
    state: &Arc<Mutex<AppState>>,
    weak: &Weak<MainWindow>,
) {
    let (st, w) = (state.clone(), weak.clone());
    ts.on_duplicate_workbook(move |wb_id| {
        if let Ok(mut s) = st.lock() {
            let src_id = wb_id.to_string();
            let Some(orig_wb) = s
                .store
                .list_workbooks()
                .into_iter()
                .find(|x| x.id == src_id && x.deleted_at.is_none())
            else {
                return;
            };
            let orig_sheets: Vec<_> = s
                .store
                .list_sheets(Some(&src_id))
                .into_iter()
                .filter(|sh| sh.deleted_at.is_none())
                .collect();
            let now = Utc::now().to_rfc3339();
            let new_wb_id = generate_joplin_id();
            let new_title = format!("{} (копия)", orig_wb.title);
            let mut new_sheets = Vec::with_capacity(orig_sheets.len());
            let mut new_sheet_ids = Vec::with_capacity(orig_sheets.len());
            let mut mapped_active_sheet = None;

            for orig_sh in &orig_sheets {
                let mut cloned = orig_sh.clone();
                let new_sh_id = generate_joplin_id();
                if orig_wb.active_sheet_id.as_deref() == Some(orig_sh.id.as_str()) {
                    mapped_active_sheet = Some(new_sh_id.clone());
                }
                cloned.id = new_sh_id.clone();
                cloned.workbook_id = new_wb_id.clone();
                cloned.created_at = now.clone();
                cloned.updated_at = now.clone();
                cloned.rev = 1;
                new_sheet_ids.push(new_sh_id);
                new_sheets.push(cloned);
            }
            let first_sh = mapped_active_sheet
                .clone()
                .or_else(|| new_sheet_ids.first().cloned())
                .unwrap_or_default();
            let new_wb = Workbook {
                id: new_wb_id.clone(),
                title: new_title.clone(),
                created_at: now.clone(),
                updated_at: now,
                deleted_at: None,
                active_sheet_id: if first_sh.is_empty() { None } else { Some(first_sh.clone()) },
                rev: 1,
            };
            let _ = s.store.upsert_workbook(new_wb.clone());
            for sh in &new_sheets {
                let _ = s.store.upsert_sheet(sh.clone(), &new_title, false);
            }
            let mut order = normalized_workbook_order(&s);
            if let Some(pos) = order.iter().position(|id| id == &src_id) {
                order.retain(|id| id != &new_wb_id);
                order.insert(pos + 1, new_wb_id.clone());
            } else if !order.contains(&new_wb_id) {
                order.push(new_wb_id.clone());
            }
            s.tables.view_memory.workbook_order = order;

            crate::history_sync::record_tables_action(
                &mut s,
                format!("Дублирована таблица «{}»", new_title),
                vec![],
                vec![new_wb],
                vec![new_wb_id.clone()],
                vec![],
                new_sheets,
                new_sheet_ids,
                None,
            );
            {
                let app = &mut *s;
                app.tables.restore_sheet_position(app.store.as_ref(), &new_wb_id, &first_sh);
            }
            let root = s.platform.paths().data_root.clone();
            s.tables.record_position(&root);
            s.mark_note_mutated();
            s.set_toast(format!("Таблица «{new_title}» создана (1 шаг Отмены)"), None);
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_move_workbook(move |wb_id, delta| {
        if let Ok(mut s) = st.lock() {
            let target = wb_id.to_string();
            let mut order = normalized_workbook_order(&s);
            if let Some(idx) = order.iter().position(|id| id == &target) {
                let new_idx = if delta < 0 {
                    idx.saturating_sub(1)
                } else {
                    (idx + 1).min(order.len().saturating_sub(1))
                };
                if new_idx != idx {
                    order.swap(idx, new_idx);
                    s.tables.view_memory.workbook_order = order;
                    let root = s.platform.paths().data_root.clone();
                    s.tables.record_position(&root);
                }
            }
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_open_workbook_detached(move |wb_id| {
        let mut need_open = false;
        if let Ok(mut s) = st.lock() {
            let wb_s = wb_id.to_string();
            let sheets = s.store.list_sheets(Some(&wb_s));
            let target_sh = s
                .tables
                .view_memory
                .workbooks
                .get(&wb_s)
                .and_then(|m| m.active_sheet_id.clone())
                .filter(|sid| sheets.iter().any(|sh| sh.id == *sid && sh.deleted_at.is_none()))
                .or_else(|| {
                    sheets
                        .iter()
                        .find(|sh| sh.deleted_at.is_none())
                        .map(|sh| sh.id.clone())
                })
                .unwrap_or_default();
            {
                let app = &mut *s;
                app.tables.restore_sheet_position(app.store.as_ref(), &wb_s, &target_sh);
            }
            let root = s.platform.paths().data_root.clone();
            s.tables.record_position(&root);
            need_open = !s.tables.detached_window_open;
        }
        if need_open {
            crate::table_window_controller::toggle_detached_table_window(&st, &w);
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_export_workbook_by_id(move |wb_id| {
        let id = wb_id.to_string();
        let payload = if let Ok(s) = st.lock() {
            let wb = s.store.list_workbooks().into_iter().find(|x| x.id == id);
            let sheets = s.store.list_sheets(Some(&id));
            wb.map(|w| (w, sheets))
        } else {
            None
        };
        let Some((wb, sheets)) = payload else {
            return;
        };
        let stem: String = wb
            .title
            .chars()
            .map(|c| if c.is_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
            .collect();
        let suggested = format!("{}.xlsx", if stem.is_empty() { "voicenote_table" } else { &stem });
        let Some(dest) = pick_save_file(
            "Экспорт в Excel (.xlsx)",
            &suggested,
            "Книга Excel (*.xlsx)",
            "*.xlsx",
            "xlsx",
        ) else {
            return;
        };
        if let Ok(mut s) = st.lock() {
            match export_workbook_to_xlsx(&wb, &sheets, &dest) {
                Ok(()) => s.set_toast(format!("Экспортировано в {}", dest.display()), None),
                Err(err) => s.set_toast(err, None),
            }
        }
        refresh(&st, &w);
    });
}

fn normalized_workbook_order(s: &AppState) -> Vec<String> {
    let active_ids: Vec<String> = s
        .store
        .list_workbooks()
        .into_iter()
        .filter(|w| w.deleted_at.is_none())
        .map(|w| w.id)
        .collect();
    let mut order: Vec<String> = s
        .tables
        .view_memory
        .workbook_order
        .iter()
        .filter(|id| active_ids.contains(id))
        .cloned()
        .collect();
    for id in active_ids {
        if !order.contains(&id) {
            order.push(id);
        }
    }
    order
}
