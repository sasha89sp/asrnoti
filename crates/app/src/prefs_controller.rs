use crate::controller::refresh;
use crate::state::AppState;
use chrono::Utc;
use slint::ComponentHandle;
use std::sync::{Arc, Mutex};
use voicenote_core::{
    generate_joplin_id, Language, LocalLlmGpuBackend, LocalLlmProvider, LocalLlmUsageMode, Note,
    NoteRevision, OfflineSttMode,
};
use voicenote_infra::{
    list_local_llm_models, local_llm_active_offload_label, local_llm_server_running_info,
    resolve_active_offline_model_id, save_json_atomic, shutdown_local_llm_server,
};
use voicenote_platform::copy_text_to_clipboard;
use voicenote_ui::{AppPrefsState, DiagnosticsState, MainWindow};

const AUTO_REVISION_INTERVAL_MS: i64 = 10 * 60 * 1000;

/// Binds `AppPrefsState` global callbacks (independent Tasks visibility toggles and
/// Joplin-style version history retention period).
pub fn bind_app_prefs_callbacks(ui: &MainWindow, state: &Arc<Mutex<AppState>>) {
    let g = ui.global::<AppPrefsState>();
    let weak = ui.as_weak();

    let (st, w) = (state.clone(), weak.clone());
    g.on_set_show_tasks_in_all_notes(move |show| {
        if let Ok(mut s) = st.lock() {
            s.config.show_tasks_in_all_notes = show;
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
            s.set_toast(
                if show {
                    "Задачи показаны во «Всех заметках»"
                } else {
                    "Задачи скрыты из «Всех заметок» (доступны в «Задачи»)"
                },
                None,
            );
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_set_show_tasks_in_notebooks(move |show| {
        if let Ok(mut s) = st.lock() {
            s.config.show_tasks_in_notebooks = show;
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
            s.set_toast(
                if show {
                    "Задачи показаны внутри обычных блокнотов"
                } else {
                    "Задачи скрыты из обычных блокнотов"
                },
                None,
            );
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_set_revision_retention_days(move |days| {
        if let Ok(mut s) = st.lock() {
            let clamped = days.clamp(7, 3650) as u16;
            s.config.revision_retention_days = clamped;
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
            let _ = s.store.prune_revisions_older_than(clamped);
            s.set_toast(format!("История версий заметок: хранение {clamped} дн."), None);
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_set_ai_studio_sidebar_captures_context(move |capture| {
        if let Ok(mut s) = st.lock() {
            s.config.ai_studio_sidebar_captures_context = capture;
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
            s.set_toast(
                if capture {
                    "ИИ-Студия из меню: будет захватывать текущий контекст"
                } else {
                    "ИИ-Студия из меню: открывается как свободный чат"
                },
                None,
            );
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_set_llm_gpu_backend(move |backend_key| {
        let backend = LocalLlmGpuBackend::from_key(backend_key.as_str());
        shutdown_local_llm_server();
        let mut bg_probe_dir = None;
        if let Ok(mut s) = st.lock() {
            s.config.local_llm.gpu_backend = backend;
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
            if !cfg!(target_os = "android") && s.config.local_llm.provider == LocalLlmProvider::EmbeddedLlamaServer {
                crate::ai_local_bridge::sync_embedded_local_readiness(&mut s);
            }
            let md = s.platform.paths().models_dir.clone();
            let installed = voicenote_infra::detect_installed_llama_backend(&md);
            let needs = voicenote_infra::needs_backend_reinstall(&md, backend);
            if installed != "none" && !voicenote_infra::has_cached_device_probe(&md) {
                bg_probe_dir = Some(md);
            }
            let msg = if needs {
                format!("Режим {}: нажмите «Поставить под GPU» для загрузки CUDA/Vulkan-движка", backend.label_ru())
            } else if installed == "none" {
                format!("Выбран режим {}: при скачивании загрузится нужная сборка", backend.label_ru())
            } else {
                format!("Выбран режим вычислений: {}", backend.label_ru())
            };
            s.set_toast(msg, None);
        }
        refresh(&st, &w);
        if let Some(md) = bg_probe_dir {
            let (st_p, w_p) = (st.clone(), w.clone());
            std::thread::spawn(move || {
                if !voicenote_infra::probe_and_cache_llama_devices(&md).is_empty() {
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Ok(mut s) = st_p.lock() {
                            if !cfg!(target_os = "android")
                                && s.config.local_llm.provider == LocalLlmProvider::EmbeddedLlamaServer
                            {
                                crate::ai_local_bridge::sync_embedded_local_readiness(&mut s);
                            }
                            if let Some(ui) = w_p.upgrade() {
                                crate::presenter::project_to_ui(&s, &ui);
                            }
                        }
                    });
                }
            });
        }
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_cycle_stt_route_mode(move || {
        if let Ok(mut s) = st.lock() {
            let en = s.config.language == Language::En;
            let next = match s.config.audio.offline_mode {
                OfflineSttMode::Hybrid => OfflineSttMode::LocalEngine,
                OfflineSttMode::LocalEngine => OfflineSttMode::QueueOnly,
                OfflineSttMode::QueueOnly => OfflineSttMode::Hybrid,
            };
            s.config.audio.offline_mode = next;
            s.bump_config_rev();
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
            let msg = match next {
                OfflineSttMode::LocalEngine => {
                    if en {
                        "Voice engine: Local offline only"
                    } else {
                        "Движок речи: Только локально (офлайн)"
                    }
                }
                OfflineSttMode::QueueOnly => {
                    if en {
                        "Voice engine: Cloud (Gemini)"
                    } else {
                        "Движок речи: Облако (Gemini)"
                    }
                }
                OfflineSttMode::Hybrid => {
                    if en {
                        "Voice engine: Auto (Gemini → Local)"
                    } else {
                        "Движок речи: Авто (Gemini → Локально)"
                    }
                }
            };
            s.set_toast(msg, None);
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_unload_local_llm_now(move || {
        shutdown_local_llm_server();
        if let Ok(mut s) = st.lock() {
            let en = s.config.language == Language::En;
            s.push_log("[llm] Локальная LLM выгружена из памяти пользователем");
            s.set_toast(
                if en {
                    "Local LLM unloaded from RAM/VRAM"
                } else {
                    "Локальная LLM выгружена из памяти"
                },
                None,
            );
        }
        refresh(&st, &w);
    });

    let diag = ui.global::<DiagnosticsState>();
    let (st, w) = (state.clone(), weak.clone());
    diag.on_copy_bottleneck_report(move || {
        if let Ok(mut s) = st.lock() {
            s.refresh_diagnostics();
            let report = s.bottleneck.format_report();
            let _ = copy_text_to_clipboard(&report);
            s.set_toast("Отчёт анализатора скопирован в буфер", None);
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    diag.on_copy_full_diagnostics(move || {
        crate::platform_controller::copy_and_save_full_diagnostics(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    diag.on_reset_bottleneck_stats(move || {
        if let Ok(mut s) = st.lock() {
            s.refresh_diagnostics();
            s.bottleneck.reset();
            s.set_toast("Пиковые значения и журнал медленных операций сброшены", None);
        }
        refresh(&st, &w);
    });

    crate::engine_popover_controller::bind_engine_popover_callbacks(ui, state);
    crate::display_prefs_controller::bind_display_prefs_callbacks(ui, state);
}

/// Joplin-style version history snapshot: captures a full note snapshot every 10 minutes
/// during regular edits (or immediately when `force == true`, e.g. before AI edits/rollbacks),
/// deduplicating identical consecutive snapshots and pruning revisions older than `revision_retention_days`.
pub fn maybe_snapshot_note_revision(s: &mut AppState, note: &Note, origin: &str, force: bool) {
    let now_ms = Utc::now().timestamp_millis();
    if !force {
        if let Some(&last_ts) = s.last_revision_at.get(&note.id) {
            if now_ms.saturating_sub(last_ts) < AUTO_REVISION_INTERVAL_MS {
                return;
            }
        }
    }
    if note.title.trim().is_empty() && note.body_smart.trim().is_empty() {
        return;
    }
    if let Some(latest) = s.store.list_revisions(&note.id).first() {
        if latest.title == note.title && latest.body == note.body_smart {
            s.last_revision_at.insert(note.id.clone(), now_ms);
            return;
        }
    }
    let rev = NoteRevision {
        id: generate_joplin_id(),
        note_id: note.id.clone(),
        title: note.title.clone(),
        body: note.body_smart.clone(),
        created_at: now_ms,
        origin: origin.to_string(),
    };
    if s.store.add_revision(rev).is_ok() {
        s.last_revision_at.insert(note.id.clone(), now_ms);
        let _ = s.store.prune_revisions_older_than(s.config.revision_retention_days);
    }
}

fn short_offline_stt_label(model_id: &str, en: bool) -> String {
    let low = model_id.to_ascii_lowercase();
    if low.contains("gigaam") {
        "GigaAM".into()
    } else if low.contains("parakeet") {
        "Parakeet".into()
    } else if low.contains("whisper") {
        "Whisper".into()
    } else if low.contains("vosk") {
        "Vosk".into()
    } else if low == "os-system-stt" {
        if en { "OS STT" } else { "ОС" }.into()
    } else {
        model_id.chars().take(12).collect()
    }
}

fn short_local_llm_label(state: &AppState, en: bool) -> String {
    let cfg = &state.config.local_llm;
    if cfg.provider == LocalLlmProvider::ExternalApi {
        let m = cfg.external_model_name.trim();
        if m.is_empty() {
            return "Ollama/API".into();
        }
        return m.split(':').next().unwrap_or(m).chars().take(14).collect();
    }
    let models = list_local_llm_models(&state.platform.paths().models_dir, &cfg.custom_gguf_path);
    let active = models
        .iter()
        .find(|m| m.installed && m.id == cfg.active_model_id)
        .or_else(|| models.iter().find(|m| m.installed));
    if let Some(m) = active {
        let name = m.display_name.split('(').next().unwrap_or(&m.display_name).trim();
        return name.chars().take(14).collect();
    }
    if en { "Local" } else { "Лок." }.into()
}

/// Projects active STT & LLM engine indicators (Cloud / Auto / Local) and live llama-server
/// status into `AppPrefsState` for instant visibility in the status bar, capture bar, and player.
pub fn project_engine_badges_to_ui(state: &AppState, ui: &MainWindow) {
    let en = state.config.language == Language::En;
    let g = ui.global::<AppPrefsState>();
    let has_gemini = !state.gemini_api_key.trim().is_empty();
    let gemini_ok = state.gemini_key_state == 2;
    let gemini_err = state.gemini_key_state == 3;

    let raw_models = state.model_manager.list_models();
    let active_offline_id = resolve_active_offline_model_id(
        &raw_models,
        &state.config.audio.preferred_offline_model_id,
    );
    let offline_label = if active_offline_id.is_empty() {
        None
    } else {
        Some(short_offline_stt_label(&active_offline_id, en))
    };

    let (route_key, chip_lbl, stt_badge, stt_tone, retrans_tt) = match state.config.audio.offline_mode {
        OfflineSttMode::LocalEngine => {
            let chip = if en { "Local" } else { "Локально" };
            if let Some(ref name) = offline_label {
                let badge = if en {
                    format!("STT: {name} (local)")
                } else {
                    format!("STT: {name} (лок.)")
                };
                let tt = if en {
                    format!("Retranscribe locally via {name}")
                } else {
                    format!("Перераспознать локально через {name}")
                };
                ("local", chip, badge, 1, tt)
            } else {
                let badge = if en { "STT: no local model" } else { "STT: нет офлайн-модели" }.into();
                let tt = if en { "Download an offline STT model in Settings" } else { "Установите офлайн-модель STT в Настройках" }.into();
                ("local", chip, badge, 3, tt)
            }
        }
        OfflineSttMode::QueueOnly => {
            let chip = if en { "Cloud" } else { "Облако" };
            let (badge, tone) = if gemini_ok {
                ("STT: Gemini".into(), 2)
            } else if gemini_err {
                (if en { "STT: Gemini error" } else { "STT: ошибка Gemini" }.into(), 4)
            } else if has_gemini {
                ("STT: Gemini".into(), 0)
            } else {
                (if en { "STT: no Gemini key" } else { "STT: нет ключа" }.into(), 3)
            };
            let tt = if en {
                "Retranscribe via Gemini (cloud)"
            } else {
                "Перераспознать через Gemini (облако)"
            }
            .into();
            ("queue", chip, badge, tone, tt)
        }
        OfflineSttMode::Hybrid => {
            let chip = if en { "Auto" } else { "Авто" };
            if has_gemini {
                let badge = match offline_label {
                    Some(ref name) => format!("STT: Gemini → {name}"),
                    None => "STT: Gemini".into(),
                };
                let tone = if gemini_ok { 2 } else if gemini_err { 3 } else { 0 };
                let tt = match offline_label {
                    Some(ref name) if en => format!("Retranscribe: Auto (Gemini → {name})"),
                    Some(ref name) => format!("Перераспознать: Авто (Gemini → {name})"),
                    None if en => "Retranscribe via Gemini (cloud)".into(),
                    None => "Перераспознать через Gemini (облако)".into(),
                };
                ("hybrid", chip, badge, tone, tt)
            } else if let Some(ref name) = offline_label {
                let badge = if en {
                    format!("STT: {name} (local)")
                } else {
                    format!("STT: {name} (лок.)")
                };
                let tt = if en {
                    format!("Retranscribe locally via {name}")
                } else {
                    format!("Перераспознать локально через {name}")
                };
                ("hybrid", chip, badge, 1, tt)
            } else {
                let badge = if en { "STT: not configured" } else { "STT: не настроен" }.into();
                let tt = if en { "Configure Gemini or offline STT in Settings" } else { "Настройте Gemini или офлайн-STT" }.into();
                ("hybrid", chip, badge, 3, tt)
            }
        }
    };

    g.set_stt_route_mode(route_key.into());
    g.set_stt_route_chip_label(chip_lbl.into());
    g.set_stt_badge_text(stt_badge.into());
    g.set_stt_badge_tone(stt_tone);
    g.set_stt_retranscribe_tooltip(retrans_tt.into());

    let running_info = local_llm_server_running_info();
    let server_running = running_info.is_some();
    let short_llm = short_local_llm_label(state, en);
    let ai_pfx = if en { "AI" } else { "ИИ" };

    let (llm_badge, llm_tone) = match state.config.local_llm.usage_mode {
        LocalLlmUsageMode::Off => {
            if gemini_ok {
                (format!("{ai_pfx}: Gemini"), 2)
            } else if gemini_err {
                (
                    if en { "AI: Gemini error" } else { "ИИ: ошибка Gemini" }.into(),
                    4,
                )
            } else if has_gemini {
                (format!("{ai_pfx}: Gemini"), 0)
            } else {
                (
                    if en { "AI: no key" } else { "ИИ: нет ключа" }.into(),
                    0,
                )
            }
        }
        LocalLlmUsageMode::Always => {
            let hw = if state.config.local_llm.provider == LocalLlmProvider::EmbeddedLlamaServer {
                if server_running {
                    let gpu = voicenote_infra::local_llm_active_gpu_short_name();
                    if !gpu.is_empty() {
                        format!(" · {gpu}")
                    } else if local_llm_active_offload_label().contains("GPU") {
                        " · GPU".to_string()
                    } else {
                        " · CPU".to_string()
                    }
                } else {
                    String::new()
                }
            } else {
                " · API".to_string()
            };
            (format!("{ai_pfx}: {short_llm}{hw}"), 1)
        }
        LocalLlmUsageMode::OfflineFallback => {
            let lbl = if has_gemini {
                if en {
                    format!("{ai_pfx}: Auto ({short_llm})")
                } else {
                    format!("{ai_pfx}: Авто ({short_llm})")
                }
            } else {
                format!("{ai_pfx}: {short_llm}")
            };
            let tone = if gemini_ok { 2 } else { 1 };
            (lbl, tone)
        }
    };

    let server_tt = if let Some((port, model)) = running_info {
        if en {
            format!("Local LLM running on 127.0.0.1:{port} ({model}) · click to open settings")
        } else {
            format!("Локальная LLM активна на 127.0.0.1:{port} ({model}) · клик для настроек")
        }
    } else if en {
        "Active AI engine · click to configure".into()
    } else {
        "Активный ИИ-движок · клик для настройки".into()
    };

    g.set_llm_badge_text(llm_badge.into());
    g.set_llm_badge_tone(llm_tone);
    g.set_llm_server_running(server_running);
    g.set_llm_server_tooltip(server_tt.into());
    crate::engine_popover_controller::project_engine_popover_options(state, ui);
}
