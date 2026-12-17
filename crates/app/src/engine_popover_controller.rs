use crate::controller::refresh;
use crate::state::AppState;
use slint::{ComponentHandle, ModelRc, VecModel};
use std::sync::{Arc, Mutex};
use voicenote_core::{
    ExcelImportEngine, Language, LocalLlmProvider, LocalLlmUsageMode, MarkdownPreviewEngine,
    OfflineSttMode, TableFormulaEngine,
};
use voicenote_infra::{
    list_local_llm_models, resolve_active_offline_model_id, save_json_atomic,
    shutdown_local_llm_server,
};
use voicenote_ui::{AppPrefsState, EngineOptionUiItem, MainWindow};

/// Binds quick-switcher callbacks on `AppPrefsState` (STT mode/model, Local LLM mode/model,
/// settings deep-link, note PDF export, and clipboard image paste).
pub fn bind_engine_popover_callbacks(ui: &MainWindow, state: &Arc<Mutex<AppState>>) {
    let g = ui.global::<AppPrefsState>();
    let weak = ui.as_weak();

    let (st, w) = (state.clone(), weak.clone());
    g.on_quick_set_stt_mode(move |mode| {
        if let Ok(mut s) = st.lock() {
            let en = s.config.language == Language::En;
            let next = match mode.as_str() {
                "local" => OfflineSttMode::LocalEngine,
                "queue" => OfflineSttMode::QueueOnly,
                _ => OfflineSttMode::Hybrid,
            };
            s.config.audio.offline_mode = next;
            s.bump_config_rev();
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
            let msg = match next {
                OfflineSttMode::LocalEngine => if en { "STT: Local offline" } else { "STT: Только локально" },
                OfflineSttMode::QueueOnly => if en { "STT: Cloud (Gemini)" } else { "STT: Облако (Gemini)" },
                OfflineSttMode::Hybrid => if en { "STT: Auto (Gemini → Local)" } else { "STT: Авто (Gemini → Локально)" },
            };
            s.set_toast(msg, None);
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_quick_select_stt_model(move |model_id| {
        if let Ok(mut s) = st.lock() {
            let id = model_id.to_string();
            s.config.audio.preferred_offline_model_id = id.clone();
            s.bump_config_rev();
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
            s.set_toast(format!("Офлайн-модель STT: {id}"), None);
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_quick_set_llm_mode(move |mode| {
        let next = match mode.as_str() {
            "off" => LocalLlmUsageMode::Off,
            "always" => LocalLlmUsageMode::Always,
            _ => LocalLlmUsageMode::OfflineFallback,
        };
        if next == LocalLlmUsageMode::Off {
            shutdown_local_llm_server();
        }
        if let Ok(mut s) = st.lock() {
            let en = s.config.language == Language::En;
            s.config.local_llm.usage_mode = next;
            s.bump_config_rev();
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
            let msg = match next {
                LocalLlmUsageMode::Off => if en { "AI: Gemini cloud only" } else { "ИИ: Только Gemini (облако)" },
                LocalLlmUsageMode::OfflineFallback => if en { "AI: Auto (Gemini → Local LLM)" } else { "ИИ: Авто (офлайн-резерв LLM)" },
                LocalLlmUsageMode::Always => if en { "AI: Always Local LLM" } else { "ИИ: Всегда локальная LLM" },
            };
            s.set_toast(msg, None);
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_quick_select_llm_model(move |model_id| {
        shutdown_local_llm_server();
        if let Ok(mut s) = st.lock() {
            let id = model_id.to_string();
            s.config.local_llm.active_model_id = id.clone();
            if s.config.local_llm.usage_mode == LocalLlmUsageMode::Off {
                s.config.local_llm.usage_mode = LocalLlmUsageMode::OfflineFallback;
            }
            if !cfg!(target_os = "android")
                && s.config.local_llm.provider == LocalLlmProvider::EmbeddedLlamaServer
            {
                crate::ai_local_bridge::sync_embedded_local_readiness(&mut s);
            }
            s.bump_config_rev();
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
            s.set_toast(format!("Выбрана локальная LLM: {id}"), None);
        }
        refresh(&st, &w);
    });

    let w = weak.clone();
    g.on_open_settings_section(move |section| {
        if let Some(ui) = w.upgrade() {
            ui.set_settings_tab(section);
            ui.set_in_settings(true);
        }
    });

    g.on_settings_search_match(|query, keywords| {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return true;
        }
        let kw = keywords.to_lowercase();
        q.split_whitespace().all(|tok| kw.contains(tok))
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_export_note_pdf(move || {
        crate::note_export_paste::export_selected_note_pdf(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_try_paste_clipboard_image(move || {
        crate::note_export_paste::try_paste_clipboard_image(&st, &w)
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_prepare_paste_mode(move |mode| {
        crate::note_export_paste::prepare_paste_mode(&st, &w, mode.as_str())
    });

    let st = state.clone();
    g.on_finish_paste_restore(move || {
        crate::note_export_paste::finish_paste_restore(&st);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_set_markdown_engine(move |key| {
        let engine = MarkdownPreviewEngine::from_key(key.as_str());
        if let Ok(mut s) = st.lock() {
            let en = s.config.language == Language::En;
            s.config.engines.markdown_preview = engine;
            s.bump_config_rev();
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
            let msg = match engine {
                MarkdownPreviewEngine::BuiltIn => {
                    if en { "Markdown preview: Built-in" } else { "Предпросмотр Markdown: Встроенный" }
                }
                MarkdownPreviewEngine::Comrak => {
                    if en { "Markdown preview: Comrak (GFM)" } else { "Предпросмотр Markdown: Comrak (GFM)" }
                }
                MarkdownPreviewEngine::PulldownCmark => {
                    if en { "Markdown preview: pulldown-cmark" } else { "Предпросмотр Markdown: pulldown-cmark" }
                }
            };
            s.set_toast(msg, None);
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_set_formula_engine(move |key| {
        let engine = TableFormulaEngine::from_key(key.as_str());
        if let Ok(mut s) = st.lock() {
            let en = s.config.language == Language::En;
            s.config.engines.table_formula = engine;
            s.bump_config_rev();
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
            let msg = match engine {
                TableFormulaEngine::BuiltIn => {
                    if en { "Table formulas: Built-in" } else { "Формулы таблиц: Встроенный движок" }
                }
                TableFormulaEngine::IronCalc => {
                    if en { "Table formulas: IronCalc (180+ Excel functions)" } else { "Формулы таблиц: IronCalc (180+ функций Excel)" }
                }
            };
            s.set_toast(msg, None);
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_set_excel_import_engine(move |key| {
        let engine = ExcelImportEngine::from_key(key.as_str());
        if let Ok(mut s) = st.lock() {
            let en = s.config.language == Language::En;
            s.config.engines.excel_import = engine;
            s.bump_config_rev();
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
            let msg = match engine {
                ExcelImportEngine::FastCalamine => {
                    if en { "Excel import: Fast (calamine)" } else { "Импорт Excel: Быстрый (calamine)" }
                }
                ExcelImportEngine::StyledUmya => {
                    if en { "Excel import: Styled (umya-spreadsheet)" } else { "Импорт Excel: Со стилями (umya-spreadsheet)" }
                }
            };
            s.set_toast(msg, None);
        }
        refresh(&st, &w);
    });
}

/// Projects installed STT & LLM options and active LLM usage key into `AppPrefsState`
/// so the status-bar popover stays lightweight and always up to date.
pub fn project_engine_popover_options(state: &AppState, ui: &MainWindow) {
    let g = ui.global::<AppPrefsState>();
    let llm_mode_key = match state.config.local_llm.usage_mode {
        LocalLlmUsageMode::Off => "off",
        LocalLlmUsageMode::OfflineFallback => "offline",
        LocalLlmUsageMode::Always => "always",
    };
    g.set_llm_usage_mode_key(llm_mode_key.into());
    g.set_markdown_engine_key(state.config.engines.markdown_preview.as_key().into());
    g.set_formula_engine_key(state.config.engines.table_formula.as_key().into());
    g.set_excel_import_engine_key(state.config.engines.excel_import.as_key().into());

    let raw_stt = state.model_manager.list_models();
    let active_stt_id = resolve_active_offline_model_id(
        &raw_stt,
        &state.config.audio.preferred_offline_model_id,
    );
    let stt_items: Vec<EngineOptionUiItem> = raw_stt
        .into_iter()
        .filter(|m| m.installed)
        .map(|m| {
            let short = m
                .display_name
                .split('(')
                .next()
                .unwrap_or(&m.display_name)
                .trim()
                .to_string();
            let badge = if m.id == "os-system-stt" {
                "ОС".into()
            } else if m.size_mb > 0 {
                format!("{} МБ", m.size_mb)
            } else {
                String::new()
            };
            EngineOptionUiItem {
                is_active: m.id == active_stt_id,
                id: m.id.into(),
                label: short.into(),
                badge: badge.into(),
            }
        })
        .collect();
    g.set_stt_quick_models(ModelRc::new(VecModel::from(stt_items)));

    let raw_llm = list_local_llm_models(
        &state.platform.paths().models_dir,
        &state.config.local_llm.custom_gguf_path,
    );
    let active_llm_id = raw_llm
        .iter()
        .find(|m| m.installed && m.id == state.config.local_llm.active_model_id)
        .or_else(|| raw_llm.iter().find(|m| m.installed))
        .map(|m| m.id.clone())
        .unwrap_or_default();
    let llm_items: Vec<EngineOptionUiItem> = raw_llm
        .into_iter()
        .filter(|m| m.installed)
        .map(|m| {
            let short = m
                .display_name
                .split('(')
                .next()
                .unwrap_or(&m.display_name)
                .trim()
                .to_string();
            let actual_mb = m.installed_bytes as f64 / (1024.0 * 1024.0);
            let badge = if actual_mb > 0.5 {
                format!("{actual_mb:.0} МБ")
            } else if m.size_mb > 0 {
                format!("~{} МБ", m.size_mb)
            } else {
                String::new()
            };
            EngineOptionUiItem {
                is_active: m.id == active_llm_id,
                id: m.id.into(),
                label: short.into(),
                badge: badge.into(),
            }
        })
        .collect();
    g.set_llm_quick_models(ModelRc::new(VecModel::from(llm_items)));
}
