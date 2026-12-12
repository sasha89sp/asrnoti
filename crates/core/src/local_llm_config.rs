use crate::config::OfflineSttMode;
use serde::{Deserialize, Serialize};

fn default_true() -> bool {
    true
}

fn default_endpoint_url() -> String {
    "http://127.0.0.1:11434/v1".into()
}

fn default_external_model() -> String {
    "qwen2.5:1.5b".into()
}

fn default_active_model_id() -> String {
    "qwen2.5-1.5b-instruct-q4".into()
}

fn default_idle_unload_secs() -> u16 {
    300
}

fn default_max_context_tokens() -> u16 {
    4096
}

fn default_temperature_pct() -> u8 {
    10
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LocalLlmUsageMode {
    Off,
    OfflineFallback,
    Always,
}

impl Default for LocalLlmUsageMode {
    fn default() -> Self {
        Self::OfflineFallback
    }
}

impl LocalLlmUsageMode {
    pub fn as_key(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::OfflineFallback => "offline",
            Self::Always => "always",
        }
    }

    pub fn from_key(key: &str) -> Self {
        match key.trim().to_ascii_lowercase().as_str() {
            "off" | "disabled" | "0" => Self::Off,
            "always" | "on" | "2" => Self::Always,
            _ => Self::OfflineFallback,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LocalLlmProvider {
    EmbeddedLlamaServer,
    ExternalApi,
}

impl Default for LocalLlmProvider {
    fn default() -> Self {
        Self::EmbeddedLlamaServer
    }
}

impl LocalLlmProvider {
    pub fn as_key(self) -> &'static str {
        match self {
            Self::EmbeddedLlamaServer => "embedded",
            Self::ExternalApi => "external",
        }
    }

    pub fn from_key(key: &str) -> Self {
        match key.trim().to_ascii_lowercase().as_str() {
            "external" | "lan" | "ollama" | "api" => Self::ExternalApi,
            _ => Self::EmbeddedLlamaServer,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LocalLlmGpuBackend {
    Auto,
    Cuda,
    Vulkan,
    Cpu,
}

impl Default for LocalLlmGpuBackend {
    fn default() -> Self {
        Self::Auto
    }
}

impl LocalLlmGpuBackend {
    pub fn as_key(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Cuda => "cuda",
            Self::Vulkan => "vulkan",
            Self::Cpu => "cpu",
        }
    }

    pub fn from_key(key: &str) -> Self {
        match key.trim().to_ascii_lowercase().as_str() {
            "cuda" | "nvidia" => Self::Cuda,
            "vulkan" | "gpu" => Self::Vulkan,
            "cpu" => Self::Cpu,
            _ => Self::Auto,
        }
    }

    pub fn label_ru(self) -> &'static str {
        match self {
            Self::Auto => "Авто (CUDA → Vulkan → CPU)",
            Self::Cuda => "NVIDIA CUDA",
            Self::Vulkan => "Vulkan (GPU)",
            Self::Cpu => "Только CPU",
        }
    }
}

/// Configuration for local/LAN LLM post-processing, task extraction, summaries, and AI assistant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalLlmConfig {
    #[serde(default)]
    pub usage_mode: LocalLlmUsageMode,
    #[serde(default)]
    pub provider: LocalLlmProvider,
    #[serde(default)]
    pub gpu_backend: LocalLlmGpuBackend,
    #[serde(default = "default_endpoint_url")]
    pub endpoint_url: String,
    #[serde(default = "default_external_model")]
    pub external_model_name: String,
    #[serde(default = "default_active_model_id")]
    pub active_model_id: String,
    #[serde(default)]
    pub custom_gguf_path: String,
    #[serde(default = "default_true")]
    pub postprocess_smart_text: bool,
    #[serde(default = "default_true")]
    pub extract_tasks: bool,
    #[serde(default)]
    pub use_for_clipboard_dictation: bool,
    #[serde(default)]
    pub use_for_ai_assistant_and_summary: bool,
    #[serde(default = "default_idle_unload_secs")]
    pub idle_unload_secs: u16,
    #[serde(default = "default_max_context_tokens")]
    pub max_context_tokens: u16,
    #[serde(default = "default_temperature_pct")]
    pub temperature_pct: u8,
}

impl Default for LocalLlmConfig {
    fn default() -> Self {
        Self {
            usage_mode: LocalLlmUsageMode::OfflineFallback,
            provider: LocalLlmProvider::EmbeddedLlamaServer,
            gpu_backend: LocalLlmGpuBackend::Auto,
            endpoint_url: default_endpoint_url(),
            external_model_name: default_external_model(),
            active_model_id: default_active_model_id(),
            custom_gguf_path: String::new(),
            postprocess_smart_text: true,
            extract_tasks: true,
            use_for_clipboard_dictation: false,
            use_for_ai_assistant_and_summary: false,
            idle_unload_secs: default_idle_unload_secs(),
            max_context_tokens: default_max_context_tokens(),
            temperature_pct: default_temperature_pct(),
        }
    }
}

impl LocalLlmConfig {
    pub fn is_enabled(&self) -> bool {
        self.usage_mode != LocalLlmUsageMode::Off
    }

    pub fn should_postprocess_local_stt(
        &self,
        is_clipboard_dictation: bool,
        offline_mode: OfflineSttMode,
        gemini_failed_or_missing: bool,
    ) -> bool {
        if !self.is_enabled() || !self.postprocess_smart_text {
            return false;
        }
        if is_clipboard_dictation && !self.use_for_clipboard_dictation {
            return false;
        }
        match self.usage_mode {
            LocalLlmUsageMode::Off => false,
            LocalLlmUsageMode::Always => true,
            LocalLlmUsageMode::OfflineFallback => {
                offline_mode == OfflineSttMode::LocalEngine || gemini_failed_or_missing
            }
        }
    }

    pub fn should_extract_tasks_after_local_stt(
        &self,
        offline_mode: OfflineSttMode,
        gemini_failed_or_missing: bool,
    ) -> bool {
        if !self.is_enabled() || !self.extract_tasks {
            return false;
        }
        match self.usage_mode {
            LocalLlmUsageMode::Off => false,
            LocalLlmUsageMode::Always => true,
            LocalLlmUsageMode::OfflineFallback => {
                offline_mode == OfflineSttMode::LocalEngine || gemini_failed_or_missing
            }
        }
    }

    /// Returns true if AI Assistant / Daily Summary should execute directly via Local LLM
    /// even when a Gemini API key is configured.
    pub fn should_prefer_local_for_ai_and_summary(&self) -> bool {
        self.usage_mode == LocalLlmUsageMode::Always && self.use_for_ai_assistant_and_summary
    }

    /// Returns true if AI Assistant / Daily Summary should fall back to Local LLM
    /// when Gemini API key is missing or a network call failed.
    pub fn should_fallback_local_for_ai_and_summary(&self) -> bool {
        self.usage_mode != LocalLlmUsageMode::Off && self.use_for_ai_assistant_and_summary
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routing_rules_respect_user_toggles() {
        let mut cfg = LocalLlmConfig::default();
        assert!(cfg.should_postprocess_local_stt(false, OfflineSttMode::LocalEngine, false));
        assert!(!cfg.should_postprocess_local_stt(true, OfflineSttMode::LocalEngine, false));
        cfg.use_for_clipboard_dictation = true;
        assert!(cfg.should_postprocess_local_stt(true, OfflineSttMode::LocalEngine, false));

        cfg.usage_mode = LocalLlmUsageMode::Always;
        cfg.use_for_ai_assistant_and_summary = true;
        assert!(cfg.should_prefer_local_for_ai_and_summary());

        cfg.usage_mode = LocalLlmUsageMode::Off;
        assert!(!cfg.should_postprocess_local_stt(false, OfflineSttMode::LocalEngine, true));
        assert!(!cfg.should_fallback_local_for_ai_and_summary());
    }
}
