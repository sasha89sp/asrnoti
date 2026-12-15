use crate::ai_studio::AiTargetKind;

/// Splits `<think>...</think>` or `<thought>...</thought>` reasoning blocks
/// (e.g., from Qwen 3.5 / DeepSeek / thinking models) out of assistant replies.
/// Supports both completed and in-flight streaming responses.
pub fn extract_thinking_segments(raw: &str) -> (String, String) {
    let mut thinking_parts: Vec<String> = Vec::new();
    let mut answer = String::with_capacity(raw.len());
    let mut rest = raw;

    while !rest.is_empty() {
        let lower = rest.to_ascii_lowercase();
        let open_match = find_earliest_open_tag(&lower);
        let Some((open_idx, open_len, close_tag)) = open_match else {
            answer.push_str(rest);
            break;
        };
        answer.push_str(&rest[..open_idx]);
        let after_open = &rest[open_idx + open_len..];
        let after_lower = after_open.to_ascii_lowercase();
        if let Some(close_idx) = after_lower.find(close_tag) {
            let chunk = after_open[..close_idx].trim();
            if !chunk.is_empty() {
                thinking_parts.push(chunk.to_string());
            }
            rest = &after_open[close_idx + close_tag.len()..];
        } else {
            let chunk = after_open.trim();
            if !chunk.is_empty() {
                thinking_parts.push(chunk.to_string());
            }
            break;
        }
    }

    (thinking_parts.join("\n\n"), answer.trim().to_string())
}

fn find_earliest_open_tag(lower: &str) -> Option<(usize, usize, &'static str)> {
    let tags: [(&str, &str); 2] = [("<think>", "</think>"), ("<thought>", "</thought>")];
    let mut best: Option<(usize, usize, &'static str)> = None;
    for (open, close) in tags {
        if let Some(idx) = lower.find(open) {
            if best.map(|(b, _, _)| idx < b).unwrap_or(true) {
                best = Some((idx, open.len(), close));
            }
        }
    }
    best
}

/// Builds a compact, human-readable action title for an inline `ToolCallCard` in AI Studio.
pub fn summarize_tool_call(
    has_note_md: bool,
    table_rows_count: usize,
    tasks_count: usize,
    has_formula: bool,
    target: AiTargetKind,
) -> String {
    if tasks_count > 0 && target == AiTargetKind::Tasks {
        return format!("Создать задач: {tasks_count}");
    }
    if table_rows_count > 0 && matches!(target, AiTargetKind::ActiveSheet | AiTargetKind::NewSheet) {
        return if target == AiTargetKind::NewSheet {
            format!("Создать новый лист (строк: {table_rows_count})")
        } else {
            format!("Обновить таблицу (строк: {table_rows_count})")
        };
    }
    if has_formula {
        return "Вставить формулу в активную ячейку".into();
    }
    if has_note_md {
        return match target {
            AiTargetKind::ActiveNoteReplace => "Обновить текст заметки".into(),
            AiTargetKind::ActiveNoteFragment => "Заменить выделенный фрагмент".into(),
            AiTargetKind::ActiveNoteAppend => "Дополнить заметку в конец".into(),
            AiTargetKind::NewNote => "Создать новую заметку".into(),
            AiTargetKind::Tasks => "Создать задачи".into(),
            AiTargetKind::ActiveSheet => "Обновить активный лист".into(),
            AiTargetKind::NewSheet => "Создать новый лист".into(),
            AiTargetKind::CodingWorkspace => "Правки кода в проекте".into(),
        };
    }
    if tasks_count > 0 {
        return format!("Создать задач: {tasks_count}");
    }
    if table_rows_count > 0 {
        return format!("Добавить строки в таблицу ({table_rows_count})");
    }
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_completed_and_streaming_think_tags() {
        let (th, ans) = extract_thinking_segments("<think>Шаг 1\nШаг 2</think>\nГотовый ответ");
        assert_eq!(th, "Шаг 1\nШаг 2");
        assert_eq!(ans, "Готовый ответ");

        let (th2, ans2) = extract_thinking_segments("<think>Думаю над задачей...");
        assert_eq!(th2, "Думаю над задачей...");
        assert_eq!(ans2, "");
    }
}
