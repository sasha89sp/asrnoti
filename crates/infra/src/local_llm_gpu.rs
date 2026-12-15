use crate::local_llm_catalog::find_llama_server_binary;
use crate::local_llm_devices::{
    probe_llama_devices, select_best_llama_device, LlamaGpuDevice,
};
pub use crate::local_llm_plans::{select_install_plans_for_release, LlamaInstallPlan};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use voicenote_core::LocalLlmGpuBackend;

const BACKEND_META_FILE: &str = "llama_backend.json";

static GPU_PROBE_CACHE: OnceLock<Mutex<Option<(PathBuf, Vec<LlamaGpuDevice>)>>> = OnceLock::new();

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LlamaBackendMeta {
    pub installed_backend: String,
    pub asset_name: String,
    #[serde(default)]
    pub extra_asset_name: String,
    #[serde(default)]
    pub devices: Vec<LlamaGpuDevice>,
    #[serde(default)]
    pub preferred_device_id: String,
    #[serde(default)]
    pub preferred_gpu_name: String,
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

/// Checks whether CUDA runtime DLLs (`cudart64_*.dll` / `cublas64_*.dll`) exist in `bin_dir`
/// or via system `CUDA_PATH`. Prevents false-positive CUDA readiness when `cudart` was missing.
pub fn has_cuda_runtime_dlls(bin_dir: &Path) -> bool {
    if let Ok(entries) = fs::read_dir(bin_dir) {
        let mut has_cudart = false;
        let mut has_cublas = false;
        for entry in entries.flatten() {
            let low = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if low.starts_with("cudart") && low.ends_with(".dll") {
                has_cudart = true;
            } else if low.starts_with("cublas") && low.ends_with(".dll") {
                has_cublas = true;
            }
        }
        if has_cudart && has_cublas {
            return true;
        }
    }
    #[cfg(target_os = "windows")]
    {
        if let Some(cuda_path) = std::env::var_os("CUDA_PATH") {
            if Path::new(&cuda_path).join("bin").is_dir() {
                return true;
            }
        }
    }
    false
}

pub fn is_cuda_runtime_complete(models_dir: &Path) -> bool {
    let Some(exe) = find_llama_server_binary(models_dir) else {
        return false;
    };
    let bin_dir = exe.parent().unwrap_or(models_dir);
    has_cuda_runtime_dlls(bin_dir)
}

pub fn invalidate_gpu_probe_cache() {
    if let Some(lock) = GPU_PROBE_CACHE.get() {
        if let Ok(mut guard) = lock.lock() {
            *guard = None;
        }
    }
}

pub fn cache_llama_devices_in_memory(models_dir: &Path, devs: Vec<LlamaGpuDevice>) {
    let bin_dir = models_dir.join("bin");
    let cache = GPU_PROBE_CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = cache.lock() {
        *guard = Some((bin_dir, devs));
    }
}

pub fn cached_or_saved_llama_devices(models_dir: &Path) -> Vec<LlamaGpuDevice> {
    let bin_dir = models_dir.join("bin");
    let cache = GPU_PROBE_CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = cache.lock() {
        if let Some((ref dir, ref devs)) = *guard {
            if dir == &bin_dir {
                return devs.clone();
            }
        }
    }
    let meta_path = bin_dir.join(BACKEND_META_FILE);
    if let Ok(raw) = fs::read_to_string(meta_path) {
        if let Ok(meta) = serde_json::from_str::<LlamaBackendMeta>(&raw) {
            if !meta.devices.is_empty() {
                return meta.devices;
            }
        }
    }
    Vec::new()
}

pub fn has_cached_device_probe(models_dir: &Path) -> bool {
    !cached_or_saved_llama_devices(models_dir).is_empty()
}

pub fn probe_and_cache_llama_devices(models_dir: &Path) -> Vec<LlamaGpuDevice> {
    let devs = probe_llama_devices(models_dir).unwrap_or_default();
    if devs.is_empty() {
        return devs;
    }
    let bin_dir = models_dir.join("bin");
    let cache = GPU_PROBE_CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = cache.lock() {
        *guard = Some((bin_dir.clone(), devs.clone()));
    }
    let installed = detect_installed_llama_backend(models_dir);
    let best = select_best_llama_device(&devs, installed, LocalLlmGpuBackend::Auto);
    save_devices_into_meta(&bin_dir, &devs, best.as_ref());
    devs
}

pub fn resolve_preferred_device_for_run(
    models_dir: &Path,
    pref: LocalLlmGpuBackend,
) -> Option<LlamaGpuDevice> {
    let installed = detect_installed_llama_backend(models_dir);
    if pref == LocalLlmGpuBackend::Cpu || installed == "cpu" || installed == "none" {
        return None;
    }
    let mut devs = cached_or_saved_llama_devices(models_dir);
    if devs.is_empty() {
        devs = probe_and_cache_llama_devices(models_dir);
    }
    select_best_llama_device(&devs, installed, pref)
}

fn save_devices_into_meta(
    bin_dir: &Path,
    devices: &[LlamaGpuDevice],
    best: Option<&LlamaGpuDevice>,
) {
    let meta_path = bin_dir.join(BACKEND_META_FILE);
    let mut meta = fs::read_to_string(&meta_path)
        .ok()
        .and_then(|raw| serde_json::from_str::<LlamaBackendMeta>(&raw).ok())
        .unwrap_or_default();
    meta.devices = devices.to_vec();
    if let Some(d) = best {
        meta.preferred_device_id = d.id.clone();
        meta.preferred_gpu_name = d.short_name.clone();
    }
    if let Ok(json) = serde_json::to_string_pretty(&meta) {
        let _ = fs::write(meta_path, json);
    }
}

pub fn save_installed_backend_meta(
    bin_dir: &Path,
    plan: &LlamaInstallPlan,
    devices: &[LlamaGpuDevice],
    best: Option<&LlamaGpuDevice>,
) {
    let meta = LlamaBackendMeta {
        installed_backend: plan.backend_tag.to_string(),
        asset_name: plan.main_name.clone(),
        extra_asset_name: plan.extra_name.clone().unwrap_or_default(),
        devices: devices.to_vec(),
        preferred_device_id: best.map(|d| d.id.clone()).unwrap_or_default(),
        preferred_gpu_name: best.map(|d| d.short_name.clone()).unwrap_or_default(),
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
    let broken_cuda = installed == "cuda" && !is_cuda_runtime_complete(models_dir);
    match pref {
        LocalLlmGpuBackend::Cuda => installed != "cuda" || broken_cuda,
        LocalLlmGpuBackend::Vulkan => installed != "vulkan",
        LocalLlmGpuBackend::Cpu => false, // CPU mode runs with -ngl 0 on any build
        LocalLlmGpuBackend::Auto => {
            broken_cuda
                || (has_nvidia_gpu_windows() && installed == "cpu")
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
    if installed == "cuda" && pref != LocalLlmGpuBackend::Cpu && !is_cuda_runtime_complete(models_dir) {
        return "CUDA DLL неполные (нет cudart/cublas) — нажмите «Поставить под GPU»".into();
    }
    let devs = cached_or_saved_llama_devices(models_dir);
    let chosen = select_best_llama_device(&devs, installed, pref);
    let gpu_suffix = chosen
        .as_ref()
        .map(|d| {
            if d.is_integrated {
                format!(" · {} (встройка)", d.short_name)
            } else {
                format!(" · {}", d.short_name)
            }
        })
        .unwrap_or_default();

    match (pref, installed) {
        (LocalLlmGpuBackend::Cpu, _) => "Режим CPU (-ngl 0)".into(),
        (LocalLlmGpuBackend::Cuda, "cuda") => format!("GPU · NVIDIA CUDA готов{gpu_suffix}"),
        (LocalLlmGpuBackend::Cuda, other) => {
            format!("На диске: {} — нажмите «Поставить под GPU» для CUDA", other.to_uppercase())
        }
        (LocalLlmGpuBackend::Vulkan, "vulkan") => format!("GPU · Vulkan готов{gpu_suffix}"),
        (LocalLlmGpuBackend::Vulkan, other) => {
            format!("На диске: {} — нажмите «Поставить под GPU» для Vulkan", other.to_uppercase())
        }
        (LocalLlmGpuBackend::Auto, "cuda") => format!("Авто: GPU NVIDIA CUDA{gpu_suffix}"),
        (LocalLlmGpuBackend::Auto, "vulkan") => format!("Авто: GPU Vulkan{gpu_suffix}"),
        (LocalLlmGpuBackend::Auto, "cpu") => {
            if has_nvidia_gpu_windows() {
                "Установлен CPU · нажмите «Поставить под GPU»".into()
            } else {
                "Режим CPU".into()
            }
        }
        _ => format!("Бэкенд: {installed}{gpu_suffix}"),
    }
}
