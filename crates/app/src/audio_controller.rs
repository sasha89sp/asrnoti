use crate::controller::refresh;
use crate::state::AppState;
use crate::workers::{spawn_audio_transcription, spawn_gemini_summary};
use chrono::Local;
use slint::{ComponentHandle, Weak};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use voicenote_core::{Note, RecordingEvaluation, SttStatus};
use voicenote_infra::{
    recover_session_wav, save_json_atomic, AudioCaptureController, StreamingRecorder, SttRequest,
};
use voicenote_platform::WindowsAutoDucker;
use voicenote_ui::MainWindow;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordingStopReason {
    Manual,
    SilenceTimeout,
    MaxDuration,
    Cancel,
}

pub struct RecordingStopContext<'a> {
    pub state: &'a Arc<Mutex<AppState>>,
    pub weak: &'a Weak<MainWindow>,
    pub capture: &'a Rc<RefCell<AudioCaptureController>>,
    pub recorder: &'a Rc<RefCell<Option<StreamingRecorder>>>,
    pub ducker: &'a Rc<RefCell<WindowsAutoDucker>>,
}

fn sync_live_gemini_from_ui(s: &mut AppState, weak: &Weak<MainWindow>) {
    if let Some(w) = weak.upgrade() {
        let ui_key = w.get_gemini_api_key().trim().to_string();
        if !ui_key.is_empty() {
            s.gemini_api_key = ui_key;
        }
        let ui_model = w.get_gemini_model().trim().to_string();
        if !ui_model.is_empty() {
            s.config.gemini.stt_model = ui_model;
        }
        let ui_sum = w.get_gemini_summary_model().trim().to_string();
        if !ui_sum.is_empty() {
            s.config.gemini.summary_model = ui_sum;
        }
        s.config.gemini.proxy_url = w.get_proxy_url().trim().to_string();
        s.config.gemini.custom_base_url = w.get_custom_base_url().trim().to_string();
        s.config.gemini.custom_dictionary = w.get_custom_dictionary().to_string();
        s.config.gemini.compress_audio = w.get_compress_audio();
        s.config.gemini.include_timestamps = w.get_include_timestamps();
    }
}

pub fn start_recording_session(
    ctx: &RecordingStopContext<'_>,
    append: bool,
) {
    let fg_hwnd = voicenote_platform::capture_foreground_window();
    let (blobs_dir, folder_id, mic_name, auto_duck, haptics, pocket_guard, notify_hidden) = match ctx.state.lock() {
        Ok(s) => (
            s.platform.paths().blobs_dir.clone(),
            if s.config.gemini.active_preset == "tasks" { s.default_tasks_folder_id() } else { s.default_folder_id() },
            s.config.windows.selected_microphone.clone(),
            s.config.windows.auto_ducking,
            s.config.android.haptics_enabled,
            s.config.android.proximity_pocket_guard,
            s.window_hidden && s.config.notifications_enabled && !s.config.audio.walk_mode,
        ),
        Err(_) => return,
    };
    if let Err(err) = ctx.capture.borrow_mut().start(&mic_name) {
        if let Ok(mut s) = ctx.state.lock() { s.set_toast(format!("Микрофон недоступен: {err}"), None); }
        refresh(ctx.state, ctx.weak);
        return;
    }
    if auto_duck { ctx.ducker.borrow_mut().duck(); }
    if haptics { voicenote_platform::android::trigger_android_haptic(false); }
    if pocket_guard { voicenote_platform::android::set_android_pocket_guard(true); }
    voicenote_platform::android::set_native_recording_active(true);
    let sr = ctx.capture.borrow().sample_rate();
    if let Ok(stream_rec) = StreamingRecorder::start(&blobs_dir, folder_id, sr) {
        *ctx.recorder.borrow_mut() = Some(stream_rec);
    }
    if let Ok(mut s) = ctx.state.lock() {
        s.is_recording = true;
        s.append_recording = append;
        s.recording_started_at = Some(std::time::Instant::now());
        s.last_foreground_hwnd = fg_hwnd;
        s.push_log("Запись голоса запущена (потоковый режим)");
        s.set_toast(
            if append {
                "Додиктовка запущена…"
            } else {
                "Идёт запись голоса…"
            },
            None,
        );
    }
    if notify_hidden {
        voicenote_platform::show_os_notification(
            "VoiceNote",
            if append { "Додиктовка запущена…" } else { "Идёт запись голоса…" },
            "",
            false,
        );
    }
    refresh(ctx.state, ctx.weak);
}

pub fn finish_active_recording(ctx: &RecordingStopContext<'_>, reason: RecordingStopReason) {
    let pcm = ctx.capture.borrow_mut().stop();
    ctx.ducker.borrow_mut().restore();
    voicenote_platform::android::set_android_pocket_guard(false);
    voicenote_platform::android::set_native_recording_active(false);
    let maybe_rec = ctx.recorder.borrow_mut().take();

    let (blobs_dir, models_dir, policy, gemini_cfg, api_key, append_mode, vault_arc, haptics) =
        match ctx.state.lock() {
            Ok(mut s) => {
                s.is_recording = false;
                s.recording_started_at = None;
                sync_live_gemini_from_ui(&mut s, ctx.weak);
                (
                    s.platform.paths().blobs_dir.clone(),
                    s.platform.paths().models_dir.clone(),
                    s.config.audio.clone(),
                    s.config.gemini.clone(),
                    s.gemini_api_key.clone(),
                    s.append_recording,
                    s.vault_manager.vault_arc(),
                    s.config.android.haptics_enabled,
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

    if reason == RecordingStopReason::Cancel {
        stream_rec.cancel();
        if let Ok(mut s) = ctx.state.lock() {
            s.push_log("Запись отменена пользователем");
            s.set_toast("Запись отменена", None);
        }
        refresh(ctx.state, ctx.weak);
        return;
    }

    let _ = stream_rec.push_pcm16_chunk(&pcm);
    if let Ok(finalized) = stream_rec.finish(
        &blobs_dir,
        &policy,
        gemini_cfg.compress_audio,
        vault_arc.as_deref(),
    ) {
        match finalized.evaluation {
            RecordingEvaluation::DiscardAccidentalPress => {
                if let Ok(mut s) = ctx.state.lock() {
                    s.set_toast("Отброшено случайное нажатие (< 0.8 сек)", None);
                }
            }
            RecordingEvaluation::DiscardSilentRecording => {
                if let Ok(mut s) = ctx.state.lock() {
                    s.set_toast("Запись содержит только тишину", None);
                }
            }
            _ => {
                let reason_toast = match reason {
                    RecordingStopReason::SilenceTimeout => "Автостоп по тишине · распознавание…",
                    RecordingStopReason::MaxDuration => "Достигнут лимит времени · распознавание…",
                    _ => "Аудио отправлено на распознавание…",
                };
                let target_id = if let Ok(mut s) = ctx.state.lock() {
                    let id = if append_mode {
                        if let Some(mut existing) = s.selected_note() {
                            let before = existing.clone();
                            crate::history_sync::push_note_local_snapshot(&mut s, &before);
                            existing.audio_duration_secs = existing.audio_duration_secs.saturating_add(finalized.duration_secs);
                            if finalized.encrypted_blob_name.is_some() { existing.audio_blob_id = finalized.encrypted_blob_name.clone(); }
                            existing.touch();
                            let eid = existing.id.clone();
                            let after = existing.clone();
                            let _ = s.store.upsert_note(existing);
                            crate::action_history_controller::record_notes_action(&mut s, format!("Додиктовка «{}»", before.title), vec![before], vec![after], vec![]);
                            eid
                        } else {
                            s.selected_note_id.clone().unwrap_or_default()
                        }
                    } else {
                        let target_folder = if gemini_cfg.active_preset == "tasks" { s.default_tasks_folder_id() } else { s.default_folder_id() };
                        let mut note = Note::new_text(target_folder, format!("Голосовая заметка {}", Local::now().format("%H:%M")), gemini_cfg.active_preset == "tasks");
                        note.stt_status = SttStatus::Processing;
                        note.audio_duration_secs = finalized.duration_secs;
                        note.audio_blob_id = finalized.encrypted_blob_name.clone();
                        note.body_smart = "Распознавание аудио…".into();
                        let nid = note.id.clone();
                        let snap = note.clone();
                        let _ = s.store.upsert_note(note);
                        crate::editor_controller::select_note(&mut s, &nid);
                        crate::action_history_controller::record_notes_action(&mut s, "Голосовая заметка", vec![], vec![snap], vec![nid.clone()]);
                        nid
                    };
                    s.mark_note_mutated();
                    s.set_toast(reason_toast, None);
                    id
                } else {
                    return;
                };
                let req = SttRequest {
                    audio_bytes: finalized.wav_bytes,
                    mime_type: "audio/wav".into(),
                    mode: gemini_cfg.active_preset.clone(),
                    custom_dictionary: gemini_cfg.custom_dictionary.clone(),
                    include_timestamps: gemini_cfg.include_timestamps,
                };
                spawn_audio_transcription(
                    api_key, gemini_cfg, policy, models_dir, req, target_id, append_mode,
                    ctx.state.clone(), ctx.weak.clone(),
                );
            }
        }
    }
    refresh(ctx.state, ctx.weak);
}

fn summary_via_local(s: &AppState) -> bool {
    s.config.local_llm.should_prefer_local_for_ai_and_summary()
        || (s.gemini_api_key.trim().is_empty() && s.config.local_llm.should_fallback_local_for_ai_and_summary())
}

pub fn trigger_daily_summary(state: &Arc<Mutex<AppState>>, weak: &Weak<MainWindow>) {
    let payload = if let Ok(mut s) = state.lock() {
        sync_live_gemini_from_ui(&mut s, weak);
        let notes: Vec<Note> = s
            .store
            .list_notes()
            .into_iter()
            .filter(|n| !n.is_trashed && n.source_note_ids.is_empty())
            .take(8)
            .collect();
        let msg = if summary_via_local(&s) { "Генерация «Итогов дня» через локальную LLM…" } else { "Генерация «Итогов дня» через Gemini API…" };
        s.set_toast(msg, None);
        (s.gemini_api_key.clone(), s.config.gemini.clone(), notes)
    } else {
        return;
    };
    refresh(state, weak);
    let heading = format!("Итоги дня ({})", Local::now().format("%d.%m.%Y"));
    spawn_gemini_summary(payload.0, payload.1, payload.2, heading, state.clone(), weak.clone());
}

pub fn bind_audio_and_ai_callbacks(
    ui: &MainWindow,
    state: &Arc<Mutex<AppState>>,
    capture: Rc<RefCell<AudioCaptureController>>,
    recorder: Rc<RefCell<Option<StreamingRecorder>>>,
) {
    let ducker = Rc::new(RefCell::new(WindowsAutoDucker::new()));
    let toggle_capture = {
        let st = state.clone();
        let weak = ui.as_weak();
        let cap = capture.clone();
        let rec = recorder.clone();
        let duck = ducker.clone();
        move |append: bool| {
            let (currently_recording, clip_mode, table_voice_mode, ai_voice_mode) = st
                .lock()
                .map(|s| (s.is_recording, s.clipboard_dictation_mode, s.tables.voice_target_cell.is_some(), s.ai_panel.voice_recording))
                .unwrap_or((false, false, false, false));
            let ctx = RecordingStopContext { state: &st, weak: &weak, capture: &cap, recorder: &rec, ducker: &duck };
            if !currently_recording { start_recording_session(&ctx, append); }
            else if ai_voice_mode { crate::ai_studio_voice::finish_ai_studio_voice_dictation(&ctx, false); }
            else if table_voice_mode { crate::table_voice_controller::finish_table_cell_dictation(&ctx, false); }
            else if clip_mode { crate::dictation_controller::finish_clipboard_dictation(&ctx, false); }
            else { finish_active_recording(&ctx, RecordingStopReason::Manual); }
        }
    };

    let tc1 = toggle_capture.clone();
    ui.on_toggle_record(move || tc1(false));
    ui.on_append_voice(move || toggle_capture(true));
    {
        let (st, weak, cap, rec, duck) = (state.clone(), ui.as_weak(), capture.clone(), recorder.clone(), ducker.clone());
        ui.on_toggle_table_voice_dictation(move || {
            let ctx = RecordingStopContext { state: &st, weak: &weak, capture: &cap, recorder: &rec, ducker: &duck };
            crate::table_voice_controller::toggle_table_cell_dictation(&ctx);
        });
    }
    {
        let (st, weak, cap, rec, duck) = (state.clone(), ui.as_weak(), capture.clone(), recorder.clone(), ducker.clone());
        ui.global::<voicenote_ui::AiPanelState>().on_toggle_voice_input(move || {
            let ctx = RecordingStopContext { state: &st, weak: &weak, capture: &cap, recorder: &rec, ducker: &duck };
            crate::ai_studio_voice::toggle_ai_studio_voice_dictation(&ctx);
        });
    }

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_set_quick_mode(move |m| {
        if let Ok(mut s) = st.lock() {
            s.config.gemini.active_preset = m.to_string();
            s.bump_config_rev();
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_toggle_walk_mode(move |enabled| {
        if let Ok(mut s) = st.lock() {
            s.config.audio.walk_mode = enabled;
            s.bump_config_rev();
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
            s.set_toast(
                if enabled {
                    "Карманный Walk-режим включён (без авто-вставки и оверлеев)"
                } else {
                    "Walk-режим выключен"
                },
                None,
            );
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_recover_interrupted(move || {
        let task = if let Ok(mut s) = st.lock() {
            sync_live_gemini_from_ui(&mut s, &weak);
            s.interrupted_sessions.pop().map(|meta| {
                (
                    meta,
                    s.platform.paths().blobs_dir.clone(),
                    s.platform.paths().models_dir.clone(),
                    s.gemini_api_key.clone(),
                    s.config.gemini.clone(),
                    s.config.audio.clone(),
                )
            })
        } else {
            None
        };
        if let Some((meta, blobs_dir, models_dir, api_key, gemini_cfg, policy)) = task {
            if let Ok((wav, dur)) = recover_session_wav(&blobs_dir, &meta, 16_000) {
                let nid = if let Ok(mut s) = st.lock() {
                    let mut note = Note::new_text(meta.target_folder_id, "Восстановленная запись", false);
                    note.audio_duration_secs = dur;
                    note.stt_status = SttStatus::Processing;
                    note.body_smart = "Распознавание восстановленной записи…".into();
                    let id = note.id.clone();
                    let snap = note.clone();
                    let _ = s.store.upsert_note(note);
                    crate::editor_controller::select_note(&mut s, &id);
                    crate::action_history_controller::record_notes_action(&mut s, "Восстановлена запись", vec![], vec![snap], vec![id.clone()]);
                    s.mark_note_mutated();
                    s.set_toast("Прерванная запись восстановлена", None);
                    id
                } else {
                    return;
                };
                let req = SttRequest {
                    audio_bytes: wav,
                    mime_type: "audio/wav".into(),
                    mode: gemini_cfg.active_preset.clone(),
                    custom_dictionary: gemini_cfg.custom_dictionary.clone(),
                    include_timestamps: gemini_cfg.include_timestamps,
                };
                spawn_audio_transcription(
                    api_key, gemini_cfg, policy, models_dir, req, nid, false, st.clone(), weak.clone(),
                );
            }
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_toggle_audio_play(move || {
        if let Ok(mut s) = st.lock() {
            if s.playback.is_playing() {
                s.playback.stop();
                s.is_audio_playing = false;
                s.set_toast("Воспроизведение остановлено", None);
            } else if let Some(note) = s.selected_note() {
                let Some(blob_id) = note.audio_blob_id else {
                    s.set_toast("Для этой заметки нет сохранённого аудиофайла", None);
                    drop(s);
                    refresh(&st, &weak);
                    return;
                };
                let blob_path = s.platform.paths().blobs_dir.join(&blob_id);
                match std::fs::read(&blob_path) {
                    Ok(raw) => {
                        let wav = if raw.len() >= 4 && &raw[0..4] == b"RIFF" {
                            Ok(raw)
                        } else if let Some(vault) = s.vault_manager.vault() {
                            vault
                                .decrypt_bytes(&raw)
                                .map_err(|e| format!("Не удалось расшифровать аудио: {e}"))
                        } else {
                            Err("Разблокируйте хранилище для воспроизведения зашифрованного аудио".into())
                        };
                        match wav.and_then(|bytes| s.playback.play_wav_bytes(bytes)) {
                            Ok(()) => {
                                s.is_audio_playing = true;
                                s.push_log("Воспроизведение аудио в памяти (без временных файлов)");
                            }
                            Err(err) => {
                                s.is_audio_playing = false;
                                s.set_toast(err, None);
                            }
                        }
                    }
                    Err(err) => s.set_toast(format!("Аудиофайл не найден на диске: {err}"), None),
                }
            }
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    ui.on_seek_audio(move |frac| {
        if let Ok(s) = st.lock() {
            s.playback.seek_fraction(frac);
        }
    });

    let st = state.clone();
    let weak = ui.as_weak();
    let cap_test = capture.clone();
    ui.on_toggle_mic_test(move || {
        let (is_recording, was_testing, mic_name) = match st.lock() {
            Ok(s) => (s.is_recording, s.mic_testing, s.config.windows.selected_microphone.clone()),
            Err(_) => return,
        };
        if is_recording {
            if let Ok(mut s) = st.lock() {
                s.set_toast("Остановите текущую запись перед тестом микрофона", None);
            }
            refresh(&st, &weak);
            return;
        }
        if was_testing {
            let _ = cap_test.borrow_mut().stop();
            if let Ok(mut s) = st.lock() {
                s.mic_testing = false;
                s.set_toast("Тест микрофона завершён", None);
            }
        } else if let Err(err) = cap_test.borrow_mut().start(&mic_name) {
            if let Ok(mut s) = st.lock() {
                s.mic_testing = false;
                s.set_toast(format!("Ошибка теста микрофона: {err}"), None);
            }
        } else if let Ok(mut s) = st.lock() {
            s.mic_testing = true;
            s.set_toast(format!("Тест микрофона: {mic_name}"), None);
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_generate_daily_summary(move || trigger_daily_summary(&st, &weak));

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_batch_summarize(move || {
        let payload = if let Ok(mut s) = st.lock() {
            sync_live_gemini_from_ui(&mut s, &weak);
            let notes: Vec<Note> = s.store.list_notes().into_iter().filter(|n| s.checked_ids.contains(&n.id)).collect();
            let msg = if summary_via_local(&s) { "Генерация сводки через локальную LLM…" } else { "Генерация сводки по выделенным заметкам…" };
            s.set_toast(msg, None);
            (s.gemini_api_key.clone(), s.config.gemini.clone(), notes)
        } else {
            return;
        };
        refresh(&st, &weak);
        let heading = format!("Сводка ({} заметок)", payload.2.len());
        spawn_gemini_summary(payload.0, payload.1, payload.2, heading, st.clone(), weak.clone());
    });
}
