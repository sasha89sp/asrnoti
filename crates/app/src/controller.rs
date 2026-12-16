use crate::action_history_controller::{bind_action_history_callbacks, record_notes_action};
use crate::ai_assistant_controller::bind_ai_assistant_callbacks;
use crate::appearance_controller::bind_appearance_and_autostart;
use crate::audio_controller::bind_audio_and_ai_callbacks;
use crate::editor_controller::{
    add_tag_to_selected, apply_md, bind_editor_view_memory_callbacks, bind_md_selection_callbacks,
    duplicate_note_by_id, find_and_replace, move_note_by_id, move_selected_note_to_folder, redo,
    remove_tag_from_selected, select_note, toggle_selected_checkbox_line, undo,
    update_selected_body, update_selected_title,
};
use crate::joplin_controller::bind_joplin_callbacks;
use crate::modal_controller::bind_modal_and_toast_callbacks;
use crate::note_actions::{
    attach_file_to_selected, batch_add_tag_checked, batch_merge_checked, batch_move_checked,
    batch_trash_checked, export_note_markdown, handle_note_quick_action, trash_summary_sources,
};
use crate::note_ai_actions::{generate_summary_for_day, retranscribe_selected_note};
use crate::platform_controller::bind_diagnostics_and_platform;
use crate::presenter::project_to_ui;
use crate::settings_controller::bind_settings_and_modals;
use crate::state::{AppState, PendingUndo};
use crate::todo_controller::bind_todo_callbacks;
use crate::todo_scheduler::sync_note_alarm_to_os;
use crate::vault_controller::bind_vault_and_sync_callbacks;
use chrono::Utc;
use slint::{ComponentHandle, Weak};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use voicenote_core::{EditorViewMode, NoteVariant, ScopeFilter, SortOrder};
use voicenote_infra::{save_json_atomic, AudioCaptureController, StreamingRecorder};
use voicenote_ui::MainWindow;

pub fn refresh(state: &Arc<Mutex<AppState>>, weak: &Weak<MainWindow>) {
    if let (Ok(mut s), Some(w)) = (state.lock(), weak.upgrade()) {
        let t0 = std::time::Instant::now();
        project_to_ui(&s, &w);
        s.bottleneck.record_if_slow("UI проекция (project_to_ui)", t0.elapsed().as_millis() as u64);
    }
}

pub fn bind_callbacks(
    ui: &MainWindow,
    state: Arc<Mutex<AppState>>,
    capture: Rc<RefCell<AudioCaptureController>>,
    recorder: Rc<RefCell<Option<StreamingRecorder>>>,
    widget_handle: crate::widget_controller::TasksWidgetHandle,
) {
    bind_navigation_callbacks(ui, &state);
    bind_editor_callbacks(ui, &state);
    bind_audio_and_ai_callbacks(ui, &state, capture.clone(), recorder.clone());
    bind_settings_and_modals(ui, &state);
    bind_modal_and_toast_callbacks(ui, &state);
    bind_appearance_and_autostart(ui, &state);
    bind_vault_and_sync_callbacks(ui, &state);
    bind_joplin_callbacks(ui, &state);
    bind_todo_callbacks(ui, &state);
    bind_diagnostics_and_platform(ui, &state);
    bind_action_history_callbacks(ui, &state);
    bind_ai_assistant_callbacks(ui, &state);
    bind_editor_view_memory_callbacks(ui, &state);
    crate::dictation_controller::bind_dictation_history_callbacks(ui, &state);
    crate::local_llm_controller::bind_local_llm_callbacks(ui, &state);
    crate::widget_controller::bind_widget_main_callbacks(ui, &state, &widget_handle);
    crate::table_controller::bind_table_callbacks(ui, &state);
    crate::ai_panel_controller::bind_ai_panel_callbacks(ui, &state);
    crate::coding_controller::bind_coding_callbacks(ui, &state);
    crate::global_search_controller::bind_global_search_callbacks(ui, &state);
    crate::update_controller::bind_update_callbacks(ui, state, capture, recorder, widget_handle);
}

fn bind_navigation_callbacks(ui: &MainWindow, state: &Arc<Mutex<AppState>>) {
    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_select_scope(move |scope_str| {
        if let Ok(mut s) = st.lock() {
            s.active_folder = None;
            let next_scope = match scope_str.as_str() {
                "starred" => ScopeFilter::Starred,
                "todo" => ScopeFilter::Todo,
                "tables" => ScopeFilter::Tables,
                "ai_studio" => ScopeFilter::AiStudio,
                "dictation-history" => ScopeFilter::DictationHistory,
                "conflicts" => ScopeFilter::Conflicts,
                "trash" => ScopeFilter::Trash,
                _ => ScopeFilter::All,
            };
            if next_scope == ScopeFilter::AiStudio {
                crate::ai_panel_controller::open_ai_studio_from_sidebar(&mut s);
            } else {
                s.ai_panel.open = false;
                s.active_scope = next_scope;
            }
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
            if s.active_scope == ScopeFilter::Todo {
                s.todo_sort_order = match s.todo_sort_order {
                    SortOrder::DueAsc => SortOrder::PriorityDesc,
                    SortOrder::PriorityDesc => SortOrder::UpdatedDesc,
                    SortOrder::UpdatedDesc => SortOrder::CreatedDesc,
                    SortOrder::CreatedDesc => SortOrder::TitleAsc,
                    SortOrder::TitleAsc => SortOrder::DueAsc,
                };
                s.config.todo_sort_order = s.todo_sort_order;
            } else {
                s.sort_order = match s.sort_order {
                    SortOrder::UpdatedDesc => SortOrder::CreatedDesc,
                    SortOrder::CreatedDesc => SortOrder::TitleAsc,
                    SortOrder::TitleAsc | SortOrder::DueAsc | SortOrder::PriorityDesc => SortOrder::UpdatedDesc,
                };
                s.config.notes_sort_order = s.sort_order;
            }
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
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
    ui.on_batch_move_to_folder(move |folder_id| {
        if let Ok(mut s) = st.lock() {
            if let Some(single_id) = s.pending_note_move_id.take() {
                move_note_by_id(&mut s, &single_id, folder_id.as_str());
            } else {
                batch_move_checked(&mut s, folder_id.as_str());
            }
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_batch_add_tag(move |tag| {
        if let Ok(mut s) = st.lock() {
            batch_add_tag_checked(&mut s, tag.as_str());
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

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_note_quick_action(move |note_id, action| {
        handle_note_quick_action(&st, &weak, note_id.as_str(), action.as_str());
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_generate_day_summary(move |day_label| {
        generate_summary_for_day(&st, &weak, day_label.as_str());
    });
}

fn bind_editor_callbacks(ui: &MainWindow, state: &Arc<Mutex<AppState>>) {
    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_create_note(move |is_todo| {
        if let Some(w) = weak.upgrade() {
            w.invoke_capture_editor_view();
        }
        if let Ok(mut s) = st.lock() {
            s.create_note(is_todo, false);
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_create_from_template(move || {
        if let Some(w) = weak.upgrade() {
            w.invoke_capture_editor_view();
        }
        if let Ok(mut s) = st.lock() {
            s.create_note(false, true);
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_select_note(move |id| {
        if let Some(w) = weak.upgrade() {
            w.invoke_capture_editor_view();
        }
        if let Ok(mut s) = st.lock() {
            select_note(&mut s, id.as_str());
        }
        crate::fast_refresh::refresh_editor_fast(&st, &weak, true);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_title_edited(move |t| {
        if let Ok(mut s) = st.lock() { update_selected_title(&mut s, t.to_string()); }
        crate::fast_refresh::refresh_editor_fast(&st, &weak, true);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_body_edited(move |b| {
        if let Ok(mut s) = st.lock() { update_selected_body(&mut s, b.to_string(), true); }
        crate::fast_refresh::refresh_editor_fast(&st, &weak, false);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_toggle_star(move || {
        if let Ok(mut s) = st.lock() {
            if let Some(mut note) = s.selected_note() {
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
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_toggle_is_todo(move |v| {
        if let Ok(mut s) = st.lock() {
            if let Some(mut note) = s.selected_note() {
                let before = note.clone();
                crate::history_sync::push_note_local_snapshot(&mut s, &before);
                note.is_todo = v;
                note.touch();
                sync_note_alarm_to_os(&note);
                let after = note.clone();
                let _ = s.store.upsert_note(note);
                record_notes_action(&mut s, "Статус задачи", vec![before], vec![after], vec![]);
                s.mark_note_mutated();
            }
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_toggle_trash(move || {
        if let Ok(mut s) = st.lock() {
            if let Some(mut note) = s.selected_note() {
                let before = note.clone();
                crate::history_sync::push_note_local_snapshot(&mut s, &before);
                let id = note.id.clone();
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
                    s.set_toast("Заметка перенесена в корзину", Some(PendingUndo::RestoreTrash(vec![id])));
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
            duplicate_note_by_id(&mut s, None);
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
        crate::fast_refresh::refresh_editor_fast(&st, &weak, false);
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
        crate::fast_refresh::refresh_editor_fast(&st, &weak, false);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_undo_edit(move || {
        if let Ok(mut s) = st.lock() {
            undo(&mut s);
        }
        crate::fast_refresh::refresh_editor_fast(&st, &weak, true);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_redo_edit(move || { if let Ok(mut s) = st.lock() { redo(&mut s); } crate::fast_refresh::refresh_editor_fast(&st, &weak, true); });

    bind_md_selection_callbacks(ui, state);

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_apply_md(move |a| { if let Ok(mut s) = st.lock() { apply_md(&mut s, a.as_str()); } crate::fast_refresh::refresh_editor_fast(&st, &weak, true); });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_toggle_todo_line(move |idx| {
        if let Ok(mut s) = st.lock() { toggle_selected_checkbox_line(&mut s, idx.max(0) as usize); }
        crate::fast_refresh::refresh_editor_fast(&st, &weak, true);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_add_note_tag(move |tag| { if let Ok(mut s) = st.lock() { add_tag_to_selected(&mut s, tag.as_str()); } refresh(&st, &weak); });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_remove_note_tag(move |tag| { if let Ok(mut s) = st.lock() { remove_tag_from_selected(&mut s, tag.as_str()); } refresh(&st, &weak); });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_move_selected_note(move |fid| { if let Ok(mut s) = st.lock() { move_selected_note_to_folder(&mut s, fid.as_str()); } refresh(&st, &weak); });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_export_single_note_md(move || { if let Ok(mut s) = st.lock() { export_note_markdown(&mut s, None); } refresh(&st, &weak); });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_retranscribe_selected(move || { retranscribe_selected_note(&st, &weak); });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_run_find_replace(move || {
        if let Some(w) = weak.upgrade() {
            if let Ok(mut s) = st.lock() { find_and_replace(&mut s, &w.get_find_query(), &w.get_replace_query()); }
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
                let text = match s.note_variant { NoteVariant::Smart => note.body_smart, NoteVariant::Verbatim => note.body_verbatim };
                let _ = voicenote_platform::copy_text_to_clipboard(&text);
                s.set_toast("Текст заметки скопирован в буфер", None);
            }
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_attach_file(move || {
        if cfg!(target_os = "android") {
            if !voicenote_platform::android::trigger_android_saf_open("attach", "*/*") {
                if let Ok(mut s) = st.lock() { s.set_toast("Не удалось открыть проводник Android (SAF)", None); }
                refresh(&st, &weak);
            }
            return;
        }
        let Some(path) = voicenote_platform::pick_open_file("Прикрепить файл к заметке", "Все файлы (*.*)", "*.*") else { return; };
        if let Ok(mut s) = st.lock() { attach_file_to_selected(&mut s, &path); }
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

    let (st, weak) = (state.clone(), ui.as_weak());
    ui.on_trash_summary_sources(move || { if let Ok(mut s) = st.lock() { trash_summary_sources(&mut s); } refresh(&st, &weak); });
    crate::prefs_controller::bind_app_prefs_callbacks(ui, &state);
}
