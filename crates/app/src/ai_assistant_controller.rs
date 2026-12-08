use crate::action_history_controller::record_notes_action;
use crate::controller::refresh;
use crate::presenter::project_to_ui;
use crate::state::AppState;
use crate::todo_scheduler::sync_note_alarm_to_os;
use chrono::Local;
use slint::ComponentHandle;
use std::sync::{Arc, Mutex};
use voicenote_core::Note;
use voicenote_infra::{
    parse_offline_task_list, run_ai_assistant_hybrid, AiChatMessage, DraftTaskItem,
};
use voicenote_ui::MainWindow;

/// Runtime state for the AI Assistant & Batch Task Importer panel.
#[derive(Debug, Default, Clone)]
pub struct AiAssistantState {
    pub messages: Vec<AiChatMessage>,
    pub draft_tasks: Vec<DraftTaskItem>,
    pub busy: bool,
    pub error_text: String,
    pub include_current_note: bool,
}

pub fn bind_ai_assistant_callbacks(ui: &MainWindow, state: &Arc<Mutex<AppState>>) {
    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_ai_set_include_note(move |val| {
        if let Ok(mut s) = st.lock() {
            s.ai_assistant.include_current_note = val;
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_ai_clear_chat(move || {
        if let Ok(mut s) = st.lock() {
            s.ai_assistant.messages.clear();
            s.ai_assistant.draft_tasks.clear();
            s.ai_assistant.error_text.clear();
            s.ai_assistant.busy = false;
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_ai_toggle_draft_task(move |idx| {
        if let Ok(mut s) = st.lock() {
            if let Some(item) = s.ai_assistant.draft_tasks.get_mut(idx as usize) {
                item.selected = !item.selected;
            }
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_ai_select_all_drafts(move |sel| {
        if let Ok(mut s) = st.lock() {
            for item in &mut s.ai_assistant.draft_tasks {
                item.selected = sel;
            }
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_ai_parse_offline_list(move |raw_list| {
        let text = raw_list.to_string();
        if text.trim().is_empty() {
            if let Ok(mut s) = st.lock() {
                s.ai_assistant.error_text = "Вставьте список дат и задач для разбора.".into();
            }
            refresh(&st, &weak);
            return;
        }
        if let Ok(mut s) = st.lock() {
            let default_nb = resolve_default_tasks_nb_name(&s);
            let parsed = parse_offline_task_list(&text, &default_nb, Local::now());
            if parsed.is_empty() {
                s.ai_assistant.error_text =
                    "Не удалось распознать строки. Пример: 15.05.2026 10:00 — Оплатить счёт".into();
            } else {
                s.ai_assistant.error_text.clear();
                let count = parsed.len();
                s.ai_assistant.draft_tasks = parsed;
                s.set_toast(
                    format!("Офлайн-разбор: найдено задач {count}. Проверьте и нажмите «Создать»."),
                    None,
                );
            }
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_ai_send_message(move |prompt_raw| {
        let prompt = prompt_raw.trim().to_string();
        if prompt.is_empty() {
            return;
        }
        let job = if let Ok(mut s) = st.lock() {
            if s.ai_assistant.busy {
                return;
            }
            if let Some(w) = weak.upgrade() {
                let ui_key = w.get_gemini_api_key().to_string();
                if !ui_key.trim().is_empty() {
                    s.gemini_api_key = ui_key.trim().to_string();
                }
            }
            let can_use_local = s.config.local_llm.should_prefer_local_for_ai_and_summary()
                || s.config.local_llm.should_fallback_local_for_ai_and_summary();
            if s.gemini_api_key.trim().is_empty() && !can_use_local {
                s.ai_assistant.error_text =
                    "Не задан API-ключ Gemini и не включена локальная LLM для помощника. Настройте в «Настройки → Запись и STT».".into();
                None
            } else {
                s.ai_assistant.busy = true;
                s.ai_assistant.error_text.clear();
                s.ai_assistant.messages.push(AiChatMessage {
                    role: "user".into(),
                    text: prompt.clone(),
                });
                let history = s.ai_assistant.messages.clone();
                let note_ctx = if s.ai_assistant.include_current_note {
                    s.selected_note().map(|n| (n.title, n.body_smart))
                } else {
                    None
                };
                let nb_titles: Vec<String> = s
                    .store
                    .list_notebooks()
                    .into_iter()
                    .map(|nb| nb.title)
                    .collect();
                let default_nb = resolve_default_tasks_nb_name(&s);
                Some((
                    s.gemini_api_key.clone(),
                    s.config.gemini.clone(),
                    s.platform.paths().models_dir.clone(),
                    s.config.local_llm.clone(),
                    s.local_llm_api_key.clone(),
                    history,
                    prompt,
                    note_ctx,
                    nb_titles,
                    default_nb,
                ))
            }
        } else {
            None
        };
        refresh(&st, &weak);

        if let Some((
            api_key,
            gemini_cfg,
            models_dir,
            local_llm_cfg,
            local_llm_key,
            history,
            user_prompt,
            note_ctx,
            nb_titles,
            default_nb,
        )) = job
        {
            let st_bg = st.clone();
            let weak_bg = weak.clone();
            std::thread::spawn(move || {
                let ctx_ref = note_ctx
                    .as_ref()
                    .map(|(t, b)| (t.as_str(), b.as_str()));
                let outcome = run_ai_assistant_hybrid(
                    &api_key,
                    &gemini_cfg,
                    &models_dir,
                    &local_llm_cfg,
                    &local_llm_key,
                    &history,
                    &user_prompt,
                    ctx_ref,
                    &nb_titles,
                    &default_nb,
                );
                let _ = slint::invoke_from_event_loop(move || {
                    let Ok(mut s) = st_bg.lock() else {
                        return;
                    };
                    s.ai_assistant.busy = false;
                    match outcome {
                        Ok(res) => {
                            s.ai_assistant.messages.push(AiChatMessage {
                                role: "assistant".into(),
                                text: res.reply,
                            });
                            if !res.draft_tasks.is_empty() {
                                s.ai_assistant.draft_tasks = res.draft_tasks;
                            }
                        }
                        Err(err) => {
                            let msg = format!("Ошибка ИИ-помощника: {err}");
                            s.ai_assistant.error_text = msg.clone();
                            s.record_error(msg);
                        }
                    }
                    if let Some(ui) = weak_bg.upgrade() {
                        project_to_ui(&s, &ui);
                    }
                });
            });
        }
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_ai_apply_draft_tasks(move || {
        if let Ok(mut s) = st.lock() {
            let chosen: Vec<DraftTaskItem> = s
                .ai_assistant
                .draft_tasks
                .iter()
                .filter(|t| t.selected)
                .cloned()
                .collect();
            if chosen.is_empty() {
                s.set_toast("Не выбрано ни одной задачи для создания", None);
            } else {
                let notebooks = s.store.list_notebooks();
                let default_tasks_fid = s.default_tasks_folder_id();
                let mut created_ids = Vec::with_capacity(chosen.len());
                let mut created_notes = Vec::with_capacity(chosen.len());

                for item in chosen {
                    let fid = notebooks
                        .iter()
                        .find(|nb| nb.title.eq_ignore_ascii_case(item.notebook_name.trim()))
                        .map(|nb| nb.id.clone())
                        .unwrap_or_else(|| default_tasks_fid.clone());
                    let mut note = Note::new_text(fid, item.title.clone(), true);
                    let mut body = if item.due_label.is_empty() {
                        format!("- [ ] {}", item.title)
                    } else {
                        format!("- [ ] {} ({})", item.title, item.due_label)
                    };
                    if !item.body.trim().is_empty() {
                        body.push_str("\n\n");
                        body.push_str(item.body.trim());
                    }
                    note.body_smart = body;
                    note.todo_due = item.due_at_ms;
                    note.todo_priority = item.priority.min(3);
                    note.todo_repeat = if item.recurrence.is_empty() {
                        None
                    } else {
                        Some(item.recurrence.clone())
                    };
                    note.tags = item.tags;
                    sync_note_alarm_to_os(&note);
                    created_ids.push(note.id.clone());
                    created_notes.push(note.clone());
                    let _ = s.store.upsert_note(note);
                }

                let count = created_ids.len();
                if let Some(first_id) = created_ids.first().cloned() {
                    s.selected_note_id = Some(first_id);
                }
                record_notes_action(
                    &mut s,
                    format!("Создано задач ({count} шт.)"),
                    Vec::new(),
                    created_notes,
                    created_ids,
                );
                s.ai_assistant.draft_tasks.clear();
                s.mark_note_mutated();
                s.push_log(format!("Массово создано задач: {count}"));
                s.set_toast(format!("Создано задач: {count} (можно откатить ↶)"), None);
                if let Some(w) = weak.upgrade() {
                    w.set_ai_assistant_open(false);
                }
            }
        }
        refresh(&st, &weak);
    });
}

fn resolve_default_tasks_nb_name(s: &AppState) -> String {
    let fid = s.default_tasks_folder_id();
    s.store
        .list_notebooks()
        .into_iter()
        .find(|nb| nb.id == fid)
        .map(|nb| nb.title)
        .unwrap_or_else(|| "Задачи".into())
}
