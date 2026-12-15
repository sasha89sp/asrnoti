use crate::ai_local_bridge::resolve_active_local_summary;
use crate::ai_panel_worker::persist_current_session;
use crate::ai_studio_context::assemble_multi_context_block;
use crate::coding_context::{
    apply_pending_code_plan_local, build_remote_rel_cache, build_repo_tree_summary,
    remote_cache_key,
};
use crate::controller::refresh;
use crate::presenter::project_to_ui;
use crate::state::AppState;
use chrono::Local;
use slint::{ComponentHandle, Weak};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use voicenote_core::{
    extract_thinking_segments, generate_joplin_id, is_safe_auto_command,
    summarize_coding_tool_call, AiChatRole, AiContextItemKind, AiEngineKind, AiStudioMessage,
    CodingAgentToolKind, CodingAgentToolRequest, CodingWorkspaceConfig,
};
use voicenote_infra::{
    build_coding_prompts, github_fetch_run_failure_summary, github_fetch_tree, github_read_file,
    parse_coding_ai_response, read_workspace_file_text, run_coding_llm_turn,
    run_sandboxed_command, scan_workspace_files, AiPanelRequest,
};
use voicenote_ui::{AiPanelState, MainWindow};

const MAX_AGENT_TOOL_STEPS: usize = 4;

struct CodingJobContext {
    api_key: String,
    gemini_cfg: voicenote_core::GeminiConfig,
    req: AiPanelRequest,
    coding_cfg: CodingWorkspaceConfig,
    github_token: String,
    repo_tree_summary: String,
    terminal_tail: String,
    remote_cache: HashMap<String, String>,
    cancel_flag: Arc<AtomicBool>,
}

/// Dispatches an iterative Coding Agent workflow inside AI Studio (reads missing files/CI logs,
/// optionally runs safe commands when allowed, and emits multi-file patches + commands).
pub fn dispatch_coding_agent_request(
    state: &Arc<Mutex<AppState>>,
    weak: &Weak<MainWindow>,
    resolved_prompt: String,
    resolved_action: Option<String>,
    force_structured: bool,
    force_strict_json: bool,
) {
    let job_opt: Option<CodingJobContext> = state.lock().ok().and_then(|mut s| {
        if s.ai_panel.busy {
            return None;
        }
        // Preload any uncached GitHub files present in context before assembling prompt
        let missing_gh: Vec<String> = s
            .ai_panel
            .context_items
            .iter()
            .filter(|c| c.kind == AiContextItemKind::GitHubFile)
            .map(|c| c.entity_id.clone())
            .collect();
        let (gh_repo, gh_br, gh_tok, proxy_url) = (
            s.config.ai_coding.github_repo.clone(),
            s.config.ai_coding.github_branch.clone(),
            s.github_token.clone(),
            s.config.gemini.proxy_url.clone(),
        );
        for rel in missing_gh {
            let ck = remote_cache_key(&gh_repo, &gh_br, &rel);
            if !s.coding.remote_cache.contains_key(&ck) {
                if let Ok(text) = github_read_file(&gh_repo, &gh_br, &rel, &gh_tok, &proxy_url) {
                    s.coding.remote_cache.insert(ck, text);
                }
            }
        }

        let (multi_ctx, few_shot, _, _, _) = assemble_multi_context_block(&s);
        let (local_model_id, local_short, _, _, _) = resolve_active_local_summary(&s);
        let is_local = s.ai_panel.engine == AiEngineKind::Local;
        let ask_only = !force_structured
            && !force_strict_json
            && resolved_action.is_none()
            && s.ai_panel.agent_mode == "chat";

        let cancel_flag = Arc::new(AtomicBool::new(false));
        s.ai_panel.cancel_flag = cancel_flag.clone();
        s.ai_panel.busy = true;
        s.ai_panel.streaming_text.clear();
        s.ai_panel.error_text.clear();
        s.ai_panel.json_fallback_visible = false;
        s.ai_panel.last_prompt = resolved_prompt.clone();
        s.ai_panel.last_action_id = resolved_action.clone();
        s.ai_panel.last_force_structured = force_structured || !ask_only;
        s.ai_panel.status_text = if is_local {
            format!("Код-агент ({local_short}) анализирует проект…")
        } else {
            format!("Код-агент ({}) работает…", s.ai_panel.engine.as_key())
        };

        let display_user = if !resolved_prompt.is_empty() {
            resolved_prompt.clone()
        } else if let Some(act) = &resolved_action {
            format!("Команда кода: {act}")
        } else {
            "Запрос к коду".into()
        };
        s.ai_panel.messages.push(AiStudioMessage {
            id: generate_joplin_id(),
            role: AiChatRole::User,
            text: display_user,
            time_label: Local::now().format("%H:%M").to_string(),
            has_preview_badge: false,
            raw_json: String::new(),
            thinking: String::new(),
            thinking_secs: 0,
            tool_summary: String::new(),
            tool_status: String::new(),
        });
        if let Some(ui) = weak.upgrade() {
            ui.global::<AiPanelState>().set_prompt_input("".into());
        }

        let history: Vec<(String, String)> = s
            .ai_panel
            .messages
            .iter()
            .rev()
            .skip(1)
            .take(8)
            .rev()
            .filter(|m| m.role != AiChatRole::System)
            .map(|m| (if m.role == AiChatRole::User { "user" } else { "assistant" }.into(), m.text.clone()))
            .collect();
        let local_ep = if !s.config.local_llm.endpoint_url.trim().is_empty() {
            s.config.local_llm.endpoint_url.clone()
        } else {
            s.ai_panel.prefs.local_endpoint_url.clone()
        };
        let req = AiPanelRequest {
            mode: s.ai_panel.context_mode,
            engine: s.ai_panel.engine,
            target_kind: s.ai_panel.active_target,
            table_scope: s.ai_panel.table_scope,
            ask_only,
            force_strict_json,
            user_prompt: resolved_prompt,
            action_id: resolved_action,
            style_prompt: s.ai_panel.prefs.style_prompt.clone(),
            multi_context_block: multi_ctx,
            conversation_history: history,
            few_shot_examples: few_shot,
            active_profile: None,
            default_notebook: String::new(),
            attachments: s.ai_panel.attachments.clone(),
            local_endpoint_url: local_ep,
            local_model_name: local_model_id,
            local_api_key: s.local_llm_api_key.clone(),
            models_dir: s.platform.paths().models_dir.clone(),
            local_cfg: s.config.local_llm.clone(),
            web_enabled: s.ai_panel.prefs.web_enabled,
        };

        Some(CodingJobContext {
            api_key: s.gemini_api_key.clone(),
            gemini_cfg: s.config.gemini.clone(),
            req,
            coding_cfg: s.config.ai_coding.clone(),
            github_token: s.github_token.clone(),
            repo_tree_summary: build_repo_tree_summary(&s),
            terminal_tail: s.coding.terminal_output.chars().rev().take(2500).collect::<String>().chars().rev().collect(),
            remote_cache: build_remote_rel_cache(&s),
            cancel_flag,
        })
    });
    refresh(state, weak);

    let Some(mut job) = job_opt else { return };
    let (st_bg, w_bg) = (state.clone(), weak.clone());
    std::thread::spawn(move || {
        let t0 = Instant::now();
        let ws_root = (!job.coding_cfg.workspace_path.trim().is_empty())
            .then(|| PathBuf::from(job.coding_cfg.workspace_path.trim()));
        let mut tool_transcript = String::new();
        let mut agent_trace = Vec::<String>::new();
        let mut final_res = None;
        let mut last_err = None;

        for step in 0..MAX_AGENT_TOOL_STEPS {
            if job.cancel_flag.load(Ordering::Relaxed) {
                return;
            }
            let (sys, usr) = build_coding_prompts(
                &job.req,
                &job.repo_tree_summary,
                &tool_transcript,
                &job.terminal_tail,
                job.coding_cfg.allow_command_exec,
            );
            let mut acc = String::new();
            let mut last_push = Instant::now();
            let w_stream = w_bg.clone();
            let cancel_s = job.cancel_flag.clone();
            let turn = run_coding_llm_turn(
                &job.api_key,
                &job.gemini_cfg,
                &job.req,
                &sys,
                &usr,
                &job.cancel_flag,
                |delta| {
                    if cancel_s.load(Ordering::Relaxed) {
                        return;
                    }
                    acc.push_str(delta);
                    if last_push.elapsed().as_millis() >= 65 {
                        last_push = Instant::now();
                        let (th, vis) = extract_thinking_segments(&acc);
                        let txt = if vis.is_empty() && !th.is_empty() { "Изучает код…".into() } else { vis };
                        let w_ui = w_stream.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = w_ui.upgrade() {
                                ui.global::<AiPanelState>().set_streaming_text(txt.into());
                            }
                        });
                    }
                },
            );
            match turn {
                Ok(raw) => {
                    let parsed = parse_coding_ai_response(&raw, ws_root.as_deref(), &job.remote_cache);
                    let want_tools = !job.req.ask_only
                        && parsed.plan.files.is_empty()
                        && !parsed.plan.tool_requests.is_empty()
                        && step + 1 < MAX_AGENT_TOOL_STEPS;
                    if want_tools {
                        let out = execute_coding_tool_requests(
                            &parsed.plan.tool_requests,
                            ws_root.as_deref(),
                            &job.coding_cfg,
                            &job.github_token,
                            &job.gemini_cfg.proxy_url,
                            &mut job.remote_cache,
                            &job.cancel_flag,
                        );
                        agent_trace.push(format!("Шаг {}:\n{}", step + 1, parsed.thinking_summary));
                        tool_transcript.push_str(&out);
                        continue;
                    }
                    final_res = Some(parsed);
                    break;
                }
                Err(e) => {
                    last_err = Some(e.to_string());
                    break;
                }
            }
        }

        let elapsed_ms = t0.elapsed().as_millis() as u64;
        let _ = slint::invoke_from_event_loop(move || {
            if job.cancel_flag.load(Ordering::SeqCst) {
                return;
            }
            let Ok(mut s) = st_bg.lock() else { return };
            s.ai_panel.busy = false;
            s.ai_panel.streaming_text.clear();

            if let Some(err) = last_err {
                let msg = format!("Ошибка Код-агента: {err}");
                s.ai_panel.error_text = msg.clone();
                s.ai_panel.status_text.clear();
                s.record_error(msg);
            } else if let Some(parsed) = final_res {
                let mut thinking = agent_trace.join("\n\n");
                if !parsed.thinking_summary.is_empty() {
                    if !thinking.is_empty() { thinking.push_str("\n\n"); }
                    thinking.push_str(&parsed.thinking_summary);
                }
                let thinking_secs = if thinking.is_empty() { 0 } else { ((elapsed_ms + 500) / 1000).clamp(1, 999) as u16 };
                let has_code = !job.req.ask_only
                    && (!parsed.plan.files.is_empty() || !parsed.plan.commands.is_empty());
                let tool_summary = if has_code {
                    summarize_coding_tool_call(parsed.plan.files.len(), parsed.plan.commands.len(), 0)
                } else {
                    String::new()
                };
                let reply_txt = if !parsed.plan.reply.trim().is_empty() {
                    parsed.plan.reply.clone()
                } else if has_code {
                    format!("Подготовлено файлов: {}, команд: {}.", parsed.plan.files.len(), parsed.plan.commands.len())
                } else {
                    "Ответ получен.".into()
                };
                let asst_id = generate_joplin_id();
                s.ai_panel.messages.push(AiStudioMessage {
                    id: asst_id.clone(),
                    role: AiChatRole::Assistant,
                    text: reply_txt,
                    time_label: Local::now().format("%H:%M").to_string(),
                    has_preview_badge: has_code,
                    raw_json: parsed.raw_response.clone(),
                    thinking,
                    thinking_secs,
                    tool_summary,
                    tool_status: if has_code { "pending".into() } else { String::new() },
                });

                if has_code {
                    s.ai_panel.active_preview_msg_id = asst_id;
                    s.coding.pending_plan = Some(parsed.plan);
                    s.coding.selected_preview_idx = 0;
                    s.coding.preview_diff_tab = "after".into();
                    s.ai_panel.right_pane_mode = "preview".into();
                    if s.platform.is_mobile() { s.ai_panel.mobile_tab = "preview".into(); }
                    if s.ai_panel.agent_mode == "auto" && !s.config.ai_coding.workspace_path.trim().is_empty() {
                        let _ = apply_pending_code_plan_local(&mut s);
                    } else {
                        s.ai_panel.status_text = "Правки кода готовы в правом предпросмотре.".into();
                    }
                } else if parsed.json_parse_failed && !job.req.ask_only {
                    s.ai_panel.json_fallback_visible = true;
                    s.ai_panel.status_text = "Модель ответила текстом без JSON-правок кода.".into();
                } else {
                    s.ai_panel.status_text = "Ответ Код-агента получен.".into();
                }
                persist_current_session(&mut s);
            }
            if let Some(ui) = w_bg.upgrade() {
                project_to_ui(&s, &ui);
            }
        });
    });
}

fn execute_coding_tool_requests(
    reqs: &[CodingAgentToolRequest],
    ws_root: Option<&Path>,
    cfg: &CodingWorkspaceConfig,
    token: &str,
    proxy_url: &str,
    remote_cache: &mut HashMap<String, String>,
    cancel: &Arc<AtomicBool>,
) -> String {
    let mut out = String::new();
    for tr in reqs.iter().take(4) {
        match tr.tool {
            CodingAgentToolKind::ListFiles => {
                if let Some(root) = ws_root {
                    if let Ok(entries) = scan_workspace_files(root, 200) {
                        out.push_str("\n[list_files локально]:\n");
                        for e in entries.iter().take(100) {
                            out.push_str(&format!("- {}\n", e.rel_path));
                        }
                    }
                } else if !cfg.github_repo.trim().is_empty() {
                    if let Ok(entries) = github_fetch_tree(&cfg.github_repo, &cfg.github_branch, token, proxy_url) {
                        out.push_str("\n[list_files GitHub]:\n");
                        for e in entries.iter().take(100) {
                            out.push_str(&format!("- {}\n", e.path));
                        }
                    }
                }
            }
            CodingAgentToolKind::ReadFiles => {
                for rel in tr.paths.iter().take(5) {
                    if let Some(root) = ws_root {
                        if let Ok(txt) = read_workspace_file_text(root, rel) {
                            out.push_str(&format!("\n[read_file `{rel}`]:\n```\n{txt}\n```\n"));
                            continue;
                        }
                    }
                    if !cfg.github_repo.trim().is_empty() {
                        if let Ok(txt) = github_read_file(&cfg.github_repo, &cfg.github_branch, rel, token, proxy_url) {
                            remote_cache.insert(rel.clone(), txt.clone());
                            out.push_str(&format!("\n[github read_file `{rel}`]:\n```\n{txt}\n```\n"));
                        }
                    }
                }
            }
            CodingAgentToolKind::RunCommand => {
                if cfg.allow_command_exec && is_safe_auto_command(&tr.command) {
                    if let Some(root) = ws_root {
                        match run_sandboxed_command(root, &tr.command, cancel, 35) {
                            Ok(res) => out.push_str(&format!(
                                "\n[run_command `{}` exit={:?}]:\n{}\n",
                                tr.command, res.exit_code, res.combined_output
                            )),
                            Err(e) => out.push_str(&format!("\n[run_command error]: {e}\n")),
                        }
                    }
                } else {
                    out.push_str(&format!("\n[run_command `{}` пропущена: требуется ручной запуск пользователем]\n", tr.command));
                }
            }
            CodingAgentToolKind::FetchActionsLogs => {
                if let Some(rid) = tr.run_id {
                    if let Ok(sum) = github_fetch_run_failure_summary(&cfg.github_repo, rid, token, proxy_url) {
                        out.push_str(&format!("\n[actions_logs #{rid}]:\n{sum}\n"));
                    }
                }
            }
        }
    }
    out
}
