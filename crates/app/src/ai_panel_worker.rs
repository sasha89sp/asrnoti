use crate::ai_local_bridge::resolve_active_local_summary;
use crate::ai_studio_context::assemble_multi_context_block;
use crate::controller::refresh;
use crate::presenter::project_to_ui;
use crate::state::AppState;
use chrono::{Local, Utc};
use slint::{ComponentHandle, Weak};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use voicenote_core::{
    estimate_context_tokens, extract_thinking_segments, generate_joplin_id,
    is_informational_question, is_local_context_overflow, preserve_joplin_links,
    summarize_tool_call, wants_note_target, wants_table_target, wants_tasks_target, AiChatRole,
    AiContextItemKind, AiEngineKind, AiStudioMessage, AiStudioSession, AiTargetKind,
};
use voicenote_infra::{
    attachment_sha256_hex, decrypt_queued_payload_e2ee, encrypt_queued_payload_e2ee,
    parse_offline_task_list, run_ai_studio_streaming_request, AiAttachmentInput, AiPanelRequest,
    AiPanelResult, QueuedReceiptItem,
};
use voicenote_ui::{AiPanelState, MainWindow};

/// Dispatches an AI Studio request on a background thread with real SSE/NDJSON streaming,
/// Vision & Overflow guards, ask-vs-edit separation, SHA-256 attachment caching, Soft JSON
/// fallback, E2EE offline queue fallback, and SQLite session persistence.
pub fn dispatch_ai_studio_request(
    state: &Arc<Mutex<AppState>>,
    weak: &Weak<MainWindow>,
    user_prompt: String,
    action_id: Option<String>,
    force_structured: bool,
    force_strict_json: bool,
) {
    let job = state.lock().ok().and_then(|mut s| {
        if s.ai_panel.busy {
            return None;
        }
        if let Some(ui) = weak.upgrade() {
            let ui_key = ui.get_gemini_api_key().to_string();
            if !ui_key.trim().is_empty() {
                s.gemini_api_key = ui_key.trim().to_string();
            }
        }

        let clean_prompt = user_prompt.trim().to_string();
        let (resolved_action, resolved_prompt) = resolve_custom_or_builtin_action(&s, &clean_prompt, action_id);
        let is_coding = s.ai_panel.context_mode == voicenote_infra::AiPanelContextMode::Coding
            || s.ai_panel.active_target == AiTargetKind::CodingWorkspace;
        if is_coding && (!resolved_prompt.is_empty() || resolved_action.is_some()) {
            drop(s);
            crate::coding_worker::dispatch_coding_agent_request(state, weak, resolved_prompt, resolved_action, force_structured, force_strict_json);
            return None;
        }
        if resolved_prompt.is_empty() && resolved_action.is_none() && s.ai_panel.attachments.is_empty() {
            return None;
        }

        // Fast deterministic offline list -> tasks parser (0 LLM wait, ideal for 20-50 line lists)
        if resolved_action.as_deref() == Some("offline_parse_list") {
            let (multi_ctx_off, _, _, _, _) = assemble_multi_context_block(&s);
            let source_text = if !resolved_prompt.is_empty() {
                resolved_prompt.clone()
            } else if let Some(prev_user) = s.ai_panel.messages.iter().rev().find(|m| m.role == AiChatRole::User && !m.text.trim().is_empty()) {
                prev_user.text.clone()
            } else {
                multi_ctx_off
            };
            let draft_tasks = parse_offline_task_list(&source_text, "Задачи", Local::now());
            s.ai_panel.error_text.clear();
            if draft_tasks.is_empty() {
                s.ai_panel.error_text = "Вставьте список задач в поле ввода или отправьте его в чат, затем нажмите «Список → задачи (без ИИ)».".into();
                return None;
            }
            if !resolved_prompt.is_empty() {
                s.ai_panel.messages.push(AiStudioMessage {
                    id: generate_joplin_id(), role: AiChatRole::User, text: resolved_prompt,
                    time_label: Local::now().format("%H:%M").to_string(),
                    has_preview_badge: false, raw_json: String::new(),
                    thinking: String::new(), thinking_secs: 0, tool_summary: String::new(), tool_status: String::new(),
                });
                if let Some(ui) = weak.upgrade() {
                    ui.global::<AiPanelState>().set_prompt_input("".into());
                }
            }
            let count = draft_tasks.len();
            let raw_tasks_json = serde_json::json!({
                "reply": format!("Разобрано без ИИ: {count} задач."),
                "tasks": draft_tasks.iter().map(|t| serde_json::json!({
                    "title": t.title, "body": t.body, "due": t.due_label,
                    "priority": t.priority, "recurrence": t.recurrence,
                    "tags": t.tags, "notebook": t.notebook_name,
                })).collect::<Vec<_>>()
            }).to_string();
            let reply_txt = format!("Мгновенно разобрано задач (без ИИ): {count}. Нажмите «Выполнить» ниже или проверьте справа.");
            let msg_id = generate_joplin_id();
            s.ai_panel.messages.push(AiStudioMessage {
                id: msg_id.clone(), role: AiChatRole::Assistant, text: reply_txt.clone(),
                time_label: Local::now().format("%H:%M").to_string(),
                has_preview_badge: true, raw_json: raw_tasks_json.clone(),
                thinking: String::new(), thinking_secs: 0,
                tool_summary: format!("Создать задач: {count}"), tool_status: "pending".into(),
            });
            s.ai_panel.active_target = AiTargetKind::Tasks;
            s.ai_panel.active_preview_msg_id = msg_id;
            s.ai_panel.json_fallback_visible = false;
            s.ai_panel.right_pane_mode = "preview".into();
            if s.platform.is_mobile() { s.ai_panel.mobile_tab = "preview".into(); }
            s.ai_panel.preview = Some(AiPanelResult {
                reply: reply_txt,
                raw_response: raw_tasks_json,
                draft_tasks,
                ..Default::default()
            });
            s.ai_panel.status_text = format!("Готово (офлайн-парсер): {count} задач в предпросмотре справа.");
            persist_current_session(&mut s);
            return None;
        }

        // Guard 1: Local Vision capability check when visual files are attached
        let is_local = s.ai_panel.engine == AiEngineKind::Local;
        let (local_model_id, local_short_label, local_supports_vision, local_max_ctx, _) =
            resolve_active_local_summary(&s);
        if is_local && s.ai_panel.has_visual_attachments() && !local_supports_vision {
            s.ai_panel.error_text = format!(
                "Модель «{local_short_label}» не поддерживает фото/PDF. Выберите Vision-модель (Qwen 3.5 / Qwen 2.5 VL / Gemma 3 Vision) или переключитесь на Gemini Flash."
            );
            return None;
        }

        let (multi_ctx, few_shot, total_chars, img_count, pdf_count) = assemble_multi_context_block(&s);
        let tokens = estimate_context_tokens(total_chars + resolved_prompt.chars().count(), img_count, pdf_count);
        // Guard 2: Strict Local Context Overflow guard
        if is_local_context_overflow(tokens, is_local, local_max_ctx) {
            s.ai_panel.error_text = format!(
                "Контекст (~{tokens} ток.) превышает лимит локальной модели ({local_max_ctx} ток.). Сократите охват до «Шапка + 20» или переключитесь на Gemini Flash."
            );
            return None;
        }

        let ask_only = !force_structured
            && !force_strict_json
            && resolved_action.is_none()
            && s.ai_panel.attachments.is_empty()
            && (s.ai_panel.agent_mode == "chat" || is_informational_question(&resolved_prompt));

        let has_sheet_ctx = s.ai_panel.context_items.iter().any(|c| {
            matches!(c.kind, AiContextItemKind::Workbook | AiContextItemKind::Sheet | AiContextItemKind::SheetRange)
        });
        if !ask_only && wants_tasks_target(&resolved_prompt, resolved_action.as_deref()) {
            // Switch to Tasks even if previous target was ActiveSheet when no table is attached in context
            if !has_sheet_ctx || resolved_action.as_deref() == Some("extract_tasks") || resolved_action.as_deref() == Some("bulk_parse_list") {
                s.ai_panel.active_target = AiTargetKind::Tasks;
            }
        } else if !ask_only && wants_table_target(&resolved_prompt, resolved_action.as_deref()) {
            if !matches!(s.ai_panel.active_target, AiTargetKind::ActiveSheet | AiTargetKind::NewSheet) {
                s.ai_panel.active_target = if has_sheet_ctx && !s.tables.active_sheet_id.is_empty() {
                    AiTargetKind::ActiveSheet
                } else {
                    AiTargetKind::NewSheet
                };
            }
        } else if !ask_only && wants_note_target(&resolved_prompt) {
            if matches!(s.ai_panel.active_target, AiTargetKind::Tasks | AiTargetKind::ActiveSheet | AiTargetKind::NewSheet) && !has_sheet_ctx {
                s.ai_panel.active_target = AiTargetKind::NewNote;
            }
        }

        let cancel_flag = Arc::new(AtomicBool::new(false));
        s.ai_panel.cancel_flag = cancel_flag.clone();
        s.ai_panel.busy = true;
        s.ai_panel.streaming_text.clear();
        s.ai_panel.error_text.clear();
        s.ai_panel.json_fallback_visible = false;
        s.ai_panel.status_text = if is_local {
            format!("Локальная модель ({local_short_label}) печатает…")
        } else {
            format!("Gemini ({}) печатает…", s.ai_panel.engine.as_key())
        };
        s.ai_panel.last_prompt = resolved_prompt.clone();
        s.ai_panel.last_action_id = resolved_action.clone();
        s.ai_panel.last_force_structured = force_structured || !ask_only;

        // Record user turn in chat feed
        let display_user_text = if !resolved_prompt.is_empty() {
            resolved_prompt.clone()
        } else if let Some(act) = &resolved_action {
            format!("Быстрая команда: {act}")
        } else {
            format!("Разобрать вложения ({})", s.ai_panel.attachments.len())
        };
        s.ai_panel.messages.push(AiStudioMessage {
            id: generate_joplin_id(), role: AiChatRole::User, text: display_user_text,
            time_label: Local::now().format("%H:%M").to_string(),
            has_preview_badge: false, raw_json: String::new(),
            thinking: String::new(), thinking_secs: 0, tool_summary: String::new(), tool_status: String::new(),
        });
        if let Some(ui) = weak.upgrade() {
            ui.global::<AiPanelState>().set_prompt_input("".into());
        }

        let history: Vec<(String, String)> = s
            .ai_panel
            .messages
            .iter()
            .rev()
            .skip(1)
            .take(8)
            .rev()
            .filter(|m| m.role != AiChatRole::System)
            .map(|m| {
                let role = if m.role == AiChatRole::User { "user" } else { "assistant" };
                (role.to_string(), m.text.clone())
            })
            .collect();

        let active_sheet = s
            .store
            .list_sheets(Some(&s.tables.active_workbook_id))
            .into_iter()
            .find(|sh| sh.id == s.tables.active_sheet_id);
        let active_profile = s
            .store
            .list_ai_profiles()
            .into_iter()
            .find(|p| p.id == s.ai_panel.active_profile_id);

        let att_hashes: Vec<String> = s
            .ai_panel
            .attachments
            .iter()
            .map(|a| attachment_sha256_hex(&a.bytes))
            .collect();

        let local_ep = if !s.config.local_llm.endpoint_url.trim().is_empty() {
            s.config.local_llm.endpoint_url.clone()
        } else {
            s.ai_panel.prefs.local_endpoint_url.clone()
        };
        let req = AiPanelRequest {
            mode: s.ai_panel.context_mode,
            engine: s.ai_panel.engine,
            target_kind: s.ai_panel.active_target,
            table_scope: s.ai_panel.table_scope,
            ask_only,
            force_strict_json,
            user_prompt: resolved_prompt,
            action_id: resolved_action,
            style_prompt: s.ai_panel.prefs.style_prompt.clone(),
            multi_context_block: multi_ctx,
            conversation_history: history,
            few_shot_examples: few_shot,
            active_profile,
            default_notebook: "Задачи".into(),
            attachments: s.ai_panel.attachments.clone(),
            local_endpoint_url: local_ep,
            local_model_name: local_model_id,
            local_api_key: s.local_llm_api_key.clone(),
            models_dir: s.platform.paths().models_dir.clone(),
            local_cfg: s.config.local_llm.clone(),
            web_enabled: s.ai_panel.prefs.web_enabled,
        };

        Some((
            s.gemini_api_key.clone(),
            s.config.gemini.clone(),
            req,
            active_sheet,
            cancel_flag,
            att_hashes,
        ))
    });
    refresh(state, weak);

    let Some((api_key, gemini_cfg, req, active_sheet, cancel_flag, att_hashes)) = job else {
        return;
    };
    let (st_bg, w_bg) = (state.clone(), weak.clone());
    std::thread::spawn(move || {
        let t0 = Instant::now();
        let mut streamed_acc = String::new();
        let mut last_ui_push = Instant::now();
        let w_stream = w_bg.clone();
        let cancel_stream = cancel_flag.clone();

        let outcome = run_ai_studio_streaming_request(
            &api_key,
            &gemini_cfg,
            &req,
            active_sheet.as_ref(),
            &cancel_flag,
            |delta| {
                if cancel_stream.load(Ordering::Relaxed) {
                    return;
                }
                streamed_acc.push_str(delta);
                if last_ui_push.elapsed().as_millis() >= 60 {
                    last_ui_push = Instant::now();
                    let (th, vis) = extract_thinking_segments(&streamed_acc);
                    let display_stream = if vis.is_empty() && !th.is_empty() { "Рассуждает…".to_string() } else { vis };
                    let w_ui = w_stream.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = w_ui.upgrade() {
                            ui.global::<AiPanelState>().set_streaming_text(display_stream.into());
                        }
                    });
                }
            },
        );
        let elapsed_ms = t0.elapsed().as_millis() as u64;

        let _ = slint::invoke_from_event_loop(move || {
            if cancel_flag.load(Ordering::SeqCst) {
                return;
            }
            let Ok(mut s) = st_bg.lock() else { return };
            s.ai_panel.busy = false;
            s.ai_panel.streaming_text.clear();
            s.bottleneck.record_if_slow("Ответ ИИ-Студии", elapsed_ms);

            match outcome {
                Ok(mut res) => {
                    // Cache extracted attachment summary by SHA-256 for this session
                    if let Some(summary) = res.extracted_summary.clone().filter(|t| !t.trim().is_empty()) {
                        for h in att_hashes {
                            s.ai_panel.attachment_summary_cache.insert(h, summary.clone());
                        }
                    }

                    // Protect Joplin :/id links when editing an existing note or fragment
                    if matches!(
                        s.ai_panel.active_target,
                        AiTargetKind::ActiveNoteReplace | AiTargetKind::ActiveNoteFragment
                    ) {
                        if let Some(md) = res.note_markdown.take() {
                            let (safe_md, restored) = preserve_joplin_links(&s.ai_panel.preview_note_before, &md);
                            s.ai_panel.restored_links_count = restored.len();
                            res.note_markdown = Some(safe_md);
                        }
                    } else {
                        s.ai_panel.restored_links_count = 0;
                    }

                    let (th_raw, clean_raw_reply) = extract_thinking_segments(&res.reply);
                    let (th_full, _) = if th_raw.is_empty() { extract_thinking_segments(&res.raw_response) } else { (th_raw, String::new()) };
                    let thinking_secs = if th_full.is_empty() { 0 } else { ((elapsed_ms + 500) / 1000).clamp(1, 999) as u16 };
                    let reply_txt = if !clean_raw_reply.trim().is_empty() {
                        clean_raw_reply
                    } else if res.note_markdown.is_some() {
                        "Подготовлен обновлённый текст заметки.".into()
                    } else if !res.table_rows.is_empty() {
                        format!("Подготовлено строк таблицы: {}.", res.table_rows.len())
                    } else if !res.draft_tasks.is_empty() {
                        format!("Подготовлено задач: {}.", res.draft_tasks.len())
                    } else {
                        "Ответ получен.".into()
                    };

                    let has_structured = !res.is_ask_only_reply
                        && (res.note_markdown.is_some()
                            || !res.table_rows.is_empty()
                            || !res.draft_tasks.is_empty()
                            || res.table_formula.is_some());
                    let tool_summary = if has_structured {
                        summarize_tool_call(
                            res.note_markdown.is_some(), res.table_rows.len(),
                            res.draft_tasks.len(), res.table_formula.is_some(), s.ai_panel.active_target,
                        )
                    } else { String::new() };

                    let asst_msg_id = generate_joplin_id();
                    s.ai_panel.messages.push(AiStudioMessage {
                        id: asst_msg_id.clone(), role: AiChatRole::Assistant, text: reply_txt,
                        time_label: Local::now().format("%H:%M").to_string(),
                        has_preview_badge: has_structured, raw_json: res.raw_response.clone(),
                        thinking: th_full, thinking_secs, tool_summary,
                        tool_status: if has_structured { "pending".into() } else { String::new() },
                    });

                    if res.is_ask_only_reply {
                        s.ai_panel.status_text = "Ответ в чате (предпросмотр не изменён).".into();
                    } else if res.json_parse_failed {
                        s.ai_panel.json_fallback_visible = true;
                        s.ai_panel.active_preview_msg_id = asst_msg_id;
                        s.ai_panel.preview = Some(res);
                        s.ai_panel.right_pane_mode = "preview".into();
                        if s.platform.is_mobile() { s.ai_panel.mobile_tab = "preview".into(); }
                        s.ai_panel.status_text = "Модель вернула свободный текст — выберите действие ниже.".into();
                    } else {
                        s.ai_panel.json_fallback_visible = false;
                        s.ai_panel.active_preview_msg_id = asst_msg_id;
                        s.ai_panel.preview = Some(res);
                        s.ai_panel.right_pane_mode = "preview".into();
                        if s.platform.is_mobile() && has_structured { s.ai_panel.mobile_tab = "preview".into(); }
                        if has_structured && s.ai_panel.agent_mode == "auto" {
                            crate::ai_studio_apply::apply_ai_studio_preview(&mut s);
                        } else {
                            s.ai_panel.status_text = "Готово — нажмите «Выполнить» в карточке или проверьте предпросмотр.".into();
                        }
                    }

                    persist_current_session(&mut s);
                }
                Err(err) => {
                    let msg = format!("Ошибка ИИ: {err}");
                    s.ai_panel.error_text = msg.clone();
                    s.ai_panel.status_text.clear();
                    if !s.ai_panel.attachments.is_empty()
                        && (msg.contains("Нет связи")
                            || msg.contains("timeout")
                            || msg.contains("API-ключ")
                            || msg.contains("error sending request"))
                    {
                        enqueue_current_attachments_e2ee(&mut s);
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

fn resolve_custom_or_builtin_action(s: &AppState, prompt: &str, action_id: Option<String>) -> (Option<String>, String) {
    if let Some(id) = action_id {
        if let Some(cid) = id.strip_prefix("custom:") {
            if let Some(cmd) = s.ai_panel.custom_commands.iter().find(|c| c.id == cid) {
                let merged = if prompt.is_empty() { cmd.prompt.clone() } else { format!("{}\n\nДополнение пользователя: {prompt}", cmd.prompt) };
                return (None, merged);
            }
        }
        return (Some(id), prompt.to_string());
    }
    (None, prompt.to_string())
}

pub fn persist_current_session(s: &mut AppState) {
    if s.ai_panel.messages.is_empty() { return; }
    let title = s.ai_panel.messages.iter().find(|m| m.role == AiChatRole::User)
        .map(|m| m.text.chars().take(48).collect::<String>())
        .unwrap_or_else(|| "Диалог ИИ-Студии".into());
    let sess = AiStudioSession {
        id: s.ai_panel.session_id.clone(), title, updated_at: Utc::now().to_rfc3339(),
        section_key: format!("{:?}", s.ai_panel.context_mode),
        engine_key: s.ai_panel.engine.as_key().into(),
        messages: s.ai_panel.messages.clone(),
    };
    let _ = s.store.upsert_ai_session(&sess);
    s.ai_panel.sessions = s.store.list_ai_sessions();
}

/// Encrypts attached receipts/files with E2EE AES-256-GCM when vault is unlocked and saves to offline queue.
pub fn enqueue_current_attachments_e2ee(s: &mut AppState) {
    let root = s.platform.paths().data_root.clone();
    let blobs = s.platform.paths().blobs_dir.clone();
    let to_queue: Vec<_> = s.ai_panel.attachments.drain(..).collect();
    if to_queue.is_empty() { return; }
    for att in to_queue {
        let qid = generate_joplin_id();
        let p = blobs.join(format!("aiq_{qid}_{}.enc", att.file_name));
        let payload = encrypt_queued_payload_e2ee(s.vault_manager.vault(), &att.bytes);
        if std::fs::write(&p, &payload).is_ok() {
            s.ai_panel.offline_queue.push(QueuedReceiptItem {
                id: qid, workbook_id: s.tables.active_workbook_id.clone(),
                sheet_id: s.tables.active_sheet_id.clone(), file_name: att.file_name,
                mime_type: att.mime_type, blob_path: p.to_string_lossy().to_string(),
                profile_id: (!s.ai_panel.active_profile_id.is_empty()).then(|| s.ai_panel.active_profile_id.clone()),
                prompt: s.ai_panel.last_prompt.clone(), created_at: Utc::now().to_rfc3339(),
                status: "waiting_network".into(),
            });
        }
    }
    s.ai_panel.persist_offline_queue(&root);
    s.ai_panel.status_text = "Вложения сохранены в E2EE офлайн-очередь.".into();
}

pub fn dequeue_first_offline_item(s: &mut AppState) -> Option<String> {
    let item = s.ai_panel.offline_queue.first().cloned()?;
    let raw = std::fs::read(&item.blob_path).ok()?;
    let bytes = decrypt_queued_payload_e2ee(s.vault_manager.vault(), &raw);
    s.ai_panel.attachments = vec![AiAttachmentInput { file_name: item.file_name.clone(), mime_type: item.mime_type.clone(), bytes }];
    s.ai_panel.offline_queue.retain(|x| x.id != item.id);
    let _ = std::fs::remove_file(&item.blob_path);
    let root = s.platform.paths().data_root.clone();
    s.ai_panel.persist_offline_queue(&root);
    Some(item.prompt)
}
