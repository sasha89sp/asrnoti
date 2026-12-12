use chrono::{DateTime, Datelike, Days, Local, Months, NaiveDate, NaiveTime, TimeZone};
use serde::{Deserialize, Serialize};

/// One previewable task item generated either by the offline list parser or the Gemini AI Assistant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DraftTaskItem {
    pub title: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub due_at_ms: Option<i64>,
    #[serde(default)]
    pub due_label: String,
    #[serde(default)]
    pub priority: u8,
    #[serde(default)]
    pub recurrence: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub notebook_name: String,
    #[serde(default = "default_true")]
    pub selected: bool,
}

fn default_true() -> bool {
    true
}

/// Deterministic offline parser for raw lists of dates + descriptions (Excel/Telegram/notes).
/// Supports formats like:
/// - `15.05.2026 10:00 — Оплатить страховку #финансы !`
/// - `2026-05-15 | Сдать отчёт`
/// - `08.01 - Купить молоко ежемесячно`
/// - `15 мая 2026: Поздравить маму ежегодно`
pub fn parse_offline_task_list(
    raw_text: &str,
    default_notebook: &str,
    now: DateTime<Local>,
) -> Vec<DraftTaskItem> {
    let cleaned_raw = crate::ai_response_clean::clean_markdown_line_noise(raw_text);
    let mut out = Vec::new();
    for raw_line in cleaned_raw.lines() {
        let mut line = raw_line.trim();
        if line.is_empty() || line.starts_with("---") || line.starts_with("===") {
            continue;
        }
        for prefix in ["- [ ] ", "- [x] ", "- [X] ", "- ", "* ", "• ", "— ", "– "] {
            if let Some(rest) = line.strip_prefix(prefix) {
                line = rest.trim();
                break;
            }
        }
        line = strip_leading_numbering(line);
        if line.is_empty() {
            continue;
        }

        let (due_ms, mut text_clean) = extract_date_and_time_from_line(line, now);
        text_clean = text_clean
            .trim_start_matches(['-', '—', '–', ':', '|', '\t', ';', ',', ' ', '"', '«', '»'])
            .trim()
            .to_string();

        if text_clean.is_empty() {
            text_clean = line.to_string();
        }

        let priority = detect_priority(&mut text_clean);
        let recurrence = detect_recurrence(&text_clean);
        let tags = extract_inline_hashtags(&mut text_clean);
        let title = text_clean.trim().to_string();
        if title.is_empty() {
            continue;
        }

        let due_label = due_ms.map(format_due_with_year).unwrap_or_default();
        out.push(DraftTaskItem {
            title,
            body: String::new(),
            due_at_ms: due_ms,
            due_label,
            priority,
            recurrence,
            tags,
            notebook_name: default_notebook.to_string(),
            selected: true,
        });
    }
    crate::ai_response_clean::deduplicate_draft_tasks(out)
}

fn strip_leading_numbering(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i > 0 && i <= 3 && i < bytes.len() && (bytes[i] == b'.' || bytes[i] == b')') {
        if bytes.get(i + 1).is_some_and(|b| b.is_ascii_whitespace()) {
            return line[i + 1..].trim_start();
        }
    }
    line
}

pub(crate) fn format_due_with_year(ms: i64) -> String {
    Local
        .timestamp_millis_opt(ms)
        .single()
        .map(|dt| dt.format("%d.%m.%Y %H:%M").to_string())
        .unwrap_or_default()
}

pub fn parse_flexible_due_string(raw: &str, now: DateTime<Local>) -> Option<i64> {
    let clean = raw.trim();
    if clean.is_empty() {
        return None;
    }
    let (due_ms, _) = extract_date_and_time_from_line(clean, now);
    due_ms
}

fn extract_date_and_time_from_line(line: &str, now: DateTime<Local>) -> (Option<i64>, String) {
    let mut work = line.to_string();
    let mut found_date: Option<NaiveDate> = None;

    // 1. ISO YYYY-MM-DD
    if let Some((date, span)) = find_iso_date(&work) {
        found_date = Some(date);
        work.replace_range(span.0..span.1, " ");
    }
    // 2. DD.MM.YYYY or DD/MM/YYYY
    if found_date.is_none() {
        if let Some((date, span)) = find_dmy_date(&work, now) {
            found_date = Some(date);
            work.replace_range(span.0..span.1, " ");
        }
    }
    // 3. Russian month names: "15 мая [2026]"
    if found_date.is_none() {
        if let Some((date, span)) = find_ru_month_date(&work, now) {
            found_date = Some(date);
            work.replace_range(span.0..span.1, " ");
        }
    }
    // 4. Relative words
    let lower = work.to_lowercase();
    if found_date.is_none() {
        if lower.contains("послезавтра") {
            found_date = now.date_naive().checked_add_days(Days::new(2));
        } else if lower.contains("завтра") {
            found_date = now.date_naive().checked_add_days(Days::new(1));
        } else if lower.contains("сегодня") {
            found_date = Some(now.date_naive());
        } else if lower.contains("через неделю") {
            found_date = now.date_naive().checked_add_days(Days::new(7));
        } else if lower.contains("через месяц") {
            found_date = now.date_naive().checked_add_months(Months::new(1));
        }
    }

    let mut found_time: Option<NaiveTime> = None;
    if let Some((t, span)) = find_hhmm_time(&work) {
        found_time = Some(t);
        work.replace_range(span.0..span.1, " ");
    }

    let due_ms = found_date.map(|d| {
        let tm = found_time.unwrap_or_else(|| NaiveTime::from_hms_opt(9, 0, 0).unwrap());
        let naive = d.and_time(tm);
        Local
            .from_local_datetime(&naive)
            .earliest()
            .map(|dt| dt.timestamp_millis())
            .unwrap_or_else(|| now.timestamp_millis())
    });

    let collapsed = work.split_whitespace().collect::<Vec<_>>().join(" ");
    (due_ms, collapsed)
}

fn find_iso_date(s: &str) -> Option<(NaiveDate, (usize, usize))> {
    let bytes = s.as_bytes();
    if bytes.len() < 10 {
        return None;
    }
    for i in 0..=bytes.len() - 10 {
        if bytes[i + 4] == b'-' && bytes[i + 7] == b'-' {
            let y = s.get(i..i + 4)?.parse::<i32>().ok()?;
            let m = s.get(i + 5..i + 7)?.parse::<u32>().ok()?;
            let d = s.get(i + 8..i + 10)?.parse::<u32>().ok()?;
            if (2000..=2100).contains(&y) {
                if let Some(date) = NaiveDate::from_ymd_opt(y, m, d) {
                    return Some((date, (i, i + 10)));
                }
            }
        }
    }
    None
}

fn find_dmy_date(s: &str, now: DateTime<Local>) -> Option<(NaiveDate, (usize, usize))> {
    for (idx, tok) in token_spans(s) {
        let trimmed = tok.trim_matches(|c: char| !c.is_ascii_digit());
        let sep = if trimmed.contains('.') {
            '.'
        } else if trimmed.contains('/') {
            '/'
        } else {
            continue;
        };
        let parts: Vec<&str> = trimmed.split(sep).collect();
        if parts.len() == 2 || parts.len() == 3 {
            let Ok(d) = parts[0].parse::<u32>() else { continue };
            let Ok(m) = parts[1].parse::<u32>() else { continue };
            if !(1..=31).contains(&d) || !(1..=12).contains(&m) {
                continue;
            }
            let y = if parts.len() == 3 {
                let Ok(raw_y) = parts[2].parse::<i32>() else { continue };
                if raw_y < 100 { 2000 + raw_y } else { raw_y }
            } else {
                let mut cand_y = now.year();
                if let Some(c) = NaiveDate::from_ymd_opt(cand_y, m, d) {
                    if c < now.date_naive() {
                        cand_y += 1;
                    }
                }
                cand_y
            };
            if let Some(date) = NaiveDate::from_ymd_opt(y, m, d) {
                return Some((date, (idx, idx + tok.len())));
            }
        }
    }
    None
}

fn find_ru_month_date(s: &str, now: DateTime<Local>) -> Option<(NaiveDate, (usize, usize))> {
    const MONTHS: [(&str, u32); 12] = [
        ("январ", 1), ("феврал", 2), ("март", 3), ("апрел", 4),
        ("ма", 5), ("июн", 6), ("июл", 7), ("август", 8),
        ("сентябр", 9), ("октябр", 10), ("ноябр", 11), ("декабр", 12),
    ];
    let toks = token_spans(s);
    for i in 0..toks.len().saturating_sub(1) {
        let Ok(day) = toks[i].1.trim_matches(|c: char| !c.is_ascii_digit()).parse::<u32>() else {
            continue;
        };
        if !(1..=31).contains(&day) {
            continue;
        }
        let m_low = toks[i + 1].1.to_lowercase();
        let Some((_, month)) = MONTHS.iter().find(|(stem, _)| {
            if *stem == "ма" {
                m_low.starts_with("май") || m_low.starts_with("мая") || m_low.starts_with("мае")
            } else {
                m_low.starts_with(stem)
            }
        }) else {
            continue;
        };
        let mut end = toks[i + 1].0 + toks[i + 1].1.len();
        let mut year = now.year();
        if let Some((y_idx, y_tok)) = toks.get(i + 2) {
            if let Ok(parsed_y) = y_tok.trim_matches(|c: char| !c.is_ascii_digit()).parse::<i32>() {
                if (2000..=2100).contains(&parsed_y) {
                    year = parsed_y;
                    end = y_idx + y_tok.len();
                }
            }
        } else if let Some(c) = NaiveDate::from_ymd_opt(year, *month, day) {
            if c < now.date_naive() {
                year += 1;
            }
        }
        if let Some(date) = NaiveDate::from_ymd_opt(year, *month, day) {
            return Some((date, (toks[i].0, end)));
        }
    }
    None
}

fn find_hhmm_time(s: &str) -> Option<(NaiveTime, (usize, usize))> {
    for (idx, tok) in token_spans(s) {
        let cleaned = tok.trim_matches(|c: char| !c.is_ascii_digit() && c != ':');
        let Some((h_s, m_s)) = cleaned.split_once(':') else { continue };
        if h_s.len() > 2 || m_s.len() != 2 {
            continue;
        }
        let (Ok(h), Ok(m)) = (h_s.parse::<u32>(), m_s.parse::<u32>()) else { continue };
        if let Some(tm) = NaiveTime::from_hms_opt(h, m, 0) {
            return Some((tm, (idx, idx + tok.len())));
        }
    }
    None
}

fn token_spans(s: &str) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    let mut start = None;
    for (idx, ch) in s.char_indices() {
        if ch.is_whitespace() {
            if let Some(st) = start.take() {
                out.push((st, &s[st..idx]));
            }
        } else if start.is_none() {
            start = Some(idx);
        }
    }
    if let Some(st) = start {
        out.push((st, &s[st..]));
    }
    out
}

fn detect_priority(text: &mut String) -> u8 {
    for (marker, prio) in [("!!!", 3u8), ("!!", 2u8)] {
        if text.contains(marker) {
            *text = text.replace(marker, "").trim().to_string();
            return prio;
        }
    }
    if text.ends_with(" !") || text.starts_with("! ") {
        *text = text.replace(" !", "").trim_start_matches("! ").trim().to_string();
        return 1;
    }
    0
}

fn detect_recurrence(text: &str) -> String {
    let low = text.to_lowercase();
    if low.contains("ежедневно") || low.contains("каждый день") {
        "daily".into()
    } else if low.contains("еженедельно") || low.contains("каждую неделю") {
        "weekly".into()
    } else if low.contains("ежемесячно") || low.contains("каждый месяц") {
        "monthly".into()
    } else if low.contains("ежегодно") || low.contains("каждый год") {
        "yearly".into()
    } else {
        String::new()
    }
}

fn extract_inline_hashtags(text: &mut String) -> Vec<String> {
    let mut tags = Vec::new();
    let mut kept = Vec::new();
    for word in text.split_whitespace() {
        if let Some(tag) = word.strip_prefix('#') {
            let clean = tag.trim_matches(|c: char| !c.is_alphanumeric() && c != '_' && c != '-');
            if !clean.is_empty() {
                tags.push(clean.to_lowercase());
                continue;
            }
        }
        kept.push(word);
    }
    *text = kept.join(" ");
    tags
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_offline_list_of_dates_and_descriptions() {
        let now = Local.with_ymd_and_hms(2026, 3, 1, 10, 0, 0).unwrap();
        let raw = "1. 15.05.2026 14:30 — Оплатить страховку #финансы !!\n\
                   2026-06-01 | Сдать отчёт ежемесячно\n\
                   20 мая 2026: Поздравить маму ежегодно";
        let items = parse_offline_task_list(raw, "Задачи", now);
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].title, "Оплатить страховку");
        assert_eq!(items[0].due_label, "15.05.2026 14:30");
        assert_eq!(items[0].priority, 2);
        assert_eq!(items[0].tags, vec!["финансы"]);
        assert_eq!(items[1].due_label, "01.06.2026 09:00");
        assert_eq!(items[1].recurrence, "monthly");
        assert_eq!(items[2].due_label, "20.05.2026 09:00");
        assert_eq!(items[2].recurrence, "yearly");
    }
}
