use crate::ai_assistant::{parse_ai_assistant_response, strip_markdown_code_fences};
use crate::batch_tasks::DraftTaskItem;
use crate::gemini_client::GeminiClient;
use crate::stt::SttError;
use chrono::Local;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use voicenote_core::{
    col_to_letters, evaluate_sheet, parse_localized_number, AiParsingProfile, EvaluatedCell,
    GeminiConfig, Sheet,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AiPanelContextMode {
    Notes,
    Tasks,
    Tables,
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

/// Persisted offline queue entry (`UserData/ai_receipt_queue.json`) for Android / offline receipt parsing.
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
    pub status: String, // "waiting_network" | "error"
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiTableProposedRow {
    pub cells: Vec<String>,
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
}

#[derive(Debug, Clone)]
pub struct AiPanelRequest {
    pub mode: AiPanelContextMode,
    pub model_tier: AiModelTier,
    pub table_scope: AiTableScope,
    pub user_prompt: String,
    pub action_id: Option<String>,
    pub note_context: Option<(String, String)>,
    pub tasks_summary: String,
    pub sheet_context: String,
    pub few_shot_examples: String,
    pub active_profile: Option<AiParsingProfile>,
    pub default_notebook: String,
    pub attachments: Vec<AiAttachmentInput>,
}

pub fn quick_action_prompt(mode: AiPanelContextMode, action_id: &str) -> &'static str {
    match (mode, action_id) {
        // Notes (8 actions)
        (AiPanelContextMode::Notes, "fix_grammar") => "Исправь орфографию, пунктуацию и стиль заметки, сохранив исходный смысл и Markdown-разметку.",
        (AiPanelContextMode::Notes, "summarize") => "Сожми заметку в 5–8 кратких структурных тезисов без потери фактов и цифр.",
        (AiPanelContextMode::Notes, "make_plan") => "Преврати заметку в пошаговый структурированный план действий с заголовками ## и чекбоксами - [ ].",
        (AiPanelContextMode::Notes, "extract_tasks") => "Извлеки все дела, обещания и дедлайны из заметки в список структурированных задач.",
        (AiPanelContextMode::Notes, "formal_tone") => "Перепиши текст заметки в аккуратном деловом стиле, готовом для отправки коллеге или клиенту.",
        (AiPanelContextMode::Notes, "translate") => "Переведи заметку на английский (если она на русском) или на русский (если она на английском), сохранив форматирование.",
        (AiPanelContextMode::Notes, "expand") => "Раскрой и дополни тезисы заметки конкретными деталями и вопросами для проработки.",
        (AiPanelContextMode::Notes, "explain") => "Объясни содержание заметки простым и понятным языком с короткими выводами.",
        // Tasks (6 actions)
        (AiPanelContextMode::Tasks, "bulk_parse_list") => "Разбери вставленный список, переписку или график на отдельные задачи с датами, временем и приоритетами.",
        (AiPanelContextMode::Tasks, "split_subtasks") => "Разбей текущую задачу или цель на 4–8 конкретных выполнимых подзадач с оценкой сроков.",
        (AiPanelContextMode::Tasks, "prioritize") => "Проанализируй активные задачи и предложи приоритеты (0..3) и порядок выполнения на сегодня.",
        (AiPanelContextMode::Tasks, "plan_week") => "Распредели задачи равномерно по дням ближайшей недели с реалистичными сроками.",
        (AiPanelContextMode::Tasks, "find_overload") => "Найди перегруженные дни, просроченные и конфликтующие задачи и предложи, что перенести.",
        (AiPanelContextMode::Tasks, "remind_draft") => "Сформируй короткие напоминания и контрольные точки по активным задачам.",
        // Tables (8 actions)
        (AiPanelContextMode::Tables, "parse_receipt") => "Разбери прикреплённые чеки / фото / PDF или вставленный текст в строки таблицы строго по колонкам и формату примеров.",
        (AiPanelContextMode::Tables, "explain_formula") => "Напиши точную Excel-формулу (совместимую с VoiceNote: =СУММ, =СРЗНАЧ, =ЕСЛИ, =СУММЕСЛИ, =ОКРУГЛ) и кратко объясни её.",
        (AiPanelContextMode::Tables, "analyze_expenses") => "Проанализируй таблицу: выдели главные статьи расходов, аномалии, рост трат и выводы в цифрах.",
        (AiPanelContextMode::Tables, "forecast_month") => "Рассчитай прогноз итогов до конца месяца на основе текущих строк таблицы.",
        (AiPanelContextMode::Tables, "clean_normalize") => "Найди дубликаты, ошибки формата дат (ДД.ММ.ГГГГ) и чисел, предложи очищенные строки.",
        (AiPanelContextMode::Tables, "categorize_rows") => "Определи категории для строк без категории, следуя стилю уже заполненных строк.",
        (AiPanelContextMode::Tables, "summarize_sheet") => "Сделай краткую управленческую сводку по листу: итоги, ключевые цифры и рекомендации.",
        (AiPanelContextMode::Tables, "build_table_template") => "Создай аккуратную структуру таблицы: шапку колонок и 3–5 стартовых строк с формулами.",
        _ => "Помоги с текущим контекстом пользователя.",
    }
}

/// Builds a compact markdown/TSV snapshot of the active sheet according to `AiTableScope`,
/// plus a Few-Shot block of the header and last 3–6 filled rows.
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

    let mut ctx = format!("Лист: «{}»\n", sheet.name);
    let rows_to_emit: Vec<u32> = match scope {
        AiTableScope::Selection => (selection.0..=selection.2.min(selection.0 + 40)).collect(),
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
    for r in rows_to_emit {
        if let Some(line) = format_sheet_row_tsv(sheet, &eval, r, max_c) {
            ctx.push_str(&format!("R{}: {}\n", r + 1, line));
        }
    }

    // Few-Shot: header row + last 3..6 filled data rows
    let mut few_shot = String::new();
    if let Some(hdr) = format_sheet_row_tsv(sheet, &eval, 0, max_c) {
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
        few_shot.push_str("Последние заполненные строки (Few-Shot образец формата):\n");
        for &r in &filled_data_rows[sample_start..] {
            if let Some(line) = format_sheet_row_tsv(sheet, &eval, r, max_c) {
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
    max_col: u16,
) -> Option<String> {
    let mut parts = Vec::new();
    let mut non_empty = false;
    for c in 0..=max_col {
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

pub fn run_universal_ai_panel_request(
    api_key: &str,
    gemini_cfg: &GeminiConfig,
    req: &AiPanelRequest,
    existing_sheet_for_dup_check: Option<&Sheet>,
) -> Result<AiPanelResult, SttError> {
    let client = GeminiClient::new(api_key, gemini_cfg.clone())?;
    let model_override = match req.model_tier {
        AiModelTier::Flash => Some("gemini-2.5-flash"),
        AiModelTier::Pro => Some("gemini-2.5-pro"),
    };
    let full_prompt = assemble_universal_prompt(req);
    let wire_attachments: Vec<(String, Vec<u8>)> = req
        .attachments
        .iter()
        .map(|a| (a.mime_type.clone(), a.bytes.clone()))
        .collect();
    let raw = client.generate_multimodal_prompt(model_override, &full_prompt, &wire_attachments)?;
    Ok(parse_universal_ai_response(
        req.mode,
        &raw,
        &req.default_notebook,
        existing_sheet_for_dup_check,
    ))
}

fn assemble_universal_prompt(req: &AiPanelRequest) -> String {
    let now_str = Local::now().format("%d.%m.%Y %H:%M").to_string();
    let base_action = req
        .action_id
        .as_deref()
        .map(|id| quick_action_prompt(req.mode, id))
        .unwrap_or("");

    let mut p = format!(
        "Ты встроенный универсальный ИИ-помощник приложения VoiceNote (дата: {now_str}).\n\
         Верни СТРОГО валидный JSON-объект без markdown-ограждений и лишнего текста.\n"
    );

    match req.mode {
        AiPanelContextMode::Notes => {
            p.push_str(
                "Схема ответа: {\"reply\":\"Краткий ответ пользователю\",\"note_markdown\":\"Итоговый Markdown-текст заметки или пустая строка\",\"tasks\":[{\"title\":\"\",\"body\":\"\",\"due\":\"ДД.ММ.ГГГГ ЧЧ:ММ\",\"priority\":0,\"recurrence\":\"\",\"tags\":[],\"notebook\":\"\"}]}\n",
            );
            if let Some((title, body)) = &req.note_context {
                let clipped: String = body.chars().take(6000).collect();
                p.push_str(&format!("\nТекущая заметка «{title}»:\n{clipped}\n"));
            }
        }
        AiPanelContextMode::Tasks => {
            p.push_str(
                "Схема ответа: {\"reply\":\"Краткий ответ\",\"tasks\":[{\"title\":\"\",\"body\":\"\",\"due\":\"ДД.ММ.ГГГГ ЧЧ:ММ\",\"priority\":0,\"recurrence\":\"\",\"tags\":[],\"notebook\":\"\"}]}\n\
                 Если задач нет, верни \"tasks\": [].\n",
            );
            if !req.tasks_summary.trim().is_empty() {
                p.push_str(&format!("\nТекущие задачи пользователя:\n{}\n", req.tasks_summary));
            }
        }
        AiPanelContextMode::Tables => {
            p.push_str(
                "Схема ответа: {\"reply\":\"Краткий анализ/пояснение\",\"formula\":\"Excel-формула или пустая строка\",\"rows\":[[\"Значение кол. A\",\"Значение кол. B\",\"...\"]]}\n\
                 Правила для таблиц:\n\
                 - Формат дат строго ДД.ММ.ГГГГ; числа без валютных знаков (например 1250.50), если колонка числовая.\n\
                 - Если нужно добавить строки из чека/PDF/текста, заполни массив \"rows\" строго по порядку колонок шапки.\n\
                 - Если просили только анализ/прогноз, оставь \"rows\": [].\n",
            );
            if let Some(prof) = &req.active_profile {
                p.push_str(&format!(
                    "\nАктивный профиль разбора «{}»:\n{}\n",
                    prof.name, prof.instruction
                ));
            }
            if !req.few_shot_examples.is_empty() {
                p.push_str(&format!("\n{}\n", req.few_shot_examples));
            }
            if !req.sheet_context.is_empty() {
                p.push_str(&format!("\nКонтекст активного листа:\n{}\n", req.sheet_context));
            }
        }
    }

    if !base_action.is_empty() {
        p.push_str(&format!("\nВыбранное действие: {base_action}\n"));
    }
    if !req.user_prompt.trim().is_empty() {
        p.push_str(&format!("\nЗапрос пользователя:\n{}\n", req.user_prompt.trim()));
    }
    p
}

#[derive(Debug, Deserialize)]
struct UniversalAiDto {
    #[serde(default)]
    reply: String,
    #[serde(default)]
    note_markdown: String,
    #[serde(default)]
    formula: String,
    #[serde(default)]
    rows: Vec<Vec<String>>,
}

pub fn parse_universal_ai_response(
    mode: AiPanelContextMode,
    raw: &str,
    default_notebook: &str,
    existing_sheet: Option<&Sheet>,
) -> AiPanelResult {
    let cleaned = strip_markdown_code_fences(raw);
    let json_obj = cleaned
        .find('{')
        .and_then(|s| cleaned.rfind('}').filter(|&e| e > s).map(|e| &cleaned[s..=e]));

    let mut result = AiPanelResult {
        reply: cleaned.trim().to_string(),
        raw_response: raw.to_string(),
        ..Default::default()
    };

    if matches!(mode, AiPanelContextMode::Tasks | AiPanelContextMode::Notes) {
        let task_parsed = parse_ai_assistant_response(raw, default_notebook, Local::now());
        if !task_parsed.draft_tasks.is_empty() {
            result.draft_tasks = task_parsed.draft_tasks;
        }
        if !task_parsed.reply.is_empty() {
            result.reply = task_parsed.reply;
        }
    }

    if let Some(slice) = json_obj {
        if let Ok(dto) = serde_json::from_str::<UniversalAiDto>(slice) {
            if !dto.reply.trim().is_empty() {
                result.reply = dto.reply.trim().to_string();
            }
            if !dto.note_markdown.trim().is_empty() {
                result.note_markdown = Some(dto.note_markdown.trim().to_string());
            }
            if !dto.formula.trim().is_empty() {
                result.table_formula = Some(dto.formula.trim().to_string());
            }
            if !dto.rows.is_empty() {
                result.table_rows = dto
                    .rows
                    .into_iter()
                    .filter(|r| r.iter().any(|c| !c.trim().is_empty()))
                    .map(|cells| {
                        let dup = existing_sheet.and_then(|sh| detect_duplicate_row(sh, &cells));
                        AiTableProposedRow {
                            cells,
                            is_duplicate_warning: dup.is_some(),
                            duplicate_reason: dup.unwrap_or_default(),
                        }
                    })
                    .collect();
            }
        }
    }
    result
}

/// Checks if a proposed row has the same date token AND same numeric amount as an existing row in the sheet.
pub fn detect_duplicate_row(sheet: &Sheet, proposed_cells: &[String]) -> Option<String> {
    let prop_date = proposed_cells.iter().find_map(|c| extract_date_token(c));
    let prop_amount = proposed_cells
        .iter()
        .filter_map(|c| parse_localized_number(c))
        .find(|&n| n.abs() > 0.001);
    let (p_date, p_amt) = (prop_date?, prop_amount?);

    for (&row_idx, cols) in &sheet.cells {
        if row_idx == 0 {
            continue;
        }
        let mut has_date = false;
        let mut has_amt = false;
        for cell in cols.values() {
            if extract_date_token(&cell.raw).as_deref() == Some(p_date.as_str()) {
                has_date = true;
            }
            if let Some(n) = parse_localized_number(&cell.raw) {
                if (n - p_amt).abs() < 0.01 {
                    has_amt = true;
                }
            }
        }
        if has_date && has_amt {
            return Some(format!(
                "⚠ Похоже на дубликат: строка {} ({} · {:.2})",
                row_idx + 1,
                p_date,
                p_amt
            ));
        }
    }
    None
}

fn extract_date_token(raw: &str) -> Option<String> {
    for tok in raw.split_whitespace() {
        let clean = tok.trim_matches(|c: char| !c.is_ascii_digit() && c != '.' && c != '-');
        let parts: Vec<&str> = clean.split('.').collect();
        if parts.len() == 3
            && parts[0].len() <= 2
            && parts[1].len() <= 2
            && parts[2].len() == 4
            && parts.iter().all(|p| p.chars().all(|c| c.is_ascii_digit()))
        {
            return Some(clean.to_string());
        }
    }
    None
}
