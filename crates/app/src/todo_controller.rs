use crate::controller::refresh;
use crate::state::AppState;
use crate::todo_scheduler::{complete_task_by_id, format_due_badge, sync_note_alarm_to_os};
use chrono::{Days, Local, NaiveTime, TimeZone, Utc};
use slint::ComponentHandle;
use std::sync::{Arc, Mutex};
use voicenote_core::Language;
use voicenote_infra::save_json_atomic;
use voicenote_ui::MainWindow;

pub fn bind_todo_callbacks(ui: &MainWindow, state: &Arc<Mutex<AppState>>) {
    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_set_todo_due_preset(move |preset| {
        if let Ok(mut s) = st.lock() {
            if let Some(mut note) = s.selected_note() {
                let now_local = Local::now();
                let new_due = match preset.as_str() {
                    "today_evening" => {
                        let t = NaiveTime::from_hms_opt(18, 0, 0).unwrap();
                        let dt = now_local.date_naive().and_time(t);
                        let mut ts = Local
                            .from_local_datetime(&dt)
                            .earliest()
                            .map(|d| d.timestamp_millis())
                            .unwrap_or_else(|| Utc::now().timestamp_millis() + 3_600_000);
                        if ts <= Utc::now().timestamp_millis() {
                            ts = Utc::now().timestamp_millis() + 2 * 3_600_000;
                        }
                        Some(ts)
                    }
                    "tomorrow_morning" => {
                        let tomorrow = now_local
                            .date_naive()
                            .checked_add_days(Days::new(1))
                            .unwrap_or(now_local.date_naive());
                        let t = NaiveTime::from_hms_opt(9, 0, 0).unwrap();
                        Local
                            .from_local_datetime(&tomorrow.and_time(t))
                            .earliest()
                            .map(|d| d.timestamp_millis())
                    }
                    "plus_1h" => Some(Utc::now().timestamp_millis() + 3_600_000),
                    _ => None,
                };
                note.is_todo = true;
                note.todo_due = new_due;
                note.touch();
                s.reminded_task_ids.remove(&note.id);
                sync_note_alarm_to_os(&note);
                let en = s.config.language == Language::En;
                let (lbl, _) = format_due_badge(new_due, Utc::now().timestamp_millis(), en);
                let _ = s.store.upsert_note(note);
                s.mark_note_mutated();
                let toast = if lbl.is_empty() {
                    if en { "Due date cleared".into() } else { "Срок снят".into() }
                } else if en {
                    format!("Due: {lbl}")
                } else {
                    format!("Срок: {lbl}")
                };
                s.set_toast(toast, None);
            }
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_set_todo_repeat(move |rep| {
        if let Ok(mut s) = st.lock() {
            if let Some(mut note) = s.selected_note() {
                note.is_todo = true;
                note.todo_repeat = match rep.as_str() {
                    "daily" | "weekly" | "monthly" => Some(rep.to_string()),
                    _ => None,
                };
                if note.todo_repeat.is_some() && note.todo_due.is_none() {
                    note.todo_due = Some(Utc::now().timestamp_millis() + 86_400_000);
                }
                note.touch();
                sync_note_alarm_to_os(&note);
                let _ = s.store.upsert_note(note);
                s.mark_note_mutated();
            }
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_set_todo_priority(move |prio| {
        if let Ok(mut s) = st.lock() {
            if let Some(mut note) = s.selected_note() {
                note.is_todo = true;
                note.todo_priority = prio.clamp(0, 3) as u8;
                note.touch();
                let _ = s.store.upsert_note(note);
                s.mark_note_mutated();
            }
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_toggle_selected_todo_completed(move || {
        if let Ok(mut s) = st.lock() {
            if let Some(id) = s.selected_note_id.clone() {
                complete_task_by_id(&mut s, &id);
            }
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_toggle_compact_list(move |enabled| {
        if let Ok(mut s) = st.lock() {
            s.config.compact_list_mode = enabled;
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_set_voice_tasks_split(move |enabled| {
        if let Ok(mut s) = st.lock() {
            s.config.voice_tasks_as_separate_cards = enabled;
            s.bump_config_rev();
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_set_notifications_enabled(move |enabled| {
        if let Ok(mut s) = st.lock() {
            s.config.notifications_enabled = enabled;
            s.bump_config_rev();
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
        }
        refresh(&st, &weak);
    });
}
