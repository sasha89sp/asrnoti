use crate::state::AppState;
use crate::workers::spawn_audio_transcription;
use slint::Weak;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use voicenote_core::{OfflineSttMode, SttStatus};
use voicenote_infra::{resolve_confined_path, SttRequest};
use voicenote_ui::MainWindow;

/// Periodically checks for notes waiting in the STT queue (`Queued` or `OfflineDraft`
/// when Gemini is configured) and automatically retries transcription in the background.
pub fn pump_stt_retry_queue(
    tick: u32,
    state: &Arc<Mutex<AppState>>,
    weak: &Weak<MainWindow>,
) {
    // Tick runs every ~60ms -> check every ~25s (420 ticks), never while actively recording.
    if tick == 0 || tick % 420 != 0 {
        return;
    }

    let job = {
        let Ok(mut s) = state.lock() else {
            return;
        };
        if s.is_recording || !s.stt_retry_in_flight.is_empty() {
            return;
        }
        if s.vault_manager.is_initialized() && !s.vault_manager.is_unlocked() {
            return;
        }

        let has_gemini = !s.gemini_api_key.trim().is_empty()
            && s.config.audio.offline_mode != OfflineSttMode::LocalEngine;
        let has_local = s.config.audio.offline_mode != OfflineSttMode::QueueOnly
            && s.model_manager
                .list_models()
                .iter()
                .any(|m| m.installed && m.runner_installed);
        if !has_gemini && !has_local {
            return;
        }

        let now = Instant::now();
        let candidate = s.store.list_notes().into_iter().find(|n| {
            if n.is_trashed {
                return false;
            }
            let Some(blob_id) = n.audio_blob_id.as_deref() else {
                return false;
            };
            if blob_id.is_empty() {
                return false;
            }
            let eligible_status = match n.stt_status {
                SttStatus::Queued => true,
                SttStatus::OfflineDraft => has_gemini,
                _ => false,
            };
            if !eligible_status {
                return false;
            }
            if let Some(last) = s.stt_last_retry_at.get(&n.id) {
                if now.duration_since(*last).as_secs() < 90 {
                    return false;
                }
            }
            true
        });

        let Some(mut note) = candidate else {
            return;
        };
        let Some(blob_id) = note.audio_blob_id.clone() else {
            return;
        };
        let Ok(blob_path) =
            resolve_confined_path(&s.platform.paths().blobs_dir, Path::new(&blob_id))
        else {
            return;
        };
        let Ok(raw_bytes) = std::fs::read(&blob_path) else {
            return;
        };
        let audio_bytes = if raw_bytes.len() >= 4 && &raw_bytes[0..4] == b"RIFF" {
            raw_bytes
        } else if let Some(vault) = s.vault_manager.vault() {
            match vault.decrypt_bytes(&raw_bytes) {
                Ok(b) => b,
                Err(_) => return,
            }
        } else {
            raw_bytes
        };

        let note_id = note.id.clone();
        note.stt_status = SttStatus::Processing;
        note.touch();
        let _ = s.store.upsert_note(note);

        s.stt_retry_in_flight.insert(note_id.clone());
        s.stt_last_retry_at.insert(note_id.clone(), now);
        s.push_log(format!(
            "Фоновая очередь STT: повторная расшифровка заметки {}",
            &note_id[..note_id.len().min(8)]
        ));

        let mime = if blob_id.ends_with(".ogg") {
            "audio/ogg"
        } else if blob_id.ends_with(".mp3") {
            "audio/mpeg"
        } else if blob_id.ends_with(".m4a") {
            "audio/mp4"
        } else {
            "audio/wav"
        };

        let request = SttRequest {
            audio_bytes,
            mime_type: mime.into(),
            mode: s.config.gemini.active_preset.clone(),
            custom_dictionary: s.config.gemini.custom_dictionary.clone(),
            include_timestamps: s.config.gemini.include_timestamps,
        };

        Some((
            s.gemini_api_key.clone(),
            s.config.gemini.clone(),
            s.config.audio.clone(),
            s.platform.paths().models_dir.clone(),
            request,
            note_id,
        ))
    };

    if let Some((api_key, gemini_cfg, audio_policy, models_dir, request, note_id)) = job {
        spawn_audio_transcription(
            api_key,
            gemini_cfg,
            audio_policy,
            models_dir,
            request,
            note_id,
            false,
            state.clone(),
            weak.clone(),
        );
    }
}
