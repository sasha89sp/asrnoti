use crate::stt::{
    build_gemini_endpoint_url, validate_proxy_url, SttEngine, SttEngineKind, SttError, SttRequest,
    SttResult,
};
use base64::Engine;
use reqwest::blocking::Client;
use reqwest::Proxy;
use serde_json::{json, Value};
use std::time::Duration;
use voicenote_core::{strip_codeword_suffix, GeminiConfig, Note};

/// Production Gemini REST client supporting HTTP/SOCKS5 proxies, custom Base URLs,
/// multimodal audio transcription (`gemini-3.5-transcribe`), and AI summaries (`gemini-4-hydrogen`).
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
            .timeout(Duration::from_secs(45));

        if !config.proxy_url.trim().is_empty() {
            let proxy = Proxy::all(config.proxy_url.trim())
                .map_err(|e| SttError::InvalidProxy(e.to_string()))?;
            builder = builder.proxy(proxy);
        }

        let http = builder
            .build()
            .map_err(|e| SttError::EngineFailure(format!("HTTP client init failed: {e}")))?;

        Ok(Self {
            api_key: api_key.into().trim().to_string(),
            config,
            http,
        })
    }

    /// Verifies API key, proxy, and model connectivity via a minimal Gemini request.
    pub fn test_connection(&self) -> Result<String, SttError> {
        if self.api_key.is_empty() {
            return Err(SttError::EngineFailure(
                "API-ключ Gemini не задан. Введите ключ Google AI Studio в настройках.".into(),
            ));
        }
        let model = if self.config.summary_model.trim().is_empty() {
            "gemini-4-hydrogen"
        } else {
            self.config.summary_model.trim()
        };
        let url = build_gemini_endpoint_url(&self.config.custom_base_url, model)?;
        let payload = json!({
            "contents": [{ "parts": [{ "text": "Reply with OK." }] }]
        });
        let text = self.post_generate_content(&url, &payload)?;
        Ok(format!("Gemini API OK ({model}): {}", text.trim()))
    }

    /// Transcribes pre-recorded audio using Gemini multimodal `generateContent`.
    pub fn transcribe_with_policy(
        &self,
        request: &SttRequest,
        stop_codeword: Option<&str>,
    ) -> Result<SttResult, SttError> {
        if self.api_key.is_empty() {
            return Err(SttError::EngineFailure(
                "API-ключ Gemini не задан — запись остаётся в офлайн-очереди.".into(),
            ));
        }
        let model = if self.config.stt_model.trim().is_empty() {
            "gemini-3.5-transcribe"
        } else {
            self.config.stt_model.trim()
        };
        let url = build_gemini_endpoint_url(&self.config.custom_base_url, model)?;
        let audio_b64 = base64::engine::general_purpose::STANDARD.encode(&request.audio_bytes);

        let instruction = build_transcription_prompt(
            &request.mode,
            &request.custom_dictionary,
            request.include_timestamps,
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

        let raw_text = self.post_generate_content(&url, &payload)?;
        let cleaned = match stop_codeword {
            Some(cw) if !cw.trim().is_empty() => strip_codeword_suffix(&raw_text, cw).0,
            _ => raw_text.trim().to_string(),
        };

        Ok(SttResult {
            smart_text: cleaned.clone(),
            verbatim_text: cleaned,
            engine: SttEngineKind::GeminiApi,
        })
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

        let model = if self.config.summary_model.trim().is_empty() {
            "gemini-4-hydrogen"
        } else {
            self.config.summary_model.trim()
        };
        let url = build_gemini_endpoint_url(&self.config.custom_base_url, model)?;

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
        let summary_md = self.post_generate_content(&url, &payload)?;
        Ok(format!("{}{}", summary_md.trim(), links_footer))
    }

    fn post_generate_content(&self, url: &str, payload: &Value) -> Result<String, SttError> {
        // Send API key via header so it never leaks in URL logs or proxy query strings.
        let resp = self
            .http
            .post(url)
            .header("x-goog-api-key", &self.api_key)
            .header("Content-Type", "application/json")
            .json(payload)
            .send()
            .map_err(|e| SttError::EngineFailure(format!("Сетевая ошибка Gemini API: {e}")))?;

        let status = resp.status();
        let body_text = resp.text().unwrap_or_default();
        if !status.is_success() {
            let hint = match status.as_u16() {
                400 | 401 | 403 => "проверьте API-ключ Google AI Studio",
                404 => "модель не найдена — проверьте имя модели",
                429 => "превышена квота Gemini API (429)",
                _ => "ошибка сервера Gemini API",
            };
            return Err(SttError::EngineFailure(format!(
                "HTTP {} ({hint}): {}",
                status.as_u16(),
                truncate_error(&body_text, 220)
            )));
        }

        let parsed: Value = serde_json::from_str(&body_text)
            .map_err(|e| SttError::EngineFailure(format!("Некорректный JSON от Gemini: {e}")))?;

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
            return Err(SttError::EngineFailure(
                "Gemini вернул пустой текстовый ответ.".into(),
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
        self.transcribe_with_policy(request, None)
    }
}

fn build_transcription_prompt(mode: &str, dictionary: &str, timestamps: bool) -> String {
    let style = match mode {
        "verbatim" => "Расшифруй речь максимально дословно, сохраняя формулировки говорящего.",
        "tasks" => "Извлеки все дела, поручения и шаги в виде Markdown-списка чекбоксов `- [ ] ...`.",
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

fn truncate_error(s: &str, max_chars: usize) -> String {
    let trimmed = s.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_string()
    } else {
        let prefix: String = trimmed.chars().take(max_chars).collect();
        format!("{prefix}…")
    }
}
