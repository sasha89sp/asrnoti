use crate::state::AppState;
use crate::todo_scheduler::format_due_badge;
use chrono::{Local, TimeZone, Utc};
use slint::{ModelRc, VecModel};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;
use voicenote_core::{
    filter_and_sort_notes_with_options, Language, MarkupLanguage, Note, Notebook, ScopeFilter,
    SortOrder, SttStatus, SyncState,
};
use voicenote_ui::{
    CmdPaletteItem, ConflictItem, FolderItem, MainWindow, NoteCardItem, TagItem, TagRowItem,
};

pub fn project_lists_and_palette(state: &AppState, ui: &MainWindow) {
    let en = state.config.language == Language::En;
    let notebooks = state.store.list_notebooks();
    let all_notes = state.store.list_notes();
    let active_notes: Vec<&Note> = all_notes.iter().filter(|n| !n.is_trashed).collect();

    let folder_items: Vec<FolderItem> = notebooks
        .iter()
        .map(|f| {
            let child_ids: Vec<&str> = notebooks
                .iter()
                .filter(|c| c.parent_id.as_deref() == Some(f.id.as_str()))
                .map(|c| c.id.as_str())
                .collect();
            let count = active_notes
                .iter()
                .filter(|n| {
                    (n.folder_id == f.id || child_ids.iter().any(|cid| *cid == n.folder_id))
                        && (!n.is_todo || state.config.show_tasks_in_notebooks || f.is_default_tasks)
                })
                .count() as i32;
            FolderItem {
                id: f.id.clone().into(),
                parent_id: f.parent_id.clone().unwrap_or_default().into(),
                name: f.title.clone().into(),
                is_nested: f.parent_id.is_some(),
                is_default_voice: f.is_default_voice,
                is_default_tasks: f.is_default_tasks,
                note_count: count,
                is_active: state.active_folder.as_deref() == Some(f.id.as_str()),
            }
        })
        .collect();
    ui.set_folders(ModelRc::from(Rc::new(VecModel::from(folder_items))));

    let mut tag_counts: BTreeMap<String, i32> = BTreeMap::new();
    for note in &active_notes {
        for tag in &note.tags {
            *tag_counts.entry(tag.clone()).or_default() += 1;
        }
    }
    let tag_items: Vec<TagItem> = tag_counts
        .into_iter()
        .map(|(name, count)| TagItem {
            is_active: state.active_tag.as_deref() == Some(name.as_str()),
            name: name.into(),
            count,
        })
        .collect();
    let mut tag_rows_vec: Vec<TagRowItem> = Vec::new();
    let mut cur_row: Vec<TagItem> = Vec::new();
    let mut cur_chars: usize = 0;
    for tag in &tag_items {
        let chip_chars = tag.name.chars().count() + 6;
        if !cur_row.is_empty() && (cur_row.len() >= 3 || cur_chars + chip_chars > 24) {
            tag_rows_vec.push(TagRowItem {
                tags: ModelRc::from(Rc::new(VecModel::from(std::mem::take(&mut cur_row)))),
            });
            cur_chars = 0;
        }
        cur_chars += chip_chars;
        cur_row.push(tag.clone());
    }
    if !cur_row.is_empty() {
        tag_rows_vec.push(TagRowItem {
            tags: ModelRc::from(Rc::new(VecModel::from(cur_row))),
        });
    }
    ui.set_tag_rows(ModelRc::from(Rc::new(VecModel::from(tag_rows_vec))));
    ui.set_tags(ModelRc::from(Rc::new(VecModel::from(tag_items))));

    let note_cards = build_note_cards(state, &notebooks, &all_notes);
    ui.set_notes(ModelRc::from(Rc::new(VecModel::from(note_cards))));

    let conflict_items: Vec<ConflictItem> = state
        .pending_conflicts
        .iter()
        .map(|c| ConflictItem {
            note_id: c.local.id.clone().into(),
            title: c.local.title.clone().into(),
            local_rev: format!("rev #{} · seq #{}", c.local.rev, c.local.seq).into(),
            remote_rev: format!("rev #{} · seq #{}", c.remote.rev, c.remote.seq).into(),
            local_preview: c.local.body_smart.chars().take(240).collect::<String>().into(),
            remote_preview: c.remote.body_smart.chars().take(240).collect::<String>().into(),
        })
        .collect();
    let conflicts_count = conflict_items.len().max(
        all_notes
            .iter()
            .filter(|n| !n.is_trashed && n.is_conflict)
            .count(),
    ) as i32;
    ui.set_conflicts(ModelRc::from(Rc::new(VecModel::from(conflict_items))));
    ui.set_conflict_count(conflicts_count);
    ui.set_checked_count(state.checked_ids.len() as i32);
    ui.set_interrupted_sessions_count(state.interrupted_sessions.len() as i32);
    ui.set_global_search_active(
        !state.search_query.trim().is_empty()
            && !matches!(state.active_scope, ScopeFilter::Trash | ScopeFilter::DictationHistory),
    );
    ui.set_active_scope(scope_to_key(state.active_scope).into());
    ui.set_has_active_folder(state.active_folder.is_some());
    ui.set_active_scope_label(resolve_scope_label(state, &notebooks).into());
    ui.set_active_tag_label(state.active_tag.clone().unwrap_or_default().into());
    let active_sort = if state.active_scope == ScopeFilter::Todo {
        state.todo_sort_order
    } else {
        state.sort_order
    };
    ui.set_sort_mode(sort_to_key(active_sort).into());

    let cmd_q = state.cmd_palette_query.trim().to_lowercase();
    let mut cmd_items = vec![
        CmdPaletteItem { id: "new_note".into(), kind: "cmd".into(), label: if en { "New Note" } else { "Создать новую заметку" }.into(), hint: if en { "Cmd" } else { "Команда" }.into() },
        CmdPaletteItem { id: "new_todo".into(), kind: "cmd".into(), label: if en { "New To-Do Task" } else { "Создать новую задачу (To-Do)" }.into(), hint: if en { "Cmd" } else { "Команда" }.into() },
        CmdPaletteItem { id: "import_md".into(), kind: "cmd".into(), label: if en { "Import Markdown (.md)" } else { "Импорт Markdown (.md)" }.into(), hint: if en { "Import" } else { "Импорт" }.into() },
        CmdPaletteItem { id: "global_search".into(), kind: "cmd".into(), label: if en { "Global Search (Notes + Tables) · Ctrl+Shift+F" } else { "Поиск везде (заметки + таблицы) · Ctrl+Shift+F" }.into(), hint: if en { "Search" } else { "Поиск" }.into() },
        CmdPaletteItem { id: "daily_summary".into(), kind: "cmd".into(), label: if en { "Generate Daily Summary (Gemini)" } else { "Сформировать Итоги дня (Gemini)" }.into(), hint: "AI".into() },
        CmdPaletteItem { id: "open_settings".into(), kind: "cmd".into(), label: if en { "Open Settings" } else { "Открыть Настройки" }.into(), hint: if en { "View" } else { "Экран" }.into() },
        CmdPaletteItem { id: "sync".into(), kind: "cmd".into(), label: if en { "Run WebDAV Sync" } else { "Запустить синхронизацию WebDAV" }.into(), hint: if en { "Net" } else { "Сеть" }.into() },
    ];
    for nb in &notebooks {
        cmd_items.push(CmdPaletteItem { id: nb.id.clone().into(), kind: "folder".into(), label: nb.title.clone().into(), hint: if en { "Notebook" } else { "Блокнот" }.into() });
    }
    for n in &active_notes {
        cmd_items.push(CmdPaletteItem { id: n.id.clone().into(), kind: "note".into(), label: n.title.clone().into(), hint: if en { "Note" } else { "Заметка" }.into() });
    }
    if !cmd_q.is_empty() {
        cmd_items.retain(|i| i.label.to_lowercase().contains(&cmd_q));
        let mut seen_notes: HashSet<String> = cmd_items
            .iter()
            .filter(|i| i.kind == "note")
            .map(|i| i.id.to_string())
            .collect();
        if let Ok(hits) = state.store.fts5_search(&state.cmd_palette_query) {
            for h in hits {
                if seen_notes.insert(h.note_id.clone()) {
                    let title = active_notes
                        .iter()
                        .find(|n| n.id == h.note_id)
                        .map(|n| n.title.clone())
                        .unwrap_or_else(|| h.snippet.replace("<b>", "").replace("</b>", ""));
                    cmd_items.push(CmdPaletteItem {
                        id: h.note_id.into(),
                        kind: "note".into(),
                        label: title.into(),
                        hint: if en { "FTS match" } else { "По тексту" }.into(),
                    });
                }
            }
        }
        if let Ok(table_hits) = state.store.global_fts_search(
            &state.cmd_palette_query,
            voicenote_core::GlobalSearchScope::Tables,
        ) {
            for h in table_hits.into_iter().take(8) {
                let target_id = if h.cell_ref.is_empty() {
                    format!("{}/{}", h.item_id, h.sub_id)
                } else {
                    format!("{}/{}/{}", h.item_id, h.sub_id, h.cell_ref)
                };
                let snippet = h.snippet.replace("<b>", "").replace("</b>", "");
                let label = if snippet.is_empty() {
                    format!("{} · {}", h.title, h.subtitle)
                } else {
                    format!("{} ({}) — {}", h.title, h.cell_ref, snippet)
                };
                cmd_items.push(CmdPaletteItem {
                    id: target_id.into(),
                    kind: "table_cell".into(),
                    label: label.into(),
                    hint: if en { "Table" } else { "Таблица" }.into(),
                });
            }
        }
    }
    cmd_items.truncate(24);
    ui.set_cmd_items(ModelRc::from(Rc::new(VecModel::from(cmd_items))));
}

fn resolve_scope_label(state: &AppState, notebooks: &[Notebook]) -> String {
    if let Some(fid) = &state.active_folder {
        if let Some(nb) = notebooks.iter().find(|n| &n.id == fid) {
            return nb.title.clone();
        }
    }
    let en = state.config.language == Language::En;
    match state.active_scope {
        ScopeFilter::All => if en { "All Notes" } else { "Все заметки" }.into(),
        ScopeFilter::Starred => if en { "Starred" } else { "Избранное" }.into(),
        ScopeFilter::Todo => if en { "Tasks" } else { "Задачи" }.into(),
        ScopeFilter::Tables => if en { "Tables" } else { "Таблицы" }.into(),
        ScopeFilter::AiStudio => if en { "AI Studio" } else { "ИИ-Студия" }.into(),
        ScopeFilter::DictationHistory => if en { "Dictation History" } else { "История диктовок" }.into(),
        ScopeFilter::Conflicts => if en { "Conflicts" } else { "Конфликты" }.into(),
        ScopeFilter::Trash => if en { "Trash" } else { "Корзина" }.into(),
    }
}

fn scope_to_key(scope: ScopeFilter) -> &'static str {
    match scope {
        ScopeFilter::All => "all",
        ScopeFilter::Starred => "starred",
        ScopeFilter::Todo => "todo",
        ScopeFilter::Tables => "tables",
        ScopeFilter::AiStudio => "ai_studio",
        ScopeFilter::DictationHistory => "dictation-history",
        ScopeFilter::Conflicts => "conflicts",
        ScopeFilter::Trash => "trash",
    }
}

fn sort_to_key(sort: SortOrder) -> &'static str {
    match sort {
        SortOrder::DueAsc => "due",
        SortOrder::PriorityDesc => "priority",
        SortOrder::UpdatedDesc => "updated",
        SortOrder::CreatedDesc => "created",
        SortOrder::TitleAsc => "alpha",
    }
}

pub fn project_note_cards_only(state: &AppState, ui: &MainWindow) {
    let notebooks = state.store.list_notebooks();
    let all_notes = state.store.list_notes();
    let cards = build_note_cards(state, &notebooks, &all_notes);
    ui.set_notes(ModelRc::from(Rc::new(VecModel::from(cards))));
}

fn build_note_cards(state: &AppState, notebooks: &[Notebook], all_notes: &[Note]) -> Vec<NoteCardItem> {
    let en = state.config.language == Language::En;
    let now_ms = Utc::now().timestamp_millis();
    let fts_hits: Option<HashMap<String, String>> = if state.search_query.trim().is_empty() {
        None
    } else {
        state.store.fts5_search(&state.search_query).ok().map(|hits| {
            hits.into_iter()
                .map(|h| (h.note_id, h.snippet.replace("<b>", "«").replace("</b>", "»")))
                .collect()
        })
    };
    let search_fallback = if fts_hits.is_some() { "" } else { state.search_query.as_str() };
    let active_sort = if state.active_scope == ScopeFilter::Todo { state.todo_sort_order } else { state.sort_order };
    let filtered: Vec<&Note> = filter_and_sort_notes_with_options(
        all_notes, notebooks, state.active_scope, state.active_folder.as_deref(),
        state.active_tag.as_deref(), search_fallback, active_sort,
        state.config.show_tasks_in_all_notes, state.config.show_tasks_in_notebooks,
    )
    .into_iter()
    .filter(|n| match &fts_hits { Some(map) => map.contains_key(&n.id), None => true })
    .collect();

    let today_date = Local::now().date_naive();
    let mut prev_day_label = String::new();
    let webdav_configured = !state.config.webdav.endpoint_url.trim().is_empty()
        && !state.config.webdav.username.trim().is_empty();
    filtered
        .iter()
        .map(|n| {
            let dt = Local.timestamp_millis_opt(n.user_updated_time).single().unwrap_or_else(Local::now);
            let note_date = dt.date_naive();
            let day_label = if note_date == today_date {
                if en { "Today" } else { "Сегодня" }.to_string()
            } else if today_date.signed_duration_since(note_date).num_days() == 1 {
                if en { "Yesterday" } else { "Вчера" }.to_string()
            } else {
                dt.format("%d.%m.%Y").to_string()
            };
            let show_day_header = day_label != prev_day_label;
            prev_day_label = day_label.clone();
            let (status_badge, status_is_queue) = match n.stt_status {
                SttStatus::Queued | SttStatus::Processing => (if en { "STT Queue" } else { "Очередь STT" }.into(), true),
                SttStatus::OfflineDraft => (if en { "Offline" } else { "Офлайн" }.into(), true),
                SttStatus::Ready => match n.sync_state {
                    SyncState::PendingUpload if webdav_configured => (if en { "Pending" } else { "Не синхр." }.into(), false),
                    _ => (String::new(), false),
                },
            };
            let audio_label = if n.audio_duration_secs > 0 {
                format!("{:02}:{:02}", n.audio_duration_secs / 60, n.audio_duration_secs % 60)
            } else {
                String::new()
            };
            let match_snippet = fts_hits.as_ref().and_then(|map| map.get(&n.id)).cloned().unwrap_or_default();
            let (due_badge, is_overdue) = if n.is_todo && n.todo_completed.is_none() {
                format_due_badge(n.todo_due, now_ms, en)
            } else {
                (String::new(), false)
            };
            let folder_name = notebooks.iter().find(|f| f.id == n.folder_id).map(|f| f.title.clone()).unwrap_or_default();
            NoteCardItem {
                id: n.id.clone().into(),
                title: n.title.clone().into(),
                folder_name: folder_name.into(),
                preview: n.preview_text().into(),
                match_snippet: match_snippet.into(),
                day_label: day_label.into(),
                show_day_header,
                time_label: dt.format("%H:%M").to_string().into(),
                is_starred: n.is_starred,
                is_todo: n.is_todo,
                is_done: n.todo_completed.is_some(),
                is_trashed: n.is_trashed,
                is_html: n.markup_language == MarkupLanguage::Html,
                is_selected: state.selected_note_id.as_deref() == Some(n.id.as_str()),
                is_checked: state.checked_ids.contains(&n.id),
                is_conflict: n.is_conflict,
                status_badge: status_badge.into(),
                status_is_queue,
                audio_label: audio_label.into(),
                due_badge: due_badge.into(),
                is_overdue,
                todo_priority: i32::from(n.todo_priority),
                todo_repeat: n.todo_repeat.clone().unwrap_or_default().into(),
            }
        })
        .collect()
}
