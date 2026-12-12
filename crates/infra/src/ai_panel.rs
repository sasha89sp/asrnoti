use crate::ai_assistant::{
    extract_fallback_tasks_from_text, is_schema_placeholder, parse_ai_assistant_response,
    strip_markdown_code_fences,
};
use crate::ai_response_clean::{
    deduplicate_draft_tasks, extract_partial_json_tasks, parse_markdown_table_rows,
    strip_think_blocks,
};
use crate::ai_studio_stream::{stream_gemini_multimodal, stream_local_llm_multimodal};
use crate::batch_tasks::DraftTaskItem;
use crate::local_llm_client::resolve_llm_target;
use crate::stt::SttError;
use chrono::Local;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use voicenote_core::{
    col_to_letters, evaluate_sheet, parse_localized_number, AiEngineKind, AiParsingProfile,
    AiTargetKind, EvaluatedCell, GeminiConfig, LocalLlmConfig, LocalLlmProvider, Sheet,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AiPanelContextMode {
    Notes,
    Tasks,
    Tables,
    Free,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AiTableScope {
    Selection,
    HeaderPlus20,
    FullSheet,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AiModelTier {
    Flash,
    Pro,
}

#[derive(Debug, Clone)]
pub struct AiAttachmentInput {
    pub file_name: String,
    pub mime_type: String,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueuedReceiptItem {
    pub id: String,
    pub workbook_id: String,
    pub sheet_id: String,
    pub file_name: String,
    pub mime_type: String,
    pub blob_path: String,
    pub profile_id: Option<String>,
    pub prompt: String,
    pub created_at: String,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiTableProposedRow {
    pub cells: Vec<String>,
    pub row_status: String, // "added" | "modified"
    pub target_row: Option<u32>,
    pub is_duplicate_warning: bool,
    pub duplicate_reason: String,
}

#[derive(Debug, Clone, Default)]
pub struct AiPanelResult {
    pub reply: String,
    pub raw_response: String,
    pub note_markdown: Option<String>,
    pub draft_tasks: Vec<DraftTaskItem>,
    pub table_rows: Vec<AiTableProposedRow>,
    pub table_formula: Option<String>,
    pub json_parse_failed: bool,
    pub is_ask_only_reply: bool,
    pub extracted_summary: Option<String>,
}

#[derive(Debug, Clone)]
pub struct AiPanelRequest {
    pub mode: AiPanelContextMode,
    pub engine: AiEngineKind,
    pub target_kind: AiTargetKind,
    pub table_scope: AiTableScope,
    pub ask_only: bool,
    pub force_strict_json: bool,
    pub user_prompt: String,
    pub action_id: Option<String>,
    pub style_prompt: String,
    pub multi_context_block: String,
    pub conversation_history: Vec<(String, String)>,
    pub few_shot_examples: String,
    pub active_profile: Option<AiParsingProfile>,
    pub default_notebook: String,
    pub attachments: Vec<AiAttachmentInput>,
    pub local_endpoint_url: String,
    pub local_model_name: String,
    pub local_api_key: String,
    pub models_dir: PathBuf,
    pub local_cfg: LocalLlmConfig,
}

pub fn quick_action_prompt(mode: AiPanelContextMode, action_id: &str) -> &'static str {
    match (mode, action_id) {
        (AiPanelContextMode::Notes, "fix_grammar") => "Исправь орфографию, пунктуацию и стиль текста, сохранив исходный смысл, Markdown и все ссылки :/id.",
        (AiPanelContextMode::Notes, "summarize") => "Сожми текст в 5–8 кратких структурных тезисов без потери фактов и цифр.",
        (AiPanelContextMode::Notes, "make_plan") => "Преврати текст в пошаговый структурированный план действий с заголовками ## и чекбоксами - [ ].",
        (AiPanelContextMode::Notes, "extract_tasks") => "Извлеки все дела, обещания и дедлайны в список структурированных задач.",
        (AiPanelContextMode::Notes, "formal_tone") => "Перепиши текст в аккуратном деловом стиле, готовом для отправки коллеге или клиенту.",
        (AiPanelContextMode::Notes, "translate") => "Переведи текст на английский (если на русском) или на русский (если на английском), сохранив форматирование.",
        (AiPanelContextMode::Notes, "expand") => "Раскрой и дополни тезисы конкретными деталями и вопросами для проработки.",
        (AiPanelContextMode::Notes, "explain") => "Объясни содержание простым и понятным языком с короткими выводами.",
        (AiPanelContextMode::Tasks, "bulk_parse_list") => "Разбери вставленный список, переписку или график на отдельные задачи с датами, временем и приоритетами.",
        (AiPanelContextMode::Tasks, "split_subtasks") => "Разбей выбранные задачи на 4–8 конкретных выполнимых подзадач с оценкой сроков.",
        (AiPanelContextMode::Tasks, "prioritize") => "Проанализируй задачи и предложи приоритеты (0..3) и порядок выполнения на сегодня.",
        (AiPanelContextMode::Tasks, "plan_week") => "Распредели задачи равномерно по дням ближайшей недели с реалистичными сроками.",
        (AiPanelContextMode::Tasks, "find_overload") => "Найди перегруженные дни, просроченные и конфликтующие задачи и предложи, что перенести.",
        (AiPanelContextMode::Tasks, "remind_draft") => "Сформируй короткие напоминания и контрольные точки по активным задачам.",
        (AiPanelContextMode::Tables, "parse_receipt") => "Разбери прикреплённые чеки / фото / PDF или текст в строки таблицы строго по колонкам и формату примеров.",
        (AiPanelContextMode::Tables, "explain_formula") => "Напиши точную Excel-формулу (=СУММ, =СРЗНАЧ, =ЕСЛИ, =СУММЕСЛИ, =ОКРУГЛ) и кратко объясни её.",
        (AiPanelContextMode::Tables, "analyze_expenses") => "Проанализируй выбранные таблицы: выдели главные статьи расходов, аномалии и выводы в цифрах.",
        (AiPanelContextMode::Tables, "forecast_month") => "Рассчитай прогноз итогов до конца месяца на основе текущих строк таблицы.",
        (AiPanelContextMode::Tables, "clean_normalize") => "Найди дубликаты, ошибки формата дат (ДД.ММ.ГГГГ) и чисел, предложи очищенные строки.",
        (AiPanelContextMode::Tables, "categorize_rows") => "Определи категории для строк без категории, следуя стилю уже заполненных строк.",
        (AiPanelContextMode::Tables, "summarize_sheet") => "Сделай краткую управленческую сводку по таблице: итоги, ключевые цифры и рекомендации.",
        (AiPanelContextMode::Tables, "build_table_template") => "Создай аккуратную структуру таблицы: шапку колонок и 3–5 стартовых строк с формулами.",
        (AiPanelContextMode::Free, "make_plan") => "Составь пошаговый план действий по запросу пользователя.",
        (AiPanelContextMode::Free, "extract_tasks") => "Вытащи список конкретных задач с датами и приоритетами.",
        (AiPanelContextMode::Free, "parse_receipt") => "Разбери прикреплённый чек/документ в структурированные строки таблицы.",
        _ => "Помоги с текущим запросом и выбранным контекстом пользователя.",
    }
}

pub fn build_sheet_ai_context(
    sheets: &[Sheet],
    active_sheet_id: &str,
    scope: AiTableScope,
    selection: (u32, u16, u32, u16),
) -> (String, String) {
    let Some(sheet) = sheets.iter().find(|s| s.id == active_sheet_id) else {
        return (String::new(), String::new());
    };
    let eval = evaluate_sheet(sheets, active_sheet_id);
    let max_c = sheet.max_used_col().min(14);
    let max_r = sheet.max_used_row().min(200);

    let mut ctx = format!("Лист: «{}» (rev #{})\n", sheet.name, sheet.rev);
    let rows_to_emit: Vec<u32> = match scope {
        AiTableScope::Selection => {
            let mut v = vec![0];
            for r in selection.0..=selection.2.min(selection.0 + 40) {
                if !v.contains(&r) {
                    v.push(r);
                }
            }
            v
        }
        AiTableScope::HeaderPlus20 => {
            let mut v = vec![0];
            let start = max_r.saturating_sub(19).max(1);
            for r in start..=max_r {
                if !v.contains(&r) {
                    v.push(r);
                }
            }
            v
        }
        AiTableScope::FullSheet => (0..=max_r.min(120)).collect(),
    };
    let (c_min, c_max) = if scope == AiTableScope::Selection && selection.3 >= selection.1 {
        (selection.1, selection.3.min(max_c.max(selection.3)))
    } else {
        (0, max_c)
    };
    for r in rows_to_emit {
        if let Some(line) = format_sheet_row_tsv(sheet, &eval, r, c_min, c_max) {
            ctx.push_str(&format!("R{}: {}\n", r + 1, line));
        }
    }

    let mut few_shot = String::new();
    if let Some(hdr) = format_sheet_row_tsv(sheet, &eval, 0, 0, max_c) {
        few_shot.push_str(&format!("Шапка (строка 1): {hdr}\n"));
    }
    let filled_data_rows: Vec<u32> = (1..=max_r)
        .filter(|&r| {
            sheet
                .cells
                .get(&r)
                .map(|m| m.values().any(|c| !c.raw.trim().is_empty()))
                .unwrap_or(false)
        })
        .collect();
    let sample_start = filled_data_rows.len().saturating_sub(5);
    if !filled_data_rows[sample_start..].is_empty() {
        few_shot.push_str("Последние заполненные строки (Few-Shot образец):\n");
        for &r in &filled_data_rows[sample_start..] {
            if let Some(line) = format_sheet_row_tsv(sheet, &eval, r, 0, max_c) {
                few_shot.push_str(&format!("- {line}\n"));
            }
        }
    }
    (ctx, few_shot)
}

fn format_sheet_row_tsv(
    sheet: &Sheet,
    eval: &HashMap<(u32, u16), EvaluatedCell>,
    row: u32,
    min_col: u16,
    max_col: u16,
) -> Option<String> {
    let mut parts = Vec::new();
    let mut non_empty = false;
    for c in min_col..=max_col {
        let cell_raw = sheet.get_cell(row, c).map(|x| x.raw.as_str()).unwrap_or("");
        let disp = eval.get(&(row, c)).map(|e| e.display.as_str()).unwrap_or(cell_raw);
        if !disp.trim().is_empty() || !cell_raw.trim().is_empty() {
            non_empty = true;
        }
        let col_l = col_to_letters(c);
        if cell_raw.trim_start().starts_with('=') {
            parts.push(format!("{col_l}={disp} ({cell_raw})"));
        } else {
            parts.push(format!("{col_l}={disp}"));
        }
    }
    non_empty.then(|| parts.join(" | "))
}

pub fn run_ai_studio_streaming_request<F>(
    api_key: &str,
    gemini_cfg: &GeminiConfig,
    req: &AiPanelRequest,
    existing_sheet_for_dup_check: Option<&Sheet>,
    cancel: &Arc<AtomicBool>,
    on_delta: F,
) -> Result<AiPanelResult, SttError>
where
    F: FnMut(&str),
{
    let (system_prompt, user_prompt) = assemble_studio_prompts(req);
    let raw = match req.engine {
        AiEngineKind::Flash => stream_gemini_multimodal(
            api_key, gemini_cfg, "", &format!("{system_prompt}\n\n{user_prompt}"),
            &req.attachments, cancel, on_delta,
        )?,
        AiEngineKind::Pro => stream_gemini_multimodal(
            api_key, gemini_cfg, "gemini-3.5-pro", &format!("{system_prompt}\n\n{user_prompt}"),
            &req.attachments, cancel, on_delta,
        )?,
        AiEngineKind::Local => {
            let force_json = !req.ask_only;
            if !cfg!(target_os = "android") && req.local_cfg.provider == LocalLlmProvider::EmbeddedLlamaServer {
                let (base_v1, model_name, _) = resolve_llm_target(&req.models_dir, &req.local_cfg)?;
                stream_local_llm_multimodal(
                    &base_v1, "", "", &model_name, &system_prompt, &user_prompt,
                    &req.attachments, force_json, cancel, on_delta,
                )?
            } else {
                let ep = if req.local_endpoint_url.trim().is_empty() { &req.local_cfg.endpoint_url } else { &req.local_endpoint_url };
                let mdl = if req.local_model_name.trim().is_empty() { &req.local_cfg.external_model_name } else { &req.local_model_name };
                stream_local_llm_multimodal(
                    ep, &req.local_api_key, &gemini_cfg.proxy_url, mdl, &system_prompt, &user_prompt,
                    &req.attachments, force_json, cancel, on_delta,
                )?
            }
        }
    };
    if req.ask_only {
        let clean = strip_think_blocks(&raw);
        return Ok(AiPanelResult { reply: clean, raw_response: raw, is_ask_only_reply: true, ..Default::default() });
    }
    Ok(parse_universal_ai_response(req.mode, req.target_kind, &raw, &req.default_notebook, existing_sheet_for_dup_check))
}

fn assemble_studio_prompts(req: &AiPanelRequest) -> (String, String) {
    let now_str = Local::now().format("%d.%m.%Y %H:%M").to_string();
    let mut sys = format!("Ты встроенная ИИ-Студия приложения VoiceNote (дата: {now_str}).\n");
    if !req.style_prompt.trim().is_empty() {
        sys.push_str(&format!("Личный стиль пользователя: {}\n", req.style_prompt.trim()));
    }

    if req.ask_only {
        sys.push_str(
            "Режим вопроса/обсуждения: ответь кратко и ясно обычным текстом/Markdown без JSON. \
             Ты НЕ изменяешь базу сама: никогда не пиши «заметка создана», «задача добавлена» или «уведомление поставлено». \
             Если пользователь просит создать или изменить объект — предложи нажать «✦ Собрать правки» или написать команду без вопросительной формы.\n",
        );
    } else {
        sys.push_str(
            "Верни СТРОГО валидный JSON-объект без markdown-ограждений ``` и без лишнего текста вокруг.\n",
        );
        if req.force_strict_json {
            sys.push_str("КРИТИЧНО: предыдущий ответ не распознан как JSON. Верни ТОЛЬКО один JSON-объект { ... }!\n");
        }
        match req.target_kind {
            AiTargetKind::ActiveSheet | AiTargetKind::NewSheet => {
                sys.push_str(
                    "Схема JSON: {\"reply\":\"<текст комментария>\",\"summary\":\"<суть фото/PDF или пусто>\",\"formula\":\"\",\"rows\":[[\"<значение1>\",\"<значение2>\"]],\"edits\":[{\"row\":2,\"cells\":[\"<значение1>\"]}]}\n\
                     Правила: даты ДД.ММ.ГГГГ; числа без валютных знаков (1250.50); новые строки клади в \"rows\", изменения существующих в \"edits\" (1-based row). Не копируй угловые скобки-подсказки.\n",
                );
            }
            AiTargetKind::Tasks => {
                sys.push_str(
                    "Схема JSON: {\"reply\":\"<краткий отчёт>\",\"summary\":\"\",\"tasks\":[{\"title\":\"<название задачи>\",\"body\":\"<подробности или пусто>\",\"due\":\"ДД.ММ.ГГГГ ЧЧ:ММ\",\"priority\":0,\"recurrence\":\"\",\"tags\":[],\"notebook\":\"\"}]}\n\
                     Правила: 1) Заполни \"tasks\" ВСЕМИ задачами из контекста или истории диалога (не оставляй \"tasks\":[] и не пиши список только в \"reply\"). \
                     2) Даты указывай в \"due\" как \"ДД.ММ.ГГГГ ЧЧ:ММ\" (если время не указано — 09:00; без срока — \"\"). \
                     3) priority: 0..3; recurrence: \"\"|\"daily\"|\"weekly\"|\"monthly\"|\"yearly\".\n",
                );
            }
            AiTargetKind::ActiveNoteFragment => {
                sys.push_str(
                    "Схема JSON: {\"reply\":\"<что изменено>\",\"note_markdown\":\"<отредактированный фрагмент в Markdown>\"}\n\
                     В \"note_markdown\" верни только переписанный выделенный фрагмент (не всю заметку).\n",
                );
            }
            AiTargetKind::ActiveNoteReplace | AiTargetKind::ActiveNoteAppend | AiTargetKind::NewNote => {
                sys.push_str(
                    "Схема JSON: {\"reply\":\"<краткий ответ>\",\"summary\":\"\",\"note_markdown\":\"<готовый Markdown-текст заметки>\"}\n\
                     Правила: в \"note_markdown\" пиши реальный текст заметки (никогда не копируй подсказки шаблона). Сохраняй все ссылки Joplin [имя](:/id) и ![фото](:/id) без изменений.\n",
                );
            }
        }
    }

    let mut usr = String::new();
    if let Some(prof) = &req.active_profile {
        usr.push_str(&format!("Активное правило таблицы «{}»:\n{}\n\n", prof.name, prof.prompt_instructions));
    }
    if !req.few_shot_examples.is_empty() {
        usr.push_str(&format!("{}\n", req.few_shot_examples));
    }
    if !req.multi_context_block.trim().is_empty() {
        usr.push_str(&format!("Выбранный контекст:\n{}\n\n", req.multi_context_block.trim()));
    }
    if !req.conversation_history.is_empty() {
        usr.push_str("История текущего диалога:\n");
        let start = req.conversation_history.len().saturating_sub(6);
        for (role, text) in &req.conversation_history[start..] {
            let clipped: String = text.chars().take(3500).collect();
            usr.push_str(&format!("{role}: {clipped}\n"));
        }
        usr.push('\n');
    }
    if let Some(act) = req.action_id.as_deref() {
        usr.push_str(&format!("Команда: {}\n", quick_action_prompt(req.mode, act)));
    }
    if !req.user_prompt.trim().is_empty() {
        usr.push_str(&format!("Запрос пользователя:\n{}\n", req.user_prompt.trim()));
    }
    (sys, usr)
}

#[derive(Debug, Deserialize)]
struct RowEditDto { row: u32, #[serde(default)] cells: Vec<String> }

#[derive(Debug, Deserialize)]
struct UniversalAiDto {
    #[serde(default)] reply: String,
    #[serde(default)] summary: String,
    #[serde(default)] note_markdown: String,
    #[serde(default)] formula: String,
    #[serde(default)] rows: Vec<Vec<String>>,
    #[serde(default)] edits: Vec<RowEditDto>,
}

pub fn parse_universal_ai_response(
    _mode: AiPanelContextMode,
    target_kind: AiTargetKind,
    raw: &str,
    default_notebook: &str,
    existing_sheet: Option<&Sheet>,
) -> AiPanelResult {
    let no_think = strip_think_blocks(raw);
    let cleaned = strip_markdown_code_fences(&no_think);
    let json_obj = cleaned
        .find('{')
        .and_then(|s| cleaned.rfind('}').filter(|&e| e > s).map(|e| &cleaned[s..=e]));

    let mut result = AiPanelResult {
        reply: cleaned.trim().to_string(),
        raw_response: raw.to_string(),
        ..Default::default()
    };

    let now = Local::now();
    if target_kind == AiTargetKind::Tasks {
        let task_parsed = parse_ai_assistant_response(&no_think, default_notebook, now);
        if !task_parsed.draft_tasks.is_empty() { result.draft_tasks = task_parsed.draft_tasks; }
        if !task_parsed.reply.is_empty() { result.reply = task_parsed.reply; }
    }

    if let Some(slice) = json_obj {
        if let Ok(dto) = serde_json::from_str::<UniversalAiDto>(slice) {
            if !dto.reply.trim().is_empty() && !is_schema_placeholder(&dto.reply) { result.reply = dto.reply.trim().to_string(); }
            if !dto.summary.trim().is_empty() && !is_schema_placeholder(&dto.summary) { result.extracted_summary = Some(dto.summary.trim().to_string()); }
            if !dto.note_markdown.trim().is_empty() && !is_schema_placeholder(&dto.note_markdown) { result.note_markdown = Some(dto.note_markdown.trim().to_string()); }
            if !dto.formula.trim().is_empty() && !is_schema_placeholder(&dto.formula) { result.table_formula = Some(dto.formula.trim().to_string()); }
            for edit in dto.edits {
                if edit.cells.iter().any(|c| !c.trim().is_empty() && !is_schema_placeholder(c)) {
                    result.table_rows.push(AiTableProposedRow {
                        cells: edit.cells, row_status: "modified".into(),
                        target_row: Some(edit.row.saturating_sub(1)),
                        is_duplicate_warning: false, duplicate_reason: String::new(),
                    });
                }
            }
            for cells in dto.rows {
                if cells.iter().any(|c| !c.trim().is_empty() && !is_schema_placeholder(c)) {
                    let dup = existing_sheet.and_then(|sh| detect_duplicate_row(sh, &cells));
                    result.table_rows.push(AiTableProposedRow {
                        cells, row_status: "added".into(), target_row: None,
                        is_duplicate_warning: dup.is_some(), duplicate_reason: dup.unwrap_or_default(),
                    });
                }
            }
        }
    }

    if matches!(target_kind, AiTargetKind::ActiveSheet | AiTargetKind::NewSheet) && result.table_rows.is_empty() {
        let md_src = result.note_markdown.as_deref().unwrap_or(&cleaned);
        let mut parsed_rows = parse_markdown_table_rows(md_src);
        if parsed_rows.is_empty() { parsed_rows = parse_markdown_table_rows(&result.reply); }
        for cells in parsed_rows {
            let dup = existing_sheet.and_then(|sh| detect_duplicate_row(sh, &cells));
            result.table_rows.push(AiTableProposedRow {
                cells, row_status: "added".into(), target_row: None,
                is_duplicate_warning: dup.is_some(), duplicate_reason: dup.unwrap_or_default(),
            });
        }
        if !result.table_rows.is_empty() { result.note_markdown = None; }
    }

    if target_kind == AiTargetKind::Tasks {
        if result.draft_tasks.is_empty() { result.draft_tasks = extract_partial_json_tasks(&cleaned, default_notebook, now); }
        if result.draft_tasks.is_empty() {
            if let Some(md) = result.note_markdown.as_deref() {
                result.draft_tasks = extract_fallback_tasks_from_text(md, default_notebook, now);
            }
        }
        if result.draft_tasks.is_empty() { result.draft_tasks = extract_fallback_tasks_from_text(&result.reply, default_notebook, now); }
        result.draft_tasks = deduplicate_draft_tasks(result.draft_tasks);
        if !result.draft_tasks.is_empty() {
            result.note_markdown = None;
            if result.reply.trim().starts_with('{') { result.reply = format!("Подготовлено задач: {}.", result.draft_tasks.len()); }
        } else if result.note_markdown.is_none() {
            result.reply = "Модель не вернула список задач в JSON. Попробуйте «Разобрать список (без ИИ)» или выберите Qwen 3.5 / Gemini Flash.".into();
        }
    }

    let has_structured = result.note_markdown.is_some()
        || !result.draft_tasks.is_empty()
        || !result.table_rows.is_empty()
        || result.table_formula.is_some();
    result.json_parse_failed = !has_structured;
    result
}

pub fn detect_duplicate_row(sheet: &Sheet, proposed_cells: &[String]) -> Option<String> {
    let p_date = proposed_cells.iter().find_map(|c| extract_date_token(c))?;
    let p_amt = proposed_cells.iter().filter_map(|c| parse_localized_number(c)).find(|&n| n.abs() > 0.001)?;
    for (&row_idx, cols) in &sheet.cells {
        if row_idx == 0 { continue; }
        let (mut has_date, mut has_amt) = (false, false);
        for cell in cols.values() {
            if extract_date_token(&cell.raw).as_deref() == Some(p_date.as_str()) { has_date = true; }
            if let Some(n) = parse_localized_number(&cell.raw) {
                if (n - p_amt).abs() < 0.01 { has_amt = true; }
            }
        }
        if has_date && has_amt {
            return Some(format!("⚠ Похоже на дубликат: стр. {} ({} · {:.2})", row_idx + 1, p_date, p_amt));
        }
    }
    None
}

fn extract_date_token(raw: &str) -> Option<String> {
    for tok in raw.split_whitespace() {
        let clean = tok.trim_matches(|c: char| !c.is_ascii_digit() && c != '.' && c != '-');
        let p: Vec<&str> = clean.split('.').collect();
        if p.len() == 3 && p[0].len() <= 2 && p[1].len() <= 2 && p[2].len() == 4
            && p.iter().all(|s| s.chars().all(|c| c.is_ascii_digit()))
        {
            return Some(clean.to_string());
        }
    }
    None
}
