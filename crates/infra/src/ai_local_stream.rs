use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use reqwest::blocking::Client;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use crate::ai_panel::AiAttachmentInput;
use crate::ai_response_clean::strip_think_blocks;
use crate::ai_studio_media::compress_image_for_ai;
use crate::stt::SttError;

const LOCAL_STREAM_TIMEOUT_SECS: u64 = 180;

fn is_local_or_lan_url(url: &str) -> bool {
    let low = url.trim().to_ascii_lowercase();
    low.is_empty()
        || low.contains("127.0.0.1")
        || low.contains("localhost")
        || low.contains("://192.168.")
        || low.contains("://10.")
        || low.contains("://172.")
}

fn build_local_client(
    endpoint_url: &str,
    proxy_url: &str,
    timeout_secs: u64,
) -> Result<Client, SttError> {
    let mut b = Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(timeout_secs));
    let p = proxy_url.trim();
    if is_local_or_lan_url(endpoint_url) || p.is_empty() {
        b = b.no_proxy();
    } else {
        b = b.proxy(reqwest::Proxy::all(p).map_err(|e| SttError::InvalidProxy(e.to_string()))?);
    }
    b.build().map_err(|e| SttError::EngineFailure(e.to_string()))
}

fn ollama_root(endpoint_url: &str) -> String {
    let trimmed = endpoint_url.trim().trim_end_matches('/');
    let base = if trimmed.is_empty() {
        "http://127.0.0.1:11434"
    } else {
        trimmed
    };
    base.trim_end_matches("/v1").trim_end_matches('/').to_string()
}

fn is_ollama_url(endpoint_url: &str) -> bool {
    let low = endpoint_url.trim().to_ascii_lowercase();
    low.is_empty() || low.contains(":11434") || low.contains("ollama")
}

/// Streams a local LLM / Vision response via Ollama `/api/chat` (NDJSON) or
/// OpenAI-compatible `/v1/chat/completions` (SSE). Handles Qwen 3.5 / reasoning streams cleanly
/// and automatically retries once without thinking if reasoning exhausted visible output tokens.
#[allow(clippy::too_many_arguments)]
pub fn stream_local_llm_multimodal<F>(
    endpoint_url: &str,
    api_key: &str,
    proxy_url: &str,
    model_name: &str,
    system_prompt: &str,
    user_prompt: &str,
    attachments: &[AiAttachmentInput],
    force_json: bool,
    cancel: &Arc<AtomicBool>,
    mut on_delta: F,
) -> Result<String, SttError>
where
    F: FnMut(&str),
{
    let first = stream_local_once(
        endpoint_url,
        api_key,
        proxy_url,
        model_name,
        system_prompt,
        user_prompt,
        attachments,
        force_json,
        force_json,
        cancel,
        &mut on_delta,
    )?;

    if !strip_think_blocks(&first).trim().is_empty() || force_json || cancel.load(Ordering::Relaxed) {
        return Ok(first);
    }

    let retry = stream_local_once(
        endpoint_url,
        api_key,
        proxy_url,
        model_name,
        system_prompt,
        user_prompt,
        attachments,
        false,
        true,
        cancel,
        &mut on_delta,
    )?;
    if !strip_think_blocks(&retry).trim().is_empty() {
        return Ok(retry);
    }
    if !first.trim().is_empty() {
        let th_only = first.replace("<think>", "").replace("</think>", "").trim().to_string();
        if !th_only.is_empty() {
            return Ok(th_only);
        }
    }
    Err(SttError::EngineFailure(
        "Локальная модель вернула пустой ответ".into(),
    ))
}

#[allow(clippy::too_many_arguments)]
fn stream_local_once<F>(
    endpoint_url: &str,
    api_key: &str,
    proxy_url: &str,
    model_name: &str,
    system_prompt: &str,
    user_prompt: &str,
    attachments: &[AiAttachmentInput],
    force_json: bool,
    disable_thinking: bool,
    cancel: &Arc<AtomicBool>,
    on_delta: &mut F,
) -> Result<String, SttError>
where
    F: FnMut(&str),
{
    if cancel.load(Ordering::Relaxed) {
        return Err(SttError::EngineFailure("Запрос остановлен пользователем".into()));
    }
    let client = build_local_client(endpoint_url, proxy_url, LOCAL_STREAM_TIMEOUT_SECS)?;
    let model = if model_name.trim().is_empty() { "qwen2.5-vl:7b" } else { model_name.trim() };

    if is_ollama_url(endpoint_url) {
        return stream_ollama_chat(
            &client, endpoint_url, api_key, model, system_prompt, user_prompt,
            attachments, force_json, disable_thinking, cancel, on_delta,
        );
    }

    let base = endpoint_url.trim().trim_end_matches('/');
    let url = if base.ends_with("/chat/completions") {
        base.to_string()
    } else if base.ends_with("/v1") {
        format!("{base}/chat/completions")
    } else {
        format!("{base}/v1/chat/completions")
    };
    let img_parts: Vec<Value> = attachments
        .iter()
        .filter(|a| a.mime_type.to_ascii_lowercase().starts_with("image/"))
        .map(|a| {
            let (data, mime) = compress_image_for_ai(&a.bytes, &a.mime_type, 1600);
            json!({ "type": "image_url", "image_url": { "url": format!("data:{mime};base64,{}", STANDARD.encode(&data)) } })
        })
        .collect();
    let user_content = if img_parts.is_empty() {
        json!(user_prompt)
    } else {
        let mut parts = vec![json!({ "type": "text", "text": user_prompt })];
        parts.extend(img_parts);
        json!(parts)
    };
    let mut body = json!({
        "model": model,
        "stream": true,
        "temperature": 0.2,
        "max_tokens": 4096,
        "repeat_penalty": 1.12,
        "messages": [
            { "role": "system", "content": system_prompt },
            { "role": "user", "content": user_content }
        ]
    });
    if force_json {
        body["response_format"] = json!({ "type": "json_object" });
    }
    if disable_thinking {
        body["chat_template_kwargs"] = json!({ "enable_thinking": false });
    }
    let send_openai = |payload: &Value| {
        let mut r = client.post(&url).json(payload);
        if !api_key.trim().is_empty() { r = r.bearer_auth(api_key.trim()); }
        r.send().map_err(|e| SttError::EngineFailure(format!("Нет связи с локальным API: {e}")))
    };
    let mut resp = send_openai(&body)?;
    if matches!(resp.status().as_u16(), 400 | 422) {
        if let Some(obj) = body.as_object_mut() {
            obj.remove("response_format");
            obj.remove("chat_template_kwargs");
            obj.remove("repeat_penalty");
        }
        resp = send_openai(&body)?;
    }
    if !resp.status().is_success() {
        let code = resp.status().as_u16();
        let text = resp.text().unwrap_or_default();
        return Err(SttError::EngineFailure(format!(
            "Локальный API HTTP {code}: {}",
            text.chars().take(240).collect::<String>()
        )));
    }
    consume_openai_sse_stream(resp, cancel, on_delta)
}

#[allow(clippy::too_many_arguments)]
fn stream_ollama_chat<F>(
    client: &Client,
    endpoint_url: &str,
    api_key: &str,
    model: &str,
    system_prompt: &str,
    user_prompt: &str,
    attachments: &[AiAttachmentInput],
    force_json: bool,
    disable_thinking: bool,
    cancel: &Arc<AtomicBool>,
    on_delta: &mut F,
) -> Result<String, SttError>
where
    F: FnMut(&str),
{
    let url = format!("{}/api/chat", ollama_root(endpoint_url));
    let mut user_msg = json!({ "role": "user", "content": user_prompt });
    let imgs: Vec<String> = attachments
        .iter()
        .filter(|a| a.mime_type.to_ascii_lowercase().starts_with("image/"))
        .map(|a| STANDARD.encode(&compress_image_for_ai(&a.bytes, &a.mime_type, 1600).0))
        .collect();
    if !imgs.is_empty() { user_msg["images"] = json!(imgs); }
    let mut body = json!({
        "model": model,
        "stream": true,
        "messages": [ { "role": "system", "content": system_prompt }, user_msg ],
        "options": { "temperature": 0.2, "repeat_penalty": 1.12, "num_predict": 4096 }
    });
    if force_json { body["format"] = json!("json"); }
    if disable_thinking { body["think"] = json!(false); }
    let mut req = client.post(&url).json(&body);
    if !api_key.trim().is_empty() { req = req.bearer_auth(api_key.trim()); }
    let mut resp = req.send().map_err(|e| SttError::EngineFailure(format!("Нет связи с локальным сервером: {e}")))?;
    if disable_thinking && matches!(resp.status().as_u16(), 400 | 422) {
        if let Some(obj) = body.as_object_mut() { obj.remove("think"); }
        let mut req2 = client.post(&url).json(&body);
        if !api_key.trim().is_empty() { req2 = req2.bearer_auth(api_key.trim()); }
        resp = req2.send().map_err(|e| SttError::EngineFailure(format!("Нет связи с локальным сервером: {e}")))?;
    }
    if !resp.status().is_success() {
        let code = resp.status().as_u16();
        let text = resp.text().unwrap_or_default();
        return Err(SttError::EngineFailure(format!(
            "Локальный сервер HTTP {code}: {}",
            text.chars().take(240).collect::<String>()
        )));
    }
    let mut full = String::new();
    let mut in_thinking = false;
    for line_res in BufReader::new(resp).lines() {
        if cancel.load(Ordering::Relaxed) {
            return Err(SttError::EngineFailure("Запрос остановлен пользователем".into()));
        }
        let Ok(line) = line_res else { break };
        let trimmed = line.trim();
        if trimmed.is_empty() { continue; }
        if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
            if let Some(td) = v.pointer("/message/thinking").and_then(|c| c.as_str()).filter(|s| !s.is_empty()) {
                if !in_thinking { in_thinking = true; full.push_str("<think>"); on_delta("<think>"); }
                full.push_str(td);
                on_delta(td);
            }
            if let Some(delta) = v.pointer("/message/content").and_then(|c| c.as_str()).filter(|s| !s.is_empty()) {
                if in_thinking { in_thinking = false; full.push_str("</think>\n"); on_delta("</think>\n"); }
                full.push_str(delta);
                on_delta(delta);
            }
            if v.get("done").and_then(|d| d.as_bool()) == Some(true) { break; }
        }
    }
    if in_thinking { full.push_str("</think>"); on_delta("</think>"); }
    Ok(full)
}

fn consume_openai_sse_stream<F>(
    resp: reqwest::blocking::Response,
    cancel: &Arc<AtomicBool>,
    on_delta: &mut F,
) -> Result<String, SttError>
where
    F: FnMut(&str),
{
    let mut full = String::new();
    let mut in_thinking = false;
    for line_res in BufReader::new(resp).lines() {
        if cancel.load(Ordering::Relaxed) {
            return Err(SttError::EngineFailure("Запрос остановлен пользователем".into()));
        }
        let Ok(line) = line_res else { break };
        let Some(data) = line.trim().strip_prefix("data:") else { continue };
        let payload = data.trim();
        if payload.is_empty() || payload == "[DONE]" { continue; }
        if let Ok(v) = serde_json::from_str::<Value>(payload) {
            let delta_obj = v.pointer("/choices/0/delta");
            if let Some(td) = delta_obj
                .and_then(|d| d.get("reasoning_content").or_else(|| d.get("reasoning")))
                .and_then(|c| c.as_str())
                .filter(|s| !s.is_empty())
            {
                if !in_thinking { in_thinking = true; full.push_str("<think>"); on_delta("<think>"); }
                full.push_str(td);
                on_delta(td);
            }
            if let Some(delta) = delta_obj.and_then(|d| d.get("content")).and_then(|c| c.as_str()).filter(|s| !s.is_empty()) {
                if in_thinking { in_thinking = false; full.push_str("</think>\n"); on_delta("</think>\n"); }
                full.push_str(delta);
                on_delta(delta);
            }
        }
    }
    if in_thinking { full.push_str("</think>"); on_delta("</think>"); }
    Ok(full)
}
