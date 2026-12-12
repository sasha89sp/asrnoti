use crate::state::AppState;
use voicenote_core::{AiChatRole, AiTargetKind};
use voicenote_infra::parse_universal_ai_response;

/// Returns 1-based `(current_index, total_count)` among previewable assistant messages in the current chat.
pub fn compute_preview_history_pos(s: &AppState) -> (i32, i32) {
    let preview_ids: Vec<&str> = s
        .ai_panel
        .messages
        .iter()
        .filter(|m| m.role == AiChatRole::Assistant && m.has_preview_badge && !m.raw_json.trim().is_empty())
        .map(|m| m.id.as_str())
        .collect();
    let total = preview_ids.len() as i32;
    if total == 0 {
        return (0, 0);
    }
    let idx = preview_ids
        .iter()
        .position(|&id| id == s.ai_panel.active_preview_msg_id.as_str())
        .map(|p| p as i32 + 1)
        .unwrap_or(total);
    (idx, total)
}

/// Restores the right-pane structured preview for a specific assistant message by ID.
pub fn select_preview_by_message_id(s: &mut AppState, msg_id: &str) -> bool {
    let Some(msg) = s
        .ai_panel
        .messages
        .iter()
        .find(|m| m.id == msg_id && !m.raw_json.trim().is_empty())
        .cloned()
    else {
        return false;
    };

    let inferred_target = infer_target_from_raw_json(&msg.raw_json, s.ai_panel.active_target, !s.tables.active_sheet_id.is_empty());
    let active_sheet = s
        .store
        .list_sheets(Some(&s.tables.active_workbook_id))
        .into_iter()
        .find(|sh| sh.id == s.tables.active_sheet_id);

    let parsed = parse_universal_ai_response(
        s.ai_panel.context_mode,
        inferred_target,
        &msg.raw_json,
        "Задачи",
        active_sheet.as_ref(),
    );
    s.ai_panel.active_target = inferred_target;
    s.ai_panel.active_preview_msg_id = msg.id;
    s.ai_panel.json_fallback_visible = parsed.json_parse_failed;
    s.ai_panel.preview = Some(parsed);
    s.ai_panel.right_pane_mode = "preview".into();
    if s.platform.is_mobile() {
        s.ai_panel.mobile_tab = "preview".into();
    }
    s.ai_panel.status_text = format!("Открыт предпросмотр ответа ({})", msg.time_label);
    true
}

/// Navigates backward (`delta < 0`) or forward (`delta > 0`) across previewable messages in the chat.
pub fn step_preview_history(s: &mut AppState, delta: i32) -> bool {
    let preview_ids: Vec<String> = s
        .ai_panel
        .messages
        .iter()
        .filter(|m| m.role == AiChatRole::Assistant && m.has_preview_badge && !m.raw_json.trim().is_empty())
        .map(|m| m.id.clone())
        .collect();
    if preview_ids.is_empty() {
        return false;
    }
    let cur = preview_ids
        .iter()
        .position(|id| id == &s.ai_panel.active_preview_msg_id)
        .unwrap_or(preview_ids.len() - 1) as i32;
    let next = (cur + delta).clamp(0, preview_ids.len() as i32 - 1) as usize;
    select_preview_by_message_id(s, &preview_ids[next])
}

/// Restores the latest previewable message in the active session (used after loading a saved session).
pub fn restore_latest_session_preview(s: &mut AppState) {
    let last_id = s
        .ai_panel
        .messages
        .iter()
        .rev()
        .find(|m| m.role == AiChatRole::Assistant && m.has_preview_badge && !m.raw_json.trim().is_empty())
        .map(|m| m.id.clone());
    if let Some(id) = last_id {
        let _ = select_preview_by_message_id(s, &id);
    } else {
        s.ai_panel.active_preview_msg_id.clear();
        s.ai_panel.preview = None;
    }
}

fn infer_target_from_raw_json(raw: &str, current: AiTargetKind, has_active_sheet: bool) -> AiTargetKind {
    if raw.contains("\"tasks\"") && (raw.contains("\"tasks\":[") || raw.contains("\"tasks\": [")) {
        return AiTargetKind::Tasks;
    }
    if (raw.contains("\"rows\"") || raw.contains("\"edits\"") || raw.contains("\"formula\""))
        && !raw.contains("\"note_markdown\"")
    {
        return if matches!(current, AiTargetKind::ActiveSheet | AiTargetKind::NewSheet) {
            current
        } else if has_active_sheet {
            AiTargetKind::ActiveSheet
        } else {
            AiTargetKind::NewSheet
        };
    }
    if raw.contains("\"note_markdown\"")
        && matches!(current, AiTargetKind::Tasks | AiTargetKind::ActiveSheet | AiTargetKind::NewSheet)
    {
        return AiTargetKind::NewNote;
    }
    current
}
