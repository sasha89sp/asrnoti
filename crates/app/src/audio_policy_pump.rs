use crate::audio_controller::{
    finish_active_recording, RecordingStopContext, RecordingStopReason,
};
use crate::state::AppState;
use crate::sync_workers::spawn_vnbak_webdav_upload;
use crate::vault_controller::trigger_webdav_sync;
use slint::Weak;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use voicenote_infra::{
    create_vnbak_backup, AudioCaptureController, StreamingRecorder,
};
use voicenote_platform::WindowsAutoDucker;
use voicenote_ui::MainWindow;

pub struct PolicyPumpTracker {
    pub last_auto_sync: Instant,
    pub last_auto_backup: Instant,
    pub last_chunk_flush: Instant,
    pub silence_started_at: Option<Instant>,
}

impl PolicyPumpTracker {
    pub fn new() -> Self {
        let now = Instant::now();
        Self {
            last_auto_sync: now,
            last_auto_backup: now,
            last_chunk_flush: now,
            silence_started_at: None,
        }
    }
}

/// Runs periodic audio chunk disk flushing, auto-stop on silence/max-duration,
/// smart event-driven WebDAV sync triggers, and scheduled `.vnbak` backups.
#[allow(clippy::too_many_arguments)]
pub fn pump_policies_and_triggers(
    tick: u32,
    live_rms: f32,
    window: &MainWindow,
    state: &Arc<Mutex<AppState>>,
    weak: &Weak<MainWindow>,
    capture: &Rc<RefCell<AudioCaptureController>>,
    recorder: &Rc<RefCell<Option<StreamingRecorder>>>,
    ducker: &Rc<RefCell<WindowsAutoDucker>>,
    tracker: &mut PolicyPumpTracker,
) {
    // 1. Active recording chunk flush (~every 2s) + silence/max-duration monitor
    let stop_reason: Option<RecordingStopReason> = if let Ok(s) = state.lock() {
        if let Some(rec_start) = s.recording_started_at {
            if s.config.audio.stream_chunks_to_disk
                && tracker.last_chunk_flush.elapsed().as_secs() >= 2
            {
                tracker.last_chunk_flush = Instant::now();
                let pcm_chunk = capture.borrow().drain_captured_pcm();
                if !pcm_chunk.is_empty() {
                    if let Some(stream_rec) = recorder.borrow_mut().as_mut() {
                        let _ = stream_rec.push_pcm16_chunk(&pcm_chunk);
                    }
                }
            }

            let elapsed = rec_start.elapsed();
            let max_secs = u64::from(s.config.audio.max_duration_minutes) * 60;
            if max_secs > 0 && elapsed.as_secs() >= max_secs {
                Some(RecordingStopReason::MaxDuration)
            } else if s.config.audio.auto_stop_silence && elapsed.as_millis() >= 1500 {
                if live_rms < 0.008 {
                    let started = tracker.silence_started_at.get_or_insert_with(Instant::now);
                    if started.elapsed().as_millis() >= u128::from(s.config.audio.silence_timeout_ms)
                    {
                        Some(RecordingStopReason::SilenceTimeout)
                    } else {
                        None
                    }
                } else {
                    tracker.silence_started_at = None;
                    None
                }
            } else {
                tracker.silence_started_at = None;
                None
            }
        } else {
            tracker.silence_started_at = None;
            None
        }
    } else {
        None
    };

    if let Some(reason) = stop_reason {
        tracker.silence_started_at = None;
        let (clip_mode, table_voice_mode, ai_voice_mode) = state
            .lock()
            .map(|s| (s.clipboard_dictation_mode, s.tables.voice_target_cell.is_some(), s.ai_panel.voice_recording))
            .unwrap_or((false, false, false));
        let ctx = RecordingStopContext {
            state,
            weak,
            capture,
            recorder,
            ducker,
        };
        if ai_voice_mode {
            crate::ai_studio_voice::finish_ai_studio_voice_dictation(&ctx, false);
        } else if table_voice_mode {
            crate::table_voice_controller::finish_table_cell_dictation(&ctx, false);
        } else if clip_mode {
            crate::dictation_controller::finish_clipboard_dictation(&ctx, false);
        } else {
            finish_active_recording(&ctx, reason);
        }
    }

    // 2. Live CPU%, RAM & error counter updates (~1.5s) only while Diagnostics tab is open
    if tick % 25 == 0 && window.get_in_settings() && window.get_settings_tab() == "diag" {
        if let Ok(mut s) = state.lock() {
            s.refresh_diagnostics();
            let unit = if s.config.language == voicenote_core::Language::En {
                "MB"
            } else {
                "МБ"
            };
            window.set_diag_ram_label(format!("{:.1} {unit}", s.diagnostics.ram_mb).into());
            window.set_diag_cpu_label(format!("{:.1}%", s.diagnostics.cpu_pct).into());
            window.set_diag_error_count(s.diagnostics.error_count as i32);
            crate::bottleneck_monitor::project_diagnostics_state(&s, window);
        }
    }

    // 3. Smart WebDAV auto-sync (startup once unlocked + 12s after note mutations + 60s error backoff + periodic interval)
    let should_auto_sync = if let Ok(mut s) = state.lock() {
        let ready = s.config.webdav.auto_sync_triggers
            && !s.sync_in_flight
            && !s.config.webdav.endpoint_url.trim().is_empty()
            && !s.config.webdav.username.trim().is_empty()
            && !s.webdav_password.trim().is_empty()
            && (!s.vault_manager.is_initialized() || s.vault_manager.is_unlocked());
        if !ready {
            false
        } else {
            let startup_due = s.startup_sync_pending && s.started_at.elapsed().as_secs() >= 3;
            let debounced_due = s
                .last_note_mutation_at
                .map(|t| t.elapsed().as_secs() >= 12)
                .unwrap_or(false);
            let retry_due = s
                .last_sync_error_at
                .map(|t| t.elapsed().as_secs() >= 60)
                .unwrap_or(false);
            let interval_secs = u64::from(s.config.webdav.interval_minutes.max(1)) * 60;
            let periodic_due = tracker.last_auto_sync.elapsed().as_secs() >= interval_secs;

            if startup_due || debounced_due || retry_due || periodic_due {
                s.startup_sync_pending = false;
                s.last_note_mutation_at = None;
                s.last_sync_error_at = None;
                tracker.last_auto_sync = Instant::now();
                true
            } else {
                false
            }
        }
    } else {
        false
    };
    if should_auto_sync {
        trigger_webdav_sync(state, weak);
    }

    // 4. Scheduled .vnbak backup + optional WebDAV upload
    if tick % 40 == 0 {
        let backup_upload = if let Ok(mut s) = state.lock() {
            let hrs = u64::from(s.config.webdav.backup_interval_hours);
            if hrs > 0 && tracker.last_auto_backup.elapsed().as_secs() >= hrs * 3600 {
                tracker.last_auto_backup = Instant::now();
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
                            && !s.webdav_password.is_empty()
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
            spawn_vnbak_webdav_upload(dir, fname, cfg, pass, proxy, state.clone(), weak.clone());
        }
    }

    // 5. Background auto-retry for queued / offline-draft voice notes
    crate::stt_queue_worker::pump_stt_retry_queue(tick, state, weak);
}
