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

#[derive(Debug, Clone, Copy)]
pub struct DownloadProgress {
    pub pct: u8,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
}

/// Disk-backed manager for `UserData/models/` offline STT packages (Sherpa-ONNX, Whisper, Vosk).
pub struct OfflineModelManager {
    models_dir: PathBuf,
}

impl OfflineModelManager {
    pub fn new(models_dir: PathBuf) -> Self {
        Self { models_dir }
    }

    /// Scans `UserData/models/` and returns the catalog annotated with real file-backed state.
    pub fn list_models(&self) -> Vec<OfflineModelInfo> {
        let mut catalog = default_offline_models_catalog();
        for item in &mut catalog {
            if item.engine == SttEngineKind::OsSystem {
                item.installed = true;
                item.download_progress_pct = 100;
                continue;
            }
            if let Ok(path) = resolve_confined_path(&self.models_dir, Path::new(&item.id)) {
                let bytes = find_weight_file(&path)
                    .and_then(|p| fs::metadata(p).ok())
                    .filter(|m| m.is_file())
                    .map(|m| m.len())
                    .unwrap_or(0);
                // Require at least 1 KiB of real payload so empty/failed folders never look installed.
                item.installed = bytes >= 1024;
                item.installed_bytes = if item.installed { bytes } else { 0 };
                item.download_progress_pct = if item.installed { 100 } else { 0 };
            }
        }
        catalog
    }

    /// Streams an offline model archive from `download_url` into `UserData/models/<model_id>/`
    /// with live byte/percentage progress, atomic rename, and automatic cleanup on error.
    pub fn download_model_archive<F>(
        &self,
        model_id: &str,
        download_url: &str,
        expected_size_mb: u32,
        proxy_url: &str,
        mut on_progress: F,
    ) -> Result<(PathBuf, u64), SttError>
    where
        F: FnMut(DownloadProgress),
    {
        if !(download_url.starts_with("https://") || download_url.starts_with("http://")) {
            return Err(SttError::InvalidUrl(download_url.to_string()));
        }
        validate_proxy_url(proxy_url)?;

        let mut builder = Client::builder()
            .user_agent("VoiceNote/0.5 (Windows; Rust)")
            .connect_timeout(Duration::from_secs(20))
            .timeout(Duration::from_secs(900));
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
            .map_err(|e| SttError::EngineFailure(format!("Нет связи с сервером модели: {e}")))?;
        if !resp.status().is_success() {
            return Err(SttError::EngineFailure(format!(
                "Сервер вернул HTTP {} при загрузке модели",
                resp.status().as_u16()
            )));
        }

        let header_len = resp.content_length().unwrap_or(0);
        let fallback_len = u64::from(expected_size_mb).saturating_mul(1024 * 1024);
        let effective_total = if header_len > 0 { header_len } else { fallback_len };

        let target_dir = resolve_confined_path(&self.models_dir, Path::new(model_id))
            .map_err(|e| SttError::EngineFailure(e.to_string()))?;
        fs::create_dir_all(&target_dir).map_err(|e| SttError::EngineFailure(e.to_string()))?;

        let part_path = target_dir.join("model.bin.part");
        let final_path = target_dir.join("model.bin");

        let cleanup_partial = |dir: &Path, part: &Path, final_p: &Path| {
            let _ = fs::remove_file(part);
            if !final_p.is_file() {
                let _ = fs::remove_dir_all(dir);
            }
        };

        let mut out = match File::create(&part_path) {
            Ok(f) => f,
            Err(e) => {
                cleanup_partial(&target_dir, &part_path, &final_path);
                return Err(SttError::EngineFailure(e.to_string()));
            }
        };

        on_progress(DownloadProgress {
            pct: 1,
            downloaded_bytes: 0,
            total_bytes: effective_total,
        });

        let mut downloaded: u64 = 0;
        let mut buf = [0u8; 64 * 1024];
        loop {
            let read = match resp.read(&mut buf) {
                Ok(n) => n,
                Err(e) => {
                    drop(out);
                    cleanup_partial(&target_dir, &part_path, &final_path);
                    return Err(SttError::EngineFailure(format!("Обрыв загрузки: {e}")));
                }
            };
            if read == 0 {
                break;
            }
            if let Err(e) = out.write_all(&buf[..read]) {
                drop(out);
                cleanup_partial(&target_dir, &part_path, &final_path);
                return Err(SttError::EngineFailure(format!("Ошибка записи на диск: {e}")));
            }
            downloaded = downloaded.saturating_add(read as u64);
            let pct = if effective_total > 0 {
                ((downloaded.saturating_mul(100)) / effective_total).clamp(1, 99) as u8
            } else {
                50
            };
            on_progress(DownloadProgress {
                pct,
                downloaded_bytes: downloaded,
                total_bytes: effective_total,
            });
        }

        if downloaded < 1024 {
            drop(out);
            cleanup_partial(&target_dir, &part_path, &final_path);
            return Err(SttError::EngineFailure(
                "Сервер вернул пустой файл модели (меньше 1 КБ). Проверьте интернет или прокси."
                    .into(),
            ));
        }

        if let Err(e) = out.sync_all() {
            drop(out);
            cleanup_partial(&target_dir, &part_path, &final_path);
            return Err(SttError::EngineFailure(e.to_string()));
        }
        drop(out);
        if let Err(e) = fs::rename(&part_path, &final_path) {
            cleanup_partial(&target_dir, &part_path, &final_path);
            return Err(SttError::EngineFailure(e.to_string()));
        }

        if download_url.to_ascii_lowercase().ends_with(".tar") {
            let _ = unpack_tar_safely(&final_path, &target_dir);
        }

        let manifest = format!("model_id={model_id}\nsize_bytes={downloaded}\n");
        write_atomic(&target_dir.join("manifest.txt"), manifest.as_bytes())
            .map_err(|e| SttError::EngineFailure(e.to_string()))?;
        on_progress(DownloadProgress {
            pct: 100,
            downloaded_bytes: downloaded,
            total_bytes: downloaded,
        });
        Ok((final_path, downloaded))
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

pub fn find_weight_file(model_dir: &Path) -> Option<PathBuf> {
    let direct = model_dir.join("model.bin");
    if direct.is_file() {
        return Some(direct);
    }
    let Ok(entries) = fs::read_dir(model_dir) else {
        return None;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_file() {
            let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
            if matches!(ext.as_str(), "bin" | "onnx" | "gguf" | "tflite") {
                return Some(p);
            }
        }
    }
    None
}

fn unpack_tar_safely(tar_path: &Path, target_dir: &Path) -> Result<(), SttError> {
    let file = File::open(tar_path).map_err(|e| SttError::EngineFailure(e.to_string()))?;
    let mut archive = tar::Archive::new(file);
    let entries = archive.entries().map_err(|e| SttError::EngineFailure(e.to_string()))?;
    for entry_res in entries {
        let mut entry = match entry_res {
            Ok(e) => e,
            Err(_) => continue,
        };
        let Ok(rel) = entry.path() else {
            continue;
        };
        let rel_buf = rel.to_path_buf();
        if let Ok(dest) = resolve_confined_path(target_dir, &rel_buf) {
            if entry.header().entry_type().is_dir() {
                let _ = fs::create_dir_all(&dest);
            } else if entry.header().entry_type().is_file() {
                if let Some(parent) = dest.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                let _ = entry.unpack(&dest);
            }
        }
    }
    Ok(())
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
