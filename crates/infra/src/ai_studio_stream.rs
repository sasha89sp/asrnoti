use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use reqwest::blocking::Client;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use voicenote_core::{is_vision_capable_model, GeminiConfig};

use crate::ai_panel::AiAttachmentInput;
use crate::ai_studio_media::compress_image_for_ai;
use crate::gemini_client::{extract_google_error_message, extract_suggested_model_from_404};
use crate::stt::SttError;

const STREAM_TIMEOUT_SECS: u64 = 60;
const LOCAL_STREAM_TIMEOUT_SECS: u64 = 180;
const FALLBACK_GEMINI_MODEL: &str = "gemini-3.5-flash-lite";

fn is_local_or_lan_url(url: &str) -> bool {
    let low = url.trim().to_ascii_lowercase();
    low.is_empty() || low.contains("127.0.0.1") || low.contains("localhost")
        || low.contains("://192.168.") || low.contains("://10.") || low.contains("://172.")
}

fn build_client(proxy_url: &str, timeout_secs: u64) -> Result<Client, SttError> {
    let mut b = Client::builder().connect_timeout(Duration::from_secs(20)).timeout(Duration::from_secs(timeout_secs));
    let p = proxy_url.trim();
    if !p.is_empty() {
        b = b.proxy(reqwest::Proxy::all(p).map_err(|e| SttError::InvalidProxy(e.to_string()))?);
    }
    b.build().map_err(|e| SttError::EngineFailure(e.to_string()))
}

fn build_local_client(endpoint_url: &str, proxy_url: &str, timeout_secs: u64) -> Result<Client, SttError> {
    let mut b = Client::builder().connect_timeout(Duration::from_secs(10)).timeout(Duration::from_secs(timeout_secs));
    let p = proxy_url.trim();
    if is_local_or_lan_url(endpoint_url) || p.is_empty() {
        b = b.no_proxy();
    } else {
        b = b.proxy(reqwest::Proxy::all(p).map_err(|e| SttError::InvalidProxy(e.to_string()))?);
    }
    b.build().map_err(|e| SttError::EngineFailure(e.to_string()))
}

fn gemini_base(cfg: &GeminiConfig) -> &str {
    let c = cfg.custom_base_url.trim().trim_end_matches('/');
    if c.is_empty() { "https://generativelanguage.googleapis.com" } else { c }
}

fn ollama_root(endpoint_url: &str) -> String {
    let trimmed = endpoint_url.trim().trim_end_matches('/');
    let base = if trimmed.is_empty() { "http://127.0.0.1:11434" } else { trimmed };
    base.trim_end_matches("/v1").trim_end_matches('/').to_string()
}

fn is_ollama_url(endpoint_url: &str) -> bool {
    let low = endpoint_url.trim().to_ascii_lowercase();
    low.is_empty() || low.contains(":11434") || low.contains("ollama")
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

/// Streams a Gemini multimodal response via `streamGenerateContent?alt=sse` with
/// 60s timeout, automatic 404 model fallback, and instant `AtomicBool` cancellation.
#[allow(clippy::too_many_arguments)]
pub fn stream_gemini_multimodal<F>(
    api_key: &str,
    gemini_cfg: &GeminiConfig,
    model_override: &str,
    prompt_text: &str,
    attachments: &[AiAttachmentInput],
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
    let body = json!({
        "contents": [{ "role": "user", "parts": parts }],
        "generationConfig": { "temperature": 0.25 }
    });

    let base = gemini_base(gemini_cfg);
    let post_model = |mdl: &str| {
        let url = format!("{base}/v1beta/models/{mdl}:streamGenerateContent?alt=sse");
        client.post(&url).header("x-goog-api-key", key).json(&body).send()
            .map_err(|e| SttError::EngineFailure(format!("Нет связи с Gemini API: {e}")))
    };

    let mut tried = vec![primary_model.clone()];
    let mut resp = post_model(&primary_model)?;
    if resp.status().as_u16() == 404 {
        let err_body = resp.text().unwrap_or_default();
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
            let next = post_model(&cand)?;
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
            return Err(SttError::EngineFailure(format!("HTTP {last_code}: {}", extract_google_error_message(&last_body))));
        }
    } else if !resp.status().is_success() {
        let code = resp.status().as_u16();
        let text = resp.text().unwrap_or_default();
        return Err(SttError::EngineFailure(format!("HTTP {code}: {}", extract_google_error_message(&text))));
    }

    let mut full = String::new();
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
        }
    }
    if full.trim().is_empty() {
        return Err(SttError::EngineFailure("Модель вернула пустой ответ".into()));
    }
    Ok(full)
}

/// Streams a local LLM / Vision response via Ollama `/api/chat` (NDJSON) or
/// OpenAI-compatible `/v1/chat/completions` (SSE), supporting multimodal photos and optional strict JSON decoding.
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
    if cancel.load(Ordering::Relaxed) {
        return Err(SttError::EngineFailure("Запрос остановлен пользователем".into()));
    }
    let client = build_local_client(endpoint_url, proxy_url, LOCAL_STREAM_TIMEOUT_SECS)?;
    let model = if model_name.trim().is_empty() { "qwen2.5-vl:7b" } else { model_name.trim() };

    if is_ollama_url(endpoint_url) {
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
            "options": { "temperature": 0.2, "repeat_penalty": 1.15, "num_predict": 2048 }
        });
        if force_json {
            body["format"] = json!("json");
        }
        let mut req = client.post(&url).json(&body);
        if !api_key.trim().is_empty() { req = req.bearer_auth(api_key.trim()); }
        let resp = req.send().map_err(|e| SttError::EngineFailure(format!("Нет связи с локальным сервером: {e}")))?;
        if !resp.status().is_success() {
            let code = resp.status().as_u16();
            let text = resp.text().unwrap_or_default();
            return Err(SttError::EngineFailure(format!("Локальный сервер HTTP {code}: {}", text.chars().take(240).collect::<String>())));
        }
        let mut full = String::new();
        for line_res in BufReader::new(resp).lines() {
            if cancel.load(Ordering::Relaxed) {
                return Err(SttError::EngineFailure("Запрос остановлен пользователем".into()));
            }
            let Ok(line) = line_res else { break };
            let trimmed = line.trim();
            if trimmed.is_empty() { continue; }
            if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
                if let Some(delta) = v.pointer("/message/content").and_then(|c| c.as_str()).filter(|s| !s.is_empty()) {
                    full.push_str(delta);
                    on_delta(delta);
                }
                if v.get("done").and_then(|d| d.as_bool()) == Some(true) { break; }
            }
        }
        if full.trim().is_empty() {
            return Err(SttError::EngineFailure("Локальная модель вернула пустой ответ".into()));
        }
        return Ok(full);
    }

    // OpenAI-compatible `/v1/chat/completions` streaming (LM Studio / embedded llama-server)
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
        "max_tokens": 2048,
        "repeat_penalty": 1.15,
        "messages": [
            { "role": "system", "content": system_prompt },
            { "role": "user", "content": user_content }
        ]
    });
    if force_json {
        body["response_format"] = json!({ "type": "json_object" });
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
        return Err(SttError::EngineFailure(format!("Локальный API HTTP {code}: {}", text.chars().take(240).collect::<String>())));
    }
    let mut full = String::new();
    for line_res in BufReader::new(resp).lines() {
        if cancel.load(Ordering::Relaxed) {
            return Err(SttError::EngineFailure("Запрос остановлен пользователем".into()));
        }
        let Ok(line) = line_res else { break };
        let Some(data) = line.trim().strip_prefix("data:") else { continue };
        let payload = data.trim();
        if payload.is_empty() || payload == "[DONE]" { continue; }
        if let Ok(v) = serde_json::from_str::<Value>(payload) {
            if let Some(delta) = v.pointer("/choices/0/delta/content").and_then(|c| c.as_str()).filter(|s| !s.is_empty()) {
                full.push_str(delta);
                on_delta(delta);
            }
        }
    }
    if full.trim().is_empty() {
        return Err(SttError::EngineFailure("Локальная модель вернула пустой ответ".into()));
    }
    Ok(full)
}

#[derive(Debug, Clone)]
pub struct DiscoveredLocalModel {
    pub name: String,
    pub supports_vision: bool,
    pub size_mb: u64,
}

/// Auto-discovers installed local models via Ollama `/api/tags` with OpenAI `/v1/models` fallback.
pub fn discover_local_models(
    endpoint_url: &str,
    api_key: &str,
    proxy_url: &str,
) -> Result<Vec<DiscoveredLocalModel>, SttError> {
    let client = build_local_client(endpoint_url, proxy_url, 8)?;
    let root = ollama_root(endpoint_url);
    let tags_url = format!("{root}/api/tags");
    let mut req = client.get(&tags_url);
    if !api_key.trim().is_empty() {
        req = req.bearer_auth(api_key.trim());
    }
    if let Ok(resp) = req.send() {
        if resp.status().is_success() {
            if let Ok(v) = resp.json::<Value>() {
                if let Some(arr) = v.get("models").and_then(|m| m.as_array()) {
                    let out = arr
                        .iter()
                        .filter_map(|m| {
                            let name = m.get("name").and_then(|n| n.as_str())?.to_string();
                            let size = m.get("size").and_then(|s| s.as_u64()).unwrap_or(0);
                            let family_vision = m
                                .pointer("/details/families")
                                .and_then(|f| f.as_array())
                                .map(|fs| {
                                    fs.iter().any(|x| {
                                        let s = x.as_str().unwrap_or("").to_ascii_lowercase();
                                        s.contains("clip") || s.contains("vision") || s.contains("mllama") || s.contains("vl")
                                    })
                                })
                                .unwrap_or(false);
                            Some(DiscoveredLocalModel {
                                supports_vision: family_vision || is_vision_capable_model(&name),
                                name,
                                size_mb: size / (1024 * 1024),
                            })
                        })
                        .collect();
                    return Ok(out);
                }
            }
        }
    }

    // Fallback: OpenAI `/v1/models`
    let base = endpoint_url.trim().trim_end_matches('/');
    let models_url = if base.ends_with("/v1") {
        format!("{base}/models")
    } else {
        format!("{root}/v1/models")
    };
    let mut req2 = client.get(&models_url);
    if !api_key.trim().is_empty() {
        req2 = req2.bearer_auth(api_key.trim());
    }
    let resp2 = req2
        .send()
        .map_err(|e| SttError::EngineFailure(format!("Локальный сервер недоступен: {e}")))?;
    if !resp2.status().is_success() {
        return Err(SttError::EngineFailure(format!("Сервер недоступен (HTTP {})", resp2.status().as_u16())));
    }
    let v: Value = resp2
        .json()
        .map_err(|e| SttError::EngineFailure(format!("Некорректный JSON /v1/models: {e}")))?;
    let out = v
        .get("data")
        .and_then(|d| d.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|m| {
                    let name = m.get("id").and_then(|n| n.as_str())?.to_string();
                    Some(DiscoveredLocalModel {
                        supports_vision: is_vision_capable_model(&name),
                        name,
                        size_mb: 0,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(out)
}

/// Downloads an Ollama model with streaming progress callbacks (`POST /api/pull`).
pub fn pull_ollama_model<F>(
    endpoint_url: &str,
    model_name: &str,
    cancel: &Arc<AtomicBool>,
    mut on_progress: F,
) -> Result<(), SttError>
where
    F: FnMut(u8, String),
{
    let client = build_client("", 3600)?;
    let url = format!("{}/api/pull", ollama_root(endpoint_url));
    let resp = client
        .post(&url)
        .json(&json!({ "name": model_name, "stream": true }))
        .send()
        .map_err(|e| SttError::EngineFailure(format!("Нет связи с Ollama: {e}")))?;
    if !resp.status().is_success() {
        return Err(SttError::EngineFailure(format!(
            "Ollama pull HTTP {}",
            resp.status().as_u16()
        )));
    }
    let reader = BufReader::new(resp);
    for line_res in reader.lines() {
        if cancel.load(Ordering::Relaxed) {
            return Err(SttError::EngineFailure("Загрузка модели отменена".into()));
        }
        let Ok(line) = line_res else { break };
        if let Ok(v) = serde_json::from_str::<Value>(line.trim()) {
            if let Some(err) = v.get("error").and_then(|e| e.as_str()) {
                return Err(SttError::EngineFailure(err.to_string()));
            }
            let status = v.get("status").and_then(|s| s.as_str()).unwrap_or("Загрузка…");
            let total = v.get("total").and_then(|t| t.as_u64()).unwrap_or(0);
            let done = v.get("completed").and_then(|c| c.as_u64()).unwrap_or(0);
            let pct = if total > 0 {
                ((done.saturating_mul(100)) / total).min(100) as u8
            } else if status == "success" {
                100
            } else {
                0
            };
            on_progress(pct, status.to_string());
        }
    }
    Ok(())
}
