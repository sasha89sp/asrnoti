use crate::action_history_controller::record_notes_action;
use crate::controller::refresh;
use crate::state::AppState;
use crate::todo_scheduler::{complete_task_by_id, format_due_badge, sync_note_alarm_to_os};
use chrono::{Datelike, Days, Local, Months, NaiveDate, NaiveTime, TimeZone, Utc};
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
                    "plus_1w" => {
                        let next_w = now_local
                            .date_naive()
                            .checked_add_days(Days::new(7))
                            .unwrap_or(now_local.date_naive());
                        let t = NaiveTime::from_hms_opt(9, 0, 0).unwrap();
                        Local
                            .from_local_datetime(&next_w.and_time(t))
                            .earliest()
                            .map(|d| d.timestamp_millis())
                    }
                    "plus_1m" => {
                        let next_m = now_local
                            .date_naive()
                            .checked_add_months(Months::new(1))
                            .unwrap_or(now_local.date_naive());
                        let t = NaiveTime::from_hms_opt(9, 0, 0).unwrap();
                        Local
                            .from_local_datetime(&next_m.and_time(t))
                            .earliest()
                            .map(|d| d.timestamp_millis())
                    }
                    _ => None,
                };
                let before = note.clone();
                note.is_todo = true;
                note.todo_due = new_due;
                note.touch();
                s.reminded_task_ids.remove(&note.id);
                sync_note_alarm_to_os(&note);
                let en = s.config.language == Language::En;
                let (lbl, _) = format_due_badge(new_due, Utc::now().timestamp_millis(), en);
                let after = note.clone();
                let _ = s.store.upsert_note(note);
                record_notes_action(&mut s, format!("Срок задачи «{}»", before.title), vec![before], vec![after], vec![]);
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
    ui.on_set_todo_custom_due(move |date_raw, time_raw| {
        if let Ok(mut s) = st.lock() {
            let en = s.config.language == Language::En;
            match parse_custom_date_time(date_raw.as_str(), time_raw.as_str()) {
                Ok(due_ms) => {
                    if let Some(mut note) = s.selected_note() {
                        let before = note.clone();
                        note.is_todo = true;
                        note.todo_due = Some(due_ms);
                        note.touch();
                        s.reminded_task_ids.remove(&note.id);
                        sync_note_alarm_to_os(&note);
                        let (lbl, _) = format_due_badge(Some(due_ms), Utc::now().timestamp_millis(), en);
                        let after = note.clone();
                        let _ = s.store.upsert_note(note);
                        record_notes_action(&mut s, format!("Дата задачи «{}»", before.title), vec![before], vec![after], vec![]);
                        s.mark_note_mutated();
                        s.set_toast(
                            if en { format!("Reminder set: {lbl}") } else { format!("Напоминание: {lbl}") },
                            None,
                        );
                    }
                }
                Err(msg) => s.set_toast(msg, None),
            }
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_set_todo_repeat(move |rep| {
        if let Ok(mut s) = st.lock() {
            if let Some(mut note) = s.selected_note() {
                let before = note.clone();
                note.is_todo = true;
                note.todo_repeat = match rep.as_str() {
                    "daily" | "weekly" | "monthly" | "yearly" => Some(rep.to_string()),
                    _ => None,
                };
                if note.todo_repeat.is_some() && note.todo_due.is_none() {
                    note.todo_due = Some(Utc::now().timestamp_millis() + 86_400_000);
                }
                note.touch();
                sync_note_alarm_to_os(&note);
                let after = note.clone();
                let _ = s.store.upsert_note(note);
                record_notes_action(&mut s, format!("Повтор задачи «{}»", before.title), vec![before], vec![after], vec![]);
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
                let before = note.clone();
                note.is_todo = true;
                note.todo_priority = prio.clamp(0, 3) as u8;
                note.touch();
                let after = note.clone();
                let _ = s.store.upsert_note(note);
                record_notes_action(&mut s, format!("Приоритет «{}»", before.title), vec![before], vec![after], vec![]);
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
            s.config.notifications.enabled = enabled;
            s.bump_config_rev();
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
        }
        refresh(&st, &weak);
    });
}

fn parse_custom_date_time(date_raw: &str, time_raw: &str) -> Result<i64, String> {
    let now = Local::now();
    let d_str = date_raw.trim();
    let t_str = time_raw.trim();

    let date = if d_str.is_empty() {
        now.date_naive()
    } else if let Ok(nd) = NaiveDate::parse_from_str(d_str, "%d.%m.%Y") {
        nd
    } else if let Ok(nd) = NaiveDate::parse_from_str(d_str, "%Y-%m-%d") {
        nd
    } else if let Ok(nd) = NaiveDate::parse_from_str(d_str, "%d/%m/%Y") {
        nd
    } else {
        let parts: Vec<&str> = d_str.split('.').collect();
        if parts.len() == 2 {
            let d = parts[0]
                .parse::<u32>()
                .map_err(|_| "Неверный формат даты (пример: 25.12.2026)".to_string())?;
            let m = parts[1]
                .parse::<u32>()
                .map_err(|_| "Неверный формат даты (пример: 25.12.2026)".to_string())?;
            let mut y = now.year();
            let mut nd = NaiveDate::from_ymd_opt(y, m, d)
                .ok_or_else(|| "Такой даты не существует".to_string())?;
            if nd < now.date_naive() {
                y += 1;
                if let Some(next) = NaiveDate::from_ymd_opt(y, m, d) {
                    nd = next;
                }
            }
            nd
        } else {
            return Err("Формат даты: ДД.ММ.ГГГГ (например, 08.01.2027)".into());
        }
    };

    let time = if t_str.is_empty() {
        NaiveTime::from_hms_opt(9, 0, 0).unwrap()
    } else if let Ok(nt) = NaiveTime::parse_from_str(t_str, "%H:%M") {
        nt
    } else if let Ok(nt) = NaiveTime::parse_from_str(t_str, "%H.%M") {
        nt
    } else {
        return Err("Формат времени: ЧЧ:ММ (например, 14:30)".into());
    };

    Local
        .from_local_datetime(&date.and_time(time))
        .earliest()
        .map(|dt| dt.timestamp_millis())
        .ok_or_else(|| "Не удалось преобразовать локальную дату и время".into())
}
