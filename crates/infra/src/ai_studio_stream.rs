use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use reqwest::blocking::Client;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::io::{BufRead, BufReader};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use voicenote_core::GeminiConfig;

use crate::ai_panel::AiAttachmentInput;
use crate::ai_studio_media::compress_image_for_ai;
use crate::gemini_client::{extract_google_error_message, extract_suggested_model_from_404};
use crate::stt::SttError;

const STREAM_TIMEOUT_SECS: u64 = 75;
const FALLBACK_GEMINI_MODEL: &str = "gemini-3.5-flash-lite";

fn build_client(proxy_url: &str, timeout_secs: u64) -> Result<Client, SttError> {
    let mut b = Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(timeout_secs));
    let p = proxy_url.trim();
    if !p.is_empty() {
        b = b.proxy(reqwest::Proxy::all(p).map_err(|e| SttError::InvalidProxy(e.to_string()))?);
    }
    b.build().map_err(|e| SttError::EngineFailure(e.to_string()))
}

fn gemini_base(cfg: &GeminiConfig) -> &str {
    let c = cfg.custom_base_url.trim().trim_end_matches('/');
    if c.is_empty() { "https://generativelanguage.googleapis.com" } else { c }
}

fn resolve_gemini_stream_model(model_override: &str, summary_model: &str) -> String {
    let ov = model_override.trim();
    if !ov.is_empty() {
        return ov.to_string();
    }
    let cfg = summary_model.trim();
    let low = cfg.to_ascii_lowercase();
    if cfg.is_empty()
        || low.contains("transcribe")
        || matches!(low.as_str(), "gemini-2.5-flash" | "gemini-2.5-pro" | "gemini-4-hydrogen")
    {
        FALLBACK_GEMINI_MODEL.to_string()
    } else {
        cfg.to_string()
    }
}

/// Streams Gemini multimodal responses without extra web tools (compat entry point).
#[allow(clippy::too_many_arguments)]
pub fn stream_gemini_multimodal<F>(
    api_key: &str,
    gemini_cfg: &GeminiConfig,
    model_override: &str,
    prompt_text: &str,
    attachments: &[AiAttachmentInput],
    cancel: &Arc<AtomicBool>,
    on_delta: F,
) -> Result<String, SttError>
where
    F: FnMut(&str),
{
    stream_gemini_multimodal_with_search(
        api_key, gemini_cfg, model_override, prompt_text, attachments, false, cancel, on_delta,
    )
}

/// Streams a Gemini multimodal response via `streamGenerateContent?alt=sse` with optional
/// live Google Search Grounding (`google_search`), automatic 404 model fallback, and source citations.
#[allow(clippy::too_many_arguments)]
pub fn stream_gemini_multimodal_with_search<F>(
    api_key: &str,
    gemini_cfg: &GeminiConfig,
    model_override: &str,
    prompt_text: &str,
    attachments: &[AiAttachmentInput],
    enable_google_search: bool,
    cancel: &Arc<AtomicBool>,
    mut on_delta: F,
) -> Result<String, SttError>
where
    F: FnMut(&str),
{
    let key = api_key.trim();
    if key.is_empty() {
        return Err(SttError::EngineFailure("Не указан Gemini API-ключ".into()));
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(SttError::EngineFailure("Запрос остановлен пользователем".into()));
    }
    let client = build_client(&gemini_cfg.proxy_url, STREAM_TIMEOUT_SECS)?;
    let primary_model = resolve_gemini_stream_model(model_override, &gemini_cfg.summary_model);

    let mut parts = vec![json!({ "text": prompt_text })];
    for att in attachments {
        let (data, mime) = compress_image_for_ai(&att.bytes, &att.mime_type, 1600);
        parts.push(json!({ "inline_data": { "mime_type": mime, "data": STANDARD.encode(&data) } }));
    }
    let mut body = json!({
        "contents": [{ "role": "user", "parts": parts }],
        "generationConfig": { "temperature": 0.25 }
    });
    if enable_google_search {
        body["tools"] = json!([{ "google_search": {} }]);
    }

    let base = gemini_base(gemini_cfg);
    let post_model = |mdl: &str, payload: &Value| {
        let url = format!("{base}/v1beta/models/{mdl}:streamGenerateContent?alt=sse");
        client
            .post(&url)
            .header("x-goog-api-key", key)
            .json(payload)
            .send()
            .map_err(|e| SttError::EngineFailure(format!("Нет связи с Gemini API: {e}")))
    };

    let mut resp = post_model(&primary_model, &body)?;
    if enable_google_search && matches!(resp.status().as_u16(), 400 | 422) {
        if let Some(obj) = body.as_object_mut() { obj.remove("tools"); }
        resp = post_model(&primary_model, &body)?;
    }

    if resp.status().as_u16() == 404 {
        let err_body = resp.text().unwrap_or_default();
        let mut tried = vec![primary_model.clone()];
        let mut candidates = Vec::new();
        if let Some(sug) = extract_suggested_model_from_404(&err_body) {
            candidates.push(sug);
        }
        candidates.push("gemini-3.5-flash".to_string());
        candidates.push(FALLBACK_GEMINI_MODEL.to_string());
        let mut last_code = 404u16;
        let mut last_body = err_body;
        let mut recovered = None;
        for cand in candidates {
            if tried.iter().any(|m| m.eq_ignore_ascii_case(&cand)) { continue; }
            tried.push(cand.clone());
            let mut next = post_model(&cand, &body)?;
            if enable_google_search && matches!(next.status().as_u16(), 400 | 422) {
                if let Some(obj) = body.as_object_mut() { obj.remove("tools"); }
                next = post_model(&cand, &body)?;
            }
            if next.status().is_success() {
                recovered = Some(next);
                break;
            }
            last_code = next.status().as_u16();
            last_body = next.text().unwrap_or_default();
            if last_code != 404 { break; }
        }
        if let Some(ok_resp) = recovered {
            resp = ok_resp;
        } else {
            return Err(SttError::EngineFailure(format!(
                "HTTP {last_code}: {}",
                extract_google_error_message(&last_body)
            )));
        }
    } else if !resp.status().is_success() {
        let code = resp.status().as_u16();
        let text = resp.text().unwrap_or_default();
        return Err(SttError::EngineFailure(format!(
            "HTTP {code}: {}",
            extract_google_error_message(&text)
        )));
    }

    let mut full = String::new();
    let mut seen_urls = HashSet::<String>::new();
    let mut sources = Vec::<(String, String)>::new();
    for line_res in BufReader::new(resp).lines() {
        if cancel.load(Ordering::Relaxed) {
            return Err(SttError::EngineFailure("Запрос остановлен пользователем".into()));
        }
        let Ok(line) = line_res else { break };
        let Some(data) = line.trim().strip_prefix("data:") else { continue };
        let payload = data.trim();
        if payload.is_empty() || payload == "[DONE]" { continue; }
        if let Ok(v) = serde_json::from_str::<Value>(payload) {
            if let Some(parts_arr) = v.pointer("/candidates/0/content/parts").and_then(|p| p.as_array()) {
                for part in parts_arr {
                    if let Some(delta) = part.get("text").and_then(|t| t.as_str()).filter(|s| !s.is_empty()) {
                        full.push_str(delta);
                        on_delta(delta);
                    }
                }
            }
            if enable_google_search {
                collect_grounding_sources(&v, &mut seen_urls, &mut sources);
            }
        }
    }
    if !sources.is_empty() && !full.trim().is_empty() {
        let mut footer = String::from("\n\n**Источники (Google Search):**\n");
        for (title, uri) in sources.into_iter().take(5) {
            let clean_title = title.replace(['[', ']'], "");
            footer.push_str(&format!("- [{clean_title}]({uri})\n"));
        }
        full.push_str(&footer);
        on_delta(&footer);
    }
    if full.trim().is_empty() {
        return Err(SttError::EngineFailure("Модель вернула пустой ответ".into()));
    }
    Ok(full)
}

fn collect_grounding_sources(
    v: &Value,
    seen_urls: &mut HashSet<String>,
    out: &mut Vec<(String, String)>,
) {
    let Some(chunks) = v
        .pointer("/candidates/0/groundingMetadata/groundingChunks")
        .and_then(|c| c.as_array())
    else {
        return;
    };
    for chunk in chunks {
        let Some(web) = chunk.get("web") else { continue };
        let Some(uri) = web.get("uri").and_then(|u| u.as_str()).filter(|s| s.starts_with("http")) else {
            continue;
        };
        if seen_urls.insert(uri.to_string()) {
            let title = web
                .get("title")
                .and_then(|t| t.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| uri.to_string());
            out.push((title, uri.to_string()));
        }
    }
}
