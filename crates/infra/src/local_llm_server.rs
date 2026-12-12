use crate::local_llm_catalog::find_llama_server_binary;
use crate::local_llm_gpu::detect_installed_llama_backend;
use crate::stt::SttError;
use reqwest::blocking::Client;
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
    let attempts: Vec<(&'static str, &'static str)> = match (gpu_backend, installed) {
        (LocalLlmGpuBackend::Cpu, _) | (_, "cpu") => vec![("0", "CPU")],
        (_, "cuda") => vec![("99", "GPU CUDA"), ("24", "GPU CUDA (24 сл.)"), ("0", "CPU (откат)")],
        (_, "vulkan") => vec![("99", "GPU Vulkan"), ("24", "GPU Vulkan (24 сл.)"), ("0", "CPU (откат)")],
        _ => vec![("0", "CPU")],
    };

    let ctx_arg = ctx_tokens.clamp(1024, 16384).to_string();
    let threads = std::thread::available_parallelism()
        .map(|n| (n.get() / 2).clamp(2, 8))
        .unwrap_or(4)
        .to_string();

    let mut last_err = SttError::EngineFailure("Не удалось запустить llama-server.".into());
    for (ngl, label) in attempts {
        match try_spawn_llama_attempt(&binary, gguf_path, mmproj_path, &ctx_arg, &threads, ngl) {
            Ok((child, port)) => {
                let mut guard = server_lock().lock().unwrap_or_else(|p| p.into_inner());
                stop_child_locked(&mut guard);
                guard.child = Some(child);
                guard.port = port;
                guard.loaded_model_path = model_path_str;
                guard.loaded_mmproj_path = mmproj_path_str;
                guard.loaded_model_name = model_name.clone();
                guard.loaded_gpu_backend = gpu_backend;
                guard.active_offload_label = label.to_string();
                guard.last_used = Instant::now();
                return Ok((format!("http://127.0.0.1:{port}/v1"), model_name));
            }
            Err(err) => {
                last_err = err;
            }
        }
    }
    Err(last_err)
}

fn try_spawn_llama_attempt(
    binary: &Path,
    gguf_path: &Path,
    mmproj_path: Option<&Path>,
    ctx_arg: &str,
    threads: &str,
    ngl_arg: &str,
) -> Result<(Child, u16), SttError> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .map_err(|e| SttError::EngineFailure(format!("Не удалось выделить локальный порт: {e}")))?;
    let port = listener
        .local_addr()
        .map_err(|e| SttError::EngineFailure(e.to_string()))?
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
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    let mut child = cmd.spawn().map_err(|e| {
        SttError::EngineFailure(format!("Ошибка запуска {}: {e}", binary.display()))
    })?;

    let health_client = Client::builder()
        .connect_timeout(Duration::from_secs(2))
        .timeout(Duration::from_secs(3))
        .no_proxy()
        .build()
        .map_err(|e| SttError::EngineFailure(e.to_string()))?;

    let health_url = format!("http://127.0.0.1:{port}/health");
    let models_url = format!("http://127.0.0.1:{port}/v1/models");
    let deadline = Instant::now() + Duration::from_secs(40);

    while Instant::now() < deadline {
        match child.try_wait() {
            Ok(Some(status)) => {
                return Err(SttError::EngineFailure(format!(
                    "llama-server завершился при запуске (код {:?}, -ngl {ngl_arg}). Проверьте файл GGUF, VRAM и ОЗУ.",
                    status.code()
                )));
            }
            Ok(None) => {}
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(SttError::EngineFailure(e.to_string()));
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
    Err(SttError::EngineFailure(
        "Таймаут запуска llama-server (модель не ответила за 40 с).".into(),
    ))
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
