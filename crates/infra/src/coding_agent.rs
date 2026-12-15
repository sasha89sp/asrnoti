use crate::ai_assistant::{is_schema_placeholder, strip_markdown_code_fences};
use crate::ai_local_stream::stream_local_llm_multimodal;
use crate::ai_panel::AiPanelRequest;
use crate::ai_studio_stream::stream_gemini_multimodal_with_search;
use crate::local_llm_client::resolve_llm_target;
use crate::stt::SttError;
use crate::workspace_fs::read_workspace_file_text;
use serde::Deserialize;
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use voicenote_core::{
    extract_thinking_segments, sanitize_rel_project_path, CodingAgentToolKind,
    CodingAgentToolRequest, CodingAiPlan, CodingFileAction, GeminiConfig, LocalLlmProvider,
    ProposedCodeFile, ProposedShellCommand, AiEngineKind,
};

#[derive(Debug, Clone, Default)]
pub struct CodingParsedResponse {
    pub plan: CodingAiPlan,
    pub thinking_summary: String,
    pub raw_response: String,
    pub json_parse_failed: bool,
}

pub fn coding_quick_action_prompt(action_id: &str) -> &'static str {
    match action_id {
        "plan_app" => "Спроектируй архитектуру программы с нуля и сразу создай полные рабочие файлы в проекте, плюс команды запуска.",
        "fix_errors" => "Проанализируй ошибки компиляции/запуска из контекста и логов, исправь проблемные файлы и предложи команду проверки.",
        "write_tests" => "Напиши качественные модульные/интеграционные тесты для ключевой логики проекта и команду их запуска.",
        "explain_repo" => "Изучи дерево проекта и открытые файлы: кратко и понятно объясни архитектуру, точки входа и как собрать/запустить.",
        "review_diff" => "Проведи код-ревью выбранных файлов: найди потенциальные баги, гонки, проблемы безопасности и предложи исправления.",
        "fix_ci" => "Разбери упавший GitHub Actions workflow из контекста и подготовь патчи для починки сборки.",
        _ => "Помоги разработать, доработать или отладить проект с учётом выбранных файлов и терминала.",
    }
}

pub fn build_coding_prompts(
    req: &AiPanelRequest,
    repo_tree_summary: &str,
    tool_transcript: &str,
    terminal_tail: &str,
    allow_command_exec: bool,
) -> (String, String) {
    let mut sys = String::from(
        "Ты встроенный старший инженер и ИИ-агент разработки внутри ИИ-Студии AsrQ.\n\
         Ты можешь создавать программы с нуля, дорабатывать код в локальной папке и репозиториях GitHub.\n",
    );
    if !req.style_prompt.trim().is_empty() {
        sys.push_str(&format!("Личные правила пользователя: {}\n", req.style_prompt.trim()));
    }
    if req.ask_only {
        sys.push_str(
            "Режим вопроса/обзора: ответь понятно обычным текстом/Markdown без JSON-изменений файлов. \
             Если нужны недостающие файлы проекта — кратко назови их пути и предложи включить режим правки.\n",
        );
    } else {
        sys.push_str(
            "Верни СТРОГО валидный JSON-объект без лишнего текста вокруг:\n\
             {\"reply\":\"<объяснение для пользователя>\",\
              \"thinking_summary\":\"<краткий план шагов>\",\
              \"commit_message\":\"<осмысленный git commit или пусто>\",\
              \"files\":[{\"path\":\"src/main.py\",\"action\":\"create|modify|delete\",\"summary\":\"<что изменено>\",\"content\":\"<ПОЛНОЕ содержимое файла>\"}],\
              \"commands\":[{\"command\":\"<команда запуска/сборки/теста>\",\"reason\":\"<зачем>\"}],\
              \"tool_requests\":[{\"tool\":\"read_files|list_files|run_command|fetch_actions_logs\",\"paths\":[\"src/lib.rs\"],\"command\":\"\",\"run_id\":null}]}\n\
             Правила:\n\
             1) Если для ответа не хватает файлов проекта — сначала верни \"tool_requests\" (и пустые \"files\"), чтобы прочитать нужные пути.\n\
             2) Для \"files\" используй относительные пути без ../ и без .git; в \"content\" давай ПОЛНЫЙ рабочий код файла, без заглушек \"...\" и без TODO.\n\
             3) При \"delete\" оставляй \"content\":\"\".\n",
        );
        if !allow_command_exec {
            sys.push_str("4) Автозапуск команд выключен: не используй tool=\"run_command\" в tool_requests (предлагай команды только в \"commands\").\n");
        }
        if req.force_strict_json {
            sys.push_str("КРИТИЧНО: предыдущий ответ не распознан как JSON. Верни ТОЛЬКО один JSON-объект { ... }!\n");
        }
    }

    let mut usr = String::new();
    if !repo_tree_summary.trim().is_empty() {
        usr.push_str(&format!("Дерево проекта:\n{}\n\n", repo_tree_summary.trim()));
    }
    if !req.multi_context_block.trim().is_empty() {
        usr.push_str(&format!("Файлы и контекст:\n{}\n\n", req.multi_context_block.trim()));
    }
    if !terminal_tail.trim().is_empty() {
        usr.push_str(&format!("Последний вывод терминала:\n{}\n\n", terminal_tail.trim()));
    }
    if !tool_transcript.trim().is_empty() {
        usr.push_str(&format!("Результаты шагов исследования:\n{}\n\n", tool_transcript.trim()));
    }
    if !req.conversation_history.is_empty() {
        usr.push_str("История диалога:\n");
        let start = req.conversation_history.len().saturating_sub(6);
        for (role, text) in &req.conversation_history[start..] {
            let clipped: String = text.chars().take(3000).collect();
            usr.push_str(&format!("{role}: {clipped}\n"));
        }
        usr.push('\n');
    }
    if let Some(act) = req.action_id.as_deref() {
        usr.push_str(&format!("Команда: {}\n", coding_quick_action_prompt(act)));
    }
    if !req.user_prompt.trim().is_empty() {
        usr.push_str(&format!("Запрос пользователя:\n{}\n", req.user_prompt.trim()));
    }
    (sys, usr)
}

pub fn run_coding_llm_turn<F>(
    api_key: &str,
    gemini_cfg: &GeminiConfig,
    req: &AiPanelRequest,
    system_prompt: &str,
    user_prompt: &str,
    cancel: &Arc<AtomicBool>,
    on_delta: F,
) -> Result<String, SttError>
where
    F: FnMut(&str),
{
    match req.engine {
        AiEngineKind::Flash => stream_gemini_multimodal_with_search(
            api_key,
            gemini_cfg,
            "",
            &format!("{system_prompt}\n\n{user_prompt}"),
            &req.attachments,
            req.web_enabled,
            cancel,
            on_delta,
        ),
        AiEngineKind::Pro => stream_gemini_multimodal_with_search(
            api_key,
            gemini_cfg,
            "gemini-3.5-pro",
            &format!("{system_prompt}\n\n{user_prompt}"),
            &req.attachments,
            req.web_enabled,
            cancel,
            on_delta,
        ),
        AiEngineKind::Local => {
            let force_json = !req.ask_only;
            if !cfg!(target_os = "android") && req.local_cfg.provider == LocalLlmProvider::EmbeddedLlamaServer {
                let (base_v1, model_name, _) = resolve_llm_target(&req.models_dir, &req.local_cfg)?;
                stream_local_llm_multimodal(
                    &base_v1, "", "", &model_name, system_prompt, user_prompt,
                    &req.attachments, force_json, cancel, on_delta,
                )
            } else {
                let ep = if req.local_endpoint_url.trim().is_empty() {
                    &req.local_cfg.endpoint_url
                } else {
                    &req.local_endpoint_url
                };
                let mdl = if req.local_model_name.trim().is_empty() {
                    &req.local_cfg.external_model_name
                } else {
                    &req.local_model_name
                };
                stream_local_llm_multimodal(
                    ep, &req.local_api_key, &gemini_cfg.proxy_url, mdl, system_prompt,
                    user_prompt, &req.attachments, force_json, cancel, on_delta,
                )
            }
        }
    }
}

#[derive(Debug, Deserialize)]
struct CodingPlanDto {
    #[serde(default)]
    reply: String,
    #[serde(default)]
    thinking_summary: String,
    #[serde(default)]
    commit_message: String,
    #[serde(default)]
    files: Vec<CodingFileDto>,
    #[serde(default)]
    commands: Vec<CodingCmdDto>,
    #[serde(default)]
    tool_requests: Vec<CodingToolDto>,
}

#[derive(Debug, Deserialize)]
struct CodingFileDto {
    #[serde(default)]
    path: String,
    #[serde(default)]
    action: String,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    content: String,
}

#[derive(Debug, Deserialize)]
struct CodingCmdDto {
    #[serde(default)]
    command: String,
    #[serde(default)]
    reason: String,
}

#[derive(Debug, Deserialize)]
struct CodingToolDto {
    #[serde(default)]
    tool: String,
    #[serde(default)]
    paths: Vec<String>,
    #[serde(default)]
    command: String,
    #[serde(default)]
    run_id: Option<u64>,
}

pub fn parse_coding_ai_response(
    raw: &str,
    workspace_root: Option<&Path>,
    remote_cache: &HashMap<String, String>,
) -> CodingParsedResponse {
    let (think_tags, answer_part) = extract_thinking_segments(raw);
    let cleaned = strip_markdown_code_fences(&answer_part);
    let json_slice = cleaned
        .find('{')
        .and_then(|s| cleaned.rfind('}').filter(|&e| e > s).map(|e| &cleaned[s..=e]));

    let mut plan = CodingAiPlan {
        reply: cleaned.trim().to_string(),
        ..Default::default()
    };
    let mut thinking_summary = think_tags;
    let mut parsed_ok = false;

    if let Some(slice) = json_slice {
        if let Ok(dto) = serde_json::from_str::<CodingPlanDto>(slice) {
            parsed_ok = true;
            if !dto.reply.trim().is_empty() && !is_schema_placeholder(&dto.reply) {
                plan.reply = dto.reply.trim().to_string();
            }
            if !dto.thinking_summary.trim().is_empty() && !is_schema_placeholder(&dto.thinking_summary) {
                if !thinking_summary.is_empty() {
                    thinking_summary.push_str("\n\n");
                }
                thinking_summary.push_str(dto.thinking_summary.trim());
            }
            if !dto.commit_message.trim().is_empty() && !is_schema_placeholder(&dto.commit_message) {
                plan.commit_message = dto.commit_message.trim().to_string();
            }
            for f in dto.files {
                let Ok(clean_path) = sanitize_rel_project_path(&f.path) else { continue };
                let existing = workspace_root
                    .and_then(|r| read_workspace_file_text(r, &clean_path).ok())
                    .or_else(|| remote_cache.get(&clean_path).cloned());
                let action = if f.action.trim().is_empty() {
                    if existing.is_some() { CodingFileAction::Modify } else { CodingFileAction::Create }
                } else {
                    CodingFileAction::from_key(&f.action)
                };
                plan.files.push(ProposedCodeFile {
                    path: clean_path,
                    action,
                    content: f.content,
                    summary: f.summary.trim().to_string(),
                    selected: true,
                    before_snippet: existing.unwrap_or_default(),
                });
            }
            for c in dto.commands {
                let cmd = c.command.trim();
                if !cmd.is_empty() && !is_schema_placeholder(cmd) {
                    plan.commands.push(ProposedShellCommand {
                        command: cmd.to_string(),
                        reason: c.reason.trim().to_string(),
                    });
                }
            }
            for tr in dto.tool_requests {
                let paths = tr
                    .paths
                    .into_iter()
                    .filter_map(|p| sanitize_rel_project_path(&p).ok())
                    .collect();
                plan.tool_requests.push(CodingAgentToolRequest {
                    tool: CodingAgentToolKind::from_key(&tr.tool),
                    paths,
                    command: tr.command.trim().to_string(),
                    run_id: tr.run_id,
                });
            }
        }
    }

    let has_data = !plan.files.is_empty() || !plan.commands.is_empty() || !plan.tool_requests.is_empty();
    CodingParsedResponse {
        plan,
        thinking_summary,
        raw_response: raw.to_string(),
        json_parse_failed: !parsed_ok && !has_data,
    }
}
