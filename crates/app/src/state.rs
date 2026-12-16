use crate::ai_assistant_controller::AiAssistantState;
use crate::boot_guard::{evaluate_boot_version, finalize_upgrade_backup};
use crate::local_llm_controller::LocalLlmUiState;
use chrono::{Local, Utc};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::time::{Duration, Instant};
use voicenote_core::{
    compute_integrity_summary_full, generate_joplin_id, prune_dictation_history, ActionHistory,
    AppConfig, AutostartMethod, ClipboardDictationEntry, CursorMemory, EditorViewMemory,
    EditorViewMode, IntegritySummary, Note, NoteVariant, ScopeFilter, SortOrder,
    StreamingSessionMeta, UndoRedoHistory, UnlockMode,
};
use voicenote_infra::{
    cleanup_orphan_blobs, load_json_or_default, save_json_atomic, scan_interrupted_sessions,
    AudioCaptureController, AudioPlaybackController, ConflictRecord, OfflineModelManager,
    SqliteNoteStore, VaultManager,
};
use voicenote_platform::{
    collect_process_diagnostics, install_panic_crash_logger, load_dpapi_secrets,
    read_crash_log_tail, sanitize_log_text, save_dpapi_secrets, start_windows_hotkeys,
    sync_windows_autostart, AndroidPermissionState, HotkeyStatus, PlatformAdapter,
    ProcessDiagnostics, StoredSecrets,
};

#[derive(Debug, Clone)]
pub enum PendingUndo { RestoreTrash(Vec<String>) }

pub struct AppState {
    pub platform: Box<dyn PlatformAdapter>,
    pub config: AppConfig,
    pub store: Box<dyn voicenote_infra::NoteStore>,
    pub vault_manager: VaultManager,
    pub model_manager: OfflineModelManager,
    pub undo_history: UndoRedoHistory,
    pub action_history: ActionHistory,
    pub cursor_memory: CursorMemory,
    pub editor_memory: EditorViewMemory,
    pub ai_assistant: AiAssistantState,
    pub ai_panel: crate::ai_panel_state::UniversalAiPanelState,
    pub coding: crate::coding_state::CodingRuntimeState,
    pub tables: crate::table_state::TableAppState,
    pub local_integrity: IntegritySummary,
    pub remote_integrity: Option<IntegritySummary>,
    pub active_scope: ScopeFilter,
    pub active_folder: Option<String>,
    pub active_tag: Option<String>,
    pub search_query: String,
    pub sort_order: SortOrder,
    pub todo_sort_order: SortOrder,
    pub selected_note_id: Option<String>,
    pub checked_ids: BTreeSet<String>,
    pub pending_note_move_id: Option<String>,
    pub note_variant: NoteVariant,
    pub view_mode: EditorViewMode,
    pub is_recording: bool, pub clipboard_dictation_mode: bool,
    pub is_audio_playing: bool, pub mic_testing: bool,
    pub available_mics: Vec<String>,
    pub playback: AudioPlaybackController,
    pub model_download_progress: HashMap<String, (u8, String)>,
    pub runtime_download_progress: HashMap<String, u8>,
    pub model_download_error: String,
    pub stt_retry_in_flight: HashSet<String>,
    pub stt_last_retry_at: HashMap<String, Instant>,
    pub reminded_task_ids: HashMap<String, i64>,
    pub last_revision_at: HashMap<String, i64>,
    pub window_hidden: bool, pub append_recording: bool, pub integrity_dirty: bool, pub dictation_history: Vec<ClipboardDictationEntry>,
    pub recording_started_at: Option<Instant>,
    pub last_undo_snapshot_at: Option<Instant>,
    pub saved_clipboard_before_md: Option<String>,
    pub last_md_pasted_chars: usize,
    pub settings_dirty_at: Option<Instant>,
    pub last_note_mutation_at: Option<Instant>,
    pub startup_sync_pending: bool,
    pub last_sync_error_at: Option<Instant>,
    pub sync_in_flight: bool,
    pub last_foreground_hwnd: isize,
    pub last_transcript: String,
    pub sync_rev: u64,
    pub device_id: String,
    pub gemini_api_key: String,
    pub gemini_test_status: String,
    pub gemini_key_state: i32, // 0=unset/untested, 1=testing, 2=ok, 3=error
    pub local_llm_api_key: String,
    pub local_llm_ui: LocalLlmUiState,
    pub webdav_password: String,
    pub github_token: String,
    pub webdav_test_status: String,
    pub sqlcipher_key_hex: String,
    pub vault_master_hex: String,
    pub joplin_report_text: String,
    pub pending_conflicts: Vec<ConflictRecord>,
    pub cmd_palette_query: String,
    pub interrupted_sessions: Vec<StreamingSessionMeta>,
    pub started_at: Instant,
    pub hotkey_status: HotkeyStatus,
    pub android_permissions: AndroidPermissionState,
    pub diagnostics: ProcessDiagnostics, pub bottleneck: crate::bottleneck_monitor::BottleneckMonitor,
    pub crash_log_tail: String,
    pub event_log: Vec<String>,
    pub error_count: usize,
    pub downgrade_warning: String,
    pub pending_undo: Option<PendingUndo>,
    pub toast_message: String, pub toast_expires_at: Option<Instant>,
    pub update: crate::update_controller::UpdateRuntimeState,
}

impl AppState {
    pub fn bootstrap(platform: Box<dyn PlatformAdapter>) -> Self {
        let started_at = Instant::now();
        let paths = platform.paths().clone();
        let _ = paths.ensure_dirs();
        install_panic_crash_logger(paths.crash_log_path.clone());

        let mut event_log = Vec::new();
        let mut config: AppConfig = load_json_or_default(&paths.config_path).unwrap_or_else(|err| {
            event_log.push(format!("[boot] config fallback: {err}"));
            AppConfig::default()
        });
        if matches!(config.gemini.stt_model.trim(), "" | "gemini-4-hydrogen" | "gemini-2.5-flash") {
            config.gemini.stt_model = "gemini-3.5-flash-lite".into();
        }
        if matches!(config.gemini.summary_model.trim(), "" | "gemini-3.5-transcribe" | "gemini-4-hydrogen" | "gemini-2.5-flash" | "gemini-2.5-pro") {
            config.gemini.summary_model = "gemini-3.5-flash-lite".into();
        }

        let hotkey_status = if !platform.is_mobile() { start_windows_hotkeys(&config.windows.hotkeys) } else { HotkeyStatus::default() };
        if config.windows.autostart_enabled && config.windows.auto_repair_portable_path {
            let _ = sync_windows_autostart(true, config.windows.autostart_minimized, config.windows.autostart_method == AutostartMethod::Shortcut);
        }

        let boot_guard = evaluate_boot_version(&paths, &mut event_log);
        let mut secrets = load_dpapi_secrets(&paths.secrets_path);
        let valid_db_key = secrets.sqlcipher_key_hex.len() == 64 && secrets.sqlcipher_key_hex.bytes().all(|b| b.is_ascii_hexdigit());
        if !valid_db_key {
            secrets.sqlcipher_key_hex = format!("{}{}", generate_joplin_id(), generate_joplin_id());
            let _ = save_dpapi_secrets(&paths.secrets_path, &secrets);
        }
        let sqlcipher_key_hex = secrets.sqlcipher_key_hex.clone();
        let vault_master_hex = if config.webdav.unlock_mode == UnlockMode::OsKeystore { secrets.vault_master_hex.clone() } else { String::new() };

        let mut vault_manager = VaultManager::load(paths.db_dir.join("vault.meta"));
        if vault_manager.is_initialized()
            && config.webdav.unlock_mode == UnlockMode::OsKeystore
            && !vault_master_hex.is_empty()
            && !(platform.is_mobile() && config.android.biometric_keystore)
            && vault_manager.unlock_with_raw_key_hex(&vault_master_hex).is_ok()
        {
            event_log.push("[vault] Разблокировано через Keystore/DPAPI ОС".into());
        }
        let sync_rev = vault_manager.header().rev.max(1);
        let db_path = paths.db_dir.join("voicenote.db");
        let mut startup_warning = boot_guard.downgrade_warning.clone();
        let mut store: Box<dyn voicenote_infra::NoteStore> = if !startup_warning.is_empty() {
            Box::new(SqliteNoteStore::open_in_memory().expect("SQLite fallback failed"))
        } else {
            match SqliteNoteStore::open_with_retry(&db_path, Some(&sqlcipher_key_hex), 5) {
                Ok(sql) => {
                    finalize_upgrade_backup(&boot_guard, &sql, &paths, &vault_manager, usize::from(config.webdav.backup_retention_count), &mut event_log);
                    event_log.push(format!("[db] SQLite + FTS5 открыт: {}", db_path.display()));
                    Box::new(sql)
                }
                Err(err) => {
                    event_log.push(format!("[db][ERR] {err}; fallback in-memory"));
                    startup_warning = format!("Не удалось открыть БД ({err}). Включён безопасный временный режим (файлы на диске не изменены). Перезапустите AsrQ или восстановите бэкап в Настройках.");
                    Box::new(SqliteNoteStore::open_in_memory().expect("SQLite fallback failed"))
                }
            }
        };

        if let Ok(purged) = store.purge_old_trash(config.trash_retention_days) {
            if purged > 0 { event_log.push(format!("[db] Автоочистка корзины: удалено {purged} шт.")); }
        }
        let _ = store.prune_revisions_older_than(config.revision_retention_days);
        let orphan_blobs = cleanup_orphan_blobs(&paths.blobs_dir, store.as_ref());
        if orphan_blobs > 0 { event_log.push(format!("[storage] Удалено сиротских блобов: {orphan_blobs}")); }

        let interrupted_sessions = scan_interrupted_sessions(&paths.blobs_dir);
        let init_notes = store.list_notes();
        let init_nbs = store.list_notebooks();
        let local_integrity = compute_integrity_summary_full(&init_nbs, &init_notes, &store.list_workbooks(), &store.list_sheets(None));
        let remote_integrity = vault_manager.decoded_integrity();
        let editor_memory: EditorViewMemory =
            load_json_or_default(&paths.data_root.join("editor_state.json")).unwrap_or_default();
        let tables = crate::table_state::TableAppState::bootstrap(store.as_mut(), &paths.data_root, platform.is_mobile());
        let ai_panel = crate::ai_panel_state::UniversalAiPanelState::bootstrap(store.as_ref(), &paths.data_root);
        let mut dictation_history: Vec<ClipboardDictationEntry> =
            load_json_or_default(&paths.data_root.join(crate::dictation_controller::DICTATION_HISTORY_FILE))
                .unwrap_or_default();
        prune_dictation_history(&mut dictation_history, config.windows.clipboard_history_retention_days, Utc::now().timestamp_millis());
        let selected_note_id = init_notes.first().map(|n| n.id.clone());
        let (action_history, undo_history) = crate::history_sync::bootstrap_undo_history(store.as_ref(), selected_note_id.as_deref());
        let model_manager = OfflineModelManager::new(paths.models_dir.clone());
        let error_count = event_log.iter().filter(|l| l.contains("[ERR]")).count();
        let diagnostics = collect_process_diagnostics(
            platform.target_os(),
            &paths,
            started_at,
            init_notes.len(),
            init_nbs.len(),
            &hotkey_status,
            error_count,
        );
        let crash_log_tail = read_crash_log_tail(&paths.crash_log_path, 60);
        event_log.push(format!(
            "[boot] platform={:?} data={} writable={} integrity=#{}",
            platform.target_os(),
            platform.display_data_path(),
            diagnostics.data_dir_writable,
            local_integrity.hash6
        ));
        event_log.reverse();

        let startup_sync_pending = config.webdav.auto_sync_triggers;
        let (notes_sort_order, todo_sort_order) = (config.notes_sort_order, config.todo_sort_order);
        let mut s = Self {
            platform,
            config,
            store,
            vault_manager,
            model_manager,
            undo_history,
            action_history,
            cursor_memory: CursorMemory::default(),
            editor_memory,
            ai_assistant: AiAssistantState::default(),
            ai_panel,
            coding: crate::coding_state::CodingRuntimeState::new(),
            tables,
            local_integrity,
            remote_integrity,
            active_scope: ScopeFilter::All,
            active_folder: None,
            active_tag: None,
            search_query: String::new(),
            sort_order: notes_sort_order,
            todo_sort_order,
            selected_note_id,
            checked_ids: BTreeSet::new(),
            pending_note_move_id: None,
            note_variant: NoteVariant::Smart,
            view_mode: EditorViewMode::Edit,
            is_recording: false, clipboard_dictation_mode: false,
            is_audio_playing: false, mic_testing: false,
            available_mics: AudioCaptureController::list_input_devices(),
            playback: AudioPlaybackController::new(),
            model_download_progress: HashMap::new(),
            runtime_download_progress: HashMap::new(),
            model_download_error: String::new(),
            stt_retry_in_flight: HashSet::new(),
            stt_last_retry_at: HashMap::new(),
            reminded_task_ids: HashMap::new(), last_revision_at: HashMap::new(),
            window_hidden: false, append_recording: false, integrity_dirty: false, dictation_history,
            recording_started_at: None,
            last_undo_snapshot_at: None,
            saved_clipboard_before_md: None,
            last_md_pasted_chars: 0,
            settings_dirty_at: None,
            last_note_mutation_at: None,
            startup_sync_pending,
            last_sync_error_at: None,
            sync_in_flight: false,
            last_foreground_hwnd: 0,
            last_transcript: String::new(),
            sync_rev,
            device_id: generate_joplin_id(),
            gemini_api_key: secrets.gemini_api_key.clone(),
            gemini_test_status: String::new(),
            gemini_key_state: 0,
            local_llm_api_key: secrets.local_llm_api_key.clone(),
            local_llm_ui: LocalLlmUiState::default(),
            webdav_password: secrets.webdav_password.clone(),
            github_token: secrets.github_token.clone(),
            webdav_test_status: String::new(),
            sqlcipher_key_hex,
            vault_master_hex,
            joplin_report_text: String::new(),
            pending_conflicts: Vec::new(),
            cmd_palette_query: String::new(),
            interrupted_sessions,
            started_at,
            hotkey_status,
            android_permissions: AndroidPermissionState {
                record_audio_granted: true,
                notifications_granted: true,
                battery_unrestricted: true,
            },
            bottleneck: crate::bottleneck_monitor::BottleneckMonitor::new(diagnostics.ram_mb),
            diagnostics,
            crash_log_tail, event_log, error_count,
            downgrade_warning: startup_warning,
            pending_undo: None, toast_message: String::new(), toast_expires_at: None,
            update: crate::update_controller::UpdateRuntimeState::default(),
        };
        crate::widget_controller::replay_pending_widget_actions(&mut s);
        crate::widget_controller::export_tasks_widget_snapshot(&s);
        s
    }

    pub fn mark_note_mutated(&mut self) {
        self.last_note_mutation_at = Some(Instant::now());
        self.integrity_dirty = false;
        self.recompute_local_integrity();
    }

    pub fn mark_note_mutated_deferred(&mut self) {
        self.last_note_mutation_at = Some(Instant::now());
        self.integrity_dirty = true;
    }

    pub fn recompute_local_integrity(&mut self) {
        let nbs = self.store.list_notebooks();
        let notes = self.store.list_notes();
        self.local_integrity = compute_integrity_summary_full(&nbs, &notes, &self.store.list_workbooks(), &self.store.list_sheets(None));
        crate::widget_controller::export_tasks_widget_snapshot(self);
    }

    pub fn persist_editor_memory(&self) {
        let path = self.platform.paths().data_root.join("editor_state.json");
        let _ = save_json_atomic(&path, &self.editor_memory);
    }

    pub fn should_notify_event(&self, kind: &str) -> bool {
        if !self.config.notifications_enabled || !self.config.notifications.enabled { return false; }
        match kind {
            "task" => self.config.notifications.notify_tasks,
            "transcription" => self.config.notifications.notify_transcription_done,
            "error" => self.config.notifications.notify_errors,
            _ => true,
        }
    }

    pub fn notification_options(&self, is_todo: bool) -> voicenote_platform::NotificationOptions {
        let dark = match self.config.theme {
            voicenote_core::ThemeMode::Dark => true,
            voicenote_core::ThemeMode::Light => false,
            voicenote_core::ThemeMode::System => self.platform.os_prefers_dark(),
        };
        let accent = if self.config.use_os_accent {
            self.platform.os_accent_hex()
        } else {
            self.config.accent_hex.clone()
        };
        let delivery = match self.config.notifications.delivery_mode {
            voicenote_core::NotificationDeliveryMode::Overlay => "overlay",
            voicenote_core::NotificationDeliveryMode::SystemOs => "system",
            voicenote_core::NotificationDeliveryMode::Both => "both",
        };
        voicenote_platform::NotificationOptions {
            delivery_mode: delivery.into(),
            sound_enabled: self.config.notifications.sound_enabled,
            duration_secs: self.config.notifications.duration_secs.clamp(3, 60),
            sticky: is_todo && self.config.notifications.sticky_tasks,
            dark_theme: dark,
            accent_hex: accent,
        }
    }

    pub fn bump_config_rev(&mut self) {
        let dev = self.device_id.clone();
        self.config.bump_config_rev(&dev);
    }

    pub fn persist_secrets(&self) {
        let master = if self.config.webdav.unlock_mode == UnlockMode::StrictPassword {
            String::new()
        } else {
            self.vault_master_hex.clone()
        };
        let secrets = StoredSecrets {
            gemini_api_key: self.gemini_api_key.clone(),
            webdav_password: self.webdav_password.clone(),
            local_llm_api_key: self.local_llm_api_key.clone(),
            sqlcipher_key_hex: self.sqlcipher_key_hex.clone(),
            vault_master_hex: master,
            github_token: self.github_token.clone(),
        };
        let _ = save_dpapi_secrets(&self.platform.paths().secrets_path, &secrets);
    }

    pub fn refresh_diagnostics(&mut self) {
        let note_count = self.store.list_notes().len();
        let notebook_count = self.store.list_notebooks().len();
        self.diagnostics = collect_process_diagnostics(
            self.platform.target_os(),
            self.platform.paths(),
            self.started_at,
            note_count,
            notebook_count,
            &self.hotkey_status,
            self.error_count,
        );
        self.bottleneck.sample_metrics(self.diagnostics.cpu_pct, self.diagnostics.ram_mb);
        self.crash_log_tail = read_crash_log_tail(&self.platform.paths().crash_log_path, 60);
    }

    pub fn reopen_store(&mut self) {
        let paths = self.platform.paths().clone();
        let db_path = paths.db_dir.join("voicenote.db");
        if let Ok(sql) = SqliteNoteStore::open_with_retry(&db_path, Some(&self.sqlcipher_key_hex), 4) {
            self.store = Box::new(sql);
            self.downgrade_warning.clear();
            if let Ok(cfg) = load_json_or_default::<AppConfig>(&paths.config_path) { self.config = cfg; }
            self.selected_note_id = self.store.list_notes().first().map(|n| n.id.clone());
            self.action_history = self.store.load_action_history();
            self.undo_history = UndoRedoHistory::new(voicenote_core::MAX_NOTE_UNDO_STEPS);
            if let Some(nid) = self.selected_note_id.clone() { crate::history_sync::ensure_note_undo_loaded(self, &nid); }
            self.tables = crate::table_state::TableAppState::bootstrap(self.store.as_mut(), &paths.data_root, self.platform.is_mobile());
            self.ai_panel.sessions = self.store.list_ai_sessions();
            let sid = self.tables.active_sheet_id.clone();
            crate::history_sync::ensure_sheet_undo_loaded(self, &sid);
            self.recompute_local_integrity();
            self.refresh_diagnostics();
        }
    }

    pub fn push_log(&mut self, msg: impl Into<String>) {
        let raw = msg.into();
        if raw.contains("Ошибка") || raw.contains("[ERR]") {
            self.error_count = self.error_count.saturating_add(1);
        }
        let now = Local::now().format("%H:%M:%S");
        let clean = sanitize_log_text(&raw);
        self.event_log.insert(0, format!("[{now}] {clean}"));
        self.event_log.truncate(80);
    }

    pub fn record_error(&mut self, msg: impl Into<String>) {
        self.error_count = self.error_count.saturating_add(1);
        let now = Local::now().format("%H:%M:%S");
        let clean = sanitize_log_text(&msg.into());
        self.event_log.insert(0, format!("[{now}] [ERR] {clean}"));
        self.event_log.truncate(80);
    }

    pub fn set_toast(&mut self, message: impl Into<String>, undo: Option<PendingUndo>) {
        let msg = message.into();
        let has_undo = undo.is_some();
        self.toast_message = msg;
        self.pending_undo = undo;
        self.toast_expires_at = if self.toast_message.is_empty() {
            None
        } else {
            Some(Instant::now() + Duration::from_secs(if has_undo { 7 } else { 4 }))
        };
    }

    pub fn selected_note(&self) -> Option<Note> {
        self.selected_note_id.as_deref().and_then(|id| self.store.get_note(id))
    }

    pub fn default_folder_id(&self) -> String {
        let folders = self.store.list_notebooks();
        folders.iter().find(|f| f.is_default_voice).or_else(|| folders.first()).map(|f| f.id.clone()).unwrap_or_default()
    }

    pub fn default_tasks_folder_id(&self) -> String {
        let folders = self.store.list_notebooks();
        folders.iter().find(|f| f.is_default_tasks)
            .or_else(|| folders.iter().find(|f| f.title.eq_ignore_ascii_case("Задачи") || f.title.eq_ignore_ascii_case("Tasks")))
            .map(|f| f.id.clone()).unwrap_or_else(|| self.default_folder_id())
    }

    pub fn urgent_todos_count(&self) -> usize {
        let soon_ms = Utc::now().timestamp_millis() + 86_400_000;
        self.store.list_notes().into_iter()
            .filter(|n| !n.is_trashed && n.is_todo && n.todo_completed.is_none())
            .filter(|n| n.todo_priority >= 2 || n.todo_due.map(|d| d <= soon_ms).unwrap_or(false))
            .count()
    }

    pub fn create_note(&mut self, is_todo: bool, from_template: bool) {
        let folder_id = self.active_folder.clone().unwrap_or_else(|| {
            if is_todo { self.default_tasks_folder_id() } else { self.default_folder_id() }
        });
        let title = if from_template {
            format!("План на {}", Local::now().format("%Y-%m-%d"))
        } else if is_todo { "Новая задача".to_string() } else { "Новая заметка".to_string() };
        let mut note = Note::new_text(folder_id, title, is_todo);
        if from_template {
            if let Some(tpl) = self.store.list_notes().into_iter().find(|n| !n.is_trashed && n.tags.iter().any(|t| t == "шаблон")) {
                note.body_smart = tpl.body_smart;
            } else {
                note.body_smart = "## Главные задачи\n- [ ] \n\n## Заметки дня\n- ".into();
            }
        } else if is_todo {
            note.body_smart = "- [ ] ".into();
        }
        let id = note.id.clone();
        let created_snap = note.clone();
        let _ = self.store.upsert_note(note);
        self.selected_note_id = Some(id.clone());
        let lbl = if is_todo { "Создана задача" } else { "Создана заметка" };
        self.action_history.record(lbl, vec![], vec![created_snap], vec![id], vec![], vec![], vec![], vec![]);
        crate::history_sync::persist_action_history(self);
        self.mark_note_mutated();
        self.push_log("Создана заметка в SQLite");
        self.set_toast("Заметка создана", None);
    }
}
