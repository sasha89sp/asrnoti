use crate::action_history_controller::record_notes_action;
use crate::controller::refresh;
use crate::presenter::project_to_ui;
use crate::state::AppState;
use crate::table_controller::{commit_cell_value, mutate_active_sheet};
use crate::todo_scheduler::sync_note_alarm_to_os;
use chrono::Utc;
use slint::Weak;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use voicenote_core::{generate_joplin_id, Note, TableCell};
use voicenote_infra::{
    build_sheet_ai_context, run_universal_ai_panel_request, AiPanelContextMode, AiPanelRequest,
    DraftTaskItem, QueuedReceiptItem,
};
use voicenote_ui::MainWindow;

pub fn dispatch_ai_panel_request(
    state: &Arc<Mutex<AppState>>,
    weak: &Weak<MainWindow>,
    user_prompt: String,
    action_id: Option<String>,
) {
    let job = if let Ok(mut s) = state.lock() {
        if s.ai_panel.busy {
            return;
        }
        if let Some(ui) = weak.upgrade() {
            let ui_key = ui.get_gemini_api_key().to_string();
            if !ui_key.trim().is_empty() {
                s.gemini_api_key = ui_key.trim().to_string();
            }
        }
        let cancel_flag = Arc::new(AtomicBool::new(false));
        s.ai_panel.cancel_flag = cancel_flag.clone();
        s.ai_panel.busy = true;
        s.ai_panel.error_text.clear();
        s.ai_panel.status_text.clear();
        s.ai_panel.last_prompt = user_prompt.clone();
        s.ai_panel.last_action_id = action_id.clone();

        let sheets = s.store.list_sheets(Some(&s.tables.active_workbook_id));
        let active_sheet = sheets
            .iter()
            .find(|sh| sh.id == s.tables.active_sheet_id)
            .cloned();
        let (sheet_ctx, few_shot) = build_sheet_ai_context(
            &sheets,
            &s.tables.active_sheet_id,
            s.ai_panel.table_scope,
            s.tables.selection_bounds(),
        );
        let active_profile = s
            .store
            .list_ai_profiles()
            .into_iter()
            .find(|p| p.id == s.ai_panel.active_profile_id);
        let note_ctx = s.selected_note().map(|n| (n.title, n.body_smart));
        let tasks_summary = s
            .store
            .list_notes()
            .into_iter()
            .filter(|n| !n.is_trashed && n.is_todo && n.todo_completed.is_none())
            .take(25)
            .map(|n| format!("- {}", n.title))
            .collect::<Vec<_>>()
            .join("\n");

        let req = AiPanelRequest {
            mode: s.ai_panel.context_mode,
            model_tier: s.ai_panel.model_tier,
            table_scope: s.ai_panel.table_scope,
            user_prompt,
            action_id,
            note_context: note_ctx,
            tasks_summary,
            sheet_context: sheet_ctx,
            few_shot_examples: few_shot,
            active_profile,
            default_notebook: "Задачи".into(),
            attachments: s.ai_panel.attachments.clone(),
        };
        Some((
            s.gemini_api_key.clone(),
            s.config.gemini.clone(),
            req,
            active_sheet,
            cancel_flag,
        ))
    } else {
        None
    };
    refresh(state, weak);

    let Some((api_key, gemini_cfg, req, active_sheet, cancel_flag)) = job else {
        return;
    };
    let (st_bg, w_bg) = (state.clone(), weak.clone());
    std::thread::spawn(move || {
        let outcome =
            run_universal_ai_panel_request(&api_key, &gemini_cfg, &req, active_sheet.as_ref());
        let _ = slint::invoke_from_event_loop(move || {
            if cancel_flag.load(Ordering::SeqCst) {
                return;
            }
            let Ok(mut s) = st_bg.lock() else {
                return;
            };
            s.ai_panel.busy = false;
            match outcome {
                Ok(res) => {
                    s.ai_panel.preview = Some(res);
                    s.ai_panel.status_text =
                        "Готово — проверьте предпросмотр и нажмите «Применить».".into();
                }
                Err(err) => {
                    let msg = format!("Ошибка ИИ: {err}");
                    s.ai_panel.error_text = msg.clone();
                    if !s.ai_panel.attachments.is_empty()
                        && (msg.contains("Нет связи")
                            || msg.contains("timeout")
                            || msg.contains("API-ключ"))
                    {
                        enqueue_offline_receipts(&mut s);
                    }
                    s.record_error(msg);
                }
            }
            if let Some(ui) = w_bg.upgrade() {
                project_to_ui(&s, &ui);
            }
        });
    });
}

fn enqueue_offline_receipts(s: &mut AppState) {
    let root = s.platform.paths().data_root.clone();
    let blobs = s.platform.paths().blobs_dir.clone();
    let to_queue: Vec<_> = s.ai_panel.attachments.drain(..).collect();
    for att in to_queue {
        let qid = generate_joplin_id();
        let p = blobs.join(format!("aiq_{qid}_{}", att.file_name));
        if std::fs::write(&p, &att.bytes).is_ok() {
            s.ai_panel.offline_queue.push(QueuedReceiptItem {
                id: qid,
                workbook_id: s.tables.active_workbook_id.clone(),
                sheet_id: s.tables.active_sheet_id.clone(),
                file_name: att.file_name,
                mime_type: att.mime_type,
                blob_path: p.to_string_lossy().to_string(),
                profile_id: (!s.ai_panel.active_profile_id.is_empty())
                    .then(|| s.ai_panel.active_profile_id.clone()),
                prompt: s.ai_panel.last_prompt.clone(),
                created_at: Utc::now().to_rfc3339(),
                status: "waiting_network".into(),
            });
        }
    }
    s.ai_panel.persist_offline_queue(&root);
    s.ai_panel.status_text =
        "⏳ Чеки сохранены в офлайн-очередь — отправьте при появлении сети.".into();
}

pub fn apply_ai_panel_preview(s: &mut AppState) {
    let Some(prev) = s.ai_panel.preview.clone() else {
        return;
    };
    match s.ai_panel.context_mode {
        AiPanelContextMode::Tables => {
            if let Some(formula) = prev.table_formula {
                let (r, c) = (s.tables.active_row, s.tables.active_col);
                commit_cell_value(s, r, c, formula, true);
                s.set_toast("Формула вставлена в ячейку (можно отменить ↶)", None);
            }
            if !prev.table_rows.is_empty() {
                let mut attached_blob_ids = Vec::new();
                for att in s.ai_panel.attachments.drain(..) {
                    let ext = att.file_name.rsplit('.').next().unwrap_or("bin");
                    let bid = format!("receipt_{}.{ext}", generate_joplin_id());
                    let dest = s.platform.paths().blobs_dir.join(&bid);
                    let res = if let Some(v) = s.vault_manager.vault() {
                        v.encrypt_bytes(&att.bytes)
                            .ok()
                            .and_then(|enc| std::fs::write(&dest, enc).ok())
                    } else {
                        std::fs::write(&dest, &att.bytes).ok()
                    };
                    if res.is_some() {
                        attached_blob_ids.push(bid);
                    }
                }
                let count = prev.table_rows.len();
                mutate_active_sheet(s, true, |sh| {
                    let mut next_r = sh.max_used_row() + 1;
                    for row in &prev.table_rows {
                        for (c_idx, val) in row.cells.iter().enumerate() {
                            sh.set_cell(next_r, c_idx as u16, TableCell::with_raw(val.clone()));
                        }
                        if !attached_blob_ids.is_empty() {
                            sh.row_attachments
                                .entry(next_r)
                                .or_default()
                                .extend(attached_blob_ids.clone());
                        }
                        next_r += 1;
                    }
                });
                s.set_toast(format!("Добавлено строк: {count} (1 шаг Отмены ↶)"), None);
            }
        }
        AiPanelContextMode::Notes => {
            if let Some(md) = prev.note_markdown {
                if let Some(mut note) = s.selected_note() {
                    let before = note.clone();
                    crate::history_sync::push_note_local_snapshot(s, &before);
                    note.body_smart = md;
                    note.touch();
                    let after = note.clone();
                    let _ = s.store.upsert_note(note);
                    record_notes_action(
                        s,
                        "Применён результат ИИ к заметке",
                        vec![before],
                        vec![after],
                        vec![],
                    );
                    s.mark_note_mutated();
                    s.set_toast("Изменения ИИ применены к заметке (можно отменить ↶)", None);
                }
            }
            if !prev.draft_tasks.is_empty() {
                create_tasks_from_preview(s, &prev.draft_tasks);
            }
        }
        AiPanelContextMode::Tasks => {
            if !prev.draft_tasks.is_empty() {
                create_tasks_from_preview(s, &prev.draft_tasks);
            }
        }
    }
    s.ai_panel.preview = None;
}

fn create_tasks_from_preview(s: &mut AppState, tasks: &[DraftTaskItem]) {
    let fid = s.default_tasks_folder_id();
    let mut created_ids = Vec::new();
    let mut created_notes = Vec::new();
    for item in tasks {
        let mut note = Note::new_text(fid.clone(), item.title.clone(), true);
        note.body_smart = if item.body.is_empty() {
            format!("- [ ] {}", item.title)
        } else {
            item.body.clone()
        };
        note.todo_due = item.due_at_ms;
        note.todo_priority = item.priority.min(3);
        note.todo_repeat = (!item.recurrence.is_empty()).then(|| item.recurrence.clone());
        note.tags = item.tags.clone();
        sync_note_alarm_to_os(&note);
        created_ids.push(note.id.clone());
        created_notes.push(note.clone());
        let _ = s.store.upsert_note(note);
    }
    let count = created_ids.len();
    record_notes_action(
        s,
        format!("Создано задач ИИ ({count})"),
        vec![],
        created_notes,
        created_ids,
    );
    s.mark_note_mutated();
    s.set_toast(format!("Создано задач: {count} (можно отменить ↶)"), None);
}
