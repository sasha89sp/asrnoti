use chrono::{DateTime, Datelike, Days, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone};
use serde::Deserialize;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractedTask {
    pub title: String,
    pub body: String,
    pub due_ms: Option<i64>,
    pub repeat: Option<String>,
    pub priority: u8,
}

#[derive(Debug, Deserialize)]
struct GeminiTaskDto {
    #[serde(default)]
    title: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    due_iso: Option<String>,
    #[serde(default)]
    repeat: Option<String>,
    #[serde(default)]
    priority: u8,
}

/// Parses either a Gemini JSON task list or plain/Markdown dictation lines into structured `ExtractedTask`s
/// with resolved local deadlines, recurrence (`daily`/`weekly`/`monthly`), and priority (`0..=3`).
pub fn parse_extracted_tasks(raw: &str, now_local: DateTime<Local>) -> Vec<ExtractedTask> {
    if let Some(json_tasks) = try_parse_json_tasks(raw, now_local) {
        if !json_tasks.is_empty() {
            return json_tasks;
        }
    }

    let mut out = Vec::new();
    for line in raw.lines() {
        let trimmed = line
            .trim()
            .trim_start_matches("- [ ] ")
            .trim_start_matches("- [x] ")
            .trim_start_matches("- [X] ")
            .trim_start_matches("- ")
            .trim_start_matches("* ")
            .trim();
        if trimmed.is_empty() {
            continue;
        }
        let lower = trimmed.to_lowercase();
        let priority = infer_priority(&lower);
        let repeat = infer_repeat(&lower);
        let due_ms = infer_due_ms(&lower, now_local);
        out.push(ExtractedTask {
            title: truncate_title(trimmed, 72),
            body: format!("- [ ] {trimmed}"),
            due_ms,
            repeat,
            priority,
        });
    }

    if out.is_empty() && !raw.trim().is_empty() {
        let clean = raw.trim();
        let lower = clean.to_lowercase();
        out.push(ExtractedTask {
            title: truncate_title(clean, 72),
            body: format!("- [ ] {clean}"),
            due_ms: infer_due_ms(&lower, now_local),
            repeat: infer_repeat(&lower),
            priority: infer_priority(&lower),
        });
    }
    out
}

pub fn format_tasks_markdown(tasks: &[ExtractedTask]) -> String {
    if tasks.is_empty() {
        return String::new();
    }
    tasks
        .iter()
        .map(|t| {
            let mut line = format!("- [ ] {}", t.title.trim());
            if let Some(due) = t.due_ms {
                let dt = Local
                    .timestamp_millis_opt(due)
                    .single()
                    .unwrap_or_else(Local::now);
                line.push_str(&format!(" ({})", dt.format("%d.%m %H:%M")));
            }
            if !t.body.trim().is_empty() && t.body.trim() != format!("- [ ] {}", t.title.trim()) {
                line.push_str(&format!("\n  {}", t.body.trim()));
            }
            line
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn try_parse_json_tasks(raw: &str, now_local: DateTime<Local>) -> Option<Vec<ExtractedTask>> {
    let trimmed = raw.trim();
    let unwrapped = if let Some(start) = trimmed.find('[') {
        let end = trimmed.rfind(']')?;
        if end < start {
            return None;
        }
        &trimmed[start..=end]
    } else {
        return None;
    };

    let dtos: Vec<GeminiTaskDto> = serde_json::from_str(unwrapped).ok()?;
    let tasks = dtos
        .into_iter()
        .filter(|d| !d.title.trim().is_empty() || !d.body.trim().is_empty())
        .map(|d| {
            let title = if d.title.trim().is_empty() {
                truncate_title(d.body.trim(), 72)
            } else {
                d.title.trim().to_string()
            };
            let body = if d.body.trim().is_empty() {
                format!("- [ ] {title}")
            } else {
                d.body.trim().to_string()
            };
            let due_ms = d
                .due_iso
                .as_deref()
                .and_then(|s| parse_iso_due_local(s, now_local))
                .or_else(|| infer_due_ms(&title.to_lowercase(), now_local));
            let repeat = normalize_repeat(d.repeat.as_deref())
                .or_else(|| infer_repeat(&title.to_lowercase()));
            ExtractedTask {
                title,
                body,
                due_ms,
                repeat,
                priority: d.priority.min(3),
            }
        })
        .collect();
    Some(tasks)
}

fn parse_iso_due_local(raw: &str, _now_local: DateTime<Local>) -> Option<i64> {
    let s = raw.trim();
    if s.is_empty() || s.eq_ignore_ascii_case("null") {
        return None;
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Some(dt.timestamp_millis());
    }
    for fmt in ["%Y-%m-%dT%H:%M", "%Y-%m-%d %H:%M", "%Y-%m-%dT%H:%M:%S"] {
        if let Ok(naive) = NaiveDateTime::parse_from_str(s, fmt) {
            return Local
                .from_local_datetime(&naive)
                .earliest()
                .map(|dt| dt.timestamp_millis());
        }
    }
    if let Ok(date) = NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        let time = NaiveTime::from_hms_opt(9, 0, 0)?;
        return Local
            .from_local_datetime(&date.and_time(time))
            .earliest()
            .map(|dt| dt.timestamp_millis());
    }
    None
}

fn normalize_repeat(rep: Option<&str>) -> Option<String> {
    let s = rep?.trim().to_ascii_lowercase();
    match s.as_str() {
        "daily" | "weekly" | "monthly" => Some(s),
        _ => None,
    }
}

fn infer_repeat(lower: &str) -> Option<String> {
    if lower.contains("каждый день") || lower.contains("ежедневно") || lower.contains("every day") || lower.contains("daily") {
        Some("daily".into())
    } else if lower.contains("каждую неделю")
        || lower.contains("еженедельно")
        || lower.contains("каждый понедельник")
        || lower.contains("каждую пятницу")
        || lower.contains("weekly")
        || lower.contains("every week")
    {
        Some("weekly".into())
    } else if lower.contains("каждый месяц") || lower.contains("ежемесячно") || lower.contains("monthly") {
        Some("monthly".into())
    } else {
        None
    }
}

fn infer_priority(lower: &str) -> u8 {
    if lower.contains("срочно") || lower.contains("критично") || lower.contains("urgent") || lower.contains("asap") {
        3
    } else if lower.contains("важно") || lower.contains("high") || lower.contains("обязательно") {
        2
    } else {
        0
    }
}

fn infer_due_ms(lower: &str, now_local: DateTime<Local>) -> Option<i64> {
    let mut target_date = None;
    if lower.contains("послезавтра") || lower.contains("day after tomorrow") {
        target_date = now_local.date_naive().checked_add_days(Days::new(2));
    } else if lower.contains("завтра") || lower.contains("tomorrow") {
        target_date = now_local.date_naive().checked_add_days(Days::new(1));
    } else if lower.contains("сегодня") || lower.contains("today") {
        target_date = Some(now_local.date_naive());
    } else {
        let weekdays = [
            ("понедельник", chrono::Weekday::Mon),
            ("вторник", chrono::Weekday::Tue),
            ("сред", chrono::Weekday::Wed),
            ("четверг", chrono::Weekday::Thu),
            ("пятниц", chrono::Weekday::Fri),
            ("суббот", chrono::Weekday::Sat),
            ("воскресен", chrono::Weekday::Sun),
        ];
        for (kw, wd) in weekdays {
            if lower.contains(kw) {
                let cur = now_local.weekday().num_days_from_monday();
                let tgt = wd.num_days_from_monday();
                let delta = if tgt > cur { tgt - cur } else { 7 + tgt - cur };
                target_date = now_local.date_naive().checked_add_days(Days::new(delta as u64));
                break;
            }
        }
    }

    let time_opt = extract_hh_mm(lower);
    if target_date.is_none() && time_opt.is_none() {
        return None;
    }
    let time = time_opt.unwrap_or_else(|| NaiveTime::from_hms_opt(9, 0, 0).unwrap());
    let date = target_date.unwrap_or_else(|| {
        let today = now_local.date_naive();
        if time <= now_local.time() {
            today.checked_add_days(Days::new(1)).unwrap_or(today)
        } else {
            today
        }
    });
    Local
        .from_local_datetime(&date.and_time(time))
        .earliest()
        .map(|dt| dt.timestamp_millis())
}

fn extract_hh_mm(lower: &str) -> Option<NaiveTime> {
    for tok in lower.split_whitespace() {
        let clean = tok.trim_matches(|c: char| !c.is_ascii_digit() && c != ':');
        if let Some((h_s, m_s)) = clean.split_once(':') {
            if let (Ok(h), Ok(m)) = (h_s.parse::<u32>(), m_s.parse::<u32>()) {
                if h < 24 && m < 60 {
                    return NaiveTime::from_hms_opt(h, m, 0);
                }
            }
        }
    }
    None
}

fn truncate_title(raw: &str, max_chars: usize) -> String {
    let trimmed = raw.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_string()
    } else {
        let p: String = trimmed.chars().take(max_chars).collect();
        format!("{p}…")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_gemini_json_and_russian_phrases() {
        let now = Local::now();
        let json_raw = r#"```json
[{"title":"Купить молоко","body":"- [ ] Купить молоко (2 литра)","due_iso":"2026-12-08T10:00","repeat":null,"priority":2},
 {"title":"Позвонить врачу","body":"- [ ] Записаться на приём","due_iso":null,"repeat":"weekly","priority":3}]
```"#;
        let parsed = parse_extracted_tasks(json_raw, now);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].title, "Купить молоко");
        assert!(parsed[0].due_ms.is_some());
        assert_eq!(parsed[1].repeat.as_deref(), Some("weekly"));
        assert_eq!(parsed[1].priority, 3);

        let fallback = parse_extracted_tasks("Оплатить интернет завтра в 18:30 срочно", now);
        assert_eq!(fallback.len(), 1);
        assert!(fallback[0].due_ms.is_some());
        assert_eq!(fallback[0].priority, 3);
    }
}
