use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use voicenote_core::{GeminiConfig, LocalLlmProvider};

use crate::ai_local_stream::stream_local_llm_multimodal;
use crate::ai_panel::AiPanelRequest;
use crate::ai_response_clean::strip_think_blocks;
use crate::local_llm_client::resolve_llm_target;
use crate::stt::SttError;
use crate::web_tools::{execute_web_tool_call, fetch_webpage_text, parse_web_tool_call};

const MAX_WEB_STEPS: usize = 3;

/// Runs a local LLM request with bounded live Internet tool calls (`get_weather`, `web_search`, `fetch_url`)
/// and optional auto-fetch of explicit HTTP(S) URLs mentioned in the prompt.
pub fn run_local_llm_with_web_tools<F>(
    gemini_cfg: &GeminiConfig,
    req: &AiPanelRequest,
    system_prompt: &str,
    user_prompt: &str,
    cancel: &Arc<AtomicBool>,
    mut on_delta: F,
) -> Result<String, SttError>
where
    F: FnMut(&str),
{
    let (ep, key, proxy, model) = resolve_target_endpoint(gemini_cfg, req)?;
    let force_json = !req.ask_only;

    if !req.web_enabled {
        return stream_local_llm_multimodal(
            &ep, &key, &proxy, &model, system_prompt, user_prompt,
            &req.attachments, force_json, cancel, on_delta,
        );
    }

    let mut trace_prefix = String::new();
    let mut work_prompt = user_prompt.to_string();

    if let Some(direct_url) = extract_first_public_url(&req.user_prompt) {
        if let Ok(page_text) = fetch_webpage_text(&direct_url, &proxy) {
            let note = format!("<think>🌐 Открыта ссылка: {direct_url}</think>\n");
            trace_prefix.push_str(&note);
            on_delta(&note);
            work_prompt.push_str(&format!("\n\n[Содержимое указанной ссылки]:\n{page_text}\n"));
        }
    }

    for step in 0..MAX_WEB_STEPS {
        if cancel.load(Ordering::Relaxed) {
            return Err(SttError::EngineFailure("Запрос остановлен пользователем".into()));
        }
        let is_last_step = step + 1 >= MAX_WEB_STEPS;
        let step_raw = if is_last_step {
            stream_local_llm_multimodal(
                &ep, &key, &proxy, &model, system_prompt, &work_prompt,
                &req.attachments, force_json, cancel, |d| on_delta(d),
            )?
        } else {
            let mut buffered = String::new();
            let mut passthrough = false;
            let raw = stream_local_llm_multimodal(
                &ep, &key, &proxy, &model, system_prompt, &work_prompt,
                &req.attachments, force_json, cancel,
                |d| {
                    if passthrough {
                        on_delta(d);
                        return;
                    }
                    buffered.push_str(d);
                    let visible = strip_think_blocks(&buffered);
                    let trimmed = visible.trim_start();
                    let might_be_tool = trimmed.is_empty()
                        || trimmed.starts_with('{')
                        || trimmed.starts_with("```");
                    if !might_be_tool || trimmed.len() > 220 && !trimmed.contains("tool_call") && !trimmed.contains("\"tool\"") {
                        passthrough = true;
                        on_delta(&buffered);
                        buffered.clear();
                    }
                },
            )?;
            if let Some(call) = parse_web_tool_call(&raw) {
                let (label, result) = execute_web_tool_call(&call, &proxy);
                let step_note = format!("<think>🌐 {label}\n{}</think>\n", clip_chars(&result, 500));
                trace_prefix.push_str(&step_note);
                on_delta(&step_note);
                work_prompt.push_str(&format!(
                    "\n\n[Данные из интернета — {label}]:\n{result}\n\
                     Теперь дай точный ответ пользователю на основе этих реальных данных (не вызывай этот же инструмент повторно)."
                ));
                continue;
            }
            if !passthrough && !buffered.is_empty() {
                on_delta(&buffered);
            }
            raw
        };

        return Ok(if trace_prefix.is_empty() {
            step_raw
        } else {
            format!("{trace_prefix}{step_raw}")
        });
    }

    Err(SttError::EngineFailure("Превышен лимит сетевых шагов локальной модели".into()))
}

fn resolve_target_endpoint(
    gemini_cfg: &GeminiConfig,
    req: &AiPanelRequest,
) -> Result<(String, String, String, String), SttError> {
    if !cfg!(target_os = "android") && req.local_cfg.provider == LocalLlmProvider::EmbeddedLlamaServer {
        let (base_v1, model_name, _) = resolve_llm_target(&req.models_dir, &req.local_cfg)?;
        Ok((base_v1, String::new(), String::new(), model_name))
    } else {
        let ep = if req.local_endpoint_url.trim().is_empty() {
            req.local_cfg.endpoint_url.clone()
        } else {
            req.local_endpoint_url.clone()
        };
        let mdl = if req.local_model_name.trim().is_empty() {
            req.local_cfg.external_model_name.clone()
        } else {
            req.local_model_name.clone()
        };
        Ok((ep, req.local_api_key.clone(), gemini_cfg.proxy_url.clone(), mdl))
    }
}

fn extract_first_public_url(text: &str) -> Option<String> {
    for tok in text.split_whitespace() {
        let clean = tok.trim_matches(|c: char| matches!(c, '(' | ')' | '[' | ']' | '<' | '>' | ',' | '.' | ';'));
        if clean.starts_with("https://") || clean.starts_with("http://") {
            if crate::web_tools::validate_public_http_url(clean, false).is_ok() {
                return Some(clean.to_string());
            }
        }
    }
    None
}

fn clip_chars(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}
