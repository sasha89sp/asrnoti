use crate::stt::{
    build_gemini_endpoint_url, validate_proxy_url, SttEngine, SttEngineKind, SttError, SttRequest,
    SttResult,
};
use crate::task_extractor::{format_tasks_markdown, parse_extracted_tasks, ExtractedTask};
use base64::Engine;
use chrono::Local;
use reqwest::blocking::Client;
use reqwest::Proxy;
use serde_json::{json, Value};
use std::time::{Duration, Instant};
use voicenote_core::{strip_codeword_suffix, GeminiConfig, Note};

pub const DEFAULT_GEMINI_MODEL: &str = "gemini-3.5-flash-lite";

pub fn is_stt_specialized_model(model: &str) -> bool {
    model.trim().to_ascii_lowercase().contains("transcribe")
}

/// Production Gemini REST client supporting HTTP/SOCKS5 proxies, custom Base URLs,
/// multimodal audio transcription, AI summaries, and automatic HTTP 404 fallback.
pub struct GeminiClient {
    api_key: String,
    config: GeminiConfig,
    http: Client,
}

impl GeminiClient {
    pub fn new(api_key: impl Into<String>, config: GeminiConfig) -> Result<Self, SttError> {
        validate_proxy_url(&config.proxy_url)?;
        let mut builder = Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(60));

        if !config.proxy_url.trim().is_empty() {
            let proxy = Proxy::all(config.proxy_url.trim())
                .map_err(|e| SttError::InvalidProxy(e.to_string()))?;
            builder = builder.proxy(proxy);
        }

        let http = builder
            .build()
            .map_err(|e| SttError::EngineFailure(format!("Ошибка инициализации HTTP-клиента: {e}")))?;

        Ok(Self {
            api_key: api_key.into().trim().to_string(),
            config,
            http,
        })
    }

    /// Verifies API key, proxy, and model connectivity via a minimal Gemini request.
    /// Uses `/v1beta/models/<stt_model>` metadata check for STT-only `transcribe` models
    /// and tests `summary_model` with text generation.
    pub fn test_connection(&self) -> Result<String, SttError> {
        if self.api_key.is_empty() {
            return Err(SttError::EngineFailure(
                "API-ключ Gemini не задан. Введите ключ Google AI Studio в настройках.".into(),
            ));
        }
        let primary = if self.config.stt_model.trim().is_empty() {
            DEFAULT_GEMINI_MODEL
        } else {
            self.config.stt_model.trim()
        };
        let started = Instant::now();
        if is_stt_specialized_model(primary) {
            self.verify_model_metadata(primary)?;
            let ai_primary = if self.config.summary_model.trim().is_empty() {
                DEFAULT_GEMINI_MODEL
            } else {
                self.config.summary_model.trim()
            };
            let payload = json!({
                "contents": [{ "parts": [{ "text": "Reply with OK." }] }]
            });
            let (_text, used_ai) = self.post_with_fallback(ai_primary, &payload)?;
            let elapsed_ms = started.elapsed().as_millis();
            return Ok(format!(
                "Gemini API работает (STT: {primary} · ИИ: {used_ai} · {elapsed_ms} мс)"
            ));
        }
        let payload = json!({
            "contents": [{ "parts": [{ "text": "Reply with OK." }] }]
        });
        let (_text, used_model) = self.post_with_fallback(primary, &payload)?;
        let elapsed_ms = started.elapsed().as_millis();
        Ok(format!("Gemini API работает ({used_model} · {elapsed_ms} мс)"))
    }

    fn verify_model_metadata(&self, model: &str) -> Result<(), SttError> {
        let gen_url = build_gemini_endpoint_url(&self.config.custom_base_url, model)?;
        let info_url = gen_url.trim_end_matches(":generateContent");
        let resp = self
            .http
            .get(info_url)
            .header("x-goog-api-key", &self.api_key)
            .send()
            .map_err(|e| {
                SttError::EngineFailure(format!(
                    "Нет связи с Gemini API (проверьте интернет или прокси): {e}"
                ))
            })?;
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().unwrap_or_default();
            let msg = extract_google_error_message(&body);
            return Err(SttError::EngineFailure(format!(
                "STT-модель {model}: HTTP {} ({msg})",
                status.as_u16()
            )));
        }
        Ok(())
    }

    /// Transcribes pre-recorded audio using Gemini multimodal `generateContent`.
    pub fn transcribe_with_policy(
        &self,
        request: &SttRequest,
        stop_codeword: Option<&str>,
    ) -> Result<(SttResult, Vec<ExtractedTask>), SttError> {
        if self.api_key.is_empty() {
            return Err(SttError::EngineFailure(
                "API-ключ Gemini не задан — запись остаётся в офлайн-очереди.".into(),
            ));
        }
        let primary = if self.config.stt_model.trim().is_empty() {
            DEFAULT_GEMINI_MODEL
        } else {
            self.config.stt_model.trim()
        };
        let audio_b64 = base64::engine::general_purpose::STANDARD.encode(&request.audio_bytes);

        let now_local = Local::now();
        let stt_only = is_stt_specialized_model(primary);
        let prompt_mode = if stt_only && request.mode == "tasks" {
            "smart"
        } else {
            request.mode.as_str()
        };
        let instruction = build_transcription_prompt(
            prompt_mode,
            &request.custom_dictionary,
            request.include_timestamps,
            now_local,
        );

        let payload = json!({
            "contents": [{
                "parts": [
                    {
                        "inlineData": {
                            "mimeType": request.mime_type,
                            "data": audio_b64
                        }
                    },
                    { "text": instruction }
                ]
            }]
        });

        let (raw_text, _used_model) = self.post_with_fallback(primary, &payload)?;
        let cleaned = match stop_codeword {
            Some(cw) if !cw.trim().is_empty() => strip_codeword_suffix(&raw_text, cw).0,
            _ => raw_text.trim().to_string(),
        };

        if request.mode == "tasks" {
            let mut tasks = parse_extracted_tasks(&cleaned, now_local);
            if stt_only && (tasks.is_empty() || !cleaned.trim_start().starts_with('[')) {
                let now_str = now_local.format("%Y-%m-%d %H:%M (%A)").to_string();
                let extract_prompt = format!(
                    "Текущие дата и время пользователя: {now_str}. Извлеки задачи, дела и напоминания из текста в строгий JSON-массив: \
                     [{{\"title\":\"Короткое название\",\"body\":\"- [ ] Подробности\",\"due_iso\":\"YYYY-MM-DDTHH:MM\" или null,\"repeat\":\"daily\"|\"weekly\"|\"monthly\"|null,\"priority\":0|1|2|3}}]. \
                     Текст:\n{cleaned}"
                );
                if let Ok(json_reply) = self.generate_text_prompt(&extract_prompt) {
                    let refined = parse_extracted_tasks(&json_reply, now_local);
                    if !refined.is_empty() {
                        tasks = refined;
                    }
                }
            }
            let md = format_tasks_markdown(&tasks);
            let display = if md.is_empty() { cleaned.clone() } else { md };
            return Ok((
                SttResult {
                    smart_text: display.clone(),
                    verbatim_text: cleaned,
                    engine: SttEngineKind::GeminiApi,
                },
                tasks,
            ));
        }

        Ok((
            SttResult {
                smart_text: cleaned.clone(),
                verbatim_text: cleaned,
                engine: SttEngineKind::GeminiApi,
            },
            Vec::new(),
        ))
    }

    /// Combines multiple notes into a structured AI Summary ("Итоги дня" / batch summary)
    /// with thematic bullets, extracted `- [ ]` tasks, and clickable `[Title](:/<id>)` references.
    pub fn summarize_notes(&self, notes: &[Note], heading: &str) -> Result<String, SttError> {
        if self.api_key.is_empty() {
            return Err(SttError::EngineFailure(
                "API-ключ Gemini не задан. Укажите ключ в «Настройки → Запись и STT».".into(),
            ));
        }
        if notes.is_empty() {
            return Err(SttError::EngineFailure("Нет заметок для сводки.".into()));
        }

        let primary = if self.config.summary_model.trim().is_empty() {
            DEFAULT_GEMINI_MODEL
        } else {
            self.config.summary_model.trim()
        };

        let mut corpus = String::new();
        let mut links_footer = String::from("\n\n## Исходники\n");
        for (idx, note) in notes.iter().enumerate() {
            let body = if note.body_smart.trim().is_empty() {
                &note.body_verbatim
            } else {
                &note.body_smart
            };
            corpus.push_str(&format!(
                "### Заметка {}: {} (id: {})\n{}\n\n",
                idx + 1,
                note.title,
                note.id,
                body.trim()
            ));
            links_footer.push_str(&format!("- {}\n", note.internal_link()));
        }

        let prompt = format!(
            "Ты редактор личной базы знаний VoiceNote. Объедини следующие заметки в одну лаконичную структурированную Markdown-сводку «{heading}».\n\
             Требования:\n\
             1. Убери повторы, сохрани все важные факты, числа и решения.\n\
             2. Разложи ключевые мысли кратко по темам/тезисам (используй заголовки ## и списки).\n\
             3. Вынеси все найденные дела и договорённости в отдельный раздел «## Задачи» в формате `- [ ] ...`.\n\
             4. Отвечай на языке исходных заметок без вводных фраз.\n\n\
             Исходные заметки:\n{corpus}"
        );

        let payload = json!({
            "contents": [{ "parts": [{ "text": prompt }] }]
        });
        let (summary_md, _used_model) = self.post_with_fallback(primary, &payload)?;
        Ok(format!("{}{}", summary_md.trim(), links_footer))
    }

    /// Executes a general text prompt (e.g., structured AI assistant task extraction) with 404 fallback.
    pub fn generate_text_prompt(&self, prompt: &str) -> Result<String, SttError> {
        self.generate_multimodal_prompt(None, prompt, &[])
    }

    /// Executes a text + optional multimodal (images/PDFs via inlineData) Gemini request with optional model override.
    pub fn generate_multimodal_prompt(
        &self,
        model_override: Option<&str>,
        prompt: &str,
        attachments: &[(String, Vec<u8>)],
    ) -> Result<String, SttError> {
        if self.api_key.is_empty() {
            return Err(SttError::EngineFailure(
                "API-ключ Gemini не задан. Укажите ключ в «Настройки → Запись и STT».".into(),
            ));
        }
        let primary = model_override
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| {
                if self.config.summary_model.trim().is_empty() {
                    DEFAULT_GEMINI_MODEL
                } else {
                    self.config.summary_model.trim()
                }
            });
        let mut parts: Vec<Value> = Vec::with_capacity(attachments.len() + 1);
        for (mime, bytes) in attachments {
            let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
            parts.push(json!({ "inlineData": { "mimeType": mime, "data": b64 } }));
        }
        parts.push(json!({ "text": prompt }));
        let payload = json!({ "contents": [{ "parts": parts }] });
        let (reply, _used_model) = self.post_with_fallback(primary, &payload)?;
        Ok(reply)
    }

    fn post_with_fallback(
        &self,
        primary_model: &str,
        payload: &Value,
    ) -> Result<(String, String), SttError> {
        let primary_url = build_gemini_endpoint_url(&self.config.custom_base_url, primary_model)?;
        match self.post_generate_content(&primary_url, payload) {
            Ok(text) => Ok((text, primary_model.to_string())),
            Err((Some(404), err)) => {
                let err_str = err.to_string();
                let fallback_model = extract_suggested_model_from_404(&err_str)
                    .filter(|m| m != primary_model)
                    .unwrap_or_else(|| DEFAULT_GEMINI_MODEL.to_string());
                if fallback_model == primary_model {
                    return Err(err);
                }
                let fallback_url =
                    build_gemini_endpoint_url(&self.config.custom_base_url, &fallback_model)?;
                self.post_generate_content(&fallback_url, payload)
                    .map(|text| (text, fallback_model))
                    .map_err(|(_, fallback_err)| fallback_err)
            }
            Err((_, err)) => Err(err),
        }
    }

    fn post_generate_content(
        &self,
        url: &str,
        payload: &Value,
    ) -> Result<String, (Option<u16>, SttError)> {
        let resp = self
            .http
            .post(url)
            .header("x-goog-api-key", &self.api_key)
            .header("Content-Type", "application/json")
            .json(payload)
            .send()
            .map_err(|e| {
                (
                    None,
                    SttError::EngineFailure(format!(
                        "Нет связи с Gemini API (проверьте интернет или прокси): {e}"
                    )),
                )
            })?;

        let status = resp.status();
        let body_text = resp.text().unwrap_or_default();
        if !status.is_success() {
            let code = status.as_u16();
            let api_msg = extract_google_error_message(&body_text);
            let hint = match code {
                400 | 401 | 403 => "неверный API-ключ или доступ ограничен для региона (нужен прокси)",
                404 => "модель не найдена",
                429 => "превышена квота Gemini API (429)",
                _ => "ошибка сервера Gemini API",
            };
            return Err((
                Some(code),
                SttError::EngineFailure(format!("HTTP {code} ({hint}): {api_msg}")),
            ));
        }

        let parsed: Value = serde_json::from_str(&body_text).map_err(|e| {
            (
                None,
                SttError::EngineFailure(format!("Некорректный JSON от Gemini: {e}")),
            )
        })?;

        let text = parsed
            .get("candidates")
            .and_then(|c| c.get(0))
            .and_then(|c| c.get("content"))
            .and_then(|c| c.get("parts"))
            .and_then(|p| p.as_array())
            .map(|parts| {
                parts
                    .iter()
                    .filter_map(|part| part.get("text").and_then(|t| t.as_str()))
                    .collect::<Vec<_>>()
                    .join("")
            })
            .unwrap_or_default();

        if text.trim().is_empty() {
            return Err((
                None,
                SttError::EngineFailure("Gemini вернул пустой текстовый ответ.".into()),
            ));
        }
        Ok(text)
    }
}

impl SttEngine for GeminiClient {
    fn kind(&self) -> SttEngineKind {
        SttEngineKind::GeminiApi
    }

    fn is_available(&self) -> bool {
        !self.api_key.is_empty()
    }

    fn transcribe(&self, request: &SttRequest) -> Result<SttResult, SttError> {
        self.transcribe_with_policy(request, None).map(|(r, _)| r)
    }
}

fn build_transcription_prompt(
    mode: &str,
    dictionary: &str,
    timestamps: bool,
    now_local: chrono::DateTime<Local>,
) -> String {
    if mode == "tasks" {
        let now_str = now_local.format("%Y-%m-%d %H:%M (%A)").to_string();
        let dict_rule = if dictionary.trim().is_empty() {
            String::new()
        } else {
            format!(" Словарь терминов: {}.", dictionary.trim())
        };
        return format!(
            "Текущие дата и время пользователя: {now_str}. Извлеки все задачи, дела и напоминания из аудио в виде строгого JSON-массива без комментариев: \
             [{{\"title\":\"Короткое название\",\"body\":\"- [ ] Подробности\",\"due_iso\":\"YYYY-MM-DDTHH:MM\" или null,\"repeat\":\"daily\"|\"weekly\"|\"monthly\"|null,\"priority\":0|1|2|3}}]. \
             Преобразуй относительные сроки («сегодня вечером», «завтра в 10», «в пятницу») в точный `due_iso` относительно {now_str}. priority: 3=срочно, 2=важно, 1=обычно, 0=без приоритета.{dict_rule}"
        );
    }

    let style = match mode {
        "verbatim" => "Расшифруй речь максимально дословно, сохраняя формулировки говорящего.",
        "lines" => "Оформи расшифровку короткими отдельными строками по одной мысли на строку.",
        _ => "Расшифруй речь в чистый, грамотный текст: убери слова-паразиты и оговорки, строго сохранив смысл и факты.",
    };
    let ts_rule = if timestamps {
        " Добавляй метки времени [MM:SS] в начале смысловых блоков."
    } else {
        ""
    };
    let dict_rule = if dictionary.trim().is_empty() {
        String::new()
    } else {
        format!(" Используй точное написание терминов из словаря: {}.", dictionary.trim())
    };
    format!("{style}{ts_rule}{dict_rule} Верни только итоговый текст без комментариев.")
}

pub(crate) fn extract_google_error_message(body: &str) -> String {
    if let Ok(val) = serde_json::from_str::<Value>(body) {
        if let Some(msg) = val
            .get("error")
            .and_then(|e| e.get("message"))
            .and_then(|m| m.as_str())
        {
            return truncate_error(msg, 320);
        }
    }
    truncate_error(body, 320)
}

pub(crate) fn extract_suggested_model_from_404(err_msg: &str) -> Option<String> {
    let marker = "use models/";
    let idx = err_msg.find(marker)?;
    let rest = &err_msg[idx + marker.len()..];
    let candidate: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '.' || *c == '_')
        .collect();
    let trimmed = candidate.trim_end_matches('.');
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn truncate_error(s: &str, max_chars: usize) -> String {
    let trimmed = s.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_string()
    } else {
        let prefix: String = trimmed.chars().take(max_chars).collect();
        format!("{prefix}…")
    }
}
