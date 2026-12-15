use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AiEngineKind {
    Flash,
    Pro,
    Local,
}

impl Default for AiEngineKind {
    fn default() -> Self {
        Self::Flash
    }
}

impl AiEngineKind {
    pub fn as_key(self) -> &'static str {
        match self {
            Self::Flash => "flash",
            Self::Pro => "pro",
            Self::Local => "local",
        }
    }

    pub fn from_key(key: &str) -> Self {
        match key.trim().to_ascii_lowercase().as_str() {
            "pro" => Self::Pro,
            "local" | "ollama" | "offline" => Self::Local,
            _ => Self::Flash,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AiContextItemKind {
    Workbook,
    Sheet,
    SheetRange,
    Note,
    NoteFragment,
    Task,
    Attachment,
}

impl AiContextItemKind {
    pub fn as_key(self) -> &'static str {
        match self {
            Self::Workbook => "workbook",
            Self::Sheet => "sheet",
            Self::SheetRange => "sheet_range",
            Self::Note => "note",
            Self::NoteFragment => "fragment",
            Self::Task => "task",
            Self::Attachment => "attachment",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiContextItem {
    pub id: String,
    pub kind: AiContextItemKind,
    pub entity_id: String,
    pub secondary_id: String,
    pub label: String,
    pub detail: String,
    pub estimated_chars: usize,
    pub expected_rev: Option<u64>,
    pub sel_start_byte: Option<usize>,
    pub sel_end_byte: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AiTargetKind {
    ActiveSheet,
    NewSheet,
    Tasks,
    ActiveNoteReplace,
    ActiveNoteFragment,
    ActiveNoteAppend,
    NewNote,
}

impl Default for AiTargetKind {
    fn default() -> Self {
        Self::NewNote
    }
}

impl AiTargetKind {
    pub fn as_key(self) -> &'static str {
        match self {
            Self::ActiveSheet => "active_sheet",
            Self::NewSheet => "new_sheet",
            Self::Tasks => "tasks",
            Self::ActiveNoteReplace => "note_replace",
            Self::ActiveNoteFragment => "note_fragment",
            Self::ActiveNoteAppend => "note_append",
            Self::NewNote => "new_note",
        }
    }

    pub fn from_key(key: &str) -> Self {
        match key.trim() {
            "active_sheet" => Self::ActiveSheet,
            "new_sheet" => Self::NewSheet,
            "tasks" => Self::Tasks,
            "note_replace" => Self::ActiveNoteReplace,
            "note_fragment" => Self::ActiveNoteFragment,
            "note_append" => Self::ActiveNoteAppend,
            _ => Self::NewNote,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AiChatRole {
    User,
    Assistant,
    System,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiStudioMessage {
    pub id: String,
    pub role: AiChatRole,
    pub text: String,
    pub time_label: String,
    pub has_preview_badge: bool,
    pub raw_json: String,
    #[serde(default)] pub thinking: String,
    #[serde(default)] pub thinking_secs: u16,
    #[serde(default)] pub tool_summary: String,
    #[serde(default)] pub tool_status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiStudioSession {
    pub id: String,
    pub title: String,
    pub updated_at: String,
    pub section_key: String,
    pub engine_key: String,
    pub messages: Vec<AiStudioMessage>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiCustomCommand {
    pub id: String,
    pub label: String,
    pub prompt: String,
    pub scope_hint: String,
    pub rev: u64,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiStudioPrefs {
    pub style_prompt: String,
    pub engine_key: String,
    pub local_endpoint_url: String,
    pub local_model_name: String,
    pub local_max_ctx_tokens: u32,
    pub split_ratio_pct: u8,
    #[serde(default)] pub agent_mode: String,
    #[serde(default)] pub dock_mode: String,
}

impl Default for AiStudioPrefs {
    fn default() -> Self {
        Self {
            style_prompt: String::new(),
            engine_key: "flash".into(),
            local_endpoint_url: "http://127.0.0.1:11434".into(),
            local_model_name: "qwen2.5-vl:7b".into(),
            local_max_ctx_tokens: 8192,
            split_ratio_pct: 42,
            agent_mode: "ask".into(),
            dock_mode: "dock".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalVisionModelEntry {
    pub id: String,
    pub display_name: String,
    pub supports_vision: bool,
    pub size_label: String,
    pub badge: String,
    pub note: String,
    pub ctx_tokens: u32,
}

pub fn default_offline_vision_catalog() -> Vec<LocalVisionModelEntry> {
    vec![
        LocalVisionModelEntry {
            id: "qwen2.5-vl:7b".into(),
            display_name: "Qwen 2.5 VL 7B".into(),
            supports_vision: true,
            size_label: "~5.5 ГБ".into(),
            badge: "Рекомендуемая".into(),
            note: "Фото + Текст · чеки, таблицы, заметки".into(),
            ctx_tokens: 8192,
        },
        LocalVisionModelEntry {
            id: "gemma3:4b".into(),
            display_name: "Gemma 3 4B".into(),
            supports_vision: true,
            size_label: "~3.3 ГБ".into(),
            badge: "Компактная".into(),
            note: "Фото + Текст · быстрая на 8 ГБ ОЗУ".into(),
            ctx_tokens: 8192,
        },
        LocalVisionModelEntry {
            id: "minicpm-v:8b".into(),
            display_name: "MiniCPM-V 8B".into(),
            supports_vision: true,
            size_label: "~5.5 ГБ".into(),
            badge: "Точный OCR".into(),
            note: "Фото + Текст · мелкие чеки и PDF".into(),
            ctx_tokens: 8192,
        },
        LocalVisionModelEntry {
            id: "qwen2.5:7b".into(),
            display_name: "Qwen 2.5 7B".into(),
            supports_vision: false,
            size_label: "~4.7 ГБ".into(),
            badge: "Текст".into(),
            note: "Только текст · без распознавания фото".into(),
            ctx_tokens: 8192,
        },
        LocalVisionModelEntry {
            id: "qwen2.5:3b".into(),
            display_name: "Qwen 2.5 3B".into(),
            supports_vision: false,
            size_label: "~1.9 ГБ".into(),
            badge: "Лёгкая".into(),
            note: "Только текст · минимальная нагрузка".into(),
            ctx_tokens: 8192,
        },
    ]
}

pub fn is_vision_capable_model(model_name: &str) -> bool {
    let low = model_name.trim().to_ascii_lowercase();
    if low.is_empty() {
        return false;
    }
    const VISION_MARKERS: &[&str] = &[
        "-vl",
        "vl:",
        "vision",
        "gemma3:4b",
        "gemma3:12b",
        "gemma3:27b",
        "gemma-3-4b",
        "gemma-3-12b",
        "gemma-3-27b",
        "minicpm-v",
        "llava",
        "pixtral",
        "moondream",
        "bakllava",
        "internvl",
        "mistral-small3.1",
        "llama3.2-vision",
        "qwen2-vl",
        "qwen2.5-vl",
        "qwen3-vl",
        "qwen3.5",
        "qwen-3.5",
        "granite3.2-vision",
    ];
    VISION_MARKERS.iter().any(|m| low.contains(m))
}

pub fn estimate_context_tokens(total_chars: usize, image_count: usize, pdf_count: usize) -> usize {
    let text_tokens = (total_chars + 2) / 3;
    text_tokens + image_count * 768 + pdf_count * 1200
}

pub fn format_token_count_short(tokens: usize) -> String {
    if tokens >= 1000 {
        format!("~{:.1}k ток.", tokens as f64 / 1000.0)
    } else {
        format!("~{} ток.", tokens)
    }
}

pub fn token_badge_tone(tokens: usize, is_local: bool, local_max_ctx: usize) -> &'static str {
    let limit = if is_local { local_max_ctx.max(1024) } else { 64_000 };
    if tokens > limit {
        "red"
    } else if tokens > (limit * 70 / 100) {
        "amber"
    } else {
        "green"
    }
}

pub fn is_local_context_overflow(tokens: usize, is_local: bool, local_max_ctx: usize) -> bool {
    is_local && tokens > local_max_ctx.max(1024)
}

/// Distinguishes informational Q&A questions from edit/create commands so asking
/// "сколько всего?" answers in chat without overwriting the right-pane preview.
pub fn is_informational_question(prompt: &str) -> bool {
    let low = prompt.trim().to_lowercase();
    if low.is_empty() { return false; }
    const PURE_HOWTO_PREFIXES: &[&str] = &[
        "как ", "почему ", "зачем ", "что такое ", "объясни, как",
        "расскажи, как", "подскажи, как", "сколько ", "how to ", "how do ", "why ", "what is ",
    ];
    if PURE_HOWTO_PREFIXES.iter().any(|p| low.starts_with(p)) { return true; }
    const EDIT_VERBS: &[&str] = &[
        "добавь", "добавить", "внеси", "внести", "запиши", "записать", "разнеси",
        "измени", "изменить", "поменяй", "замени", "заменить", "перепиши",
        "переделай", "преврати", "разбей", "разбить", "разбери", "конвертируй",
        "вытащи", "вытащить", "выдели", "выделить", "извлеки", "извлечь",
        "исправь", "исправить", "создай", "создать", "сделай", "сделать",
        "напиши", "написать", "составь", "составить", "подготовь", "подготовить",
        "придумай", "сгенерируй", "преобразуй", "преобразовать", "перенеси",
        "оформи", "оформить", "переведи", "перевести", "сократи", "сократить",
        "расширь", "расширить", "структурируй", "структурировать", "собери правки",
        "удали", "удалить", "обнови", "обновить", "подставь", "подставить",
        "заполни", "заполнить", "поставь задач", "поставить задач", "запланируй",
        "add ", "insert ", "edit ", "replace ", "rewrite ", "create ", "update ", "convert ",
    ];
    if EDIT_VERBS.iter().any(|v| low.contains(v)) { return false; }
    if low.ends_with('?') { return true; }
    const ASK_PREFIXES: &[&str] = &[
        "сколько", "какая ", "какие ", "какой ", "почему ", "объясни", "расскажи",
        "сравни", "обсудим", "подскажи", "покажи ", "проанализируй", "посчитай",
        "найди ", "есть ли", "что ", "где ", "кто ", "как ", "what ", "how ",
        "compare ", "explain ", "analyze ",
    ];
    ASK_PREFIXES.iter().any(|p| low.starts_with(p) || low.contains(&format!(" {p}")))
}

/// Detects explicit commands asking for checklist tasks (never fires on generic note requests).
pub fn wants_tasks_target(prompt: &str, action_id: Option<&str>) -> bool {
    if matches!(action_id, Some("extract_tasks" | "bulk_parse_list" | "split_subtasks" | "prioritize" | "plan_week")) {
        return true;
    }
    let low = prompt.trim().to_lowercase();
    const TASK_PHRASES: &[&str] = &[
        "в задач", "как задач", "отдельных задач", "отдельная задача",
        "требуется задач", "нужна задач", "нужны задач", "поставь задач", "поставить задач",
        "создай задач", "создай мне задач", "создать задач", "создать столько задач",
        "сделай задач", "сделай мне задач", "переделай в задач", "преврати в задач",
        "разбери в задач", "разбей на задач", "вытащи задач", "выдели задач",
        "извлеки задач", "добавь задач", "добавить задач", "список задач",
        "чеклист задач", "чек-лист задач", "extract tasks", "create tasks", "into tasks",
    ];
    TASK_PHRASES.iter().any(|p| low.contains(p))
}

/// Detects explicit requests to create a note so leftover Tasks/Sheet targets switch cleanly to `NewNote`.
pub fn wants_note_target(prompt: &str) -> bool {
    let low = prompt.trim().to_lowercase();
    const NOTE_PHRASES: &[&str] = &[
        "создай заметк", "создать заметк", "сделай заметк", "сделать заметк",
        "новую заметк", "новая заметк", "запиши заметк", "записать заметк",
        "в заметк", "create note", "new note",
    ];
    NOTE_PHRASES.iter().any(|p| low.contains(p))
}

/// Detects commands that ask AI Studio to produce structured spreadsheet rows/tables.
pub fn wants_table_target(prompt: &str, action_id: Option<&str>) -> bool {
    if matches!(action_id, Some("parse_receipt" | "build_table_template" | "clean_normalize" | "categorize_rows")) {
        return true;
    }
    let low = prompt.trim().to_lowercase();
    const TABLE_PHRASES: &[&str] = &[
        "создай таблиц", "создать таблиц", "сделай таблиц", "сводную таблиц",
        "сводная таблиц", "в таблиц", "таблицу по", "таблицу из",
        "перенеси в таблиц", "разнеси в таблиц", "добавь в таблиц",
        "разбери чек", "create table", "into table", "pivot table",
    ];
    TABLE_PHRASES.iter().any(|p| low.contains(p))
}

/// Extracts all Joplin resource/audio markdown links (`![alt](:/id)` / `[label](:/id)`)
/// and bare `:/<hex>` tokens so AI note edits can never silently drop attachments.
pub fn extract_joplin_links(text: &str) -> Vec<(String, String)> {
    let mut found: Vec<(String, String)> = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i + 2 < bytes.len() {
        if bytes[i] == b':' && bytes[i + 1] == b'/' {
            let id_start = i + 2;
            let mut id_end = id_start;
            while id_end < bytes.len()
                && (bytes[id_end].is_ascii_alphanumeric() || bytes[id_end] == b'_' || bytes[id_end] == b'-')
            {
                id_end += 1;
            }
            if id_end - id_start >= 8 {
                let res_id = text[id_start..id_end].to_string();
                let mut full_token = format!(":/{res_id}");
                if i > 0 && bytes[i - 1] == b'(' {
                    if let Some(open_bracket) = text[..i - 1].rfind('[') {
                        let start_idx = if open_bracket > 0 && bytes[open_bracket - 1] == b'!' {
                            open_bracket - 1
                        } else {
                            open_bracket
                        };
                        if let Some(rel_close) = text[id_end..].find(')') {
                            let end_idx = id_end + rel_close + 1;
                            if end_idx - start_idx <= 240 && !text[start_idx..end_idx].contains('\n') {
                                full_token = text[start_idx..end_idx].to_string();
                            }
                        }
                    }
                }
                if !found.iter().any(|(id, _)| id == &res_id) {
                    found.push((res_id, full_token));
                }
                i = id_end;
                continue;
            }
        }
        i += 1;
    }
    found
}

/// Ensures every `:/id` Joplin attachment/audio reference from `original` remains
/// present in `replacement`. Missing links are safely restored at the end of the note.
pub fn preserve_joplin_links(original: &str, replacement: &str) -> (String, Vec<String>) {
    let orig_links = extract_joplin_links(original);
    if orig_links.is_empty() {
        return (replacement.to_string(), Vec::new());
    }
    let mut missing: Vec<String> = Vec::new();
    for (res_id, full_md) in orig_links {
        let needle = format!(":/{res_id}");
        if !replacement.contains(&needle) {
            missing.push(full_md);
        }
    }
    if missing.is_empty() {
        return (replacement.to_string(), Vec::new());
    }
    let mut safe = replacement.trim_end().to_string();
    if !safe.is_empty() {
        safe.push_str("\n\n");
    }
    for link in &missing {
        safe.push_str(link);
        safe.push('\n');
    }
    (safe, missing)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vision_model_detection_covers_catalog() {
        assert!(is_vision_capable_model("qwen2.5-vl:7b"));
        assert!(is_vision_capable_model("gemma3:4b"));
        assert!(is_vision_capable_model("minicpm-v:8b"));
        assert!(!is_vision_capable_model("qwen2.5:7b"));
        assert!(!is_vision_capable_model("llama3.1:8b"));
    }

    #[test]
    fn joplin_link_shield_restores_dropped_attachments() {
        let orig = "Заметка\n![Чек](:/a1b2c3d4e5f60718293a4b5c6d7e8f90)\n[audio.ogg](:/11223344556677889900aabbccddeeff)";
        let edited = "Отредактированный текст\n![Чек](:/a1b2c3d4e5f60718293a4b5c6d7e8f90)";
        let (safe, restored) = preserve_joplin_links(orig, edited);
        assert_eq!(restored.len(), 1);
        assert!(safe.contains("[audio.ogg](:/11223344556677889900aabbccddeeff)"));
    }

    #[test]
    fn ask_vs_edit_detection_works() {
        assert!(is_informational_question("Сколько всего потратили в ноябре?"));
        assert!(is_informational_question("Сравни ноябрь и декабрь"));
        assert!(is_informational_question("Как создать заметку?"));
        assert!(!is_informational_question("Можешь создать заметку завтра купить молоко?"));
        assert!(!is_informational_question("Добавь чек на 1250 руб в продукты"));
        assert!(!is_informational_question("Сравни и добавь итог в таблицу"));
        assert!(!is_informational_question("Тот список переделай в задачи"));
        assert!(wants_tasks_target("Тот список переделай в задачи таким образом", None));
        assert!(wants_tasks_target("Требуется задача: завтра купить молоко", None));
        assert!(!wants_tasks_target("Можешь создать заметку завтра купить молоко?", None));
        assert!(wants_note_target("Можешь создать заметку завтра купить молоко?"));
        assert!(wants_tasks_target("", Some("extract_tasks")));
        assert!(!wants_tasks_target("Сколько всего задач в списке?", None));
    }
}
