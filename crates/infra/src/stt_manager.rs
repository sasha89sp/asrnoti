use crate::archive_unpack::{
    detect_archive_kind_from_url, unpack_and_remove_archive, ArchiveKind,
};
use crate::atomic_fs::{resolve_confined_path, write_atomic};
use crate::gemini_client::GeminiClient;
use crate::local_stt::{
    has_installed_weights, has_runtime_binary_for_engine, run_local_offline_stt,
};
use crate::local_stt_install::install_windows_runtime_binary;
use crate::stt::{
    default_offline_models_catalog, validate_proxy_url, OfflineModelInfo, SttEngineKind, SttError,
    SttRequest, SttResult,
};
use crate::task_extractor::ExtractedTask;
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

    pub fn models_dir(&self) -> &Path {
        &self.models_dir
    }

    /// Scans `UserData/models/` and returns the catalog annotated with real file-backed state
    /// for both downloaded weights and runner executables (`UserData/models/bin/`).
    pub fn list_models(&self) -> Vec<OfflineModelInfo> {
        let mut catalog = default_offline_models_catalog();
        for item in &mut catalog {
            if item.engine == SttEngineKind::OsSystem {
                let avail = crate::os_stt::has_os_system_stt();
                item.installed = avail;
                item.runner_installed = avail;
                item.download_progress_pct = if avail { 100 } else { 0 };
                continue;
            }
            if let Ok(path) = resolve_confined_path(&self.models_dir, Path::new(&item.id)) {
                let has_weights = has_installed_weights(&path, item.engine);
                let bytes = if has_weights {
                    dir_payload_bytes(&path, 4)
                } else {
                    0
                };
                item.installed = has_weights && bytes >= 1024;
                item.installed_bytes = if item.installed { bytes } else { 0 };
                item.runner_installed =
                    has_runtime_binary_for_engine(&path, &self.models_dir, item.engine);
                item.download_progress_pct = if item.installed { 100 } else { 0 };
            }
        }
        catalog
    }

    /// Installs the sidecar `.exe` runtime for the given model ID into `UserData/models/bin/`.
    pub fn download_runtime_for_model<F>(
        &self,
        model_id: &str,
        proxy_url: &str,
        on_progress: F,
    ) -> Result<PathBuf, SttError>
    where
        F: FnMut(u8),
    {
        let item = default_offline_models_catalog()
            .into_iter()
            .find(|m| m.id == model_id)
            .ok_or_else(|| SttError::ModelNotInstalled(model_id.to_string()))?;
        install_windows_runtime_binary(&self.models_dir, item.engine, proxy_url, on_progress)
    }

    /// Streams an offline model package from `download_url` into `UserData/models/<model_id>/`,
    /// unpacks `.tar` / `.tar.bz2` / `.zip` archives cleanly, and removes temporary archives.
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
            .user_agent("VoiceNote/0.7 (Windows; Rust)")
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

        let kind = detect_archive_kind_from_url(download_url);
        let archive_name = match kind {
            ArchiveKind::TarBz2 => "archive.tar.bz2",
            ArchiveKind::Tar => "archive.tar",
            ArchiveKind::Zip => "archive.zip",
            ArchiveKind::RawBinary => "model.bin",
        };
        let part_path = target_dir.join(format!("{archive_name}.part"));
        let final_path = target_dir.join(archive_name);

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
                ((downloaded.saturating_mul(95)) / effective_total).clamp(1, 95) as u8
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

        if kind != ArchiveKind::RawBinary {
            on_progress(DownloadProgress {
                pct: 97,
                downloaded_bytes: downloaded,
                total_bytes: downloaded,
            });
            if let Err(err) = unpack_and_remove_archive(&final_path, &target_dir, kind) {
                let _ = fs::remove_dir_all(&target_dir);
                return Err(err);
            }
        }

        let disk_bytes = dir_payload_bytes(&target_dir, 4).max(downloaded);
        let manifest = format!("model_id={model_id}\nsize_bytes={disk_bytes}\n");
        write_atomic(&target_dir.join("manifest.txt"), manifest.as_bytes())
            .map_err(|e| SttError::EngineFailure(e.to_string()))?;
        on_progress(DownloadProgress {
            pct: 100,
            downloaded_bytes: disk_bytes,
            total_bytes: disk_bytes,
        });
        Ok((target_dir, disk_bytes))
    }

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

fn dir_payload_bytes(dir: &Path, depth: usize) -> u64 {
    if depth == 0 {
        return 0;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut sum = 0u64;
    for entry in entries.flatten() {
        let p = entry.path();
        let fname = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if fname.starts_with("_stt_") || fname == "manifest.txt" || fname.ends_with(".part") {
            continue;
        }
        if p.is_file() {
            sum = sum.saturating_add(p.metadata().map(|m| m.len()).unwrap_or(0));
        } else if p.is_dir() {
            sum = sum.saturating_add(dir_payload_bytes(&p, depth - 1));
        }
    }
    sum
}

#[derive(Debug, Clone)]
pub struct RoutedTranscript {
    pub smart_text: String,
    pub verbatim_text: String,
    pub stt_status: SttStatus,
    pub engine_label: String,
    pub used_gemini: bool,
    pub gemini_error: Option<String>,
    pub llm_warning: Option<String>,
    pub extracted_tasks: Vec<ExtractedTask>,
}

/// Routes transcription across Gemini API and installed local STT runtimes (`UserData/models/`).
pub fn route_transcription(
    api_key: &str,
    gemini_cfg: &GeminiConfig,
    audio_policy: &AudioPolicyConfig,
    models_dir: &Path,
    request: &SttRequest,
) -> Result<RoutedTranscript, SttError> {
    let disabled = voicenote_core::LocalLlmConfig {
        usage_mode: voicenote_core::LocalLlmUsageMode::Off,
        ..Default::default()
    };
    route_transcription_with_local_llm(
        api_key,
        gemini_cfg,
        audio_policy,
        models_dir,
        &disabled,
        "",
        false,
        request,
    )
}

/// Full hybrid pipeline: Gemini API (with offline queue/fallback) -> Local STT -> Local/LAN LLM refinement.
#[allow(clippy::too_many_arguments)]
pub fn route_transcription_with_local_llm(
    api_key: &str,
    gemini_cfg: &GeminiConfig,
    audio_policy: &AudioPolicyConfig,
    models_dir: &Path,
    local_llm_cfg: &voicenote_core::LocalLlmConfig,
    local_llm_api_key: &str,
    is_clipboard_dictation: bool,
    request: &SttRequest,
) -> Result<RoutedTranscript, SttError> {
    let codeword = audio_policy
        .stop_by_codeword
        .then_some(audio_policy.codeword_phrase.as_str());

    let mut gemini_err: Option<SttError> = None;
    if !api_key.trim().is_empty() && audio_policy.offline_mode != OfflineSttMode::LocalEngine {
        let client = GeminiClient::new(api_key, gemini_cfg.clone())?;
        match client.transcribe_with_policy(request, codeword) {
            Ok((
                SttResult {
                    smart_text,
                    verbatim_text,
                    ..
                },
                extracted_tasks,
            )) => {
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
                    llm_warning: None,
                    extracted_tasks,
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
        let pref = Some(audio_policy.preferred_offline_model_id.as_str()).filter(|id| !id.trim().is_empty());
        match run_local_offline_stt(models_dir, request, codeword, pref) {
            Ok(Some(local)) => {
                let raw_verbatim = local.text.clone();
                let gemini_failed_or_missing = gemini_err.is_some() || api_key.trim().is_empty();
                let (smart_text, extracted_tasks, used_llm, llm_warning) =
                    crate::local_llm_client::refine_local_stt_with_llm(
                        models_dir,
                        local_llm_cfg,
                        local_llm_api_key,
                        &gemini_cfg.proxy_url,
                        &raw_verbatim,
                        &request.mode,
                        &request.custom_dictionary,
                        audio_policy.offline_mode,
                        is_clipboard_dictation,
                        gemini_failed_or_missing,
                    );
                let status = if audio_policy.offline_mode == OfflineSttMode::LocalEngine || used_llm {
                    SttStatus::Ready
                } else {
                    SttStatus::OfflineDraft
                };
                let label = if used_llm {
                    format!("Офлайн ({}) + LLM", local.engine_name)
                } else {
                    format!("Офлайн ({})", local.engine_name)
                };
                return Ok(RoutedTranscript {
                    smart_text,
                    verbatim_text: raw_verbatim,
                    stt_status: status,
                    engine_label: label,
                    used_gemini: false,
                    gemini_error: gemini_err.map(|e| e.to_string()),
                    llm_warning,
                    extracted_tasks,
                });
            }
            Ok(None) => {
                if audio_policy.offline_mode == OfflineSttMode::LocalEngine {
                    return Err(SttError::ModelNotInstalled(
                        "Не скачана ни одна локальная модель STT. Загрузите модель и её движок (.exe) в «Настройки → Запись и STT»."
                            .into(),
                    ));
                }
            }
            Err(local_err) => {
                if audio_policy.offline_mode == OfflineSttMode::LocalEngine
                    || api_key.trim().is_empty()
                {
                    return Err(local_err);
                }
            }
        }
    }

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
            llm_warning: None,
            extracted_tasks: Vec::new(),
        }),
        OfflineSttMode::LocalEngine => Err(SttError::ModelNotInstalled(
            "Локальный движок STT не настроен.".into(),
        )),
        OfflineSttMode::Hybrid => Ok(RoutedTranscript {
            smart_text: "Аудио сохранено, но API-ключ Gemini и локальный движок STT не настроены. Проверьте «Настройки → Запись и STT».".into(),
            verbatim_text: String::new(),
            stt_status: SttStatus::OfflineDraft,
            engine_label: "Нет ключа Gemini".into(),
            used_gemini: false,
            gemini_error: None,
            llm_warning: None,
            extracted_tasks: Vec::new(),
        }),
    }
}
