use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use voicenote_core::{is_vision_capable_model, LocalLlmConfig, LocalLlmProvider};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalLlmModelInfo {
    pub id: String,
    pub display_name: String,
    pub size_mb: u32,
    pub installed_bytes: u64,
    pub download_url: String,
    pub mmproj_url: String,
    pub mmproj_path: String,
    pub supports_vision: bool,
    pub ctx_tokens: u32,
    pub installed: bool,
    pub gguf_path: String,
    pub recommended_badge: String,
}

pub fn default_local_llm_catalog() -> Vec<LocalLlmModelInfo> {
    vec![
        LocalLlmModelInfo {
            id: "qwen3.5-4b-q4".into(),
            display_name: "Qwen 3.5 · 4B Q4_K_M (Фото+Текст · быстрая)".into(),
            size_mb: 3350,
            installed_bytes: 0,
            download_url: "https://huggingface.co/unsloth/Qwen3.5-4B-GGUF/resolve/main/Qwen3.5-4B-Q4_K_M.gguf".into(),
            mmproj_url: "https://huggingface.co/unsloth/Qwen3.5-4B-GGUF/resolve/main/mmproj-BF16.gguf".into(),
            mmproj_path: String::new(),
            supports_vision: true,
            ctx_tokens: 16384,
            installed: false,
            gguf_path: String::new(),
            recommended_badge: "Рекомендуемая · Фото+Текст".into(),
        },
        LocalLlmModelInfo {
            id: "qwen3.5-4b-q8".into(),
            display_name: "Qwen 3.5 · 4B Q8_0 (Фото+Текст · макс. точность 4B)".into(),
            size_mb: 5150,
            installed_bytes: 0,
            download_url: "https://huggingface.co/unsloth/Qwen3.5-4B-GGUF/resolve/main/Qwen3.5-4B-Q8_0.gguf".into(),
            mmproj_url: "https://huggingface.co/unsloth/Qwen3.5-4B-GGUF/resolve/main/mmproj-BF16.gguf".into(),
            mmproj_path: String::new(),
            supports_vision: true,
            ctx_tokens: 16384,
            installed: false,
            gguf_path: String::new(),
            recommended_badge: "Точная 4B · Фото+Текст".into(),
        },
        LocalLlmModelInfo {
            id: "qwen3.5-9b-q4".into(),
            display_name: "Qwen 3.5 · 9B Q4_K_M (Фото+Текст · сложные списки и таблицы)".into(),
            size_mb: 6300,
            installed_bytes: 0,
            download_url: "https://huggingface.co/unsloth/Qwen3.5-9B-GGUF/resolve/main/Qwen3.5-9B-Q4_K_M.gguf".into(),
            mmproj_url: "https://huggingface.co/unsloth/Qwen3.5-9B-GGUF/resolve/main/mmproj-BF16.gguf".into(),
            mmproj_path: String::new(),
            supports_vision: true,
            ctx_tokens: 16384,
            installed: false,
            gguf_path: String::new(),
            recommended_badge: "Макс. качество · Фото+Текст".into(),
        },
        LocalLlmModelInfo {
            id: "qwen2.5-vl-3b-instruct-q4".into(),
            display_name: "Qwen 2.5 VL · 3B (Фото+Текст · чеки/PDF)".into(),
            size_mb: 2550,
            installed_bytes: 0,
            download_url: "https://huggingface.co/ggml-org/Qwen2.5-VL-3B-Instruct-GGUF/resolve/main/Qwen2.5-VL-3B-Instruct-Q4_K_M.gguf".into(),
            mmproj_url: "https://huggingface.co/ggml-org/Qwen2.5-VL-3B-Instruct-GGUF/resolve/main/mmproj-Qwen2.5-VL-3B-Instruct-Q8_0.gguf".into(),
            mmproj_path: String::new(),
            supports_vision: true,
            ctx_tokens: 8192,
            installed: false,
            gguf_path: String::new(),
            recommended_badge: "Фото+Текст".into(),
        },
        LocalLlmModelInfo {
            id: "gemma-3-4b-it-q4".into(),
            display_name: "Gemma 3 · 4B Vision (Фото+Текст · быстрая)".into(),
            size_mb: 3250,
            installed_bytes: 0,
            download_url: "https://huggingface.co/ggml-org/gemma-3-4b-it-GGUF/resolve/main/gemma-3-4b-it-Q4_K_M.gguf".into(),
            mmproj_url: "https://huggingface.co/ggml-org/gemma-3-4b-it-GGUF/resolve/main/mmproj-model-f16.gguf".into(),
            mmproj_path: String::new(),
            supports_vision: true,
            ctx_tokens: 8192,
            installed: false,
            gguf_path: String::new(),
            recommended_badge: "Фото+Текст".into(),
        },
        LocalLlmModelInfo {
            id: "qwen2.5-1.5b-instruct-q4".into(),
            display_name: "Qwen 2.5 · 1.5B Instruct (Q4_K_M · Быстрая · RU/EN)".into(),
            size_mb: 1050,
            installed_bytes: 0,
            download_url: "https://huggingface.co/Qwen/Qwen2.5-1.5B-Instruct-GGUF/resolve/main/qwen2.5-1.5b-instruct-q4_k_m.gguf".into(),
            mmproj_url: String::new(),
            mmproj_path: String::new(),
            supports_vision: false,
            ctx_tokens: 8192,
            installed: false,
            gguf_path: String::new(),
            recommended_badge: "Рекомендуемая".into(),
        },
        LocalLlmModelInfo {
            id: "qwen2.5-3b-instruct-q4".into(),
            display_name: "Qwen 2.5 · 3B Instruct (Q4_K_M · Точнее для RU)".into(),
            size_mb: 1980,
            installed_bytes: 0,
            download_url: "https://huggingface.co/Qwen/Qwen2.5-3B-Instruct-GGUF/resolve/main/qwen2.5-3b-instruct-q4_k_m.gguf".into(),
            mmproj_url: String::new(),
            mmproj_path: String::new(),
            supports_vision: false,
            ctx_tokens: 8192,
            installed: false,
            gguf_path: String::new(),
            recommended_badge: "Высокое качество".into(),
        },
        LocalLlmModelInfo {
            id: "gemma-3-1b-it-q4".into(),
            display_name: "Gemma 3 · 1B-IT (Q4_K_M · Ультра-лёгкая)".into(),
            size_mb: 810,
            installed_bytes: 0,
            download_url: "https://huggingface.co/unsloth/gemma-3-1b-it-GGUF/resolve/main/gemma-3-1b-it-Q4_K_M.gguf".into(),
            mmproj_url: String::new(),
            mmproj_path: String::new(),
            supports_vision: false,
            ctx_tokens: 8192,
            installed: false,
            gguf_path: String::new(),
            recommended_badge: "Лёгкая".into(),
        },
        LocalLlmModelInfo {
            id: "llama-3.2-1b-instruct-q4".into(),
            display_name: "Llama 3.2 · 1B Instruct (Q4_K_M · Минимальный ОЗУ)".into(),
            size_mb: 805,
            installed_bytes: 0,
            download_url: "https://huggingface.co/bartowski/Llama-3.2-1B-Instruct-GGUF/resolve/main/Llama-3.2-1B-Instruct-Q4_K_M.gguf".into(),
            mmproj_url: String::new(),
            mmproj_path: String::new(),
            supports_vision: false,
            ctx_tokens: 8192,
            installed: false,
            gguf_path: String::new(),
            recommended_badge: "Базовая".into(),
        },
    ]
}

pub fn llm_models_root(models_dir: &Path) -> PathBuf {
    models_dir.join("llm")
}

/// Lists curated `.gguf` models plus any custom downloaded models in `UserData/models/llm/`.
pub fn list_local_llm_models(models_dir: &Path, custom_gguf_path: &str) -> Vec<LocalLlmModelInfo> {
    let mut list = default_local_llm_catalog();
    let root = llm_models_root(models_dir);
    let mut known_ids = HashSet::new();

    for item in &mut list {
        known_ids.insert(item.id.clone());
        let dir = root.join(&item.id);
        if let Some((path, bytes)) = find_largest_gguf_in_dir(&dir) {
            let mmproj = find_mmproj_in_dir(&dir);
            let mmproj_ok = item.mmproj_url.is_empty() || mmproj.is_some();
            item.installed = mmproj_ok;
            item.installed_bytes = bytes + mmproj.as_ref().and_then(|p| p.metadata().ok()).map(|m| m.len()).unwrap_or(0);
            item.gguf_path = path.to_string_lossy().into_owned();
            if let Some(mp) = mmproj {
                item.mmproj_path = mp.to_string_lossy().into_owned();
            }
        }
    }

    if let Ok(entries) = fs::read_dir(&root) {
        let mut custom_entries: Vec<LocalLlmModelInfo> = Vec::new();
        for entry in entries.flatten() {
            let dir = entry.path();
            if !dir.is_dir() {
                continue;
            }
            let Some(id) = dir.file_name().and_then(|n| n.to_str()).map(str::to_string) else {
                continue;
            };
            if id.starts_with('_') || known_ids.contains(&id) {
                continue;
            }
            if let Some((path, bytes)) = find_largest_gguf_in_dir(&dir) {
                let mmproj = find_mmproj_in_dir(&dir);
                let has_vision = mmproj.is_some() || is_vision_capable_model(&id);
                let fname = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(&id)
                    .to_string();
                custom_entries.push(LocalLlmModelInfo {
                    id,
                    display_name: format!("Своя GGUF · {fname}"),
                    size_mb: (bytes / (1024 * 1024)).max(1) as u32,
                    installed_bytes: bytes,
                    download_url: String::new(),
                    mmproj_url: String::new(),
                    mmproj_path: mmproj.map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
                    supports_vision: has_vision,
                    ctx_tokens: 8192,
                    installed: true,
                    gguf_path: path.to_string_lossy().into_owned(),
                    recommended_badge: if has_vision { "Фото+Текст" } else { "Загружена" }.into(),
                });
            }
        }
        custom_entries.sort_by(|a, b| a.id.cmp(&b.id));
        list.extend(custom_entries);
    }

    let trimmed_custom = custom_gguf_path.trim();
    if !trimmed_custom.is_empty() {
        let p = Path::new(trimmed_custom);
        if let Ok(meta) = p.metadata() {
            if meta.is_file() && meta.len() >= 1024 * 1024 {
                let mmproj = p.parent().and_then(find_mmproj_in_dir);
                let fname = p
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("custom.gguf");
                let has_vision = mmproj.is_some() || is_vision_capable_model(fname);
                list.push(LocalLlmModelInfo {
                    id: "custom".into(),
                    display_name: format!("Локальный файл · {fname}"),
                    size_mb: (meta.len() / (1024 * 1024)).max(1) as u32,
                    installed_bytes: meta.len(),
                    download_url: String::new(),
                    mmproj_url: String::new(),
                    mmproj_path: mmproj.map(|m| m.to_string_lossy().into_owned()).unwrap_or_default(),
                    supports_vision: has_vision,
                    ctx_tokens: 8192,
                    installed: true,
                    gguf_path: trimmed_custom.to_string(),
                    recommended_badge: "Свой путь".into(),
                });
            }
        }
    }

    list
}

/// Resolves the `.gguf` file path (and optional `--mmproj` path) to load into `llama-server`.
pub fn resolve_active_gguf_and_mmproj(
    models_dir: &Path,
    cfg: &LocalLlmConfig,
) -> Option<(PathBuf, Option<PathBuf>)> {
    let gguf = resolve_active_gguf_path(models_dir, cfg)?;
    let mmproj = gguf.parent().and_then(find_mmproj_in_dir);
    Some((gguf, mmproj))
}

/// Resolves the `.gguf` file path to load into `llama-server`.
pub fn resolve_active_gguf_path(models_dir: &Path, cfg: &LocalLlmConfig) -> Option<PathBuf> {
    if cfg.provider == LocalLlmProvider::ExternalApi {
        return None;
    }
    if cfg.active_model_id == "custom" && !cfg.custom_gguf_path.trim().is_empty() {
        let p = PathBuf::from(cfg.custom_gguf_path.trim());
        if p.is_file() && is_gguf_file(&p) {
            return Some(p);
        }
    }
    let root = llm_models_root(models_dir);
    if !cfg.active_model_id.trim().is_empty() && cfg.active_model_id != "custom" {
        if let Some((path, _)) = find_largest_gguf_in_dir(&root.join(cfg.active_model_id.trim())) {
            return Some(path);
        }
    }
    if !cfg.custom_gguf_path.trim().is_empty() {
        let p = PathBuf::from(cfg.custom_gguf_path.trim());
        if p.is_file() && is_gguf_file(&p) {
            return Some(p);
        }
    }
    list_local_llm_models(models_dir, &cfg.custom_gguf_path)
        .into_iter()
        .find(|m| m.installed && !m.gguf_path.is_empty())
        .map(|m| PathBuf::from(m.gguf_path))
}

pub fn find_llama_server_binary(models_dir: &Path) -> Option<PathBuf> {
    let exe = if cfg!(target_os = "windows") {
        "llama-server.exe"
    } else {
        "llama-server"
    };
    for candidate in [models_dir.join("bin").join(exe), models_dir.join(exe)] {
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    let path_var = std::env::var_os("PATH")?;
    std::env::split_paths(&path_var)
        .map(|d| d.join(exe))
        .find(|p| p.is_file())
}

pub fn is_gguf_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("gguf"))
        .unwrap_or(false)
}

fn is_mmproj_filename(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .map(|n| n.to_ascii_lowercase().starts_with("mmproj"))
        .unwrap_or(false)
}

pub fn find_mmproj_in_dir(dir: &Path) -> Option<PathBuf> {
    let entries = fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_file() && is_gguf_file(&p) && is_mmproj_filename(&p) {
            let len = p.metadata().map(|m| m.len()).unwrap_or(0);
            if len >= 1024 * 1024 {
                return Some(p);
            }
        }
    }
    None
}

pub fn find_largest_gguf_in_dir(dir: &Path) -> Option<(PathBuf, u64)> {
    let entries = fs::read_dir(dir).ok()?;
    let mut best: Option<(PathBuf, u64)> = None;
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_file() && is_gguf_file(&p) && !is_mmproj_filename(&p) {
            let len = p.metadata().map(|m| m.len()).unwrap_or(0);
            if len >= 1024 * 1024 && best.as_ref().map(|(_, b)| len > *b).unwrap_or(true) {
                best = Some((p, len));
            }
        }
    }
    best
}

pub fn sanitize_llm_model_id(raw: &str) -> String {
    let clean: String = raw
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = clean.trim_matches(|c| c == '.' || c == '-');
    if trimmed.is_empty() {
        "custom-gguf".into()
    } else {
        trimmed.chars().take(64).collect()
    }
}
