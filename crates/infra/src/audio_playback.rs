use std::sync::{
    atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering},
    Arc, Mutex, OnceLock,
};
use std::thread;
use std::time::Duration;

#[derive(Clone, Copy)]
struct ExternalPlaybackHooks {
    start: fn(&[u8], u32) -> Result<(), String>,
    stop: fn(),
}

static EXTERNAL_PLAYBACK_HOOKS: OnceLock<ExternalPlaybackHooks> = OnceLock::new();

pub fn register_external_playback_hooks(start: fn(&[u8], u32) -> Result<(), String>, stop: fn()) {
    let _ = EXTERNAL_PLAYBACK_HOOKS.set(ExternalPlaybackHooks { start, stop });
}

/// Decodes a standard uncompressed 16-bit PCM WAV byte slice into `(sample_rate, channels, samples)`.
pub fn parse_wav_pcm16(wav: &[u8]) -> Result<(u32, u16, Vec<i16>), String> {
    if wav.len() < 44 || &wav[0..4] != b"RIFF" || &wav[8..12] != b"WAVE" {
        return Err("Неподдерживаемый формат WAV".into());
    }
    let mut offset = 12usize;
    let mut sample_rate = 16_000u32;
    let mut channels = 1u16;
    let mut pcm_bytes: Option<&[u8]> = None;

    while offset + 8 <= wav.len() {
        let chunk_id = &wav[offset..offset + 4];
        let chunk_size = u32::from_le_bytes([
            wav[offset + 4],
            wav[offset + 5],
            wav[offset + 6],
            wav[offset + 7],
        ]) as usize;
        let body_start = offset + 8;
        let body_end = body_start.saturating_add(chunk_size).min(wav.len());
        if chunk_id == b"fmt " && body_end - body_start >= 16 {
            channels = u16::from_le_bytes([wav[body_start + 2], wav[body_start + 3]]).max(1);
            sample_rate = u32::from_le_bytes([
                wav[body_start + 4],
                wav[body_start + 5],
                wav[body_start + 6],
                wav[body_start + 7],
            ])
            .max(8_000);
        } else if chunk_id == b"data" {
            pcm_bytes = Some(&wav[body_start..body_end]);
            break;
        }
        offset = body_end + (chunk_size % 2);
    }

    let raw = pcm_bytes.ok_or_else(|| "В WAV отсутствует секция data".to_string())?;
    let mut samples = Vec::with_capacity(raw.len() / 2);
    for pair in raw.chunks_exact(2) {
        samples.push(i16::from_le_bytes([pair[0], pair[1]]));
    }
    if samples.is_empty() {
        return Err("Аудиозапись пуста".into());
    }
    Ok((sample_rate, channels, samples))
}

/// Non-blocking in-memory decrypted audio playback controller with seek/scrub support.
/// Streams PCM directly to Windows WASAPI (`cpal`) or Android `AudioTrack` with zero temp files.
pub struct AudioPlaybackController {
    playing: Arc<AtomicBool>,
    progress_milli: Arc<AtomicU32>,
    seek_target_milli: Arc<AtomicI32>,
    last_wav: Arc<Mutex<Option<Vec<u8>>>>,
}

impl AudioPlaybackController {
    pub fn new() -> Self {
        Self {
            playing: Arc::new(AtomicBool::new(false)),
            progress_milli: Arc::new(AtomicU32::new(0)),
            seek_target_milli: Arc::new(AtomicI32::new(-1)),
            last_wav: Arc::new(Mutex::new(None)),
        }
    }

    pub fn is_playing(&self) -> bool {
        self.playing.load(Ordering::Relaxed)
    }

    /// Returns playback progress in `[0.0, 1.0]`.
    pub fn progress_fraction(&self) -> f32 {
        (self.progress_milli.load(Ordering::Relaxed) as f32) / 1000.0
    }

    /// Seeks playback to `fraction` in `[0.0, 1.0]`.
    pub fn seek_fraction(&self, fraction: f32) {
        let clamped = (fraction.clamp(0.0, 1.0) * 1000.0) as i32;
        self.progress_milli.store(clamped as u32, Ordering::Relaxed);
        self.seek_target_milli.store(clamped, Ordering::SeqCst);
        if !self.playing.load(Ordering::Relaxed) {
            if let Ok(guard) = self.last_wav.lock() {
                if let Some(wav) = guard.clone() {
                    drop(guard);
                    let _ = self.play_wav_bytes(wav);
                    self.seek_target_milli.store(clamped, Ordering::SeqCst);
                }
            }
        }
    }

    pub fn stop(&self) {
        self.playing.store(false, Ordering::SeqCst);
        self.progress_milli.store(0, Ordering::Relaxed);
        self.seek_target_milli.store(-1, Ordering::SeqCst);
        if let Some(hooks) = EXTERNAL_PLAYBACK_HOOKS.get() {
            (hooks.stop)();
        }
    }

    /// Plays decrypted WAV bytes purely from RAM on a background thread.
    pub fn play_wav_bytes(&self, wav_bytes: Vec<u8>) -> Result<(), String> {
        let (sample_rate, channels, samples) = parse_wav_pcm16(&wav_bytes)?;
        if let Ok(mut guard) = self.last_wav.lock() {
            *guard = Some(wav_bytes);
        }
        self.stop();
        thread::sleep(Duration::from_millis(15));

        let playing = self.playing.clone();
        let progress = self.progress_milli.clone();
        let seek_req = self.seek_target_milli.clone();
        playing.store(true, Ordering::SeqCst);
        progress.store(0, Ordering::Relaxed);

        thread::Builder::new()
            .name("voicenote-audio-play".into())
            .spawn(move || {
                #[cfg(any(target_os = "windows", target_os = "macos"))]
                {
                    if play_desktop_cpal(sample_rate, channels, &samples, &playing, &progress, &seek_req).is_err() {
                        play_timed_or_external(sample_rate, channels, &samples, &playing, &progress, &seek_req);
                    }
                }
                #[cfg(not(any(target_os = "windows", target_os = "macos")))]
                {
                    play_timed_or_external(sample_rate, channels, &samples, &playing, &progress, &seek_req);
                }
                if let Some(hooks) = EXTERNAL_PLAYBACK_HOOKS.get() {
                    (hooks.stop)();
                }
                playing.store(false, Ordering::SeqCst);
                progress.store(0, Ordering::Relaxed);
                seek_req.store(-1, Ordering::SeqCst);
            })
            .map_err(|e| format!("Не удалось запустить поток воспроизведения: {e}"))?;
        Ok(())
    }
}

impl Default for AudioPlaybackController {
    fn default() -> Self {
        Self::new()
    }
}

fn samples_to_pcm_bytes(samples: &[i16]) -> Vec<u8> {
    let mut out = Vec::with_capacity(samples.len() * 2);
    for &s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

fn play_timed_or_external(
    sample_rate: u32,
    channels: u16,
    samples: &[i16],
    playing: &Arc<AtomicBool>,
    progress: &Arc<AtomicU32>,
    seek_req: &Arc<AtomicI32>,
) {
    let total_ms = (((samples.len() as u64) * 1000)
        / (u64::from(sample_rate) * u64::from(channels.max(1))).max(1))
    .max(400);
    let hooks = EXTERNAL_PLAYBACK_HOOKS.get().copied();
    let pcm_all = hooks.map(|_| samples_to_pcm_bytes(samples));
    if let (Some(h), Some(pcm)) = (hooks, pcm_all.as_ref()) {
        let _ = (h.start)(pcm, sample_rate);
    }

    let step = 50u64;
    let mut elapsed = 0u64;
    while elapsed < total_ms && playing.load(Ordering::Relaxed) {
        let req = seek_req.swap(-1, Ordering::SeqCst);
        if req >= 0 {
            elapsed = (total_ms * (req.clamp(0, 999) as u64)) / 1000;
            if let (Some(h), Some(pcm)) = (hooks, pcm_all.as_ref()) {
                (h.stop)();
                let sample_offset = (samples.len() * (req.clamp(0, 999) as usize)) / 1000;
                let byte_offset = (sample_offset * 2).min(pcm.len());
                if byte_offset < pcm.len() {
                    let _ = (h.start)(&pcm[byte_offset..], sample_rate);
                }
            }
        }
        let pct = ((elapsed * 1000) / total_ms).min(1000) as u32;
        progress.store(pct, Ordering::Relaxed);
        thread::sleep(Duration::from_millis(step));
        elapsed = elapsed.saturating_add(step);
    }
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
fn play_desktop_cpal(
    src_rate: u32,
    src_channels: u16,
    samples: &[i16],
    playing: &Arc<AtomicBool>,
    progress: &Arc<AtomicU32>,
    seek_req: &Arc<AtomicI32>,
) -> Result<(), String> {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use std::sync::atomic::AtomicUsize;

    let host = cpal::default_host();
    let device = host
        .default_output_device()
        .ok_or_else(|| "Не найдено устройство вывода звука".to_string())?;
    let cfg = device
        .default_output_config()
        .map_err(|e| format!("Ошибка конфигурации вывода: {e}"))?;
    let out_rate = cfg.sample_rate().0.max(8_000);
    let out_channels = cfg.channels() as usize;

    let mono: Vec<f32> = samples
        .chunks(usize::from(src_channels.max(1)))
        .map(|f| f32::from(f[0]) / f32::from(i16::MAX))
        .collect();
    let ratio = f64::from(src_rate) / f64::from(out_rate);
    let target_frames = ((mono.len() as f64) / ratio).max(1.0) as usize;
    let mut resampled = Vec::with_capacity(target_frames);
    for i in 0..target_frames {
        let idx = ((i as f64) * ratio) as usize;
        resampled.push(*mono.get(idx).unwrap_or(&0.0));
    }

    let data = Arc::new(resampled);
    let total = data.len().max(1);
    let cursor = Arc::new(AtomicUsize::new(0));
    let c_play = playing.clone();
    let c_prog = progress.clone();
    let c_cur = cursor.clone();
    let c_seek = seek_req.clone();
    let c_data = data.clone();

    let stream = match cfg.sample_format() {
        cpal::SampleFormat::F32 => device.build_output_stream(
            &cfg.into(),
            move |out: &mut [f32], _| {
                let req = c_seek.swap(-1, Ordering::SeqCst);
                if req >= 0 {
                    let target = ((total * (req.clamp(0, 999) as usize)) / 1000).min(total.saturating_sub(1));
                    c_cur.store(target, Ordering::Relaxed);
                }
                let mut pos = c_cur.load(Ordering::Relaxed);
                for frame in out.chunks_mut(out_channels.max(1)) {
                    let s = if c_play.load(Ordering::Relaxed) && pos < c_data.len() {
                        let v = c_data[pos];
                        pos += 1;
                        v
                    } else {
                        0.0
                    };
                    for ch in frame.iter_mut() {
                        *ch = s;
                    }
                }
                c_cur.store(pos, Ordering::Relaxed);
                c_prog.store(((pos * 1000) / total).min(1000) as u32, Ordering::Relaxed);
                if pos >= c_data.len() {
                    c_play.store(false, Ordering::SeqCst);
                }
            },
            |_| {},
            None,
        ),
        cpal::SampleFormat::I16 => device.build_output_stream(
            &cfg.into(),
            move |out: &mut [i16], _| {
                let req = c_seek.swap(-1, Ordering::SeqCst);
                if req >= 0 {
                    let target = ((total * (req.clamp(0, 999) as usize)) / 1000).min(total.saturating_sub(1));
                    c_cur.store(target, Ordering::Relaxed);
                }
                let mut pos = c_cur.load(Ordering::Relaxed);
                for frame in out.chunks_mut(out_channels.max(1)) {
                    let s = if c_play.load(Ordering::Relaxed) && pos < c_data.len() {
                        let v = (c_data[pos].clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16;
                        pos += 1;
                        v
                    } else {
                        0
                    };
                    for ch in frame.iter_mut() {
                        *ch = s;
                    }
                }
                c_cur.store(pos, Ordering::Relaxed);
                c_prog.store(((pos * 1000) / total).min(1000) as u32, Ordering::Relaxed);
                if pos >= c_data.len() {
                    c_play.store(false, Ordering::SeqCst);
                }
            },
            |_| {},
            None,
        ),
        other => return Err(format!("Неподдерживаемый формат вывода: {other:?}")),
    }
    .map_err(|e| format!("Не удалось открыть поток вывода: {e}"))?;

    stream
        .play()
        .map_err(|e| format!("Не удалось запустить воспроизведение: {e}"))?;
    while playing.load(Ordering::Relaxed) {
        thread::sleep(Duration::from_millis(40));
    }
    drop(stream);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio_stream::encode_pcm16_to_wav;

    #[test]
    fn parses_generated_pcm16_wav_header() {
        let wav = encode_pcm16_to_wav(&[0, 1200, -1200, 4000], 16_000);
        let (rate, ch, samples) = parse_wav_pcm16(&wav).unwrap();
        assert_eq!(rate, 16_000);
        assert_eq!(ch, 1);
        assert_eq!(samples.len(), 4);
    }
}
