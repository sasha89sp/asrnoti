use crate::action_history_controller::record_notes_action;
use crate::controller::refresh;
use crate::editor_controller::duplicate_note_by_id;
use crate::state::{AppState, PendingUndo};
use crate::todo_scheduler::sync_note_alarm_to_os;
use chrono::Utc;
use slint::Weak;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use voicenote_core::{generate_joplin_id, Note, NoteVariant, Resource};
use voicenote_infra::{resolve_confined_path, write_atomic};
use voicenote_ui::MainWindow;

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
    let source_ids: Vec<String> = selected.iter().map(|n| n.id.clone()).collect();
    let mut combined = Note::new_text(s.default_folder_id(), format!("Объединённая заметка ({} шт.)", selected.len()), false);
    let mut body = String::new();
    for n in &selected {
        body.push_str(&format!("## {}\n{}\n\n", n.title, n.body_smart.trim()));
    }
    combined.body_smart = body;
    combined.source_note_ids = source_ids.clone();
    let id = combined.id.clone();
    let combined_snap = combined.clone();
    let _ = s.store.upsert_note(combined);

    let trash_originals = s.config.trash_originals_on_merge;
    let mut before_snaps = Vec::new();
    let mut after_snaps = vec![combined_snap];
    if trash_originals {
        let now = Utc::now().timestamp_millis();
        for mut src in selected {
            before_snaps.push(src.clone());
            src.is_trashed = true;
            src.trashed_at = Some(now);
            src.touch();
            sync_note_alarm_to_os(&src);
            after_snaps.push(src.clone());
            let _ = s.store.upsert_note(src);
        }
    }

    for n in &before_snaps {
        crate::history_sync::push_note_local_snapshot(s, n);
    }
    let count = source_ids.len();
    record_notes_action(s, format!("Объединено заметок ({count})"), before_snaps, after_snaps, vec![id.clone()]);
    s.selected_note_id = Some(id);
    s.checked_ids.clear();
    s.mark_note_mutated();
    if trash_originals {
        s.push_log(format!("Заметки объединены; исходники ({count} шт.) перенесены в корзину"));
        s.set_toast(format!("Заметки объединены · исходники ({count}) в корзине"), Some(PendingUndo::RestoreTrash(source_ids)));
    } else {
        s.set_toast("Заметки объединены", None);
    }
}

fn trash_notes_by_ids(s: &mut AppState, ids: Vec<String>, action_label: String, toast: String) {
    if ids.is_empty() { return; }
    let now = Utc::now().timestamp_millis();
    let (mut before, mut after) = (Vec::new(), Vec::new());
    for mut n in s.store.list_notes() {
        if ids.contains(&n.id) {
            before.push(n.clone());
            n.is_trashed = true;
            n.trashed_at = Some(now);
            n.touch();
            sync_note_alarm_to_os(&n);
            after.push(n.clone());
            let _ = s.store.upsert_note(n);
        }
    }
    for b in &before { crate::history_sync::push_note_local_snapshot(s, b); }
    record_notes_action(s, action_label, before, after, vec![]);
    s.mark_note_mutated();
    s.set_toast(toast, Some(PendingUndo::RestoreTrash(ids)));
}

pub fn batch_trash_checked(s: &mut AppState) {
    let ids: Vec<String> = s.checked_ids.iter().cloned().collect();
    let count = ids.len();
    if count == 0 { return; }
    s.checked_ids.clear();
    trash_notes_by_ids(s, ids, format!("В корзину ({count} шт.)"), format!("Перенесено в корзину: {count} шт."));
}

pub fn trash_summary_sources(s: &mut AppState) {
    let Some(summary) = s.selected_note() else { return };
    let ids = summary.source_note_ids.clone();
    let count = ids.len();
    if count == 0 { return; }
    s.push_log(format!("Исходники сводки ({count} шт.) перенесены в корзину"));
    trash_notes_by_ids(s, ids, format!("Исходники сводки в корзину ({count})"), format!("Исходники ({count} шт.) убраны в корзину"));
}

pub fn batch_move_checked(s: &mut AppState, folder_id: &str) {
    let ids: Vec<String> = s.checked_ids.iter().cloned().collect();
    if ids.is_empty() || folder_id.trim().is_empty() { return; }
    let (mut before, mut after) = (Vec::new(), Vec::new());
    for mut n in s.store.list_notes() {
        if ids.contains(&n.id) {
            before.push(n.clone());
            n.folder_id = folder_id.to_string();
            n.is_trashed = false;
            n.trashed_at = None;
            n.touch();
            sync_note_alarm_to_os(&n);
            after.push(n.clone());
            let _ = s.store.upsert_note(n);
        }
    }
    for b in &before { crate::history_sync::push_note_local_snapshot(s, b); }
    let moved = after.len();
    record_notes_action(s, format!("Перенос заметок ({moved})"), before, after, vec![]);
    s.checked_ids.clear();
    s.mark_note_mutated();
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
    let (mut before, mut after) = (Vec::new(), Vec::new());
    for mut n in s.store.list_notes() {
        if ids.contains(&n.id) && !n.tags.iter().any(|t| t.eq_ignore_ascii_case(&tag)) {
            before.push(n.clone());
            n.tags.push(tag.clone());
            n.touch();
            after.push(n.clone());
            let _ = s.store.upsert_note(n);
        }
    }
    for b in &before { crate::history_sync::push_note_local_snapshot(s, b); }
    let updated = after.len();
    record_notes_action(s, format!("Тег #{tag} ({updated} шт.)"), before, after, vec![]);
    s.checked_ids.clear();
    s.mark_note_mutated();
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
    let before = note.clone();
    crate::history_sync::push_note_local_snapshot(s, &before);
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
    let after = note.clone();
    let _ = s.store.upsert_note(note);
    record_notes_action(s, format!("Вложение «{filename}»"), vec![before], vec![after], vec![]);
    s.mark_note_mutated();
    s.push_log(format!("Прикреплён файл: {filename}"));
    s.set_toast(format!("Прикреплён: {filename}"), None);
}

pub fn export_note_markdown(s: &mut AppState, note_id: Option<&str>) {
    let note = match note_id {
        Some(id) => s.store.list_notes().into_iter().find(|n| n.id == id),
        None => s.selected_note(),
    };
    let Some(note) = note else {
        s.set_toast("Нет заметки для экспорта", None);
        return;
    };
    let safe_name: String = note
        .title
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' || c == ' ' { c } else { '_' })
        .collect::<String>()
        .trim()
        .replace(' ', "_");
    let fname = format!("{}.md", if safe_name.is_empty() { &note.id } else { &safe_name });
    let chosen = voicenote_platform::pick_save_file(
        "Экспорт заметки в Markdown (.md)",
        &fname,
        "Markdown (*.md)",
        "*.md",
        "md",
    );
    let dest: PathBuf = match chosen {
        Some(p) => p,
        None if cfg!(target_os = "windows") => return,
        None => s.platform.paths().backups_dir.join("markdown_export").join(&fname),
    };
    if let Some(parent) = dest.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let tags_line = if note.tags.is_empty() {
        String::new()
    } else {
        format!(
            "Теги: {}\n\n",
            note.tags.iter().map(|t| format!("#{t}")).collect::<Vec<_>>().join(" ")
        )
    };
    let content = format!("# {}\n\n{tags_line}{}", note.title, note.body_smart);
    match std::fs::write(&dest, content) {
        Ok(()) => {
            s.push_log(format!("Экспортирована заметка: {}", dest.display()));
            if cfg!(target_os = "android") {
                let src_str = dest.to_string_lossy().to_string();
                if voicenote_platform::android::trigger_android_saf_save(
                    &src_str,
                    &fname,
                    "text/markdown",
                ) {
                    s.set_toast("Выберите папку Android для сохранения .md", None);
                    return;
                }
            }
            s.set_toast(
                format!(
                    "Сохранено в {}",
                    dest.file_name().and_then(|n| n.to_str()).unwrap_or(&fname)
                ),
                None,
            );
        }
        Err(err) => s.set_toast(format!("Ошибка экспорта .md: {err}"), None),
    }
}

pub fn open_resource_by_id(s: &mut AppState, res_id: &str) -> bool {
    let found = s
        .selected_note()
        .and_then(|n| n.resources.into_iter().find(|r| r.id == res_id))
        .or_else(|| {
            s.store
                .list_notes()
                .into_iter()
                .flat_map(|n| n.resources.into_iter())
                .find(|r| r.id == res_id)
        });
    let Some(res) = found else {
        return false;
    };
    if res.encrypted_blob_path.is_empty() {
        s.set_toast("Файл вложения отсутствует на диске", None);
        return true;
    }
    let blobs_dir = s.platform.paths().blobs_dir.clone();
    let Ok(blob_path) = resolve_confined_path(&blobs_dir, Path::new(&res.encrypted_blob_path)) else {
        s.set_toast("Некорректный путь вложения", None);
        return true;
    };
    let Ok(raw) = std::fs::read(&blob_path) else {
        s.set_toast("Не удалось прочитать вложение", None);
        return true;
    };
    let plain = match s.vault_manager.vault() {
        Some(v) => v.decrypt_bytes(&raw).unwrap_or(raw),
        None => raw,
    };
    let safe_name: String = res
        .filename
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | ' ') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let clean_name = if safe_name.trim().is_empty() {
        format!("{}.bin", res.id)
    } else {
        safe_name
    };
    let preview_dir = std::env::temp_dir().join("voicenote_preview");
    let _ = std::fs::create_dir_all(&preview_dir);
    let tmp_path = preview_dir.join(&clean_name);
    if let Err(err) = std::fs::write(&tmp_path, &plain) {
        s.set_toast(format!("Ошибка распаковки вложения: {err}"), None);
        return true;
    }
    if cfg!(target_os = "android") {
        let src_str = tmp_path.to_string_lossy().to_string();
        if voicenote_platform::android::trigger_android_saf_save(&src_str, &clean_name, &res.mime) {
            s.set_toast(format!("Сохранение вложения: {}", res.filename), None);
        } else {
            s.set_toast("Не удалось открыть Android SAF для вложения", None);
        }
    } else {
        match voicenote_platform::open_file_in_shell(&tmp_path) {
            Ok(()) => {
                s.push_log(format!("Открыто вложение: {}", res.filename));
                s.set_toast(format!("Открыто: {}", res.filename), None);
            }
            Err(err) => s.set_toast(format!("Ошибка открытия файла: {err}"), None),
        }
    }
    true
}

pub fn share_selected_note(s: &mut AppState) {
    let Some(note) = s.selected_note() else {
        s.set_toast("Нет выбранной заметки", None);
        return;
    };
    let body = match s.note_variant {
        NoteVariant::Smart => &note.body_smart,
        NoteVariant::Verbatim => &note.body_verbatim,
    };
    match voicenote_platform::share_text_os(&note.title, body) {
        Ok(()) => {
            if cfg!(target_os = "android") {
                s.set_toast("Открыто системное меню «Поделиться»", None);
            } else {
                s.set_toast("Заметка скопирована для отправки", None);
            }
        }
        Err(err) => s.set_toast(format!("Ошибка отправки: {err}"), None),
    }
}

pub fn handle_note_quick_action(
    st: &Arc<Mutex<AppState>>,
    weak: &Weak<MainWindow>,
    note_id: &str,
    action: &str,
) {
    match action {
        "star" => {
            if let Ok(mut s) = st.lock() {
                if let Some(mut note) = s.store.list_notes().into_iter().find(|n| n.id == note_id) {
                    let before = note.clone();
                    crate::history_sync::push_note_local_snapshot(&mut s, &before);
                    note.is_starred = !note.is_starred;
                    note.touch();
                    let after = note.clone();
                    let _ = s.store.upsert_note(note);
                    record_notes_action(&mut s, "Избранное", vec![before], vec![after], vec![]);
                    s.mark_note_mutated();
                }
            }
            refresh(st, weak);
        }
        "duplicate" => {
            if let Ok(mut s) = st.lock() {
                duplicate_note_by_id(&mut s, Some(note_id));
            }
            refresh(st, weak);
        }
        "copy_link" => {
            if let Ok(mut s) = st.lock() {
                if let Some(note) = s.store.list_notes().into_iter().find(|n| n.id == note_id) {
                    let link = note.internal_link();
                    let _ = voicenote_platform::copy_text_to_clipboard(&link);
                    s.set_toast(format!("Скопировано: {link}"), None);
                }
            }
            refresh(st, weak);
        }
        "export_md" => {
            if let Ok(mut s) = st.lock() {
                export_note_markdown(&mut s, Some(note_id));
            }
            refresh(st, weak);
        }
        "open_move" => {
            if let Ok(mut s) = st.lock() {
                s.pending_note_move_id = Some(note_id.to_string());
            }
            if let Some(w) = weak.upgrade() {
                w.set_batch_modal_mode("move".into());
                w.set_batch_modal_open(true);
            }
            refresh(st, weak);
        }
        "restore" => {
            if let Ok(mut s) = st.lock() {
                if let Some(mut note) = s.store.list_notes().into_iter().find(|n| n.id == note_id) {
                    let before = note.clone();
                    crate::history_sync::push_note_local_snapshot(&mut s, &before);
                    note.is_trashed = false;
                    note.trashed_at = None;
                    note.touch();
                    sync_note_alarm_to_os(&note);
                    let after = note.clone();
                    let _ = s.store.upsert_note(note);
                    record_notes_action(&mut s, format!("Восстановлено: «{}»", before.title), vec![before], vec![after], vec![]);
                    s.mark_note_mutated();
                    s.set_toast("Заметка восстановлена из корзины", None);
                }
            }
            refresh(st, weak);
        }
        "trash" => {
            if let Ok(mut s) = st.lock() {
                if let Some(mut note) = s.store.list_notes().into_iter().find(|n| n.id == note_id) {
                    let before = note.clone();
                    crate::history_sync::push_note_local_snapshot(&mut s, &before);
                    note.is_trashed = !note.is_trashed;
                    note.trashed_at = note.is_trashed.then(|| Utc::now().timestamp_millis());
                    let trashed = note.is_trashed;
                    note.touch();
                    sync_note_alarm_to_os(&note);
                    let after = note.clone();
                    let _ = s.store.upsert_note(note);
                    let lbl = if trashed { format!("В корзину: «{}»", before.title) } else { format!("Восстановлено: «{}»", before.title) };
                    record_notes_action(&mut s, lbl, vec![before], vec![after], vec![]);
                    s.mark_note_mutated();
                    if trashed {
                        s.set_toast("Заметка перенесена в корзину", Some(PendingUndo::RestoreTrash(vec![note_id.to_string()])));
                    } else {
                        s.set_toast("Заметка восстановлена", None);
                    }
                }
            }
            refresh(st, weak);
        }
        "toggle_done" => {
            if let Ok(mut s) = st.lock() { crate::todo_scheduler::complete_task_by_id(&mut s, note_id); }
            refresh(st, weak);
        }
        _ => {}
    }
}
