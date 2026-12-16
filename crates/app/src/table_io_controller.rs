use crate::controller::refresh;
use crate::presenter::project_to_ui;
use crate::state::AppState;
use crate::table_controller::mutate_active_sheet;
use chrono::Utc;
use slint::Weak;
use std::sync::{Arc, Mutex};
use voicenote_core::{
    format_cell_ref, generate_joplin_id, ExcelImportEngine, Note, ScopeFilter,
};
use voicenote_infra::{
    export_sheet_to_csv, export_sheet_to_pdf, export_workbook_to_xlsx,
    import_excel_or_csv_with_engine,
};
use voicenote_platform::{open_file_in_shell, pick_open_file, pick_save_file};
use voicenote_ui::{MainWindow, TablesState};

/// Binds Excel/CSV/PDF import & export, receipt row attachments, task cross-links,
/// detached window toggle, and AI panel handoff for TablesState.
pub fn bind_table_io_and_links(
    ts: &TablesState<'_>,
    state: &Arc<Mutex<AppState>>,
    weak: &Weak<MainWindow>,
) {
    let (st, w) = (state.clone(), weak.clone());
    ts.on_import_excel(move || {
        let Some(path) = pick_open_file(
            "Импорт Excel / CSV",
            "Таблицы Excel/CSV (*.xlsx;*.xls;*.ods;*.csv)",
            "*.xlsx;*.xls;*.ods;*.csv",
        ) else {
            return;
        };
        import_table_from_path(&st, &w, path);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_export_excel(move || {
        let payload = if let Ok(s) = st.lock() {
            let wb = s.store.list_workbooks().into_iter().find(|x| x.id == s.tables.active_workbook_id);
            let sheets = s.store.list_sheets(Some(&s.tables.active_workbook_id));
            wb.map(|w| (w, sheets))
        } else {
            None
        };
        let Some((wb, sheets)) = payload else { return; };
        let suggested = format!("{}.xlsx", sanitize_file_stem(&wb.title));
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

    let (st, w) = (state.clone(), weak.clone());
    ts.on_export_csv(move || {
        let payload = if let Ok(s) = st.lock() {
            s.store.get_sheet(&s.tables.active_sheet_id).map(|sh| {
                let eval = s.tables.eval_cache.lock().ok().map(|mut c| {
                    c.get_or_eval(s.store.as_ref(), &s.tables.active_workbook_id, &sh, s.config.engines.table_formula)
                }).unwrap_or_default();
                (sh, eval)
            })
        } else {
            None
        };
        let Some((sh, eval)) = payload else { return; };
        let suggested = format!("{}.csv", sanitize_file_stem(&sh.name));
        let Some(dest) = pick_save_file(
            "Экспорт листа в CSV",
            &suggested,
            "Таблица CSV (*.csv)",
            "*.csv",
            "csv",
        ) else {
            return;
        };
        if let Ok(mut s) = st.lock() {
            match export_sheet_to_csv(&sh, &eval, &dest) {
                Ok(()) => s.set_toast(format!("Лист экспортирован в {}", dest.display()), None),
                Err(err) => s.set_toast(err, None),
            }
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_export_pdf(move || {
        let payload = if let Ok(s) = st.lock() {
            let wb_title = s.store.list_workbooks().into_iter()
                .find(|x| x.id == s.tables.active_workbook_id).map(|x| x.title).unwrap_or_else(|| "Таблица".into());
            s.store.get_sheet(&s.tables.active_sheet_id).map(|sh| {
                let eval = s.tables.eval_cache.lock().ok().map(|mut c| {
                    c.get_or_eval(s.store.as_ref(), &s.tables.active_workbook_id, &sh, s.config.engines.table_formula)
                }).unwrap_or_default();
                (wb_title, sh, eval)
            })
        } else {
            None
        };
        let Some((wb_title, sh, eval)) = payload else { return; };
        let suggested = format!("{}_{}.pdf", sanitize_file_stem(&wb_title), sanitize_file_stem(&sh.name));
        let Some(dest) = pick_save_file(
            "Экспорт листа в PDF",
            &suggested,
            "Документ PDF (*.pdf)",
            "*.pdf",
            "pdf",
        ) else {
            return;
        };
        if let Ok(mut s) = st.lock() {
            match export_sheet_to_pdf(&wb_title, &sh, &eval, &dest) {
                Ok(()) => {
                    s.set_toast(format!("PDF сохранён: {}", dest.display()), None);
                    let _ = open_file_in_shell(&dest);
                }
                Err(err) => s.set_toast(err, None),
            }
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_attach_receipt_to_row(move |row| {
        let Some(src) = pick_open_file(
            "Прикрепить чек / фото / PDF к строке",
            "Чеки и документы (*.png;*.jpg;*.jpeg;*.webp;*.pdf)",
            "*.png;*.jpg;*.jpeg;*.webp;*.pdf",
        ) else {
            return;
        };
        if let Ok(mut s) = st.lock() {
            let Ok(bytes) = std::fs::read(&src) else {
                s.set_toast("Не удалось прочитать файл вложения", None);
                return;
            };
            let ext = src.extension().and_then(|e| e.to_str()).unwrap_or("bin").to_lowercase();
            let blob_id = format!("receipt_{}.{ext}", generate_joplin_id());
            let dest = s.platform.paths().blobs_dir.join(&blob_id);
            let write_res = if let Some(vault) = s.vault_manager.vault() {
                vault.encrypt_bytes(&bytes).map_err(|e| e.to_string()).and_then(|enc| std::fs::write(&dest, enc).map_err(|e| e.to_string()))
            } else {
                std::fs::write(&dest, &bytes).map_err(|e| e.to_string())
            };
            match write_res {
                Ok(()) => {
                    let r = row.max(0) as u32;
                    mutate_active_sheet(&mut s, true, |sh| {
                        sh.row_attachments.entry(r).or_default().push(blob_id);
                    });
                    s.set_toast(format!("Чек прикреплён к строке {}", r + 1), None);
                }
                Err(err) => s.set_toast(format!("Ошибка сохранения чека: {err}"), None),
            }
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_open_row_attachments(move |row| {
        if let Ok(s) = st.lock() {
            let r = row.max(0) as u32;
            let blob_opt = s.store.get_sheet(&s.tables.active_sheet_id)
                .and_then(|sh| sh.row_attachments.get(&r).and_then(|v| v.last().cloned()));
            if let Some(blob_id) = blob_opt {
                let src = s.platform.paths().blobs_dir.join(&blob_id);
                if let Ok(raw) = std::fs::read(&src) {
                    let plain = s.vault_manager.vault()
                        .and_then(|v| v.decrypt_bytes(&raw).ok())
                        .unwrap_or(raw);
                    let tmp = std::env::temp_dir().join(&blob_id);
                    if std::fs::write(&tmp, plain).is_ok() {
                        let _ = open_file_in_shell(&tmp);
                    }
                }
            }
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_create_task_from_row(move |row| {
        if let Ok(mut s) = st.lock() {
            let r = row.max(0) as u32;
            let wb_id = s.tables.active_workbook_id.clone();
            let sh_id = s.tables.active_sheet_id.clone();
            let wb_title = s.store.list_workbooks().into_iter().find(|x| x.id == wb_id).map(|x| x.title).unwrap_or_else(|| "Таблица".into());
            if let Some(sh) = s.store.get_sheet(&sh_id) {
                let row_summary: Vec<String> = sh.cells.get(&r)
                    .map(|cols| cols.values().map(|c| c.raw.trim().to_string()).filter(|v| !v.is_empty()).take(4).collect())
                    .unwrap_or_default();
                let title = if row_summary.is_empty() {
                    format!("Проверить строку {} ({})", r + 1, sh.name)
                } else {
                    row_summary.join(" · ")
                };
                let cref = format_cell_ref(r, 0);
                let folder_id = s.default_tasks_folder_id();
                let mut task = Note::new_text(folder_id, title.clone(), true);
                task.body_smart = format!(
                    "Создано из таблицы:\n\n[📊 {} / {} ({})](:/{}/{}/{})\n\nСтрока {}: {}",
                    wb_title, sh.name, cref, wb_id, sh_id, cref, r + 1, row_summary.join(" | ")
                );
                task.body_verbatim = task.body_smart.clone();
                task.todo_due = Some(Utc::now().timestamp_millis() + 3_600_000);
                let tid = task.id.clone();
                let tsnap = task.clone();
                let _ = s.store.upsert_note(task);
                crate::action_history_controller::record_notes_action(
                    &mut s,
                    format!("Задача из таблицы «{}»", title),
                    vec![],
                    vec![tsnap],
                    vec![tid],
                );
                s.mark_note_mutated();
                s.set_toast(format!("Создана задача «{}» со ссылкой на {}", title, cref), None);
            }
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_toggle_detached_window(move || {
        crate::table_window_controller::toggle_detached_table_window(&st, &w);
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_open_ai_for_tables(move || {
        if let Ok(mut s) = st.lock() {
            s.active_scope = ScopeFilter::Tables;
        }
        crate::ai_panel_controller::open_ai_studio_from_ui(&st, &w);
    });
}

pub fn import_table_from_path(
    state: &Arc<Mutex<AppState>>,
    weak: &Weak<MainWindow>,
    path: std::path::PathBuf,
) {
    let mut import_engine = ExcelImportEngine::FastCalamine;
    if let Ok(mut s) = state.lock() {
        import_engine = s.config.engines.excel_import;
        s.tables.import_busy = true;
        s.tables.import_progress_text = format!(
            "Импорт «{}» в фоновом потоке…",
            path.file_name().and_then(|n| n.to_str()).unwrap_or("файл")
        );
        s.tables.import_report_text.clear();
    }
    refresh(state, weak);

    let st_bg = state.clone();
    let w_bg = weak.clone();
    std::thread::spawn(move || {
        let t0 = std::time::Instant::now();
        let res = import_excel_or_csv_with_engine(&path, import_engine);
        let elapsed_ms = t0.elapsed().as_millis() as u64;
        let _ = slint::invoke_from_event_loop(move || {
            if let Ok(mut s) = st_bg.lock() {
                s.tables.import_busy = false;
                s.tables.import_progress_text.clear();
                s.bottleneck.record_if_slow("Импорт Excel/CSV", elapsed_ms);
                match res {
                    Ok((wb, sheets, report)) => {
                        let wb_id = wb.id.clone();
                        let wb_title = wb.title.clone();
                        let wb_snap = wb.clone();
                        let sh_snaps = sheets.clone();
                        let sh_ids: Vec<String> = sheets.iter().map(|sh| sh.id.clone()).collect();
                        let first_sh = sheets.first().map(|sh| sh.id.clone()).unwrap_or_default();
                        let _ = s.store.upsert_workbook(wb);
                        for sh in sheets {
                            let _ = s.store.upsert_sheet(sh, &wb_title, false);
                        }
                        crate::history_sync::record_tables_action(
                            &mut s,
                            format!("Импорт Excel «{}»", wb_title),
                            vec![],
                            vec![wb_snap],
                            vec![wb_id.clone()],
                            vec![],
                            sh_snaps,
                            sh_ids,
                            None,
                        );
                        {
                            let app = &mut *s;
                            app.tables.restore_sheet_position(app.store.as_ref(), &wb_id, &first_sh);
                        }
                        let root = s.platform.paths().data_root.clone();
                        s.tables.record_position(&root);
                        let req_name = match import_engine {
                            ExcelImportEngine::FastCalamine => "calamine",
                            ExcelImportEngine::StyledUmya => "umya-spreadsheet",
                        };
                        let warn_note = report.warnings.first().cloned().unwrap_or_default();
                        s.tables.last_import_engine_status = if warn_note.is_empty() {
                            format!("Импорт: {req_name} ({elapsed_ms} мс)")
                        } else {
                            format!("Импорт: {req_name} ({elapsed_ms} мс, {warn_note})")
                        };
                        let summary = if warn_note.is_empty() {
                            format!(
                                "Импортировано ({req_name}, {elapsed_ms} мс): {} лист. · {} ячеек · {} формул ({} в кэше)",
                                report.sheets_imported, report.cells_imported, report.formulas_imported, report.cached_complex_formulas
                            )
                        } else {
                            format!(
                                "Импортировано ({elapsed_ms} мс, {warn_note}): {} лист. · {} ячеек",
                                report.sheets_imported, report.cells_imported
                            )
                        };
                        s.tables.import_report_text = summary.clone();
                        s.push_log(summary.clone());
                        s.set_toast(summary, None);
                        s.mark_note_mutated_deferred();
                    }
                    Err(err) => {
                        let msg = format!("Ошибка импорта Excel: {err}");
                        s.tables.import_report_text = msg.clone();
                        s.record_error(msg.clone());
                        s.set_toast(msg, None);
                    }
                }
                if let Some(ui) = w_bg.upgrade() {
                    project_to_ui(&s, &ui);
                }
            }
        });
    });
}

fn sanitize_file_stem(s: &str) -> String {
    let clean: String = s
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
        .collect();
    if clean.is_empty() { "voicenote_table".into() } else { clean }
}
