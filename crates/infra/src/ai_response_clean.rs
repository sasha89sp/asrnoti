use crate::ai_assistant::{is_schema_placeholder, is_technical_or_boilerplate_line};
use crate::batch_tasks::{format_due_with_year, parse_flexible_due_string, DraftTaskItem};
use chrono::{DateTime, Local};
use serde::Deserialize;
use std::collections::HashSet;

/// Removes `<think>...</think>` reasoning blocks emitted by Qwen3.5 / DeepSeek-R1 style models.
/// Also drops an unclosed `<think>...` tail if the model hit `max_tokens` while thinking.
pub fn strip_think_blocks(raw: &str) -> String {
    let mut work = raw.to_string();
    loop {
        let low = work.to_ascii_lowercase();
        let Some(start) = low.find("<think>") else {
            break;
        };
        if let Some(rel_end) = low[start..].find("</think>") {
            let end = start + rel_end + "</think>".len();
            work.replace_range(start..end, "");
        } else {
            work.truncate(start);
            break;
        }
    }
    work.trim().to_string()
}

/// Cleans HTML `<br/>`, `&nbsp;`, and Markdown bold/italic wrappers (`**09.03.27**`) from raw text lines.
pub fn clean_markdown_line_noise(raw: &str) -> String {
    let replaced = raw
        .replace("<br/>", "\n")
        .replace("<br />", "\n")
        .replace("<br>", "\n")
        .replace("<BR/>", "\n")
        .replace("<BR>", "\n")
        .replace("&nbsp;", " ")
        .replace('\u{00a0}', " ")
        .replace("**", "")
        .replace("__", "");
    replaced
}

/// Parses Markdown pipe tables (`| Col1 | Col2 |`) into rows of cells, skipping separator lines (`|---|---|`).
pub fn parse_markdown_table_rows(text: &str) -> Vec<Vec<String>> {
    let mut rows: Vec<Vec<String>> = Vec::new();
    for line in text.lines() {
        let t = line.trim();
        if !t.contains('|') {
            continue;
        }
        let pipe_cnt = t.chars().filter(|&c| c == '|').count();
        if pipe_cnt < 2 {
            continue;
        }
        let trimmed = t.trim_matches('|');
        let cells: Vec<String> = trimmed
            .split('|')
            .map(|c| {
                c.trim()
                    .replace("**", "")
                    .replace("__", "")
                    .trim()
                    .to_string()
            })
            .collect();
        if cells.len() < 2 {
            continue;
        }
        let is_sep = cells.iter().all(|c| {
            let s = c.trim();
            !s.is_empty() && s.chars().all(|ch| ch == '-' || ch == ':' || ch == '=')
        });
        if is_sep {
            continue;
        }
        if cells.iter().any(|c| !c.is_empty()) {
            rows.push(cells);
        }
    }
    if rows.len() >= 2 {
        rows
    } else {
        Vec::new()
    }
}

#[derive(Debug, Deserialize)]
struct PartialTaskDto {
    #[serde(default)]
    title: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    due: String,
    #[serde(default)]
    priority: u8,
    #[serde(default)]
    recurrence: String,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    notebook: String,
}

/// Recovers valid task JSON objects even when a small local model hits `max_tokens`
/// and truncates the outer `{"tasks":[...]}` JSON mid-way.
pub fn extract_partial_json_tasks(
    raw: &str,
    default_notebook: &str,
    now: DateTime<Local>,
) -> Vec<DraftTaskItem> {
    let Some(tasks_key_idx) = raw.find("\"tasks\"") else {
        return Vec::new();
    };
    let tail = &raw[tasks_key_idx..];
    let Some(arr_start) = tail.find('[') else {
        return Vec::new();
    };
    let bytes = tail.as_bytes();
    let mut i = arr_start + 1;
    let mut out = Vec::new();

    while i < bytes.len() {
        while i < bytes.len() && bytes[i] != b'{' {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let obj_start = i;
        let mut depth = 0i32;
        let mut in_str = false;
        let mut escaped = false;
        let mut obj_end = None;
        while i < bytes.len() {
            let b = bytes[i];
            if in_str {
                if escaped {
                    escaped = false;
                } else if b == b'\\' {
                    escaped = true;
                } else if b == b'"' {
                    in_str = false;
                }
            } else if b == b'"' {
                in_str = true;
            } else if b == b'{' {
                depth += 1;
            } else if b == b'}' {
                depth -= 1;
                if depth == 0 {
                    obj_end = Some(i);
                    i += 1;
                    break;
                }
            }
            i += 1;
        }
        let Some(end_idx) = obj_end else {
            break;
        };
        let slice = &tail[obj_start..=end_idx];
        if let Ok(t) = serde_json::from_str::<PartialTaskDto>(slice) {
            let title = clean_markdown_line_noise(&t.title).trim().to_string();
            if title.is_empty() || is_technical_or_boilerplate_line(&title) || is_schema_placeholder(&title) {
                continue;
            }
            let due_at_ms = parse_flexible_due_string(&t.due, now);
            let due_label = due_at_ms.map(format_due_with_year).unwrap_or_default();
            let rec = match t.recurrence.trim().to_ascii_lowercase().as_str() {
                "daily" | "weekly" | "monthly" | "yearly" => t.recurrence.trim().to_ascii_lowercase(),
                _ => String::new(),
            };
            let notebook_name = if t.notebook.trim().is_empty() {
                default_notebook.to_string()
            } else {
                t.notebook.trim().to_string()
            };
            let tags: Vec<String> = t
                .tags
                .into_iter()
                .map(|s| s.trim().trim_start_matches('#').to_string())
                .filter(|s| !s.is_empty())
                .collect();
            out.push(DraftTaskItem {
                title,
                body: clean_markdown_line_noise(&t.body).trim().to_string(),
                due_at_ms,
                due_label,
                priority: t.priority.min(3),
                recurrence: rec,
                tags,
                notebook_name,
                selected: true,
            });
        }
    }
    deduplicate_draft_tasks(out)
}

/// Removes repeated draft tasks produced by small local model repetition loops.
pub fn deduplicate_draft_tasks(tasks: Vec<DraftTaskItem>) -> Vec<DraftTaskItem> {
    let mut seen: HashSet<(String, String)> = HashSet::new();
    let mut out = Vec::with_capacity(tasks.len());
    for item in tasks {
        let norm_title: String = item
            .title
            .to_lowercase()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if norm_title.is_empty() {
            continue;
        }
        let key = (norm_title, item.due_label.clone());
        if seen.insert(key) {
            out.push(item);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn strips_think_blocks_and_parses_md_table() {
        let raw = "<think>reasoning here</think>\n### Таблица\n| Название | Сумма |\n|---|---|\n| **Вода** | 120 |\n| Свет | 340 |";
        let clean = strip_think_blocks(raw);
        assert!(!clean.contains("reasoning"));
        let rows = parse_markdown_table_rows(&clean);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[1], vec!["Вода", "120"]);
    }

    #[test]
    fn recovers_truncated_json_tasks_and_deduplicates() {
        let now = Local.with_ymd_and_hms(2026, 12, 1, 10, 0, 0).unwrap();
        let raw = "{\"reply\":\"OK\",\"tasks\":[{\"title\":\"Оплатить ЖКХ\",\"due\":\"09.03.2027 09:00\"},{\"title\":\"Оплатить ЖКХ\",\"due\":\"09.03.2027 09:00\"},{\"title\":\"Обрезанн";
        let tasks = extract_partial_json_tasks(raw, "Задачи", now);
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].due_label, "09.03.2027 09:00");
    }
}
