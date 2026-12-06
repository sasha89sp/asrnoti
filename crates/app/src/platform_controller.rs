use crate::appearance_controller::capture_and_save_window_geometry;
use crate::controller::refresh;
use crate::presenter::project_to_ui;
use crate::state::AppState;
use crate::sync_workers::spawn_vnbak_webdav_upload;
use crate::vault_controller::trigger_webdav_sync;
use crate::workers::spawn_audio_transcription;
use chrono::Local;
use slint::{ComponentHandle, Timer, TimerMode, Weak};
use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use voicenote_core::{Note, SttStatus};
use voicenote_infra::{create_vnbak_backup, import_jex_archive, AudioCaptureController, SttRequest};
use voicenote_platform::{
    build_sanitized_diagnostic_report, clear_crash_log, copy_text_to_clipboard,
    drain_platform_events, paste_into_window, push_platform_event, PlatformEvent,
};
use voicenote_ui::MainWindow;

const MAX_INCOMING_AUDIO_BYTES: u64 = 50 * 1024 * 1024;

/// Binds diagnostics tab actions (live RAM/uptime refresh, sanitized report export, crash.log clear).
pub fn bind_diagnostics_and_platform(ui: &MainWindow, state: &Arc<Mutex<AppState>>) {
    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_refresh_diagnostics(move || {
        if let Ok(mut s) = st.lock() {
            s.refresh_diagnostics();
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_copy_diagnostic_report(move || {
        if let Ok(mut s) = st.lock() {
            s.refresh_diagnostics();
            let report = build_sanitized_diagnostic_report(
                env!("CARGO_PKG_VERSION"),
                &s.diagnostics,
                s.sync_rev,
                s.vault_manager.is_initialized(),
                s.config.webdav.e2ee_enabled,
                &s.event_log,
                &s.crash_log_tail,
            );
            let report_path = s.platform.paths().data_root.join("diagnostics_report.txt");
            let _ = fs::write(&report_path, &report);
            let _ = copy_text_to_clipboard(&report);
            s.push_log("Безопасный диагностический отчёт скопирован (секреты удалены)");
            s.set_toast(
                "Безопасный отчёт скопирован в буфер и сохранён в UserData/diagnostics_report.txt",
                None,
            );
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_clear_crash_log(move || {
        if let Ok(mut s) = st.lock() {
            let path = s.platform.paths().crash_log_path.clone();
            match clear_crash_log(&path) {
                Ok(()) => {
                    s.refresh_diagnostics();
                    s.push_log("Файл crash.log очищен");
                    s.set_toast("crash.log очищен", None);
                }
                Err(err) => s.set_toast(format!("Не удалось очистить crash.log: {err}"), None),
            }
        }
        refresh(&st, &weak);
    });
}

/// Parses CLI arguments (e.g. Drag & Drop audio or `.jex` onto `voicenote.exe` or `--minimized`).
pub fn enqueue_cli_file_args() -> bool {
    let mut start_minimized = false;
    for arg in std::env::args().skip(1) {
        if arg == "--minimized" {
            start_minimized = true;
            continue;
        }
        let path = PathBuf::from(&arg);
        if !path.is_file() {
            continue;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_lowercase();
        match ext.as_str() {
            "wav" | "ogg" | "mp3" | "m4a" | "flac" | "audio" => {
                push_platform_event(PlatformEvent::IncomingAudioFile(path));
            }
            "jex" => {
                push_platform_event(PlatformEvent::IncomingJexFile(path));
            }
            _ => {}
        }
    }
    start_minimized
}

/// Starts a lightweight 60ms Slint Timer driving smooth EMA audio level metering,
/// per-second `rec_timer` updates, automatic toast dismissal, and (every 240ms)
/// OS events (Windows Hotkeys/Tray/Drop, Android JNI) and periodic WebDAV sync.
pub fn start_platform_event_pump(
    ui: &MainWindow,
    state: Arc<Mutex<AppState>>,
    capture: Rc<RefCell<AudioCaptureController>>,
) -> Timer {
    let timer = Timer::default();
    let weak = ui.as_weak();
    let last_auto_sync = Arc::new(Mutex::new(Instant::now()));
    let last_auto_backup = Arc::new(Mutex::new(Instant::now()));
    let smoothed_level = RefCell::new(0.0_f32);
    let last_rec_sec = RefCell::new(None::<u64>);
    let tick_counter = RefCell::new(0_u32);

    timer.start(TimerMode::Repeated, Duration::from_millis(60), move || {
        let Some(window) = weak.upgrade() else {
            return;
        };

        let tick = {
            let mut c = tick_counter.borrow_mut();
            *c = c.wrapping_add(1);
            *c
        };

        // 1. Smooth live recording timer, real RMS mic level (EMA), mic test bar, playback & toast expiry.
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
                let test_lvl = (live_rms * 4.0).clamp(0.05, 1.0);
                window.set_mic_test_level(test_lvl);
            } else if window.get_mic_test_level() > 0.0 {
                window.set_mic_test_level(0.0);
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

            // Auto-expire toast notifications so they never stay stuck on screen.
            if let Some(deadline) = s.toast_expires_at {
                if Instant::now() >= deadline {
                    s.toast_message.clear();
                    s.pending_undo = None;
                    s.toast_expires_at = None;
                    window.set_toast_message("".into());
                    window.set_toast_undoable(false);
                }
            }
        }

        // Run OS event queue drain & WebDAV auto-sync check every ~240ms.
        if tick % 4 != 0 {
            return;
        }

        // 2. Drain OS events (Windows Hotkeys/Tray/Drop + Android JNI).
        let events = drain_platform_events();
        for ev in events {
            handle_platform_event(ev, &window, &state, &weak);
        }

        // 2b. Live CPU%, RAM & error counter updates (every ~1.5s) only while Diagnostics tab is open.
        if tick % 25 == 0 && window.get_in_settings() && window.get_settings_tab() == "diag" {
            if let Ok(mut s) = state.lock() {
                s.refresh_diagnostics();
                let unit = if s.config.language == voicenote_core::Language::En { "MB" } else { "МБ" };
                window.set_diag_ram_label(format!("{:.1} {unit}", s.diagnostics.ram_mb).into());
                window.set_diag_cpu_label(format!("{:.1}%", s.diagnostics.cpu_pct).into());
                window.set_diag_error_count(s.diagnostics.error_count as i32);
            }
        }

        // 3. Periodic WebDAV auto-sync trigger when configured and unlocked.
        let should_auto_sync = if let (Ok(s), Ok(mut last)) = (state.lock(), last_auto_sync.lock())
        {
            let interval_secs = u64::from(s.config.webdav.interval_minutes.max(1)) * 60;
            let configured = s.config.webdav.auto_sync_triggers
                && !s.config.webdav.endpoint_url.trim().is_empty()
                && !s.config.webdav.username.trim().is_empty()
                && !s.webdav_password.trim().is_empty()
                && (!s.vault_manager.is_initialized() || s.vault_manager.is_unlocked());
            if configured && last.elapsed().as_secs() >= interval_secs {
                *last = Instant::now();
                true
            } else {
                false
            }
        } else {
            false
        };
        if should_auto_sync {
            trigger_webdav_sync(&state, &weak);
        }

        // 4. Scheduled .vnbak backup + optional WebDAV upload.
        if tick % 40 == 0 {
            let backup_upload =
                if let (Ok(mut s), Ok(mut last_b)) = (state.lock(), last_auto_backup.lock()) {
                    let hrs = u64::from(s.config.webdav.backup_interval_hours);
                    if hrs > 0 && last_b.elapsed().as_secs() >= hrs * 3600 {
                        *last_b = Instant::now();
                        let paths = s.platform.paths().clone();
                        let keep = usize::from(s.config.webdav.backup_retention_count);
                        match create_vnbak_backup(
                            s.store.as_ref(),
                            &paths.backups_dir,
                            &paths.config_path,
                            s.vault_manager.meta_path(),
                            s.vault_manager.vault(),
                            keep,
                        ) {
                            Ok(m) => {
                                s.push_log(format!("Автобэкап по расписанию: {}", m.file_name));
                                if s.config.webdav.backup_auto_upload
                                    && !s.config.webdav.endpoint_url.trim().is_empty()
                                    && !s.config.webdav.username.trim().is_empty()
                                    && !s.webdav_password.trim().is_empty()
                                {
                                    Some((
                                        paths.backups_dir,
                                        m.file_name,
                                        s.config.webdav.clone(),
                                        s.webdav_password.clone(),
                                        s.config.gemini.proxy_url.clone(),
                                    ))
                                } else {
                                    None
                                }
                            }
                            Err(err) => {
                                s.record_error(format!("Автобэкап не удался: {err}"));
                                None
                            }
                        }
                    } else {
                        None
                    }
                } else {
                    None
                };
            if let Some((dir, fname, cfg, pass, proxy)) = backup_upload {
                spawn_vnbak_webdav_upload(
                    dir, fname, cfg, pass, proxy, state.clone(), weak.clone(),
                );
            }
        }
    });
    timer
}

fn handle_platform_event(
    ev: PlatformEvent,
    window: &MainWindow,
    state: &Arc<Mutex<AppState>>,
    weak: &Weak<MainWindow>,
) {
    match ev {
        PlatformEvent::ToggleRecording => {
            window.invoke_toggle_record();
        }
        PlatformEvent::StartRecording => {
            let is_rec = state.lock().map(|s| s.is_recording).unwrap_or(false);
            if !is_rec {
                window.invoke_toggle_record();
            }
        }
        PlatformEvent::StopRecording | PlatformEvent::CancelRecording => {
            let is_rec = state.lock().map(|s| s.is_recording).unwrap_or(false);
            if is_rec {
                window.invoke_toggle_record();
            }
        }
        PlatformEvent::FocusMainWindow => {
            let _ = window.show();
            window.set_in_settings(false);
        }
        PlatformEvent::RepasteLastTranscript => {
            if let Ok(mut s) = state.lock() {
                if s.last_transcript.trim().is_empty() {
                    s.set_toast("Нет последней диктовки для повторной вставки", None);
                } else {
                    let hwnd = s.last_foreground_hwnd;
                    let text = s.last_transcript.clone();
                    match paste_into_window(hwnd, &text) {
                        Ok(()) => s.set_toast("Повторная вставка выполнена (Ctrl+Alt+V)", None),
                        Err(err) => s.set_toast(err, None),
                    }
                }
                project_to_ui(&s, window);
            }
        }
        PlatformEvent::TriggerSync => {
            trigger_webdav_sync(state, weak);
        }
        PlatformEvent::RequestExit => {
            if let Ok(mut s) = state.lock() {
                capture_and_save_window_geometry(window, &mut s);
            }
            let _ = slint::quit_event_loop();
        }
        PlatformEvent::ShareInText(text) => {
            if let Ok(mut s) = state.lock() {
                let mut note = Note::new_text(
                    s.default_folder_id(),
                    format!("Поделились ({})", Local::now().format("%H:%M")),
                    false,
                );
                note.body_smart = text;
                let id = note.id.clone();
                let _ = s.store.upsert_note(note);
                s.selected_note_id = Some(id);
                s.push_log("Принят текст через Share-in");
                s.set_toast("Текст сохранён в заметку", None);
                project_to_ui(&s, window);
            }
        }
        PlatformEvent::IncomingAudioFile(path) => {
            handle_incoming_audio_file(path, state, weak);
        }
        PlatformEvent::IncomingJexFile(path) => {
            if let Ok(mut s) = state.lock() {
                let strategy = s.config.joplin_import_strategy;
                let blobs = s.platform.paths().blobs_dir.clone();
                let vault = s.vault_manager.vault_arc();
                match import_jex_archive(s.store.as_mut(), &blobs, &path, strategy, vault.as_deref())
                {
                    Ok(rep) => {
                        let msg = format!(
                            "Drag & Drop .jex: +{} заметок, +{} вложений",
                            rep.inserted, rep.resources_imported
                        );
                        s.joplin_report_text = msg.clone();
                        s.push_log(msg.clone());
                        s.set_toast(msg, None);
                    }
                    Err(err) => s.set_toast(format!("Ошибка .jex: {err}"), None),
                }
                project_to_ui(&s, window);
            }
        }
        PlatformEvent::ProximityChanged(near) => {
            if let Ok(mut s) = state.lock() {
                if s.is_recording {
                    s.push_log(if near {
                        "Датчик приближения: телефон в кармане (защита экрана)"
                    } else {
                        "Датчик приближения: экран открыт"
                    });
                }
            }
        }
        PlatformEvent::AndroidPermissionsUpdated(perm) => {
            if let Ok(mut s) = state.lock() {
                s.android_permissions = perm;
                project_to_ui(&s, window);
                if s.platform.is_mobile() && !perm.record_audio_granted {
                    window.set_permissions_modal_open(true);
                }
            }
        }
    }
}

fn handle_incoming_audio_file(
    path: PathBuf,
    state: &Arc<Mutex<AppState>>,
    weak: &Weak<MainWindow>,
) {
    let Ok(meta) = fs::metadata(&path) else {
        return;
    };
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_INCOMING_AUDIO_BYTES {
        return;
    }
    let Ok(bytes) = fs::read(&path) else {
        return;
    };
    let mime = match path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase()
        .as_str()
    {
        "ogg" => "audio/ogg",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "flac" => "audio/flac",
        _ => "audio/wav",
    };

    let payload = if let Ok(mut s) = state.lock() {
        let fname = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("audio");
        let mut note = Note::new_text(s.default_folder_id(), format!("Аудио: {fname}"), false);
        note.stt_status = SttStatus::Processing;
        note.body_smart = "⏳ Распознавание импортированного аудиофайла…".into();
        let nid = note.id.clone();
        let _ = s.store.upsert_note(note);
        s.selected_note_id = Some(nid.clone());
        s.push_log(format!("Импортирован аудиофайл (Share-in / Drop): {fname}"));
        s.set_toast(format!("Распознавание {fname}…"), None);
        (
            s.gemini_api_key.clone(),
            s.config.gemini.clone(),
            s.config.audio.clone(),
            s.platform.paths().models_dir.clone(),
            nid,
        )
    } else {
        return;
    };
    refresh(state, weak);
    let req = SttRequest {
        audio_bytes: bytes,
        mime_type: mime.into(),
        mode: payload.1.active_preset.clone(),
        custom_dictionary: payload.1.custom_dictionary.clone(),
        include_timestamps: payload.1.include_timestamps,
    };
    spawn_audio_transcription(
        payload.0,
        payload.1,
        payload.2,
        payload.3,
        req,
        payload.4,
        false,
        state.clone(),
        weak.clone(),
    );
}
