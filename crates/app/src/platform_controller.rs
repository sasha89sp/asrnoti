use crate::appearance_controller::capture_and_save_window_geometry;
use crate::audio_controller::{finish_active_recording, RecordingStopContext, RecordingStopReason};
use crate::audio_policy_pump::{pump_policies_and_triggers, PolicyPumpTracker};
use crate::controller::refresh;
use crate::dictation_controller::{finish_clipboard_dictation, handle_clipboard_dictation_event};
use crate::presenter::project_to_ui;
use crate::state::AppState;
use crate::vault_controller::trigger_webdav_sync;
use crate::widget_controller::{
    capture_widget_geometry, handle_widget_platform_event, replay_pending_widget_actions,
    sync_desktop_widget, TasksWidgetHandle,
};
use crate::workers::spawn_audio_transcription;
use chrono::Local;
use slint::{ComponentHandle, Timer, TimerMode, Weak};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::{fs, time::{Duration, Instant}};
use voicenote_core::{Language, Note, PasteMode, SttStatus};
use voicenote_infra::{import_jex_archive, AudioCaptureController, StreamingRecorder, SttRequest};
use voicenote_platform::{
    build_sanitized_diagnostic_report, clear_crash_log, copy_text_to_clipboard,
    drain_platform_events, paste_into_window_with_options, push_platform_event, PlatformEvent,
    WindowsAutoDucker,
};
use voicenote_ui::MainWindow;

const MAX_INCOMING_AUDIO_BYTES: u64 = 50 * 1024 * 1024;

pub fn bind_diagnostics_and_platform(ui: &MainWindow, state: &Arc<Mutex<AppState>>) {
    let (st, weak) = (state.clone(), ui.as_weak());
    ui.on_refresh_diagnostics(move || {
        if let Ok(mut s) = st.lock() { s.refresh_diagnostics(); }
        refresh(&st, &weak);
    });

    let (st, weak) = (state.clone(), ui.as_weak());
    ui.on_copy_diagnostic_report(move || {
        if let Ok(mut s) = st.lock() {
            s.refresh_diagnostics();
            let report = build_sanitized_diagnostic_report(
                env!("CARGO_PKG_VERSION"), &s.diagnostics, s.sync_rev, s.vault_manager.is_initialized(),
                s.config.webdav.e2ee_enabled, &s.event_log, &s.crash_log_tail,
            );
            let _ = fs::write(s.platform.paths().data_root.join("diagnostics_report.txt"), &report);
            let _ = copy_text_to_clipboard(&report);
            s.push_log("Безопасный диагностический отчёт скопирован (секреты удалены)");
            s.set_toast("Безопасный отчёт скопирован в буфер и сохранён в UserData/diagnostics_report.txt", None);
        }
        refresh(&st, &weak);
    });

    let (st, weak) = (state.clone(), ui.as_weak());
    ui.on_clear_crash_log(move || {
        if let Ok(mut s) = st.lock() {
            let path = s.platform.paths().crash_log_path.clone();
            match clear_crash_log(&path) {
                Ok(()) => { s.refresh_diagnostics(); s.push_log("Файл crash.log очищен"); s.set_toast("crash.log очищен", None); }
                Err(err) => s.set_toast(format!("Не удалось очистить crash.log: {err}"), None),
            }
        }
        refresh(&st, &weak);
    });
}

pub fn enqueue_cli_file_args() -> bool {
    let mut start_minimized = false;
    let mut skip_next = false;
    for arg in std::env::args().skip(1) {
        if skip_next || arg.starts_with("--wait-exit-pid=") { skip_next = false; continue; }
        if arg == "--wait-exit-pid" { skip_next = true; continue; }
        if arg == "--minimized" { start_minimized = true; continue; }
        let path = PathBuf::from(&arg);
        if !path.is_file() { continue; }
        match path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase().as_str() {
            "wav" | "ogg" | "mp3" | "m4a" | "flac" | "audio" => push_platform_event(PlatformEvent::IncomingAudioFile(path)),
            "jex" => push_platform_event(PlatformEvent::IncomingJexFile(path)),
            _ => {}
        }
    }
    start_minimized
}

pub fn start_platform_event_pump(
    ui: &MainWindow,
    state: Arc<Mutex<AppState>>,
    capture: Rc<RefCell<AudioCaptureController>>,
    recorder: Rc<RefCell<Option<StreamingRecorder>>>,
    widget_handle: TasksWidgetHandle,
) -> Timer {
    let timer = Timer::default();
    let weak = ui.as_weak();
    let ducker = Rc::new(RefCell::new(WindowsAutoDucker::new()));
    let tracker = RefCell::new(PolicyPumpTracker::new());
    let smoothed_level = RefCell::new(0.0_f32);
    let last_rec_sec = RefCell::new(None::<u64>);
    let tick_counter = RefCell::new(0_u32);
    let last_widget_sig = RefCell::new((None::<Instant>, false, 0_u64, false, false));

    timer.start(TimerMode::Repeated, Duration::from_millis(60), move || {
        let Some(window) = weak.upgrade() else { return; };
        let tick = {
            let mut c = tick_counter.borrow_mut();
            *c = c.wrapping_add(1);
            *c
        };
        #[cfg(target_os = "android")]
        if tick == 1 {
            crate::android_boot::mark_android_boot_succeeded();
        }

        let live_rms = capture.borrow().current_level();
        if let Ok(mut s) = state.lock() {
            if let Some(rec_start) = s.recording_started_at {
                let elapsed = rec_start.elapsed();
                let secs = elapsed.as_secs();
                let mut prev_sec = last_rec_sec.borrow_mut();
                if *prev_sec != Some(secs) {
                    *prev_sec = Some(secs);
                    window.set_rec_timer(format!("{:02}:{:02}", secs / 60, secs % 60).into());
                }
                let target = if live_rms > 0.004 {
                    (live_rms * 3.8).clamp(0.14, 1.0)
                } else {
                    let phase = (elapsed.as_millis() as f32 / 260.0).sin().abs();
                    0.18 + 0.24 * phase
                };
                let mut sm = smoothed_level.borrow_mut();
                *sm = (*sm * 0.55) + (target * 0.45);
                window.set_audio_level(*sm);
            } else {
                let mut prev_sec = last_rec_sec.borrow_mut();
                if prev_sec.is_some() {
                    *prev_sec = None;
                    window.set_rec_timer("00:00".into());
                }
                let mut sm = smoothed_level.borrow_mut();
                if *sm > 0.0 {
                    *sm = 0.0;
                    window.set_audio_level(0.0);
                }
            }

            if s.mic_testing {
                let scaled = if live_rms < 0.0018 {
                    0.0
                } else {
                    (live_rms * 10.0).max(live_rms.sqrt() * 1.8).clamp(0.04, 1.0)
                };
                let pct = (scaled * 100.0).round() as i32;
                window.set_mic_test_level(scaled);
                window.set_mic_test_pct(pct);
                let en = s.config.language == voicenote_core::Language::En;
                let txt = if scaled >= 0.08 {
                    if en { "Signal detected" } else { "Сигнал есть" }
                } else if en {
                    "Quiet — speak into mic"
                } else {
                    "Тихо — скажите что-нибудь"
                };
                window.set_mic_test_status_text(txt.into());
            } else if window.get_mic_test_level() > 0.0 || window.get_mic_test_pct() > 0 {
                window.set_mic_test_level(0.0);
                window.set_mic_test_pct(0);
                let en = s.config.language == voicenote_core::Language::En;
                window.set_mic_test_status_text(
                    if en { "Click «Test level»" } else { "Нажмите «Проверка уровня»" }.into(),
                );
            }

            let playing = s.playback.is_playing();
            let progress = s.playback.progress_fraction();
            if s.is_audio_playing != playing {
                s.is_audio_playing = playing;
                window.set_is_audio_playing(playing);
            }
            if playing || window.get_audio_play_progress() > 0.0 {
                window.set_audio_play_progress(progress);
            }

            if let Some(dirty_at) = s.settings_dirty_at {
                if dirty_at.elapsed() >= Duration::from_millis(450) {
                    crate::settings_controller::save_config_from_ui_silent(&mut s, &window);
                    window.set_config_rev(s.config.config_rev as i32);
                }
            }

            if let Some(deadline) = s.toast_expires_at {
                if Instant::now() >= deadline {
                    s.toast_message.clear(); s.pending_undo = None; s.toast_expires_at = None;
                    window.set_toast_message("".into()); window.set_toast_undoable(false);
                }
            }
        }

        if tick % 4 != 0 {
            return;
        }

        for ev in drain_platform_events() {
            handle_platform_event(ev, &window, &state, &weak, &capture, &recorder, &ducker, &widget_handle);
        }

        let mut tr = tracker.borrow_mut();
        pump_policies_and_triggers(tick, live_rms, &window, &state, &weak, &capture, &recorder, &ducker, &mut tr);
        if let Ok(s) = state.lock() {
            let sig = (s.last_note_mutation_at, s.sync_in_flight, s.sync_rev, s.config.language == Language::En, s.is_recording);
            let mut prev = last_widget_sig.borrow_mut();
            if *prev != sig {
                *prev = sig;
                sync_desktop_widget(&s, &widget_handle);
            }
            window.set_tasks_widget_open(widget_handle.borrow().is_some());
        }
        if tick % 30 == 0 {
            crate::todo_scheduler::pump_todo_reminders(&state, &window);
            let idle_secs = state.lock().map(|s| s.config.local_llm.idle_unload_secs).unwrap_or(300);
            if voicenote_infra::tick_local_llm_idle_unload(idle_secs) {
                if let (Ok(mut s), Some(w)) = (state.lock(), weak.upgrade()) {
                    s.push_log("llama-server автоматически выгружен из ОЗУ по таймауту простоя");
                    project_to_ui(&s, &w);
                }
            }
        }
    });
    timer
}

#[allow(clippy::too_many_arguments)]
fn handle_platform_event(
    ev: PlatformEvent,
    window: &MainWindow,
    state: &Arc<Mutex<AppState>>,
    weak: &Weak<MainWindow>,
    capture: &Rc<RefCell<AudioCaptureController>>,
    recorder: &Rc<RefCell<Option<StreamingRecorder>>>,
    ducker: &Rc<RefCell<WindowsAutoDucker>>,
    widget_handle: &TasksWidgetHandle,
) {
    if handle_widget_platform_event(&ev, window, state, widget_handle) { return; }
    match ev {
        PlatformEvent::ToggleRecording => window.invoke_toggle_record(),
        PlatformEvent::StartRecording => {
            if !state.lock().map(|s| s.is_recording).unwrap_or(false) { window.invoke_toggle_record(); }
        }
        PlatformEvent::StopRecording => {
            if state.lock().map(|s| s.is_recording).unwrap_or(false) { window.invoke_toggle_record(); }
        }
        PlatformEvent::CancelRecording => {
            let (rec_on, clip_on) = state.lock().map(|s| (s.is_recording, s.clipboard_dictation_mode)).unwrap_or((false, false));
            if rec_on {
                let ctx = RecordingStopContext { state, weak, capture, recorder, ducker };
                if clip_on { finish_clipboard_dictation(&ctx, true); } else { finish_active_recording(&ctx, RecordingStopReason::Cancel); }
            }
        }
        PlatformEvent::StartClipboardDictation => {
            let ctx = RecordingStopContext { state, weak, capture, recorder, ducker };
            handle_clipboard_dictation_event(&ctx, window, true, false, false);
        }
        PlatformEvent::StopClipboardDictation => {
            let ctx = RecordingStopContext { state, weak, capture, recorder, ducker };
            handle_clipboard_dictation_event(&ctx, window, false, true, false);
        }
        PlatformEvent::ToggleClipboardDictation => {
            let ctx = RecordingStopContext { state, weak, capture, recorder, ducker };
            handle_clipboard_dictation_event(&ctx, window, false, false, true);
        }
        PlatformEvent::FocusMainWindow => {
            let cfg_snap = state.lock().ok().map(|mut s| {
                s.window_hidden = false;
                if replay_pending_widget_actions(&mut s) { project_to_ui(&s, window); }
                s.config.clone()
            });
            reveal_main_window(window, cfg_snap.as_ref());
        }
        PlatformEvent::FocusNote(note_id) => {
            let cfg_snap = state.lock().ok().map(|mut s| {
                s.window_hidden = false;
                replay_pending_widget_actions(&mut s);
                crate::editor_controller::select_note(&mut s, &note_id);
                project_to_ui(&s, window);
                s.config.clone()
            });
            reveal_main_window(window, cfg_snap.as_ref());
        }
        PlatformEvent::RepasteLastTranscript => {
            if let Ok(mut s) = state.lock() {
                if s.last_transcript.trim().is_empty() {
                    s.set_toast("Нет последней диктовки для повторной вставки", None);
                } else {
                    let hwnd = s.last_foreground_hwnd;
                    let text = s.last_transcript.clone();
                    let direct = matches!(s.config.windows.paste_mode, PasteMode::DirectInput);
                    let protect = s.config.windows.protect_clipboard;
                    match paste_into_window_with_options(hwnd, &text, direct, protect) {
                        Ok(()) => s.set_toast("Повторная вставка выполнена", None),
                        Err(err) => s.set_toast(err, None),
                    }
                }
                project_to_ui(&s, window);
            }
        }
        PlatformEvent::TriggerSync => trigger_webdav_sync(state, weak),
        PlatformEvent::RequestExit => {
            window.invoke_capture_editor_view();
            voicenote_infra::shutdown_local_llm_server();
            if let Ok(mut s) = state.lock() {
                s.persist_editor_memory();
                capture_widget_geometry(&mut s);
                capture_and_save_window_geometry(window, &mut s);
            }
            *widget_handle.borrow_mut() = None;
            let _ = slint::quit_event_loop();
        }
        PlatformEvent::ShareInText(text) => {
            if let Ok(mut s) = state.lock() {
                let mut note = Note::new_text(s.default_folder_id(), format!("Поделились ({})", Local::now().format("%H:%M")), false);
                note.body_smart = text;
                let id = note.id.clone();
                let snap = note.clone();
                let _ = s.store.upsert_note(note);
                crate::editor_controller::select_note(&mut s, &id);
                crate::action_history_controller::record_notes_action(&mut s, "Заметка (Share-in)", vec![], vec![snap], vec![id]);
                s.mark_note_mutated();
                s.push_log("Принят текст через Share-in");
                s.set_toast("Текст сохранён в заметку", None);
                project_to_ui(&s, window);
            }
        }
        PlatformEvent::IncomingAudioFile(path) => handle_incoming_audio_file(path, state, weak),
        PlatformEvent::IncomingJexFile(path) => {
            if let Ok(mut s) = state.lock() {
                let strategy = s.config.joplin_import_strategy;
                let blobs = s.platform.paths().blobs_dir.clone();
                let vault = s.vault_manager.vault_arc();
                let before_notes = s.store.list_notes();
                let before_nbs = s.store.list_notebooks();
                match import_jex_archive(s.store.as_mut(), &blobs, &path, strategy, vault.as_deref()) {
                    Ok(rep) => {
                        let msg = format!("Drag & Drop .jex: +{} заметок, +{} вложений", rep.inserted, rep.resources_imported);
                        crate::history_sync::record_bulk_import_diff(&mut s, "Импорт .jex (Drop)".into(), &before_notes, &before_nbs);
                        s.joplin_report_text = msg.clone();
                        s.mark_note_mutated();
                        s.push_log(msg.clone());
                        s.set_toast(msg, None);
                    }
                    Err(err) => s.set_toast(format!("Ошибка .jex: {err}"), None),
                }
                project_to_ui(&s, window);
            }
        }
        PlatformEvent::AttachDroppedFile(path) => {
            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
            let route = state.lock().ok().map(|s| {
                if s.active_scope == voicenote_core::ScopeFilter::AiStudio || s.ai_panel.open {
                    "ai"
                } else if s.active_scope == voicenote_core::ScopeFilter::Tables
                    && matches!(ext.as_str(), "xlsx" | "xls" | "ods" | "csv" | "tsv")
                {
                    "tables"
                } else {
                    "note"
                }
            });
            match route {
                Some("ai") => {
                    if let Ok(mut s) = state.lock() {
                        if s.ai_panel.attachments.len() >= 5 {
                            s.set_toast("В ИИ-Студии максимум 5 вложений за запрос", None);
                        } else if let Ok(bytes) = std::fs::read(&path) {
                            let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file").to_string();
                            let mime_type = match ext.as_str() {
                                "png" => "image/png",
                                "webp" => "image/webp",
                                "pdf" => "application/pdf",
                                "txt" | "md" | "csv" => "text/plain",
                                _ => "image/jpeg",
                            }
                            .to_string();
                            s.ai_panel.attachments.push(voicenote_infra::AiAttachmentInput {
                                file_name: file_name.clone(),
                                mime_type,
                                bytes,
                            });
                            s.set_toast(format!("Файл «{file_name}» добавлен в ИИ-Студию"), None);
                        }
                        project_to_ui(&s, window);
                    }
                }
                Some("tables") => {
                    crate::table_io_controller::import_table_from_path(state, weak, path);
                }
                _ => {
                    if let Ok(mut s) = state.lock() {
                        crate::note_actions::attach_file_to_selected(&mut s, &path);
                        project_to_ui(&s, window);
                    }
                }
            }
        }
        PlatformEvent::SystemAppearanceChanged => {
            if let Ok(s) = state.lock() { crate::appearance_controller::apply_theme_and_accent_to_ui(&s, window); }
        }
        PlatformEvent::BiometricUnlockApproved => {
            if let Ok(mut s) = state.lock() {
                let hex = s.vault_master_hex.clone();
                if !hex.is_empty() && s.vault_manager.unlock_with_raw_key_hex(&hex).is_ok() {
                    window.set_is_locked(false);
                    window.set_lock_error_message("".into());
                    s.push_log("Хранилище разблокировано биометрией Android");
                    s.set_toast("AsrQ разблокирован", None);
                    project_to_ui(&s, window);
                }
            }
        }
        PlatformEvent::AndroidSafExportResult(msg) => {
            if let Ok(mut s) = state.lock() { s.push_log(msg.clone()); s.set_toast(msg, None); project_to_ui(&s, window); }
        }
        PlatformEvent::ProximityChanged(near) => {
            if let Ok(mut s) = state.lock() {
                if s.is_recording && s.config.android.proximity_pocket_guard {
                    s.push_log(if near { "Датчик приближения: телефон в кармане" } else { "Датчик приближения: экран открыт" });
                }
            }
        }
        PlatformEvent::AndroidPermissionsUpdated(perm) => {
            if let Ok(mut s) = state.lock() {
                s.android_permissions = perm;
                project_to_ui(&s, window);
                if s.platform.is_mobile() && !perm.record_audio_granted { window.set_permissions_modal_open(true); }
            }
        }
        PlatformEvent::CompleteTask(note_id) => {
            if let Ok(mut s) = state.lock() {
                crate::todo_scheduler::complete_task_by_id(&mut s, &note_id);
                sync_desktop_widget(&s, widget_handle);
                project_to_ui(&s, window);
            }
        }
        PlatformEvent::SnoozeTask(note_id, mins) => {
            if let Ok(mut s) = state.lock() {
                crate::todo_scheduler::snooze_task_by_id(&mut s, &note_id, mins);
                sync_desktop_widget(&s, widget_handle);
                project_to_ui(&s, window);
            }
        }
        PlatformEvent::ToggleTasksWidget
        | PlatformEvent::StartVoiceTaskFromWidget
        | PlatformEvent::CreateQuickTask { .. } => {}
    }
}

fn reveal_main_window(window: &MainWindow, cfg: Option<&voicenote_core::AppConfig>) {
    let _ = window.show();
    if let Some(c) = cfg {
        crate::appearance_controller::restore_window_geometry(window, c);
    }
    voicenote_platform::focus_existing_voicenote_window();
    voicenote_platform::install_windows_drop_target();
    window.set_in_settings(false);
}

fn handle_incoming_audio_file(path: PathBuf, state: &Arc<Mutex<AppState>>, weak: &Weak<MainWindow>) {
    let Ok(meta) = fs::metadata(&path) else { return };
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_INCOMING_AUDIO_BYTES { return; }
    let Ok(bytes) = fs::read(&path) else { return };
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    let mime = match ext.as_str() {
        "ogg" => "audio/ogg", "mp3" => "audio/mpeg", "m4a" => "audio/mp4", "flac" => "audio/flac", _ => "audio/wav",
    };

    let Ok(mut s) = state.lock() else { return };
    let fname = path.file_name().and_then(|n| n.to_str()).unwrap_or("audio");
    let mut note = Note::new_text(s.default_folder_id(), format!("Аудио: {fname}"), false);
    note.stt_status = SttStatus::Processing;
    note.body_smart = "⏳ Распознавание импортированного аудиофайла…".into();
    let nid = note.id.clone();
    let snap = note.clone();
    let _ = s.store.upsert_note(note);
    crate::editor_controller::select_note(&mut s, &nid);
    crate::action_history_controller::record_notes_action(&mut s, format!("Импорт аудио: {fname}"), vec![], vec![snap], vec![nid.clone()]);
    s.mark_note_mutated();
    s.push_log(format!("Импортирован аудиофайл (Share-in / Drop): {fname}"));
    s.set_toast(format!("Распознавание {fname}…"), None);
    let (key, gem, aud, models_dir) = (
        s.gemini_api_key.clone(), s.config.gemini.clone(), s.config.audio.clone(), s.platform.paths().models_dir.clone(),
    );
    drop(s);

    refresh(state, weak);
    let req = SttRequest {
        audio_bytes: bytes, mime_type: mime.into(), mode: gem.active_preset.clone(),
        custom_dictionary: gem.custom_dictionary.clone(), include_timestamps: gem.include_timestamps,
    };
    spawn_audio_transcription(key, gem, aud, models_dir, req, nid, false, state.clone(), weak.clone());
}
