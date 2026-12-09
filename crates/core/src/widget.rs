use crate::Note;
use chrono::{Days, Local, NaiveTime, TimeZone};
use serde::{Deserialize, Serialize};

fn default_widget_period() -> String {
    "today".into()
}
fn default_widget_view_mode() -> String {
    "date".into()
}
fn default_widget_placement() -> String {
    "normal".into()
}
fn default_widget_width() -> u32 {
    380
}
fn default_widget_height() -> u32 {
    480
}
fn default_widget_opacity() -> u8 {
    92
}

pub fn clamp_widget_opacity(pct: u8) -> u8 {
    pct.clamp(30, 100)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WidgetPeriod {
    Today,
    Days7,
    Days30,
    All,
}

impl WidgetPeriod {
    pub fn from_str_code(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "7d" => Self::Days7,
            "30d" => Self::Days30,
            "all" => Self::All,
            _ => Self::Today,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Today => "today",
            Self::Days7 => "7d",
            Self::Days30 => "30d",
            Self::All => "all",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WidgetViewMode {
    Date,
    List,
}

impl WidgetViewMode {
    pub fn from_str_code(s: &str) -> Self {
        if s.trim().eq_ignore_ascii_case("list") {
            Self::List
        } else {
            Self::Date
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Date => "date",
            Self::List => "list",
        }
    }

    pub fn toggled(self) -> Self {
        match self {
            Self::Date => Self::List,
            Self::List => Self::Date,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WidgetPlacement {
    Normal,
    Topmost,
    Desktop,
}

impl WidgetPlacement {
    pub fn from_str_code(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "topmost" => Self::Topmost,
            "desktop" => Self::Desktop,
            _ => Self::Normal,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Topmost => "topmost",
            Self::Desktop => "desktop",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Normal => Self::Topmost,
            Self::Topmost => Self::Desktop,
            Self::Desktop => Self::Normal,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesktopWidgetConfig {
    #[serde(default)]
    pub open: bool,
    #[serde(default)]
    pub open_on_startup: bool,
    #[serde(default)]
    pub dark_theme: Option<bool>,
    #[serde(default = "default_widget_period")]
    pub period: String,
    #[serde(default = "default_widget_view_mode")]
    pub view_mode: String,
    #[serde(default = "default_widget_placement")]
    pub placement: String,
    #[serde(default)]
    pub win_x: Option<i32>,
    #[serde(default)]
    pub win_y: Option<i32>,
    #[serde(default = "default_widget_width")]
    pub win_width: u32,
    #[serde(default = "default_widget_height")]
    pub win_height: u32,
    #[serde(default = "default_widget_opacity")]
    pub opacity_pct: u8,
}

impl Default for DesktopWidgetConfig {
    fn default() -> Self {
        Self {
            open: false,
            open_on_startup: false,
            dark_theme: None,
            period: default_widget_period(),
            view_mode: default_widget_view_mode(),
            placement: default_widget_placement(),
            win_x: None,
            win_y: None,
            win_width: default_widget_width(),
            win_height: default_widget_height(),
            opacity_pct: default_widget_opacity(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WidgetTaskSnapshotItem {
    pub id: String,
    pub title: String,
    pub due_ms: Option<i64>,
    pub due_label: String,
    pub is_done: bool,
    pub is_overdue: bool,
    pub priority: i32,
    pub tone: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WidgetSnapshotPayload {
    pub updated_at_ms: i64,
    pub tasks: Vec<WidgetTaskSnapshotItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WidgetPendingQuickTask {
    pub title: String,
    #[serde(default)]
    pub due_preset: String,
    #[serde(default)]
    pub created_at_ms: i64,
}

pub fn format_widget_due_label(due_ms: Option<i64>, now_ms: i64, en: bool) -> (String, bool) {
    let Some(ms) = due_ms else {
        return (String::new(), false);
    };
    let dt = Local
        .timestamp_millis_opt(ms)
        .single()
        .unwrap_or_else(Local::now);
    let now_dt = Local
        .timestamp_millis_opt(now_ms)
        .single()
        .unwrap_or_else(Local::now);
    let today = now_dt.date_naive();
    let d = dt.date_naive();
    let diff_days = d.signed_duration_since(today).num_days();
    let label = if diff_days == 0 {
        format!("{} · {}", if en { "Today" } else { "Сегодня" }, dt.format("%H:%M"))
    } else if diff_days == 1 {
        format!("{} · {}", if en { "Tomorrow" } else { "Завтра" }, dt.format("%H:%M"))
    } else {
        dt.format("%d.%m · %H:%M").to_string()
    };
    (label, ms < now_ms)
}

pub fn build_widget_snapshot_items(
    notes: &[Note],
    now_ms: i64,
    en: bool,
) -> Vec<WidgetTaskSnapshotItem> {
    let mut items: Vec<WidgetTaskSnapshotItem> = notes
        .iter()
        .filter(|n| !n.is_trashed && n.is_todo)
        .map(|n| {
            let is_done = n.todo_completed.is_some();
            let (due_label, overdue_raw) = format_widget_due_label(n.todo_due, now_ms, en);
            let is_overdue = !is_done && overdue_raw;
            let priority = i32::from(n.todo_priority);
            let tone = if is_done {
                2
            } else if is_overdue || priority >= 2 {
                1
            } else {
                0
            };
            let title = if n.title.trim().is_empty() {
                if en { "Untitled task".into() } else { "Задача без названия".into() }
            } else {
                n.title.clone()
            };
            WidgetTaskSnapshotItem {
                id: n.id.clone(),
                title,
                due_ms: n.todo_due,
                due_label,
                is_done,
                is_overdue,
                priority,
                tone,
            }
        })
        .collect();

    items.sort_by(|a, b| {
        a.is_done
            .cmp(&b.is_done)
            .then_with(|| a.due_ms.unwrap_or(i64::MAX).cmp(&b.due_ms.unwrap_or(i64::MAX)))
            .then_with(|| b.priority.cmp(&a.priority))
            .then_with(|| a.title.cmp(&b.title))
    });
    items
}

pub fn end_of_local_day_ms(now_ms: i64) -> i64 {
    let now_dt = Local
        .timestamp_millis_opt(now_ms)
        .single()
        .unwrap_or_else(Local::now);
    let end_naive = now_dt
        .date_naive()
        .and_hms_milli_opt(23, 59, 59, 999)
        .unwrap_or_else(|| now_dt.naive_local());
    Local
        .from_local_datetime(&end_naive)
        .latest()
        .map(|d| d.timestamp_millis())
        .unwrap_or(now_ms + 86_400_000)
}

pub fn filter_widget_items(
    items: &[WidgetTaskSnapshotItem],
    period: WidgetPeriod,
    now_ms: i64,
) -> Vec<WidgetTaskSnapshotItem> {
    let end_today = end_of_local_day_ms(now_ms);
    let horizon_ms = match period {
        WidgetPeriod::Today => Some(end_today),
        WidgetPeriod::Days7 => Some(end_today.saturating_add(6 * 86_400_000)),
        WidgetPeriod::Days30 => Some(end_today.saturating_add(29 * 86_400_000)),
        WidgetPeriod::All => None,
    };

    items
        .iter()
        .filter(|item| match horizon_ms {
            None => true,
            Some(limit) => item.due_ms.map(|d| d <= limit).unwrap_or(false),
        })
        .cloned()
        .collect()
}

pub fn compute_quick_task_due_ms(due_preset: &str, now_ms: i64) -> Option<i64> {
    let now_dt = Local
        .timestamp_millis_opt(now_ms)
        .single()
        .unwrap_or_else(Local::now);
    match due_preset.trim().to_ascii_lowercase().as_str() {
        "today" => {
            let evening = NaiveTime::from_hms_opt(18, 0, 0).unwrap();
            let mut ts = Local
                .from_local_datetime(&now_dt.date_naive().and_time(evening))
                .earliest()
                .map(|d| d.timestamp_millis())
                .unwrap_or(now_ms + 3_600_000);
            if ts <= now_ms {
                ts = (now_ms + 2 * 3_600_000).min(end_of_local_day_ms(now_ms));
            }
            Some(ts)
        }
        "tomorrow" => {
            let tomorrow = now_dt
                .date_naive()
                .checked_add_days(Days::new(1))
                .unwrap_or(now_dt.date_naive());
            let morning = NaiveTime::from_hms_opt(9, 0, 0).unwrap();
            Local
                .from_local_datetime(&tomorrow.and_time(morning))
                .earliest()
                .map(|d| d.timestamp_millis())
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_tasks_by_period_and_assigns_tones() {
        let now_ms = Local::now().timestamp_millis();
        let mut overdue = Note::new_text("f1", "Сдать отчёт", true);
        overdue.todo_due = Some(now_ms - 3_600_000);
        let mut upcoming = Note::new_text("f1", "Купить кофе", true);
        upcoming.todo_due = Some(now_ms + 3 * 86_400_000);
        let mut no_due = Note::new_text("f1", "Когда-нибудь", true);
        no_due.todo_completed = Some(now_ms - 1000);

        let all = build_widget_snapshot_items(&[upcoming, no_due, overdue], now_ms, false);
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].tone, 1);
        assert_eq!(all[2].tone, 2);

        let today = filter_widget_items(&all, WidgetPeriod::Today, now_ms);
        assert_eq!(today.len(), 1);
        assert_eq!(today[0].title, "Сдать отчёт");

        let days7 = filter_widget_items(&all, WidgetPeriod::Days7, now_ms);
        assert_eq!(days7.len(), 2);

        let all_view = filter_widget_items(&all, WidgetPeriod::All, now_ms);
        assert_eq!(all_view.len(), 3);
    }
}
