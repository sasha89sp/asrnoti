use crate::action_history_controller::{record_notebooks_action, record_notes_action};
use crate::state::AppState;
use chrono::Utc;
use slint::ComponentHandle;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use voicenote_core::{
    apply_auto_list_continuation, apply_markdown_action_at, estimate_byte_offset_from_cursor_px,
    estimate_edit_cursor, find_closest_occurrence, format_markdown_selection, generate_joplin_id,
    replace_all_in_note, toggle_markdown_checkbox_at_line, MarkdownAction, NoteRevision,
    NoteVariant, Notebook,
};
use voicenote_ui::MainWindow;

const MD_SEL_SENTINEL: &str = "\u{200B}__VN_MD_NO_SELECTION__\u{200B}";

pub fn select_note(s: &mut AppState, note_id: &str) {
    if let Some(prev) = s.selected_note_id.clone() {
        if prev != note_id && s.cursor_memory.get(&prev).is_none() {
            let end_pos = s.selected_note().map(|n| n.body_smart.len()).unwrap_or(0);
            s.cursor_memory.save(&prev, end_pos, 0.0);
        }
    }
    s.selected_note_id = Some(note_id.to_string());
    s.last_undo_snapshot_at = None;
    crate::history_sync::ensure_note_undo_loaded(s, note_id);
}

pub fn duplicate_note_by_id(s: &mut AppState, note_id: Option<&str>) {
    let target = match note_id {
        Some(id) => s.store.list_notes().into_iter().find(|n| n.id == id),
        None => s.selected_note(),
    };
    let Some(mut copy) = target else {
        return;
    };
    copy.id = generate_joplin_id();
    copy.title = format!("{} (копия)", copy.title);
    copy.user_created_time = Utc::now().timestamp_millis();
    copy.touch();
    let new_id = copy.id.clone();
    let copy_snap = copy.clone();
    let _ = s.store.upsert_note(copy);
    s.selected_note_id = Some(new_id.clone());
    record_notes_action(s, format!("Копия «{}»", copy_snap.title), vec![], vec![copy_snap], vec![new_id]);
    s.mark_note_mutated();
    s.set_toast("Копия заметки создана", None);
}

pub fn save_folder(
    s: &mut AppState,
    name: String,
    parent_id: Option<String>,
    editing_existing: bool,
) {
    let clean = name.trim();
    if clean.is_empty() {
        s.set_toast("Введите название блокнота", None);
        return;
    }
    if editing_existing {
        if let Some(fid) = s.active_folder.clone() {
            let clean_parent = parent_id.filter(|p| !p.trim().is_empty() && p != &fid);
            if let Some(mut nb) = s.store.list_notebooks().into_iter().find(|n| n.id == fid) {
                let before_nb = nb.clone();
                nb.title = clean.to_string();
                nb.parent_id = clean_parent;
                nb.user_updated_time = Utc::now().timestamp_millis();
                nb.seq = nb.seq.saturating_add(1);
                let after_nb = nb.clone();
                if s.store.upsert_notebook(nb).is_ok() {
                    record_notebooks_action(s, format!("Блокнот «{clean}»"), vec![before_nb], vec![after_nb], vec![], vec![]);
                    s.mark_note_mutated();
                    s.push_log(format!("Блокнот обновлён: «{clean}»"));
                    s.set_toast(format!("Обновлено: «{clean}»"), None);
                }
            }
        }
    } else {
        let chosen_parent = parent_id
            .filter(|p| !p.trim().is_empty())
            .or_else(|| s.active_folder.clone());
        let nb = Notebook::new(clean, chosen_parent, false);
        let nb_id = nb.id.clone();
        let nb_snap = nb.clone();
        let _ = s.store.upsert_notebook(nb);
        record_notebooks_action(s, format!("Создан блокнот «{clean}»"), vec![], vec![nb_snap], vec![nb_id], vec![]);
        s.mark_note_mutated();
        s.push_log(format!("Создан блокнот «{clean}»"));
        s.set_toast(format!("Блокнот «{clean}» создан"), None);
    }
}

fn set_default_folder_kind(s: &mut AppState, for_tasks: bool) {
    if let Some(fid) = s.active_folder.clone() {
        let before = s.store.list_notebooks();
        let ok = if for_tasks { s.store.set_default_tasks_notebook(&fid) } else { s.store.set_default_voice_notebook(&fid) };
        if ok.is_ok() {
            let after = s.store.list_notebooks();
            let label = if for_tasks { "Папка задач по умолчанию" } else { "Папка диктовок по умолчанию" };
            record_notebooks_action(s, label, before, after, vec![], vec![]);
            s.mark_note_mutated();
            s.push_log(label);
            s.set_toast(format!("{label} обновлена"), None);
        }
    }
}

pub fn set_active_folder_default(s: &mut AppState) { set_default_folder_kind(s, false); }

pub fn set_active_folder_default_tasks(s: &mut AppState) { set_default_folder_kind(s, true); }

pub fn delete_active_folder(s: &mut AppState) {
    if let Some(fid) = s.active_folder.clone() {
        let before_nb = s.store.list_notebooks().into_iter().find(|n| n.id == fid);
        match s.store.delete_notebook(&fid) {
            Ok(()) => {
                if let Some(nb) = before_nb {
                    let lbl = format!("Удалён блокнот «{}»", nb.title);
                    record_notebooks_action(s, lbl, vec![nb], vec![], vec![], vec![fid]);
                }
                s.active_folder = None;
                s.mark_note_mutated();
                s.push_log("Блокнот удалён");
                s.set_toast("Блокнот удалён", None);
            }
            Err(err) => s.set_toast(err.to_string(), None),
        }
    }
}

pub fn snapshot_selected_revision(s: &mut AppState, origin: &str) {
    if let Some(note) = s.selected_note() {
        let rev = NoteRevision {
            id: generate_joplin_id(),
            note_id: note.id,
            title: note.title,
            body: note.body_smart,
            created_at: Utc::now().timestamp_millis(),
            origin: origin.to_string(),
        };
        let _ = s.store.add_revision(rev);
    }
}

pub fn restore_revision(s: &mut AppState, rev_id: &str) {
    let Some(mut note) = s.selected_note() else { return };
    let revisions = s.store.list_revisions(&note.id);
    let Some(target) = revisions.into_iter().find(|r| r.id == rev_id) else { return };
    snapshot_selected_revision(s, "before_rollback");
    let before = note.clone();
    crate::history_sync::push_note_local_snapshot(s, &before);
    note.title = target.title;
    note.body_smart = target.body;
    note.touch();
    let after = note.clone();
    let _ = s.store.upsert_note(note);
    record_notes_action(s, format!("Версия «{}»", before.title), vec![before], vec![after], vec![]);
    s.mark_note_mutated();
    s.push_log("Выполнен откат заметки к предыдущей версии");
    s.set_toast("Версия заметки восстановлена", None);
}

pub fn update_selected_title(s: &mut AppState, new_title: String) {
    let Some(mut note) = s.selected_note() else { return };
    if note.title == new_title { return; }
    let before = note.clone();
    let prev_len = note.title.chars().count();
    let new_len = new_title.chars().count();
    let should_push = s.last_undo_snapshot_at.map(|t| t.elapsed().as_millis() >= 800).unwrap_or(true) || new_len.abs_diff(prev_len) >= 8;
    if should_push {
        crate::history_sync::push_note_local_snapshot(s, &before);
        s.last_undo_snapshot_at = Some(Instant::now());
    }
    crate::prefs_controller::maybe_snapshot_note_revision(s, &before, "autosave", false);
    note.title = new_title.clone();
    note.touch();
    let after = note.clone();
    let _ = s.store.upsert_note(note);
    let lbl = format!("Заголовок «{}»", if new_title.trim().is_empty() { "…" } else { new_title.trim() });
    crate::history_sync::record_note_edit_coalesced(s, lbl, before, after, true);
    s.mark_note_mutated();
}

pub fn update_selected_body(s: &mut AppState, new_body: String, record_undo: bool) {
    update_selected_body_ex(s, new_body, record_undo, None);
}

fn update_selected_body_ex(s: &mut AppState, new_body: String, record_undo: bool, explicit_label: Option<&str>) {
    let Some(mut note) = s.selected_note() else { return };
    let prev_body = match s.note_variant {
        NoteVariant::Smart => note.body_smart.clone(),
        NoteVariant::Verbatim => note.body_verbatim.clone(),
    };
    let (final_body, cursor_pos) = if record_undo {
        if let Some((auto_body, auto_cursor)) = apply_auto_list_continuation(&prev_body, &new_body) {
            (auto_body, auto_cursor)
        } else {
            let est = estimate_edit_cursor(&prev_body, &new_body);
            (new_body, est)
        }
    } else {
        let est = estimate_edit_cursor(&prev_body, &new_body);
        (new_body, est)
    };
    if final_body == prev_body { return; }
    let before = note.clone();
    let prev_len = prev_body.chars().count();
    let new_len = final_body.chars().count();
    let should_push = record_undo && (explicit_label.is_some()
        || s.last_undo_snapshot_at.map(|t| t.elapsed().as_millis() >= 800).unwrap_or(true)
        || new_len.abs_diff(prev_len) >= 12);
    if should_push {
        crate::history_sync::push_note_local_snapshot(s, &before);
        s.last_undo_snapshot_at = Some(Instant::now());
    }
    crate::prefs_controller::maybe_snapshot_note_revision(s, &before, "autosave", false);
    match s.note_variant {
        NoteVariant::Smart => note.body_smart = final_body,
        NoteVariant::Verbatim => note.body_verbatim = final_body,
    }
    s.cursor_memory.save(&note.id, cursor_pos, 0.0);
    note.touch();
    let after = note.clone();
    let _ = s.store.upsert_note(note);
    if record_undo {
        let lbl = explicit_label.map(|l| format!("{l} «{}»", after.title)).unwrap_or_else(|| format!("Текст «{}»", after.title));
        crate::history_sync::record_note_edit_coalesced(s, lbl, before, after, explicit_label.is_none());
    }
    s.mark_note_mutated();
}

fn parse_md_action(action_key: &str) -> Option<MarkdownAction> {
    match action_key {
        "bold" => Some(MarkdownAction::Bold),
        "italic" => Some(MarkdownAction::Italic),
        "underline" => Some(MarkdownAction::Underline),
        "strike" => Some(MarkdownAction::Strikethrough),
        "h2" => Some(MarkdownAction::Heading2),
        "quote" => Some(MarkdownAction::Quote),
        "hr" => Some(MarkdownAction::HorizontalRule),
        "todo" => Some(MarkdownAction::TodoCheckbox),
        _ => None,
    }
}

pub fn bind_md_selection_callbacks(ui: &MainWindow, state: &Arc<Mutex<AppState>>) {
    let st = state.clone();
    ui.on_begin_md_selection_capture(move || {
        if !cfg!(target_os = "windows") {
            return false;
        }
        let prev = voicenote_platform::read_text_from_clipboard();
        if voicenote_platform::copy_text_to_clipboard(MD_SEL_SENTINEL).is_err() {
            return false;
        }
        if let Ok(mut s) = st.lock() {
            s.saved_clipboard_before_md = prev;
        }
        true
    });

    let st = state.clone();
    ui.on_prepare_md_selection_paste(move |action_key| {
        let Some(action) = parse_md_action(action_key.as_str()) else {
            return false;
        };
        let clip = voicenote_platform::read_text_from_clipboard().unwrap_or_default();
        let selected = if clip.is_empty() || clip == MD_SEL_SENTINEL {
            None
        } else {
            Some(clip.as_str())
        };
        let formatted = format_markdown_selection(selected, action);
        let pasted_chars = if selected.is_some() {
            formatted.chars().count()
        } else {
            0
        };
        if let Ok(mut s) = st.lock() {
            s.last_undo_snapshot_at = None;
            s.last_md_pasted_chars = pasted_chars;
        }
        voicenote_platform::copy_text_to_clipboard(&formatted).is_ok()
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_finish_md_selection_paste(move || {
        let mut reselect_range: Option<(i32, i32)> = None;
        let chars_to_reselect = if let Ok(mut s) = st.lock() {
            let formatted_clip = voicenote_platform::read_text_from_clipboard().unwrap_or_default();
            if let Some(prev) = s.saved_clipboard_before_md.take() {
                let _ = voicenote_platform::copy_text_to_clipboard(&prev);
            }
            let chars = std::mem::take(&mut s.last_md_pasted_chars);
            if chars > 0 && !formatted_clip.is_empty() && formatted_clip != MD_SEL_SENTINEL {
                if let Some(note) = s.selected_note() {
                    let body = match s.note_variant {
                        NoteVariant::Smart => &note.body_smart,
                        NoteVariant::Verbatim => &note.body_verbatim,
                    };
                    let hint = s.cursor_memory.get(&note.id).map(|(p, _)| p).unwrap_or(0);
                    if let Some(pos) = find_closest_occurrence(body, &formatted_clip, hint) {
                        let end = (pos + formatted_clip.len()).min(body.len());
                        reselect_range = Some((pos as i32, end as i32));
                        let prev_scroll = s.editor_memory.get(&note.id).map(|m| m.scroll_y_px).unwrap_or(0.0);
                        s.editor_memory.update(&note.id, prev_scroll, pos as i32, end as i32, formatted_clip);
                        s.persist_editor_memory();
                    }
                }
            }
            chars
        } else {
            0
        };
        if let (Some((start, end)), Some(w)) = (reselect_range, weak.upgrade()) {
            w.invoke_apply_editor_selection(start, end);
        } else if chars_to_reselect > 0 {
            voicenote_platform::send_shift_left_keys(chars_to_reselect);
        }
    });
}

/// Persists per-note scroll offset and active selection/cursor offsets across note switches & app restarts.
pub fn bind_editor_view_memory_callbacks(ui: &MainWindow, state: &Arc<Mutex<AppState>>) {
    let st = state.clone();
    ui.on_save_editor_view_state(
        move |scroll_y, has_clipboard_probe, cursor_x, cursor_y, text_w, font_px, cursor_touched| {
            let Ok(mut s) = st.lock() else { return };
            let Some(note) = s.selected_note() else { return };
            let body = match s.note_variant {
                NoteVariant::Smart => note.body_smart.clone(),
                NoteVariant::Verbatim => note.body_verbatim.clone(),
            };
            let mut snippet = String::new();
            if has_clipboard_probe {
                let clip = voicenote_platform::read_text_from_clipboard().unwrap_or_default();
                if let Some(prev) = s.saved_clipboard_before_md.take() {
                    let _ = voicenote_platform::copy_text_to_clipboard(&prev);
                }
                if !clip.is_empty() && clip != MD_SEL_SENTINEL {
                    snippet = clip;
                }
            }
            let prev_entry = s.editor_memory.get(&note.id).cloned();
            let hint = prev_entry
                .as_ref()
                .map(|m| m.sel_start_byte.max(0) as usize)
                .or_else(|| s.cursor_memory.get(&note.id).map(|(p, _)| p))
                .unwrap_or(0);
            let (sel_start, sel_end) = if !snippet.is_empty() {
                if let Some(pos) = find_closest_occurrence(&body, &snippet, hint) {
                    s.cursor_memory.save(&note.id, pos, scroll_y);
                    (pos as i32, (pos + snippet.len()).min(body.len()) as i32)
                } else {
                    (0, 0)
                }
            } else if cursor_touched {
                let est = estimate_byte_offset_from_cursor_px(
                    &body,
                    cursor_x,
                    cursor_y,
                    text_w,
                    font_px,
                )
                .min(body.len());
                s.cursor_memory.save(&note.id, est, scroll_y);
                (est as i32, est as i32)
            } else if let Some(prev) = prev_entry {
                snippet = prev.selected_snippet;
                (
                    prev.sel_start_byte.clamp(0, body.len() as i32),
                    prev.sel_end_byte.clamp(0, body.len() as i32),
                )
            } else {
                let cur = s
                    .cursor_memory
                    .get(&note.id)
                    .map(|(p, _)| p.min(body.len()))
                    .unwrap_or(0);
                (cur as i32, cur as i32)
            };
            s.editor_memory
                .update(&note.id, scroll_y, sel_start, sel_end, snippet);
            s.persist_editor_memory();
        },
    );
}

pub fn apply_md(s: &mut AppState, action_key: &str) {
    let Some(action) = parse_md_action(action_key) else { return };
    if let Some(note) = s.selected_note() {
        let src = match s.note_variant { NoteVariant::Smart => &note.body_smart, NoteVariant::Verbatim => &note.body_verbatim };
        let cursor = s.cursor_memory.get(&note.id).map(|(pos, _)| pos.min(src.len())).unwrap_or(src.len());
        let (updated, new_cursor) = apply_markdown_action_at(src, cursor, action);
        s.last_undo_snapshot_at = None;
        update_selected_body_ex(s, updated, true, Some("Форматирование"));
        s.cursor_memory.save(&note.id, new_cursor, 0.0);
    }
}

pub fn undo(s: &mut AppState) { crate::history_sync::undo_note_edit(s); }

pub fn redo(s: &mut AppState) { crate::history_sync::redo_note_edit(s); }

pub fn find_and_replace(s: &mut AppState, find: &str, replace_with: &str) {
    if let Some(note) = s.selected_note() {
        let src = match s.note_variant { NoteVariant::Smart => &note.body_smart, NoteVariant::Verbatim => &note.body_verbatim };
        let (updated, count) = replace_all_in_note(src, find, replace_with);
        if count > 0 {
            snapshot_selected_revision(s, "find_replace");
            s.last_undo_snapshot_at = None;
            update_selected_body_ex(s, updated, true, Some("Замена текста"));
            s.set_toast(format!("Заменено совпадений: {count}"), None);
        } else {
            s.set_toast("Совпадений не найдено", None);
        }
    }
}

pub fn add_tag_to_selected(s: &mut AppState, raw_tag: &str) {
    let clean = raw_tag.trim().trim_start_matches('#').to_string();
    if clean.is_empty() { return; }
    if let Some(mut note) = s.selected_note() {
        if !note.tags.iter().any(|t| t.eq_ignore_ascii_case(&clean)) {
            let before = note.clone();
            crate::history_sync::push_note_local_snapshot(s, &before);
            note.tags.push(clean.clone());
            note.touch();
            let after = note.clone();
            let _ = s.store.upsert_note(note);
            record_notes_action(s, format!("Добавлен тег #{clean}"), vec![before], vec![after], vec![]);
            s.mark_note_mutated();
            s.set_toast(format!("Добавлен тег #{clean}"), None);
        }
    }
}

pub fn remove_tag_from_selected(s: &mut AppState, tag: &str) {
    if let Some(mut note) = s.selected_note() {
        let before = note.clone();
        let before_len = note.tags.len();
        note.tags.retain(|t| t != tag);
        if note.tags.len() != before_len {
            crate::history_sync::push_note_local_snapshot(s, &before);
            note.touch();
            let after = note.clone();
            let _ = s.store.upsert_note(note);
            record_notes_action(s, format!("Удалён тег #{tag}"), vec![before], vec![after], vec![]);
            s.mark_note_mutated();
            s.set_toast(format!("Удалён тег #{tag}"), None);
        }
    }
}

pub fn move_note_by_id(s: &mut AppState, note_id: &str, folder_id: &str) {
    if folder_id.trim().is_empty() { return; }
    if let Some(mut note) = s.store.list_notes().into_iter().find(|n| n.id == note_id) {
        let before = note.clone();
        crate::history_sync::push_note_local_snapshot(s, &before);
        note.folder_id = folder_id.to_string();
        note.is_trashed = false;
        note.trashed_at = None;
        note.touch();
        crate::todo_scheduler::sync_note_alarm_to_os(&note);
        let after = note.clone();
        let _ = s.store.upsert_note(note);
        let fname = s.store.list_notebooks().into_iter().find(|f| f.id == folder_id).map(|f| f.title).unwrap_or_else(|| "Блокнот".into());
        record_notes_action(s, format!("Перенос в «{fname}»"), vec![before], vec![after], vec![]);
        s.mark_note_mutated();
        s.set_toast(format!("Перемещено в «{fname}»"), None);
    }
}

pub fn move_selected_note_to_folder(s: &mut AppState, folder_id: &str) {
    let target_fid = if folder_id.trim().is_empty() {
        let folders = s.store.list_notebooks();
        let cur = s.selected_note().map(|n| n.folder_id).unwrap_or_default();
        let next_idx = folders.iter().position(|f| f.id == cur).map(|i| (i + 1) % folders.len().max(1)).unwrap_or(0);
        folders.get(next_idx).map(|f| f.id.clone()).unwrap_or(cur)
    } else {
        folder_id.to_string()
    };
    if let Some(nid) = s.selected_note_id.clone() { move_note_by_id(s, &nid, &target_fid); }
}

pub fn toggle_selected_checkbox_line(s: &mut AppState, line_idx: usize) {
    let Some(note) = s.selected_note() else { return };
    let src = match s.note_variant { NoteVariant::Smart => &note.body_smart, NoteVariant::Verbatim => &note.body_verbatim };
    if let Some(updated) = toggle_markdown_checkbox_at_line(src, line_idx) {
        s.last_undo_snapshot_at = None;
        update_selected_body_ex(s, updated, true, Some("Чекбокс"));
    }
}
