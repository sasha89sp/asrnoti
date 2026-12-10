use crate::audio_controller::RecordingStopContext;
use crate::controller::refresh;
use crate::presenter::project_to_ui;
use slint::ComponentHandle;
use std::time::Instant;
use voicenote_core::{Language, RecordingEvaluation};
use voicenote_infra::{route_transcription_with_local_llm, StreamingRecorder, SttRequest};
use voicenote_ui::AiPanelState;

/// Toggles inline voice dictation routed directly into the AI Studio composer input.
pub fn toggle_ai_studio_voice_dictation(ctx: &RecordingStopContext<'_>) {
    let (rec_on, ai_on) = ctx
        .state
        .lock()
        .map(|s| (s.is_recording, s.ai_panel.voice_recording))
        .unwrap_or((false, false));
    if !rec_on {
        start_ai_studio_voice_dictation(ctx);
    } else if ai_on {
        finish_ai_studio_voice_dictation(ctx, false);
    } else {
        if let Ok(mut s) = ctx.state.lock() {
            s.set_toast("Сначала остановите текущую запись голоса", None);
        }
        refresh(ctx.state, ctx.weak);
    }
}

pub fn start_ai_studio_voice_dictation(ctx: &RecordingStopContext<'_>) {
    let setup = match ctx.state.lock() {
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
                s.config.language == Language::En,
            )
        }
        Err(_) => return,
    };
    let (blobs_dir, mic_name, auto_duck, haptics, pocket_guard, en) = setup;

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
        s.clipboard_dictation_mode = false;
        s.append_recording = false;
        s.recording_started_at = Some(Instant::now());
        s.ai_panel.voice_recording = true;
        s.ai_panel.status_text = if en {
            "Dictating into AI Studio… click Stop to transcribe".into()
        } else {
            "Идёт диктовка в ИИ-Студию… нажмите «Стоп»".into()
        };
    }
    refresh(ctx.state, ctx.weak);
}

pub fn finish_ai_studio_voice_dictation(ctx: &RecordingStopContext<'_>, cancel: bool) {
    let pcm = ctx.capture.borrow_mut().stop();
    ctx.ducker.borrow_mut().restore();
    voicenote_platform::android::set_android_pocket_guard(false);
    voicenote_platform::android::set_native_recording_active(false);
    let maybe_rec = ctx.recorder.borrow_mut().take();

    let (blobs_dir, models_dir, policy, gemini_cfg, local_llm_cfg, local_llm_key, api_key, haptics, en) =
        match ctx.state.lock() {
            Ok(mut s) => {
                s.is_recording = false;
                s.recording_started_at = None;
                s.ai_panel.voice_recording = false;
                if let Some(w) = ctx.weak.upgrade() {
                    let k = w.get_gemini_api_key().trim().to_string();
                    if !k.is_empty() { s.gemini_api_key = k; }
                }
                (
                    s.platform.paths().blobs_dir.clone(),
                    s.platform.paths().models_dir.clone(),
                    s.config.audio.clone(),
                    s.config.gemini.clone(),
                    s.config.local_llm.clone(),
                    s.local_llm_api_key.clone(),
                    s.gemini_api_key.clone(),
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
            s.ai_panel.status_text.clear();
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
        RecordingEvaluation::DiscardAccidentalPress | RecordingEvaluation::DiscardSilentRecording => {
            if let Ok(mut s) = ctx.state.lock() {
                s.ai_panel.status_text = if en { "Silence ignored".into() } else { "Запись слишком тихая или короткая".into() };
            }
            refresh(ctx.state, ctx.weak);
        }
        _ => {
            if let Ok(mut s) = ctx.state.lock() {
                s.ai_panel.status_text = if en { "Transcribing voice prompt…".into() } else { "Распознавание голосового запроса…".into() };
            }
            refresh(ctx.state, ctx.weak);

            let req = SttRequest {
                audio_bytes: finalized.wav_bytes,
                mime_type: "audio/wav".into(),
                mode: gemini_cfg.active_preset.clone(),
                custom_dictionary: gemini_cfg.custom_dictionary.clone(),
                include_timestamps: false,
            };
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
                            let text = routed.smart_text.trim().to_string();
                            if !text.is_empty() {
                                if let Some(ui) = weak_ui.upgrade() {
                                    let g = ui.global::<AiPanelState>();
                                    let cur = g.get_prompt_input().to_string();
                                    let merged = if cur.trim().is_empty() {
                                        text
                                    } else {
                                        format!("{} {text}", cur.trim_end())
                                    };
                                    g.set_prompt_input(merged.into());
                                }
                                s.ai_panel.status_text = format!("Голос распознан ({})", routed.engine_label);
                            } else {
                                s.ai_panel.status_text = "Пустая расшифровка".into();
                            }
                        }
                        Err(err) => {
                            s.ai_panel.error_text = format!("Ошибка распознавания голоса: {err}");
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
