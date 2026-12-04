use crate::audio_controller::bind_audio_and_ai_callbacks;
use crate::platform_controller::bind_diagnostics_and_platform;
use crate::presenter::project_to_ui;
use crate::settings_controller::bind_settings_and_modals;
use crate::state::{AppState, PendingUndo};
use crate::vault_controller::bind_vault_sync_and_joplin;
use chrono::Utc;
use slint::{ComponentHandle, Weak};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use voicenote_core::{EditorViewMode, Note, NoteVariant, ScopeFilter, SortOrder};
use voicenote_infra::{AudioCaptureController, StreamingRecorder};
use voicenote_ui::MainWindow;

pub fn refresh(state: &Arc<Mutex<AppState>>, weak: &Weak<MainWindow>) {
    if let (Ok(s), Some(w)) = (state.lock(), weak.upgrade()) {
        project_to_ui(&s, &w);
    }
}

pub fn bind_callbacks(ui: &MainWindow, state: Arc<Mutex<AppState>>) {
    let capture = Rc::new(RefCell::new(AudioCaptureController::new()));
    let recorder: Rc<RefCell<Option<StreamingRecorder>>> = Rc::new(RefCell::new(None));

    bind_navigation_callbacks(ui, &state);
    bind_editor_callbacks(ui, &state);
    bind_audio_and_ai_callbacks(ui, &state, capture, recorder);
    bind_settings_and_modals(ui, &state);
    bind_vault_sync_and_joplin(ui, &state);
    bind_diagnostics_and_platform(ui, &state);
}

fn bind_navigation_callbacks(ui: &MainWindow, state: &Arc<Mutex<AppState>>) {
    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_select_scope(move |scope_str| {
        if let Ok(mut s) = st.lock() {
            s.active_folder = None;
            s.active_scope = match scope_str.as_str() {
                "starred" => ScopeFilter::Starred,
                "todo" => ScopeFilter::Todo,
                "conflicts" => ScopeFilter::Conflicts,
                "trash" => ScopeFilter::Trash,
                _ => ScopeFilter::All,
            };
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_select_folder(move |fid| {
        if let Ok(mut s) = st.lock() {
            s.active_scope = ScopeFilter::All;
            s.active_folder = Some(fid.to_string());
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_select_tag(move |tag| {
        if let Ok(mut s) = st.lock() {
            let t = tag.to_string();
            s.active_tag = if s.active_tag.as_deref() == Some(t.as_str()) {
                None
            } else {
                Some(t)
            };
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_clear_tag_filter(move || {
        if let Ok(mut s) = st.lock() {
            s.active_tag = None;
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_search_changed(move |q| {
        if let Ok(mut s) = st.lock() {
            s.search_query = q.to_string();
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_cycle_sort(move || {
        if let Ok(mut s) = st.lock() {
            s.sort_order = match s.sort_order {
                SortOrder::UpdatedDesc => SortOrder::CreatedDesc,
                SortOrder::CreatedDesc => SortOrder::TitleAsc,
                SortOrder::TitleAsc => SortOrder::UpdatedDesc,
            };
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_toggle_note_checked(move |id| {
        if let Ok(mut s) = st.lock() {
            let key = id.to_string();
            if !s.checked_ids.remove(&key) {
                s.checked_ids.insert(key);
            }
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_batch_merge(move || {
        if let Ok(mut s) = st.lock() {
            batch_merge_checked(&mut s);
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_batch_trash(move || {
        if let Ok(mut s) = st.lock() {
            batch_trash_checked(&mut s);
        }
        refresh(&st, &weak);
    });
}

fn bind_editor_callbacks(ui: &MainWindow, state: &Arc<Mutex<AppState>>) {
    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_create_note(move |is_todo| {
        if let Ok(mut s) = st.lock() {
            s.create_note(is_todo, false);
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_create_from_template(move || {
        if let Ok(mut s) = st.lock() {
            s.create_note(false, true);
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_select_note(move |id| {
        if let Ok(mut s) = st.lock() {
            s.selected_note_id = Some(id.to_string());
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_title_edited(move |t| {
        if let Ok(mut s) = st.lock() {
            s.update_selected_title(t.to_string());
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_body_edited(move |b| {
        if let Ok(mut s) = st.lock() {
            s.update_selected_body(b.to_string(), true);
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_toggle_star(move || {
        if let Ok(mut s) = st.lock() {
            if let Some(mut note) = s.selected_note() {
                note.is_starred = !note.is_starred;
                note.touch();
                let _ = s.store.upsert_note(note);
            }
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_toggle_is_todo(move |v| {
        if let Ok(mut s) = st.lock() {
            if let Some(mut note) = s.selected_note() {
                note.is_todo = v;
                note.touch();
                let _ = s.store.upsert_note(note);
            }
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_toggle_trash(move || {
        if let Ok(mut s) = st.lock() {
            if let Some(mut note) = s.selected_note() {
                let id = note.id.clone();
                note.is_trashed = !note.is_trashed;
                note.trashed_at = note.is_trashed.then(|| Utc::now().timestamp_millis());
                let trashed = note.is_trashed;
                note.touch();
                let _ = s.store.upsert_note(note);
                if trashed {
                    s.set_toast(
                        "Заметка перенесена в корзину",
                        Some(PendingUndo::RestoreTrash(vec![id])),
                    );
                } else {
                    s.set_toast("Заметка восстановлена", None);
                }
            }
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_duplicate_note(move || {
        if let Ok(mut s) = st.lock() {
            s.duplicate_selected_note();
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_set_view_mode(move |m| {
        if let Ok(mut s) = st.lock() {
            s.view_mode = match m.as_str() {
                "preview" => EditorViewMode::Preview,
                "split" => EditorViewMode::Split,
                _ => EditorViewMode::Edit,
            };
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_set_note_variant(move |v| {
        if let Ok(mut s) = st.lock() {
            s.note_variant = if v.as_str() == "verbatim" {
                NoteVariant::Verbatim
            } else {
                NoteVariant::Smart
            };
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_undo_edit(move || {
        if let Ok(mut s) = st.lock() {
            s.undo();
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_redo_edit(move || {
        if let Ok(mut s) = st.lock() {
            s.redo();
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_apply_md(move |a| {
        if let Ok(mut s) = st.lock() {
            s.apply_md(a.as_str());
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_run_find_replace(move || {
        if let Some(w) = weak.upgrade() {
            if let Ok(mut s) = st.lock() {
                s.find_and_replace(&w.get_find_query(), &w.get_replace_query());
            }
            refresh(&st, &weak);
        }
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_copy_internal_link(move || {
        if let Ok(mut s) = st.lock() {
            if let Some(note) = s.selected_note() {
                let link = note.internal_link();
                let _ = voicenote_platform::copy_text_to_clipboard(&link);
                s.push_log(format!("Внутренняя ссылка Joplin скопирована: {link}"));
                s.set_toast(format!("Скопировано: {link}"), None);
            }
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_copy_note_body(move || {
        if let Ok(mut s) = st.lock() {
            if let Some(note) = s.selected_note() {
                let text = match s.note_variant {
                    NoteVariant::Smart => note.body_smart,
                    NoteVariant::Verbatim => note.body_verbatim,
                };
                let _ = voicenote_platform::copy_text_to_clipboard(&text);
                s.set_toast("Текст заметки скопирован в буфер", None);
            }
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_toggle_audio_play(move || {
        if let Ok(mut s) = st.lock() {
            s.is_audio_playing = !s.is_audio_playing;
            if s.is_audio_playing {
                if let Some(note) = s.selected_note() {
                    if let Some(blob_id) = note.audio_blob_id {
                        let blob_path = s.platform.paths().blobs_dir.join(&blob_id);
                        if let Ok(raw) = std::fs::read(&blob_path) {
                            if let Some(vault) = s.vault_manager.vault() {
                                let _ = vault.decrypt(&raw);
                            }
                        }
                    }
                }
                s.push_log("Воспроизведение аудио (расшифровка в памяти AES-256-GCM)");
                s.set_toast("Воспроизведение аудио…", None);
            } else {
                s.set_toast("Воспроизведение на паузе", None);
            }
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_copy_quick_result(move || {
        if let Ok(mut s) = st.lock() {
            if !s.last_transcript.is_empty() {
                let _ = voicenote_platform::copy_text_to_clipboard(&s.last_transcript);
                s.set_toast("Расшифровка скопирована", None);
            }
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_trash_summary_sources(move || {
        if let Ok(mut s) = st.lock() {
            trash_summary_sources(&mut s);
        }
        refresh(&st, &weak);
    });
}

fn batch_merge_checked(s: &mut AppState) {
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

fn batch_trash_checked(s: &mut AppState) {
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

fn trash_summary_sources(s: &mut AppState) {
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
