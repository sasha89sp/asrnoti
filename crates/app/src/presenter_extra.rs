use crate::state::AppState;
use chrono::{Local, TimeZone};
use slint::{ModelRc, VecModel};
use std::rc::Rc;
use voicenote_core::{format_retention_label, IntegritySummary, Language};
use voicenote_ui::{
    ActionHistoryItem, AiChatItem, DictationHistoryItem, DraftTaskUiItem, MainWindow,
};

/// Projects integrity verification status, global action history, and AI assistant state into Slint UI.
pub fn project_integrity_history_and_ai(state: &AppState, ui: &MainWindow) {
    let en = state.config.language == Language::En;

    // 1. Integrity metrics (Status bar + Settings → WebDAV comparison block)
    let loc = &state.local_integrity;
    let rem = state.remote_integrity.as_ref();
    let status_tone: i32 = match rem {
        Some(r) if loc.matches_manifest(r) => 1, // green ✓ match
        Some(_) => 2,                            // amber ⚠ mismatch
        None => 0,                               // neutral (not yet synced/checked)
    };
    let icon_prefix = match status_tone {
        1 => "✓ ",
        2 => "⚠ ",
        _ => "",
    };
    let status_compact = if en {
        format!("{} notes · {} ch · {icon_prefix}{}", loc.notes_count, loc.total_chars, loc.formatted_hash())
    } else {
        format!("{} зам. · {} симв. · {icon_prefix}{}", loc.notes_count, loc.total_chars, loc.formatted_hash())
    };
    ui.set_integrity_status_text(status_compact.into());
    ui.set_integrity_status_tone(status_tone);
    ui.set_integrity_local_summary(format_integrity_detail(loc, en).into());
    ui.set_integrity_remote_summary(
        rem.map(|r| format_integrity_detail(r, en))
            .unwrap_or_else(|| {
                if en {
                    "Not synced yet (click «Verify & Sync»)".into()
                } else {
                    "Ещё не проверялось (нажмите «Проверить и досинхронизировать»)".into()
                }
            })
            .into(),
    );
    ui.set_integrity_local_hash(loc.formatted_hash().into());
    ui.set_integrity_remote_hash(
        rem.map(|r| r.formatted_hash())
            .unwrap_or_else(|| "#------".into())
            .into(),
    );

    // 2. Global multi-step Action History (Undo / Redo + popup list)
    ui.set_can_undo_action(state.action_history.can_undo());
    ui.set_can_redo_action(state.action_history.can_redo());
    ui.set_action_undo_count(state.action_history.undo_count() as i32);
    ui.set_undo_action_tooltip(
        state
            .action_history
            .undo_label()
            .map(|l| {
                if en {
                    format!("Undo event (Ctrl+Alt+Z): {l}")
                } else {
                    format!("Откат события (Ctrl+Alt+Z): {l}")
                }
            })
            .unwrap_or_else(|| {
                if en {
                    "Undo event (Ctrl+Alt+Z)".into()
                } else {
                    "Откат события (Ctrl+Alt+Z)".into()
                }
            })
            .into(),
    );
    ui.set_redo_action_tooltip(
        state
            .action_history
            .redo_label()
            .map(|l| {
                if en {
                    format!("Redo event: {l}")
                } else {
                    format!("Повтор события: {l}")
                }
            })
            .unwrap_or_else(|| {
                if en {
                    "Redo event".into()
                } else {
                    "Повтор события".into()
                }
            })
            .into(),
    );

    let history_items: Vec<ActionHistoryItem> = state
        .action_history
        .entries_newest_first()
        .into_iter()
        .take(25)
        .map(|rec| {
            let dt = Local
                .timestamp_millis_opt(rec.timestamp_ms)
                .single()
                .unwrap_or_else(Local::now);
            ActionHistoryItem {
                id: rec.id as i32,
                label: rec.label.clone().into(),
                time_label: dt.format("%H:%M:%S").to_string().into(),
            }
        })
        .collect();
    ui.set_action_history_items(ModelRc::from(Rc::new(VecModel::from(history_items))));

    // 3. AI Assistant & Batch Task Preview
    ui.set_ai_busy(state.ai_assistant.busy);
    ui.set_ai_error_text(state.ai_assistant.error_text.clone().into());
    ui.set_ai_include_current_note(state.ai_assistant.include_current_note);

    let chat_items: Vec<AiChatItem> = state
        .ai_assistant
        .messages
        .iter()
        .map(|m| AiChatItem {
            is_user: m.role == "user",
            text: m.text.clone().into(),
        })
        .collect();
    ui.set_ai_chat_messages(ModelRc::from(Rc::new(VecModel::from(chat_items))));

    let selected_count = state
        .ai_assistant
        .draft_tasks
        .iter()
        .filter(|t| t.selected)
        .count();
    ui.set_ai_draft_selected_count(selected_count as i32);

    let draft_items: Vec<DraftTaskUiItem> = state
        .ai_assistant
        .draft_tasks
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let prio_str = match t.priority {
                1 => "!",
                2 => "!!",
                3 => "!!!",
                _ => "",
            };
            let rec_str = match t.recurrence.as_str() {
                "daily" => if en { "daily" } else { "ежедн." },
                "weekly" => if en { "weekly" } else { "еженед." },
                "monthly" => if en { "monthly" } else { "ежемес." },
                "yearly" => if en { "yearly" } else { "ежегод." },
                _ => "",
            };
            let meta = [
                t.due_label.as_str(),
                t.notebook_name.as_str(),
                rec_str,
                prio_str,
            ]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
            DraftTaskUiItem {
                index: i as i32,
                selected: t.selected,
                title: t.title.clone().into(),
                meta_label: meta.into(),
                tags_label: t
                    .tags
                    .iter()
                    .map(|tg| format!("#{tg}"))
                    .collect::<Vec<_>>()
                    .join(" ")
                    .into(),
            }
        })
        .collect();
    ui.set_ai_draft_tasks(ModelRc::from(Rc::new(VecModel::from(draft_items))));

    // 4. Isolated Clipboard Dictation History & Settings
    ui.set_dictation_count(state.dictation_history.len() as i32);
    ui.set_hotkey_dictate_clip(state.config.windows.hotkeys.dictate_clipboard.clone().into());
    ui.set_hotkey_clip_push_to_talk(state.config.windows.hotkeys.dictate_clipboard_push_to_talk);
    ui.set_clipboard_dictation_auto_paste(state.config.windows.clipboard_dictation_auto_paste);
    ui.set_clipboard_history_retention_days(
        state.config.windows.clipboard_history_retention_days as i32,
    );
    ui.set_dictation_hotkey_label(state.config.windows.hotkeys.dictate_clipboard.clone().into());
    ui.set_dictation_retention_label(
        format_retention_label(state.config.windows.clipboard_history_retention_days, en).into(),
    );
    let dict_items: Vec<DictationHistoryItem> = state
        .dictation_history
        .iter()
        .map(|entry| {
            let dt = Local
                .timestamp_millis_opt(entry.created_at_ms)
                .single()
                .unwrap_or_else(Local::now);
            let dur = if entry.duration_secs > 0 {
                format!("{:02}:{:02}", entry.duration_secs / 60, entry.duration_secs % 60)
            } else {
                String::new()
            };
            let meta = [entry.engine_label.as_str(), dur.as_str()]
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" · ");
            DictationHistoryItem {
                id: entry.id.clone().into(),
                text: entry.text.clone().into(),
                time_label: dt.format("%d.%m.%Y %H:%M").to_string().into(),
                meta_label: meta.into(),
                auto_pasted: entry.auto_pasted,
            }
        })
        .collect();
    ui.set_dictation_items(ModelRc::from(Rc::new(VecModel::from(dict_items))));
}

fn format_integrity_detail(s: &IntegritySummary, en: bool) -> String {
    if en {
        if s.workbooks_count > 0 {
            format!(
                "{} notes ({} tasks) · {} notebooks · {} tables ({} sheets, {} cells) · {} attachments · {} chars",
                s.notes_count, s.todos_count, s.notebooks_count, s.workbooks_count, s.sheets_count, s.table_cells_count, s.attachments_count, s.total_chars
            )
        } else {
            format!(
                "{} notes ({} tasks) · {} notebooks · {} attachments · {} chars",
                s.notes_count, s.todos_count, s.notebooks_count, s.attachments_count, s.total_chars
            )
        }
    } else if s.workbooks_count > 0 {
        format!(
            "{} зам. ({} задач) · {} блокн. · {} табл. ({} лист., {} яч.) · {} влож. · {} симв.",
            s.notes_count, s.todos_count, s.notebooks_count, s.workbooks_count, s.sheets_count, s.table_cells_count, s.attachments_count, s.total_chars
        )
    } else {
        format!(
            "{} зам. ({} задач) · {} блокн. · {} влож. · {} симв.",
            s.notes_count, s.todos_count, s.notebooks_count, s.attachments_count, s.total_chars
        )
    }
}
