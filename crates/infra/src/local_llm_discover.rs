use reqwest::blocking::Client;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use voicenote_core::is_vision_capable_model;

use crate::stt::SttError;

#[derive(Debug, Clone)]
pub struct DiscoveredLocalModel {
    pub name: String,
    pub supports_vision: bool,
    pub size_mb: u64,
}

fn is_local_or_lan_url(url: &str) -> bool {
    let low = url.trim().to_ascii_lowercase();
    low.is_empty()
        || low.contains("127.0.0.1")
        || low.contains("localhost")
        || low.contains("://192.168.")
        || low.contains("://10.")
        || low.contains("://172.")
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
                                        s.contains("clip")
                                            || s.contains("vision")
                                            || s.contains("mllama")
                                            || s.contains("vl")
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
        return Err(SttError::EngineFailure(format!(
            "Сервер недоступен (HTTP {})",
            resp2.status().as_u16()
        )));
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
    let client = Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(3600))
        .build()
        .map_err(|e| SttError::EngineFailure(e.to_string()))?;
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
            let status = v
                .get("status")
                .and_then(|s| s.as_str())
                .unwrap_or("Загрузка…");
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
