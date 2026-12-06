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
use voicenote_ui::MainWindow;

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
    }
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
        s.set_toast("Генерация «Итогов дня» через Gemini API…", None);
        (s.gemini_api_key.clone(), s.config.gemini.clone(), notes)
    } else {
        return;
    };
    refresh(state, weak);
    let heading = format!("Итоги дня ({})", Local::now().format("%d.%m.%Y"));
    spawn_gemini_summary(
        payload.0,
        payload.1,
        payload.2,
        heading,
        state.clone(),
        weak.clone(),
    );
}

pub fn bind_audio_and_ai_callbacks(
    ui: &MainWindow,
    state: &Arc<Mutex<AppState>>,
    capture: Rc<RefCell<AudioCaptureController>>,
    recorder: Rc<RefCell<Option<StreamingRecorder>>>,
) {
    let ducker = Rc::new(RefCell::new(voicenote_platform::WindowsAutoDucker::new()));
    let toggle_capture = {
        let st = state.clone();
        let weak = ui.as_weak();
        let cap = capture.clone();
        let rec = recorder.clone();
        let duck = ducker.clone();
        move |append: bool| {
            let currently_recording = st.lock().map(|s| s.is_recording).unwrap_or(false);
            if !currently_recording {
                let fg_hwnd = voicenote_platform::capture_foreground_window();
                let (blobs_dir, folder_id, mic_name, auto_duck) = match st.lock() {
                    Ok(s) => (
                        s.platform.paths().blobs_dir.clone(),
                        s.default_folder_id(),
                        s.config.windows.selected_microphone.clone(),
                        s.config.windows.auto_ducking,
                    ),
                    Err(_) => return,
                };
                if let Err(err) = cap.borrow_mut().start(&mic_name) {
                    if let Ok(mut s) = st.lock() {
                        s.set_toast(format!("Микрофон недоступен: {err}"), None);
                    }
                    refresh(&st, &weak);
                    return;
                }
                if auto_duck {
                    duck.borrow_mut().duck();
                }
                voicenote_platform::android::set_native_recording_active(true);
                let sr = cap.borrow().sample_rate();
                if let Ok(stream_rec) = StreamingRecorder::start(&blobs_dir, folder_id, sr) {
                    *rec.borrow_mut() = Some(stream_rec);
                }
                if let Ok(mut s) = st.lock() {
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
                refresh(&st, &weak);
            } else {
                let pcm = cap.borrow_mut().stop();
                duck.borrow_mut().restore();
                voicenote_platform::android::set_native_recording_active(false);
                let maybe_rec = rec.borrow_mut().take();
                let (blobs_dir, models_dir, policy, gemini_cfg, api_key, append_mode, vault_arc) =
                    match st.lock() {
                        Ok(mut s) => {
                            s.is_recording = false;
                            s.recording_started_at = None;
                            sync_live_gemini_from_ui(&mut s, &weak);
                            (
                                s.platform.paths().blobs_dir.clone(),
                                s.platform.paths().models_dir.clone(),
                                s.config.audio.clone(),
                                s.config.gemini.clone(),
                                s.gemini_api_key.clone(),
                                s.append_recording,
                                s.vault_manager.vault_arc(),
                            )
                        }
                        Err(_) => return,
                    };
                if let Some(mut stream_rec) = maybe_rec {
                    let _ = stream_rec.push_pcm16_chunk(&pcm);
                    if let Ok(finalized) = stream_rec.finish(&blobs_dir, &policy, vault_arc.as_deref()) {
                        match finalized.evaluation {
                            RecordingEvaluation::DiscardAccidentalPress => {
                                if let Ok(mut s) = st.lock() {
                                    s.set_toast("Отброшено случайное нажатие (< 0.8 сек)", None);
                                }
                            }
                            RecordingEvaluation::DiscardSilentRecording => {
                                if let Ok(mut s) = st.lock() {
                                    s.set_toast("Запись содержит только тишину", None);
                                }
                            }
                            _ => {
                                let target_id = if let Ok(mut s) = st.lock() {
                                    let id = if append_mode {
                                        if let Some(mut existing) = s.selected_note() {
                                            existing.audio_duration_secs = existing
                                                .audio_duration_secs
                                                .saturating_add(finalized.duration_secs);
                                            if finalized.encrypted_blob_name.is_some() {
                                                existing.audio_blob_id =
                                                    finalized.encrypted_blob_name.clone();
                                            }
                                            let eid = existing.id.clone();
                                            let _ = s.store.upsert_note(existing);
                                            eid
                                        } else {
                                            s.selected_note_id.clone().unwrap_or_default()
                                        }
                                    } else {
                                        let mut note = Note::new_text(
                                            s.default_folder_id(),
                                            format!("Голосовая заметка {}", Local::now().format("%H:%M")),
                                            gemini_cfg.active_preset == "tasks",
                                        );
                                        note.stt_status = SttStatus::Processing;
                                        note.audio_duration_secs = finalized.duration_secs;
                                        note.audio_blob_id = finalized.encrypted_blob_name.clone();
                                        note.body_smart = "Распознавание аудио…".into();
                                        let nid = note.id.clone();
                                        let _ = s.store.upsert_note(note);
                                        s.selected_note_id = Some(nid.clone());
                                        nid
                                    };
                                    s.set_toast("Аудио отправлено на распознавание…", None);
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
                                    api_key,
                                    gemini_cfg,
                                    policy,
                                    models_dir,
                                    req,
                                    target_id,
                                    append_mode,
                                    st.clone(),
                                    weak.clone(),
                                );
                            }
                        }
                    }
                }
                refresh(&st, &weak);
            }
        }
    };

    let tc1 = toggle_capture.clone();
    ui.on_toggle_record(move || tc1(false));
    ui.on_append_voice(move || toggle_capture(true));

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_set_quick_mode(move |m| {
        if let Ok(mut s) = st.lock() {
            s.config.gemini.active_preset = m.to_string();
            s.config.bump_config_rev(&s.device_id);
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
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
                    let _ = s.store.upsert_note(note);
                    s.selected_note_id = Some(id.clone());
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
                    api_key,
                    gemini_cfg,
                    policy,
                    models_dir,
                    req,
                    nid,
                    false,
                    st.clone(),
                    weak.clone(),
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
                            Err("Разблокируйте хранилище для воспроизведения зашифрованного аудио"
                                .into())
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
                    Err(err) => {
                        s.set_toast(format!("Аудиофайл не найден на диске: {err}"), None);
                    }
                }
            }
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    let cap_test = capture.clone();
    ui.on_toggle_mic_test(move || {
        let (is_recording, was_testing, mic_name) = match st.lock() {
            Ok(s) => (
                s.is_recording,
                s.mic_testing,
                s.config.windows.selected_microphone.clone(),
            ),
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
        } else {
            match cap_test.borrow_mut().start(&mic_name) {
                Ok(()) => {
                    if let Ok(mut s) = st.lock() {
                        s.mic_testing = true;
                        s.set_toast(format!("Тест микрофона: {mic_name}"), None);
                    }
                }
                Err(err) => {
                    if let Ok(mut s) = st.lock() {
                        s.mic_testing = false;
                        s.set_toast(format!("Ошибка теста микрофона: {err}"), None);
                    }
                }
            }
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
            let notes: Vec<Note> = s
                .store
                .list_notes()
                .into_iter()
                .filter(|n| s.checked_ids.contains(&n.id))
                .collect();
            s.set_toast("Генерация сводки по выделенным заметкам…", None);
            (s.gemini_api_key.clone(), s.config.gemini.clone(), notes)
        } else {
            return;
        };
        refresh(&st, &weak);
        let heading = format!("Сводка ({} заметок)", payload.2.len());
        spawn_gemini_summary(payload.0, payload.1, payload.2, heading, st.clone(), weak.clone());
    });
}
