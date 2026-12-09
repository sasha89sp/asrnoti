use crate::ai_panel_worker::{apply_ai_panel_preview, dispatch_ai_panel_request};
use crate::controller::refresh;
use crate::state::AppState;
use chrono::Utc;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use voicenote_core::{generate_joplin_id, AiParsingProfile, ScopeFilter};
use voicenote_infra::{AiAttachmentInput, AiModelTier, AiPanelContextMode, AiTableScope};
use voicenote_platform::{copy_text_to_clipboard, pick_open_file, read_text_from_clipboard};
use voicenote_ui::{
    AiActionChipUiItem, AiPanelState, AiPreviewRowUiItem, AiProfileUiItem, AiQueuedReceiptUiItem,
    MainWindow,
};

pub fn project_ai_panel_to_ui(state: &AppState, ui: &MainWindow) {
    let g = ui.global::<AiPanelState>();
    let ap = &state.ai_panel;
    g.set_open(ap.open);
    g.set_context_mode(
        match ap.context_mode {
            AiPanelContextMode::Notes => "notes",
            AiPanelContextMode::Tasks => "tasks",
            AiPanelContextMode::Tables => "tables",
        }
        .into(),
    );
    g.set_context_title(
        match ap.context_mode {
            AiPanelContextMode::Notes => "Заметки",
            AiPanelContextMode::Tasks => "Задачи",
            AiPanelContextMode::Tables => "Таблицы",
        }
        .into(),
    );
    g.set_model_tier(if ap.model_tier == AiModelTier::Pro { "pro" } else { "flash" }.into());
    g.set_table_scope(
        match ap.table_scope {
            AiTableScope::Selection => "selection",
            AiTableScope::HeaderPlus20 => "header20",
            AiTableScope::FullSheet => "full",
        }
        .into(),
    );
    g.set_busy(ap.busy);
    g.set_status_text(ap.status_text.clone().into());
    g.set_error_text(ap.error_text.clone().into());
    g.set_active_profile_id(ap.active_profile_id.clone().into());

    let chips: Vec<AiActionChipUiItem> = ap
        .actions_for_mode()
        .into_iter()
        .map(|(id, lbl)| AiActionChipUiItem { id: id.into(), label: lbl.into() })
        .collect();
    g.set_action_chips(ModelRc::from(Rc::new(VecModel::from(chips))));

    let profiles: Vec<AiProfileUiItem> = state
        .store
        .list_ai_profiles()
        .into_iter()
        .map(|p| AiProfileUiItem {
            is_active: p.id == ap.active_profile_id,
            id: p.id.into(),
            name: p.name.into(),
        })
        .collect();
    g.set_profiles(ModelRc::from(Rc::new(VecModel::from(profiles))));

    let att_names: Vec<SharedString> = ap.attachments.iter().map(|a| a.file_name.clone().into()).collect();
    g.set_attached_files(ModelRc::from(Rc::new(VecModel::from(att_names))));

    let q_items: Vec<AiQueuedReceiptUiItem> = ap
        .offline_queue
        .iter()
        .map(|q| AiQueuedReceiptUiItem {
            id: q.id.clone().into(),
            file_name: q.file_name.clone().into(),
            status_label: if q.status == "waiting_network" { "⏳ Ждёт сети" } else { "⚠ Ошибка" }.into(),
        })
        .collect();
    g.set_offline_queue(ModelRc::from(Rc::new(VecModel::from(q_items))));

    if let Some(prev) = &ap.preview {
        g.set_has_preview(true);
        g.set_preview_reply(prev.reply.clone().into());
        g.set_preview_note_md(prev.note_markdown.clone().unwrap_or_default().into());
        g.set_preview_formula(prev.table_formula.clone().unwrap_or_default().into());
        g.set_preview_tasks_count(prev.draft_tasks.len() as i32);
        g.set_raw_response(prev.raw_response.clone().into());
        let rows: Vec<AiPreviewRowUiItem> = prev
            .table_rows
            .iter()
            .map(|r| AiPreviewRowUiItem {
                summary: r.cells.join(" | ").into(),
                is_duplicate: r.is_duplicate_warning,
                duplicate_reason: r.duplicate_reason.clone().into(),
            })
            .collect();
        g.set_preview_rows(ModelRc::from(Rc::new(VecModel::from(rows))));
    } else {
        g.set_has_preview(false);
        g.set_preview_reply(SharedString::new());
        g.set_preview_note_md(SharedString::new());
        g.set_preview_formula(SharedString::new());
        g.set_preview_tasks_count(0);
        g.set_preview_rows(ModelRc::from(Rc::new(VecModel::from(Vec::new()))));
    }
}

pub fn open_ai_panel_for_active_scope(s: &mut AppState) {
    s.ai_panel.context_mode = match s.active_scope {
        ScopeFilter::Tables => AiPanelContextMode::Tables,
        ScopeFilter::Todo => AiPanelContextMode::Tasks,
        _ => AiPanelContextMode::Notes,
    };
    s.ai_panel.open = true;
}

pub fn bind_ai_panel_callbacks(ui: &MainWindow, state: &Arc<Mutex<AppState>>) {
    let g = ui.global::<AiPanelState>();
    let weak = ui.as_weak();

    let (st, w) = (state.clone(), weak.clone());
    g.on_open_for_current_context(move || {
        if let Ok(mut s) = st.lock() { open_ai_panel_for_active_scope(&mut s); }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_close_panel(move || {
        if let Ok(mut s) = st.lock() { s.ai_panel.open = false; }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_set_context_mode(move |m| {
        if let Ok(mut s) = st.lock() {
            s.ai_panel.context_mode = match m.as_str() {
                "tasks" => AiPanelContextMode::Tasks,
                "tables" => AiPanelContextMode::Tables,
                _ => AiPanelContextMode::Notes,
            };
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_set_model_tier(move |t| {
        if let Ok(mut s) = st.lock() {
            s.ai_panel.model_tier = if t.as_str() == "pro" { AiModelTier::Pro } else { AiModelTier::Flash };
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_set_table_scope(move |sc| {
        if let Ok(mut s) = st.lock() {
            s.ai_panel.table_scope = match sc.as_str() {
                "selection" => AiTableScope::Selection,
                "full" => AiTableScope::FullSheet,
                _ => AiTableScope::HeaderPlus20,
            };
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_run_quick_action(move |action_id| {
        let prompt = w.upgrade().map(|u| u.global::<AiPanelState>().get_prompt_input().to_string()).unwrap_or_default();
        dispatch_ai_panel_request(&st, &w, prompt, Some(action_id.to_string()));
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_run_prompt(move |prompt| {
        dispatch_ai_panel_request(&st, &w, prompt.to_string(), None);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_refine_preview(move |refine_text| {
        let prev_summary = st.lock().ok().and_then(|s| s.ai_panel.preview.as_ref().map(|p| p.raw_response.clone())).unwrap_or_default();
        let combined = format!("Предыдущий вариант ответа:\n{prev_summary}\n\nУточнение пользователя: {}", refine_text.trim());
        dispatch_ai_panel_request(&st, &w, combined, None);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_stop_request(move || {
        if let Ok(mut s) = st.lock() {
            s.ai_panel.cancel_flag.store(true, Ordering::SeqCst);
            s.ai_panel.busy = false;
            s.ai_panel.status_text = "Запрос остановлен пользователем.".into();
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_retry_last_request(move || {
        let last = st.lock().ok().map(|s| (s.ai_panel.last_prompt.clone(), s.ai_panel.last_action_id.clone()));
        if let Some((prompt, action)) = last {
            dispatch_ai_panel_request(&st, &w, prompt, action);
        }
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_voice_dictate_prompt(move || {
        if let Ok(mut s) = st.lock() {
            if !s.last_transcript.trim().is_empty() {
                let txt = s.last_transcript.clone();
                if let Some(ui) = w.upgrade() {
                    ui.global::<AiPanelState>().set_prompt_input(txt.into());
                }
                s.set_toast("Последняя диктовка вставлена в поле ИИ", None);
            } else {
                s.set_toast("Нажмите «Записать» — текст автоматически попадёт в запрос ИИ", None);
            }
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_select_profile(move |pid| {
        if let Ok(mut s) = st.lock() {
            let p = pid.to_string();
            s.ai_panel.active_profile_id = if s.ai_panel.active_profile_id == p { String::new() } else { p };
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_save_current_profile(move |name| {
        if let Ok(mut s) = st.lock() {
            let clean = name.trim().to_string();
            let instruction = w.upgrade()
                .map(|u| u.global::<AiPanelState>().get_prompt_input().to_string())
                .filter(|t| !t.trim().is_empty())
                .unwrap_or_else(|| s.ai_panel.last_prompt.clone());
            if !clean.is_empty() && !instruction.trim().is_empty() {
                let now = Utc::now().to_rfc3339();
                let prof = AiParsingProfile {
                    id: generate_joplin_id(),
                    name: clean.clone(),
                    workbook_id: Some(s.tables.active_workbook_id.clone()),
                    sheet_id: Some(s.tables.active_sheet_id.clone()),
                    prompt_instructions: instruction,
                    column_mapping_json: "{}".into(),
                    created_at: now.clone(),
                    updated_at: now,
                    deleted_at: None,
                    rev: 1,
                };
                let pid = prof.id.clone();
                let _ = s.store.upsert_ai_profile(prof);
                s.ai_panel.active_profile_id = pid;
                s.mark_note_mutated();
                s.set_toast(format!("Профиль разбора «{clean}» сохранён в базу и синхронизируется по WebDAV"), None);
            }
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_delete_active_profile(move || {
        if let Ok(mut s) = st.lock() {
            let pid = s.ai_panel.active_profile_id.clone();
            if !pid.is_empty() {
                let _ = s.store.delete_ai_profile(&pid);
                s.ai_panel.active_profile_id.clear();
                s.set_toast("Профиль разбора удалён", None);
            }
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_pick_attachments(move || {
        let Some(path) = pick_open_file(
            "Выбрать чек / фото / PDF для ИИ (до 5 файлов)",
            "Чеки и документы (*.png;*.jpg;*.jpeg;*.webp;*.pdf)",
            "*.png;*.jpg;*.jpeg;*.webp;*.pdf",
        ) else {
            return;
        };
        if let Ok(mut s) = st.lock() {
            if s.ai_panel.attachments.len() >= 5 {
                s.set_toast("Максимум 5 файлов за один разбор", None);
            } else if let Ok(bytes) = std::fs::read(&path) {
                let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("receipt.bin").to_string();
                let mime_type = guess_mime(&file_name).into();
                s.ai_panel.attachments.push(AiAttachmentInput { file_name, mime_type, bytes });
            }
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_paste_clipboard_attachment(move || {
        if let Ok(mut s) = st.lock() {
            if let Some(text) = read_text_from_clipboard() {
                if !text.trim().is_empty() {
                    if let Some(ui) = w.upgrade() {
                        ui.global::<AiPanelState>().set_prompt_input(text.into());
                    }
                    s.set_toast("Текст из буфера обмена вставлен для разбора ИИ", None);
                }
            }
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_clear_attachments(move || {
        if let Ok(mut s) = st.lock() { s.ai_panel.attachments.clear(); }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_retry_offline_queue(move || {
        let first = st.lock().ok().and_then(|s| s.ai_panel.offline_queue.first().cloned());
        if let Some(item) = first {
            if let Ok(mut s) = st.lock() {
                if let Ok(bytes) = std::fs::read(&item.blob_path) {
                    s.ai_panel.attachments = vec![AiAttachmentInput {
                        file_name: item.file_name.clone(),
                        mime_type: item.mime_type.clone(),
                        bytes,
                    }];
                    s.ai_panel.offline_queue.retain(|x| x.id != item.id);
                    let root = s.platform.paths().data_root.clone();
                    s.ai_panel.persist_offline_queue(&root);
                }
            }
            dispatch_ai_panel_request(&st, &w, item.prompt, Some("parse_receipt".into()));
        }
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_remove_offline_queue_item(move |qid| {
        if let Ok(mut s) = st.lock() {
            s.ai_panel.offline_queue.retain(|x| x.id != qid.as_str());
            let root = s.platform.paths().data_root.clone();
            s.ai_panel.persist_offline_queue(&root);
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_apply_preview(move || {
        if let Ok(mut s) = st.lock() {
            apply_ai_panel_preview(&mut s);
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_copy_preview_reply(move || {
        if let Ok(mut s) = st.lock() {
            if let Some(prev) = &s.ai_panel.preview {
                let txt = prev.note_markdown.as_deref().unwrap_or(&prev.reply);
                let _ = copy_text_to_clipboard(txt);
                s.set_toast("Ответ ИИ скопирован", None);
            }
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_clear_preview(move || {
        if let Ok(mut s) = st.lock() {
            s.ai_panel.preview = None;
            s.ai_panel.error_text.clear();
            s.ai_panel.status_text.clear();
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_open_legacy_tasks_chat(move || {
        if let Ok(mut s) = st.lock() { s.ai_panel.open = false; }
        if let Some(ui) = w.upgrade() { ui.set_ai_assistant_open(true); }
        refresh(&st, &w);
    });
}

fn guess_mime(name: &str) -> &'static str {
    let l = name.to_lowercase();
    if l.ends_with(".png") { "image/png" }
    else if l.ends_with(".webp") { "image/webp" }
    else if l.ends_with(".pdf") { "application/pdf" }
    else { "image/jpeg" }
}
