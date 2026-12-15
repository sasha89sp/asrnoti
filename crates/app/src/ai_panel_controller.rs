pub use crate::ai_panel_presenter::project_ai_panel_to_ui;

use crate::ai_local_bridge::{
    bind_ai_studio_local_and_style_callbacks, spawn_discover_local_models,
    sync_embedded_local_readiness,
};
use crate::ai_panel_worker::{
    dequeue_first_offline_item, dispatch_ai_studio_request, enqueue_current_attachments_e2ee,
};
use crate::ai_studio_apply::apply_ai_studio_preview;
use crate::ai_studio_context::{
    capture_context_for_open, start_new_free_chat, sync_context_mode_and_default_target,
    toggle_picker_item,
};
use crate::controller::refresh;
use crate::state::AppState;
use chrono::Utc;
use slint::ComponentHandle;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use voicenote_core::{
    generate_joplin_id, AiCustomCommand, AiEngineKind, AiParsingProfile, AiTargetKind,
    LocalLlmProvider,
};
use voicenote_infra::{AiAttachmentInput, AiTableScope};
use voicenote_platform::{copy_text_to_clipboard, pick_open_file, read_text_from_clipboard};
use voicenote_ui::{AiPanelState, MainWindow};

pub fn open_ai_panel_for_active_scope(s: &mut AppState) {
    if s.active_scope != voicenote_core::ScopeFilter::AiStudio {
        s.ai_panel.previous_scope = s.active_scope;
        capture_context_for_open(s);
    }
    if s.platform.is_mobile() || s.ai_panel.dock_mode == "full" {
        s.active_folder = None;
        s.active_scope = voicenote_core::ScopeFilter::AiStudio;
    }
    s.ai_panel.open = true;
}

pub fn open_ai_studio_from_sidebar(s: &mut AppState) {
    if s.active_scope != voicenote_core::ScopeFilter::AiStudio {
        s.ai_panel.previous_scope = s.active_scope;
        if s.config.ai_studio_sidebar_captures_context {
            capture_context_for_open(s);
        } else if !s.ai_panel.context_items.is_empty()
            || !s.ai_panel.active_context_key.is_empty()
            || (s.ai_panel.messages.is_empty() && s.ai_panel.preview.is_none())
        {
            if !s.ai_panel.messages.is_empty() {
                crate::ai_panel_worker::persist_current_session(s);
            }
            start_new_free_chat(s);
            s.ai_panel.active_context_key.clear();
        } else {
            sync_context_mode_and_default_target(s);
        }
    }
    s.active_folder = None;
    s.active_scope = voicenote_core::ScopeFilter::AiStudio;
    s.ai_panel.dock_mode = "full".into();
    s.ai_panel.open = true;
    if !cfg!(target_os = "android") && s.config.local_llm.provider == LocalLlmProvider::EmbeddedLlamaServer {
        sync_embedded_local_readiness(s);
    }
}

pub fn open_ai_studio_from_ui(state: &Arc<Mutex<AppState>>, weak: &slint::Weak<MainWindow>) {
    let need_discover = if let Ok(mut s) = state.lock() {
        open_ai_panel_for_active_scope(&mut s);
        let ep = if !s.config.local_llm.endpoint_url.trim().is_empty() {
            s.config.local_llm.endpoint_url.clone()
        } else {
            s.ai_panel.prefs.local_endpoint_url.clone()
        };
        if let Some(u) = weak.upgrade() {
            u.set_in_settings(false);
            let apg = u.global::<AiPanelState>();
            apg.set_style_prompt_input(s.ai_panel.prefs.style_prompt.clone().into());
            apg.set_local_endpoint_input(ep.into());
        }
        if !cfg!(target_os = "android")
            && s.config.local_llm.provider == LocalLlmProvider::EmbeddedLlamaServer
        {
            sync_embedded_local_readiness(&mut s);
            false
        } else {
            s.ai_panel.engine == AiEngineKind::Local && !s.ai_panel.local_server_checked
        }
    } else { false };
    refresh(state, weak);
    if need_discover { spawn_discover_local_models(state, weak); }
}

pub fn bind_ai_panel_callbacks(ui: &MainWindow, state: &Arc<Mutex<AppState>>) {
    let g = ui.global::<AiPanelState>();
    let weak = ui.as_weak();

    let (st, w) = (state.clone(), weak.clone());
    g.on_open_for_current_context(move || open_ai_studio_from_ui(&st, &w));

    let (st, w) = (state.clone(), weak.clone());
    g.on_close_panel(move || {
        if let Ok(mut s) = st.lock() {
            if s.ai_panel.busy {
                s.ai_panel.cancel_flag.store(true, Ordering::SeqCst);
                s.ai_panel.busy = false;
            }
            s.ai_panel.open = false;
            if s.active_scope == voicenote_core::ScopeFilter::AiStudio {
                s.active_scope = s.ai_panel.previous_scope;
            }
        }
        if let Some(u) = w.upgrade() {
            let apg = u.global::<AiPanelState>();
            apg.set_picker_open(false); apg.set_history_open(false); apg.set_style_open(false);
            apg.set_target_menu_open(false); apg.set_local_model_menu_open(false);
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_start_new_chat(move || {
        if let Ok(mut s) = st.lock() { start_new_free_chat(&mut s); }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_set_engine(move |eng| {
        let need_discover = if let Ok(mut s) = st.lock() {
            s.ai_panel.engine = AiEngineKind::from_key(eng.as_str());
            s.ai_panel.prefs.engine_key = s.ai_panel.engine.as_key().into();
            let prefs = s.ai_panel.prefs.clone();
            let _ = s.store.save_ai_studio_prefs(&prefs);
            s.ai_panel.error_text.clear();
            s.ai_panel.engine == AiEngineKind::Local && !s.ai_panel.local_server_checked
        } else { false };
        refresh(&st, &w);
        if need_discover { spawn_discover_local_models(&st, &w); }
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

    let st = state.clone();
    g.on_set_split_ratio(move |r| {
        if let Ok(mut s) = st.lock() {
            let clamped = r.clamp(0.32, 0.68);
            s.ai_panel.split_ratio = clamped;
            s.ai_panel.prefs.split_ratio_pct = (clamped * 100.0).round() as u8;
            let prefs = s.ai_panel.prefs.clone();
            let _ = s.store.save_ai_studio_prefs(&prefs);
        }
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_remove_context_chip(move |id| {
        if let Ok(mut s) = st.lock() {
            s.ai_panel.context_items.retain(|c| c.id != id.as_str());
            sync_context_mode_and_default_target(&mut s);
        }
        refresh(&st, &w);
    });
    let (st, w) = (state.clone(), weak.clone());
    g.on_open_picker(move || {
        if let Some(u) = w.upgrade() { u.global::<AiPanelState>().set_picker_open(true); }
        refresh(&st, &w);
    });
    let (st, w) = (state.clone(), weak.clone());
    g.on_set_picker_tab(move |tab| {
        if let Ok(mut s) = st.lock() { s.ai_panel.picker_tab = tab.to_string(); }
        refresh(&st, &w);
    });
    let (st, w) = (state.clone(), weak.clone());
    g.on_set_picker_query(move |q| {
        if let Ok(mut s) = st.lock() { s.ai_panel.picker_query = q.to_string(); }
        refresh(&st, &w);
    });
    let (st, w) = (state.clone(), weak.clone());
    g.on_toggle_picker_item(move |id| {
        if let Ok(mut s) = st.lock() { toggle_picker_item(&mut s, id.as_str()); }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_run_quick_action(move |action_id| {
        let prompt = w.upgrade().map(|u| u.global::<AiPanelState>().get_prompt_input().to_string()).unwrap_or_default();
        dispatch_ai_studio_request(&st, &w, prompt, Some(action_id.to_string()), true, false);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_run_prompt(move |prompt| {
        dispatch_ai_studio_request(&st, &w, prompt.to_string(), None, false, false);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_build_structured_edits(move || {
        let prompt = w.upgrade().map(|u| u.global::<AiPanelState>().get_prompt_input().to_string()).unwrap_or_default();
        let text = if prompt.trim().is_empty() {
            "Собери структурированные правки для правого предпросмотра на основе текущего диалога и контекста.".into()
        } else { prompt };
        dispatch_ai_studio_request(&st, &w, text, None, true, false);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_refine_preview(move |refine_text| {
        let prev_raw = st.lock().ok().and_then(|s| s.ai_panel.preview.as_ref().map(|p| p.raw_response.clone())).unwrap_or_default();
        let combined = format!("Предыдущий вариант предпросмотра:\n{prev_raw}\n\nУточнение пользователя: {}", refine_text.trim());
        dispatch_ai_studio_request(&st, &w, combined, None, true, false);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_stop_request(move || {
        if let Ok(mut s) = st.lock() {
            s.ai_panel.cancel_flag.store(true, Ordering::SeqCst);
            s.ai_panel.busy = false;
            s.ai_panel.streaming_text.clear();
            s.ai_panel.status_text = "Генерация остановлена.".into();
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_retry_last_request(move || {
        let last = st.lock().ok().map(|s| (s.ai_panel.last_prompt.clone(), s.ai_panel.last_action_id.clone(), s.ai_panel.last_force_structured));
        if let Some((prompt, action, structured)) = last {
            dispatch_ai_studio_request(&st, &w, prompt, action, structured, false);
        }
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_retry_strict_json(move || {
        let last = st.lock().ok().map(|s| (s.ai_panel.last_prompt.clone(), s.ai_panel.last_action_id.clone()));
        if let Some((prompt, action)) = last {
            dispatch_ai_studio_request(&st, &w, prompt, action, true, true);
        }
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_insert_fallback_as_text(move || {
        if let Ok(mut s) = st.lock() {
            if let Some(prev) = &mut s.ai_panel.preview {
                if prev.note_markdown.is_none() { prev.note_markdown = Some(prev.reply.clone()); }
            }
            s.ai_panel.json_fallback_visible = false;
            s.ai_panel.right_pane_mode = "preview".into();
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_copy_chat_message(move |mid| {
        if let Ok(mut s) = st.lock() {
            if let Some(msg) = s.ai_panel.messages.iter().find(|m| m.id == mid.as_str()) {
                let _ = copy_text_to_clipboard(&msg.text);
                s.set_toast("Ответ скопирован в буфер обмена", None);
            }
        }
        refresh(&st, &w);
    });

    bind_models_and_preview_callbacks(&g, state, &weak);
    crate::ai_agent_controller::bind_ai_agent_callbacks(ui, state);
}

fn bind_models_and_preview_callbacks(g: &AiPanelState<'_>, state: &Arc<Mutex<AppState>>, weak: &slint::Weak<MainWindow>) {
    bind_ai_studio_local_and_style_callbacks(g, state, weak);

    let (st, w) = (state.clone(), weak.clone());
    g.on_add_custom_command(move |label, prompt| {
        if let Ok(mut s) = st.lock() {
            let (l, p) = (label.trim().to_string(), prompt.trim().to_string());
            if !l.is_empty() && !p.is_empty() {
                let cmd = AiCustomCommand {
                    id: generate_joplin_id(), label: l, prompt: p,
                    scope_hint: "all".into(), rev: 1, updated_at: Utc::now().to_rfc3339(),
                };
                let _ = s.store.upsert_ai_custom_command(&cmd);
                s.ai_panel.custom_commands = s.store.list_ai_custom_commands();
                s.mark_note_mutated();
                if let Some(u) = w.upgrade() {
                    let apg = u.global::<AiPanelState>();
                    apg.set_new_cmd_label("".into()); apg.set_new_cmd_prompt("".into());
                }
            }
        }
        refresh(&st, &w);
    });
    let (st, w) = (state.clone(), weak.clone());
    g.on_delete_custom_command(move |cid| {
        if let Ok(mut s) = st.lock() {
            let _ = s.store.delete_ai_custom_command(cid.as_str());
            s.ai_panel.custom_commands = s.store.list_ai_custom_commands();
            s.mark_note_mutated();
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
            let instruction = w.upgrade().map(|u| u.global::<AiPanelState>().get_prompt_input().to_string())
                .filter(|t| !t.trim().is_empty()).unwrap_or_else(|| s.ai_panel.last_prompt.clone());
            if !clean.is_empty() && !instruction.trim().is_empty() {
                let now = Utc::now().to_rfc3339();
                let prof = AiParsingProfile {
                    id: generate_joplin_id(), name: clean.clone(),
                    workbook_id: Some(s.tables.active_workbook_id.clone()),
                    sheet_id: Some(s.tables.active_sheet_id.clone()),
                    prompt_instructions: instruction, column_mapping_json: "{}".into(),
                    created_at: now.clone(), updated_at: now, deleted_at: None, rev: 1,
                };
                let pid = prof.id.clone();
                let _ = s.store.upsert_ai_profile(prof);
                s.ai_panel.active_profile_id = pid;
                s.mark_note_mutated();
                s.set_toast(format!("Правило «{clean}» сохранено"), None);
            }
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_delete_active_profile(move || {
        if let Ok(mut s) = st.lock() {
            let pid = s.ai_panel.active_profile_id.clone();
            if !pid.is_empty() { let _ = s.store.delete_ai_profile(&pid); s.ai_panel.active_profile_id.clear(); }
        }
        refresh(&st, &w);
    });
    let (st, w) = (state.clone(), weak.clone());
    g.on_pick_attachments(move || {
        let Some(path) = pick_open_file("Выбрать чек / фото / PDF (до 5 файлов)", "Документы (*.png;*.jpg;*.jpeg;*.webp;*.pdf)", "*.png;*.jpg;*.jpeg;*.webp;*.pdf") else { return };
        if let Ok(mut s) = st.lock() {
            if s.ai_panel.attachments.len() >= 5 { s.set_toast("Максимум 5 вложений за один запрос", None); }
            else if let Ok(bytes) = std::fs::read(&path) {
                let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file.bin").to_string();
                s.ai_panel.attachments.push(AiAttachmentInput { mime_type: guess_mime(&file_name).into(), file_name, bytes });
            }
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_paste_clipboard_attachment(move || {
        if let Ok(mut s) = st.lock() {
            if let Some(text) = read_text_from_clipboard().filter(|t| !t.trim().is_empty()) {
                if let Some(ui) = w.upgrade() { ui.global::<AiPanelState>().set_prompt_input(text.into()); }
                s.set_toast("Текст из буфера вставлен в ИИ-Студию", None);
            }
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_clear_attachments(move || { if let Ok(mut s) = st.lock() { s.ai_panel.attachments.clear(); } refresh(&st, &w); });

    let (st, w) = (state.clone(), weak.clone());
    g.on_enqueue_offline_request(move || { if let Ok(mut s) = st.lock() { enqueue_current_attachments_e2ee(&mut s); } refresh(&st, &w); });

    let (st, w) = (state.clone(), weak.clone());
    g.on_retry_offline_queue(move || {
        if let Some(p) = st.lock().ok().and_then(|mut s| dequeue_first_offline_item(&mut s)) {
            dispatch_ai_studio_request(&st, &w, p, Some("parse_receipt".into()), true, false);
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
    g.on_select_target(move |tid| { if let Ok(mut s) = st.lock() { s.ai_panel.active_target = AiTargetKind::from_key(tid.as_str()); } refresh(&st, &w); });

    let (st, w) = (state.clone(), weak.clone());
    g.on_rebuild_after_conflict(move || {
        let last = st.lock().ok().map(|mut s| { capture_context_for_open(&mut s); (s.ai_panel.last_prompt.clone(), s.ai_panel.last_action_id.clone()) });
        if let Some((p, a)) = last { dispatch_ai_studio_request(&st, &w, p, a, true, false); }
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_toggle_preview_task(move |idx| {
        if let Ok(mut s) = st.lock() {
            if let Some(t) = s.ai_panel.preview.as_mut().and_then(|p| p.draft_tasks.get_mut(idx as usize)) { t.selected = !t.selected; }
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_select_all_preview_tasks(move |sel| {
        if let Ok(mut s) = st.lock() {
            if let Some(p) = &mut s.ai_panel.preview { for t in &mut p.draft_tasks { t.selected = sel; } }
        }
        refresh(&st, &w);
    });

    let st = state.clone();
    g.on_preview_note_edited(move |txt| {
        if let Ok(mut s) = st.lock() { if let Some(p) = &mut s.ai_panel.preview { p.note_markdown = Some(txt.to_string()); } }
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_apply_preview(move || { if let Ok(mut s) = st.lock() { apply_ai_studio_preview(&mut s); } refresh(&st, &w); });

    let (st, w) = (state.clone(), weak.clone());
    g.on_copy_preview_reply(move || {
        if let Ok(mut s) = st.lock() {
            if let Some(prev) = &s.ai_panel.preview {
                let _ = copy_text_to_clipboard(prev.note_markdown.as_deref().unwrap_or(&prev.reply));
                s.set_toast("Результат скопирован", None);
            }
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_clear_preview(move || {
        if let Ok(mut s) = st.lock() {
            s.ai_panel.preview = None; s.ai_panel.active_preview_msg_id.clear();
            s.ai_panel.rev_conflict_text.clear(); s.ai_panel.json_fallback_visible = false;
            s.ai_panel.right_pane_mode = "overview".into();
        }
        refresh(&st, &w);
    });
    let (st, w) = (state.clone(), weak.clone());
    g.on_select_message_preview(move |mid| {
        if let Ok(mut s) = st.lock() { let _ = crate::ai_preview_history::select_preview_by_message_id(&mut s, mid.as_str()); }
        refresh(&st, &w);
    });
    let (st, w) = (state.clone(), weak.clone());
    g.on_step_preview_history(move |delta| {
        if let Ok(mut s) = st.lock() { let _ = crate::ai_preview_history::step_preview_history(&mut s, delta); }
        refresh(&st, &w);
    });
    let (st, w) = (state.clone(), weak.clone());
    g.on_open_history(move || {
        if let Ok(mut s) = st.lock() { s.ai_panel.sessions = s.store.list_ai_sessions(); }
        if let Some(u) = w.upgrade() { u.global::<AiPanelState>().set_history_open(true); }
        refresh(&st, &w);
    });
    let (st, w) = (state.clone(), weak.clone());
    g.on_load_session(move |sid| {
        if let Ok(mut s) = st.lock() {
            if let Some(se) = s.ai_panel.sessions.iter().find(|x| x.id == sid.as_str()).cloned() {
                s.ai_panel.session_id = se.id; s.ai_panel.messages = se.messages;
                crate::ai_preview_history::restore_latest_session_preview(&mut s);
            }
        }
        refresh(&st, &w);
    });
    let (st, w) = (state.clone(), weak.clone());
    g.on_delete_session(move |sid| {
        if let Ok(mut s) = st.lock() { let _ = s.store.delete_ai_session(sid.as_str()); s.ai_panel.sessions = s.store.list_ai_sessions(); }
        refresh(&st, &w);
    });
    let (st, w) = (state.clone(), weak.clone());
    g.on_toggle_notes_selection_mode(move || {
        if let Ok(mut s) = st.lock() {
            if s.ai_panel.notes_selection_mode || !s.checked_ids.is_empty() {
                s.ai_panel.notes_selection_mode = false; s.checked_ids.clear();
            } else { s.ai_panel.notes_selection_mode = true; }
        }
        refresh(&st, &w);
    });
}

fn guess_mime(name: &str) -> &'static str {
    let l = name.to_lowercase();
    if l.ends_with(".png") { "image/png" } else if l.ends_with(".webp") { "image/webp" } else if l.ends_with(".pdf") { "application/pdf" } else { "image/jpeg" }
}
