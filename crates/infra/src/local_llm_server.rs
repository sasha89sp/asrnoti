use crate::local_llm_catalog::find_llama_server_binary;
use crate::local_llm_devices::{
    last_nonempty_line, read_log_head, resolve_actual_offload_label,
};
use crate::local_llm_gpu::{
    cached_or_saved_llama_devices, detect_installed_llama_backend, resolve_preferred_device_for_run,
};
use crate::stt::SttError;
use reqwest::blocking::Client;
use std::fs;
use std::net::TcpListener;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use voicenote_core::LocalLlmGpuBackend;

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

struct LlamaServerState {
    child: Option<Child>,
    port: u16,
    loaded_model_path: String,
    loaded_mmproj_path: String,
    loaded_model_name: String,
    loaded_gpu_backend: LocalLlmGpuBackend,
    active_offload_label: String,
    active_gpu_short: String,
    last_used: Instant,
}

impl Default for LlamaServerState {
    fn default() -> Self {
        Self {
            child: None,
            port: 0,
            loaded_model_path: String::new(),
            loaded_mmproj_path: String::new(),
            loaded_model_name: String::new(),
            loaded_gpu_backend: LocalLlmGpuBackend::Auto,
            active_offload_label: String::new(),
            active_gpu_short: String::new(),
            last_used: Instant::now(),
        }
    }
}

static LLAMA_SERVER: OnceLock<Mutex<LlamaServerState>> = OnceLock::new();

fn server_lock() -> &'static Mutex<LlamaServerState> {
    LLAMA_SERVER.get_or_init(|| Mutex::new(LlamaServerState::default()))
}

/// Ensures `llama-server` is running for `gguf_path` on a dedicated loopback port
/// and returns its OpenAI-compatible base URL (`http://127.0.0.1:<port>/v1`).
pub fn ensure_llama_server_running(
    models_dir: &Path,
    gguf_path: &Path,
    ctx_tokens: u16,
) -> Result<(String, String), SttError> {
    ensure_llama_server_running_with_mmproj(
        models_dir,
        gguf_path,
        None,
        ctx_tokens,
        LocalLlmGpuBackend::Auto,
    )
}

/// Ensures `llama-server` is running with optional `--mmproj` Vision projector and GPU layer offload.
pub fn ensure_llama_server_running_with_mmproj(
    models_dir: &Path,
    gguf_path: &Path,
    mmproj_path: Option<&Path>,
    ctx_tokens: u16,
    gpu_backend: LocalLlmGpuBackend,
) -> Result<(String, String), SttError> {
    let model_path_str = gguf_path.to_string_lossy().into_owned();
    let mmproj_path_str = mmproj_path
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let model_name = gguf_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("local-model.gguf")
        .to_string();

    {
        let mut guard = server_lock().lock().unwrap_or_else(|p| p.into_inner());
        if let Some(child) = guard.child.as_mut() {
            let alive = matches!(child.try_wait(), Ok(None));
            if alive
                && guard.loaded_model_path == model_path_str
                && guard.loaded_mmproj_path == mmproj_path_str
                && guard.loaded_gpu_backend == gpu_backend
                && guard.port > 0
            {
                guard.last_used = Instant::now();
                let url = format!("http://127.0.0.1:{}/v1", guard.port);
                let name = guard.loaded_model_name.clone();
                return Ok((url, name));
            }
            stop_child_locked(&mut guard);
        }
    }

    let binary = find_llama_server_binary(models_dir).ok_or_else(|| {
        SttError::ModelNotInstalled(
            "Не установлен движок llama-server.exe. Нажмите «Скачать llama-server» в настройках локальной LLM."
                .into(),
        )
    })?;

    let installed = detect_installed_llama_backend(models_dir);
    let preferred_dev = resolve_preferred_device_for_run(models_dir, gpu_backend);
    let known_devs = cached_or_saved_llama_devices(models_dir);
    let dev_id = preferred_dev.as_ref().map(|d| d.id.as_str());

    let attempts: Vec<(&'static str, Option<&str>, &'static str)> = match (gpu_backend, installed) {
        (LocalLlmGpuBackend::Cpu, _) | (_, "cpu") => vec![("0", None, "CPU")],
        (_, "cuda") => vec![
            ("99", dev_id, "GPU CUDA"),
            ("24", dev_id, "GPU CUDA"),
            ("0", None, "CPU (откат)"),
        ],
        (_, "vulkan") => vec![
            ("99", dev_id, "GPU Vulkan"),
            ("24", dev_id, "GPU Vulkan"),
            ("0", None, "CPU (откат)"),
        ],
        _ => vec![("0", None, "CPU")],
    };

    let ctx_arg = ctx_tokens.clamp(1024, 16384).to_string();
    let threads = std::thread::available_parallelism()
        .map(|n| (n.get() / 2).clamp(2, 8))
        .unwrap_or(4)
        .to_string();
    let log_path = binary
        .parent()
        .unwrap_or(models_dir)
        .join("llama-server.log");

    let mut last_err = SttError::EngineFailure("Не удалось запустить llama-server.".into());
    for (ngl, req_dev, base_label) in attempts {
        let spawn_res = try_spawn_llama_attempt(
            &binary,
            gguf_path,
            mmproj_path,
            &ctx_arg,
            &threads,
            ngl,
            req_dev,
            &log_path,
        );
        let spawn_res = match spawn_res {
            Err(LlamaAttemptError::UnknownDeviceFlag) if req_dev.is_some() => {
                try_spawn_llama_attempt(
                    &binary,
                    gguf_path,
                    mmproj_path,
                    &ctx_arg,
                    &threads,
                    ngl,
                    None,
                    &log_path,
                )
            }
            other => other,
        };

        match spawn_res {
            Ok((child, port)) => {
                let (actual_label, actual_gpu_short) = resolve_actual_offload_label(
                    &log_path,
                    ngl,
                    base_label,
                    preferred_dev.as_ref(),
                    &known_devs,
                );
                let mut guard = server_lock().lock().unwrap_or_else(|p| p.into_inner());
                stop_child_locked(&mut guard);
                guard.child = Some(child);
                guard.port = port;
                guard.loaded_model_path = model_path_str;
                guard.loaded_mmproj_path = mmproj_path_str;
                guard.loaded_model_name = model_name.clone();
                guard.loaded_gpu_backend = gpu_backend;
                guard.active_offload_label = actual_label;
                guard.active_gpu_short = actual_gpu_short;
                guard.last_used = Instant::now();
                return Ok((format!("http://127.0.0.1:{port}/v1"), model_name));
            }
            Err(LlamaAttemptError::UnknownDeviceFlag) => {
                last_err = SttError::EngineFailure("llama-server не распознал флаг --device.".into());
            }
            Err(LlamaAttemptError::Fatal(err)) => {
                last_err = err;
            }
        }
    }
    Err(last_err)
}

enum LlamaAttemptError {
    UnknownDeviceFlag,
    Fatal(SttError),
}

#[allow(clippy::too_many_arguments)]
fn try_spawn_llama_attempt(
    binary: &Path,
    gguf_path: &Path,
    mmproj_path: Option<&Path>,
    ctx_arg: &str,
    threads: &str,
    ngl_arg: &str,
    device_id: Option<&str>,
    log_path: &Path,
) -> Result<(Child, u16), LlamaAttemptError> {
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| {
        LlamaAttemptError::Fatal(SttError::EngineFailure(format!(
            "Не удалось выделить локальный порт: {e}"
        )))
    })?;
    let port = listener
        .local_addr()
        .map_err(|e| LlamaAttemptError::Fatal(SttError::EngineFailure(e.to_string())))?
        .port();
    drop(listener);

    let mut cmd = new_silent_llama_cmd(binary);
    if let Some(bin_dir) = binary.parent() {
        cmd.current_dir(bin_dir);
    }
    cmd.arg("-m").arg(gguf_path);
    if let Some(mp) = mmproj_path {
        cmd.arg("--mmproj").arg(mp);
    }
    if let Some(dev) = device_id {
        if ngl_arg != "0" {
            cmd.arg("--device").arg(dev);
        }
    }
    cmd.arg("-ngl")
        .arg(ngl_arg)
        .arg("--host")
        .arg("127.0.0.1")
        .arg("--port")
        .arg(port.to_string())
        .arg("-c")
        .arg(ctx_arg)
        .arg("-t")
        .arg(threads)
        .stdin(Stdio::null());

    if let Ok(log_file) = fs::File::create(log_path) {
        if let Ok(err_file) = log_file.try_clone() {
            cmd.stdout(Stdio::from(log_file));
            cmd.stderr(Stdio::from(err_file));
        } else {
            cmd.stdout(Stdio::null()).stderr(Stdio::from(log_file));
        }
    } else {
        cmd.stdout(Stdio::null()).stderr(Stdio::null());
    }

    let mut child = cmd.spawn().map_err(|e| {
        LlamaAttemptError::Fatal(SttError::EngineFailure(format!(
            "Ошибка запуска {}: {e}",
            binary.display()
        )))
    })?;

    let health_client = Client::builder()
        .connect_timeout(Duration::from_secs(2))
        .timeout(Duration::from_secs(3))
        .no_proxy()
        .build()
        .map_err(|e| LlamaAttemptError::Fatal(SttError::EngineFailure(e.to_string())))?;

    let health_url = format!("http://127.0.0.1:{port}/health");
    let models_url = format!("http://127.0.0.1:{port}/v1/models");
    let deadline = Instant::now() + Duration::from_secs(40);

    while Instant::now() < deadline {
        match child.try_wait() {
            Ok(Some(status)) => {
                let log_text = read_log_head(log_path);
                let low = log_text.to_ascii_lowercase();
                if device_id.is_some()
                    && (low.contains("unknown argument") || low.contains("invalid argument"))
                    && low.contains("device")
                {
                    return Err(LlamaAttemptError::UnknownDeviceFlag);
                }
                let detail = last_nonempty_line(&log_text).unwrap_or_default();
                let suffix = if detail.is_empty() {
                    String::new()
                } else {
                    format!(" Детали: {detail}")
                };
                return Err(LlamaAttemptError::Fatal(SttError::EngineFailure(format!(
                    "llama-server завершился при запуске (код {:?}, -ngl {ngl_arg}). Проверьте файл GGUF, VRAM и ОЗУ.{suffix}",
                    status.code()
                ))));
            }
            Ok(None) => {}
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(LlamaAttemptError::Fatal(SttError::EngineFailure(
                    e.to_string(),
                )));
            }
        }
        let health_ok = health_client
            .get(&health_url)
            .send()
            .map(|r| r.status().is_success())
            .unwrap_or(false);
        let models_ok = !health_ok
            && health_client
                .get(&models_url)
                .send()
                .map(|r| r.status().is_success())
                .unwrap_or(false);
        if health_ok || models_ok {
            return Ok((child, port));
        }
        std::thread::sleep(Duration::from_millis(250));
    }

    let _ = child.kill();
    let _ = child.wait();
    Err(LlamaAttemptError::Fatal(SttError::EngineFailure(
        "Таймаут запуска llama-server (модель не ответила за 40 с).".into(),
    )))
}

/// Stops idle `llama-server` process after `idle_unload_secs` inactivity to free RAM/VRAM.
pub fn tick_local_llm_idle_unload(idle_unload_secs: u16) -> bool {
    if idle_unload_secs == 0 {
        return false;
    }
    let mut guard = server_lock().lock().unwrap_or_else(|p| p.into_inner());
    let Some(child) = guard.child.as_mut() else {
        return false;
    };
    if !matches!(child.try_wait(), Ok(None)) {
        clear_server_meta_locked(&mut guard);
        return false;
    }
    if guard.last_used.elapsed() >= Duration::from_secs(u64::from(idle_unload_secs)) {
        stop_child_locked(&mut guard);
        return true;
    }
    false
}

/// Returns `(port, model_name)` if an embedded `llama-server` process is currently running.
pub fn local_llm_server_running_info() -> Option<(u16, String)> {
    let mut guard = server_lock().lock().unwrap_or_else(|p| p.into_inner());
    let alive = guard
        .child
        .as_mut()
        .map(|c| matches!(c.try_wait(), Ok(None)))
        .unwrap_or(false);
    if !alive {
        clear_server_meta_locked(&mut guard);
        return None;
    }
    let info = if guard.active_offload_label.is_empty() {
        guard.loaded_model_name.clone()
    } else {
        format!("{} · {}", guard.active_offload_label, guard.loaded_model_name)
    };
    Some((guard.port, info))
}

pub fn local_llm_active_offload_label() -> String {
    let mut guard = server_lock().lock().unwrap_or_else(|p| p.into_inner());
    let alive = guard
        .child
        .as_mut()
        .map(|c| matches!(c.try_wait(), Ok(None)))
        .unwrap_or(false);
    if !alive {
        clear_server_meta_locked(&mut guard);
        return String::new();
    }
    guard.active_offload_label.clone()
}

pub fn local_llm_active_gpu_short_name() -> String {
    let mut guard = server_lock().lock().unwrap_or_else(|p| p.into_inner());
    let alive = guard
        .child
        .as_mut()
        .map(|c| matches!(c.try_wait(), Ok(None)))
        .unwrap_or(false);
    if !alive {
        clear_server_meta_locked(&mut guard);
        return String::new();
    }
    guard.active_gpu_short.clone()
}

/// Returns the OS process ID of the embedded `llama-server` child if currently alive.
pub fn local_llm_server_pid() -> Option<u32> {
    let mut guard = server_lock().lock().unwrap_or_else(|p| p.into_inner());
    let child = guard.child.as_mut()?;
    if matches!(child.try_wait(), Ok(None)) {
        Some(child.id())
    } else {
        clear_server_meta_locked(&mut guard);
        None
    }
}

fn clear_server_meta_locked(state: &mut LlamaServerState) {
    state.child = None;
    state.port = 0;
    state.loaded_model_path.clear();
    state.loaded_mmproj_path.clear();
    state.loaded_model_name.clear();
    state.active_offload_label.clear();
    state.active_gpu_short.clear();
}

/// Cleanly stops any active embedded `llama-server` process.
pub fn shutdown_local_llm_server() {
    let mut guard = server_lock().lock().unwrap_or_else(|p| p.into_inner());
    stop_child_locked(&mut guard);
}

fn stop_child_locked(state: &mut LlamaServerState) {
    if let Some(mut child) = state.child.take() {
        let _ = child.kill();
        let _ = child.wait();
    }
    state.port = 0;
    state.loaded_model_path.clear();
    state.loaded_mmproj_path.clear();
    state.loaded_model_name.clear();
    state.active_offload_label.clear();
    state.active_gpu_short.clear();
}

fn new_silent_llama_cmd(binary: &Path) -> Command {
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
