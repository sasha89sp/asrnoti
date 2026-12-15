use crate::ai_panel_worker::persist_current_session;
use crate::ai_preview_history::select_preview_by_message_id;
use crate::ai_studio_apply::apply_ai_studio_preview;
use crate::controller::refresh;
use crate::state::AppState;
use slint::ComponentHandle;
use std::sync::{Arc, Mutex};
use voicenote_core::ScopeFilter;
use voicenote_platform::copy_text_to_clipboard;
use voicenote_ui::{AiPanelState, MainWindow};

/// Binds agent-mode UI callbacks: Chat/Ask/Auto switcher, Desktop right-drawer dock toggle,
/// collapsible ThinkingBlock toggle, per-block code copy, and inline ToolCallCard execute/cancel.
pub fn bind_ai_agent_callbacks(ui: &MainWindow, state: &Arc<Mutex<AppState>>) {
    let g = ui.global::<AiPanelState>();
    let weak = ui.as_weak();

    let (st, w) = (state.clone(), weak.clone());
    g.on_set_agent_mode(move |mode| {
        if let Ok(mut s) = st.lock() {
            let norm = match mode.as_str() {
                "chat" => "chat",
                "auto" => "auto",
                _ => "ask",
            };
            s.ai_panel.agent_mode = norm.into();
            s.ai_panel.prefs.agent_mode = norm.into();
            let prefs = s.ai_panel.prefs.clone();
            let _ = s.store.save_ai_studio_prefs(&prefs);
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_set_dock_mode(move |mode| {
        if let Ok(mut s) = st.lock() {
            let norm = if mode.as_str() == "full" || s.platform.is_mobile() {
                "full"
            } else {
                "dock"
            };
            s.ai_panel.dock_mode = norm.into();
            s.ai_panel.prefs.dock_mode = norm.into();
            let prefs = s.ai_panel.prefs.clone();
            let _ = s.store.save_ai_studio_prefs(&prefs);
            if norm == "full" {
                if s.active_scope != ScopeFilter::AiStudio {
                    s.ai_panel.previous_scope = s.active_scope;
                }
                s.active_folder = None;
                s.active_scope = ScopeFilter::AiStudio;
                s.ai_panel.open = true;
            } else {
                if s.active_scope == ScopeFilter::AiStudio {
                    let prev = s.ai_panel.previous_scope;
                    s.active_scope = if prev == ScopeFilter::AiStudio {
                        ScopeFilter::All
                    } else {
                        prev
                    };
                }
                s.ai_panel.open = true;
            }
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_toggle_thinking(move |msg_id| {
        if let Ok(mut s) = st.lock() {
            let key = msg_id.to_string();
            if !s.ai_panel.expanded_thinking_ids.remove(&key) {
                s.ai_panel.expanded_thinking_ids.insert(key);
            }
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_copy_code_block(move |code_text| {
        if let Ok(mut s) = st.lock() {
            let _ = copy_text_to_clipboard(code_text.as_str());
            s.set_toast("Блок кода скопирован", None);
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_execute_message_tool(move |msg_id| {
        if let Ok(mut s) = st.lock() {
            let id = msg_id.to_string();
            if s.ai_panel.active_preview_msg_id != id
                || (s.ai_panel.preview.is_none() && s.coding.pending_plan.is_none())
            {
                let _ = select_preview_by_message_id(&mut s, &id);
            }
            apply_ai_studio_preview(&mut s);
            if s.ai_panel.active_target != voicenote_core::AiTargetKind::CodingWorkspace && s.ai_panel.preview.is_none() {
                if let Some(m) = s.ai_panel.messages.iter_mut().find(|x| x.id == id) {
                    m.tool_status = "applied".into();
                }
                persist_current_session(&mut s);
            } else if s.ai_panel.active_target == voicenote_core::AiTargetKind::CodingWorkspace {
                persist_current_session(&mut s);
            }
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_cancel_message_tool(move |msg_id| {
        if let Ok(mut s) = st.lock() {
            let id = msg_id.to_string();
            if let Some(m) = s.ai_panel.messages.iter_mut().find(|x| x.id == id) {
                m.tool_status = "cancelled".into();
            }
            if s.ai_panel.active_preview_msg_id == id {
                s.ai_panel.preview = None;
                s.coding.pending_plan = None;
                s.ai_panel.active_preview_msg_id.clear();
                s.ai_panel.rev_conflict_text.clear();
                s.ai_panel.json_fallback_visible = false;
                s.ai_panel.right_pane_mode = "overview".into();
            }
            persist_current_session(&mut s);
            s.set_toast("Предложенное действие отменено", None);
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_toggle_web_search(move || {
        if let Ok(mut s) = st.lock() {
            s.ai_panel.prefs.web_enabled = !s.ai_panel.prefs.web_enabled;
            let on = s.ai_panel.prefs.web_enabled;
            let prefs = s.ai_panel.prefs.clone();
            let _ = s.store.save_ai_studio_prefs(&prefs);
            s.set_toast(
                if on {
                    "Доступ ИИ к интернету включён"
                } else {
                    "Доступ ИИ к интернету отключён (офлайн)"
                },
                None,
            );
        }
        refresh(&st, &w);
    });
}
