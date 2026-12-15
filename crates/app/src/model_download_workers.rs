use crate::presenter::project_to_ui;
use crate::state::AppState;
use slint::Weak;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use voicenote_infra::OfflineModelManager;
use voicenote_ui::MainWindow;

/// Downloads and installs a Windows STT runtime executable (`.exe` + DLLs) into `UserData/models/bin/`.
pub fn spawn_runtime_binary_download(
    model_id: String,
    proxy_url: String,
    models_dir: PathBuf,
    state: Arc<Mutex<AppState>>,
    weak_ui: Weak<MainWindow>,
) {
    std::thread::spawn(move || {
        let mgr = OfflineModelManager::new(models_dir);
        let mut last_pct: u8 = 0;
        let outcome = mgr.download_runtime_for_model(&model_id, &proxy_url, |pct| {
            if pct == last_pct && pct != 100 {
                return;
            }
            last_pct = pct;
            let st_p = state.clone();
            let weak_p = weak_ui.clone();
            let id_p = model_id.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Ok(mut s) = st_p.lock() {
                    s.runtime_download_progress.insert(id_p, pct);
                    if let Some(ui) = weak_p.upgrade() {
                        project_to_ui(&s, &ui);
                    }
                }
            });
        });

        let _ = slint::invoke_from_event_loop(move || {
            let Ok(mut s) = state.lock() else {
                return;
            };
            s.runtime_download_progress.remove(&model_id);
            match outcome {
                Ok(exe_path) => {
                    s.model_download_error.clear();
                    let fname = exe_path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("runtime.exe");
                    let msg = format!("Движок установлен в bin/: {fname}");
                    s.push_log(msg.clone());
                    s.set_toast(msg, None);
                }
                Err(err) => {
                    let msg = format!("Ошибка установки движка ({model_id}): {err}");
                    s.model_download_error = msg.clone();
                    s.push_log(msg.clone());
                    s.set_toast(msg, None);
                }
            }
            if let Some(ui) = weak_ui.upgrade() {
                project_to_ui(&s, &ui);
            }
        });
    });
}

/// Streams an offline STT model package into `UserData/models/<id>/` on a background thread
/// with live byte/percentage progress updates back to the Slint UI.
#[allow(clippy::too_many_arguments)]
pub fn spawn_model_download(
    model_id: String,
    display_name: String,
    download_url: String,
    expected_size_mb: u32,
    proxy_url: String,
    models_dir: PathBuf,
    state: Arc<Mutex<AppState>>,
    weak_ui: Weak<MainWindow>,
) {
    std::thread::spawn(move || {
        let mgr = OfflineModelManager::new(models_dir);
        let mut last_pct: u8 = 0;
        let mut last_emit = std::time::Instant::now()
            .checked_sub(std::time::Duration::from_secs(1))
            .unwrap_or_else(std::time::Instant::now);

        let outcome = mgr.download_model_archive(
            &model_id,
            &download_url,
            expected_size_mb,
            &proxy_url,
            |prog| {
                let now = std::time::Instant::now();
                let due = now.duration_since(last_emit).as_millis() >= 150
                    || prog.pct > last_pct
                    || prog.pct == 100;
                if !due {
                    return;
                }
                last_pct = prog.pct;
                last_emit = now;

                let dl_mb = prog.downloaded_bytes as f64 / (1024.0 * 1024.0);
                let label = if prog.total_bytes > 0 {
                    let tot_mb = prog.total_bytes as f64 / (1024.0 * 1024.0);
                    format!("{dl_mb:.1} / {tot_mb:.1} МБ · {}%", prog.pct)
                } else {
                    format!("Скачано {dl_mb:.1} МБ…")
                };

                let st_p = state.clone();
                let weak_p = weak_ui.clone();
                let id_p = model_id.clone();
                let pct_p = prog.pct;
                let _ = slint::invoke_from_event_loop(move || {
                    if let Ok(mut s) = st_p.lock() {
                        s.model_download_progress.insert(id_p, (pct_p, label));
                        if let Some(ui) = weak_p.upgrade() {
                            project_to_ui(&s, &ui);
                        }
                    }
                });
            },
        );

        let _ = slint::invoke_from_event_loop(move || {
            let Ok(mut s) = state.lock() else {
                return;
            };
            s.model_download_progress.remove(&model_id);
            match outcome {
                Ok((_path, bytes)) => {
                    let mb = bytes as f64 / (1024.0 * 1024.0);
                    s.model_download_error.clear();
                    let msg = format!("Модель скачана: {display_name} ({mb:.1} МБ)");
                    s.push_log(msg.clone());
                    s.set_toast(msg, None);
                }
                Err(err) => {
                    let msg = format!("Ошибка загрузки {display_name}: {err}");
                    s.model_download_error = msg.clone();
                    s.push_log(msg.clone());
                    s.set_toast(msg, None);
                }
            }
            if let Some(ui) = weak_ui.upgrade() {
                project_to_ui(&s, &ui);
            }
        });
    });
}

/// Installs Windows `llama-server.exe` + DLLs into `UserData/models/bin/` for the selected GPU/CPU backend.
pub fn spawn_llama_server_install(
    models_dir: PathBuf,
    proxy_url: String,
    gpu_backend: voicenote_core::LocalLlmGpuBackend,
    state: Arc<Mutex<AppState>>,
    weak_ui: Weak<MainWindow>,
) {
    std::thread::spawn(move || {
        let mut last_pct: u8 = 0;
        let outcome = voicenote_infra::install_windows_llama_server_for_backend(
            &models_dir,
            &proxy_url,
            gpu_backend,
            |pct| {
                if pct == last_pct && pct != 100 {
                    return;
                }
                last_pct = pct;
                let st_p = state.clone();
                let weak_p = weak_ui.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Ok(mut s) = st_p.lock() {
                        s.local_llm_ui.runtime_progress = pct;
                        if let Some(ui) = weak_p.upgrade() {
                            project_to_ui(&s, &ui);
                        }
                    }
                });
            },
        );

        let _ = slint::invoke_from_event_loop(move || {
            let Ok(mut s) = state.lock() else { return };
            s.local_llm_ui.runtime_downloading = false;
            s.local_llm_ui.runtime_progress = 0;
            match outcome {
                Ok((_exe, tag)) => {
                    s.local_llm_ui.error.clear();
                    if s.local_llm_ui.state == 3 {
                        s.local_llm_ui.state = 0;
                        s.local_llm_ui.test_status.clear();
                    }
                    let badge = voicenote_infra::describe_installed_backend_badge(
                        &s.platform.paths().models_dir,
                        s.config.local_llm.gpu_backend,
                    );
                    let tag_lbl = if !badge.is_empty() && !badge.starts_with("Не ") {
                        badge
                    } else {
                        match tag.as_str() {
                            "cuda" => "NVIDIA CUDA GPU".into(),
                            "vulkan" => "Vulkan GPU".into(),
                            _ => "CPU".into(),
                        }
                    };
                    let msg = format!("llama-server.exe установлен ({tag_lbl}) в UserData/models/bin/");
                    crate::ai_local_bridge::sync_embedded_local_readiness(&mut s);
                    s.push_log(msg.clone());
                    s.set_toast(msg, None);
                }
                Err(err) => {
                    let msg = format!("Ошибка установки llama-server: {err}");
                    s.local_llm_ui.error = err.to_string();
                    s.ai_panel.local_status_tone = 2;
                    s.ai_panel.local_status_text = msg.clone();
                    s.push_log(msg.clone());
                    s.set_toast(msg, None);
                }
            }
            if let Some(ui) = weak_ui.upgrade() {
                project_to_ui(&s, &ui);
            }
        });
    });
}

/// Streams a `.gguf` LLM model (and optional Vision `--mmproj`) into `UserData/models/llm/<id>/`.
#[allow(clippy::too_many_arguments)]
pub fn spawn_gguf_download(
    model_id: String,
    display_name: String,
    url: String,
    mmproj_url: String,
    expected_size_mb: u32,
    proxy_url: String,
    models_dir: PathBuf,
    auto_select: bool,
    state: Arc<Mutex<AppState>>,
    weak_ui: Weak<MainWindow>,
) {
    std::thread::spawn(move || {
        let mut last_pct: u8 = 0;
        let mut last_emit = std::time::Instant::now()
            .checked_sub(std::time::Duration::from_secs(1))
            .unwrap_or_else(std::time::Instant::now);

        let outcome = voicenote_infra::download_gguf_with_mmproj(
            &models_dir,
            &model_id,
            &url,
            &mmproj_url,
            expected_size_mb,
            &proxy_url,
            |prog| {
                let now = std::time::Instant::now();
                let due = now.duration_since(last_emit).as_millis() >= 180
                    || prog.pct > last_pct
                    || prog.pct == 100;
                if !due {
                    return;
                }
                last_pct = prog.pct;
                last_emit = now;
                let dl_mb = prog.downloaded_bytes as f64 / (1024.0 * 1024.0);
                let label = if prog.total_bytes > 0 {
                    let tot_mb = prog.total_bytes as f64 / (1024.0 * 1024.0);
                    format!("{dl_mb:.1} / {tot_mb:.1} МБ · {}%", prog.pct)
                } else {
                    format!("Скачано {dl_mb:.1} МБ…")
                };
                let st_p = state.clone();
                let weak_p = weak_ui.clone();
                let id_p = model_id.clone();
                let pct_p = prog.pct;
                let _ = slint::invoke_from_event_loop(move || {
                    if let Ok(mut s) = st_p.lock() {
                        s.local_llm_ui.download_progress.insert(id_p, (pct_p, label));
                        if let Some(ui) = weak_p.upgrade() {
                            project_to_ui(&s, &ui);
                        }
                    }
                });
            },
        );

        let _ = slint::invoke_from_event_loop(move || {
            let Ok(mut s) = state.lock() else { return };
            s.local_llm_ui.download_progress.remove(&model_id);
            match outcome {
                Ok((_path, bytes)) => {
                    let mb = bytes as f64 / (1024.0 * 1024.0);
                    s.local_llm_ui.error.clear();
                    if s.local_llm_ui.state == 3 {
                        s.local_llm_ui.state = 0;
                        s.local_llm_ui.test_status.clear();
                    }
                    let active_installed = voicenote_infra::resolve_active_gguf_path(
                        &s.platform.paths().models_dir,
                        &s.config.local_llm,
                    )
                    .is_some();
                    if auto_select || !active_installed {
                        s.config.local_llm.active_model_id = model_id.clone();
                        let _ = voicenote_infra::save_json_atomic(&s.platform.paths().config_path, &s.config);
                    }
                    if !cfg!(target_os = "android")
                        && s.config.local_llm.provider == voicenote_core::LocalLlmProvider::EmbeddedLlamaServer
                    {
                        crate::ai_local_bridge::sync_embedded_local_readiness(&mut s);
                    } else {
                        s.ai_panel.local_server_checked = false;
                    }
                    let msg = format!("LLM-модель скачана: {display_name} ({mb:.1} МБ)");
                    s.push_log(msg.clone());
                    s.set_toast(msg, None);
                }
                Err(err) => {
                    let msg = format!("Ошибка скачивания {display_name}: {err}");
                    s.local_llm_ui.error = err.to_string();
                    s.ai_panel.local_status_tone = 2;
                    s.ai_panel.local_status_text = msg.clone();
                    s.push_log(msg.clone());
                    s.set_toast(msg, None);
                }
            }
            if let Some(ui) = weak_ui.upgrade() {
                project_to_ui(&s, &ui);
            }
        });
    });
}
