use crate::audio_controller::RecordingStopContext;
use crate::controller::refresh;
use crate::presenter::project_to_ui;
use crate::state::AppState;
use chrono::Utc;
use slint::ComponentHandle;
use std::time::Instant;
use voicenote_core::{format_cell_ref, Language, RecordingEvaluation};
use voicenote_infra::{route_transcription_with_local_llm, StreamingRecorder, SttRequest};

pub fn toggle_table_cell_dictation(ctx: &RecordingStopContext<'_>) {
    let (rec_on, clip_on, table_on) = ctx
        .state
        .lock()
        .map(|s| (s.is_recording, s.clipboard_dictation_mode, s.tables.voice_target_cell.is_some()))
        .unwrap_or((false, false, false));
    if !rec_on {
        start_table_cell_dictation(ctx);
    } else if table_on {
        finish_table_cell_dictation(ctx, false);
    } else if clip_on {
        if let Ok(mut s) = ctx.state.lock() {
            s.set_toast("Сначала остановите диктовку в буфер обмена", None);
        }
        refresh(ctx.state, ctx.weak);
    } else {
        if let Ok(mut s) = ctx.state.lock() {
            s.set_toast("Сначала остановите текущую запись заметки", None);
        }
        refresh(ctx.state, ctx.weak);
    }
}

pub fn start_table_cell_dictation(ctx: &RecordingStopContext<'_>) {
    let setup = match ctx.state.lock() {
        Ok(s) => {
            if s.is_recording {
                return;
            }
            let wb_id = s.tables.active_workbook_id.clone();
            let sheet_id = s.tables.active_sheet_id.clone();
            let sheets = s.store.list_sheets(Some(&wb_id));
            let Some(sheet) = sheets.iter().find(|sh| sh.id == sheet_id) else {
                drop(s);
                if let Ok(mut st) = ctx.state.lock() {
                    st.set_toast("Нет активного листа для голосовой диктовки", None);
                }
                refresh(ctx.state, ctx.weak);
                return;
            };
            let (mut row, mut col) = (s.tables.active_row, s.tables.active_col);
            if let Some(m) = sheet.merges.iter().find(|m| m.contains(row, col)) {
                (row, col) = (m.r1, m.c1);
            }
            (
                wb_id,
                sheet_id,
                row,
                col,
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
    let (wb_id, sheet_id, row, col, blobs_dir, mic_name, auto_duck, haptics, pocket_guard, en) = setup;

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

    let cell_ref = format_cell_ref(row, col);
    if let Ok(mut s) = ctx.state.lock() {
        s.is_recording = true;
        s.clipboard_dictation_mode = false;
        s.append_recording = false;
        s.recording_started_at = Some(Instant::now());
        s.tables.voice_target_cell = Some((wb_id, sheet_id, row, col));
        s.push_log(format!("Запущена голосовая диктовка в ячейку {cell_ref}"));
        let msg = if en {
            format!("Dictating into cell {cell_ref}… Click again to stop")
        } else {
            format!("Диктовка в ячейку {cell_ref}… Нажмите ещё раз для остановки")
        };
        s.set_toast(msg, None);
        crate::table_window_controller::sync_detached_if_open(&s);
    }
    refresh(ctx.state, ctx.weak);
}

pub fn finish_table_cell_dictation(ctx: &RecordingStopContext<'_>, cancel: bool) {
    let pcm = ctx.capture.borrow_mut().stop();
    ctx.ducker.borrow_mut().restore();
    voicenote_platform::android::set_android_pocket_guard(false);
    voicenote_platform::android::set_native_recording_active(false);
    let maybe_rec = ctx.recorder.borrow_mut().take();

    let (target, blobs_dir, models_dir, policy, gemini_cfg, local_llm_cfg, local_llm_key, api_key, haptics, en) =
        match ctx.state.lock() {
            Ok(mut s) => {
                s.is_recording = false;
                s.recording_started_at = None;
                let target = s.tables.voice_target_cell.take();
                if let Some(w) = ctx.weak.upgrade() {
                    let k = w.get_gemini_api_key().trim().to_string();
                    if !k.is_empty() { s.gemini_api_key = k; }
                    let m = w.get_gemini_model().trim().to_string();
                    if !m.is_empty() { s.config.gemini.stt_model = m; }
                    s.config.gemini.proxy_url = w.get_proxy_url().trim().to_string();
                    s.config.gemini.custom_base_url = w.get_custom_base_url().trim().to_string();
                    s.config.gemini.custom_dictionary = w.get_custom_dictionary().to_string();
                    s.config.gemini.compress_audio = w.get_compress_audio();
                }
                crate::table_window_controller::sync_detached_if_open(&s);
                (
                    target,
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
    let Some((wb_id, sheet_id, row, col)) = target else {
        stream_rec.cancel();
        refresh(ctx.state, ctx.weak);
        return;
    };

    if cancel {
        stream_rec.cancel();
        if let Ok(mut s) = ctx.state.lock() {
            s.set_toast(if en { "Cell dictation cancelled" } else { "Диктовка в ячейку отменена" }, None);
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

    let cell_ref = format_cell_ref(row, col);
    match finalized.evaluation {
        RecordingEvaluation::DiscardAccidentalPress => {
            if let Ok(mut s) = ctx.state.lock() {
                s.set_toast(if en { "Accidental press ignored (< 0.8s)" } else { "Отброшено случайное нажатие (< 0.8 сек)" }, None);
            }
            refresh(ctx.state, ctx.weak);
        }
        RecordingEvaluation::DiscardSilentRecording => {
            if let Ok(mut s) = ctx.state.lock() {
                s.set_toast(if en { "Silence recorded — cell unchanged" } else { "Записана только тишина — ячейка не изменена" }, None);
            }
            refresh(ctx.state, ctx.weak);
        }
        _ => {
            if let Ok(mut s) = ctx.state.lock() {
                let msg = if en {
                    format!("Transcribing into cell {cell_ref}…")
                } else {
                    format!("Распознавание голоса в ячейку {cell_ref}…")
                };
                s.set_toast(msg, None);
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
                    apply_transcribed_cell(&mut s, &wb_id, &sheet_id, row, col, outcome, en);
                    crate::table_window_controller::sync_detached_if_open(&s);
                    if let Some(ui) = weak_ui.upgrade() {
                        project_to_ui(&s, &ui);
                    }
                });
            });
        }
    }
}

fn apply_transcribed_cell(
    s: &mut AppState,
    wb_id: &str,
    sheet_id: &str,
    row: u32,
    col: u16,
    outcome: Result<voicenote_infra::RoutedTranscript, voicenote_infra::SttError>,
    en: bool,
) {
    let cell_ref = format_cell_ref(row, col);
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
                s.set_toast(if en { "Empty transcript" } else { "Пустая расшифровка" }, None);
                return;
            }
            let wbs = s.store.list_workbooks();
            let (wb_title, wb_trashed) = wbs
                .iter()
                .find(|w| w.id == wb_id)
                .map(|w| (w.title.clone(), w.deleted_at.is_some()))
                .unwrap_or_else(|| ("Таблица".into(), false));
            let Some(mut sheet) = s
                .store
                .list_sheets(Some(wb_id))
                .into_iter()
                .find(|sh| sh.id == sheet_id)
            else {
                s.set_toast(format!("Лист для ячейки {cell_ref} не найден"), None);
                return;
            };
            let before_sh = sheet.clone();
            crate::history_sync::push_sheet_local_snapshot(s, &before_sh);
            let mut cell = sheet.get_cell(row, col).cloned().unwrap_or_default();
            let existing = cell.raw.trim();
            let appended = !existing.is_empty() && !existing.starts_with('=');
            cell.raw = if appended {
                format!("{} {text}", cell.raw.trim_end())
            } else {
                text
            };
            cell.cached_value = None;
            cell.cached_num = None;
            cell.is_cached_excel_formula = false;
            let new_raw = cell.raw.clone();
            sheet.set_cell(row, col, cell);
            sheet.rev = sheet.rev.saturating_add(1);
            sheet.updated_at = Utc::now().to_rfc3339();
            let after_sh = sheet.clone();
            let _ = s.store.upsert_sheet(sheet, &wb_title, wb_trashed);
            crate::history_sync::record_tables_action(
                s,
                format!("Диктовка в {cell_ref} ({})", after_sh.name),
                vec![],
                vec![],
                vec![],
                vec![before_sh],
                vec![after_sh],
                vec![],
                None,
            );
            s.mark_note_mutated();
            if s.tables.active_workbook_id == wb_id
                && s.tables.active_sheet_id == sheet_id
                && s.tables.active_row == row
                && s.tables.active_col == col
            {
                s.tables.formula_draft = new_raw;
            }
            let root = s.platform.paths().data_root.clone();
            s.tables.record_position(&root);
            let verb = match (en, appended) {
                (true, true) => "Appended to",
                (true, false) => "Dictated into",
                (false, true) => "Дописано в",
                (false, false) => "Записано в",
            };
            s.push_log(format!("{verb} {cell_ref} ({})", routed.engine_label));
            s.set_toast(format!("{verb} {cell_ref} · {}", routed.engine_label), None);
        }
        Err(err) => {
            let msg = format!("Ошибка диктовки в ячейку {cell_ref}: {err}");
            s.record_error(msg.clone());
            s.set_toast(msg, None);
        }
    }
}
