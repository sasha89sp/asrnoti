use chrono::{DateTime, TimeZone, Utc};
use std::collections::BTreeMap;
use voicenote_core::{
    generate_joplin_id, is_valid_joplin_id, MarkupLanguage, Note, Notebook, Resource, SyncState,
};

#[derive(Debug, Clone)]
pub enum JoplinItem {
    Note(Note),
    Notebook(Notebook),
    Resource(Resource),
    Tag { id: String, title: String },
    NoteTag { note_id: String, tag_id: String },
}

fn ms_to_iso(ms: i64) -> String {
    Utc.timestamp_millis_opt(ms)
        .single()
        .unwrap_or_else(Utc::now)
        .format("%Y-%m-%dT%H:%M:%S%.3fZ")
        .to_string()
}

fn iso_to_ms(raw: &str) -> i64 {
    DateTime::parse_from_rfc3339(raw.trim())
        .map(|dt| dt.timestamp_millis())
        .or_else(|_| raw.trim().parse::<i64>())
        .unwrap_or_else(|_| Utc::now().timestamp_millis())
}

/// Serializes a `Notebook` to Joplin RAW (`type_: 2`) text format.
pub fn serialize_notebook_raw(nb: &Notebook) -> String {
    let mut out = format!("{}\n\n", nb.title.replace('\n', " "));
    out.push_str(&format!("id: {}\n", nb.id));
    out.push_str(&format!(
        "created_time: {}\n",
        ms_to_iso(nb.user_created_time)
    ));
    out.push_str(&format!(
        "updated_time: {}\n",
        ms_to_iso(nb.user_updated_time)
    ));
    out.push_str(&format!(
        "user_created_time: {}\n",
        ms_to_iso(nb.user_created_time)
    ));
    out.push_str(&format!(
        "user_updated_time: {}\n",
        ms_to_iso(nb.user_updated_time)
    ));
    out.push_str(&format!(
        "parent_id: {}\n",
        nb.parent_id.as_deref().unwrap_or("")
    ));
    out.push_str("type_: 2\n");
    out
}

/// Serializes a `Note` to Joplin RAW (`type_: 1`) text format preserving timestamps, tasks, HTML flag, and extra metadata.
pub fn serialize_note_raw(note: &Note) -> String {
    let body = if note.body_smart.is_empty() {
        &note.body_verbatim
    } else {
        &note.body_smart
    };
    let mut out = format!("{}\n\n{}\n\n", note.title.replace('\n', " "), body.trim_end());
    out.push_str(&format!("id: {}\n", note.id));
    out.push_str(&format!("parent_id: {}\n", note.folder_id));
    out.push_str(&format!(
        "created_time: {}\n",
        ms_to_iso(note.user_created_time)
    ));
    out.push_str(&format!(
        "updated_time: {}\n",
        ms_to_iso(note.user_updated_time)
    ));
    out.push_str(&format!(
        "user_created_time: {}\n",
        ms_to_iso(note.user_created_time)
    ));
    out.push_str(&format!(
        "user_updated_time: {}\n",
        ms_to_iso(note.user_updated_time)
    ));
    out.push_str(&format!("is_todo: {}\n", usize::from(note.is_todo)));
    out.push_str(&format!(
        "todo_completed: {}\n",
        note.todo_completed.unwrap_or(0)
    ));
    out.push_str(&format!("todo_due: {}\n", note.todo_due.unwrap_or(0)));
    if let Some(rep) = &note.todo_repeat {
        if !rep.trim().is_empty() {
            out.push_str(&format!("voicenote_todo_repeat: {}\n", rep.trim()));
        }
    }
    if note.todo_priority > 0 {
        out.push_str(&format!("voicenote_todo_priority: {}\n", note.todo_priority));
    }
    out.push_str(&format!(
        "markup_language: {}\n",
        note.markup_language as u8
    ));
    for (k, v) in &note.extra_meta {
        if !matches!(
            k.as_str(),
            "id" | "parent_id"
                | "type_"
                | "is_todo"
                | "markup_language"
                | "voicenote_todo_repeat"
                | "voicenote_todo_priority"
        ) {
            out.push_str(&format!("{k}: {v}\n"));
        }
    }
    out.push_str("type_: 1\n");
    out
}

/// Serializes a `Resource` attachment metadata file (`type_: 4`).
pub fn serialize_resource_raw(res: &Resource) -> String {
    let now = ms_to_iso(Utc::now().timestamp_millis());
    format!(
        "{}\n\nid: {}\nmime: {}\nfilename: {}\ncreated_time: {}\nupdated_time: {}\nfile_extension: {}\nsize: {}\ntype_: 4\n",
        res.title.replace('\n', " "),
        res.id,
        res.mime,
        res.filename,
        now,
        now,
        res.filename.rsplit('.').next().unwrap_or(""),
        res.size_bytes
    )
}

/// Serializes a `Tag` (`type_: 5`) and `NoteTag` (`type_: 6`) link.
pub fn serialize_tag_raw(tag_id: &str, title: &str) -> String {
    let now = ms_to_iso(Utc::now().timestamp_millis());
    format!(
        "{}\n\nid: {tag_id}\ncreated_time: {now}\nupdated_time: {now}\ntype_: 5\n",
        title.replace('\n', " ")
    )
}

pub fn serialize_note_tag_raw(note_tag_id: &str, note_id: &str, tag_id: &str) -> String {
    let now = ms_to_iso(Utc::now().timestamp_millis());
    format!(
        "\nid: {note_tag_id}\nnote_id: {note_id}\ntag_id: {tag_id}\ncreated_time: {now}\nupdated_time: {now}\ntype_: 6\n"
    )
}

/// Parses any Joplin RAW `.md` item (`type_: 1/2/4/5/6`) preserving original IDs, timestamps, HTML flag, and unknown fields.
pub fn parse_joplin_raw(content: &str) -> Option<JoplinItem> {
    let normalized = content.replace("\r\n", "\n");
    let lines: Vec<&str> = normalized.lines().collect();
    if lines.is_empty() {
        return None;
    }

    let mut meta_start = lines.len();
    for i in (0..lines.len()).rev() {
        let line = lines[i];
        if line.trim().is_empty() {
            if meta_start < lines.len() {
                break;
            }
            continue;
        }
        if is_meta_line(line) {
            meta_start = i;
        } else {
            break;
        }
    }

    let mut meta = BTreeMap::new();
    for line in &lines[meta_start..] {
        if let Some((k, v)) = line.split_once(':') {
            meta.insert(k.trim().to_string(), v.trim().to_string());
        }
    }

    let item_type: u8 = meta.get("type_")?.parse().ok()?;
    let id = meta
        .get("id")
        .filter(|s| is_valid_joplin_id(s))
        .cloned()
        .unwrap_or_else(generate_joplin_id);

    let content_lines = &lines[..meta_start];
    let title = content_lines
        .first()
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    let body = if content_lines.len() > 1 {
        content_lines[1..].join("\n").trim().to_string()
    } else {
        String::new()
    };

    let created_ms = meta
        .get("user_created_time")
        .or_else(|| meta.get("created_time"))
        .map(|s| iso_to_ms(s))
        .unwrap_or_else(|| Utc::now().timestamp_millis());
    let updated_ms = meta
        .get("user_updated_time")
        .or_else(|| meta.get("updated_time"))
        .map(|s| iso_to_ms(s))
        .unwrap_or(created_ms);

    match item_type {
        1 => {
            let folder_id = meta.get("parent_id").cloned().unwrap_or_default();
            let markup = if meta.get("markup_language").map(String::as_str) == Some("2") {
                MarkupLanguage::Html
            } else {
                MarkupLanguage::Markdown
            };
            let is_todo = meta.get("is_todo").map(String::as_str) == Some("1");
            let todo_completed = meta
                .get("todo_completed")
                .and_then(|v| v.parse::<i64>().ok())
                .filter(|&v| v > 0);
            let todo_due = meta
                .get("todo_due")
                .and_then(|v| v.parse::<i64>().ok())
                .filter(|&v| v > 0);
            let todo_repeat = meta
                .get("voicenote_todo_repeat")
                .filter(|s| !s.is_empty())
                .cloned();
            let todo_priority = meta
                .get("voicenote_todo_priority")
                .and_then(|v| v.parse::<u8>().ok())
                .map(|p| p.min(3))
                .unwrap_or(0);
            let mut extra_meta = BTreeMap::new();
            for (k, v) in meta {
                if !matches!(
                    k.as_str(),
                    "id" | "parent_id"
                        | "created_time"
                        | "updated_time"
                        | "user_created_time"
                        | "user_updated_time"
                        | "is_todo"
                        | "todo_completed"
                        | "todo_due"
                        | "voicenote_todo_repeat"
                        | "voicenote_todo_priority"
                        | "markup_language"
                        | "type_"
                ) {
                    extra_meta.insert(k, v);
                }
            }
            Some(JoplinItem::Note(Note {
                id,
                folder_id,
                title: if title.is_empty() {
                    "Без названия".into()
                } else {
                    title
                },
                body_smart: body,
                body_verbatim: String::new(),
                markup_language: markup,
                is_todo,
                todo_completed,
                todo_due,
                todo_repeat,
                todo_priority,
                is_starred: false,
                is_trashed: false,
                trashed_at: None,
                is_conflict: false,
                sync_state: SyncState::PendingUpload,
                stt_status: voicenote_core::SttStatus::Ready,
                audio_duration_secs: 0,
                audio_blob_id: None,
                tags: Vec::new(),
                resources: Vec::new(),
                source_note_ids: Vec::new(),
                user_created_time: created_ms,
                user_updated_time: updated_ms,
                extra_meta,
                rev: 1,
                seq: 1,
            }))
        }
        2 => {
            let parent_id = meta.get("parent_id").filter(|s| !s.is_empty()).cloned();
            Some(JoplinItem::Notebook(Notebook {
                id,
                parent_id,
                title: if title.is_empty() {
                    "Блокнот".into()
                } else {
                    title
                },
                is_default_voice: false,
                is_default_tasks: false,
                user_created_time: created_ms,
                user_updated_time: updated_ms,
                rev: 1,
                seq: 1,
            }))
        }
        4 => Some(JoplinItem::Resource(Resource {
            id,
            title: title.clone(),
            mime: meta
                .get("mime")
                .cloned()
                .unwrap_or_else(|| "application/octet-stream".into()),
            filename: meta
                .get("filename")
                .filter(|s| !s.is_empty())
                .cloned()
                .unwrap_or(title),
            size_bytes: meta
                .get("size")
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0),
            encrypted_blob_path: String::new(),
        })),
        5 => Some(JoplinItem::Tag { id, title }),
        6 => Some(JoplinItem::NoteTag {
            note_id: meta.get("note_id").cloned().unwrap_or_default(),
            tag_id: meta.get("tag_id").cloned().unwrap_or_default(),
        }),
        _ => None,
    }
}

fn is_meta_line(line: &str) -> bool {
    let Some((key, _)) = line.split_once(':') else {
        return false;
    };
    !key.is_empty()
        && key
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_joplin_note_and_preserves_html_and_ids() {
        let mut note = Note::new_text(generate_joplin_id(), "Веб-клиппинг", true);
        note.markup_language = MarkupLanguage::Html;
        note.todo_repeat = Some("daily".into());
        note.todo_priority = 3;
        note.body_smart = "<p>Контент <b>HTML</b> со ссылкой [другая](:/0123456789abcdef0123456789abcdef)</p>".into();
        note.extra_meta.insert("source_url".into(), "https://example.org".into());

        let raw = serialize_note_raw(&note);
        let parsed = parse_joplin_raw(&raw).unwrap();
        let JoplinItem::Note(restored) = parsed else {
            panic!("expected note");
        };
        assert_eq!(restored.id, note.id);
        assert_eq!(restored.markup_language, MarkupLanguage::Html);
        assert!(restored.is_todo);
        assert_eq!(restored.todo_repeat.as_deref(), Some("daily"));
        assert_eq!(restored.todo_priority, 3);
        assert_eq!(
            restored.extra_meta.get("source_url").map(String::as_str),
            Some("https://example.org")
        );
    }
}
