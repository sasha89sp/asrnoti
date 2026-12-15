use crate::controller::refresh;
use crate::model_download_workers::{spawn_gguf_download, spawn_llama_server_install};
use crate::presenter::project_to_ui;
use crate::settings_controller::save_config_from_ui_silent;
use crate::state::AppState;
use slint::{ComponentHandle, ModelRc, VecModel};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use voicenote_core::{Language, LocalLlmProvider, LocalLlmUsageMode};
use voicenote_infra::local_llm_catalog::sanitize_llm_model_id;
use voicenote_infra::{
    delete_gguf_model, find_llama_server_binary, list_local_llm_models,
    local_llm_server_running_info, save_json_atomic, shutdown_local_llm_server,
    test_local_llm_connection,
};
use voicenote_ui::{LocalLlmModelUiItem, LocalLlmStatusUi, MainWindow};

#[derive(Debug, Default, Clone)]
pub struct LocalLlmUiState {
    pub test_status: String,
    pub state: i32, // 0=unset/ready, 1=testing, 2=ok, 3=error
    pub runtime_downloading: bool,
    pub runtime_progress: u8,
    pub error: String,
    pub download_progress: HashMap<String, (u8, String)>,
}

pub fn save_local_llm_from_ui(state: &mut AppState, ui: &MainWindow) {
    state.local_llm_api_key = ui.get_llm_api_key().trim().to_string();
    state.config.local_llm.usage_mode = LocalLlmUsageMode::from_key(ui.get_llm_usage_mode().as_str());
    state.config.local_llm.provider = LocalLlmProvider::from_key(ui.get_llm_provider().as_str());
    state.config.local_llm.endpoint_url = ui.get_llm_endpoint_url().trim().to_string();
    state.config.local_llm.external_model_name = ui.get_llm_external_model().trim().to_string();
    state.config.local_llm.custom_gguf_path = ui.get_llm_custom_gguf_path().trim().to_string();
    let mins = ui.get_llm_idle_unload_mins().clamp(0, 120) as u16;
    state.config.local_llm.idle_unload_secs = mins.saturating_mul(60);
    state.config.local_llm.postprocess_smart_text = ui.get_llm_postprocess_smart();
    state.config.local_llm.extract_tasks = ui.get_llm_extract_tasks();
    state.config.local_llm.use_for_clipboard_dictation = ui.get_llm_clipboard_dictation();
    state.config.local_llm.use_for_ai_assistant_and_summary = ui.get_llm_ai_summary();
}

pub fn project_local_llm_to_ui(state: &AppState, ui: &MainWindow) {
    let en = state.config.language == Language::En;
    let cfg = &state.config.local_llm;
    let models_dir = &state.platform.paths().models_dir;

    ui.set_llm_usage_mode(cfg.usage_mode.as_key().into());
    ui.set_llm_provider(cfg.provider.as_key().into());
    if state.settings_dirty_at.is_none() {
        ui.set_llm_endpoint_url(cfg.endpoint_url.clone().into());
        ui.set_llm_external_model(cfg.external_model_name.clone().into());
        ui.set_llm_custom_gguf_path(cfg.custom_gguf_path.clone().into());
    }
    ui.set_llm_idle_unload_mins(i32::from(cfg.idle_unload_secs / 60));
    ui.set_llm_postprocess_smart(cfg.postprocess_smart_text);
    ui.set_llm_extract_tasks(cfg.extract_tasks);
    ui.set_llm_clipboard_dictation(cfg.use_for_clipboard_dictation);
    ui.set_llm_ai_summary(cfg.use_for_ai_assistant_and_summary);

    let disk_models = list_local_llm_models(models_dir, &cfg.custom_gguf_path);
    let selected_installed = disk_models
        .iter()
        .any(|m| m.installed && m.id == cfg.active_model_id);
    let fallback_installed_id = if selected_installed {
        None
    } else {
        disk_models.iter().find(|m| m.installed).map(|m| m.id.clone())
    };
    let mut seen_ids = HashSet::new();
    let mut active_label = String::new();

    let mut ui_models: Vec<LocalLlmModelUiItem> = disk_models
        .into_iter()
        .map(|m| {
            seen_ids.insert(m.id.clone());
            let is_active = m.installed
                && if selected_installed {
                    m.id == cfg.active_model_id
                } else {
                    fallback_installed_id.as_deref() == Some(m.id.as_str())
                };
            if is_active {
                active_label = m.display_name.clone();
            }
            let dl = state.local_llm_ui.download_progress.get(&m.id);
            let size_label = if m.installed && m.installed_bytes > 0 {
                format!(
                    "{:.1} {}",
                    m.installed_bytes as f64 / (1024.0 * 1024.0),
                    if en { "MB" } else { "МБ" }
                )
            } else {
                format!("~{} {}", m.size_mb, if en { "MB" } else { "МБ" })
            };
            LocalLlmModelUiItem {
                id: m.id.into(),
                display_name: m.display_name.into(),
                size_label: size_label.into(),
                recommended_badge: m.recommended_badge.into(),
                installed: m.installed,
                is_active,
                is_downloading: dl.is_some(),
                progress_pct: dl.map(|(p, _)| i32::from(*p)).unwrap_or(0),
                progress_label: dl.map(|(_, l)| l.clone()).unwrap_or_default().into(),
            }
        })
        .collect();

    for (dl_id, (pct, lbl)) in &state.local_llm_ui.download_progress {
        if !seen_ids.contains(dl_id) {
            ui_models.push(LocalLlmModelUiItem {
                id: dl_id.clone().into(),
                display_name: format!("Своя GGUF · {dl_id}").into(),
                size_label: "GGUF".into(),
                recommended_badge: if en { "Downloading" } else { "Загрузка" }.into(),
                installed: false,
                is_active: false,
                is_downloading: true,
                progress_pct: i32::from(*pct),
                progress_label: lbl.clone().into(),
            });
        }
    }
    ui.set_llm_models(ModelRc::from(Rc::new(VecModel::from(ui_models))));

    let server_installed = find_llama_server_binary(models_dir).is_some();
    let running = local_llm_server_running_info();
    let status = LocalLlmStatusUi {
        state: state.local_llm_ui.state,
        test_status: state.local_llm_ui.test_status.clone().into(),
        server_installed,
        server_running: running.is_some(),
        server_info: running
            .map(|(port, name)| {
                let off = voicenote_infra::local_llm_active_offload_label();
                if off.is_empty() || name.contains(&off) {
                    format!(":{port} · {name}")
                } else {
                    format!(":{port} · {name} · {off}")
                }
            })
            .unwrap_or_default()
            .into(),
        runtime_downloading: state.local_llm_ui.runtime_downloading,
        runtime_progress: i32::from(state.local_llm_ui.runtime_progress),
        error_text: state.local_llm_ui.error.clone().into(),
        active_model_label: active_label.into(),
    };
    ui.set_llm_status(status);
}

pub fn bind_local_llm_callbacks(ui: &MainWindow, state: &Arc<Mutex<AppState>>) {
    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_test_local_llm(move || {
        let Some(w) = weak.upgrade() else { return };
        let payload = if let Ok(mut s) = st.lock() {
            save_config_from_ui_silent(&mut s, &w);
            s.local_llm_ui.state = 1;
            s.local_llm_ui.error.clear();
            s.local_llm_ui.test_status = "Проверка локальной LLM (запуск/тест)…".into();
            Some((
                s.platform.paths().models_dir.clone(),
                s.config.local_llm.clone(),
                s.local_llm_api_key.clone(),
                s.config.gemini.proxy_url.clone(),
            ))
        } else {
            None
        };
        refresh(&st, &weak);
        if let Some((models_dir, cfg, api_key, proxy)) = payload {
            let st_bg = st.clone();
            let weak_bg = weak.clone();
            std::thread::spawn(move || {
                let res = test_local_llm_connection(&models_dir, &cfg, &api_key, &proxy);
                let _ = slint::invoke_from_event_loop(move || {
                    if let Ok(mut s) = st_bg.lock() {
                        match res {
                            Ok(msg) => {
                                s.local_llm_ui.state = 2;
                                s.local_llm_ui.error.clear();
                                s.local_llm_ui.test_status = msg.clone();
                                s.push_log(msg.clone());
                                s.set_toast(msg, None);
                            }
                            Err(err) => {
                                let msg = format!("Ошибка локальной LLM: {err}");
                                s.local_llm_ui.state = 3;
                                s.local_llm_ui.test_status = msg.clone();
                                s.local_llm_ui.error = err.to_string();
                                s.push_log(msg.clone());
                                s.set_toast(msg, None);
                            }
                        }
                        if let Some(ui) = weak_bg.upgrade() {
                            project_to_ui(&s, &ui);
                        }
                    }
                });
            });
        }
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_set_local_llm_usage_mode(move |mode_str| {
        let mode = LocalLlmUsageMode::from_key(mode_str.as_str());
        if mode == LocalLlmUsageMode::Off {
            shutdown_local_llm_server();
        }
        if let Ok(mut s) = st.lock() {
            s.config.local_llm.usage_mode = mode;
            s.local_llm_ui.error.clear();
            if s.local_llm_ui.state == 3 {
                s.local_llm_ui.state = 0;
                s.local_llm_ui.test_status.clear();
            }
            s.bump_config_rev();
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_set_local_llm_provider(move |prov_str| {
        let prov = LocalLlmProvider::from_key(prov_str.as_str());
        if prov == LocalLlmProvider::ExternalApi {
            shutdown_local_llm_server();
        }
        if let Ok(mut s) = st.lock() {
            s.config.local_llm.provider = prov;
            s.local_llm_ui.error.clear();
            if s.local_llm_ui.state == 3 {
                s.local_llm_ui.state = 0;
                s.local_llm_ui.test_status.clear();
            }
            if !cfg!(target_os = "android") && prov == LocalLlmProvider::EmbeddedLlamaServer {
                crate::ai_local_bridge::sync_embedded_local_readiness(&mut s);
            } else {
                s.ai_panel.local_server_checked = false;
            }
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_set_local_llm_idle_mins(move |mins| {
        if let Ok(mut s) = st.lock() {
            s.config.local_llm.idle_unload_secs = (mins.clamp(0, 120) as u16).saturating_mul(60);
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_install_local_llm_server(move || {
        shutdown_local_llm_server();
        let task = if let Ok(mut s) = st.lock() {
            if s.local_llm_ui.runtime_downloading {
                s.set_toast("Установка/обновление llama-server уже идёт…", None);
                None
            } else {
                s.local_llm_ui.runtime_downloading = true;
                s.local_llm_ui.runtime_progress = 2;
                s.local_llm_ui.error.clear();
                let gpu_lbl = s.config.local_llm.gpu_backend.label_ru();
                s.push_log(format!("Запущена загрузка llama-server.exe ({gpu_lbl})"));
                s.set_toast(format!("Загрузка llama-server.exe ({gpu_lbl})…"), None);
                Some((
                    s.platform.paths().models_dir.clone(),
                    s.config.gemini.proxy_url.clone(),
                    s.config.local_llm.gpu_backend,
                ))
            }
        } else {
            None
        };
        refresh(&st, &weak);
        if let Some((models_dir, proxy, gpu_backend)) = task {
            spawn_llama_server_install(models_dir, proxy, gpu_backend, st.clone(), weak.clone());
        }
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_stop_local_llm_server(move || {
        shutdown_local_llm_server();
        if let Ok(mut s) = st.lock() {
            if !cfg!(target_os = "android")
                && s.config.local_llm.provider == LocalLlmProvider::EmbeddedLlamaServer
            {
                crate::ai_local_bridge::sync_embedded_local_readiness(&mut s);
            }
            s.set_toast("Сервер llama-server выгружен из ОЗУ", None);
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_download_local_llm_model(move |id| {
        let id_str = id.to_string();
        let task = if let Ok(mut s) = st.lock() {
            if s.local_llm_ui.download_progress.contains_key(&id_str) {
                s.set_toast("Эта LLM-модель уже скачивается…", None);
                None
            } else if let Some(info) = list_local_llm_models(
                &s.platform.paths().models_dir,
                &s.config.local_llm.custom_gguf_path,
            )
            .into_iter()
            .find(|m| m.id == id_str)
            {
                if info.download_url.is_empty() {
                    None
                } else {
                    s.local_llm_ui.error.clear();
                    s.local_llm_ui
                        .download_progress
                        .insert(id_str.clone(), (1, "Подключение к HuggingFace…".into()));
                    s.push_log(format!("Загрузка GGUF: {}", info.display_name));
                    s.set_toast(format!("Загрузка {}…", info.display_name), None);
                    Some((
                        id_str,
                        info.display_name,
                        info.download_url,
                        info.mmproj_url,
                        info.size_mb,
                        s.config.gemini.proxy_url.clone(),
                        s.platform.paths().models_dir.clone(),
                        false,
                    ))
                }
            } else {
                None
            }
        } else {
            None
        };
        refresh(&st, &weak);
        if let Some((mid, name, url, mmproj_url, size_mb, proxy, models_dir, auto_sel)) = task {
            spawn_gguf_download(mid, name, url, mmproj_url, size_mb, proxy, models_dir, auto_sel, st.clone(), weak.clone());
        }
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_download_custom_gguf(move |raw_url| {
        let url = raw_url.trim().to_string();
        if !(url.starts_with("https://") || url.starts_with("http://")) {
            if let Ok(mut s) = st.lock() {
                s.local_llm_ui.error = "Укажите корректную http/https ссылку на .gguf файл.".into();
                s.set_toast("Некорректная ссылка на GGUF", None);
            }
            refresh(&st, &weak);
            return;
        }
        let stem = url
            .split('?')
            .next()
            .unwrap_or(&url)
            .rsplit('/')
            .next()
            .unwrap_or("custom-model")
            .trim_end_matches(".gguf")
            .trim_end_matches(".GGUF");
        let id = sanitize_llm_model_id(stem);
        let task = if let Ok(mut s) = st.lock() {
            if s.local_llm_ui.download_progress.contains_key(&id) {
                s.set_toast("Эта GGUF модель уже скачивается…", None);
                None
            } else {
                s.local_llm_ui.error.clear();
                s.local_llm_ui
                    .download_progress
                    .insert(id.clone(), (1, "Подключение к серверу…".into()));
                s.push_log(format!("Загрузка пользовательской GGUF: {id}"));
                s.set_toast(format!("Загрузка {id}.gguf…"), None);
                Some((
                    id.clone(),
                    id,
                    url,
                    1024,
                    s.config.gemini.proxy_url.clone(),
                    s.platform.paths().models_dir.clone(),
                    true,
                ))
            }
        } else {
            None
        };
        if let Some(w) = weak.upgrade() {
            w.set_llm_custom_dl_url("".into());
        }
        refresh(&st, &weak);
        if let Some((mid, name, u, size_mb, proxy, models_dir, auto_sel)) = task {
            spawn_gguf_download(mid, name, u, String::new(), size_mb, proxy, models_dir, auto_sel, st.clone(), weak.clone());
        }
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_select_local_llm_model(move |id| {
        shutdown_local_llm_server();
        if let Ok(mut s) = st.lock() {
            s.config.local_llm.active_model_id = id.to_string();
            s.local_llm_ui.error.clear();
            s.local_llm_ui.state = 0;
            s.local_llm_ui.test_status.clear();
            s.ai_panel.local_server_checked = false;
            if !cfg!(target_os = "android")
                && s.config.local_llm.provider == LocalLlmProvider::EmbeddedLlamaServer
            {
                crate::ai_local_bridge::sync_embedded_local_readiness(&mut s);
            }
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
            s.set_toast(format!("Выбрана LLM-модель: {id}"), None);
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_delete_local_llm_model(move |id| {
        shutdown_local_llm_server();
        if let Ok(mut s) = st.lock() {
            let id_str = id.to_string();
            s.local_llm_ui.error.clear();
            let models_dir = s.platform.paths().models_dir.clone();
            match delete_gguf_model(&models_dir, &id_str) {
                Ok(()) => {
                    if s.config.local_llm.active_model_id == id_str {
                        s.config.local_llm.active_model_id = list_local_llm_models(
                            &models_dir,
                            &s.config.local_llm.custom_gguf_path,
                        )
                        .into_iter()
                        .find(|m| m.installed)
                        .map(|m| m.id)
                        .unwrap_or_else(|| "qwen2.5-1.5b-instruct-q4".into());
                        let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
                    }
                    if !cfg!(target_os = "android")
                        && s.config.local_llm.provider == LocalLlmProvider::EmbeddedLlamaServer
                    {
                        crate::ai_local_bridge::sync_embedded_local_readiness(&mut s);
                    } else {
                        s.ai_panel.local_server_checked = false;
                    }
                    s.set_toast(format!("Модель {id_str} удалена"), None);
                }
                Err(err) => {
                    s.local_llm_ui.error = err.to_string();
                    s.set_toast(err.to_string(), None);
                }
            }
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_browse_custom_gguf(move || {
        let Some(path) = voicenote_platform::pick_open_file(
            "Выбор локальной модели GGUF",
            "Модели GGUF (*.gguf)",
            "*.gguf",
        ) else {
            return;
        };
        shutdown_local_llm_server();
        if let Ok(mut s) = st.lock() {
            s.config.local_llm.custom_gguf_path = path.to_string_lossy().into_owned();
            s.config.local_llm.active_model_id = "custom".into();
            s.settings_dirty_at = None;
            s.local_llm_ui.error.clear();
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
            s.set_toast("Выбран локальный файл .gguf", None);
        }
        refresh(&st, &weak);
    });
}
