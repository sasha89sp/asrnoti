use crate::local_llm_catalog::find_llama_server_binary;
use crate::stt::SttError;
use reqwest::blocking::Client;
use std::net::TcpListener;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

struct LlamaServerState {
    child: Option<Child>,
    port: u16,
    loaded_model_path: String,
    loaded_mmproj_path: String,
    loaded_model_name: String,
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
    ensure_llama_server_running_with_mmproj(models_dir, gguf_path, None, ctx_tokens)
}

/// Ensures `llama-server` is running with optional `--mmproj` Vision projector GGUF.
pub fn ensure_llama_server_running_with_mmproj(
    models_dir: &Path,
    gguf_path: &Path,
    mmproj_path: Option<&Path>,
    ctx_tokens: u16,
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

    let listener = TcpListener::bind("127.0.0.1:0")
        .map_err(|e| SttError::EngineFailure(format!("Не удалось выделить локальный порт: {e}")))?;
    let port = listener
        .local_addr()
        .map_err(|e| SttError::EngineFailure(e.to_string()))?
        .port();
    drop(listener);

    let ctx_arg = ctx_tokens.clamp(1024, 16384).to_string();
    let threads = std::thread::available_parallelism()
        .map(|n| (n.get() / 2).clamp(2, 8))
        .unwrap_or(4)
        .to_string();

    let mut cmd = new_silent_llama_cmd(&binary);
    if let Some(bin_dir) = binary.parent() {
        cmd.current_dir(bin_dir);
    }
    cmd.arg("-m").arg(gguf_path);
    if let Some(mp) = mmproj_path {
        cmd.arg("--mmproj").arg(mp);
    }
    cmd.arg("--host")
        .arg("127.0.0.1")
        .arg("--port")
        .arg(port.to_string())
        .arg("-c")
        .arg(&ctx_arg)
        .arg("-t")
        .arg(&threads)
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
    let mut ready = false;

    while Instant::now() < deadline {
        match child.try_wait() {
            Ok(Some(status)) => {
                return Err(SttError::EngineFailure(format!(
                    "llama-server завершился при запуске (код {:?}). Проверьте файл GGUF и ОЗУ.",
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
            ready = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(250));
    }

    if !ready {
        let _ = child.kill();
        let _ = child.wait();
        return Err(SttError::EngineFailure(
            "Таймаут запуска llama-server (модель не ответила за 40 с).".into(),
        ));
    }

    let mut guard = server_lock().lock().unwrap_or_else(|p| p.into_inner());
    stop_child_locked(&mut guard);
    guard.child = Some(child);
    guard.port = port;
    guard.loaded_model_path = model_path_str;
    guard.loaded_mmproj_path = mmproj_path_str;
    guard.loaded_model_name = model_name.clone();
    guard.last_used = Instant::now();

    Ok((format!("http://127.0.0.1:{port}/v1"), model_name))
}

/// Stops idle `llama-server` process after `idle_unload_secs` inactivity to free RAM.
pub fn tick_local_llm_idle_unload(idle_unload_secs: u16) -> bool {
    if idle_unload_secs == 0 {
        return false;
    }
    let mut guard = server_lock().lock().unwrap_or_else(|p| p.into_inner());
    let Some(child) = guard.child.as_mut() else {
        return false;
    };
    if !matches!(child.try_wait(), Ok(None)) {
        guard.child = None;
        guard.port = 0;
        guard.loaded_model_path.clear();
        guard.loaded_mmproj_path.clear();
        guard.loaded_model_name.clear();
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
        guard.child = None;
        guard.port = 0;
        guard.loaded_model_path.clear();
        guard.loaded_mmproj_path.clear();
        guard.loaded_model_name.clear();
        return None;
    }
    Some((guard.port, guard.loaded_model_name.clone()))
}

/// Returns the OS process ID of the embedded `llama-server` child if currently alive.
pub fn local_llm_server_pid() -> Option<u32> {
    let mut guard = server_lock().lock().unwrap_or_else(|p| p.into_inner());
    let child = guard.child.as_mut()?;
    if matches!(child.try_wait(), Ok(None)) {
        Some(child.id())
    } else {
        guard.child = None;
        guard.port = 0;
        guard.loaded_model_path.clear();
        guard.loaded_mmproj_path.clear();
        guard.loaded_model_name.clear();
        None
    }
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
