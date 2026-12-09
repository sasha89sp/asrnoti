use crate::controller::refresh;
use crate::editor_controller::snapshot_selected_revision;
use crate::state::AppState;
use crate::workers::{spawn_audio_transcription, spawn_gemini_summary};
use chrono::{Local, TimeZone};
use slint::Weak;
use std::sync::{Arc, Mutex};
use voicenote_core::{Note, SttStatus};
use voicenote_infra::SttRequest;
use voicenote_ui::MainWindow;

pub fn retranscribe_selected_note(st: &Arc<Mutex<AppState>>, weak: &Weak<MainWindow>) {
    let task = if let Ok(mut s) = st.lock() {
        let Some(mut note) = s.selected_note() else {
            return;
        };
        let Some(blob_id) = note.audio_blob_id.clone() else {
            s.set_toast("Нет аудиофайла для повторного распознавания", None);
            drop(s);
            refresh(st, weak);
            return;
        };
        let blob_path = s.platform.paths().blobs_dir.join(&blob_id);
        let raw = match std::fs::read(&blob_path) {
            Ok(b) => b,
            Err(err) => {
                s.set_toast(format!("Не удалось прочитать аудио: {err}"), None);
                drop(s);
                refresh(st, weak);
                return;
            }
        };
        let wav = if raw.len() >= 4 && &raw[0..4] == b"RIFF" {
            Ok(raw)
        } else if let Some(vault) = s.vault_manager.vault() {
            vault.decrypt_bytes(&raw).map_err(|e| e.to_string())
        } else {
            Err("Разблокируйте хранилище для доступа к аудио".into())
        };
        match wav {
            Ok(wav_bytes) => {
                snapshot_selected_revision(&mut s, "before_retranscribe");
                crate::history_sync::push_note_local_snapshot(&mut s, &note);
                note.stt_status = SttStatus::Processing;
                note.touch();
                let nid = note.id.clone();
                let _ = s.store.upsert_note(note);
                s.set_toast("Повторное распознавание аудио…", None);
                Some((
                    s.gemini_api_key.clone(),
                    s.config.gemini.clone(),
                    s.config.audio.clone(),
                    s.platform.paths().models_dir.clone(),
                    wav_bytes,
                    nid,
                ))
            }
            Err(err) => {
                s.set_toast(err, None);
                None
            }
        }
    } else {
        None
    };
    refresh(st, weak);
    if let Some((api_key, gcfg, policy, models_dir, wav_bytes, nid)) = task {
        let req = SttRequest {
            audio_bytes: wav_bytes,
            mime_type: "audio/wav".into(),
            mode: gcfg.active_preset.clone(),
            custom_dictionary: gcfg.custom_dictionary.clone(),
            include_timestamps: gcfg.include_timestamps,
        };
        spawn_audio_transcription(
            api_key, gcfg, policy, models_dir, req, nid, false, st.clone(), weak.clone(),
        );
    }
}

pub fn generate_summary_for_day(
    st: &Arc<Mutex<AppState>>,
    weak: &Weak<MainWindow>,
    day_label: &str,
) {
    let payload = if let Ok(mut s) = st.lock() {
        let today = Local::now().date_naive();
        let en = s.config.language == voicenote_core::Language::En;
        let today_lbl = if en { "Today" } else { "Сегодня" };
        let yest_lbl = if en { "Yesterday" } else { "Вчера" };
        let notes: Vec<Note> = s
            .store
            .list_notes()
            .into_iter()
            .filter(|n| !n.is_trashed && n.source_note_ids.is_empty())
            .filter(|n| {
                let dt = Local
                    .timestamp_millis_opt(n.user_updated_time)
                    .single()
                    .unwrap_or_else(Local::now);
                let d = dt.date_naive();
                let lbl = if d == today {
                    today_lbl.to_string()
                } else if today.signed_duration_since(d).num_days() == 1 {
                    yest_lbl.to_string()
                } else {
                    dt.format("%d.%m.%Y").to_string()
                };
                lbl == day_label
            })
            .take(12)
            .collect();
        if notes.is_empty() {
            s.set_toast("За этот день нет заметок для сводки", None);
            None
        } else {
            s.set_toast(format!("Генерация сводки за «{day_label}»…"), None);
            Some((
                s.gemini_api_key.clone(),
                s.config.gemini.clone(),
                notes,
                format!("Итоги ({day_label})"),
            ))
        }
    } else {
        None
    };
    refresh(st, weak);
    if let Some((key, cfg, notes, heading)) = payload {
        spawn_gemini_summary(key, cfg, notes, heading, st.clone(), weak.clone());
    }
}
