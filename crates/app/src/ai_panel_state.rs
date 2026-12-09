use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use voicenote_infra::{
    load_json_or_default, save_json_atomic, AiAttachmentInput, AiModelTier, AiPanelContextMode,
    AiPanelResult, AiTableScope, QueuedReceiptItem,
};

pub const AI_RECEIPT_QUEUE_FILE: &str = "ai_receipt_queue.json";

/// Runtime state for the universal slide-over AI Panel (`✦ ИИ` / `Ctrl+J`).
pub struct UniversalAiPanelState {
    pub open: bool,
    pub context_mode: AiPanelContextMode,
    pub model_tier: AiModelTier,
    pub table_scope: AiTableScope,
    pub active_profile_id: String,
    pub busy: bool,
    pub status_text: String,
    pub error_text: String,
    pub last_prompt: String,
    pub last_action_id: Option<String>,
    pub attachments: Vec<AiAttachmentInput>,
    pub offline_queue: Vec<QueuedReceiptItem>,
    pub preview: Option<AiPanelResult>,
    pub cancel_flag: Arc<AtomicBool>,
}

impl UniversalAiPanelState {
    pub fn bootstrap(data_root: &Path) -> Self {
        let offline_queue: Vec<QueuedReceiptItem> =
            load_json_or_default(&data_root.join(AI_RECEIPT_QUEUE_FILE)).unwrap_or_default();
        Self {
            open: false,
            context_mode: AiPanelContextMode::Notes,
            model_tier: AiModelTier::Flash,
            table_scope: AiTableScope::HeaderPlus20,
            active_profile_id: String::new(),
            busy: false,
            status_text: String::new(),
            error_text: String::new(),
            last_prompt: String::new(),
            last_action_id: None,
            attachments: Vec::new(),
            offline_queue,
            preview: None,
            cancel_flag: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn persist_offline_queue(&self, data_root: &Path) {
        let _ = save_json_atomic(&data_root.join(AI_RECEIPT_QUEUE_FILE), &self.offline_queue);
    }

    pub fn actions_for_mode(&self) -> Vec<(&'static str, &'static str)> {
        match self.context_mode {
            AiPanelContextMode::Notes => vec![
                ("fix_grammar", "✨ Исправить ошибки и стиль"),
                ("summarize", "📝 Сжать в тезисы"),
                ("make_plan", "📋 Превратить в план"),
                ("extract_tasks", "☑ Вытащить задачи"),
                ("formal_tone", "💼 Деловой стиль"),
                ("translate", "🌐 Перевести RU ↔ EN"),
                ("expand", "➕ Расширить мысль"),
                ("explain", "💡 Объяснить проще"),
            ],
            AiPanelContextMode::Tasks => vec![
                ("bulk_parse_list", "📋 Разобрать список / график"),
                ("split_subtasks", "🧩 Разбить на подзадачи"),
                ("prioritize", "🔥 Расставить приоритеты"),
                ("plan_week", "📅 Спланировать неделю"),
                ("find_overload", "⚠ Найти перегруженные дни"),
                ("remind_draft", "⏰ Составить напоминания"),
            ],
            AiPanelContextMode::Tables => vec![
                ("parse_receipt", "🧾 Разобрать чек / фото / PDF"),
                ("explain_formula", "fx Написать / объяснить формулу"),
                ("analyze_expenses", "📊 Анализ трат и аномалий"),
                ("forecast_month", "📈 Прогноз до конца месяца"),
                ("clean_normalize", "🧹 Очистить и нормализовать"),
                ("categorize_rows", "🏷 Разложить по категориям"),
                ("summarize_sheet", "📝 Краткая сводка по листу"),
                ("build_table_template", "⊞ Создать структуру таблицы"),
            ],
        }
    }
}
