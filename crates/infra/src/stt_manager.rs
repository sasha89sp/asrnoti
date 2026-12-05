use crate::atomic_fs::{resolve_confined_path, write_atomic};
use crate::gemini_client::GeminiClient;
use crate::stt::{
    default_offline_models_catalog, validate_proxy_url, OfflineModelInfo, SttEngineKind, SttError,
    SttRequest, SttResult,
};
use reqwest::blocking::Client;
use reqwest::Proxy;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;
use voicenote_core::{AudioPolicyConfig, GeminiConfig, OfflineSttMode, SttStatus};

/// Disk-backed manager for `UserData/models/` offline STT packages (Sherpa-ONNX, Whisper, Vosk).
pub struct OfflineModelManager {
    models_dir: PathBuf,
}

impl OfflineModelManager {
    pub fn new(models_dir: PathBuf) -> Self {
        Self { models_dir }
    }

    /// Scans `UserData/models/` and returns the catalog annotated with real installation state.
    pub fn list_models(&self) -> Vec<OfflineModelInfo> {
        let mut catalog = default_offline_models_catalog();
        for item in &mut catalog {
            if item.engine == SttEngineKind::OsSystem {
                item.installed = true;
                item.download_progress_pct = 100;
                continue;
            }
            if let Ok(path) = resolve_confined_path(&self.models_dir, Path::new(&item.id)) {
                item.installed = path.exists();
                item.download_progress_pct = if item.installed { 100 } else { 0 };
            }
        }
        catalog
    }

    /// Streams an offline model archive from `download_url` into `UserData/models/<model_id>/`
    /// with live percentage progress and atomic completion.
    pub fn download_model_archive<F>(
        &self,
        model_id: &str,
        download_url: &str,
        proxy_url: &str,
        mut on_progress: F,
    ) -> Result<PathBuf, SttError>
    where
        F: FnMut(u8),
    {
        if !(download_url.starts_with("https://") || download_url.starts_with("http://")) {
            return Err(SttError::InvalidUrl(download_url.to_string()));
        }
        validate_proxy_url(proxy_url)?;

        let mut builder = Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(600));
        if !proxy_url.trim().is_empty() {
            let proxy =
                Proxy::all(proxy_url.trim()).map_err(|e| SttError::InvalidProxy(e.to_string()))?;
            builder = builder.proxy(proxy);
        }
        let client = builder
            .build()
            .map_err(|e| SttError::EngineFailure(e.to_string()))?;

        let mut resp = client
            .get(download_url)
            .send()
            .map_err(|e| SttError::EngineFailure(format!("Ошибка загрузки модели: {e}")))?;
        if !resp.status().is_success() {
            return Err(SttError::EngineFailure(format!(
                "HTTP {} при загрузке модели",
                resp.status().as_u16()
            )));
        }

        let total_len = resp.content_length().unwrap_or(0);
        let target_dir = resolve_confined_path(&self.models_dir, Path::new(model_id))
            .map_err(|e| SttError::EngineFailure(e.to_string()))?;
        fs::create_dir_all(&target_dir).map_err(|e| SttError::EngineFailure(e.to_string()))?;

        let part_path = target_dir.join("model.bin.part");
        let final_path = target_dir.join("model.bin");
        let mut out = File::create(&part_path)
            .map_err(|e| SttError::EngineFailure(e.to_string()))?;

        let mut downloaded: u64 = 0;
        let mut buf = [0u8; 32 * 1024];
        loop {
            let read = resp
                .read(&mut buf)
                .map_err(|e| SttError::EngineFailure(e.to_string()))?;
            if read == 0 {
                break;
            }
            out.write_all(&buf[..read])
                .map_err(|e| SttError::EngineFailure(e.to_string()))?;
            downloaded = downloaded.saturating_add(read as u64);
            if total_len > 0 {
                let pct = ((downloaded.saturating_mul(100)) / total_len).min(99) as u8;
                on_progress(pct);
            }
        }
        out.sync_all()
            .map_err(|e| SttError::EngineFailure(e.to_string()))?;
        fs::rename(&part_path, &final_path)
            .map_err(|e| SttError::EngineFailure(e.to_string()))?;
        let manifest = format!("model_id={model_id}\nsize_bytes={downloaded}\n");
        write_atomic(&target_dir.join("manifest.txt"), manifest.as_bytes())
            .map_err(|e| SttError::EngineFailure(e.to_string()))?;
        on_progress(100);
        Ok(final_path)
    }

    /// Removes an installed offline model directory safely inside `models_dir`.
    pub fn delete_model(&self, model_id: &str) -> Result<(), SttError> {
        let target_dir = resolve_confined_path(&self.models_dir, Path::new(model_id))
            .map_err(|e| SttError::EngineFailure(e.to_string()))?;
        if target_dir.exists() {
            fs::remove_dir_all(&target_dir)
                .map_err(|e| SttError::EngineFailure(e.to_string()))?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct RoutedTranscript {
    pub smart_text: String,
    pub verbatim_text: String,
    pub stt_status: SttStatus,
    pub engine_label: String,
    pub used_gemini: bool,
    pub gemini_error: Option<String>,
}

/// Routes transcription across Gemini API, installed local STT runtimes (`UserData/models/`),
/// and offline policies (`QueueOnly`, `LocalEngine`, `Hybrid`).
pub fn route_transcription(
    api_key: &str,
    gemini_cfg: &GeminiConfig,
    audio_policy: &AudioPolicyConfig,
    models_dir: &Path,
    request: &SttRequest,
) -> Result<RoutedTranscript, SttError> {
    let codeword = audio_policy
        .stop_by_codeword
        .then_some(audio_policy.codeword_phrase.as_str());

    let mut gemini_err: Option<SttError> = None;
    if !api_key.trim().is_empty() && audio_policy.offline_mode != OfflineSttMode::LocalEngine {
        let client = GeminiClient::new(api_key, gemini_cfg.clone())?;
        match client.transcribe_with_policy(request, codeword) {
            Ok(SttResult {
                smart_text,
                verbatim_text,
                ..
            }) => {
                let model_label = if gemini_cfg.stt_model.trim().is_empty() {
                    crate::gemini_client::DEFAULT_GEMINI_MODEL
                } else {
                    gemini_cfg.stt_model.trim()
                };
                return Ok(RoutedTranscript {
                    smart_text,
                    verbatim_text,
                    stt_status: SttStatus::Ready,
                    engine_label: format!("Gemini ({model_label})"),
                    used_gemini: true,
                    gemini_error: None,
                });
            }
            Err(err) => {
                if audio_policy.offline_mode == OfflineSttMode::QueueOnly {
                    return Err(err);
                }
                gemini_err = Some(err);
            }
        }
    }

    if audio_policy.offline_mode != OfflineSttMode::QueueOnly {
        if let Ok(Some(local)) = crate::local_stt::run_local_offline_stt(models_dir, request, codeword) {
            let status = if audio_policy.offline_mode == OfflineSttMode::LocalEngine {
                SttStatus::Ready
            } else {
                SttStatus::OfflineDraft
            };
            return Ok(RoutedTranscript {
                smart_text: local.text.clone(),
                verbatim_text: local.text,
                stt_status: status,
                engine_label: format!("Офлайн ({})", local.engine_name),
                used_gemini: false,
                gemini_error: gemini_err.map(|e| e.to_string()),
            });
        }
    }

    // If user configured a Gemini API key and Gemini failed with no local STT fallback,
    // surface the real Gemini error instead of silently showing a generic offline placeholder.
    if let Some(err) = gemini_err {
        return Err(err);
    }

    match audio_policy.offline_mode {
        OfflineSttMode::QueueOnly => Ok(RoutedTranscript {
            smart_text: "Аудио сохранено и ждёт распознавания в очереди (укажите API-ключ Gemini в Настройки → Запись и STT).".into(),
            verbatim_text: String::new(),
            stt_status: SttStatus::Queued,
            engine_label: "Офлайн-очередь".into(),
            used_gemini: false,
            gemini_error: None,
        }),
        OfflineSttMode::LocalEngine => Ok(RoutedTranscript {
            smart_text: "Аудио сохранено для локального движка STT (скачайте модель в Настройки → Запись и STT).".into(),
            verbatim_text: String::new(),
            stt_status: SttStatus::OfflineDraft,
            engine_label: "Локальный STT".into(),
            used_gemini: false,
            gemini_error: None,
        }),
        OfflineSttMode::Hybrid => Ok(RoutedTranscript {
            smart_text: "Аудио сохранено, но API-ключ Gemini ещё не задан. Введите ключ в «Настройки → Запись и STT» и нажмите «Проверить API».".into(),
            verbatim_text: String::new(),
            stt_status: SttStatus::OfflineDraft,
            engine_label: "Нет ключа Gemini".into(),
            used_gemini: false,
            gemini_error: None,
        }),
    }
}
