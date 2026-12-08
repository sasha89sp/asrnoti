use crate::atomic_fs::{resolve_confined_path, save_json_atomic, write_atomic, FsError};
use crate::crypto::{CryptoError, CryptoVault};
use chrono::Utc;
use std::fs;
use std::path::{Path, PathBuf};
use thiserror::Error;
use voicenote_core::{
    detect_silence_rms, evaluate_recording_duration, generate_joplin_id, AudioPolicyConfig,
    RecordingEvaluation, StreamingSessionMeta,
};

#[derive(Debug, Error)]
pub enum AudioStreamError {
    #[error("Filesystem error: {0}")]
    Fs(#[from] FsError),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Crypto error: {0}")]
    Crypto(#[from] CryptoError),
    #[error("Unsupported audio format: {0}")]
    UnsupportedFormat(String),
    #[error("Session has no audio chunks")]
    EmptySession,
}

#[derive(Debug, Clone)]
pub struct FinalizedAudio {
    pub wav_bytes: Vec<u8>,
    pub duration_secs: u32,
    pub peak_rms: f32,
    pub evaluation: RecordingEvaluation,
    pub encrypted_blob_name: Option<String>,
}

/// Writes captured PCM16 audio in crash-safe chunks to `UserData/blobs/streams/<session_id>/`.
pub struct StreamingRecorder {
    streams_dir: PathBuf,
    session_dir: PathBuf,
    meta: StreamingSessionMeta,
    sample_rate: u32,
    total_samples: usize,
    peak_rms: f32,
}

impl StreamingRecorder {
    pub fn start(
        blobs_dir: &Path,
        target_folder_id: impl Into<String>,
        sample_rate: u32,
    ) -> Result<Self, AudioStreamError> {
        let session_id = generate_joplin_id();
        let streams_dir = blobs_dir.join("streams");
        let session_dir = resolve_confined_path(&streams_dir, Path::new(&session_id))?;
        fs::create_dir_all(&session_dir)?;

        let meta = StreamingSessionMeta {
            session_id,
            target_folder_id: target_folder_id.into(),
            started_at_ms: Utc::now().timestamp_millis(),
            chunk_files: Vec::new(),
            finalized: false,
        };
        save_json_atomic(&session_dir.join("session.json"), &meta)?;

        Ok(Self {
            streams_dir,
            session_dir,
            meta,
            sample_rate: sample_rate.max(8_000),
            total_samples: 0,
            peak_rms: 0.0,
        })
    }

    pub fn push_pcm16_chunk(&mut self, samples: &[i16]) -> Result<f32, AudioStreamError> {
        if samples.is_empty() {
            return Ok(0.0);
        }
        let rms = detect_silence_rms(samples);
        if rms > self.peak_rms {
            self.peak_rms = rms;
        }
        self.total_samples = self.total_samples.saturating_add(samples.len());

        let idx = self.meta.chunk_files.len();
        let chunk_name = format!("chunk_{idx:05}.pcm");
        let chunk_path = resolve_confined_path(&self.session_dir, Path::new(&chunk_name))?;
        let mut raw = Vec::with_capacity(samples.len() * 2);
        for &s in samples {
            raw.extend_from_slice(&s.to_le_bytes());
        }
        write_atomic(&chunk_path, &raw)?;
        self.meta.chunk_files.push(chunk_name);
        save_json_atomic(&self.session_dir.join("session.json"), &self.meta)?;
        Ok(rms)
    }

    pub fn elapsed_secs(&self) -> u32 {
        (self.total_samples / self.sample_rate as usize) as u32
    }

    pub fn finish(
        self,
        blobs_dir: &Path,
        policy: &AudioPolicyConfig,
        compress_audio: bool,
        vault: Option<&CryptoVault>,
    ) -> Result<FinalizedAudio, AudioStreamError> {
        self.finish_with_blob_option(blobs_dir, policy, compress_audio, vault, true)
    }

    pub fn finish_with_blob_option(
        mut self,
        blobs_dir: &Path,
        policy: &AudioPolicyConfig,
        compress_audio: bool,
        vault: Option<&CryptoVault>,
        save_blob: bool,
    ) -> Result<FinalizedAudio, AudioStreamError> {
        let pcm_samples = read_session_pcm(&self.session_dir, &self.meta)?;
        let duration_ms = ((pcm_samples.len() as u64) * 1000) / u64::from(self.sample_rate);
        let eval = evaluate_recording_duration(duration_ms, self.peak_rms, policy);
        let (out_pcm, out_rate) = if compress_audio && self.sample_rate > 16_000 {
            (downsample_to_16k(&pcm_samples, self.sample_rate), 16_000)
        } else {
            (pcm_samples, self.sample_rate)
        };
        let wav_bytes = encode_pcm16_to_wav(&out_pcm, out_rate);

        let encrypted_blob_name = if save_blob
            && matches!(
                eval,
                RecordingEvaluation::Valid | RecordingEvaluation::ReachedDurationLimit
            ) {
            let blob_name = format!("{}.enc", generate_joplin_id());
            let dest = resolve_confined_path(blobs_dir, Path::new(&blob_name))?;
            let payload = match vault {
                Some(v) => v.encrypt_bytes(&wav_bytes)?,
                None => wav_bytes.clone(),
            };
            write_atomic(&dest, &payload)?;
            Some(blob_name)
        } else {
            None
        };

        self.meta.finalized = true;
        let _ = fs::remove_dir_all(&self.session_dir);
        let _ = fs::remove_dir(&self.streams_dir);

        Ok(FinalizedAudio {
            wav_bytes,
            duration_secs: (duration_ms / 1000).max(1) as u32,
            peak_rms: self.peak_rms,
            evaluation: eval,
            encrypted_blob_name,
        })
    }

    pub fn cancel(self) {
        let _ = fs::remove_dir_all(&self.session_dir);
    }
}

/// Scans `blobs/streams/` on boot for unfinalized sessions left after power loss or crash.
pub fn scan_interrupted_sessions(blobs_dir: &Path) -> Vec<StreamingSessionMeta> {
    let streams_dir = blobs_dir.join("streams");
    let Ok(entries) = fs::read_dir(&streams_dir) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let meta_path = entry.path().join("session.json");
        if let Ok(raw) = fs::read_to_string(&meta_path) {
            if let Ok(meta) = serde_json::from_str::<StreamingSessionMeta>(&raw) {
                if !meta.finalized && !meta.chunk_files.is_empty() {
                    found.push(meta);
                }
            }
        }
    }
    found
}

/// Recovers an interrupted streaming session into a valid WAV payload and removes temporary chunks.
pub fn recover_session_wav(
    blobs_dir: &Path,
    meta: &StreamingSessionMeta,
    sample_rate: u32,
) -> Result<(Vec<u8>, u32), AudioStreamError> {
    let streams_dir = blobs_dir.join("streams");
    let session_dir = resolve_confined_path(&streams_dir, Path::new(&meta.session_id))?;
    let pcm = read_session_pcm(&session_dir, meta)?;
    if pcm.is_empty() {
        return Err(AudioStreamError::EmptySession);
    }
    let duration_secs = ((pcm.len() as u64) / u64::from(sample_rate.max(8_000))).max(1) as u32;
    let wav = encode_pcm16_to_wav(&pcm, sample_rate.max(8_000));
    let _ = fs::remove_dir_all(&session_dir);
    Ok((wav, duration_secs))
}

/// Validates and ingests external audio files (Share-in from Telegram/WhatsApp or Desktop Drag & Drop).
pub fn ingest_external_audio_file(
    source_file: &Path,
    blobs_dir: &Path,
    vault: Option<&CryptoVault>,
) -> Result<(Vec<u8>, String, String), AudioStreamError> {
    let ext = source_file
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();
    let mime = match ext.as_str() {
        "ogg" | "oga" | "opus" => "audio/ogg",
        "mp3" => "audio/mpeg",
        "m4a" | "mp4" => "audio/mp4",
        "wav" => "audio/wav",
        "webm" => "audio/webm",
        _ => return Err(AudioStreamError::UnsupportedFormat(ext)),
    };
    let bytes = fs::read(source_file)?;
    let blob_name = format!("{}.enc", generate_joplin_id());
    let dest = resolve_confined_path(blobs_dir, Path::new(&blob_name))?;
    let stored = match vault {
        Some(v) => v.encrypt_bytes(&bytes)?,
        None => bytes.clone(),
    };
    write_atomic(&dest, &stored)?;
    Ok((bytes, mime.to_string(), blob_name))
}

fn read_session_pcm(
    session_dir: &Path,
    meta: &StreamingSessionMeta,
) -> Result<Vec<i16>, AudioStreamError> {
    let mut pcm = Vec::new();
    for chunk_name in &meta.chunk_files {
        let path = resolve_confined_path(session_dir, Path::new(chunk_name))?;
        if let Ok(bytes) = fs::read(&path) {
            for pair in bytes.chunks_exact(2) {
                pcm.push(i16::from_le_bytes([pair[0], pair[1]]));
            }
        }
    }
    Ok(pcm)
}

/// Encodes mono 16-bit signed PCM samples into a standard RIFF WAVE file.
pub fn encode_pcm16_to_wav(samples: &[i16], sample_rate: u32) -> Vec<u8> {
    let data_bytes = (samples.len() * 2) as u32;
    let riff_size = 36u32.saturating_add(data_bytes);
    let byte_rate = sample_rate.saturating_mul(2);
    let mut wav = Vec::with_capacity(44 + data_bytes as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&riff_size.to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1u16.to_le_bytes()); // Mono
    wav.extend_from_slice(&sample_rate.to_le_bytes());
    wav.extend_from_slice(&byte_rate.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes()); // Block align
    wav.extend_from_slice(&16u16.to_le_bytes()); // Bits per sample
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_bytes.to_le_bytes());
    for &s in samples {
        wav.extend_from_slice(&s.to_le_bytes());
    }
    wav
}

fn downsample_to_16k(samples: &[i16], src_rate: u32) -> Vec<i16> {
    if src_rate <= 16_000 || samples.is_empty() {
        return samples.to_vec();
    }
    let ratio = (src_rate as f64 / 16_000.0).max(1.0);
    let out_len = ((samples.len() as f64) / ratio).floor() as usize;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let start = ((i as f64) * ratio) as usize;
        let end = ((((i + 1) as f64) * ratio) as usize).min(samples.len());
        if start >= samples.len() {
            break;
        }
        let span = &samples[start..end.max(start + 1)];
        let sum: i64 = span.iter().map(|&v| i64::from(v)).sum();
        out.push((sum / (span.len() as i64)) as i16);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_valid_wav_header() {
        let wav = encode_pcm16_to_wav(&[1000, -1000, 500, -500], 16_000);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(wav.len(), 52);
    }
}
