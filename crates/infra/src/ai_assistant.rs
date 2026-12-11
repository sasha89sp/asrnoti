use crate::batch_tasks::{
    format_due_with_year, parse_flexible_due_string, parse_offline_task_list, DraftTaskItem,
};
use crate::gemini_client::GeminiClient;
use crate::local_llm_client::{run_local_llm_assistant_turn, summarize_notes_local_llm};
use crate::stt::SttError;
use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};
use std::path::Path;
use voicenote_core::{GeminiConfig, LocalLlmConfig, Note};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiChatMessage {
    pub role: String, // "user" | "assistant"
    pub text: String,
}

#[derive(Debug, Clone)]
pub struct AiAssistantTurnResult {
    pub reply: String,
    pub draft_tasks: Vec<DraftTaskItem>,
}

/// Executes one turn of the VoiceNote AI Assistant via Gemini API, returning a human reply
/// plus an optional previewable batch of tasks (`draft_tasks`) without writing to the DB directly.
pub fn run_ai_assistant_turn(
    api_key: &str,
    gemini_cfg: &GeminiConfig,
    history: &[AiChatMessage],
    user_prompt: &str,
    active_note_context: Option<(&str, &str)>,
    notebook_titles: &[String],
    default_notebook: &str,
) -> Result<AiAssistantTurnResult, SttError> {
    let client = GeminiClient::new(api_key, gemini_cfg.clone())?;
    let now = Local::now();
    let today_str = now.format("%d.%m.%Y %H:%M (%A)").to_string();
    let nb_list = if notebook_titles.is_empty() {
        default_notebook.to_string()
    } else {
        notebook_titles.join(", ")
    };

    let mut prompt = format!(
        "Ты встроенный помощник по задачам и заметкам в приложении VoiceNote.\n\
         Текущая локальная дата и время: {today_str}.\n\
         Доступные блокноты: [{nb_list}]. Блокнот по умолчанию для задач: «{default_notebook}».\n\
         Твоя задача: понять запрос пользователя (включая списки из 10–50 дат, графики, заметки) и вернуть СТРОГО JSON без лишнего текста вокруг.\n\
         Формат JSON:\n\
         {{\n\
           \"reply\": \"Краткий ответ пользователю на русском (1–3 предложения)\",\n\
           \"tasks\": [\n\
             {{\n\
               \"title\": \"Краткий заголовок задачи\",\n\
               \"body\": \"Дополнительное описание (или пустая строка)\",\n\
               \"due\": \"ДД.ММ.ГГГГ ЧЧ:ММ\" (или пустая строка если срока нет),\n\
               \"priority\": 0..3 (0=обычный, 1=!, 2=!!, 3=!!!),\n\
               \"recurrence\": \"\" | \"daily\" | \"weekly\" | \"monthly\" | \"yearly\",\n\
               \"tags\": [\"тег1\"],\n\
               \"notebook\": \"Имя блокнота (или пусто для дефолтного)\"\n\
             }}\n\
           ]\n\
         }}\n\
         Правила:\n\
         1. Если пользователь просит создать/разобрать/изменить задачи — верни ПОЛНЫЙ актуальный список в массиве \"tasks\" (все пункты, не обрезай и не сокращай).\n\
         2. Если год в дате не указан, выбери ближайшую будущую дату относительно {today_str}. Если время не указано, ставь 09:00.\n\
         3. Если пользователь просто задаёт вопрос без создания задач, верни \"tasks\": [].\n\n"
    );

    if let Some((title, body)) = active_note_context {
        let trimmed_body: String = body.chars().take(6000).collect();
        prompt.push_str(&format!(
            "Контекст текущей открытой заметки:\nЗаголовок: {title}\nТекст:\n{trimmed_body}\n\n"
        ));
    }

    if !history.is_empty() {
        prompt.push_str("История диалога:\n");
        for msg in history.iter().rev().take(6).rev() {
            let role_lbl = if msg.role == "user" { "Пользователь" } else { "Ассистент" };
            prompt.push_str(&format!("{role_lbl}: {}\n", msg.text.trim()));
        }
        prompt.push('\n');
    }

    prompt.push_str(&format!("Новый запрос пользователя:\n{}\n", user_prompt.trim()));

    let raw = client.generate_text_prompt(&prompt)?;
    Ok(parse_ai_assistant_response(&raw, default_notebook, now))
}

/// Routes Daily/Batch Summaries across Gemini API and Local LLM according to `LocalLlmConfig`.
pub fn summarize_notes_hybrid(
    api_key: &str,
    gemini_cfg: &GeminiConfig,
    models_dir: &Path,
    local_llm_cfg: &LocalLlmConfig,
    local_llm_api_key: &str,
    notes: &[Note],
    heading: &str,
) -> Result<(String, bool), SttError> {
    if local_llm_cfg.should_prefer_local_for_ai_and_summary() {
        let md = summarize_notes_local_llm(
            models_dir,
            local_llm_cfg,
            local_llm_api_key,
            &gemini_cfg.proxy_url,
            notes,
            heading,
        )?;
        return Ok((md, false));
    }
    if api_key.trim().is_empty() {
        if local_llm_cfg.should_fallback_local_for_ai_and_summary() {
            let md = summarize_notes_local_llm(
                models_dir,
                local_llm_cfg,
                local_llm_api_key,
                &gemini_cfg.proxy_url,
                notes,
                heading,
            )?;
            return Ok((md, false));
        }
        return Err(SttError::EngineFailure(
            "API-ключ Gemini не задан. Укажите ключ в «Настройки → Запись и STT».".into(),
        ));
    }
    match GeminiClient::new(api_key, gemini_cfg.clone())?.summarize_notes(notes, heading) {
        Ok(md) => Ok((md, true)),
        Err(err) => {
            if local_llm_cfg.should_fallback_local_for_ai_and_summary() {
                if let Ok(md) = summarize_notes_local_llm(
                    models_dir,
                    local_llm_cfg,
                    local_llm_api_key,
                    &gemini_cfg.proxy_url,
                    notes,
                    heading,
                ) {
                    return Ok((md, false));
                }
            }
            Err(err)
        }
    }
}

/// Routes AI Assistant turns across Gemini API and Local LLM according to `LocalLlmConfig`.
#[allow(clippy::too_many_arguments)]
pub fn run_ai_assistant_hybrid(
    api_key: &str,
    gemini_cfg: &GeminiConfig,
    models_dir: &Path,
    local_llm_cfg: &LocalLlmConfig,
    local_llm_api_key: &str,
    history: &[AiChatMessage],
    user_prompt: &str,
    active_note_context: Option<(&str, &str)>,
    notebook_titles: &[String],
    default_notebook: &str,
) -> Result<AiAssistantTurnResult, SttError> {
    if local_llm_cfg.should_prefer_local_for_ai_and_summary() {
        return run_local_llm_assistant_turn(
            models_dir,
            local_llm_cfg,
            local_llm_api_key,
            &gemini_cfg.proxy_url,
            history,
            user_prompt,
            active_note_context,
            notebook_titles,
            default_notebook,
        );
    }
    if api_key.trim().is_empty() {
        if local_llm_cfg.should_fallback_local_for_ai_and_summary() {
            return run_local_llm_assistant_turn(
                models_dir,
                local_llm_cfg,
                local_llm_api_key,
                &gemini_cfg.proxy_url,
                history,
                user_prompt,
                active_note_context,
                notebook_titles,
                default_notebook,
            );
        }
        return Err(SttError::EngineFailure(
            "Не задан API-ключ Gemini и не включена локальная LLM.".into(),
        ));
    }
    match run_ai_assistant_turn(
        api_key,
        gemini_cfg,
        history,
        user_prompt,
        active_note_context,
        notebook_titles,
        default_notebook,
    ) {
        Ok(res) => Ok(res),
        Err(err) => {
            if local_llm_cfg.should_fallback_local_for_ai_and_summary() {
                if let Ok(local_res) = run_local_llm_assistant_turn(
                    models_dir,
                    local_llm_cfg,
                    local_llm_api_key,
                    &gemini_cfg.proxy_url,
                    history,
                    user_prompt,
                    active_note_context,
                    notebook_titles,
                    default_notebook,
                ) {
                    return Ok(local_res);
                }
            }
            Err(err)
        }
    }
}

#[derive(Debug, Deserialize)]
struct RawAiResponse {
    #[serde(default)]
    reply: String,
    #[serde(default)]
    tasks: Vec<RawAiTask>,
}

#[derive(Debug, Deserialize)]
struct RawAiTask {
    #[serde(default)]
    title: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    due: String,
    #[serde(default)]
    priority: u8,
    #[serde(default)]
    recurrence: String,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    notebook: String,
}

pub fn parse_ai_assistant_response(
    raw: &str,
    default_notebook: &str,
    now: DateTime<Local>,
) -> AiAssistantTurnResult {
    let cleaned = strip_markdown_code_fences(raw);
    let json_slice = extract_json_object(&cleaned).unwrap_or(cleaned.trim());
    if let Ok(parsed) = serde_json::from_str::<RawAiResponse>(json_slice) {
        let mut draft_tasks = Vec::new();
        for t in parsed.tasks {
            let title = t.title.trim().to_string();
            if title.is_empty() || is_technical_or_boilerplate_line(&title) || is_schema_placeholder(&title) {
                continue;
            }
            let due_at_ms = parse_flexible_due_string(&t.due, now);
            let due_label = due_at_ms.map(format_due_with_year).unwrap_or_default();
            let rec = match t.recurrence.trim().to_ascii_lowercase().as_str() {
                "daily" | "weekly" | "monthly" | "yearly" => {
                    t.recurrence.trim().to_ascii_lowercase()
                }
                _ => String::new(),
            };
            let notebook_name = if t.notebook.trim().is_empty() {
                default_notebook.to_string()
            } else {
                t.notebook.trim().to_string()
            };
            let tags: Vec<String> = t
                .tags
                .into_iter()
                .map(|s| s.trim().trim_start_matches('#').to_string())
                .filter(|s| !s.is_empty())
                .collect();
            draft_tasks.push(DraftTaskItem {
                title,
                body: t.body.trim().to_string(),
                due_at_ms,
                due_label,
                priority: t.priority.min(3),
                recurrence: rec,
                tags,
                notebook_name,
                selected: true,
            });
        }
        let reply = if parsed.reply.trim().is_empty() {
            if draft_tasks.is_empty() {
                "Готово.".into()
            } else {
                format!(
                    "Подготовлено задач: {}. Проверьте список и нажмите «Создать».",
                    draft_tasks.len()
                )
            }
        } else {
            parsed.reply.trim().to_string()
        };
        return AiAssistantTurnResult { reply, draft_tasks };
    }

    // Never turn broken JSON fragments or fenced empty arrays into fake task cards
    let trimmed = cleaned.trim();
    if trimmed == "[]" || trimmed == "{}" || trimmed.starts_with('{') || trimmed.starts_with('[') {
        return AiAssistantTurnResult {
            reply: "ИИ не вернул новых задач.".into(),
            draft_tasks: Vec::new(),
        };
    }

    // Fallback: if Gemini replied with plain list text, parse it deterministically and drop syntax junk
    let fallback_tasks: Vec<DraftTaskItem> = parse_offline_task_list(&cleaned, default_notebook, now)
        .into_iter()
        .filter(|t| !is_technical_or_boilerplate_line(&t.title))
        .collect();
    AiAssistantTurnResult {
        reply: cleaned.trim().to_string(),
        draft_tasks: fallback_tasks,
    }
}

fn extract_json_object(raw: &str) -> Option<&str> {
    let start = raw.find('{')?;
    let end = raw.rfind('}')?;
    (end > start).then_some(&raw[start..=end])
}

/// Removes ```json / ``` markdown fences so raw syntax never leaks into task titles.
pub fn strip_markdown_code_fences(raw: &str) -> String {
    raw.lines()
        .filter(|line| !line.trim_start().starts_with("```"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Detects JSON punctuation, markdown fence artifacts, or "no tasks found" boilerplate.
pub fn is_technical_or_boilerplate_line(line: &str) -> bool {
    let t = line.trim();
    if t.is_empty() || t.starts_with("```") || !t.chars().any(|c| c.is_alphanumeric()) {
        return true;
    }
    if matches!(
        t,
        "[" | "]" | "[]" | "{" | "}" | "{}" | "," | "}," | "]," | "null" | "json" | "JSON"
    ) {
        return true;
    }
    if (t.starts_with('"') && t.contains("\":"))
        || t.starts_with("\"title\":")
        || t.starts_with("\"body\":")
        || t.starts_with("\"due")
        || t.starts_with("\"tasks\":")
        || t.starts_with("\"reply\":")
    {
        return true;
    }
    matches!(
        t.to_lowercase().as_str(),
        "нет задач" | "задач не найдено" | "задачи не найдены" | "задач нет"
            | "no tasks" | "no tasks found" | "none"
    )
}

/// Detects literal JSON schema hints copied verbatim by small local models.
pub fn is_schema_placeholder(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return false;
    }
    let inner = trimmed.trim_matches(|c| matches!(c, '<' | '>' | '"' | '«' | '»')).trim().to_lowercase();
    matches!(
        inner.as_str(),
        "..." | "итоговый markdown-текст" | "готовый markdown-текст заметки"
            | "только отредактированный выделенный фрагмент"
            | "только отредактированный выделенный фрагмент (не всю заметку целиком!)"
            | "отредактированный фрагмент в markdown"
            | "отредактированный фрагмент в markdown (только фрагмент)"
            | "краткий ответ" | "краткий комментарий" | "краткий отчёт"
            | "что изменено" | "название задачи" | "подробности или пусто"
            | "краткое содержимое фото/pdf (если были вложения)"
            | "суть фото/pdf или пусто" | "текст комментария"
            | "формула или пусто" | "значение1" | "значение2"
            | "кол.a" | "кол.b" | "дд.мм.гггг 09:00" | "дд.мм.гггг чч:мм"
    )
}

/// Extracts tasks from numbered, bulleted, checkbox, or dated lines when a small model
/// places tasks inside `reply` or `note_markdown` while leaving `"tasks": []`.
pub fn extract_fallback_tasks_from_text(
    raw_text: &str,
    default_notebook: &str,
    now: DateTime<Local>,
) -> Vec<DraftTaskItem> {
    let candidate_lines: Vec<&str> = raw_text
        .lines()
        .map(str::trim)
        .filter(|line| {
            if line.is_empty() || line.ends_with(':') || line.ends_with('?') {
                return false;
            }
            if is_technical_or_boilerplate_line(line) || is_schema_placeholder(line) {
                return false;
            }
            let has_bullet = line.starts_with("- ") || line.starts_with("* ") || line.starts_with("• ");
            let first_tok_numbered = line
                .split_once(|c: char| c == '.' || c == ')')
                .is_some_and(|(num, rest)| !num.is_empty() && num.len() <= 3 && num.chars().all(|c| c.is_ascii_digit()) && rest.starts_with(' '));
            has_bullet || first_tok_numbered || parse_flexible_due_string(line, now).is_some()
        })
        .collect();
    if candidate_lines.is_empty() {
        return Vec::new();
    }
    let joined = candidate_lines.join("\n");
    parse_offline_task_list(&joined, default_notebook, now)
        .into_iter()
        .filter(|t| !is_technical_or_boilerplate_line(&t.title) && !is_schema_placeholder(&t.title))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn parses_gemini_json_fenced_response() {
        let now = Local.with_ymd_and_hms(2026, 3, 1, 10, 0, 0).unwrap();
        let raw = "```json\n{\"reply\":\"Готово\",\"tasks\":[{\"title\":\"Оплата\",\"due\":\"10.04.2026 09:00\",\"priority\":1,\"recurrence\":\"monthly\",\"tags\":[\"#дом\"],\"notebook\":\"Проекты\"}]}\n```";
        let res = parse_ai_assistant_response(raw, "Входящие", now);
        assert_eq!(res.reply, "Готово");
        assert_eq!(res.draft_tasks.len(), 1);
        assert_eq!(res.draft_tasks[0].due_label, "10.04.2026 09:00");
        assert_eq!(res.draft_tasks[0].notebook_name, "Проекты");
        assert_eq!(res.draft_tasks[0].tags, vec!["дом"]);
    }

    #[test]
    fn ignores_fenced_empty_tasks_json() {
        let now = Local.with_ymd_and_hms(2026, 3, 1, 10, 0, 0).unwrap();
        let res = parse_ai_assistant_response("```json\n[]\n```", "Задачи", now);
        assert!(res.draft_tasks.is_empty());
    }

    #[test]
    fn detects_schema_placeholders_and_extracts_list_from_reply() {
        assert!(is_schema_placeholder("Итоговый Markdown-текст"));
        assert!(is_schema_placeholder("<готовый Markdown-текст заметки>"));
        assert!(!is_schema_placeholder("## План работы"));

        let now = Local.with_ymd_and_hms(2026, 12, 1, 10, 0, 0).unwrap();
        let reply = "Задачи:\n1. \"11.12.2026\" — Закрыть карту\n2. 15.12.2026 — Оплатить связь";
        let tasks = extract_fallback_tasks_from_text(reply, "Задачи", now);
        assert_eq!(tasks.len(), 2);
        assert_eq!(tasks[0].due_label, "11.12.2026 09:00");
        assert!(tasks[0].title.contains("Закрыть карту"));
    }
}
