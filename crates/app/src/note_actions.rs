use crate::state::{AppState, PendingUndo};
use chrono::Utc;
use std::path::Path;
use voicenote_core::{generate_joplin_id, Note, Resource};
use voicenote_infra::write_atomic;

pub fn batch_merge_checked(s: &mut AppState) {
    let selected: Vec<Note> = s
        .store
        .list_notes()
        .into_iter()
        .filter(|n| s.checked_ids.contains(&n.id))
        .collect();
    if selected.len() < 2 {
        s.set_toast("Выберите минимум 2 заметки для объединения", None);
        return;
    }
    let mut combined = Note::new_text(
        s.default_folder_id(),
        format!("Объединённая заметка ({} шт.)", selected.len()),
        false,
    );
    let mut body = String::new();
    for n in &selected {
        body.push_str(&format!("## {}\n{}\n\n", n.title, n.body_smart.trim()));
    }
    combined.body_smart = body;
    let id = combined.id.clone();
    let _ = s.store.upsert_note(combined);
    s.selected_note_id = Some(id);
    s.checked_ids.clear();
    s.set_toast("Заметки объединены", None);
}

pub fn batch_trash_checked(s: &mut AppState) {
    let ids: Vec<String> = s.checked_ids.iter().cloned().collect();
    if ids.is_empty() {
        return;
    }
    let now = Utc::now().timestamp_millis();
    for mut n in s.store.list_notes() {
        if ids.contains(&n.id) {
            n.is_trashed = true;
            n.trashed_at = Some(now);
            n.touch();
            let _ = s.store.upsert_note(n);
        }
    }
    let count = ids.len();
    s.checked_ids.clear();
    s.set_toast(
        format!("Перенесено в корзину: {count} шт."),
        Some(PendingUndo::RestoreTrash(ids)),
    );
}

pub fn trash_summary_sources(s: &mut AppState) {
    let Some(summary) = s.selected_note() else {
        return;
    };
    if summary.source_note_ids.is_empty() {
        return;
    }
    let ids = summary.source_note_ids.clone();
    let now = Utc::now().timestamp_millis();
    for mut n in s.store.list_notes() {
        if ids.contains(&n.id) {
            n.is_trashed = true;
            n.trashed_at = Some(now);
            n.touch();
            let _ = s.store.upsert_note(n);
        }
    }
    let count = ids.len();
    s.push_log(format!("Исходники сводки ({count} шт.) перенесены в корзину"));
    s.set_toast(
        format!("Исходники ({count} шт.) убраны в корзину"),
        Some(PendingUndo::RestoreTrash(ids)),
    );
}

pub fn batch_move_checked(s: &mut AppState, folder_id: &str) {
    let ids: Vec<String> = s.checked_ids.iter().cloned().collect();
    if ids.is_empty() || folder_id.trim().is_empty() {
        return;
    }
    let mut moved = 0usize;
    for mut n in s.store.list_notes() {
        if ids.contains(&n.id) {
            n.folder_id = folder_id.to_string();
            n.touch();
            if s.store.upsert_note(n).is_ok() {
                moved += 1;
            }
        }
    }
    s.checked_ids.clear();
    s.push_log(format!("Перенесено заметок в блокнот: {moved}"));
    s.set_toast(format!("Перенесено заметок: {moved}"), None);
}

pub fn batch_add_tag_checked(s: &mut AppState, raw_tag: &str) {
    let tag = raw_tag.trim().trim_start_matches('#').to_string();
    let ids: Vec<String> = s.checked_ids.iter().cloned().collect();
    if ids.is_empty() || tag.is_empty() {
        s.set_toast("Введите название тега", None);
        return;
    }
    let mut updated = 0usize;
    for mut n in s.store.list_notes() {
        if ids.contains(&n.id) && !n.tags.iter().any(|t| t.eq_ignore_ascii_case(&tag)) {
            n.tags.push(tag.clone());
            n.touch();
            if s.store.upsert_note(n).is_ok() {
                updated += 1;
            }
        }
    }
    s.checked_ids.clear();
    s.push_log(format!("Тег #{tag} добавлен к заметкам: {updated}"));
    s.set_toast(format!("Добавлен тег #{tag} ({updated} шт.)"), None);
}

pub fn attach_file_to_selected(s: &mut AppState, path: &Path) {
    const MAX_ATTACH_BYTES: u64 = 25 * 1024 * 1024;
    let Some(mut note) = s.selected_note() else {
        s.set_toast("Сначала выберите заметку", None);
        return;
    };
    let Ok(meta) = std::fs::metadata(path) else {
        s.set_toast("Не удалось прочитать файл", None);
        return;
    };
    if !meta.is_file() || meta.len() > MAX_ATTACH_BYTES {
        s.set_toast("Файл превышает лимит 25 МБ", None);
        return;
    }
    let Ok(bytes) = std::fs::read(path) else {
        s.set_toast("Ошибка чтения файла", None);
        return;
    };
    let filename = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("attachment.bin")
        .to_string();
    let res_id = generate_joplin_id();
    let blob_name = format!("res_{res_id}.enc");
    let dest = s.platform.paths().blobs_dir.join(&blob_name);
    let stored = match s.vault_manager.vault() {
        Some(v) => match v.encrypt_bytes(&bytes) {
            Ok(enc) => enc,
            Err(err) => {
                s.set_toast(format!("Ошибка шифрования вложения: {err}"), None);
                return;
            }
        },
        None => bytes,
    };
    if let Err(err) = write_atomic(&dest, &stored) {
        s.set_toast(format!("Ошибка сохранения вложения: {err}"), None);
        return;
    }
    let mime = match path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase()
        .as_str()
    {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "pdf" => "application/pdf",
        "txt" | "md" => "text/plain",
        "wav" => "audio/wav",
        "ogg" => "audio/ogg",
        "mp3" => "audio/mpeg",
        _ => "application/octet-stream",
    };
    note.resources.push(Resource {
        id: res_id.clone(),
        title: filename.clone(),
        mime: mime.into(),
        filename: filename.clone(),
        size_bytes: meta.len(),
        encrypted_blob_path: blob_name,
    });
    if !note.body_smart.ends_with('\n') && !note.body_smart.is_empty() {
        note.body_smart.push('\n');
    }
    note.body_smart.push_str(&format!("\n[{filename}](:/{res_id})\n"));
    note.touch();
    let _ = s.store.upsert_note(note);
    s.push_log(format!("Прикреплён файл: {filename}"));
    s.set_toast(format!("Прикреплён: {filename}"), None);
}
