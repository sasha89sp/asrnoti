use crate::action_history_controller::record_notes_action;
use crate::audio_controller::RecordingStopContext;
use crate::controller::refresh;
use crate::presenter::project_to_ui;
use crate::state::AppState;
use chrono::Utc;
use slint::ComponentHandle;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use voicenote_core::{
    prune_dictation_history, push_and_prune_dictation_history, ClipboardDictationEntry, Language,
    Note, PasteMode, RecordingEvaluation, ScopeFilter, SttStatus,
};
use voicenote_infra::{
    route_transcription_with_local_llm, save_json_atomic, StreamingRecorder, SttRequest,
};
use voicenote_platform::{
    capture_foreground_window, copy_text_to_clipboard, paste_into_window_with_options,
    show_os_notification, show_os_notification_ex,
};
use voicenote_ui::MainWindow;

pub const DICTATION_HISTORY_FILE: &str = "dictation_history.json";

pub fn handle_clipboard_dictation_event(
    ctx: &RecordingStopContext<'_>,
    window: &MainWindow,
    start: bool,
    stop: bool,
    toggle: bool,
) {
    let (rec_on, clip_on) = ctx
        .state
        .lock()
        .map(|s| (s.is_recording, s.clipboard_dictation_mode))
        .unwrap_or((false, false));
    if start && !rec_on {
        start_clipboard_dictation_session(ctx);
    } else if stop && rec_on && clip_on {
        finish_clipboard_dictation(ctx, false);
    } else if toggle {
        if !rec_on {
            start_clipboard_dictation_session(ctx);
        } else if clip_on {
            finish_clipboard_dictation(ctx, false);
        } else if let Ok(mut s) = ctx.state.lock() {
            s.set_toast("Сначала остановите запись обычной заметки", None);
            project_to_ui(&s, window);
        }
    }
}

pub fn persist_dictation_history(state: &AppState) {
    let path = state.platform.paths().data_root.join(DICTATION_HISTORY_FILE);
    let _ = save_json_atomic(&path, &state.dictation_history);
}

pub fn start_clipboard_dictation_session(ctx: &RecordingStopContext<'_>) {
    let fg_hwnd = capture_foreground_window();
    let (blobs_dir, mic_name, auto_duck, haptics, pocket_guard, notify_hidden, en) =
        match ctx.state.lock() {
            Ok(s) => {
                if s.is_recording {
                    return;
                }
                (
                    s.platform.paths().blobs_dir.clone(),
                    s.config.windows.selected_microphone.clone(),
                    s.config.windows.auto_ducking,
                    s.config.android.haptics_enabled,
                    s.config.android.proximity_pocket_guard,
                    s.window_hidden && s.config.notifications_enabled && !s.config.audio.walk_mode,
                    s.config.language == Language::En,
                )
            }
            Err(_) => return,
        };

    if let Err(err) = ctx.capture.borrow_mut().start(&mic_name) {
        if let Ok(mut s) = ctx.state.lock() {
            s.set_toast(format!("Микрофон недоступен: {err}"), None);
        }
        refresh(ctx.state, ctx.weak);
        return;
    }

    if auto_duck {
        ctx.ducker.borrow_mut().duck();
    }
    if haptics {
        voicenote_platform::android::trigger_android_haptic(false);
    }
    if pocket_guard {
        voicenote_platform::android::set_android_pocket_guard(true);
    }
    voicenote_platform::android::set_native_recording_active(true);

    let sr = ctx.capture.borrow().sample_rate();
    if let Ok(stream_rec) = StreamingRecorder::start(&blobs_dir, String::new(), sr) {
        *ctx.recorder.borrow_mut() = Some(stream_rec);
    }

    if let Ok(mut s) = ctx.state.lock() {
        s.is_recording = true;
        s.clipboard_dictation_mode = true;
        s.append_recording = false;
        s.recording_started_at = Some(Instant::now());
        s.last_foreground_hwnd = fg_hwnd;
        s.push_log("Запущена диктовка в буфер обмена (без создания заметки)");
        s.set_toast(
            if en {
                "Dictating to clipboard…"
            } else {
                "Диктовка в буфер обмена…"
            },
            None,
        );
    }
    if notify_hidden {
        show_os_notification(
            "VoiceNote",
            if en {
                "Dictating to clipboard…"
            } else {
                "Диктовка в буфер обмена…"
            },
            "",
            false,
        );
    }
    refresh(ctx.state, ctx.weak);
}

pub fn finish_clipboard_dictation(ctx: &RecordingStopContext<'_>, cancel: bool) {
    let pcm = ctx.capture.borrow_mut().stop();
    ctx.ducker.borrow_mut().restore();
    voicenote_platform::android::set_android_pocket_guard(false);
    voicenote_platform::android::set_native_recording_active(false);
    let maybe_rec = ctx.recorder.borrow_mut().take();

    let (blobs_dir, models_dir, policy, gemini_cfg, local_llm_cfg, local_llm_key, api_key, fg_hwnd, haptics, en) =
        match ctx.state.lock() {
            Ok(mut s) => {
                s.is_recording = false;
                s.clipboard_dictation_mode = false;
                s.recording_started_at = None;
                (
                    s.platform.paths().blobs_dir.clone(),
                    s.platform.paths().models_dir.clone(),
                    s.config.audio.clone(),
                    s.config.gemini.clone(),
                    s.config.local_llm.clone(),
                    s.local_llm_api_key.clone(),
                    s.gemini_api_key.clone(),
                    s.last_foreground_hwnd,
                    s.config.android.haptics_enabled,
                    s.config.language == Language::En,
                )
            }
            Err(_) => return,
        };

    if haptics {
        voicenote_platform::android::trigger_android_haptic(true);
    }
    let Some(mut stream_rec) = maybe_rec else {
        refresh(ctx.state, ctx.weak);
        return;
    };

    if cancel {
        stream_rec.cancel();
        if let Ok(mut s) = ctx.state.lock() {
            s.set_toast(if en { "Clipboard dictation cancelled" } else { "Диктовка в буфер отменена" }, None);
        }
        refresh(ctx.state, ctx.weak);
        return;
    }

    let _ = stream_rec.push_pcm16_chunk(&pcm);
    let Ok(finalized) = stream_rec.finish_with_blob_option(
        &blobs_dir,
        &policy,
        gemini_cfg.compress_audio,
        None,
        false,
    ) else {
        refresh(ctx.state, ctx.weak);
        return;
    };

    match finalized.evaluation {
        RecordingEvaluation::DiscardAccidentalPress => {
            if let Ok(mut s) = ctx.state.lock() {
                s.set_toast(if en { "Accidental press ignored (< 0.8s)" } else { "Отброшено случайное нажатие (< 0.8 сек)" }, None);
            }
            refresh(ctx.state, ctx.weak);
        }
        RecordingEvaluation::DiscardSilentRecording => {
            if let Ok(mut s) = ctx.state.lock() {
                s.set_toast(if en { "Silence recorded — nothing copied" } else { "Записана только тишина" }, None);
            }
            refresh(ctx.state, ctx.weak);
        }
        _ => {
            if let Ok(mut s) = ctx.state.lock() {
                s.set_toast(
                    if en {
                        "Transcribing to clipboard…"
                    } else {
                        "Распознавание текста в буфер…"
                    },
                    None,
                );
            }
            refresh(ctx.state, ctx.weak);

            let req = SttRequest {
                audio_bytes: finalized.wav_bytes,
                mime_type: "audio/wav".into(),
                mode: gemini_cfg.active_preset.clone(),
                custom_dictionary: gemini_cfg.custom_dictionary.clone(),
                include_timestamps: gemini_cfg.include_timestamps,
            };
            let dur_secs = finalized.duration_secs;
            let state_cl = ctx.state.clone();
            let weak_ui = ctx.weak.clone();

            std::thread::spawn(move || {
                let outcome = route_transcription_with_local_llm(
                    &api_key,
                    &gemini_cfg,
                    &policy,
                    &models_dir,
                    &local_llm_cfg,
                    &local_llm_key,
                    true,
                    &req,
                );
                let _ = slint::invoke_from_event_loop(move || {
                    let Ok(mut s) = state_cl.lock() else { return };
                    match outcome {
                        Ok(routed) => {
                            if let Some(warn) = &routed.llm_warning {
                                s.push_log(warn.clone());
                            }
                            if routed.used_gemini {
                                s.gemini_key_state = 2;
                                s.gemini_test_status = format!("Gemini API работает ({})", routed.engine_label);
                            } else if let Some(gerr) = &routed.gemini_error {
                                s.gemini_key_state = 3;
                                s.gemini_test_status = format!("Ошибка Gemini API: {gerr}");
                            }
                            let text = routed.smart_text.trim().to_string();
                            if text.is_empty() {
                                s.set_toast("Пустая расшифровка", None);
                            } else {
                                let _ = copy_text_to_clipboard(&text);
                                let auto_pasted = if s.config.windows.clipboard_dictation_auto_paste
                                    && !s.platform.is_mobile()
                                    && fg_hwnd != 0
                                {
                                    let direct = matches!(s.config.windows.paste_mode, PasteMode::DirectInput);
                                    paste_into_window_with_options(fg_hwnd, &text, direct, false).is_ok()
                                } else {
                                    false
                                };
                                s.last_transcript = text.clone();
                                let entry = ClipboardDictationEntry::new(
                                    text.clone(),
                                    routed.verbatim_text,
                                    Utc::now().timestamp_millis(),
                                    dur_secs,
                                    routed.engine_label.clone(),
                                    auto_pasted,
                                );
                                let ret_days = s.config.windows.clipboard_history_retention_days;
                                push_and_prune_dictation_history(
                                    &mut s.dictation_history,
                                    entry,
                                    ret_days,
                                    Utc::now().timestamp_millis(),
                                );
                                persist_dictation_history(&s);

                                let msg = if auto_pasted {
                                    "Скопировано в буфер и вставлено в окно"
                                } else {
                                    "Скопировано в буфер обмена"
                                };
                                s.push_log(format!("Диктовка в буфер ({}): {}", routed.engine_label, msg));
                                s.set_toast(format!("{msg} · {}", routed.engine_label), None);

                                let preview: String = text.chars().take(180).collect();
                                if s.should_notify_event("transcription") && !s.config.audio.walk_mode {
                                    let opts = s.notification_options(false);
                                    show_os_notification_ex(
                                        &format!("VoiceNote · {msg}"),
                                        &preview,
                                        "",
                                        false,
                                        &opts,
                                    );
                                }
                                if routed.stt_status == SttStatus::Ready && !s.window_hidden {
                                    if let Some(ui) = weak_ui.upgrade() {
                                        ui.set_quick_result_badge(format!("{msg} · {}", routed.engine_label).into());
                                        ui.set_quick_result_text(preview.into());
                                        ui.set_quick_result_open(true);
                                    }
                                }
                            }
                        }
                        Err(err) => {
                            let msg = format!("Ошибка диктовки в буфер: {err}");
                            s.record_error(msg.clone());
                            s.set_toast(msg.clone(), None);
                            if s.should_notify_event("error") {
                                let opts = s.notification_options(false);
                                show_os_notification_ex("VoiceNote · Ошибка диктовки", &msg, "", false, &opts);
                            }
                        }
                    }
                    if let Some(ui) = weak_ui.upgrade() {
                        project_to_ui(&s, &ui);
                    }
                });
            });
        }
    }
}

pub fn bind_dictation_history_callbacks(ui: &MainWindow, state: &Arc<Mutex<AppState>>) {
    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_copy_dictation_item(move |id| {
        if let Ok(mut s) = st.lock() {
            if let Some(text) = s.dictation_history.iter().find(|e| e.id == id.as_str()).map(|e| e.text.clone()) {
                let _ = copy_text_to_clipboard(&text);
                s.last_transcript = text;
                s.set_toast("Текст диктовки скопирован в буфер", None);
            }
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_promote_dictation_item(move |id| {
        if let Ok(mut s) = st.lock() {
            if let Some(entry) = s.dictation_history.iter().find(|e| e.id == id.as_str()).cloned() {
                let first_line = entry.text.lines().next().unwrap_or("").trim();
                let title: String = if first_line.chars().count() > 48 {
                    format!("{}…", first_line.chars().take(48).collect::<String>())
                } else if first_line.is_empty() {
                    "Диктовка из буфера".into()
                } else {
                    first_line.to_string()
                };
                let mut note = Note::new_text(s.default_folder_id(), title, false);
                note.body_smart = entry.text;
                note.body_verbatim = entry.verbatim_text;
                note.audio_duration_secs = entry.duration_secs;
                note.stt_status = SttStatus::Ready;
                let nid = note.id.clone();
                let snap = note.clone();
                let _ = s.store.upsert_note(note);
                s.selected_note_id = Some(nid.clone());
                s.active_scope = ScopeFilter::All;
                s.active_folder = None;
                record_notes_action(&mut s, "Диктовка → Заметка", vec![], vec![snap], vec![nid]);
                s.mark_note_mutated();
                s.set_toast("Диктовка перенесена в обычную заметку", None);
            }
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_delete_dictation_item(move |id| {
        if let Ok(mut s) = st.lock() {
            let before = s.dictation_history.len();
            s.dictation_history.retain(|e| e.id != id.as_str());
            if s.dictation_history.len() != before {
                persist_dictation_history(&s);
                s.set_toast("Запись удалена из истории диктовок", None);
            }
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_clear_dictation_history(move || {
        if let Ok(mut s) = st.lock() {
            s.dictation_history.clear();
            persist_dictation_history(&s);
            s.set_toast("История диктовок очищена", None);
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_set_clipboard_history_retention(move |days| {
        if let Ok(mut s) = st.lock() {
            let clean = if days <= 0 { 0 } else { (days as u32).max(7) };
            s.config.windows.clipboard_history_retention_days = clean;
            s.bump_config_rev();
            let before = s.dictation_history.len();
            prune_dictation_history(&mut s.dictation_history, clean, Utc::now().timestamp_millis());
            if s.dictation_history.len() != before {
                persist_dictation_history(&s);
            }
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
            let en = s.config.language == Language::En;
            let lbl = voicenote_core::format_retention_label(clean, en);
            s.set_toast(format!("Хранение истории диктовок: {lbl}"), None);
        }
        refresh(&st, &weak);
    });
}
