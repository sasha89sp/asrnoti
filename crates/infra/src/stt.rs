use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum SttError {
    #[error("Invalid endpoint URL (only http:// and https:// are allowed): {0}")]
    InvalidUrl(String),
    #[error("Invalid proxy URL (expected http://, https://, or socks5://): {0}")]
    InvalidProxy(String),
    #[error("Offline model not installed: {0}")]
    ModelNotInstalled(String),
    #[error("{0}")]
    EngineFailure(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SttEngineKind {
    GeminiApi,
    SherpaOnnxGigaAm,
    SherpaOnnxParakeet,
    WhisperLargeV3Turbo,
    Vosk,
    OsSystem,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OfflineModelInfo {
    pub id: String,
    pub engine: SttEngineKind,
    pub display_name: String,
    pub language_hint: String,
    pub size_mb: u32,
    pub installed_bytes: u64,
    pub download_url: String,
    pub installed: bool,
    pub runner_installed: bool,
    pub expected_binary: String,
    pub download_progress_pct: u8,
}

pub fn expected_binary_for_engine(engine: SttEngineKind) -> &'static str {
    let is_win = cfg!(target_os = "windows");
    match engine {
        SttEngineKind::SherpaOnnxGigaAm | SttEngineKind::SherpaOnnxParakeet => {
            if is_win { "sherpa-onnx-offline.exe" } else { "sherpa-onnx-offline" }
        }
        SttEngineKind::WhisperLargeV3Turbo => {
            if is_win { "whisper-cli.exe" } else { "whisper-cli" }
        }
        SttEngineKind::Vosk => {
            if is_win { "vosk-transcriber.exe" } else { "vosk-transcriber" }
        }
        SttEngineKind::GeminiApi | SttEngineKind::OsSystem => "",
    }
}

pub fn default_offline_models_catalog() -> Vec<OfflineModelInfo> {
    vec![
        OfflineModelInfo {
            id: "sherpa-gigaam-v2-ru".into(),
            engine: SttEngineKind::SherpaOnnxGigaAm,
            display_name: "Sherpa-ONNX · GigaAM v2 (RU)".into(),
            language_hint: "ru".into(),
            size_mb: 245,
            installed_bytes: 0,
            download_url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-nemo-ctc-giga-am-v2-russian-2025-04-19.tar.bz2".into(),
            installed: false,
            runner_installed: false,
            expected_binary: expected_binary_for_engine(SttEngineKind::SherpaOnnxGigaAm).into(),
            download_progress_pct: 0,
        },
        OfflineModelInfo {
            id: "sherpa-parakeet-zipformer".into(),
            engine: SttEngineKind::SherpaOnnxParakeet,
            display_name: "Sherpa-ONNX · Parakeet / Zipformer (EN/Multi)".into(),
            language_hint: "en/multi".into(),
            size_mb: 310,
            installed_bytes: 0,
            download_url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8.tar.bz2".into(),
            installed: false,
            runner_installed: false,
            expected_binary: expected_binary_for_engine(SttEngineKind::SherpaOnnxParakeet).into(),
            download_progress_pct: 0,
        },
        OfflineModelInfo {
            id: "whisper-large-v3-turbo-q5".into(),
            engine: SttEngineKind::WhisperLargeV3Turbo,
            display_name: "whisper.cpp · large-v3-turbo (Q5)".into(),
            language_hint: "multi".into(),
            size_mb: 574,
            installed_bytes: 0,
            download_url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-turbo-q5_0.bin".into(),
            installed: false,
            runner_installed: false,
            expected_binary: expected_binary_for_engine(SttEngineKind::WhisperLargeV3Turbo).into(),
            download_progress_pct: 0,
        },
        OfflineModelInfo {
            id: "vosk-model-small-ru".into(),
            engine: SttEngineKind::Vosk,
            display_name: "Vosk · small-ru (лёгкий)".into(),
            language_hint: "ru".into(),
            size_mb: 48,
            installed_bytes: 0,
            download_url: "https://alphacephei.com/vosk/models/vosk-model-small-ru-0.22.zip".into(),
            installed: false,
            runner_installed: false,
            expected_binary: expected_binary_for_engine(SttEngineKind::Vosk).into(),
            download_progress_pct: 0,
        },
        OfflineModelInfo {
            id: "os-system-stt".into(),
            engine: SttEngineKind::OsSystem,
            display_name: "Системный движок ОС (Windows / Android)".into(),
            language_hint: "system".into(),
            size_mb: 0,
            installed_bytes: 0,
            download_url: String::new(),
            installed: true,
            runner_installed: false,
            expected_binary: String::new(),
            download_progress_pct: 100,
        },
    ]
}

#[derive(Debug, Clone)]
pub struct SttRequest {
    pub audio_bytes: Vec<u8>,
    pub mime_type: String,
    pub mode: String,
    pub custom_dictionary: String,
    pub include_timestamps: bool,
}

#[derive(Debug, Clone)]
pub struct SttResult {
    pub smart_text: String,
    pub verbatim_text: String,
    pub engine: SttEngineKind,
}

pub trait SttEngine: Send + Sync {
    fn kind(&self) -> SttEngineKind;
    fn is_available(&self) -> bool;
    fn transcribe(&self, request: &SttRequest) -> Result<SttResult, SttError>;
}

const DEFAULT_GEMINI_BASE_URL: &str = "https://generativelanguage.googleapis.com";

/// Builds and validates the Gemini REST generateContent URL respecting optional custom Base URL.
pub fn build_gemini_endpoint_url(custom_base_url: &str, model: &str) -> Result<String, SttError> {
    let base = if custom_base_url.trim().is_empty() {
        DEFAULT_GEMINI_BASE_URL
    } else {
        custom_base_url.trim().trim_end_matches('/')
    };
    if !(base.starts_with("https://") || base.starts_with("http://")) {
        return Err(SttError::InvalidUrl(base.to_string()));
    }
    let clean_model = model.trim().trim_start_matches("models/");
    if clean_model.is_empty() || clean_model.contains('/') || clean_model.contains("..") {
        return Err(SttError::InvalidUrl(model.to_string()));
    }
    Ok(format!("{base}/v1beta/models/{clean_model}:generateContent"))
}

pub fn validate_proxy_url(proxy_url: &str) -> Result<(), SttError> {
    let trimmed = proxy_url.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    if trimmed.starts_with("http://")
        || trimmed.starts_with("https://")
        || trimmed.starts_with("socks5://")
        || trimmed.starts_with("socks5h://")
    {
        Ok(())
    } else {
        Err(SttError::InvalidProxy(trimmed.to_string()))
    }
}

/// Resolves which offline STT model ID is currently active (user-selected if installed,
/// otherwise the first ready engine in priority order).
pub fn resolve_active_offline_model_id(models: &[OfflineModelInfo], preferred_id: &str) -> String {
    let pref = preferred_id.trim();
    if !pref.is_empty() {
        if let Some(m) = models.iter().find(|m| m.id == pref && m.installed) {
            return m.id.clone();
        }
    }
    models
        .iter()
        .find(|m| m.installed && m.runner_installed)
        .or_else(|| models.iter().find(|m| m.installed))
        .map(|m| m.id.clone())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_default_and_custom_gemini_urls() {
        let def = build_gemini_endpoint_url("", "gemini-3.5-transcribe").unwrap();
        assert_eq!(
            def,
            "https://generativelanguage.googleapis.com/v1beta/models/gemini-3.5-transcribe:generateContent"
        );
        assert!(build_gemini_endpoint_url("file:///etc/passwd", "gemini-4-hydrogen").is_err());
    }

    #[test]
    fn resolves_preferred_or_priority_offline_stt_model() {
        let mut cat = default_offline_models_catalog();
        cat[0].installed = true;
        cat[0].runner_installed = true;
        cat[2].installed = true;
        cat[2].runner_installed = true;
        assert_eq!(resolve_active_offline_model_id(&cat, ""), "sherpa-gigaam-v2-ru");
        assert_eq!(
            resolve_active_offline_model_id(&cat, "whisper-large-v3-turbo-q5"),
            "whisper-large-v3-turbo-q5"
        );
        assert_eq!(
            resolve_active_offline_model_id(&cat, "missing-id"),
            "sherpa-gigaam-v2-ru"
        );
    }
}
