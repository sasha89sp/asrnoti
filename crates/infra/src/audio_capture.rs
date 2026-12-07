use std::sync::{
    atomic::{AtomicBool, AtomicU32, Ordering},
    Arc, Mutex, OnceLock,
};

#[cfg_attr(target_os = "windows", allow(dead_code))]
#[derive(Clone, Copy)]
struct ExternalCaptureHooks {
    start: fn() -> Result<(), String>,
    stop: fn(),
}

static GLOBAL_CAPTURE_ACTIVE: AtomicBool = AtomicBool::new(false);
static GLOBAL_EXTERNAL_RMS_MILLI: AtomicU32 = AtomicU32::new(0);
static GLOBAL_EXTERNAL_PCM: Mutex<Vec<i16>> = Mutex::new(Vec::new());
#[cfg_attr(target_os = "windows", allow(dead_code))]
static EXTERNAL_CAPTURE_HOOKS: OnceLock<ExternalCaptureHooks> = OnceLock::new();

pub fn register_external_capture_hooks(start: fn() -> Result<(), String>, stop: fn()) {
    let _ = EXTERNAL_CAPTURE_HOOKS.set(ExternalCaptureHooks { start, stop });
}

/// Feeds PCM16 samples from Android Kotlin `AudioRecord` / JNI into the active capture buffer.
pub fn push_global_external_pcm(samples: &[i16]) {
    if !GLOBAL_CAPTURE_ACTIVE.load(Ordering::Relaxed) || samples.is_empty() {
        return;
    }
    let rms = voicenote_core::detect_silence_rms(samples);
    GLOBAL_EXTERNAL_RMS_MILLI.store((rms.clamp(0.0, 1.0) * 1000.0) as u32, Ordering::Relaxed);
    if let Ok(mut guard) = GLOBAL_EXTERNAL_PCM.lock() {
        guard.extend_from_slice(samples);
    }
}

/// Platform-isolated microphone enumerator and live capture handle.
/// Uses native WASAPI via `cpal` on Windows, and clean PCM ingestion on Android/other OS.
pub struct AudioCaptureController {
    active: Arc<AtomicBool>,
    latest_rms_milli: Arc<AtomicU32>,
    pcm_buffer: Arc<Mutex<Vec<i16>>>,
    sample_rate: u32,
    #[cfg(target_os = "windows")]
    stream: Option<cpal::Stream>,
}

impl AudioCaptureController {
    pub fn new() -> Self {
        Self {
            active: Arc::new(AtomicBool::new(false)),
            latest_rms_milli: Arc::new(AtomicU32::new(0)),
            pcm_buffer: Arc::new(Mutex::new(Vec::new())),
            sample_rate: 16_000,
            #[cfg(target_os = "windows")]
            stream: None,
        }
    }

    pub fn list_input_devices() -> Vec<String> {
        #[cfg(target_os = "windows")]
        {
            use cpal::traits::{DeviceTrait, HostTrait};
            let host = cpal::default_host();
            let mut names: Vec<String> = host
                .input_devices()
                .map(|iter| iter.filter_map(|d| d.name().ok()).collect())
                .unwrap_or_default();
            if names.is_empty() {
                names.push("System Default Microphone".into());
            }
            names
        }
        #[cfg(not(target_os = "windows"))]
        {
            vec![
                "Системный микрофон (Bluetooth Auto)".into(),
                "Встроенный микрофон".into(),
            ]
        }
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::Relaxed)
    }

    fn sync_external_pcm(&self) {
        if !self.active.load(Ordering::Relaxed) {
            return;
        }
        if let Ok(mut ext) = GLOBAL_EXTERNAL_PCM.lock() {
            if !ext.is_empty() {
                if let Ok(mut dst) = self.pcm_buffer.lock() {
                    dst.extend_from_slice(&ext);
                }
                ext.clear();
                let rms = GLOBAL_EXTERNAL_RMS_MILLI.load(Ordering::Relaxed);
                self.latest_rms_milli.store(rms, Ordering::Relaxed);
            }
        }
    }

    /// Returns latest microphone RMS level in `[0.0, 1.0]` for the live meter.
    pub fn current_level(&self) -> f32 {
        self.sync_external_pcm();
        (self.latest_rms_milli.load(Ordering::Relaxed) as f32) / 1000.0
    }

    pub fn start(&mut self, preferred_device: &str) -> Result<(), String> {
        if let Ok(mut buf) = self.pcm_buffer.lock() {
            buf.clear();
        }
        if let Ok(mut ext) = GLOBAL_EXTERNAL_PCM.lock() {
            ext.clear();
        }
        GLOBAL_EXTERNAL_RMS_MILLI.store(0, Ordering::Relaxed);
        self.latest_rms_milli.store(0, Ordering::Relaxed);
        self.active.store(true, Ordering::SeqCst);
        GLOBAL_CAPTURE_ACTIVE.store(true, Ordering::SeqCst);

        #[cfg(target_os = "windows")]
        {
            if let Err(err) = self.start_windows_wasapi(preferred_device) {
                self.active.store(false, Ordering::SeqCst);
                GLOBAL_CAPTURE_ACTIVE.store(false, Ordering::SeqCst);
                return Err(err);
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = preferred_device;
            if let Some(hooks) = EXTERNAL_CAPTURE_HOOKS.get() {
                if let Err(err) = (hooks.start)() {
                    self.active.store(false, Ordering::SeqCst);
                    GLOBAL_CAPTURE_ACTIVE.store(false, Ordering::SeqCst);
                    return Err(err);
                }
            }
        }
        Ok(())
    }

    /// Allows Android Kotlin `AudioRecord` / JNI or tests to feed captured PCM16 frames directly.
    pub fn feed_external_pcm(&self, samples: &[i16]) {
        if !self.active.load(Ordering::Relaxed) || samples.is_empty() {
            return;
        }
        let rms = voicenote_core::detect_silence_rms(samples);
        self.latest_rms_milli
            .store((rms.clamp(0.0, 1.0) * 1000.0) as u32, Ordering::Relaxed);
        if let Ok(mut buf) = self.pcm_buffer.lock() {
            buf.extend_from_slice(samples);
        }
    }

    pub fn drain_captured_pcm(&self) -> Vec<i16> {
        self.sync_external_pcm();
        self.pcm_buffer
            .lock()
            .map(|mut buf| std::mem::take(&mut *buf))
            .unwrap_or_default()
    }

    pub fn stop(&mut self) -> Vec<i16> {
        self.sync_external_pcm();
        self.active.store(false, Ordering::SeqCst);
        GLOBAL_CAPTURE_ACTIVE.store(false, Ordering::SeqCst);
        self.latest_rms_milli.store(0, Ordering::Relaxed);
        GLOBAL_EXTERNAL_RMS_MILLI.store(0, Ordering::Relaxed);
        #[cfg(target_os = "windows")]
        {
            self.stream = None;
        }
        #[cfg(not(target_os = "windows"))]
        {
            if let Some(hooks) = EXTERNAL_CAPTURE_HOOKS.get() {
                (hooks.stop)();
            }
        }
        self.pcm_buffer
            .lock()
            .map(|mut buf| std::mem::take(&mut *buf))
            .unwrap_or_default()
    }

    #[cfg(target_os = "windows")]
    fn start_windows_wasapi(&mut self, preferred_device: &str) -> Result<(), String> {
        use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
        let host = cpal::default_host();
        let device = host
            .input_devices()
            .ok()
            .and_then(|mut devs| {
                devs.find(|d| d.name().ok().as_deref() == Some(preferred_device))
            })
            .or_else(|| host.default_input_device())
            .ok_or_else(|| "Не найден доступный микрофон".to_string())?;

        let supported = device
            .default_input_config()
            .map_err(|e| format!("Ошибка конфигурации микрофона: {e}"))?;
        let channels = supported.channels() as usize;
        self.sample_rate = supported.sample_rate().0;

        let buf = self.pcm_buffer.clone();
        let rms_out = self.latest_rms_milli.clone();
        let err_fn = |err| eprintln!("WASAPI capture error: {err}");

        let stream = match supported.sample_format() {
            cpal::SampleFormat::F32 => device.build_input_stream(
                &supported.into(),
                move |data: &[f32], _| {
                    let ch = channels.max(1);
                    let mono: Vec<i16> = data
                        .chunks(ch)
                        .map(|frame| {
                            let avg = (frame.iter().copied().sum::<f32>() / frame.len() as f32)
                                .clamp(-1.0, 1.0);
                            (avg * f32::from(i16::MAX)) as i16
                        })
                        .collect();
                    let rms = voicenote_core::detect_silence_rms(&mono);
                    rms_out.store((rms.clamp(0.0, 1.0) * 1000.0) as u32, Ordering::Relaxed);
                    if let Ok(mut guard) = buf.lock() {
                        guard.extend_from_slice(&mono);
                    }
                },
                err_fn,
                None,
            ),
            cpal::SampleFormat::I16 => device.build_input_stream(
                &supported.into(),
                move |data: &[i16], _| {
                    let ch = channels.max(1);
                    let mono: Vec<i16> = data
                        .chunks(ch)
                        .map(|frame| {
                            let sum: i32 = frame.iter().map(|&s| i32::from(s)).sum();
                            (sum / frame.len() as i32).clamp(i32::from(i16::MIN), i32::from(i16::MAX))
                                as i16
                        })
                        .collect();
                    let rms = voicenote_core::detect_silence_rms(&mono);
                    rms_out.store((rms.clamp(0.0, 1.0) * 1000.0) as u32, Ordering::Relaxed);
                    if let Ok(mut guard) = buf.lock() {
                        guard.extend_from_slice(&mono);
                    }
                },
                err_fn,
                None,
            ),
            other => {
                return Err(format!("Неподдерживаемый формат аудио: {other:?}"));
            }
        }
        .map_err(|e| format!("Не удалось открыть аудиопоток: {e}"))?;

        stream
            .play()
            .map_err(|e| format!("Не удалось запустить запись с микрофона: {e}"))?;
        self.stream = Some(stream);
        Ok(())
    }
}

impl Default for AudioCaptureController {
    fn default() -> Self {
        Self::new()
    }
}
