use crate::presenter::project_to_ui;
use crate::state::AppState;
use chrono::{Local, TimeZone, Utc};
use std::sync::{Arc, Mutex};
use voicenote_core::{next_repeat_due_ms, Language, Note};
use voicenote_platform::android::{cancel_android_task_alarm, schedule_android_task_alarm};
use voicenote_platform::show_os_notification_ex;
use voicenote_ui::MainWindow;

pub fn sync_note_alarm_to_os(note: &Note) {
    if note.is_todo && !note.is_trashed && note.todo_completed.is_none() {
        if let Some(due_ms) = note.todo_due {
            if due_ms > Utc::now().timestamp_millis() {
                schedule_android_task_alarm(&note.id, &note.title, due_ms);
                return;
            }
        }
    }
    cancel_android_task_alarm(&note.id);
}

pub fn format_due_badge(due_ms: Option<i64>, now_ms: i64, en: bool) -> (String, bool) {
    let Some(ms) = due_ms else {
        return (String::new(), false);
    };
    let dt = Local
        .timestamp_millis_opt(ms)
        .single()
        .unwrap_or_else(Local::now);
    let today = Local::now().date_naive();
    let d = dt.date_naive();
    let label = if d == today {
        format!("{} {}", if en { "Today" } else { "Сегодня" }, dt.format("%H:%M"))
    } else if d.signed_duration_since(today).num_days() == 1 {
        format!("{} {}", if en { "Tomorrow" } else { "Завтра" }, dt.format("%H:%M"))
    } else {
        dt.format("%d.%m.%Y %H:%M").to_string()
    };
    (label, ms <= now_ms)
}

pub fn complete_task_by_id(s: &mut AppState, note_id: &str) {
    let Some(mut note) = s.store.list_notes().into_iter().find(|n| n.id == note_id) else {
        return;
    };
    let now_ms = Utc::now().timestamp_millis();
    let en = s.config.language == Language::En;
    let is_repeating = note
        .todo_repeat
        .as_deref()
        .map(|r| matches!(r, "daily" | "weekly" | "monthly" | "yearly"))
        .unwrap_or(false);

    let before = note.clone();
    if is_repeating {
        if let Some(next_due) = note
            .todo_repeat
            .as_deref()
            .and_then(|r| next_repeat_due_ms(note.todo_due, r, now_ms))
        {
            crate::history_sync::push_note_local_snapshot(s, &before);
            note.todo_due = Some(next_due);
            note.todo_completed = None;
            note.touch();
            s.reminded_task_ids.remove(&note.id);
            sync_note_alarm_to_os(&note);
            let (lbl, _) = format_due_badge(Some(next_due), now_ms, en);
            let after = note.clone();
            let _ = s.store.upsert_note(note);
            crate::action_history_controller::record_notes_action(
                s,
                format!("Повтор задачи «{}»", before.title),
                vec![before],
                vec![after],
                vec![],
            );
            s.mark_note_mutated();
            s.set_toast(
                if en {
                    format!("Repeating task rescheduled: {lbl}")
                } else {
                    format!("Повторная задача перенесена: {lbl}")
                },
                None,
            );
            return;
        }
    }

    crate::history_sync::push_note_local_snapshot(s, &before);
    note.todo_completed = if note.todo_completed.is_some() {
        None
    } else {
        Some(now_ms)
    };
    let done = note.todo_completed.is_some();
    note.touch();
    sync_note_alarm_to_os(&note);
    let after = note.clone();
    let _ = s.store.upsert_note(note);
    let action_lbl = if done {
        format!("Выполнена задача «{}»", before.title)
    } else {
        format!("Возвращена задача «{}»", before.title)
    };
    crate::action_history_controller::record_notes_action(
        s,
        action_lbl,
        vec![before],
        vec![after],
        vec![],
    );
    s.mark_note_mutated();
    s.set_toast(
        match (done, en) {
            (true, true) => "Task completed",
            (true, false) => "Задача выполнена",
            (false, true) => "Task reopened",
            (false, false) => "Задача снова активна",
        },
        None,
    );
}

pub fn snooze_task_by_id(s: &mut AppState, note_id: &str, mins: u32) {
    let Some(mut note) = s.store.list_notes().into_iter().find(|n| n.id == note_id) else {
        return;
    };
    let before = note.clone();
    crate::history_sync::push_note_local_snapshot(s, &before);
    let now_ms = Utc::now().timestamp_millis();
    let new_due = now_ms + i64::from(mins.max(1)) * 60_000;
    note.is_todo = true;
    note.todo_completed = None;
    note.todo_due = Some(new_due);
    note.touch();
    s.reminded_task_ids.remove(&note.id);
    sync_note_alarm_to_os(&note);
    let after = note.clone();
    let _ = s.store.upsert_note(note);
    crate::action_history_controller::record_notes_action(
        s,
        format!("Отложена задача «{}»", before.title),
        vec![before],
        vec![after],
        vec![],
    );
    s.mark_note_mutated();
    let en = s.config.language == Language::En;
    s.set_toast(
        if en {
            format!("Snoozed for {mins} min")
        } else {
            format!("Отложено на {mins} мин")
        },
        None,
    );
}

pub fn pump_todo_reminders(state: &Arc<Mutex<AppState>>, window: &MainWindow) {
    let now_ms = Utc::now().timestamp_millis();
    let fired = if let Ok(mut s) = state.lock() {
        if !s.should_notify_event("task") {
            return;
        }
        let en = s.config.language == Language::En;
        let due_note = s.store.list_notes().into_iter().find(|n| {
            if n.is_trashed || !n.is_todo || n.todo_completed.is_some() {
                return false;
            }
            let Some(due) = n.todo_due else {
                return false;
            };
            due <= now_ms
                && now_ms.saturating_sub(due) <= 7 * 86_400_000
                && s.reminded_task_ids.get(&n.id).copied() != Some(due)
        });
        let Some(note) = due_note else {
            return;
        };
        let due_ms = note.todo_due.unwrap_or(now_ms);
        s.reminded_task_ids.insert(note.id.clone(), due_ms);
        let (when_lbl, _) = format_due_badge(Some(due_ms), now_ms, en);
        let title = if en {
            format!("Task due: {}", note.title)
        } else {
            format!("Напоминание: {}", note.title)
        };
        let body = format!("{when_lbl} · {}", note.preview_text());
        let opts = s.notification_options(true);
        s.push_log(format!("Напоминание по задаче: {}", note.title));
        s.set_toast(title.clone(), None);
        project_to_ui(&s, window);
        Some((title, body, note.id, opts))
    } else {
        None
    };

    if let Some((title, body, note_id, opts)) = fired {
        show_os_notification_ex(&title, &body, &note_id, true, &opts);
    }
}
