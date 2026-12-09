use crate::action_history_controller::record_notes_action;
use crate::controller::refresh;
use crate::state::AppState;
use crate::todo_scheduler::{complete_task_by_id, format_due_badge, sync_note_alarm_to_os};
use chrono::{Datelike, Days, Local, Months, NaiveDate, NaiveTime, TimeZone, Timelike, Utc};
use slint::{ComponentHandle, ModelRc, VecModel};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use voicenote_core::Language;
use voicenote_infra::save_json_atomic;
use voicenote_ui::{CalendarDayItem, CalendarWeekItem, MainWindow};

pub fn bind_todo_callbacks(ui: &MainWindow, state: &Arc<Mutex<AppState>>) {
    let picker_ym: Rc<RefCell<(i32, u32)>> = Rc::new(RefCell::new((
        Local::now().year(),
        Local::now().month(),
    )));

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
                crate::history_sync::push_note_local_snapshot(&mut s, &before);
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
                        crate::history_sync::push_note_local_snapshot(&mut s, &before);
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
    let ym = picker_ym.clone();
    ui.on_open_due_picker(move || {
        let Some(w) = weak.upgrade() else { return; };
        let en = st.lock().map(|s| s.config.language == Language::En).unwrap_or(false);
        let today = Local::now().date_naive();
        let selected = parse_date_flexible(w.get_selected_due_date_input().as_str(), today).unwrap_or(today);
        let time_str = parse_time_flexible(w.get_selected_due_time_input().as_str())
            .unwrap_or_else(|_| NaiveTime::from_hms_opt(9, 0, 0).unwrap())
            .format("%H:%M")
            .to_string();
        let (y, m) = (selected.year(), selected.month());
        *ym.borrow_mut() = (y, m);
        w.set_due_picker_date(selected.format("%d.%m.%Y").to_string().into());
        w.set_due_picker_time(time_str.into());
        sync_calendar_grid_to_ui(&w, y, m, selected, today, en);
        w.set_due_picker_open(true);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    let ym = picker_ym.clone();
    ui.on_due_picker_nav(move |delta| {
        let Some(w) = weak.upgrade() else { return; };
        let en = st.lock().map(|s| s.config.language == Language::En).unwrap_or(false);
        let today = Local::now().date_naive();
        let (new_y, new_m, selected) = if delta == 0 {
            w.set_due_picker_date(today.format("%d.%m.%Y").to_string().into());
            (today.year(), today.month(), today)
        } else {
            let (cur_y, cur_m) = *ym.borrow();
            let (ny, nm) = shift_year_month(cur_y, cur_m, delta);
            let sel = parse_date_flexible(w.get_due_picker_date().as_str(), today).unwrap_or(today);
            (ny, nm, sel)
        };
        *ym.borrow_mut() = (new_y, new_m);
        sync_calendar_grid_to_ui(&w, new_y, new_m, selected, today, en);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    let ym = picker_ym.clone();
    ui.on_due_picker_select_day(move |date_str| {
        let Some(w) = weak.upgrade() else { return; };
        let en = st.lock().map(|s| s.config.language == Language::En).unwrap_or(false);
        let today = Local::now().date_naive();
        let selected = parse_date_flexible(date_str.as_str(), today).unwrap_or(today);
        let (y, m) = (selected.year(), selected.month());
        *ym.borrow_mut() = (y, m);
        w.set_due_picker_date(selected.format("%d.%m.%Y").to_string().into());
        sync_calendar_grid_to_ui(&w, y, m, selected, today, en);
    });

    let weak = ui.as_weak();
    ui.on_due_picker_adjust_time(move |delta_mins| {
        let Some(w) = weak.upgrade() else { return; };
        let cur = parse_time_flexible(w.get_due_picker_time().as_str())
            .unwrap_or_else(|_| NaiveTime::from_hms_opt(9, 0, 0).unwrap());
        let next = adjust_time_minutes(cur, delta_mins);
        w.set_due_picker_time(next.format("%H:%M").to_string().into());
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_set_todo_repeat(move |rep| {
        if let Ok(mut s) = st.lock() {
            if let Some(mut note) = s.selected_note() {
                let before = note.clone();
                crate::history_sync::push_note_local_snapshot(&mut s, &before);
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
                crate::history_sync::push_note_local_snapshot(&mut s, &before);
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

fn sync_calendar_grid_to_ui(
    ui: &MainWindow,
    year: i32,
    month: u32,
    selected: NaiveDate,
    today: NaiveDate,
    en: bool,
) {
    ui.set_due_picker_month_label(format_month_year_label(year, month, en).into());
    ui.set_due_picker_weeks(build_calendar_weeks(year, month, selected, today));
}

fn build_calendar_weeks(
    year: i32,
    month: u32,
    selected: NaiveDate,
    today: NaiveDate,
) -> ModelRc<CalendarWeekItem> {
    let first = NaiveDate::from_ymd_opt(year, month, 1).unwrap_or(today);
    let lead = u64::from(first.weekday().num_days_from_monday());
    let grid_start = first.checked_sub_days(Days::new(lead)).unwrap_or(first);
    let mut weeks = Vec::with_capacity(6);
    for w in 0..6u64 {
        let mut days = Vec::with_capacity(7);
        for d in 0..7u64 {
            let cur = grid_start
                .checked_add_days(Days::new(w * 7 + d))
                .unwrap_or(grid_start);
            days.push(CalendarDayItem {
                day: cur.day() as i32,
                date_str: cur.format("%d.%m.%Y").to_string().into(),
                in_month: cur.year() == year && cur.month() == month,
                is_today: cur == today,
                is_selected: cur == selected,
            });
        }
        weeks.push(CalendarWeekItem {
            days: ModelRc::from(Rc::new(VecModel::from(days))),
        });
    }
    ModelRc::from(Rc::new(VecModel::from(weeks)))
}

fn shift_year_month(year: i32, month: u32, delta_months: i32) -> (i32, u32) {
    let total = year * 12 + (month as i32 - 1) + delta_months;
    let new_year = total.div_euclid(12);
    let new_month = (total.rem_euclid(12) + 1) as u32;
    (new_year, new_month)
}

fn format_month_year_label(year: i32, month: u32, en: bool) -> String {
    let name = if en {
        match month {
            1 => "January", 2 => "February", 3 => "March", 4 => "April",
            5 => "May", 6 => "June", 7 => "July", 8 => "August",
            9 => "September", 10 => "October", 11 => "November", _ => "December",
        }
    } else {
        match month {
            1 => "Январь", 2 => "Февраль", 3 => "Март", 4 => "Апрель",
            5 => "Май", 6 => "Июнь", 7 => "Июль", 8 => "Август",
            9 => "Сентябрь", 10 => "Октябрь", 11 => "Ноябрь", _ => "Декабрь",
        }
    };
    format!("{name} {year}")
}

fn adjust_time_minutes(time: NaiveTime, delta_mins: i32) -> NaiveTime {
    let total = (time.hour() as i32) * 60 + (time.minute() as i32) + delta_mins;
    let wrapped = total.rem_euclid(24 * 60) as u32;
    NaiveTime::from_hms_opt(wrapped / 60, wrapped % 60, 0).unwrap_or(time)
}

fn parse_date_flexible(date_raw: &str, today: NaiveDate) -> Result<NaiveDate, String> {
    let d_str = date_raw.trim();
    if d_str.is_empty() {
        return Ok(today);
    }
    if let Ok(nd) = NaiveDate::parse_from_str(d_str, "%d.%m.%Y") {
        return Ok(nd);
    }
    if let Ok(nd) = NaiveDate::parse_from_str(d_str, "%Y-%m-%d") {
        return Ok(nd);
    }
    if let Ok(nd) = NaiveDate::parse_from_str(d_str, "%d/%m/%Y") {
        return Ok(nd);
    }
    let parts: Vec<&str> = d_str.split('.').collect();
    if parts.len() == 2 {
        let d = parts[0]
            .parse::<u32>()
            .map_err(|_| "Неверный формат даты (пример: 25.12.2026)".to_string())?;
        let m = parts[1]
            .parse::<u32>()
            .map_err(|_| "Неверный формат даты (пример: 25.12.2026)".to_string())?;
        let mut y = today.year();
        let mut nd = NaiveDate::from_ymd_opt(y, m, d)
            .ok_or_else(|| "Такой даты не существует".to_string())?;
        if nd < today {
            y += 1;
            if let Some(next) = NaiveDate::from_ymd_opt(y, m, d) {
                nd = next;
            }
        }
        Ok(nd)
    } else {
        Err("Формат даты: ДД.ММ.ГГГГ (например, 08.01.2027)".into())
    }
}

fn parse_time_flexible(time_raw: &str) -> Result<NaiveTime, String> {
    let t_str = time_raw.trim();
    if t_str.is_empty() {
        return Ok(NaiveTime::from_hms_opt(9, 0, 0).unwrap());
    }
    NaiveTime::parse_from_str(t_str, "%H:%M")
        .or_else(|_| NaiveTime::parse_from_str(t_str, "%H.%M"))
        .map_err(|_| "Формат времени: ЧЧ:ММ (например, 14:30)".into())
}

fn parse_custom_date_time(date_raw: &str, time_raw: &str) -> Result<i64, String> {
    let today = Local::now().date_naive();
    let date = parse_date_flexible(date_raw, today)?;
    let time = parse_time_flexible(time_raw)?;
    Local
        .from_local_datetime(&date.and_time(time))
        .earliest()
        .map(|dt| dt.timestamp_millis())
        .ok_or_else(|| "Не удалось преобразовать локальную дату и время".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shifts_months_across_year_boundaries() {
        assert_eq!(shift_year_month(2026, 12, 1), (2027, 1));
        assert_eq!(shift_year_month(2026, 1, -1), (2025, 12));
    }

    #[test]
    fn adjusts_time_around_midnight() {
        let t = NaiveTime::from_hms_opt(0, 5, 0).unwrap();
        assert_eq!(adjust_time_minutes(t, -15), NaiveTime::from_hms_opt(23, 50, 0).unwrap());
        assert_eq!(adjust_time_minutes(t, 15), NaiveTime::from_hms_opt(0, 20, 0).unwrap());
    }
}
