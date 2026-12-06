use crate::presenter::project_to_ui;
use crate::state::AppState;
use slint::Weak;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use voicenote_core::{AudioPolicyConfig, GeminiConfig, Note, PasteMode, SttStatus};
use voicenote_infra::{route_transcription, GeminiClient, OfflineModelManager, SttRequest};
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
                    let pasted_text = routed.smart_text.clone();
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
                    let _ = s.store.upsert_note(note);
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
                    s.push_log(format!("Распознавание завершено ({})", routed.engine_label));
                    s.set_toast(format!("Готово: {}", routed.engine_label), None);
                    if routed.stt_status == SttStatus::Ready && !walk {
                        if let Some(ui) = weak_ui.upgrade() {
                            let preview: String = pasted_text.chars().take(180).collect();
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
                    note.stt_status = SttStatus::Queued;
                    if !append_mode {
                        note.body_smart = format!(
                            "Ошибка распознавания Gemini API:\n{err_str}\n\nАудио сохранено. Проверьте API-ключ, имя модели или прокси в «Настройки → Запись и STT» и нажмите «Проверить API»."
                        );
                    }
                    note.touch();
                    let _ = s.store.upsert_note(note);
                    s.mark_note_mutated();
                    let msg = format!("Ошибка Gemini API: {err_str}");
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
