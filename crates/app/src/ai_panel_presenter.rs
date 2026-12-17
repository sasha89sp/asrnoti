use crate::ai_local_bridge::{resolve_active_local_summary, short_gguf_label};
use crate::ai_studio_context::{
    assemble_multi_context_block, build_overview_items, build_picker_items, compute_target_options,
};
use crate::state::AppState;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::collections::HashSet;
use std::rc::Rc;
use voicenote_core::{
    default_offline_vision_catalog, estimate_context_tokens, format_token_count_short,
    is_local_context_overflow, token_badge_tone, AiChatRole, AiContextItemKind, AiEngineKind,
    AiTargetKind, LocalLlmProvider, PreviewBlockKind,
};
use voicenote_infra::{
    find_llama_server_binary, list_local_llm_models, local_llm_server_running_info,
    parse_preview_blocks_comrak, AiPanelContextMode, AiTableScope,
};
use voicenote_ui::{
    AiActionChipUiItem, AiChatBlockUiItem, AiChatMsgUiItem, AiContextChipUiItem, AiCustomCmdUiItem,
    AiLocalModelUiItem, AiPanelState, AiPreviewRowUiItem, AiProfileUiItem, AiQueuedReceiptUiItem,
    AiSessionUiItem, DraftTaskUiItem, MainWindow,
};

/// Projects the full 2-column AI Studio state into `AiPanelState` global in Slint.
pub fn project_ai_panel_to_ui(state: &AppState, ui: &MainWindow) {
    let g = ui.global::<AiPanelState>();
    let ap = &state.ai_panel;
    g.set_open(ap.open);
    g.set_notes_selection_mode(ap.notes_selection_mode);
    g.set_context_mode(
        match ap.context_mode {
            AiPanelContextMode::Notes => "notes",
            AiPanelContextMode::Tasks => "tasks",
            AiPanelContextMode::Tables => "tables",
            AiPanelContextMode::Free => "free",
            AiPanelContextMode::Coding => "coding",
        }
        .into(),
    );
    g.set_context_title(
        match ap.context_mode {
            AiPanelContextMode::Notes => "Заметки",
            AiPanelContextMode::Tasks => "Задачи",
            AiPanelContextMode::Tables => "Таблицы",
            AiPanelContextMode::Free => "Свободный чат",
            AiPanelContextMode::Coding => "Код и GitHub",
        }
        .into(),
    );
    g.set_engine(ap.engine.as_key().into());
    g.set_table_scope(
        match ap.table_scope {
            AiTableScope::Selection => "selection",
            AiTableScope::HeaderPlus20 => "header20",
            AiTableScope::FullSheet => "full",
        }
        .into(),
    );
    g.set_split_ratio(ap.split_ratio);
    g.set_mobile_tab(ap.mobile_tab.clone().into());
    g.set_right_pane_mode(ap.right_pane_mode.clone().into());
    g.set_note_preview_mode(ap.note_preview_mode.clone().into());
    g.set_agent_mode(ap.agent_mode.clone().into());
    g.set_dock_mode(ap.dock_mode.clone().into());
    g.set_web_enabled(ap.prefs.web_enabled);

    let is_local = ap.engine == AiEngineKind::Local;
    let (local_id, local_label, local_vision, max_ctx, is_local_ready) =
        resolve_active_local_summary(state);
    let engine_tone = if is_local {
        if is_local_ready { 0 } else if !ap.local_server_checked { 1 } else { 2 }
    } else if !state.gemini_api_key.trim().is_empty() {
        0
    } else {
        2
    };
    let privacy_tone = if is_local {
        if is_local_ready { 2 } else if !ap.local_server_checked { 3 } else { 4 }
    } else if !state.gemini_api_key.trim().is_empty() {
        0
    } else {
        4
    };
    g.set_engine_status_tone(engine_tone);
    g.set_active_local_model_label(local_label.clone().into());
    g.set_active_local_vision(local_vision);
    g.set_privacy_is_local(is_local);
    g.set_privacy_tone(privacy_tone);
    g.set_privacy_route_label(
        if is_local {
            if ap.prefs.web_enabled {
                format!("Локально + Сеть: {local_label}")
            } else {
                format!("Локально: {local_label}")
            }
        } else if ap.engine == AiEngineKind::Pro {
            "Облако: Gemini Pro".into()
        } else {
            "Облако: Gemini Flash".into()
        }
        .into(),
    );

    let (_, _, total_chars, img_count, pdf_count) = assemble_multi_context_block(state);
    let tokens = estimate_context_tokens(total_chars, img_count, pdf_count);
    let tok_tone = match token_badge_tone(tokens, is_local, max_ctx) {
        "red" => 2,
        "amber" => 1,
        _ => 0,
    };
    g.set_token_badge_text(format_token_count_short(tokens).into());
    g.set_token_badge_tone(tok_tone);

    let vision_warn = is_local && ap.has_visual_attachments() && !local_vision;
    g.set_vision_warning_visible(vision_warn);
    if vision_warn {
        g.set_vision_warning_text(
            format!("Модель «{local_label}» текстовая и не видит фото/PDF. Выберите Vision-модель или Gemini Flash.").into(),
        );
        let (fid, flbl) = ap
            .first_installed_vision_model(&state.config.local_llm, &state.platform.paths().models_dir)
            .unwrap_or_default();
        g.set_vision_fallback_model_id(fid.into());
        g.set_vision_fallback_model_label(flbl.into());
    }

    let overflow = is_local_context_overflow(tokens, is_local, max_ctx);
    g.set_local_overflow_visible(overflow);
    if overflow {
        g.set_local_overflow_text(
            format!("Превышен контекст локальной модели (~{tokens} > {max_ctx} ток.). Сократите охват или переключитесь на Gemini Flash.").into(),
        );
    }
    let _ = local_id;

    g.set_busy(ap.busy);
    g.set_voice_recording(ap.voice_recording);
    if !ap.busy {
        g.set_streaming_text(SharedString::new());
    }
    g.set_status_text(ap.status_text.clone().into());
    g.set_error_text(ap.error_text.clone().into());
    g.set_json_fallback_visible(ap.json_fallback_visible);
    g.set_rev_conflict_text(ap.rev_conflict_text.clone().into());
    g.set_restored_links_count(ap.restored_links_count as i32);
    g.set_active_profile_id(ap.active_profile_id.clone().into());
    g.set_has_table_context(ap.context_items.iter().any(|c| {
        matches!(c.kind, AiContextItemKind::Workbook | AiContextItemKind::Sheet | AiContextItemKind::SheetRange)
    }));

    let ctx_chips: Vec<AiContextChipUiItem> = ap
        .context_items
        .iter()
        .map(|c| AiContextChipUiItem {
            id: c.id.clone().into(),
            kind: match c.kind {
                AiContextItemKind::Workbook => "table",
                AiContextItemKind::Sheet => "sheet",
                AiContextItemKind::SheetRange => "range",
                AiContextItemKind::Note => "note",
                AiContextItemKind::NoteFragment => "fragment",
                AiContextItemKind::Task => "task",
                AiContextItemKind::Attachment => "attachment",
                AiContextItemKind::ProjectFile => "project_file",
                AiContextItemKind::GitHubFile => "github_file",
                AiContextItemKind::GitHubLog => "github_log",
            }
            .into(),
            label: c.label.clone().into(),
        })
        .collect();
    g.set_context_chips(ModelRc::from(Rc::new(VecModel::from(ctx_chips))));

    let msgs: Vec<AiChatMsgUiItem> = ap
        .messages
        .iter()
        .map(|m| {
            let blocks_vec: Vec<AiChatBlockUiItem> = if m.role == AiChatRole::Assistant {
                parse_preview_blocks_comrak(&m.text)
                    .into_iter()
                    .take(60)
                    .map(|b| {
                        let kind = match b.kind {
                            PreviewBlockKind::H1 => "h1",
                            PreviewBlockKind::H2 => "h2",
                            PreviewBlockKind::H3
                            | PreviewBlockKind::H4
                            | PreviewBlockKind::H5
                            | PreviewBlockKind::H6 => "h3",
                            PreviewBlockKind::Quote | PreviewBlockKind::Callout => "quote",
                            PreviewBlockKind::BulletItem | PreviewBlockKind::OrderedItem => "bullet",
                            PreviewBlockKind::TodoItem => if b.checked { "todo_done" } else { "todo" },
                            PreviewBlockKind::HorizontalRule => "hr",
                            PreviewBlockKind::CodeBlock => "code",
                            PreviewBlockKind::TableHeader => "table_header",
                            PreviewBlockKind::TableRow => "table_row",
                            PreviewBlockKind::Paragraph | PreviewBlockKind::InternalLink => "p",
                        };
                        AiChatBlockUiItem { kind: kind.into(), text: b.text.into() }
                    })
                    .collect()
            } else {
                Vec::new()
            };
            AiChatMsgUiItem {
                id: m.id.clone().into(),
                role: match m.role {
                    AiChatRole::User => "user",
                    AiChatRole::Assistant => "assistant",
                    AiChatRole::System => "system",
                }
                .into(),
                text: m.text.clone().into(),
                time_label: m.time_label.clone().into(),
                has_preview_badge: m.has_preview_badge,
                thinking_text: m.thinking.clone().into(),
                thinking_secs: i32::from(m.thinking_secs),
                thinking_expanded: ap.expanded_thinking_ids.contains(&m.id),
                tool_summary: m.tool_summary.clone().into(),
                tool_status: m.tool_status.clone().into(),
                blocks: ModelRc::from(Rc::new(VecModel::from(blocks_vec))),
            }
        })
        .collect();
    g.set_chat_messages(ModelRc::from(Rc::new(VecModel::from(msgs))));
    g.set_overview_items(ModelRc::from(Rc::new(VecModel::from(build_overview_items(state)))));

    let chips: Vec<AiActionChipUiItem> = ap
        .actions_for_mode()
        .into_iter()
        .map(|(id, label, is_custom)| AiActionChipUiItem { id: id.into(), label: label.into(), is_custom })
        .collect();
    g.set_action_chips(ModelRc::from(Rc::new(VecModel::from(chips))));

    let profiles: Vec<AiProfileUiItem> = state
        .store
        .list_ai_profiles()
        .into_iter()
        .map(|p| AiProfileUiItem { is_active: p.id == ap.active_profile_id, id: p.id.into(), name: p.name.into() })
        .collect();
    g.set_profiles(ModelRc::from(Rc::new(VecModel::from(profiles))));

    let att_names: Vec<SharedString> = ap.attachments.iter().map(|a| a.file_name.clone().into()).collect();
    g.set_attached_files(ModelRc::from(Rc::new(VecModel::from(att_names))));

    let q_items: Vec<AiQueuedReceiptUiItem> = ap
        .offline_queue
        .iter()
        .map(|q| AiQueuedReceiptUiItem {
            id: q.id.clone().into(),
            file_name: q.file_name.clone().into(),
            status_label: if q.status == "waiting_network" { "E2EE ждёт сети" } else { "Ошибка" }.into(),
        })
        .collect();
    g.set_offline_queue(ModelRc::from(Rc::new(VecModel::from(q_items))));

    let target_opts = compute_target_options(state);
    let active_target_label = target_opts
        .iter()
        .find(|o| o.is_active)
        .map(|o| o.label.clone())
        .unwrap_or_else(|| "+ Новая заметка".into());
    g.set_active_target_id(ap.active_target.as_key().into());
    g.set_active_target_label(active_target_label);
    g.set_target_options(ModelRc::from(Rc::new(VecModel::from(target_opts))));

    project_preview_and_modals(state, &g);
}

fn project_preview_and_modals(state: &AppState, g: &AiPanelState<'_>) {
    let ap = &state.ai_panel;
    let before_txt = if matches!(
        ap.active_target,
        AiTargetKind::ActiveNoteReplace | AiTargetKind::ActiveNoteFragment | AiTargetKind::ActiveNoteAppend
    ) {
        ap.preview_note_before.as_str()
    } else {
        ""
    };
    g.set_preview_note_before(before_txt.into());
    let (hist_idx, hist_total) = crate::ai_preview_history::compute_preview_history_pos(state);
    g.set_preview_history_index(hist_idx);
    g.set_preview_history_total(hist_total);
    g.set_active_preview_msg_id(ap.active_preview_msg_id.clone().into());
    if let Some(prev) = &ap.preview {
        let has_structured = prev.note_markdown.is_some()
            || !prev.table_rows.is_empty()
            || !prev.draft_tasks.is_empty()
            || prev.table_formula.is_some();
        g.set_has_preview(has_structured);
        g.set_preview_reply(prev.reply.clone().into());
        g.set_preview_note_md(prev.note_markdown.clone().unwrap_or_default().into());
        g.set_preview_formula(prev.table_formula.clone().unwrap_or_default().into());
        g.set_raw_response(prev.raw_response.clone().into());

        let rows: Vec<AiPreviewRowUiItem> = prev
            .table_rows
            .iter()
            .map(|r| AiPreviewRowUiItem {
                cells_text: r.cells.join(" | ").into(),
                row_status: r.row_status.clone().into(),
                is_duplicate: r.is_duplicate_warning,
                duplicate_reason: r.duplicate_reason.clone().into(),
            })
            .collect();
        let tasks: Vec<DraftTaskUiItem> = prev
            .draft_tasks
            .iter()
            .enumerate()
            .map(|(i, t)| DraftTaskUiItem {
                index: i as i32,
                selected: t.selected,
                title: t.title.clone().into(),
                meta_label: t.due_label.clone().into(),
                tags_label: t.tags.iter().map(|tg| format!("#{tg}")).collect::<Vec<_>>().join(" ").into(),
            })
            .collect();
        let sel_tasks = prev.draft_tasks.iter().filter(|t| t.selected).count();
        let badge_cnt = rows.len() + sel_tasks + usize::from(prev.note_markdown.is_some()) + usize::from(prev.table_formula.is_some());
        g.set_preview_badge_count(badge_cnt as i32);
        g.set_preview_tasks_selected_count(sel_tasks as i32);
        g.set_preview_tasks(ModelRc::from(Rc::new(VecModel::from(tasks))));
        g.set_preview_rows(ModelRc::from(Rc::new(VecModel::from(rows))));
    } else {
        g.set_has_preview(false);
        g.set_preview_badge_count(0);
        g.set_preview_reply(SharedString::new());
        g.set_preview_note_md(SharedString::new());
        g.set_preview_formula(SharedString::new());
        g.set_preview_tasks_selected_count(0);
        g.set_preview_tasks(ModelRc::from(Rc::new(VecModel::from(Vec::new()))));
        g.set_preview_rows(ModelRc::from(Rc::new(VecModel::from(Vec::new()))));
    }

    g.set_picker_tab(ap.picker_tab.clone().into());
    if g.get_picker_open() {
        g.set_picker_items(ModelRc::from(Rc::new(VecModel::from(build_picker_items(state)))));
    }
    let sess_ui: Vec<AiSessionUiItem> = ap
        .sessions
        .iter()
        .map(|se| AiSessionUiItem {
            id: se.id.clone().into(),
            title: se.title.clone().into(),
            meta: format!("{} · сообщ.: {}", se.engine_key, se.messages.len()).into(),
            is_active: se.id == ap.session_id,
        })
        .collect();
    g.set_sessions(ModelRc::from(Rc::new(VecModel::from(sess_ui))));

    let is_embedded = !cfg!(target_os = "android")
        && state.config.local_llm.provider == LocalLlmProvider::EmbeddedLlamaServer;
    g.set_local_provider(if is_embedded { "embedded" } else { "external" }.into());
    g.set_local_status_tone(ap.local_status_tone);
    g.set_local_status_text(ap.local_status_text.clone().into());
    let models_dir = &state.platform.paths().models_dir;
    let running = local_llm_server_running_info();
    g.set_local_server_installed(find_llama_server_binary(models_dir).is_some());
    g.set_local_server_running(running.is_some());
    g.set_local_server_info(
        running
            .map(|(port, name)| format!(":{port} · {name}"))
            .unwrap_or_default()
            .into(),
    );
    g.set_local_server_downloading(state.local_llm_ui.runtime_downloading);
    g.set_local_server_progress(i32::from(state.local_llm_ui.runtime_progress));

    g.set_local_models(ModelRc::from(Rc::new(VecModel::from(build_local_models_ui(state)))));
    let cmds_ui: Vec<AiCustomCmdUiItem> = ap
        .custom_commands
        .iter()
        .map(|c| AiCustomCmdUiItem { id: c.id.clone().into(), label: c.label.clone().into(), prompt: c.prompt.clone().into() })
        .collect();
    g.set_custom_commands(ModelRc::from(Rc::new(VecModel::from(cmds_ui))));
}

fn build_local_models_ui(state: &AppState) -> Vec<AiLocalModelUiItem> {
    let ap = &state.ai_panel;
    let cfg = &state.config.local_llm;
    if !cfg!(target_os = "android") && cfg.provider == LocalLlmProvider::EmbeddedLlamaServer {
        let disk = list_local_llm_models(&state.platform.paths().models_dir, &cfg.custom_gguf_path);
        let selected_installed = disk.iter().any(|m| m.installed && m.id == cfg.active_model_id);
        let fallback_id = if selected_installed {
            None
        } else {
            disk.iter().find(|m| m.installed).map(|m| m.id.clone())
        };
        return disk
            .into_iter()
            .map(|m| {
                let is_active = m.installed
                    && if selected_installed {
                        m.id == cfg.active_model_id
                    } else {
                        fallback_id.as_deref() == Some(m.id.as_str())
                    };
                let dl = state.local_llm_ui.download_progress.get(&m.id);
                let size_label = if m.installed && m.installed_bytes > 0 {
                    let mb = m.installed_bytes as f64 / (1024.0 * 1024.0);
                    if mb >= 1024.0 { format!("{:.1} ГБ", mb / 1024.0) } else { format!("{:.0} МБ", mb) }
                } else if m.size_mb >= 1000 {
                    format!("~{:.1} ГБ", f64::from(m.size_mb) / 1024.0)
                } else {
                    format!("~{} МБ", m.size_mb)
                };
                let note = if m.installed {
                    if !m.mmproj_url.is_empty() {
                        "GGUF + mmproj готовы (поддержка фото/PDF и текста)".into()
                    } else {
                        "GGUF установлена в UserData/models/llm/".into()
                    }
                } else if m.supports_vision {
                    format!("{} · Фото/чеки/PDF + текст (HuggingFace)", m.recommended_badge)
                } else {
                    format!("{} · Быстрая текстовая GGUF (HuggingFace)", m.recommended_badge)
                };
                AiLocalModelUiItem {
                    is_active,
                    badge: if m.supports_vision { "Фото+Текст" } else { "Текст" }.into(),
                    id: m.id.into(),
                    display_name: short_gguf_label(&m.display_name).into(),
                    size_label: size_label.into(),
                    note: note.into(),
                    supports_vision: m.supports_vision,
                    installed: m.installed,
                    is_downloading: dl.is_some(),
                    progress_pct: dl.map(|(p, _)| i32::from(*p)).unwrap_or(0),
                }
            })
            .collect();
    }

    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for entry in default_offline_vision_catalog() {
        let installed = ap.discovered_local_models.iter().any(|d| d.name.eq_ignore_ascii_case(&entry.id));
        let is_dl = ap.pulling_model_id.as_deref() == Some(entry.id.as_str());
        seen.insert(entry.id.to_ascii_lowercase());
        out.push(AiLocalModelUiItem {
            is_active: ap.prefs.local_model_name.eq_ignore_ascii_case(&entry.id),
            badge: if entry.supports_vision { "Фото+Текст" } else { "Текст" }.into(),
            id: entry.id.into(),
            display_name: entry.display_name.into(),
            size_label: entry.size_label.into(),
            note: entry.note.into(),
            supports_vision: entry.supports_vision,
            installed,
            is_downloading: is_dl,
            progress_pct: if is_dl { i32::from(ap.pull_progress_pct) } else { 0 },
        });
    }
    for disc in &ap.discovered_local_models {
        if seen.contains(&disc.name.to_ascii_lowercase()) { continue; }
        out.push(AiLocalModelUiItem {
            is_active: ap.prefs.local_model_name.eq_ignore_ascii_case(&disc.name),
            badge: if disc.supports_vision { "Фото+Текст" } else { "Текст" }.into(),
            id: disc.name.clone().into(),
            display_name: disc.name.clone().into(),
            size_label: if disc.size_mb > 0 { format!("{:.1} ГБ", disc.size_mb as f64 / 1024.0) } else { String::new() }.into(),
            note: "Установлена на внешнем сервере".into(),
            supports_vision: disc.supports_vision,
            installed: true,
            is_downloading: false,
            progress_pct: 0,
        });
    }
    out
}
