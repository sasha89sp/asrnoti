pub mod audio_policy;
pub mod config;
pub mod events;
pub mod markdown;
pub mod models;
pub mod sync_merge;

pub use audio_policy::{
    detect_silence_rms, evaluate_recording_duration, strip_codeword_suffix, RecordingEvaluation,
    StreamingSessionMeta,
};
pub use config::{
    merge_portable_configs, AndroidConfig, AppConfig, AudioPolicyConfig, AutostartMethod,
    ConfigMergeOutcome, EditorFontSize, GeminiConfig, HotkeyConfig, JoplinImportStrategy, Language,
    MobileStatusBarPos, OfflineSttMode, PasteMode, PortableSyncConfig, SidebarMode, ThemeMode,
    UnlockMode, WebDavConfig, WindowsConfig,
};
pub use events::{
    filter_and_sort_notes, group_notes_by_day, AppCommand, AppEvent, DayGroup, EditorViewMode,
    NoteVariant, ScopeFilter, SettingsTab, SortOrder,
};
pub use markdown::{
    apply_markdown_action, auto_continue_list, compute_stats, extract_internal_links, extract_toc,
    parse_preview_blocks, replace_all_in_note, toggle_markdown_checkbox_at_line, CursorMemory,
    MarkdownAction, PreviewBlock, PreviewBlockKind, TextStats, TocHeading, UndoRedoHistory,
};
pub use models::{
    generate_joplin_id, is_valid_joplin_id, MarkupLanguage, Note, NoteRevision, Notebook, Resource,
    SttJob, SttStatus, SyncState,
};
pub use sync_merge::{merge_notes, plan_joplin_import, ImportAction, ImportReport, MergeOutcome};
