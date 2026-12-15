use crate::ai_assistant::{parse_ai_assistant_response, AiAssistantTurnResult, AiChatMessage};
use crate::local_llm_catalog::resolve_active_gguf_and_mmproj;
use crate::local_llm_server::{
    ensure_llama_server_running_with_mmproj, local_llm_active_offload_label,
};
use crate::stt::{validate_proxy_url, SttError};
use crate::task_extractor::{parse_extracted_tasks, ExtractedTask};
use chrono::Local;
use reqwest::blocking::Client;
use reqwest::Proxy;
use serde_json::{json, Value};
use std::path::Path;
use std::time::{Duration, Instant};
use voicenote_core::{LocalLlmConfig, LocalLlmProvider, Note};

/// Validates an external OpenAI-compatible HTTP/HTTPS endpoint URL and ensures `/v1` base path.
pub fn normalize_llm_endpoint_url(raw: &str) -> Result<String, SttError> {
    let trimmed = raw.trim().trim_end_matches('/');
    if !(trimmed.starts_with("http://") || trimmed.starts_with("https://")) {
        return Err(SttError::InvalidUrl(raw.to_string()));
    }
    let without_chat = trimmed
        .strip_suffix("/chat/completions")
        .unwrap_or(trimmed)
        .trim_end_matches('/');
    if without_chat.ends_with("/v1") {
        Ok(without_chat.to_string())
    } else {
        Ok(format!("{without_chat}/v1"))
    }
}

pub fn resolve_llm_target(
    models_dir: &Path,
    cfg: &LocalLlmConfig,
) -> Result<(String, String, bool), SttError> {
    if cfg!(target_os = "android") || cfg.provider == LocalLlmProvider::ExternalApi {
        let base_v1 = normalize_llm_endpoint_url(&cfg.endpoint_url)?;
        let model = if cfg.external_model_name.trim().is_empty() {
            "qwen2.5:1.5b".to_string()
        } else {
            cfg.external_model_name.trim().to_string()
        };
        return Ok((base_v1, model, false));
    }

    let (gguf, mmproj) = resolve_active_gguf_and_mmproj(models_dir, cfg).ok_or_else(|| {
        SttError::ModelNotInstalled(
            "Не выбрана или не скачана локальная GGUF-модель. Скачайте модель или выберите .gguf файл в настройках."
                .into(),
        )
    })?;
    let ctx = cfg.max_context_tokens.max(8192);
    let (base_v1, model_name) = ensure_llama_server_running_with_mmproj(
        models_dir,
        &gguf,
        mmproj.as_deref(),
        ctx,
        cfg.gpu_backend,
    )?;
    Ok((base_v1, model_name, true))
}

/// Tests connectivity and response speed of embedded or external Local LLM.
pub fn test_local_llm_connection(
    models_dir: &Path,
    cfg: &LocalLlmConfig,
    api_key: &str,
    proxy_url: &str,
) -> Result<String, SttError> {
    let started = Instant::now();
    let (base_v1, model, is_embedded) = resolve_llm_target(models_dir, cfg)?;
    let client = build_llm_http_client(&base_v1, proxy_url, 60)?;

    let reply = call_chat_completions(
        &client,
        &base_v1,
        &model,
        api_key,
        "Reply with a single word: OK.",
        "Ping",
        0.0,
        24,
    )?;
    let _ = reply;
    let ms = started.elapsed().as_millis();
    if is_embedded {
        let offload = local_llm_active_offload_label();
        if offload.is_empty() {
            Ok(format!("Встроенная LLM работает ({model} · {ms} мс)"))
        } else {
            Ok(format!("Встроенная LLM работает ({model} · {offload} · {ms} мс)"))
        }
    } else {
        Ok(format!("Внешняя LLM работает ({model} · {ms} мс)"))
    }
}

/// Refines raw local STT transcript (punctuation, capitalization, custom dictionary, filler cleanup)
/// with strict anti-chatter sanitization and fallback to raw text on anomalies.
pub fn postprocess_transcript_local_llm(
    models_dir: &Path,
    cfg: &LocalLlmConfig,
    api_key: &str,
    proxy_url: &str,
    raw_text: &str,
    dictionary: &str,
) -> Result<String, SttError> {
    let raw_trimmed = raw_text.trim();
    if raw_trimmed.chars().count() < 12 {
        return Ok(raw_trimmed.to_string());
    }
    let (base_v1, model, _) = resolve_llm_target(models_dir, cfg)?;
    let client = build_llm_http_client(&base_v1, proxy_url, 90)?;

    let dict_hint = if dictionary.trim().is_empty() {
        String::new()
    } else {
        format!(" Используй точное написание терминов: {}.", dictionary.trim())
    };
    let system_prompt = format!(
        "Ты редактор голосовой диктовки. Восстанови пунктуацию, заглавные буквы и исправь явные оговорки/слова-паразиты, \
         строго сохраняя смысл, язык и все факты.{dict_hint} \
         Верни ТОЛЬКО исправленный текст без вступлений, кавычек и пояснений."
    );
    let temp = f64::from(cfg.temperature_pct.min(50)) / 100.0;
    let out = call_chat_completions(
        &client,
        &base_v1,
        &model,
        api_key,
        &system_prompt,
        raw_trimmed,
        temp,
        1024,
    )?;
    Ok(sanitize_postprocessed_output(raw_trimmed, &out))
}

/// Extracts structured tasks from local transcript via Local LLM JSON array generation.
pub fn extract_tasks_local_llm(
    models_dir: &Path,
    cfg: &LocalLlmConfig,
    api_key: &str,
    proxy_url: &str,
    transcript: &str,
    now_local: chrono::DateTime<Local>,
) -> Result<Vec<ExtractedTask>, SttError> {
    let (base_v1, model, _) = resolve_llm_target(models_dir, cfg)?;
    let client = build_llm_http_client(&base_v1, proxy_url, 90)?;
    let now_str = now_local.format("%Y-%m-%d %H:%M (%A)").to_string();
    let system_prompt = format!(
        "Текущие дата и время: {now_str}. Извлеки задачи, дела и напоминания из текста в строгий JSON-массив без пояснений: \
         [{{\"title\":\"Короткое название\",\"body\":\"- [ ] Подробности\",\"due_iso\":\"YYYY-MM-DDTHH:MM\" или null,\"repeat\":\"daily\"|\"weekly\"|\"monthly\"|null,\"priority\":0|1|2|3}}]."
    );
    let reply = call_chat_completions(
        &client,
        &base_v1,
        &model,
        api_key,
        &system_prompt,
        transcript.trim(),
        0.1,
        1024,
    )?;
    let tasks = parse_extracted_tasks(&reply, now_local);
    if tasks.is_empty() {
        Ok(parse_extracted_tasks(transcript, now_local))
    } else {
        Ok(tasks)
    }
}

/// Generates structured Markdown Daily Summary ("Итоги дня") locally via Local LLM.
pub fn summarize_notes_local_llm(
    models_dir: &Path,
    cfg: &LocalLlmConfig,
    api_key: &str,
    proxy_url: &str,
    notes: &[Note],
    heading: &str,
) -> Result<String, SttError> {
    if notes.is_empty() {
        return Err(SttError::EngineFailure("Нет заметок для сводки.".into()));
    }
    let (base_v1, model, _) = resolve_llm_target(models_dir, cfg)?;
    let client = build_llm_http_client(&base_v1, proxy_url, 180)?;

    let mut corpus = String::new();
    let mut links_footer = String::from("\n\n## Исходники\n");
    for (idx, note) in notes.iter().enumerate() {
        let body = if note.body_smart.trim().is_empty() {
            &note.body_verbatim
        } else {
            &note.body_smart
        };
        let clipped: String = body.trim().chars().take(1800).collect();
        corpus.push_str(&format!("### {}. {}\n{}\n\n", idx + 1, note.title, clipped));
        links_footer.push_str(&format!("- {}\n", note.internal_link()));
    }

    let system_prompt = format!(
        "Ты редактор VoiceNote. Объедини заметки в лаконичную Markdown-сводку «{heading}» \
         с заголовками ##, короткими тезисами и разделом «## Задачи» в формате `- [ ] ...`. Отвечай без вводных фраз."
    );
    let summary_md = call_chat_completions(
        &client,
        &base_v1,
        &model,
        api_key,
        &system_prompt,
        &corpus,
        0.2,
        1536,
    )?;
    Ok(format!("{}{}", summary_md.trim(), links_footer))
}

/// Executes one turn of the VoiceNote AI Assistant via Local/External OpenAI-compatible LLM.
pub fn run_local_llm_assistant_turn(
    models_dir: &Path,
    cfg: &LocalLlmConfig,
    api_key: &str,
    proxy_url: &str,
    history: &[AiChatMessage],
    user_prompt: &str,
    active_note_context: Option<(&str, &str)>,
    notebook_titles: &[String],
    default_notebook: &str,
) -> Result<AiAssistantTurnResult, SttError> {
    let (base_v1, model, _) = resolve_llm_target(models_dir, cfg)?;
    let client = build_llm_http_client(&base_v1, proxy_url, 180)?;

    let now = Local::now();
    let today_str = now.format("%d.%m.%Y %H:%M (%A)").to_string();
    let nb_list = if notebook_titles.is_empty() {
        default_notebook.to_string()
    } else {
        notebook_titles.join(", ")
    };

    let system_prompt = format!(
        "Ты помощник по задачам и заметкам VoiceNote. Сегодня: {today_str}. Блокноты: [{nb_list}]. Дефолт: «{default_notebook}».\n\
         Верни СТРОГО JSON без пояснений вокруг:\n\
         {{\"reply\":\"Краткий ответ\",\"tasks\":[{{\"title\":\"...\",\"body\":\"...\",\"due\":\"ДД.ММ.ГГГГ ЧЧ:ММ\" или \"\",\"priority\":0..3,\"recurrence\":\"\"|\"daily\"|\"weekly\"|\"monthly\"|\"yearly\",\"tags\":[],\"notebook\":\"\"}}]}}"
    );

    let mut user_msg = String::new();
    if let Some((title, body)) = active_note_context {
        let trimmed_body: String = body.chars().take(3500).collect();
        user_msg.push_str(&format!("Открытая заметка «{title}»:\n{trimmed_body}\n\n"));
    }
    if !history.is_empty() {
        for msg in history.iter().rev().take(4).rev() {
            let role = if msg.role == "user" { "Пользователь" } else { "Ассистент" };
            user_msg.push_str(&format!("{role}: {}\n", msg.text.trim()));
        }
        user_msg.push('\n');
    }
    user_msg.push_str(&format!("Запрос:\n{}", user_prompt.trim()));

    let raw = call_chat_completions(
        &client,
        &base_v1,
        &model,
        api_key,
        &system_prompt,
        &user_msg,
        0.1,
        2048,
    )?;
    Ok(parse_ai_assistant_response(&raw, default_notebook, now))
}

/// Applies configured Local LLM post-processing and/or task extraction after local STT.
#[allow(clippy::too_many_arguments)]
pub fn refine_local_stt_with_llm(
    models_dir: &Path,
    local_llm_cfg: &LocalLlmConfig,
    local_llm_api_key: &str,
    proxy_url: &str,
    raw_text: &str,
    mode: &str,
    custom_dictionary: &str,
    offline_mode: voicenote_core::OfflineSttMode,
    is_clipboard_dictation: bool,
    gemini_failed_or_missing: bool,
) -> (String, Vec<ExtractedTask>, bool, Option<String>) {
    let mut llm_warning: Option<String> = None;
    let mut used_llm = false;
    let mut refined = raw_text.to_string();

    if mode != "verbatim"
        && local_llm_cfg.should_postprocess_local_stt(
            is_clipboard_dictation,
            offline_mode,
            gemini_failed_or_missing,
        )
    {
        match postprocess_transcript_local_llm(
            models_dir,
            local_llm_cfg,
            local_llm_api_key,
            proxy_url,
            raw_text,
            custom_dictionary,
        ) {
            Ok(polished) if !polished.trim().is_empty() => {
                refined = polished;
                used_llm = true;
            }
            Ok(_) => {}
            Err(e) => llm_warning = Some(format!("Локальная LLM пропущена: {e}")),
        }
    }

    let (smart_text, extracted_tasks) = if mode == "tasks" {
        let tasks = if local_llm_cfg
            .should_extract_tasks_after_local_stt(offline_mode, gemini_failed_or_missing)
        {
            match extract_tasks_local_llm(
                models_dir,
                local_llm_cfg,
                local_llm_api_key,
                proxy_url,
                &refined,
                Local::now(),
            ) {
                Ok(t) => {
                    used_llm = true;
                    t
                }
                Err(e) => {
                    if llm_warning.is_none() {
                        llm_warning = Some(format!("Извлечение задач LLM пропущено: {e}"));
                    }
                    parse_extracted_tasks(&refined, Local::now())
                }
            }
        } else {
            parse_extracted_tasks(&refined, Local::now())
        };
        let md = crate::task_extractor::format_tasks_markdown(&tasks);
        (if md.is_empty() { refined } else { md }, tasks)
    } else {
        (refined, Vec::new())
    };

    (smart_text, extracted_tasks, used_llm, llm_warning)
}

#[allow(clippy::too_many_arguments)]
fn call_chat_completions(
    client: &Client, base_v1: &str, model: &str, api_key: &str,
    system_prompt: &str, user_prompt: &str, temperature: f64, max_tokens: u32,
) -> Result<String, SttError> {
    let url = format!("{base_v1}/chat/completions");
    let mut payload = json!({
        "model": model, "temperature": temperature, "max_tokens": max_tokens.max(64),
        "stream": false, "chat_template_kwargs": { "enable_thinking": false },
        "messages": [ { "role": "system", "content": system_prompt }, { "role": "user", "content": user_prompt } ]
    });
    let send_once = |body: &Value| {
        let mut req = client.post(&url).header("Content-Type", "application/json");
        if !api_key.trim().is_empty() { req = req.bearer_auth(api_key.trim()); }
        req.json(body).send().map_err(|e| SttError::EngineFailure(format!("Нет связи с локальной LLM ({base_v1}): {e}")))
    };
    let mut resp = send_once(&payload)?;
    if matches!(resp.status().as_u16(), 400 | 422) {
        if let Some(obj) = payload.as_object_mut() { obj.remove("chat_template_kwargs"); }
        resp = send_once(&payload)?;
    }
    let (status, body) = (resp.status(), resp.text().unwrap_or_default());
    if !status.is_success() {
        return Err(SttError::EngineFailure(format!("Локальный LLM HTTP {}: {}", status.as_u16(), body.chars().take(160).collect::<String>())));
    }
    let parsed: Value = serde_json::from_str(&body)
        .map_err(|e| SttError::EngineFailure(format!("Некорректный JSON от локальной LLM: {e}")))?;
    let msg_obj = parsed.pointer("/choices/0/message");
    let raw = msg_obj.and_then(|m| m.get("content")).and_then(|v| v.as_str()).unwrap_or("").trim();
    let cleaned = crate::ai_response_clean::strip_think_blocks(raw);
    let content = if !cleaned.is_empty() {
        cleaned
    } else if !raw.is_empty() {
        raw.to_string()
    } else {
        msg_obj.and_then(|m| m.get("reasoning_content").or_else(|| m.get("reasoning"))).and_then(|v| v.as_str()).unwrap_or("").trim().to_string()
    };
    if content.is_empty() {
        return Err(SttError::EngineFailure("Локальная LLM вернула пустой ответ.".into()));
    }
    Ok(content)
}

fn build_llm_http_client(
    base_v1: &str,
    proxy_url: &str,
    timeout_secs: u64,
) -> Result<Client, SttError> {
    let is_local = base_v1.contains("127.0.0.1")
        || base_v1.contains("localhost")
        || base_v1.contains("://192.168.")
        || base_v1.contains("://10.")
        || base_v1.contains("://172.");
    let mut builder = Client::builder()
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(timeout_secs));
    if is_local || proxy_url.trim().is_empty() {
        builder = builder.no_proxy();
    } else {
        validate_proxy_url(proxy_url)?;
        let proxy =
            Proxy::all(proxy_url.trim()).map_err(|e| SttError::InvalidProxy(e.to_string()))?;
        builder = builder.proxy(proxy);
    }
    builder
        .build()
        .map_err(|e| SttError::EngineFailure(format!("HTTP-клиент LLM: {e}")))
}

fn sanitize_postprocessed_output(raw: &str, out: &str) -> String {
    let mut text = out.trim();
    if text.starts_with("```") {
        text = text.trim_start_matches("```").trim();
        if let Some(rest) = text.strip_prefix("markdown").or_else(|| text.strip_prefix("text")) {
            text = rest.trim();
        }
        if let Some(stripped) = text.strip_suffix("```") {
            text = stripped.trim();
        }
    }
    for prefix in ["Вот исправленный текст:", "Исправленный текст:", "Текст:"] {
        if let Some(rest) = text.strip_prefix(prefix) {
            text = rest.trim();
        }
    }
    let clean = text.trim_matches('"').trim();
    let raw_chars = raw.chars().count();
    let clean_chars = clean.chars().count();
    if clean.is_empty()
        || clean_chars > raw_chars.saturating_mul(2).saturating_add(120)
        || (raw_chars > 40 && clean_chars < raw_chars / 4)
    {
        return raw.to_string();
    }
    clean.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_lan_and_ollama_urls() {
        assert_eq!(
            normalize_llm_endpoint_url("http://192.168.1.50:11434").unwrap(),
            "http://192.168.1.50:11434/v1"
        );
        assert_eq!(
            normalize_llm_endpoint_url("http://192.168.1.50:11434/v1/chat/completions").unwrap(),
            "http://192.168.1.50:11434/v1"
        );
        assert!(normalize_llm_endpoint_url("file:///etc/passwd").is_err());
    }

    #[test]
    fn guards_against_small_llm_chatter_or_truncation() {
        assert_eq!(
            sanitize_postprocessed_output(
                "созвон завтра в десять утра по проекту",
                "Исправленный текст: \"Созвон завтра в десять утра по проекту.\""
            ),
            "Созвон завтра в десять утра по проекту."
        );
    }
}
