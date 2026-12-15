use crate::local_llm_gpu::has_nvidia_gpu_windows;
use serde_json::Value;
use voicenote_core::LocalLlmGpuBackend;

#[derive(Debug, Clone)]
pub struct LlamaInstallPlan {
    pub backend_tag: &'static str,
    pub main_name: String,
    pub main_url: String,
    pub extra_name: Option<String>,
    pub extra_url: Option<String>,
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
        // Check `cudart-*` BEFORE filtering by `cuda`, because `llama.cpp` often names
        // CUDA runtime packs `cudart-llama-bin-win-cu12.4-x64.zip` (with `cu12`, without `"cuda"`).
        if low.starts_with("cudart-") || low.contains("cudart-llama") {
            if low.contains("cu1") || low.contains("cuda") {
                cudarts.push((orig.to_string(), url.to_string()));
            }
            continue;
        }
        if !low.contains("cuda") {
            continue;
        }
        let score = if low.contains("12.4") {
            100
        } else if low.contains("cu12") || low.contains("cuda-12") {
            92
        } else if low.contains("cu13") || low.contains("cuda-13") {
            86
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
                || (main_low.contains("13.1") && nl.contains("13.1"))
                || ((main_low.contains("cu12") || main_low.contains("cuda-12"))
                    && (nl.contains("cu12") || nl.contains("cuda-12")))
                || ((main_low.contains("cu13") || main_low.contains("cuda-13"))
                    && (nl.contains("cu13") || nl.contains("cuda-13")))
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn find_cuda_plan_pairs_cudart_cu12_without_cuda_word() {
        let rel = json!({
            "assets": [
                { "name": "llama-b4900-bin-win-cuda-12.4-x64.zip", "browser_download_url": "https://example.com/main.zip" },
                { "name": "cudart-llama-bin-win-cu12.4-x64.zip", "browser_download_url": "https://example.com/cudart.zip" },
                { "name": "llama-b4900-bin-win-vulkan-x64.zip", "browser_download_url": "https://example.com/vk.zip" }
            ]
        });
        let plan = find_cuda_plan(&rel).expect("cuda plan");
        assert_eq!(plan.main_name, "llama-b4900-bin-win-cuda-12.4-x64.zip");
        assert_eq!(plan.extra_name.as_deref(), Some("cudart-llama-bin-win-cu12.4-x64.zip"));
    }
}
