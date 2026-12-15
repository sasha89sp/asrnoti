use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use voicenote_core::{
    default_offline_vision_catalog, generate_joplin_id, is_vision_capable_model, AiContextItem,
    AiCustomCommand, AiEngineKind, AiStudioMessage, AiStudioPrefs, AiStudioSession, AiTargetKind,
    LocalLlmConfig, LocalLlmProvider, ScopeFilter,
};
use voicenote_infra::{
    list_local_llm_models, load_json_or_default, save_json_atomic, AiAttachmentInput,
    AiPanelContextMode, AiPanelResult, AiTableScope, DiscoveredLocalModel, NoteStore,
    QueuedReceiptItem,
};

pub const AI_RECEIPT_QUEUE_FILE: &str = "ai_receipt_queue.json";

/// Runtime state for the 2-column «✦ ИИ-Студия» (`Ctrl+J`).
pub struct UniversalAiPanelState {
    pub open: bool,
    pub context_mode: AiPanelContextMode,
    pub engine: AiEngineKind,
    pub table_scope: AiTableScope,
    pub active_target: AiTargetKind,
    pub right_pane_mode: String,
    pub note_preview_mode: String,
    pub mobile_tab: String,
    pub split_ratio: f32,
    pub active_profile_id: String,

    pub context_items: Vec<AiContextItem>,
    pub messages: Vec<AiStudioMessage>,
    pub session_id: String,
    pub sessions: Vec<AiStudioSession>,
    pub custom_commands: Vec<AiCustomCommand>,
    pub prefs: AiStudioPrefs,

    pub busy: bool,
    pub voice_recording: bool,
    pub streaming_text: String,
    pub status_text: String,
    pub error_text: String,
    pub last_prompt: String,
    pub last_action_id: Option<String>,
    pub last_force_structured: bool,
    pub json_fallback_visible: bool,
    pub rev_conflict_text: String,
    pub restored_links_count: usize,
    pub preview_note_before: String,

    pub attachments: Vec<AiAttachmentInput>,
    pub attachment_summary_cache: HashMap<String, String>,
    pub offline_queue: Vec<QueuedReceiptItem>,
    pub preview: Option<AiPanelResult>,
    pub cancel_flag: Arc<AtomicBool>,

    pub local_server_checked: bool,
    pub local_server_ok: bool,
    pub local_status_tone: i32,
    pub local_status_text: String,
    pub discovered_local_models: Vec<DiscoveredLocalModel>,
    pub pulling_model_id: Option<String>,
    pub pull_progress_pct: u8,

    pub active_context_key: String,
    pub picker_open: bool,
    pub picker_tab: String,
    pub picker_query: String,
    pub history_open: bool,
    pub style_open: bool,
    pub notes_selection_mode: bool,
    pub previous_scope: ScopeFilter,
    pub active_preview_msg_id: String,
    pub agent_mode: String,
    pub dock_mode: String,
    pub expanded_thinking_ids: HashSet<String>,
}

impl UniversalAiPanelState {
    pub fn bootstrap(store: &dyn NoteStore, data_root: &Path) -> Self {
        let offline_queue: Vec<QueuedReceiptItem> =
            load_json_or_default(&data_root.join(AI_RECEIPT_QUEUE_FILE)).unwrap_or_default();
        let prefs = store.load_ai_studio_prefs();
        let sessions = store.list_ai_sessions();
        let custom_commands = store.list_ai_custom_commands();
        let engine = AiEngineKind::from_key(&prefs.engine_key);
        let split_ratio = (f32::from(prefs.split_ratio_pct) / 100.0).clamp(0.32, 0.68);
        let prefs_agent = prefs.agent_mode.clone();
        let prefs_dock = prefs.dock_mode.clone();
        Self {
            open: false,
            context_mode: AiPanelContextMode::Notes,
            engine,
            table_scope: AiTableScope::HeaderPlus20,
            active_target: AiTargetKind::ActiveNoteReplace,
            right_pane_mode: "overview".into(),
            note_preview_mode: "result".into(),
            mobile_tab: "chat".into(),
            split_ratio,
            active_profile_id: String::new(),
            context_items: Vec::new(),
            messages: Vec::new(),
            session_id: generate_joplin_id(),
            sessions,
            custom_commands,
            prefs,
            busy: false,
            voice_recording: false,
            streaming_text: String::new(),
            status_text: String::new(),
            error_text: String::new(),
            last_prompt: String::new(),
            last_action_id: None,
            last_force_structured: false,
            json_fallback_visible: false,
            rev_conflict_text: String::new(),
            restored_links_count: 0,
            preview_note_before: String::new(),
            attachments: Vec::new(),
            attachment_summary_cache: HashMap::new(),
            offline_queue,
            preview: None,
            cancel_flag: Arc::new(AtomicBool::new(false)),
            local_server_checked: false,
            local_server_ok: false,
            local_status_tone: 1,
            local_status_text: String::new(),
            discovered_local_models: Vec::new(),
            pulling_model_id: None,
            pull_progress_pct: 0,
            active_context_key: String::new(),
            picker_open: false,
            picker_tab: "all".into(),
            picker_query: String::new(),
            history_open: false,
            style_open: false,
            notes_selection_mode: false,
            previous_scope: ScopeFilter::All,
            active_preview_msg_id: String::new(),
            agent_mode: if prefs_agent.is_empty() { "ask".into() } else { prefs_agent },
            dock_mode: if prefs_dock.is_empty() { "dock".into() } else { prefs_dock },
            expanded_thinking_ids: HashSet::new(),
        }
    }

    pub fn persist_offline_queue(&self, data_root: &Path) {
        let _ = save_json_atomic(&data_root.join(AI_RECEIPT_QUEUE_FILE), &self.offline_queue);
    }

    pub fn active_local_model_supports_vision(&self, cfg: &LocalLlmConfig, models_dir: &Path) -> bool {
        if !cfg!(target_os = "android") && cfg.provider == LocalLlmProvider::EmbeddedLlamaServer {
            let disk = list_local_llm_models(models_dir, &cfg.custom_gguf_path);
            let active = disk
                .iter()
                .find(|m| m.installed && m.id == cfg.active_model_id)
                .or_else(|| disk.iter().find(|m| m.installed));
            return active.map(|m| m.supports_vision).unwrap_or(false);
        }
        let name = self.prefs.local_model_name.trim();
        if let Some(found) = self
            .discovered_local_models
            .iter()
            .find(|m| m.name.eq_ignore_ascii_case(name))
        {
            return found.supports_vision;
        }
        is_vision_capable_model(name)
    }

    pub fn first_installed_vision_model(&self, cfg: &LocalLlmConfig, models_dir: &Path) -> Option<(String, String)> {
        if !cfg!(target_os = "android") && cfg.provider == LocalLlmProvider::EmbeddedLlamaServer {
            return list_local_llm_models(models_dir, &cfg.custom_gguf_path)
                .into_iter()
                .find(|m| m.installed && m.supports_vision)
                .map(|m| (m.id, m.display_name.split('(').next().unwrap_or(&m.display_name).trim().to_string()));
        }
        self.discovered_local_models
            .iter()
            .find(|m| m.supports_vision)
            .map(|m| (m.name.clone(), m.name.clone()))
    }

    pub fn has_visual_attachments(&self) -> bool {
        self.attachments.iter().any(|a| {
            let m = a.mime_type.to_ascii_lowercase();
            m.starts_with("image/") || m == "application/pdf"
        })
    }

    pub fn local_max_ctx_tokens(&self) -> usize {
        let active = self.prefs.local_model_name.trim();
        if let Some(entry) = default_offline_vision_catalog()
            .into_iter()
            .find(|e| e.id.eq_ignore_ascii_case(active))
        {
            return entry.ctx_tokens as usize;
        }
        self.prefs.local_max_ctx_tokens.max(2048) as usize
    }

    /// Returns `(id, label, is_custom)` quick action chips for the active mode plus synced ★ custom commands.
    pub fn actions_for_mode(&self) -> Vec<(String, String, bool)> {
        let builtin: &[(&str, &str)] = match self.context_mode {
            AiPanelContextMode::Notes => &[
                ("fix_grammar", "Исправить стиль"),
                ("summarize", "Сжать в тезисы"),
                ("make_plan", "В пошаговый план"),
                ("extract_tasks", "Вытащить задачи"),
                ("offline_parse_list", "Список → задачи (без ИИ)"),
                ("formal_tone", "Деловой стиль"),
                ("translate", "Перевести RU↔EN"),
                ("expand", "Расширить"),
                ("explain", "Объяснить проще"),
            ],
            AiPanelContextMode::Tasks => &[
                ("offline_parse_list", "Разобрать список (без ИИ)"),
                ("bulk_parse_list", "Разобрать список (ИИ)"),
                ("split_subtasks", "На подзадачи"),
                ("prioritize", "Приоритеты"),
                ("plan_week", "План на неделю"),
                ("find_overload", "Перегрузки"),
                ("remind_draft", "Напоминания"),
            ],
            AiPanelContextMode::Tables => &[
                ("parse_receipt", "Разобрать чек"),
                ("explain_formula", "Формула fx"),
                ("analyze_expenses", "Анализ трат"),
                ("forecast_month", "Прогноз месяца"),
                ("clean_normalize", "Очистить строки"),
                ("categorize_rows", "Категории"),
                ("summarize_sheet", "Сводка листа"),
                ("build_table_template", "Шаблон таблицы"),
            ],
            AiPanelContextMode::Free => &[
                ("make_plan", "План действий"),
                ("extract_tasks", "Создать задачи"),
                ("offline_parse_list", "Список → задачи (без ИИ)"),
                ("parse_receipt", "Разобрать чек"),
            ],
            AiPanelContextMode::Coding => &[
                ("plan_app", "Создать программу"),
                ("fix_errors", "Исправить ошибки"),
                ("write_tests", "Написать тесты"),
                ("explain_repo", "Объяснить проект"),
                ("review_diff", "Ревью кода"),
                ("fix_ci", "Починить GitHub CI"),
            ],
        };
        let mut out: Vec<(String, String, bool)> = builtin
            .iter()
            .map(|(id, lbl)| ((*id).to_string(), (*lbl).to_string(), false))
            .collect();
        for cmd in &self.custom_commands {
            out.push((format!("custom:{}", cmd.id), cmd.label.clone(), true));
        }
        out
    }
}
