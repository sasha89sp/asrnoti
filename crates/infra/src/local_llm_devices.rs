use crate::local_llm_catalog::find_llama_server_binary;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use voicenote_core::LocalLlmGpuBackend;

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LlamaGpuDevice {
    pub id: String,
    pub name: String,
    pub short_name: String,
    pub backend: String,
    pub score: i32,
    pub is_integrated: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LlamaStartupOutcome {
    pub offloaded_layers: Option<(u32, u32)>,
    pub active_device_id: Option<String>,
}

/// Runs `llama-server --list-devices` in `bin_dir` with a bounded timeout and
/// parses available CUDA / Vulkan / ROCm / Metal devices.
pub fn probe_llama_devices(models_dir: &Path) -> Result<Vec<LlamaGpuDevice>, String> {
    let binary = find_llama_server_binary(models_dir)
        .ok_or_else(|| "Не найден исполняемый файл llama-server.".to_string())?;
    let mut cmd = new_silent_cmd(&binary);
    if let Some(bin_dir) = binary.parent() {
        cmd.current_dir(bin_dir);
    }
    cmd.arg("--list-devices")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Ошибка запуска llama-server --list-devices: {e}"))?;

    let out_handle = child.stdout.take().map(|mut r| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = r.by_ref().take(64 * 1024).read_to_end(&mut buf);
            String::from_utf8_lossy(&buf).into_owned()
        })
    });
    let err_handle = child.stderr.take().map(|mut r| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = r.by_ref().take(64 * 1024).read_to_end(&mut buf);
            String::from_utf8_lossy(&buf).into_owned()
        })
    });

    let deadline = Instant::now() + Duration::from_secs(8);
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("Таймаут проверки GPU устройств в llama-server.".into());
                }
                std::thread::sleep(Duration::from_millis(40));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("Сбой ожидания llama-server: {e}"));
            }
        }
    };

    let stdout = out_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let stderr = err_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let combined = format!("{stdout}\n{stderr}");
    let devices = parse_llama_devices_output(&combined);

    if !status.success() && devices.is_empty() {
        let code_desc = status
            .code()
            .map(|c| format!("0x{:08X} ({c})", c as u32))
            .unwrap_or_else(|| "unknown".into());
        let tail = last_nonempty_line(&combined).unwrap_or_default();
        if tail.is_empty() {
            return Err(format!(
                "llama-server не запустился при проверке GPU (код {code_desc}). Возможно, не хватает CUDA/Vulkan DLL."
            ));
        }
        return Err(format!(
            "llama-server не запустился (код {code_desc}): {tail}"
        ));
    }

    Ok(devices)
}

/// Parses device lines from `llama-server --list-devices` output, including Vulkan `uma:` hints.
pub fn parse_llama_devices_output(raw: &str) -> Vec<LlamaGpuDevice> {
    let mut vulkan_uma_hints: HashMap<String, bool> = HashMap::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        let low = trimmed.to_ascii_lowercase();
        if let Some(rest) = low.strip_prefix("ggml_vulkan:") {
            if let Some((idx_part, tail)) = rest.split_once('=') {
                let idx_str = idx_part.trim();
                if let Ok(idx) = idx_str.parse::<usize>() {
                    if let Some((_, uma_val)) = tail.split_once("uma:") {
                        let flag = uma_val.trim().starts_with('1');
                        vulkan_uma_hints.insert(format!("Vulkan{idx}"), flag);
                    }
                }
            }
        }
    }

    let mut devices = Vec::new();
    let mut seen_ids = Vec::new();

    for line in raw.lines() {
        let trimmed = line.trim();
        let Some((id_raw, desc_raw)) = trimmed.split_once(':') else {
            continue;
        };
        let id = id_raw.trim();
        if id.is_empty() || id.contains(char::is_whitespace) {
            continue;
        }
        let Some(backend) = classify_device_backend(id) else {
            continue;
        };
        if seen_ids.iter().any(|s: &String| s.eq_ignore_ascii_case(id)) {
            continue;
        }
        let clean_name = strip_vram_parens(desc_raw.trim());
        if clean_name.is_empty() {
            continue;
        }
        let uma_hint = vulkan_uma_hints.get(id).copied();
        let (score, is_integrated) = score_gpu_device(&clean_name, uma_hint);
        seen_ids.push(id.to_string());
        devices.push(LlamaGpuDevice {
            id: id.to_string(),
            short_name: shorten_gpu_name(&clean_name),
            name: clean_name,
            backend: backend.to_string(),
            score,
            is_integrated,
        });
    }
    devices
}

/// Chooses the strongest discrete GPU for the installed backend so dual-GPU laptops
/// (e.g. Intel iGPU `Vulkan0` + NVIDIA RTX 4060 `Vulkan1`) never pick the integrated GPU.
pub fn select_best_llama_device(
    devices: &[LlamaGpuDevice],
    installed_backend: &str,
    pref: LocalLlmGpuBackend,
) -> Option<LlamaGpuDevice> {
    if pref == LocalLlmGpuBackend::Cpu || installed_backend == "cpu" || installed_backend == "none" {
        return None;
    }
    let target_backend = match installed_backend {
        "cuda" => "cuda",
        "vulkan" => "vulkan",
        _ => return None,
    };
    let matching: Vec<&LlamaGpuDevice> = devices
        .iter()
        .filter(|d| d.backend == target_backend && d.score > -100)
        .collect();
    let pool = if matching.is_empty() {
        devices.iter().filter(|d| d.score > -100).collect::<Vec<_>>()
    } else {
        matching
    };
    pool.into_iter()
        .max_by_key(|d| (i32::from(!d.is_integrated), d.score))
        .cloned()
}

pub fn shorten_gpu_name(raw: &str) -> String {
    let mut s = raw
        .replace("(R)", "")
        .replace("(TM)", "")
        .replace("(r)", "")
        .replace("(tm)", "");
    for pat in [
        "NVIDIA GeForce ",
        "NVIDIA ",
        "GeForce ",
        "AMD Radeon ",
        "AMD ",
        " Laptop GPU",
        " Graphics",
    ] {
        s = s.replace(pat, " ");
    }
    let collapsed: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = collapsed.trim();
    if trimmed.chars().count() <= 26 {
        trimmed.to_string()
    } else {
        let cut: String = trimmed.chars().take(25).collect();
        format!("{cut}…")
    }
}

pub fn parse_llama_startup_log(log_text: &str) -> LlamaStartupOutcome {
    let mut outcome = LlamaStartupOutcome::default();
    for line in log_text.lines() {
        let low = line.to_ascii_lowercase();
        if let Some(pos) = low.find("offloaded ") {
            let after = &low[pos + "offloaded ".len()..];
            if let Some(token) = after.split_whitespace().next() {
                if let Some((off_s, tot_s)) = token.split_once('/') {
                    if let (Ok(off), Ok(tot)) = (off_s.parse::<u32>(), tot_s.parse::<u32>()) {
                        outcome.offloaded_layers = Some((off, tot));
                    }
                }
            }
        }
        for needle in ["assigned to device ", "using device "] {
            if let Some(pos) = low.find(needle) {
                let raw_after = &line[pos + needle.len()..];
                if let Some(tok) = raw_after.split(|c: char| c.is_whitespace() || c == ',').next() {
                    let clean = tok.trim();
                    if classify_device_backend(clean).is_some() {
                        outcome.active_device_id = Some(clean.to_string());
                    }
                }
            }
        }
    }
    outcome
}

pub fn read_log_head(log_path: &Path) -> String {
    let Ok(mut f) = std::fs::File::open(log_path) else {
        return String::new();
    };
    let mut buf = Vec::new();
    let _ = f.by_ref().take(64 * 1024).read_to_end(&mut buf);
    String::from_utf8_lossy(&buf).into_owned()
}

pub fn resolve_actual_offload_label(
    log_path: &Path,
    ngl_arg: &str,
    base_label: &str,
    preferred_dev: Option<&LlamaGpuDevice>,
    known_devs: &[LlamaGpuDevice],
) -> (String, String) {
    if ngl_arg == "0" {
        return (base_label.to_string(), String::new());
    }
    let log_text = read_log_head(log_path);
    let outcome = parse_llama_startup_log(&log_text);
    if let Some((0, total)) = outcome.offloaded_layers {
        if total > 0 {
            return (format!("CPU (0/{total} на GPU)"), String::new());
        }
    }
    let active_dev = outcome
        .active_device_id
        .as_deref()
        .and_then(|id| known_devs.iter().find(|d| d.id.eq_ignore_ascii_case(id)))
        .or(preferred_dev);

    let gpu_short = active_dev.map(|d| d.short_name.clone()).unwrap_or_default();
    let layer_part = match outcome.offloaded_layers {
        Some((off, tot)) if off < tot && tot > 0 => format!(" ({off}/{tot} сл.)"),
        _ => {
            if ngl_arg == "24" {
                " (24 сл.)".to_string()
            } else {
                String::new()
            }
        }
    };
    let label = if gpu_short.is_empty() {
        format!("{base_label}{layer_part}")
    } else {
        format!("{base_label}{layer_part} · {gpu_short}")
    };
    (label, gpu_short)
}

pub fn last_nonempty_line(text: &str) -> Option<String> {
    text.lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(|s| {
            if s.chars().count() > 160 {
                let head: String = s.chars().take(159).collect();
                format!("{head}…")
            } else {
                s.to_string()
            }
        })
}

fn classify_device_backend(id: &str) -> Option<&'static str> {
    let low = id.to_ascii_lowercase();
    if low.starts_with("cuda") {
        Some("cuda")
    } else if low.starts_with("vulkan") {
        Some("vulkan")
    } else if low.starts_with("rocm") || low.starts_with("hip") {
        Some("rocm")
    } else if low.starts_with("metal") {
        Some("metal")
    } else if low.starts_with("sycl") {
        Some("sycl")
    } else {
        None
    }
}

fn strip_vram_parens(desc: &str) -> String {
    if let Some(idx) = desc.rfind('(') {
        let tail = &desc[idx..];
        let low_tail = tail.to_ascii_lowercase();
        if low_tail.contains("mib") || low_tail.contains("gib") || low_tail.contains("free") {
            return desc[..idx].trim().to_string();
        }
    }
    desc.trim().to_string()
}

fn score_gpu_device(name: &str, uma_hint: Option<bool>) -> (i32, bool) {
    let low = name.to_ascii_lowercase();
    if low.contains("microsoft basic render")
        || low.contains("llvmpipe")
        || low.contains("swiftshader")
        || low.contains("lavapipe")
    {
        return (-500, true);
    }
    if low.contains("nvidia")
        || low.contains("geforce")
        || low.contains("rtx")
        || low.contains("gtx")
        || low.contains("quadro")
        || low.contains("tesla")
    {
        let bonus = if low.contains("rtx") || low.contains("gtx") { 20 } else { 0 };
        return (1000 + bonus, false);
    }
    if low.contains("radeon rx") || low.contains("radeon pro") || low.contains("firepro") {
        return (800, false);
    }
    if low.contains("intel") {
        let is_discrete_arc = ["a770", "a750", "a580", "a380", "a310", "b580", "b570"]
            .iter()
            .any(|m| low.contains(m));
        if is_discrete_arc && uma_hint != Some(true) {
            return (500, false);
        }
        return (40, true);
    }
    if low.contains("amd") || low.contains("radeon") {
        let integrated = uma_hint == Some(true)
            || low.contains("radeon(tm) graphics")
            || low.contains("vega")
            || low.contains("780m")
            || low.contains("680m");
        return if integrated { (60, true) } else { (450, false) };
    }
    let integrated = uma_hint.unwrap_or(false);
    (if integrated { 80 } else { 250 }, integrated)
}

fn new_silent_cmd(binary: &Path) -> Command {
    #[cfg(target_os = "windows")]
    let cmd = {
        let mut c = Command::new(binary);
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        c.creation_flags(CREATE_NO_WINDOW);
        c
    };
    #[cfg(not(target_os = "windows"))]
    let cmd = Command::new(binary);
    cmd
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vulkan_selects_rtx_4060_over_intel_igpu_even_when_intel_is_vulkan0() {
        let sample = "\
ggml_vulkan: Found 2 Vulkan devices:
ggml_vulkan: 0 = Intel(R) Iris(R) Xe Graphics (Intel driver) | uma: 1 | fp16: 1
ggml_vulkan: 1 = NVIDIA GeForce RTX 4060 Laptop GPU (NVIDIA) | uma: 0 | fp16: 1
Available devices:
  Vulkan0: Intel(R) Iris(R) Xe Graphics (16256 MiB, 16256 MiB free)
  Vulkan1: NVIDIA GeForce RTX 4060 Laptop GPU (8188 MiB, 7800 MiB free)
";
        let devs = parse_llama_devices_output(sample);
        assert_eq!(devs.len(), 2);
        assert!(devs[0].is_integrated);
        assert!(!devs[1].is_integrated);

        let best = select_best_llama_device(&devs, "vulkan", LocalLlmGpuBackend::Auto).unwrap();
        assert_eq!(best.id, "Vulkan1");
        assert_eq!(best.short_name, "RTX 4060");
    }

    #[test]
    fn vulkan_skips_intel_arc_igpu_via_uma_or_name_in_favor_of_rtx() {
        let sample = "\
Available devices:
  Vulkan0: Intel(R) Arc(TM) Graphics (16256 MiB, 15000 MiB free)
  Vulkan1: NVIDIA GeForce RTX 4060 Laptop GPU (8188 MiB, 7900 MiB free)
";
        let devs = parse_llama_devices_output(sample);
        let best = select_best_llama_device(&devs, "vulkan", LocalLlmGpuBackend::Vulkan).unwrap();
        assert_eq!(best.id, "Vulkan1");
        assert_eq!(best.short_name, "RTX 4060");
    }

    #[test]
    fn cuda_picks_cuda_device_and_cpu_returns_none() {
        let sample = "Available devices:\n  CUDA0: NVIDIA GeForce RTX 4060 Laptop GPU (8188 MiB, 7900 MiB free)\n";
        let devs = parse_llama_devices_output(sample);
        let cuda_best = select_best_llama_device(&devs, "cuda", LocalLlmGpuBackend::Auto).unwrap();
        assert_eq!(cuda_best.id, "CUDA0");
        assert!(select_best_llama_device(&devs, "cuda", LocalLlmGpuBackend::Cpu).is_none());
    }

    #[test]
    fn parses_offloaded_layers_and_device_from_startup_log() {
        let log = "\
llm_load_tensors: ggml_backend_cuda_buffer_type: assigned to device CUDA0
llm_load_tensors: offloaded 29/29 layers to GPU
";
        let parsed = parse_llama_startup_log(log);
        assert_eq!(parsed.offloaded_layers, Some((29, 29)));
        assert_eq!(parsed.active_device_id.as_deref(), Some("CUDA0"));
    }
}
