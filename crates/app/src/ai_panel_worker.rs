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
    estimate_context_tokens, generate_joplin_id, is_informational_question,
    is_local_context_overflow, preserve_joplin_links, AiChatRole, AiEngineKind, AiStudioMessage,
    AiStudioSession, AiTargetKind,
};
use voicenote_infra::{
    attachment_sha256_hex, decrypt_queued_payload_e2ee, discover_local_models,
    encrypt_queued_payload_e2ee, pull_ollama_model, run_ai_studio_streaming_request,
    AiAttachmentInput, AiPanelRequest, QueuedReceiptItem,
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
        if resolved_prompt.is_empty() && resolved_action.is_none() && s.ai_panel.attachments.is_empty() {
            return None;
        }

        // Guard 1: Local Vision capability check when visual files are attached
        let is_local = s.ai_panel.engine == AiEngineKind::Local;
        if is_local && s.ai_panel.has_visual_attachments() && !s.ai_panel.active_local_model_supports_vision() {
            s.ai_panel.error_text = format!(
                "Модель «{}» не поддерживает фото/PDF. Выберите Vision-модель (qwen2.5-vl:7b / gemma3:4b) или переключитесь на Gemini Flash.",
                s.ai_panel.prefs.local_model_name
            );
            return None;
        }

        let (multi_ctx, few_shot, total_chars, img_count, pdf_count) = assemble_multi_context_block(&s);
        let tokens = estimate_context_tokens(total_chars + resolved_prompt.chars().count(), img_count, pdf_count);
        // Guard 2: Strict Local Context Overflow guard
        if is_local_context_overflow(tokens, is_local, s.ai_panel.local_max_ctx_tokens()) {
            s.ai_panel.error_text = format!(
                "Контекст (~{tokens} ток.) превышает лимит локальной модели ({} ток.). Сократите охват до «Шапка + 20» или переключитесь на Gemini Flash.",
                s.ai_panel.local_max_ctx_tokens()
            );
            return None;
        }

        let ask_only = !force_structured
            && !force_strict_json
            && resolved_action.is_none()
            && s.ai_panel.attachments.is_empty()
            && is_informational_question(&resolved_prompt);

        let cancel_flag = Arc::new(AtomicBool::new(false));
        s.ai_panel.cancel_flag = cancel_flag.clone();
        s.ai_panel.busy = true;
        s.ai_panel.streaming_text.clear();
        s.ai_panel.error_text.clear();
        s.ai_panel.json_fallback_visible = false;
        s.ai_panel.status_text = if is_local {
            format!("Локальная модель ({}) печатает…", s.ai_panel.prefs.local_model_name)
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
            id: generate_joplin_id(),
            role: AiChatRole::User,
            text: display_user_text,
            time_label: Local::now().format("%H:%M").to_string(),
            has_preview_badge: false,
            raw_json: String::new(),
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
            local_endpoint_url: s.ai_panel.prefs.local_endpoint_url.clone(),
            local_model_name: s.ai_panel.prefs.local_model_name.clone(),
            local_api_key: s.local_llm_api_key.clone(),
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
                    let snapshot = streamed_acc.clone();
                    let w_ui = w_stream.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = w_ui.upgrade() {
                            ui.global::<AiPanelState>().set_streaming_text(snapshot.into());
                        }
                    });
                }
            },
        );

        let _ = slint::invoke_from_event_loop(move || {
            if cancel_flag.load(Ordering::SeqCst) {
                return;
            }
            let Ok(mut s) = st_bg.lock() else { return };
            s.ai_panel.busy = false;
            s.ai_panel.streaming_text.clear();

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

                    let reply_txt = if !res.reply.trim().is_empty() {
                        res.reply.clone()
                    } else if res.note_markdown.is_some() {
                        "Подготовлен обновлённый текст в предпросмотре справа.".into()
                    } else if !res.table_rows.is_empty() {
                        format!("Подготовлено строк таблицы: {} (проверьте справа).", res.table_rows.len())
                    } else if !res.draft_tasks.is_empty() {
                        format!("Подготовлено задач: {} (проверьте справа).", res.draft_tasks.len())
                    } else {
                        "Ответ получен.".into()
                    };

                    let has_structured = !res.is_ask_only_reply
                        && (res.note_markdown.is_some()
                            || !res.table_rows.is_empty()
                            || !res.draft_tasks.is_empty()
                            || res.table_formula.is_some());

                    s.ai_panel.messages.push(AiStudioMessage {
                        id: generate_joplin_id(),
                        role: AiChatRole::Assistant,
                        text: reply_txt,
                        time_label: Local::now().format("%H:%M").to_string(),
                        has_preview_badge: has_structured,
                        raw_json: res.raw_response.clone(),
                    });

                    if res.is_ask_only_reply {
                        s.ai_panel.status_text = "Ответ в чате (предпросмотр не изменён).".into();
                    } else if res.json_parse_failed {
                        s.ai_panel.json_fallback_visible = true;
                        s.ai_panel.preview = Some(res);
                        s.ai_panel.status_text = "Модель вернула свободный текст — выберите действие ниже.".into();
                    } else {
                        s.ai_panel.json_fallback_visible = false;
                        s.ai_panel.preview = Some(res);
                        s.ai_panel.right_pane_mode = "preview".into();
                        if s.platform.is_mobile() && has_structured {
                            s.ai_panel.mobile_tab = "preview".into();
                        }
                        s.ai_panel.status_text = "Готово — проверьте предпросмотр справа и нажмите «Применить».".into();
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

/// Auto-discovers installed local models via `/api/tags` & `/v1/models` on a background thread.
pub fn spawn_discover_local_models(state: &Arc<Mutex<AppState>>, weak: &Weak<MainWindow>) {
    let params = state.lock().ok().map(|mut s| {
        s.ai_panel.local_status_text = "Проверка локального сервера…".into();
        (s.ai_panel.prefs.local_endpoint_url.clone(), s.local_llm_api_key.clone(), s.config.gemini.proxy_url.clone())
    });
    let Some((endpoint, api_key, proxy)) = params else { return };
    refresh(state, weak);

    let (st_bg, w_bg) = (state.clone(), weak.clone());
    std::thread::spawn(move || {
        let res = discover_local_models(&endpoint, &api_key, &proxy);
        let _ = slint::invoke_from_event_loop(move || {
            let Ok(mut s) = st_bg.lock() else { return };
            s.ai_panel.local_server_checked = true;
            match res {
                Ok(models) => {
                    s.ai_panel.local_server_ok = true;
                    let vision_cnt = models.iter().filter(|m| m.supports_vision).count();
                    s.ai_panel.local_status_text = format!(
                        "Сервер доступен · найдено моделей: {} (Vision: {vision_cnt})",
                        models.len()
                    );
                    if !models.is_empty()
                        && !models.iter().any(|m| m.name.eq_ignore_ascii_case(&s.ai_panel.prefs.local_model_name))
                    {
                        let preferred = models.iter().find(|m| m.supports_vision).unwrap_or(&models[0]);
                        s.ai_panel.prefs.local_model_name = preferred.name.clone();
                        let prefs = s.ai_panel.prefs.clone();
                        let _ = s.store.save_ai_studio_prefs(&prefs);
                    }
                    s.ai_panel.discovered_local_models = models;
                }
                Err(err) => {
                    s.ai_panel.local_server_ok = false;
                    s.ai_panel.local_status_text = format!("Локальный сервер недоступен: {err}");
                }
            }
            if let Some(ui) = w_bg.upgrade() {
                project_to_ui(&s, &ui);
            }
        });
    });
}

/// Downloads an Ollama Vision/Text model in one click via `POST /api/pull` with live percentage progress.
pub fn spawn_pull_ollama_model(state: &Arc<Mutex<AppState>>, weak: &Weak<MainWindow>, model_id: String) {
    let setup = state.lock().ok().and_then(|mut s| {
        if s.ai_panel.pulling_model_id.is_some() {
            return None;
        }
        s.ai_panel.pulling_model_id = Some(model_id.clone());
        s.ai_panel.pull_progress_pct = 0;
        s.ai_panel.local_status_text = format!("Загрузка модели {model_id} через Ollama…");
        Some((s.ai_panel.prefs.local_endpoint_url.clone(), Arc::new(AtomicBool::new(false))))
    });
    let Some((endpoint, cancel)) = setup else { return };
    refresh(state, weak);

    let (st_bg, w_bg, mid_bg) = (state.clone(), weak.clone(), model_id);
    std::thread::spawn(move || {
        let mut last_tick = Instant::now();
        let (st_p, w_p) = (st_bg.clone(), w_bg.clone());
        let res = pull_ollama_model(&endpoint, &mid_bg, &cancel, |pct, status| {
            if last_tick.elapsed().as_millis() >= 250 || pct == 100 {
                last_tick = Instant::now();
                let (st_u, w_u) = (st_p.clone(), w_p.clone());
                let _ = slint::invoke_from_event_loop(move || {
                    if let Ok(mut s) = st_u.lock() {
                        s.ai_panel.pull_progress_pct = pct;
                        s.ai_panel.local_status_text = format!("Загрузка: {status} ({pct}%)");
                        if let Some(ui) = w_u.upgrade() {
                            project_to_ui(&s, &ui);
                        }
                    }
                });
            }
        });

        let _ = slint::invoke_from_event_loop(move || {
            let ok = if let Ok(mut s) = st_bg.lock() {
                s.ai_panel.pulling_model_id = None;
                s.ai_panel.pull_progress_pct = 0;
                match res {
                    Ok(()) => {
                        s.ai_panel.prefs.local_model_name = mid_bg.clone();
                        let prefs = s.ai_panel.prefs.clone();
                        let _ = s.store.save_ai_studio_prefs(&prefs);
                        s.ai_panel.local_status_text = format!("Модель {mid_bg} успешно загружена и выбрана!");
                        true
                    }
                    Err(err) => {
                        s.ai_panel.local_status_text = format!("Ошибка загрузки {mid_bg}: {err}");
                        false
                    }
                }
            } else {
                false
            };
            if ok {
                spawn_discover_local_models(&st_bg, &w_bg);
            } else if let Ok(s) = st_bg.lock() {
                if let Some(ui) = w_bg.upgrade() {
                    project_to_ui(&s, &ui);
                }
            }
        });
    });
}
