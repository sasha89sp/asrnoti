pub mod ai_assistant;
pub mod ai_local_stream;
pub mod ai_panel;
pub mod ai_response_clean;
pub mod ai_studio_media;
pub mod ai_studio_stream;
pub mod ai_web_agent;
pub mod archive_unpack;
pub mod atomic_fs;
pub mod audio_capture;
pub mod audio_playback;
pub mod audio_stream;
pub mod backup;
pub mod batch_tasks;
pub mod coding_agent;
pub mod crypto;
pub mod gemini_client;
pub mod github_actions;
pub mod github_client;
pub mod joplin_format;
pub mod joplin_io;
pub mod joplin_raw;
pub mod local_llm_catalog;
pub mod local_llm_client;
pub mod local_llm_devices;
pub mod local_llm_discover;
pub mod local_llm_gpu;
pub mod local_llm_install;
pub mod local_llm_plans;
pub mod local_llm_server;
pub mod local_stt;
pub mod local_stt_install;
pub mod markdown_comrak;
pub mod markdown_import;
mod markdown_preview_shared;
pub mod markdown_pulldown;
pub mod note_pdf;
pub mod os_stt;
pub mod self_update;
pub mod sqlite_ai_studio;
pub mod sqlite_cache;
pub mod sqlite_global_search;
pub mod sqlite_history;
pub mod sqlite_notes;
pub mod sqlite_schema;
pub mod sqlite_store;
pub mod sqlite_tables;
pub mod storage;
pub mod stt;
pub mod stt_manager;
pub mod table_excel;
pub mod table_excel_umya;
pub mod table_ironcalc;
pub mod table_pdf;
pub mod table_sync;
pub mod task_extractor;
pub mod vault_manager;
pub mod web_tools;
pub mod webdav_blobs;
pub mod webdav_client;
pub mod webdav_sync;
pub mod workspace_fs;

pub use atomic_fs::{
    check_schema_compatibility, load_json_or_default, resolve_confined_path, save_json_atomic,
    write_atomic, FsError, SchemaCompatibility, VersionMeta,
};
pub use audio_capture::{
    push_global_external_pcm, register_external_capture_hooks, AudioCaptureController,
};
pub use audio_playback::{
    parse_wav_pcm16, register_external_playback_hooks, AudioPlaybackController,
};
pub use audio_stream::{
    encode_pcm16_to_wav, ingest_external_audio_file, recover_session_wav,
    scan_interrupted_sessions, AudioStreamError, FinalizedAudio, StreamingRecorder,
};
pub use backup::{
    create_vnbak_backup, list_vnbak_backups, restore_vnbak_backup, upload_vnbak_to_webdav,
    BackupError,
};
pub use ai_assistant::{
    parse_ai_assistant_response, run_ai_assistant_hybrid, run_ai_assistant_turn,
    summarize_notes_hybrid, AiAssistantTurnResult, AiChatMessage,
};
pub use ai_panel::{
    build_sheet_ai_context, detect_duplicate_row, parse_universal_ai_response, quick_action_prompt,
    run_ai_studio_streaming_request, AiAttachmentInput, AiModelTier, AiPanelContextMode,
    AiPanelRequest, AiPanelResult, AiTableProposedRow, AiTableScope, QueuedReceiptItem,
};
pub use ai_local_stream::stream_local_llm_multimodal;
pub use ai_studio_media::{
    attachment_sha256_hex, compress_image_for_ai, decrypt_queued_payload_e2ee,
    encrypt_queued_payload_e2ee,
};
pub use ai_studio_stream::{stream_gemini_multimodal, stream_gemini_multimodal_with_search};
pub use ai_web_agent::run_local_llm_with_web_tools;
pub use local_llm_discover::{discover_local_models, pull_ollama_model, DiscoveredLocalModel};
pub use batch_tasks::{parse_flexible_due_string, parse_offline_task_list, DraftTaskItem};
pub use coding_agent::{
    build_coding_prompts, coding_quick_action_prompt, parse_coding_ai_response,
    run_coding_llm_turn, CodingParsedResponse,
};
pub use crypto::{derive_master_key, generate_recovery_key, CryptoError, CryptoVault};
pub use gemini_client::{is_stt_specialized_model, GeminiClient};
pub use github_actions::{
    github_fetch_run_failure_summary, github_list_workflow_runs, GitHubWorkflowRun,
};
pub use github_client::{
    github_commit_files, github_fetch_tree, github_list_branches, github_read_file,
    github_verify_and_list_repos, GitHubCommitOutcome, GitHubRepoInfo, GitHubTreeEntry,
};
pub use joplin_format::{
    parse_joplin_raw, serialize_note_raw, serialize_notebook_raw, JoplinItem,
};
pub use joplin_io::{
    export_jex_archive, export_plain_markdown_dir, import_jex_archive, JoplinIoError,
};
pub use joplin_raw::{export_joplin_raw_dir, import_joplin_raw_dir};
pub use local_llm_catalog::{
    default_local_llm_catalog, find_llama_server_binary, list_local_llm_models,
    resolve_active_gguf_and_mmproj, resolve_active_gguf_path, LocalLlmModelInfo,
};
pub use local_llm_client::{
    extract_tasks_local_llm, normalize_llm_endpoint_url, postprocess_transcript_local_llm,
    resolve_llm_target, run_local_llm_assistant_turn, summarize_notes_local_llm,
    test_local_llm_connection,
};
pub use local_llm_devices::LlamaGpuDevice;
pub use local_llm_gpu::{
    cached_or_saved_llama_devices, describe_installed_backend_badge, detect_installed_llama_backend,
    has_cached_device_probe, has_nvidia_gpu_windows, needs_backend_reinstall,
    probe_and_cache_llama_devices,
};
pub use local_llm_install::{
    delete_gguf_model, download_gguf_model, download_gguf_with_mmproj,
    install_windows_llama_server, install_windows_llama_server_for_backend,
};
pub use local_llm_server::{
    local_llm_active_gpu_short_name, local_llm_active_offload_label, local_llm_server_pid,
    local_llm_server_running_info, shutdown_local_llm_server, tick_local_llm_idle_unload,
};
pub use local_stt::{has_runtime_binary_for_engine, run_local_offline_stt, LocalTranscript};
pub use local_stt_install::install_windows_runtime_binary;
pub use markdown_comrak::{parse_preview_blocks_comrak, parse_preview_blocks_with_engine};
pub use markdown_import::{
    import_markdown_files, parse_plain_markdown_doc, ParsedMarkdownImport,
};
pub use markdown_pulldown::parse_preview_blocks_pulldown;
pub use note_pdf::{export_note_to_pdf, render_note_pdf_bytes};
pub use os_stt::{has_os_system_stt, register_external_os_stt_hook, run_os_system_stt};
pub use self_update::{check_latest_github_release, download_and_verify_update, UpdateError};
pub use sqlite_store::SqliteNoteStore;
pub use storage::{
    cleanup_orphan_blobs, starter_workspace_seed, BackupManifest, FtsHit, NoteStore, StorageError,
    VaultMeta, CURRENT_SCHEMA_VERSION,
};
pub use stt::{
    build_gemini_endpoint_url, default_offline_models_catalog, resolve_active_offline_model_id,
    validate_proxy_url, OfflineModelInfo, SttEngine, SttEngineKind, SttError, SttRequest,
    SttResult,
};
pub use stt_manager::{
    route_transcription, route_transcription_with_local_llm, DownloadProgress,
    OfflineModelManager, RoutedTranscript,
};
pub use table_excel::{export_sheet_to_csv, export_workbook_to_xlsx, import_excel_or_csv};
pub use table_excel_umya::{import_excel_or_csv_with_engine, import_excel_styled_umya};
pub use table_ironcalc::{
    evaluate_sheet_ironcalc, evaluate_sheet_with_engine, evaluate_sheet_with_engine_status,
    normalize_formula_for_ironcalc, FormulaEvalOutcome,
};
pub use table_pdf::{export_sheet_to_pdf, render_sheet_pdf_bytes};
pub use table_sync::{sync_tables_chunked, TableSyncOutcome};
pub use task_extractor::{
    detect_and_strip_voice_task_trigger, format_tasks_markdown, parse_extracted_tasks,
    ExtractedTask,
};
pub use vault_manager::{
    decode_integrity_from_header, encode_integrity_into_header, VaultError, VaultHeader,
    VaultManager,
};
pub use web_tools::{
    execute_web_tool_call, fetch_weather_open_meteo, fetch_webpage_text, parse_web_tool_call,
    search_web_free, validate_public_http_url, web_tools_system_hint, WebToolCall,
};
pub use webdav_client::{WebDavClient, WebDavError};
pub use webdav_sync::{
    fetch_remote_integrity, run_bidirectional_sync, ConflictRecord, SyncError, SyncOutcome,
    TableSyncPayload,
};
pub use workspace_fs::{
    apply_proposed_code_files, read_workspace_file_text, resolve_workspace_child,
    rollback_code_files, run_sandboxed_command, scan_workspace_files, CodingRollbackBatch,
    CodingRollbackEntry, CommandExecResult, WorkspaceFileEntry,
};
