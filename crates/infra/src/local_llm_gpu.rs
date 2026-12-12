use crate::local_llm_catalog::find_llama_server_binary;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::path::Path;
use voicenote_core::LocalLlmGpuBackend;

const BACKEND_META_FILE: &str = "llama_backend.json";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LlamaBackendMeta {
    pub installed_backend: String,
    pub asset_name: String,
    #[serde(default)]
    pub extra_asset_name: String,
}

#[derive(Debug, Clone)]
pub struct LlamaInstallPlan {
    pub backend_tag: &'static str,
    pub main_name: String,
    pub main_url: String,
    pub extra_name: Option<String>,
    pub extra_url: Option<String>,
}

/// Fast zero-subprocess check on Windows for NVIDIA CUDA driver (`nvcuda.dll`).
pub fn has_nvidia_gpu_windows() -> bool {
    #[cfg(target_os = "windows")]
    {
        let sys_root = std::env::var_os("SystemRoot")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from(r"C:\Windows"));
        sys_root.join("System32").join("nvcuda.dll").is_file()
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

/// Fast zero-subprocess check on Windows for Vulkan runtime (`vulkan-1.dll`).
pub fn has_vulkan_windows() -> bool {
    #[cfg(target_os = "windows")]
    {
        let sys_root = std::env::var_os("SystemRoot")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from(r"C:\Windows"));
        sys_root.join("System32").join("vulkan-1.dll").is_file()
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

pub fn desired_backend_tag(pref: LocalLlmGpuBackend) -> &'static str {
    match pref {
        LocalLlmGpuBackend::Auto => {
            if has_nvidia_gpu_windows() {
                "cuda"
            } else if has_vulkan_windows() {
                "vulkan"
            } else {
                "cpu"
            }
        }
        LocalLlmGpuBackend::Cuda => "cuda",
        LocalLlmGpuBackend::Vulkan => "vulkan",
        LocalLlmGpuBackend::Cpu => "cpu",
    }
}

/// Detects which llama.cpp backend is currently installed in `UserData/models/bin/`.
pub fn detect_installed_llama_backend(models_dir: &Path) -> &'static str {
    let Some(exe) = find_llama_server_binary(models_dir) else {
        return "none";
    };
    let bin_dir = exe.parent().unwrap_or(models_dir);
    if let Ok(entries) = fs::read_dir(bin_dir) {
        let mut has_cuda = false;
        let mut has_vulkan = false;
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if name.starts_with("ggml-cuda") || name.starts_with("cublas") {
                has_cuda = true;
            } else if name.starts_with("ggml-vulkan") {
                has_vulkan = true;
            }
        }
        if has_cuda {
            return "cuda";
        }
        if has_vulkan {
            return "vulkan";
        }
    }
    let meta_path = bin_dir.join(BACKEND_META_FILE);
    if let Ok(raw) = fs::read_to_string(meta_path) {
        if let Ok(meta) = serde_json::from_str::<LlamaBackendMeta>(&raw) {
            match meta.installed_backend.as_str() {
                "cuda" => return "cuda",
                "vulkan" => return "vulkan",
                "cpu" => return "cpu",
                _ => {}
            }
        }
    }
    "cpu"
}

pub fn save_installed_backend_meta(bin_dir: &Path, plan: &LlamaInstallPlan) {
    let meta = LlamaBackendMeta {
        installed_backend: plan.backend_tag.to_string(),
        asset_name: plan.main_name.clone(),
        extra_asset_name: plan.extra_name.clone().unwrap_or_default(),
    };
    if let Ok(json) = serde_json::to_string_pretty(&meta) {
        let _ = fs::write(bin_dir.join(BACKEND_META_FILE), json);
    }
}

/// Removes stale `llama-server` & `ggml*/cuda*` DLLs before reinstalling/switching backend
/// while preserving Whisper/Sherpa/ONNX binaries that share `UserData/models/bin/`.
pub fn cleanup_old_llama_files(bin_dir: &Path) {
    let Ok(entries) = fs::read_dir(bin_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_file() {
            continue;
        }
        let low = p
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let is_llama_artifact = low == "llama-server.exe"
            || low == BACKEND_META_FILE
            || (low.ends_with(".dll")
                && (low.starts_with("llama")
                    || low.starts_with("ggml")
                    || low.starts_with("mtmd")
                    || low.starts_with("cudart")
                    || low.starts_with("cublas")
                    || low.starts_with("cusolver")
                    || low.starts_with("cufft")
                    || low.starts_with("curand")
                    || low.starts_with("nvrtc")));
        if is_llama_artifact {
            let _ = fs::remove_file(p);
        }
    }
}

pub fn needs_backend_reinstall(models_dir: &Path, pref: LocalLlmGpuBackend) -> bool {
    let installed = detect_installed_llama_backend(models_dir);
    if installed == "none" {
        return false;
    }
    match pref {
        LocalLlmGpuBackend::Cuda => installed != "cuda",
        LocalLlmGpuBackend::Vulkan => installed != "vulkan",
        LocalLlmGpuBackend::Cpu => false, // CPU mode runs with -ngl 0 on any build
        LocalLlmGpuBackend::Auto => {
            (has_nvidia_gpu_windows() && installed == "cpu")
                || (!has_nvidia_gpu_windows() && has_vulkan_windows() && installed == "cpu")
        }
    }
}

pub fn describe_installed_backend_badge(models_dir: &Path, pref: LocalLlmGpuBackend) -> String {
    let installed = detect_installed_llama_backend(models_dir);
    if installed == "none" {
        return match desired_backend_tag(pref) {
            "cuda" => "Не установлен (реком. CUDA GPU)".into(),
            "vulkan" => "Не установлен (реком. Vulkan GPU)".into(),
            _ => "Не установлен".into(),
        };
    }
    match (pref, installed) {
        (LocalLlmGpuBackend::Cpu, _) => "Режим CPU (-ngl 0)".into(),
        (LocalLlmGpuBackend::Cuda, "cuda") => "GPU · NVIDIA CUDA готов".into(),
        (LocalLlmGpuBackend::Cuda, other) => {
            format!("На диске: {} — нажмите «Переустановить под CUDA»", other.to_uppercase())
        }
        (LocalLlmGpuBackend::Vulkan, "vulkan") => "GPU · Vulkan готов".into(),
        (LocalLlmGpuBackend::Vulkan, other) => {
            format!("На диске: {} — нажмите «Переустановить под Vulkan»", other.to_uppercase())
        }
        (LocalLlmGpuBackend::Auto, "cuda") => "Авто: GPU NVIDIA CUDA".into(),
        (LocalLlmGpuBackend::Auto, "vulkan") => "Авто: GPU Vulkan".into(),
        (LocalLlmGpuBackend::Auto, "cpu") => {
            if has_nvidia_gpu_windows() {
                "Установлен CPU · нажмите «Обновить для GPU»".into()
            } else {
                "Режим CPU".into()
            }
        }
        _ => format!("Бэкенд: {installed}"),
    }
}

pub fn select_install_plans_for_release(
    release: &Value,
    pref: LocalLlmGpuBackend,
) -> Vec<LlamaInstallPlan> {
    let mut plans = Vec::new();
    match pref {
        LocalLlmGpuBackend::Cuda => {
            if let Some(p) = find_cuda_plan(release) {
                plans.push(p);
            }
        }
        LocalLlmGpuBackend::Vulkan => {
            if let Some(p) = find_vulkan_plan(release) {
                plans.push(p);
            }
        }
        LocalLlmGpuBackend::Cpu => {
            if let Some(p) = find_cpu_plan(release) {
                plans.push(p);
            }
        }
        LocalLlmGpuBackend::Auto => {
            if has_nvidia_gpu_windows() {
                if let Some(p) = find_cuda_plan(release) {
                    plans.push(p);
                }
            }
            if let Some(p) = find_vulkan_plan(release) {
                plans.push(p);
            }
            if let Some(p) = find_cpu_plan(release) {
                plans.push(p);
            }
        }
    }
    plans
}

fn find_cuda_plan(release: &Value) -> Option<LlamaInstallPlan> {
    let assets = release.get("assets")?.as_array()?;
    let mut best_main: Option<(i32, String, String)> = None;
    let mut cudarts: Vec<(String, String)> = Vec::new();

    for asset in assets {
        let orig = asset.get("name")?.as_str()?;
        let url = asset.get("browser_download_url")?.as_str()?;
        let low = orig.to_ascii_lowercase();
        if !low.ends_with(".zip") || !low.contains("win") || !low.contains("x64") || low.contains("arm64") {
            continue;
        }
        if !low.contains("cuda") {
            continue;
        }
        if low.starts_with("cudart-") || low.contains("cudart-llama") {
            cudarts.push((orig.to_string(), url.to_string()));
            continue;
        }
        let score = if low.contains("cu12.4") || low.contains("cuda-12.4") {
            100
        } else if low.contains("cu12") || low.contains("cuda-12") {
            90
        } else {
            75
        };
        if best_main.as_ref().map(|b| score > b.0).unwrap_or(true) {
            best_main = Some((score, orig.to_string(), url.to_string()));
        }
    }

    let (_, main_name, main_url) = best_main?;
    let main_low = main_name.to_ascii_lowercase();
    let paired = cudarts
        .iter()
        .find(|(n, _)| {
            let nl = n.to_ascii_lowercase();
            (main_low.contains("12.4") && nl.contains("12.4"))
                || (main_low.contains("cu12") && nl.contains("cu12"))
        })
        .or_else(|| cudarts.first())
        .cloned();

    Some(LlamaInstallPlan {
        backend_tag: "cuda",
        main_name,
        main_url,
        extra_name: paired.as_ref().map(|(n, _)| n.clone()),
        extra_url: paired.map(|(_, u)| u),
    })
}

fn find_vulkan_plan(release: &Value) -> Option<LlamaInstallPlan> {
    let assets = release.get("assets")?.as_array()?;
    let mut best: Option<(i32, String, String)> = None;
    for asset in assets {
        let orig = asset.get("name")?.as_str()?;
        let url = asset.get("browser_download_url")?.as_str()?;
        let low = orig.to_ascii_lowercase();
        if !low.ends_with(".zip") || !low.contains("win") || !low.contains("x64") || low.contains("arm64") {
            continue;
        }
        if !low.contains("vulkan") {
            continue;
        }
        let score = if low.contains("bin-win-vulkan-x64") { 100 } else { 80 };
        if best.as_ref().map(|b| score > b.0).unwrap_or(true) {
            best = Some((score, orig.to_string(), url.to_string()));
        }
    }
    let (_, main_name, main_url) = best?;
    Some(LlamaInstallPlan {
        backend_tag: "vulkan",
        main_name,
        main_url,
        extra_name: None,
        extra_url: None,
    })
}

fn find_cpu_plan(release: &Value) -> Option<LlamaInstallPlan> {
    let assets = release.get("assets")?.as_array()?;
    let mut best: Option<(i32, String, String)> = None;
    for asset in assets {
        let orig = asset.get("name")?.as_str()?;
        let url = asset.get("browser_download_url")?.as_str()?;
        let low = orig.to_ascii_lowercase();
        if !low.ends_with(".zip") || !low.contains("win") || !low.contains("x64") {
            continue;
        }
        if low.contains("arm64")
            || low.contains("cuda")
            || low.contains("vulkan")
            || low.contains("sycl")
            || low.contains("hip")
            || low.starts_with("cudart-")
        {
            continue;
        }
        let score = if low.contains("bin-win-cpu-x64") {
            100
        } else if low.contains("bin-win-avx2-x64") {
            95
        } else if low.contains("bin-win") {
            60
        } else {
            20
        };
        if best.as_ref().map(|b| score > b.0).unwrap_or(true) {
            best = Some((score, orig.to_string(), url.to_string()));
        }
    }
    let (_, main_name, main_url) = best?;
    Some(LlamaInstallPlan {
        backend_tag: "cpu",
        main_name,
        main_url,
        extra_name: None,
        extra_url: None,
    })
}
