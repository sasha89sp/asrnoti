pub mod action_history;
pub mod ai_agent;
pub mod ai_studio;
pub mod audio_policy;
pub mod coding_workspace;
pub mod config;
pub mod config_sync;
pub mod dictation_history;
pub mod display_prefs;
pub mod editor_state;
pub mod engine_config;
pub mod events;
pub mod html_to_md;
mod html_to_md_helpers;
pub mod integrity;
pub mod local_llm_config;
pub mod markdown;
pub mod markdown_preview;
pub mod markdown_preview_wrap;
pub mod models;
pub mod note_undo;
pub mod sync_merge;
pub mod table_formula;
pub mod table_formula_lexer;
pub mod table_grid_ops;
pub mod table_models;
pub mod table_ops;
pub mod table_types_extra;
pub mod update;
pub mod widget;

pub use action_history::{ActionHistory, ActionRecord, MAX_ACTION_HISTORY};
pub use ai_agent::{extract_thinking_segments, summarize_tool_call};
pub use ai_studio::{
    default_offline_vision_catalog, estimate_context_tokens, extract_joplin_links,
    format_token_count_short, is_informational_question, is_local_context_overflow,
    is_vision_capable_model, preserve_joplin_links, token_badge_tone, wants_note_target,
    wants_table_target, wants_tasks_target, AiChatRole, AiContextItem, AiContextItemKind,
    AiCustomCommand, AiEngineKind, AiStudioMessage, AiStudioPrefs, AiStudioSession, AiTargetKind,
    LocalVisionModelEntry,
};
pub use audio_policy::{
    detect_silence_rms, evaluate_recording_duration, strip_codeword_suffix, RecordingEvaluation,
    StreamingSessionMeta,
};
pub use coding_workspace::{
    is_ignored_workspace_rel_path, is_safe_auto_command, sanitize_rel_project_path,
    summarize_coding_tool_call, CodingAgentToolKind, CodingAgentToolRequest, CodingAiPlan,
    CodingFileAction, CodingWorkspaceConfig, ProposedCodeFile, ProposedShellCommand,
};
pub use config::{
    AndroidConfig, AppConfig, AudioPolicyConfig, AutostartMethod, DesktopWidgetConfig,
    EditorFontSize, GeminiConfig, HotkeyConfig, JoplinImportStrategy, Language, LocalLlmConfig,
    LocalLlmGpuBackend, LocalLlmProvider, LocalLlmUsageMode, MobileStatusBarPos,
    NotificationConfig, NotificationDeliveryMode, OfflineSttMode, PasteMode, SidebarMode,
    ThemeMode, UnlockMode, WebDavConfig, WindowsConfig,
};
pub use config_sync::{merge_portable_configs, ConfigMergeOutcome, PortableSyncConfig};
pub use dictation_history::{
    format_retention_label, prune_dictation_history, push_and_prune_dictation_history,
    ClipboardDictationEntry,
};
pub use display_prefs::{
    bg_mode_label, clamp_notes_line_height_pct, cycle_tables_font_family, font_preset_label,
    html_to_plain_text, normalize_bg_mode, normalize_font_family_key, parse_font_size_input,
    strip_markdown_to_plain_text, DisplayPrefs, BG_MODES, NOTES_FONT_PRESETS,
    NOTES_FONT_SIZE_PRESETS_PX10, TABLES_FONT_PRESETS, TABLES_FONT_SIZE_PRESETS,
};
pub use editor_state::{
    estimate_byte_offset_from_cursor_px, find_closest_occurrence, EditorViewMemory,
    PersistedEditorSelection,
};
pub use engine_config::{
    EnginesConfig, ExcelImportEngine, MarkdownPreviewEngine, TableFormulaEngine,
};
pub use events::{
    filter_and_sort_notes, filter_and_sort_notes_with_options, group_notes_by_day, AppCommand,
    AppEvent, DayGroup, EditorViewMode, NoteVariant, ScopeFilter, SettingsTab, SortOrder,
};
pub use html_to_md::{
    extract_cf_html_fragment, html_to_markdown, is_rich_html_worth_converting,
};
pub use integrity::{
    compute_integrity_summary, compute_integrity_summary_full, normalize_line_endings,
    normalized_note_char_count, IntegritySummary,
};
pub use markdown::{
    apply_auto_list_continuation, apply_markdown_action, apply_markdown_action_at,
    auto_continue_list, compute_stats, estimate_edit_cursor, extract_internal_links, extract_toc,
    format_markdown_selection, replace_all_in_note, CursorMemory, MarkdownAction,
    NoteLocalSnapshot, NoteUndoEntry, TextStats, TocHeading, UndoRedoHistory,
};
pub use note_undo::MAX_NOTE_UNDO_STEPS;
pub use markdown_preview::{
    html_to_clean_lines, parse_inline_spans, parse_preview_blocks, toggle_markdown_checkbox_at_line,
    PreviewBlock, PreviewBlockKind, PreviewSpan, PreviewTableCell,
};
pub use markdown_preview_wrap::wrap_preview_spans;
pub use models::{
    derive_voice_note_title, generate_joplin_id, is_placeholder_note_title, is_valid_joplin_id,
    next_repeat_due_ms, MarkupLanguage, Note, NoteRevision, Notebook, Resource, SttJob, SttStatus,
    SyncState,
};
pub use sync_merge::{merge_notes, plan_joplin_import, ImportAction, ImportReport, MergeOutcome};
pub use table_formula::evaluate_sheet;
pub use table_formula_lexer::{
    extract_formula_references, format_a1_ref, offset_formula_for_fill, parse_a1_ref,
    shift_formula_refs, ParsedCellRef,
};
pub use table_grid_ops::{
    collect_column_autocomplete, compute_selection_stats, delete_col, delete_row,
    fill_range_from_anchor, find_matches_in_sheet, insert_col, insert_rows_bulk, sort_sheet_rows,
    toggle_merge_range,
};
pub use table_models::{
    CellAlign, CellBorderStyle, CellNumberFormat, CellStyle, Sheet, SheetMergeRange, SheetSnapshot,
    SheetUndoStack, TableCell, Workbook, DEFAULT_TABLE_COLS, DEFAULT_TABLE_ROWS, MAX_TABLE_COLS,
    MAX_TABLE_ROWS, MAX_TABLE_SHEETS_PER_WORKBOOK,
};
pub use table_ops::{
    col_to_letters, create_new_month_template_sheet, excel_serial_to_ru_date, format_cell_ref,
    format_clipboard_tsv, format_evaluated_display, format_grouped_number, letters_to_col,
    normalize_ru_date_text, parse_cell_ref_coords, parse_clipboard_html_table,
    parse_clipboard_table_grid, parse_localized_number, parse_tsv_csv_grid,
};
pub use table_types_extra::{
    clamp_table_text_scale, clamp_table_zoom, AiParsingProfile, EvaluatedCell, ExcelImportReport,
    FormulaRefHighlight, GlobalSearchResult, GlobalSearchScope, SelectionStats, SheetCursorState,
    SheetRevision, TableViewMemory, WorkbookViewPosition,
};
pub use update::{
    current_build_num, current_build_sha, current_is_dev_build, current_version_display,
    default_github_update_repo, default_github_update_repo_string, is_candidate_newer,
    is_newer_version, normalize_github_repo, parse_checksums_txt, parse_release_candidate_meta,
    parse_semver_tuple, CurrentBuildInfo, LatestReleaseInfo, ParsedCandidateMeta,
    UpdateCheckOutcome, UpdatePhase, UpdatePlatform, FALLBACK_GITHUB_UPDATE_REPO,
};
pub use widget::{
    build_widget_snapshot_items, clamp_widget_opacity, compute_quick_task_due_ms,
    filter_widget_items, format_widget_due_label, WidgetPendingQuickTask, WidgetPeriod,
    WidgetPlacement, WidgetSnapshotPayload, WidgetTaskSnapshotItem, WidgetViewMode,
};
