use crate::models::{Note, Notebook};
use chrono::{DateTime, Local, TimeZone};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ScopeFilter {
    All,
    Starred,
    Todo,
    Tables,
    AiStudio,
    DictationHistory,
    Conflicts,
    Trash,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SortOrder {
    DueAsc,
    PriorityDesc,
    UpdatedDesc,
    CreatedDesc,
    TitleAsc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EditorViewMode {
    Edit,
    Preview,
    Split,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NoteVariant {
    Smart,
    Verbatim,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SettingsTab {
    General,
    Stt,
    Sync,
    Joplin,
    Diagnostics,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppCommand {
    SelectScope(ScopeFilter),
    SelectFolder(Option<String>),
    SelectTag(Option<String>),
    SetSearchQuery(String),
    SetSortOrder(SortOrder),
    CreateNote { is_todo: bool, from_template: bool },
    SelectNote(String),
    UpdateNoteTitle { note_id: String, title: String },
    UpdateNoteBody { note_id: String, body: String },
    ToggleStar(String),
    ToggleTrash(String),
    ToggleRecording,
    TriggerManualSync,
    GenerateDailySummary { day_key: String },
    TrashSummarySources { summary_note_id: String },
    OpenSettings(SettingsTab),
    LockVault,
    UnlockVault,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppEvent {
    StateRefreshed,
    Toast { message: String, undoable: bool },
    SyncCompleted { rev: u64 },
    RecordingStateChanged { active: bool },
    ErrorOccurred(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DayGroup {
    pub day_key: String,
    pub note_ids: Vec<String>,
}

/// Filters notes according to active scope, folder (including nested children), tag, and search query.
/// When a non-empty search query is entered outside Trash, search expands globally across all
/// non-trashed notes, tasks, notebooks, and tags so nothing is hidden by folder/scope filters.
pub fn filter_and_sort_notes<'a>(
    notes: &'a [Note],
    folders: &[Notebook],
    scope: ScopeFilter,
    active_folder: Option<&str>,
    active_tag: Option<&str>,
    search_query: &str,
    sort_order: SortOrder,
) -> Vec<&'a Note> {
    filter_and_sort_notes_with_options(
        notes,
        folders,
        scope,
        active_folder,
        active_tag,
        search_query,
        sort_order,
        true,
        true,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn filter_and_sort_notes_with_options<'a>(
    notes: &'a [Note],
    folders: &[Notebook],
    scope: ScopeFilter,
    active_folder: Option<&str>,
    active_tag: Option<&str>,
    search_query: &str,
    sort_order: SortOrder,
    show_tasks_in_all_notes: bool,
    show_tasks_in_notebooks: bool,
) -> Vec<&'a Note> {
    let query = search_query.trim().to_lowercase();
    let global_search = !query.is_empty() && scope != ScopeFilter::Trash;

    let active_folder_is_tasks = active_folder
        .and_then(|fid| folders.iter().find(|f| f.id == fid))
        .map(|f| f.is_default_tasks)
        .unwrap_or(false);

    let child_folder_ids: Vec<&str> = active_folder
        .map(|fid| {
            folders
                .iter()
                .filter(|f| f.parent_id.as_deref() == Some(fid))
                .map(|f| f.id.as_str())
                .collect()
        })
        .unwrap_or_default();

    let mut result: Vec<&'a Note> = notes
        .iter()
        .filter(|note| {
            if global_search {
                return !note.is_trashed;
            }
            match scope {
                ScopeFilter::Trash => note.is_trashed,
                ScopeFilter::Conflicts => !note.is_trashed && note.is_conflict,
                ScopeFilter::DictationHistory | ScopeFilter::Tables | ScopeFilter::AiStudio => false,
                ScopeFilter::Starred => !note.is_trashed && note.is_starred,
                ScopeFilter::Todo => !note.is_trashed && note.is_todo,
                ScopeFilter::All => {
                    if note.is_trashed {
                        return false;
                    }
                    if note.is_todo {
                        if active_folder.is_some() {
                            return show_tasks_in_notebooks || active_folder_is_tasks;
                        }
                        if active_tag.is_none() && !show_tasks_in_all_notes {
                            return false;
                        }
                    }
                    true
                }
            }
        })
        .filter(|note| {
            if global_search {
                return true;
            }
            match active_folder {
                Some(fid) => {
                    note.folder_id == fid
                        || child_folder_ids.iter().any(|c| *c == note.folder_id)
                }
                None => true,
            }
        })
        .filter(|note| {
            if global_search {
                return true;
            }
            match active_tag {
                Some(tag) => note.tags.iter().any(|t| t == tag),
                None => true,
            }
        })
        .filter(|note| {
            if query.is_empty() {
                return true;
            }
            note.title.to_lowercase().contains(&query)
                || note.body_smart.to_lowercase().contains(&query)
                || note.body_verbatim.to_lowercase().contains(&query)
                || note.tags.iter().any(|t| t.to_lowercase().contains(&query))
        })
        .collect();

    result.sort_by(|a, b| {
        if scope == ScopeFilter::Todo && !global_search {
            let done_cmp = a.todo_completed.is_some().cmp(&b.todo_completed.is_some());
            if done_cmp != std::cmp::Ordering::Equal {
                return done_cmp;
            }
            return match sort_order {
                SortOrder::DueAsc => a
                    .todo_due
                    .unwrap_or(i64::MAX)
                    .cmp(&b.todo_due.unwrap_or(i64::MAX))
                    .then_with(|| b.todo_priority.cmp(&a.todo_priority))
                    .then_with(|| b.user_updated_time.cmp(&a.user_updated_time)),
                SortOrder::PriorityDesc => b
                    .todo_priority
                    .cmp(&a.todo_priority)
                    .then_with(|| {
                        a.todo_due
                            .unwrap_or(i64::MAX)
                            .cmp(&b.todo_due.unwrap_or(i64::MAX))
                    })
                    .then_with(|| b.user_updated_time.cmp(&a.user_updated_time)),
                SortOrder::UpdatedDesc => b.user_updated_time.cmp(&a.user_updated_time),
                SortOrder::CreatedDesc => b.user_created_time.cmp(&a.user_created_time),
                SortOrder::TitleAsc => a.title.to_lowercase().cmp(&b.title.to_lowercase()),
            };
        }
        b.is_starred.cmp(&a.is_starred).then_with(|| match sort_order {
            SortOrder::DueAsc => a
                .todo_due
                .unwrap_or(i64::MAX)
                .cmp(&b.todo_due.unwrap_or(i64::MAX))
                .then_with(|| b.user_updated_time.cmp(&a.user_updated_time)),
            SortOrder::PriorityDesc => b
                .todo_priority
                .cmp(&a.todo_priority)
                .then_with(|| b.user_updated_time.cmp(&a.user_updated_time)),
            SortOrder::UpdatedDesc => b.user_updated_time.cmp(&a.user_updated_time),
            SortOrder::CreatedDesc => b.user_created_time.cmp(&a.user_created_time),
            SortOrder::TitleAsc => a.title.to_lowercase().cmp(&b.title.to_lowercase()),
        })
    });

    result
}

/// Groups already filtered notes by local calendar day (YYYY-MM-DD, newest first).
pub fn group_notes_by_day(notes: &[&Note]) -> Vec<DayGroup> {
    let mut map: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for note in notes {
        let day_key = format_day_key(note.user_updated_time);
        map.entry(day_key).or_default().push(note.id.clone());
    }
    map.into_iter()
        .rev()
        .map(|(day_key, note_ids)| DayGroup { day_key, note_ids })
        .collect()
}

fn format_day_key(timestamp_ms: i64) -> String {
    let dt: DateTime<Local> = Local
        .timestamp_millis_opt(timestamp_ms)
        .single()
        .unwrap_or_else(Local::now);
    dt.format("%Y-%m-%d").to_string()
}
