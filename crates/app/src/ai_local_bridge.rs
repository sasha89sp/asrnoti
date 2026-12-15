use crate::controller::refresh;
use crate::model_download_workers::{spawn_gguf_download, spawn_llama_server_install};
use crate::presenter::project_to_ui;
use crate::state::AppState;
use slint::{ComponentHandle, Weak};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use voicenote_core::{is_vision_capable_model, LocalLlmProvider};
use voicenote_infra::{
    discover_local_models, find_llama_server_binary, list_local_llm_models,
    local_llm_server_running_info, pull_ollama_model, save_json_atomic, shutdown_local_llm_server,
};
use voicenote_ui::{AiPanelState, MainWindow};

/// Returns `(model_id, short_label, supports_vision, ctx_tokens, is_ready)` from the unified Local LLM config.
pub fn resolve_active_local_summary(state: &AppState) -> (String, String, bool, usize, bool) {
    let cfg = &state.config.local_llm;
    let models_dir = &state.platform.paths().models_dir;

    if !cfg!(target_os = "android") && cfg.provider == LocalLlmProvider::EmbeddedLlamaServer {
        let bin_ok = find_llama_server_binary(models_dir).is_some();
        let disk = list_local_llm_models(models_dir, &cfg.custom_gguf_path);
        let active = disk
            .iter()
            .find(|m| m.installed && m.id == cfg.active_model_id)
            .or_else(|| disk.iter().find(|m| m.installed));
        if let Some(m) = active {
            let short = short_gguf_label(&m.display_name);
            let ctx = (m.ctx_tokens as usize)
                .max(usize::from(cfg.max_context_tokens))
                .max(4096);
            return (m.id.clone(), short, m.supports_vision, ctx, bin_ok);
        }
        return (String::new(), "Модель не скачана".into(), false, 8192, false);
    }

    let ap = &state.ai_panel;
    let mut name = ap.prefs.local_model_name.trim().to_string();
    let in_discovered = !name.is_empty()
        && ap
            .discovered_local_models
            .iter()
            .any(|d| d.name.eq_ignore_ascii_case(&name));
    if !in_discovered && !cfg.external_model_name.trim().is_empty() && !ap.local_server_ok {
        name = cfg.external_model_name.trim().to_string();
    }
    if name.is_empty() {
        name = "qwen2.5:3b".into();
    }
    let vision = ap
        .discovered_local_models
        .iter()
        .find(|d| d.name.eq_ignore_ascii_case(&name))
        .map(|d| d.supports_vision)
        .unwrap_or_else(|| is_vision_capable_model(&name));
    let ctx = ap.local_max_ctx_tokens();
    (name.clone(), name, vision, ctx, ap.local_server_ok)
}

pub fn short_gguf_label(display_name: &str) -> String {
    display_name
        .split('(')
        .next()
        .unwrap_or(display_name)
        .trim()
        .to_string()
}

pub fn sync_embedded_local_readiness(s: &mut AppState) {
    let models_dir = s.platform.paths().models_dir.clone();
    let cfg = s.config.local_llm.clone();
    let bin_ok = find_llama_server_binary(&models_dir).is_some();
    let (_, short, _, _, ready) = resolve_active_local_summary(s);
    s.ai_panel.local_server_checked = true;
    s.ai_panel.local_server_ok = ready;
    if !bin_ok {
        s.ai_panel.local_status_tone = 2;
        s.ai_panel.local_status_text =
            "Не найден движок llama-server.exe — нажмите «Скачать llama-server» ниже.".into();
    } else if !ready {
        s.ai_panel.local_status_tone = 2;
        s.ai_panel.local_status_text =
            "Нет скачанных GGUF-моделей — скачайте любую модель ниже.".into();
    } else if let Some((port, running_name)) = local_llm_server_running_info() {
        let offload = voicenote_infra::local_llm_active_offload_label();
        let suffix = if offload.is_empty() || running_name.contains(&offload) {
            String::new()
        } else {
            format!(" · {offload}")
        };
        s.ai_panel.local_status_tone = 0;
        s.ai_panel.local_status_text =
            format!("Встроенный llama-server запущен (:{port}) · {running_name}{suffix}");
    } else {
        let badge = voicenote_infra::describe_installed_backend_badge(&models_dir, cfg.gpu_backend);
        s.ai_panel.local_status_tone = 0;
        s.ai_panel.local_status_text =
            format!("Готов ({badge}) · активна: {short} (запустится по запросу)");
    }
}

static GPU_BG_PROBE_STARTED: AtomicBool = AtomicBool::new(false);

/// Checks readiness of the active local LLM backend (embedded `llama-server` + GGUF, or external Ollama/OpenAI).
pub fn spawn_discover_local_models(state: &Arc<Mutex<AppState>>, weak: &Weak<MainWindow>) {
    let mut probe_models_dir = None;
    let external_params = state.lock().ok().and_then(|mut s| {
        if !cfg!(target_os = "android")
            && s.config.local_llm.provider == LocalLlmProvider::EmbeddedLlamaServer
        {
            sync_embedded_local_readiness(&mut s);
            let md = s.platform.paths().models_dir.clone();
            if find_llama_server_binary(&md).is_some()
                && !voicenote_infra::has_cached_device_probe(&md)
                && !GPU_BG_PROBE_STARTED.swap(true, Ordering::Relaxed)
            {
                probe_models_dir = Some(md);
            }
            return None;
        }
        s.ai_panel.local_status_tone = 1;
        s.ai_panel.local_status_text = "Проверка внешнего локального сервера…".into();
        let ep = if !s.config.local_llm.endpoint_url.trim().is_empty() {
            s.config.local_llm.endpoint_url.clone()
        } else {
            s.ai_panel.prefs.local_endpoint_url.clone()
        };
        Some((ep, s.local_llm_api_key.clone(), s.config.gemini.proxy_url.clone()))
    });
    refresh(state, weak);
    if let Some(md) = probe_models_dir {
        let (st_p, w_p) = (state.clone(), weak.clone());
        std::thread::spawn(move || {
            let devs = voicenote_infra::probe_and_cache_llama_devices(&md);
            if !devs.is_empty() {
                let _ = slint::invoke_from_event_loop(move || {
                    if let Ok(mut s) = st_p.lock() {
                        sync_embedded_local_readiness(&mut s);
                        if let Some(ui) = w_p.upgrade() {
                            project_to_ui(&s, &ui);
                        }
                    }
                });
            }
        });
    }
    let Some((endpoint, api_key, proxy)) = external_params else {
        return;
    };

    let (st_bg, w_bg) = (state.clone(), weak.clone());
    std::thread::spawn(move || {
        let res = discover_local_models(&endpoint, &api_key, &proxy);
        let _ = slint::invoke_from_event_loop(move || {
            let Ok(mut s) = st_bg.lock() else { return };
            s.ai_panel.local_server_checked = true;
            match res {
                Ok(models) => {
                    s.ai_panel.local_server_ok = true;
                    s.ai_panel.local_status_tone = 0;
                    let vision_cnt = models.iter().filter(|m| m.supports_vision).count();
                    s.ai_panel.local_status_text = format!(
                        "Внешний сервер доступен · моделей: {} (Vision: {vision_cnt})",
                        models.len()
                    );
                    if !models.is_empty()
                        && !models
                            .iter()
                            .any(|m| m.name.eq_ignore_ascii_case(&s.ai_panel.prefs.local_model_name))
                    {
                        let preferred = models.iter().find(|m| m.supports_vision).unwrap_or(&models[0]);
                        s.ai_panel.prefs.local_model_name = preferred.name.clone();
                        s.config.local_llm.external_model_name = preferred.name.clone();
                        let prefs = s.ai_panel.prefs.clone();
                        let _ = s.store.save_ai_studio_prefs(&prefs);
                    }
                    s.ai_panel.discovered_local_models = models;
                }
                Err(err) => {
                    s.ai_panel.local_server_ok = false;
                    s.ai_panel.local_status_tone = 2;
                    s.ai_panel.local_status_text = format!(
                        "Внешний сервер недоступен ({endpoint}): {err}. Переключитесь на «Встроенный GGUF» или запустите Ollama/LM Studio."
                    );
                }
            }
            if let Some(ui) = w_bg.upgrade() {
                project_to_ui(&s, &ui);
            }
        });
    });
}

/// Downloads either a HuggingFace GGUF(+mmproj) bundle in embedded mode, or pulls an Ollama model in external mode.
pub fn spawn_pull_or_download_local_model(
    state: &Arc<Mutex<AppState>>,
    weak: &Weak<MainWindow>,
    model_id: String,
) {
    enum Mode {
        Gguf(String, String, String, u32, String, std::path::PathBuf),
        Ollama(String, Arc<AtomicBool>),
    }

    let task = state.lock().ok().and_then(|mut s| {
        if !cfg!(target_os = "android")
            && s.config.local_llm.provider == LocalLlmProvider::EmbeddedLlamaServer
        {
            if s.local_llm_ui.download_progress.contains_key(&model_id) {
                s.set_toast("Эта GGUF модель уже скачивается…", None);
                return None;
            }
            let info = list_local_llm_models(
                &s.platform.paths().models_dir,
                &s.config.local_llm.custom_gguf_path,
            )
            .into_iter()
            .find(|m| m.id == model_id)?;
            if info.download_url.is_empty() {
                return None;
            }
            s.ai_panel.local_status_tone = 1;
            s.ai_panel.local_status_text = format!("Скачивание {} с HuggingFace…", info.display_name);
            s.local_llm_ui
                .download_progress
                .insert(model_id.clone(), (1, "Подключение к HuggingFace…".into()));
            return Some(Mode::Gguf(
                info.display_name,
                info.download_url,
                info.mmproj_url,
                info.size_mb,
                s.config.gemini.proxy_url.clone(),
                s.platform.paths().models_dir.clone(),
            ));
        }

        if s.ai_panel.pulling_model_id.is_some() {
            return None;
        }
        s.ai_panel.pulling_model_id = Some(model_id.clone());
        s.ai_panel.pull_progress_pct = 0;
        s.ai_panel.local_status_tone = 1;
        s.ai_panel.local_status_text = format!("Загрузка модели {model_id} через Ollama…");
        let ep = if !s.config.local_llm.endpoint_url.trim().is_empty() {
            s.config.local_llm.endpoint_url.clone()
        } else {
            s.ai_panel.prefs.local_endpoint_url.clone()
        };
        Some(Mode::Ollama(ep, Arc::new(AtomicBool::new(false))))
    });
    refresh(state, weak);

    match task {
        Some(Mode::Gguf(name, url, mmproj_url, size_mb, proxy, models_dir)) => {
            spawn_gguf_download(
                model_id,
                name,
                url,
                mmproj_url,
                size_mb,
                proxy,
                models_dir,
                true,
                state.clone(),
                weak.clone(),
            );
        }
        Some(Mode::Ollama(endpoint, cancel)) => {
            let (st_bg, w_bg, mid_bg) = (state.clone(), weak.clone(), model_id);
            std::thread::spawn(move || {
                let mut last_tick = Instant::now();
                let (st_p, w_p) = (st_bg.clone(), w_bg.clone());
                let res = pull_ollama_model(&endpoint, &mid_bg, &cancel, |pct, status| {
                    if last_tick.elapsed().as_millis() >= 250 || pct == 100 {
                        last_tick = Instant::now();
                        let (st_u, w_u) = (st_p.clone(), w_p.clone());
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Ok(mut s) = st_u.lock() {
                                s.ai_panel.pull_progress_pct = pct;
                                s.ai_panel.local_status_tone = 1;
                                s.ai_panel.local_status_text = format!("Загрузка: {status} ({pct}%)");
                                if let Some(ui) = w_u.upgrade() {
                                    project_to_ui(&s, &ui);
                                }
                            }
                        });
                    }
                });
                let _ = slint::invoke_from_event_loop(move || {
                    let ok = if let Ok(mut s) = st_bg.lock() {
                        s.ai_panel.pulling_model_id = None;
                        s.ai_panel.pull_progress_pct = 0;
                        match res {
                            Ok(()) => {
                                s.ai_panel.prefs.local_model_name = mid_bg.clone();
                                s.config.local_llm.external_model_name = mid_bg.clone();
                                let prefs = s.ai_panel.prefs.clone();
                                let _ = s.store.save_ai_studio_prefs(&prefs);
                                s.ai_panel.local_status_tone = 0;
                                s.ai_panel.local_status_text =
                                    format!("Модель {mid_bg} успешно загружена и выбрана!");
                                true
                            }
                            Err(err) => {
                                s.ai_panel.local_status_tone = 2;
                                s.ai_panel.local_status_text = format!(
                                    "Ошибка загрузки {mid_bg}: {err}. Для работы без Ollama выберите «Встроенный GGUF» выше."
                                );
                                false
                            }
                        }
                    } else {
                        false
                    };
                    if ok {
                        spawn_discover_local_models(&st_bg, &w_bg);
                    } else if let Ok(s) = st_bg.lock() {
                        if let Some(ui) = w_bg.upgrade() {
                            project_to_ui(&s, &ui);
                        }
                    }
                });
            });
        }
        None => {}
    }
}

pub fn select_local_model_unified(s: &mut AppState, model_id: &str) {
    if !cfg!(target_os = "android") && s.config.local_llm.provider == LocalLlmProvider::EmbeddedLlamaServer {
        shutdown_local_llm_server();
        s.config.local_llm.active_model_id = model_id.to_string();
        let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
        sync_embedded_local_readiness(s);
    } else {
        s.ai_panel.prefs.local_model_name = model_id.to_string();
        s.config.local_llm.external_model_name = model_id.to_string();
        let prefs = s.ai_panel.prefs.clone();
        let _ = s.store.save_ai_studio_prefs(&prefs);
        let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
    }
    s.ai_panel.error_text.clear();
}

pub fn bind_ai_studio_local_and_style_callbacks(
    g: &AiPanelState<'_>,
    state: &Arc<Mutex<AppState>>,
    weak: &Weak<MainWindow>,
) {
    let (st, w) = (state.clone(), weak.clone());
    g.on_set_local_provider(move |p| {
        let prov = if p.as_str() == "external" {
            LocalLlmProvider::ExternalApi
        } else {
            LocalLlmProvider::EmbeddedLlamaServer
        };
        if prov == LocalLlmProvider::ExternalApi {
            shutdown_local_llm_server();
        }
        if let Ok(mut s) = st.lock() {
            s.config.local_llm.provider = prov;
            s.ai_panel.local_server_checked = false;
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
        }
        spawn_discover_local_models(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_install_local_server(move || {
        shutdown_local_llm_server();
        let task = st.lock().ok().and_then(|mut s| {
            if s.local_llm_ui.runtime_downloading {
                return None;
            }
            s.local_llm_ui.runtime_downloading = true;
            s.local_llm_ui.runtime_progress = 2;
            s.ai_panel.local_status_tone = 1;
            s.ai_panel.local_status_text =
                format!("Загрузка llama-server.exe ({})…", s.config.local_llm.gpu_backend.label_ru());
            Some((
                s.platform.paths().models_dir.clone(),
                s.config.gemini.proxy_url.clone(),
                s.config.local_llm.gpu_backend,
            ))
        });
        refresh(&st, &w);
        if let Some((models_dir, proxy, gpu_backend)) = task {
            spawn_llama_server_install(models_dir, proxy, gpu_backend, st.clone(), w.clone());
        }
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_stop_local_server(move || {
        shutdown_local_llm_server();
        if let Ok(mut s) = st.lock() {
            sync_embedded_local_readiness(&mut s);
            s.set_toast("Сервер llama-server выгружен из ОЗУ", None);
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_select_local_model(move |mid| {
        if let Ok(mut s) = st.lock() {
            select_local_model_unified(&mut s, mid.as_str());
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_refresh_local_models(move || {
        if let (Ok(mut s), Some(u)) = (st.lock(), w.upgrade()) {
            let ep = u.global::<AiPanelState>().get_local_endpoint_input().trim().to_string();
            if !ep.is_empty() {
                s.ai_panel.prefs.local_endpoint_url = ep.clone();
                s.config.local_llm.endpoint_url = ep;
                let prefs = s.ai_panel.prefs.clone();
                let _ = s.store.save_ai_studio_prefs(&prefs);
                let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
            }
        }
        spawn_discover_local_models(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_pull_local_model(move |mid| {
        spawn_pull_or_download_local_model(&st, &w, mid.to_string());
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_save_style_and_models(move |style, endpoint| {
        if let Ok(mut s) = st.lock() {
            s.ai_panel.prefs.style_prompt = style.trim().to_string();
            let ep = endpoint.trim().to_string();
            if !ep.is_empty() {
                s.ai_panel.prefs.local_endpoint_url = ep.clone();
                s.config.local_llm.endpoint_url = ep;
            }
            let prefs = s.ai_panel.prefs.clone();
            let _ = s.store.save_ai_studio_prefs(&prefs);
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
            s.set_toast("Настройки ИИ-Студии сохранены", None);
        }
        refresh(&st, &w);
    });
}
