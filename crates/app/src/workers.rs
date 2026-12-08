use crate::presenter::project_to_ui;
use crate::state::AppState;
use crate::todo_scheduler::sync_note_alarm_to_os;
use slint::Weak;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use voicenote_core::{AudioPolicyConfig, GeminiConfig, Note, PasteMode, SttStatus};
use voicenote_infra::{
    detect_and_strip_voice_task_trigger, format_tasks_markdown, parse_extracted_tasks,
    route_transcription, GeminiClient, OfflineModelManager, SttRequest,
};
use voicenote_platform::show_os_notification_ex;
use voicenote_ui::MainWindow;

/// Tests Gemini API connectivity on a background thread so the Slint UI never blocks.
pub fn spawn_gemini_test(
    api_key: String,
    config: GeminiConfig,
    state: Arc<Mutex<AppState>>,
    weak_ui: Weak<MainWindow>,
) {
    std::thread::spawn(move || {
        let outcome = match GeminiClient::new(api_key, config) {
            Ok(client) => client.test_connection(),
            Err(err) => Err(err),
        };

        let _ = slint::invoke_from_event_loop(move || {
            let Ok(mut s) = state.lock() else {
                return;
            };
            match outcome {
                Ok(msg) => {
                    s.gemini_key_state = 2;
                    s.gemini_test_status = msg.clone();
                    s.push_log(msg.clone());
                    s.set_toast(msg, None);
                }
                Err(err) => {
                    let msg = format!("Ошибка Gemini API: {err}");
                    s.gemini_key_state = 3;
                    s.gemini_test_status = msg.clone();
                    s.push_log(msg.clone());
                    s.set_toast(msg, None);
                }
            }
            if let Some(ui) = weak_ui.upgrade() {
                project_to_ui(&s, &ui);
            }
        });
    });
}

/// Runs Gemini AI Summary ("Итоги дня" or batch selection) on a background thread.
pub fn spawn_gemini_summary(
    api_key: String,
    config: GeminiConfig,
    source_notes: Vec<Note>,
    heading: String,
    state: Arc<Mutex<AppState>>,
    weak_ui: Weak<MainWindow>,
) {
    std::thread::spawn(move || {
        let source_ids: Vec<String> = source_notes.iter().map(|n| n.id.clone()).collect();
        let outcome = match GeminiClient::new(api_key, config) {
            Ok(client) => client.summarize_notes(&source_notes, &heading),
            Err(err) => Err(err),
        };

        let _ = slint::invoke_from_event_loop(move || {
            let Ok(mut s) = state.lock() else {
                return;
            };
            match outcome {
                Ok(summary_markdown) => {
                    s.gemini_key_state = 2;
                    let mut note = Note::new_text(
                        s.default_folder_id(),
                        heading.clone(),
                        false,
                    );
                    note.body_smart = summary_markdown;
                    note.source_note_ids = source_ids;
                    note.tags.push("итоги".into());
                    let id = note.id.clone();
                    let _ = s.store.upsert_note(note);
                    s.selected_note_id = Some(id);
                    s.checked_ids.clear();
                    s.mark_note_mutated();
                    s.push_log(format!("Gemini API сформировал сводку «{heading}»"));
                    s.set_toast(format!("Сводка «{heading}» готова"), None);
                }
                Err(err) => {
                    let msg = format!("Не удалось создать ИИ-сводку: {err}");
                    s.gemini_key_state = 3;
                    s.gemini_test_status = msg.clone();
                    s.push_log(msg.clone());
                    s.set_toast(msg, None);
                }
            }
            if let Some(ui) = weak_ui.upgrade() {
                project_to_ui(&s, &ui);
            }
        });
    });
}

/// Runs audio transcription (Gemini API or offline/hybrid policy) on a background thread.
#[allow(clippy::too_many_arguments)]
pub fn spawn_audio_transcription(
    api_key: String,
    gemini_cfg: GeminiConfig,
    audio_policy: AudioPolicyConfig,
    models_dir: PathBuf,
    request: SttRequest,
    target_note_id: String,
    append_mode: bool,
    state: Arc<Mutex<AppState>>,
    weak_ui: Weak<MainWindow>,
) {
    std::thread::spawn(move || {
        let outcome =
            route_transcription(&api_key, &gemini_cfg, &audio_policy, &models_dir, &request);

        let _ = slint::invoke_from_event_loop(move || {
            let Ok(mut s) = state.lock() else {
                return;
            };
            s.stt_retry_in_flight.remove(&target_note_id);
            let existing = s
                .store
                .list_notes()
                .into_iter()
                .find(|n| n.id == target_note_id);
            let Some(mut note) = existing else {
                return;
            };

            match outcome {
                Ok(routed) => {
                    if routed.used_gemini {
                        s.gemini_key_state = 2;
                        s.gemini_test_status = format!("Gemini API работает ({})", routed.engine_label);
                    } else if let Some(gerr) = &routed.gemini_error {
                        s.gemini_key_state = 3;
                        s.gemini_test_status = format!("Ошибка Gemini API: {gerr}");
                    }
                    let smart_triggered_tasks = if gemini_cfg.active_preset == "smart"
                        && gemini_cfg.smart_voice_task_triggers_enabled
                        && !append_mode
                    {
                        detect_and_strip_voice_task_trigger(
                            &routed.smart_text,
                            &gemini_cfg.smart_voice_task_triggers,
                        )
                        .map(|cleaned| parse_extracted_tasks(&cleaned, chrono::Local::now()))
                        .unwrap_or_default()
                    } else {
                        Vec::new()
                    };
                    let effective_tasks = if gemini_cfg.active_preset == "tasks"
                        && s.config.voice_tasks_as_separate_cards
                        && !append_mode
                        && !routed.extracted_tasks.is_empty()
                    {
                        routed.extracted_tasks.clone()
                    } else {
                        smart_triggered_tasks
                    };
                    let triggered_from_smart =
                        gemini_cfg.active_preset == "smart" && !effective_tasks.is_empty();

                    let pasted_text = if triggered_from_smart {
                        format_tasks_markdown(&effective_tasks)
                    } else {
                        routed.smart_text.clone()
                    };
                    let note_is_todo;
                    let dur_secs = note.audio_duration_secs;
                    if !effective_tasks.is_empty() {
                        let tasks = &effective_tasks;
                        let first = &tasks[0];
                        note.folder_id = s.default_tasks_folder_id();
                        note.is_todo = true;
                        note.title = first.title.clone();
                        note.body_smart = if tasks.len() > 1 {
                            first.body.clone()
                        } else if triggered_from_smart {
                            pasted_text.clone()
                        } else {
                            routed.smart_text.clone()
                        };
                        if !routed.verbatim_text.is_empty() {
                            note.body_verbatim = routed.verbatim_text.clone();
                        }
                        note.todo_due = first.due_ms;
                        note.todo_repeat = first.repeat.clone();
                        note.todo_priority = first.priority;
                        note.stt_status = routed.stt_status;
                        note.touch();
                        note_is_todo = true;
                        sync_note_alarm_to_os(&note);
                        let _ = s.store.upsert_note(note);

                        if tasks.len() > 1 {
                            let tasks_folder = s.default_tasks_folder_id();
                            for t in tasks.iter().skip(1) {
                                let mut extra =
                                    Note::new_text(tasks_folder.clone(), t.title.clone(), true);
                                extra.body_smart = t.body.clone();
                                extra.todo_due = t.due_ms;
                                extra.todo_repeat = t.repeat.clone();
                                extra.todo_priority = t.priority;
                                extra.stt_status = routed.stt_status;
                                extra.audio_duration_secs = dur_secs;
                                sync_note_alarm_to_os(&extra);
                                let _ = s.store.upsert_note(extra);
                            }
                        }
                    } else {
                        if append_mode && !note.body_smart.trim().is_empty() {
                            note.body_smart.push_str("\n\n");
                            note.body_smart.push_str(&routed.smart_text);
                        } else {
                            note.body_smart = routed.smart_text;
                        }
                        if !routed.verbatim_text.is_empty() {
                            note.body_verbatim = routed.verbatim_text;
                        }
                        note.stt_status = routed.stt_status;
                        note.touch();
                        note_is_todo = note.is_todo;
                        if note.is_todo {
                            sync_note_alarm_to_os(&note);
                        }
                        let _ = s.store.upsert_note(note);
                    }
                    s.mark_note_mutated();
                    s.last_transcript = pasted_text.clone();
                    let walk = s.config.audio.walk_mode;
                    if routed.used_gemini
                        && !walk
                        && !s.platform.is_mobile()
                        && s.last_foreground_hwnd != 0
                    {
                        let direct = matches!(s.config.windows.paste_mode, PasteMode::DirectInput);
                        let protect = s.config.windows.protect_clipboard;
                        let _ = voicenote_platform::paste_into_window_with_options(
                            s.last_foreground_hwnd,
                            &pasted_text,
                            direct,
                            protect,
                        );
                    }
                    if triggered_from_smart {
                        s.push_log(format!(
                            "Умный режим → автосоздана задача по триггеру ({})",
                            routed.engine_label
                        ));
                        s.set_toast(format!("Создана задача · {}", routed.engine_label), None);
                    } else {
                        s.push_log(format!("Распознавание завершено ({})", routed.engine_label));
                        s.set_toast(format!("Готово: {}", routed.engine_label), None);
                    }
                    let preview: String = pasted_text.chars().take(180).collect();
                    if s.should_notify_event("transcription") && !walk {
                        let opts = s.notification_options(note_is_todo);
                        let notif_title = if triggered_from_smart {
                            "VoiceNote · Новая задача"
                        } else {
                            "VoiceNote · Расшифровка готова"
                        };
                        show_os_notification_ex(
                            notif_title,
                            &preview,
                            &target_note_id,
                            note_is_todo,
                            &opts,
                        );
                    }
                    if routed.stt_status == SttStatus::Ready && !walk {
                        if let Some(ui) = weak_ui.upgrade() {
                            ui.set_quick_result_badge(
                                format!("Готово · {}", routed.engine_label).into(),
                            );
                            ui.set_quick_result_text(preview.into());
                            ui.set_quick_result_open(true);
                        }
                    }
                }
                Err(err) => {
                    let err_str = err.to_string();
                    let is_local_only =
                        audio_policy.offline_mode == voicenote_core::OfflineSttMode::LocalEngine
                            || api_key.trim().is_empty();
                    note.stt_status = if is_local_only {
                        SttStatus::OfflineDraft
                    } else {
                        SttStatus::Queued
                    };
                    if !append_mode {
                        note.body_smart = if is_local_only {
                            format!(
                                "Не удалось выполнить локальное распознавание:\n{err_str}\n\nАудио сохранено в заметке. Проверьте наличие весов модели и исполняемого файла (.exe) в UserData/models/bin/ в разделе «Настройки → Запись и STT»."
                            )
                        } else {
                            format!(
                                "Ошибка распознавания Gemini API:\n{err_str}\n\nАудио сохранено. Проверьте API-ключ, имя модели или прокси в «Настройки → Запись и STT» и нажмите «Проверить API»."
                            )
                        };
                    }
                    note.touch();
                    let note_is_todo = note.is_todo;
                    let _ = s.store.upsert_note(note);
                    s.mark_note_mutated();
                    let msg = if is_local_only {
                        format!("Локальный STT: {err_str}")
                    } else {
                        let gmsg = format!("Ошибка Gemini API: {err_str}");
                        s.gemini_key_state = 3;
                        s.gemini_test_status = gmsg.clone();
                        gmsg
                    };
                    s.push_log(msg.clone());
                    s.set_toast(msg.clone(), None);
                    if s.should_notify_event("error") && !s.config.audio.walk_mode {
                        let opts = s.notification_options(false);
                        show_os_notification_ex(
                            "VoiceNote · Ошибка STT",
                            &msg,
                            &target_note_id,
                            note_is_todo,
                            &opts,
                        );
                    }
                }
            }
            if let Some(ui) = weak_ui.upgrade() {
                project_to_ui(&s, &ui);
            }
        });
    });
}

/// Downloads and installs a Windows STT runtime executable (`.exe` + DLLs) into `UserData/models/bin/`.
pub fn spawn_runtime_binary_download(
    model_id: String,
    proxy_url: String,
    models_dir: PathBuf,
    state: Arc<Mutex<AppState>>,
    weak_ui: Weak<MainWindow>,
) {
    std::thread::spawn(move || {
        let mgr = OfflineModelManager::new(models_dir);
        let mut last_pct: u8 = 0;
        let outcome = mgr.download_runtime_for_model(&model_id, &proxy_url, |pct| {
            if pct == last_pct && pct != 100 {
                return;
            }
            last_pct = pct;
            let st_p = state.clone();
            let weak_p = weak_ui.clone();
            let id_p = model_id.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Ok(mut s) = st_p.lock() {
                    s.runtime_download_progress.insert(id_p, pct);
                    if let Some(ui) = weak_p.upgrade() {
                        project_to_ui(&s, &ui);
                    }
                }
            });
        });

        let _ = slint::invoke_from_event_loop(move || {
            let Ok(mut s) = state.lock() else {
                return;
            };
            s.runtime_download_progress.remove(&model_id);
            match outcome {
                Ok(exe_path) => {
                    s.model_download_error.clear();
                    let fname = exe_path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("runtime.exe");
                    let msg = format!("Движок установлен в bin/: {fname}");
                    s.push_log(msg.clone());
                    s.set_toast(msg, None);
                }
                Err(err) => {
                    let msg = format!("Ошибка установки движка ({model_id}): {err}");
                    s.model_download_error = msg.clone();
                    s.push_log(msg.clone());
                    s.set_toast(msg, None);
                }
            }
            if let Some(ui) = weak_ui.upgrade() {
                project_to_ui(&s, &ui);
            }
        });
    });
}

/// Streams an offline STT model package into `UserData/models/<id>/` on a background thread
/// with live byte/percentage progress updates back to the Slint UI.
#[allow(clippy::too_many_arguments)]
pub fn spawn_model_download(
    model_id: String,
    display_name: String,
    download_url: String,
    expected_size_mb: u32,
    proxy_url: String,
    models_dir: PathBuf,
    state: Arc<Mutex<AppState>>,
    weak_ui: Weak<MainWindow>,
) {
    std::thread::spawn(move || {
        let mgr = OfflineModelManager::new(models_dir);
        let mut last_pct: u8 = 0;
        let mut last_emit = std::time::Instant::now()
            .checked_sub(std::time::Duration::from_secs(1))
            .unwrap_or_else(std::time::Instant::now);

        let outcome = mgr.download_model_archive(
            &model_id,
            &download_url,
            expected_size_mb,
            &proxy_url,
            |prog| {
                let now = std::time::Instant::now();
                let due = now.duration_since(last_emit).as_millis() >= 150
                    || prog.pct > last_pct
                    || prog.pct == 100;
                if !due {
                    return;
                }
                last_pct = prog.pct;
                last_emit = now;

                let dl_mb = prog.downloaded_bytes as f64 / (1024.0 * 1024.0);
                let label = if prog.total_bytes > 0 {
                    let tot_mb = prog.total_bytes as f64 / (1024.0 * 1024.0);
                    format!("{dl_mb:.1} / {tot_mb:.1} МБ · {}%", prog.pct)
                } else {
                    format!("Скачано {dl_mb:.1} МБ…")
                };

                let st_p = state.clone();
                let weak_p = weak_ui.clone();
                let id_p = model_id.clone();
                let pct_p = prog.pct;
                let _ = slint::invoke_from_event_loop(move || {
                    if let Ok(mut s) = st_p.lock() {
                        s.model_download_progress.insert(id_p, (pct_p, label));
                        if let Some(ui) = weak_p.upgrade() {
                            project_to_ui(&s, &ui);
                        }
                    }
                });
            },
        );

        let _ = slint::invoke_from_event_loop(move || {
            let Ok(mut s) = state.lock() else {
                return;
            };
            s.model_download_progress.remove(&model_id);
            match outcome {
                Ok((_path, bytes)) => {
                    let mb = bytes as f64 / (1024.0 * 1024.0);
                    s.model_download_error.clear();
                    let msg = format!("Модель скачана: {display_name} ({mb:.1} МБ)");
                    s.push_log(msg.clone());
                    s.set_toast(msg, None);
                }
                Err(err) => {
                    let msg = format!("Ошибка загрузки {display_name}: {err}");
                    s.model_download_error = msg.clone();
                    s.push_log(msg.clone());
                    s.set_toast(msg, None);
                }
            }
            if let Some(ui) = weak_ui.upgrade() {
                project_to_ui(&s, &ui);
            }
        });
    });
}
