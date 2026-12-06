use crate::boot_guard::{evaluate_boot_version, finalize_upgrade_backup};
use chrono::{Local, Utc};
use std::collections::{BTreeSet, HashMap};
use std::time::{Duration, Instant};
use voicenote_core::{
    apply_markdown_action, generate_joplin_id, replace_all_in_note, AppConfig, AutostartMethod,
    EditorViewMode, MarkdownAction, Note, NoteRevision, NoteVariant, Notebook, ScopeFilter,
    SortOrder, StreamingSessionMeta, UndoRedoHistory,
};
use voicenote_infra::{
    load_json_or_default, scan_interrupted_sessions, AudioCaptureController,
    AudioPlaybackController, ConflictRecord, OfflineModelManager, SqliteNoteStore, VaultManager,
};
use voicenote_platform::{
    collect_process_diagnostics, install_panic_crash_logger, load_dpapi_secrets,
    read_crash_log_tail, sanitize_log_text, start_windows_hotkeys, sync_windows_autostart,
    AndroidPermissionState, HotkeyStatus, PlatformAdapter, ProcessDiagnostics,
};

#[derive(Debug, Clone)]
pub enum PendingUndo {
    RestoreTrash(Vec<String>),
}

pub struct AppState {
    pub platform: Box<dyn PlatformAdapter>,
    pub config: AppConfig,
    pub store: Box<dyn voicenote_infra::NoteStore>,
    pub vault_manager: VaultManager,
    pub model_manager: OfflineModelManager,
    pub undo_history: UndoRedoHistory,
    pub active_scope: ScopeFilter,
    pub active_folder: Option<String>,
    pub active_tag: Option<String>,
    pub search_query: String,
    pub sort_order: SortOrder,
    pub selected_note_id: Option<String>,
    pub checked_ids: BTreeSet<String>,
    pub note_variant: NoteVariant,
    pub view_mode: EditorViewMode,
    pub is_recording: bool,
    pub is_audio_playing: bool,
    pub mic_testing: bool,
    pub available_mics: Vec<String>,
    pub playback: AudioPlaybackController,
    pub model_download_progress: HashMap<String, (u8, String)>,
    pub model_download_error: String,
    pub append_recording: bool,
    pub recording_started_at: Option<Instant>,
    pub last_foreground_hwnd: isize,
    pub last_transcript: String,
    pub sync_rev: u64,
    pub device_id: String,
    pub gemini_api_key: String,
    pub gemini_test_status: String,
    pub gemini_key_state: i32, // 0=unset/untested, 1=testing, 2=ok, 3=error
    pub webdav_password: String,
    pub webdav_test_status: String,
    pub joplin_report_text: String,
    pub pending_conflicts: Vec<ConflictRecord>,
    pub cmd_palette_query: String,
    pub interrupted_sessions: Vec<StreamingSessionMeta>,
    pub started_at: Instant,
    pub hotkey_status: HotkeyStatus,
    pub android_permissions: AndroidPermissionState,
    pub diagnostics: ProcessDiagnostics,
    pub crash_log_tail: String,
    pub event_log: Vec<String>,
    pub error_count: usize,
    pub downgrade_warning: String,
    pub pending_undo: Option<PendingUndo>,
    pub toast_message: String,
    pub toast_expires_at: Option<Instant>,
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
        // Migrate deprecated or preview model names to gemini-3.5-flash-lite.
        if matches!(
            config.gemini.stt_model.trim(),
            "" | "gemini-3.5-transcribe" | "gemini-4-hydrogen" | "gemini-2.5-flash"
        ) {
            config.gemini.stt_model = "gemini-3.5-flash-lite".into();
        }
        if matches!(
            config.gemini.summary_model.trim(),
            "" | "gemini-3.5-transcribe" | "gemini-4-hydrogen" | "gemini-2.5-flash"
        ) {
            config.gemini.summary_model = "gemini-3.5-flash-lite".into();
        }

        let hotkey_status = if !platform.is_mobile() {
            start_windows_hotkeys(&config.windows.hotkeys)
        } else {
            HotkeyStatus::default()
        };

        // Self-heal portable Windows autostart (Registry or Startup Shortcut) if enabled.
        if config.windows.autostart_enabled && config.windows.auto_repair_portable_path {
            let use_shortcut = config.windows.autostart_method == AutostartMethod::Shortcut;
            let _ = sync_windows_autostart(true, config.windows.autostart_minimized, use_shortcut);
        }

        let boot_guard = evaluate_boot_version(&paths, &mut event_log);
        let secrets = load_dpapi_secrets(&paths.secrets_path);
        let vault_manager = VaultManager::load(paths.db_dir.join("vault.meta"));
        let sync_rev = vault_manager.header().rev.max(1);
        let db_path = paths.db_dir.join("voicenote.db");
        let store: Box<dyn voicenote_infra::NoteStore> =
            if !boot_guard.downgrade_warning.is_empty() {
                // Guard: do not run newer DB writes when binary is older than UserData schema.
                Box::new(SqliteNoteStore::open_in_memory().expect("SQLite fallback failed"))
            } else {
                match SqliteNoteStore::open(&db_path, None) {
                    Ok(sql) => {
                        finalize_upgrade_backup(
                            &boot_guard,
                            &sql,
                            &paths,
                            &vault_manager,
                            usize::from(config.webdav.backup_retention_count),
                            &mut event_log,
                        );
                        event_log.push(format!("[db] SQLite + FTS5 открыт: {}", db_path.display()));
                        Box::new(sql)
                    }
                    Err(err) => {
                        event_log.push(format!("[db][ERR] {err}; fallback in-memory"));
                        Box::new(SqliteNoteStore::open_in_memory().expect("SQLite fallback failed"))
                    }
                }
            };

        let interrupted_sessions = scan_interrupted_sessions(&paths.blobs_dir);
        let note_count = store.list_notes().len();
        let notebook_count = store.list_notebooks().len();
        let selected_note_id = store.list_notes().first().map(|n| n.id.clone());
        let model_manager = OfflineModelManager::new(paths.models_dir.clone());
        let error_count = event_log.iter().filter(|l| l.contains("[ERR]")).count();
        let diagnostics = collect_process_diagnostics(
            platform.target_os(),
            &paths,
            started_at,
            note_count,
            notebook_count,
            &hotkey_status,
            error_count,
        );
        let crash_log_tail = read_crash_log_tail(&paths.crash_log_path, 60);
        event_log.push(format!(
            "[boot] platform={:?} data={} writable={}",
            platform.target_os(),
            platform.display_data_path(),
            diagnostics.data_dir_writable
        ));

        Self {
            platform,
            config,
            store,
            vault_manager,
            model_manager,
            undo_history: UndoRedoHistory::new(64),
            active_scope: ScopeFilter::All,
            active_folder: None,
            active_tag: None,
            search_query: String::new(),
            sort_order: SortOrder::UpdatedDesc,
            selected_note_id,
            checked_ids: BTreeSet::new(),
            note_variant: NoteVariant::Smart,
            view_mode: EditorViewMode::Edit,
            is_recording: false,
            is_audio_playing: false,
            mic_testing: false,
            available_mics: AudioCaptureController::list_input_devices(),
            playback: AudioPlaybackController::new(),
            model_download_progress: HashMap::new(),
            model_download_error: String::new(),
            append_recording: false,
            recording_started_at: None,
            last_foreground_hwnd: 0,
            last_transcript: String::new(),
            sync_rev,
            device_id: generate_joplin_id(),
            gemini_api_key: secrets.gemini_api_key.clone(),
            gemini_test_status: String::new(),
            gemini_key_state: 0,
            webdav_password: secrets.webdav_password.clone(),
            webdav_test_status: String::new(),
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
            diagnostics,
            crash_log_tail,
            event_log,
            error_count,
            downgrade_warning: boot_guard.downgrade_warning,
            pending_undo: None,
            toast_message: String::new(),
            toast_expires_at: None,
        }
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
        self.crash_log_tail = read_crash_log_tail(&self.platform.paths().crash_log_path, 60);
    }

    pub fn reopen_store(&mut self) {
        let db_path = self.platform.paths().db_dir.join("voicenote.db");
        if let Ok(sql) = SqliteNoteStore::open(&db_path, None) {
            self.store = Box::new(sql);
            self.selected_note_id = self.store.list_notes().first().map(|n| n.id.clone());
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
        let id = self.selected_note_id.as_deref()?;
        self.store.list_notes().into_iter().find(|n| n.id == id)
    }

    pub fn default_folder_id(&self) -> String {
        let folders = self.store.list_notebooks();
        folders
            .iter()
            .find(|f| f.is_default_voice)
            .or_else(|| folders.first())
            .map(|f| f.id.clone())
            .unwrap_or_default()
    }

    pub fn create_note(&mut self, is_todo: bool, from_template: bool) {
        let folder_id = self
            .active_folder
            .clone()
            .unwrap_or_else(|| self.default_folder_id());
        let title = if from_template {
            format!("План на {}", Local::now().format("%Y-%m-%d"))
        } else if is_todo {
            "Новая задача".to_string()
        } else {
            "Новая заметка".to_string()
        };
        let mut note = Note::new_text(folder_id, title, is_todo);
        if from_template {
            if let Some(tpl) = self
                .store
                .list_notes()
                .into_iter()
                .find(|n| !n.is_trashed && n.tags.iter().any(|t| t == "шаблон"))
            {
                note.body_smart = tpl.body_smart;
            } else {
                note.body_smart = "## Главные задачи\n- [ ] \n\n## Заметки дня\n- ".into();
            }
        } else if is_todo {
            note.body_smart = "- [ ] ".into();
        }
        let id = note.id.clone();
        let _ = self.store.upsert_note(note);
        self.selected_note_id = Some(id);
        self.push_log("Создана заметка в SQLite");
        self.set_toast("Заметка создана", None);
    }

    pub fn duplicate_selected_note(&mut self) {
        let Some(mut copy) = self.selected_note() else {
            return;
        };
        copy.id = generate_joplin_id();
        copy.title = format!("{} (копия)", copy.title);
        copy.user_created_time = Utc::now().timestamp_millis();
        copy.touch();
        let new_id = copy.id.clone();
        let _ = self.store.upsert_note(copy);
        self.selected_note_id = Some(new_id);
        self.set_toast("Копия заметки создана", None);
    }

    pub fn save_folder(&mut self, name: String, editing_existing: bool) {
        let clean = name.trim();
        if clean.is_empty() {
            self.set_toast("Введите название блокнота", None);
            return;
        }
        if editing_existing {
            if let Some(fid) = self.active_folder.clone() {
                if self.store.rename_notebook(&fid, clean).is_ok() {
                    self.push_log(format!("Блокнот переименован в «{clean}»"));
                    self.set_toast(format!("Переименовано: «{clean}»"), None);
                }
            }
        } else {
            let nb = Notebook::new(clean, self.active_folder.clone(), false);
            let _ = self.store.upsert_notebook(nb);
            self.push_log(format!("Создан блокнот «{clean}»"));
            self.set_toast(format!("Блокнот «{clean}» создан"), None);
        }
    }

    pub fn set_active_folder_default(&mut self) {
        if let Some(fid) = self.active_folder.clone() {
            if self.store.set_default_voice_notebook(&fid).is_ok() {
                self.push_log("Обновлена папка по умолчанию для голосовых заметок");
                self.set_toast("Папка по умолчанию для диктовок обновлена", None);
            }
        }
    }

    pub fn delete_active_folder(&mut self) {
        if let Some(fid) = self.active_folder.clone() {
            match self.store.delete_notebook(&fid) {
                Ok(()) => {
                    self.active_folder = None;
                    self.push_log("Блокнот удалён");
                    self.set_toast("Блокнот удалён", None);
                }
                Err(err) => self.set_toast(err.to_string(), None),
            }
        }
    }

    pub fn snapshot_selected_revision(&mut self, origin: &str) {
        if let Some(note) = self.selected_note() {
            let rev = NoteRevision {
                id: generate_joplin_id(),
                note_id: note.id,
                title: note.title,
                body: note.body_smart,
                created_at: Utc::now().timestamp_millis(),
                origin: origin.to_string(),
            };
            let _ = self.store.add_revision(rev);
        }
    }

    pub fn restore_revision(&mut self, rev_id: &str) {
        let Some(mut note) = self.selected_note() else {
            return;
        };
        let revisions = self.store.list_revisions(&note.id);
        let Some(target) = revisions.into_iter().find(|r| r.id == rev_id) else {
            return;
        };
        self.snapshot_selected_revision("before_rollback");
        note.title = target.title;
        note.body_smart = target.body;
        note.touch();
        let _ = self.store.upsert_note(note);
        self.push_log("Выполнен откат заметки к предыдущей версии");
        self.set_toast("Версия заметки восстановлена", None);
    }

    pub fn update_selected_title(&mut self, new_title: String) {
        if let Some(mut note) = self.selected_note() {
            note.title = new_title;
            note.touch();
            let _ = self.store.upsert_note(note);
        }
    }

    pub fn update_selected_body(&mut self, new_body: String, record_undo: bool) {
        if let Some(mut note) = self.selected_note() {
            let current = match self.note_variant {
                NoteVariant::Smart => &mut note.body_smart,
                NoteVariant::Verbatim => &mut note.body_verbatim,
            };
            if record_undo {
                self.undo_history.push_snapshot(&note.id, current.clone());
            }
            *current = new_body;
            note.touch();
            let _ = self.store.upsert_note(note);
        }
    }

    pub fn apply_md(&mut self, action_key: &str) {
        let action = match action_key {
            "bold" => MarkdownAction::Bold,
            "italic" => MarkdownAction::Italic,
            "strike" => MarkdownAction::Strikethrough,
            "h2" => MarkdownAction::Heading2,
            "quote" => MarkdownAction::Quote,
            "hr" => MarkdownAction::HorizontalRule,
            "todo" => MarkdownAction::TodoCheckbox,
            _ => return,
        };
        if let Some(note) = self.selected_note() {
            let src = match self.note_variant {
                NoteVariant::Smart => &note.body_smart,
                NoteVariant::Verbatim => &note.body_verbatim,
            };
            let updated = apply_markdown_action(src, action);
            self.update_selected_body(updated, true);
        }
    }

    pub fn undo(&mut self) {
        if let Some(note) = self.selected_note() {
            let current = match self.note_variant {
                NoteVariant::Smart => note.body_smart.clone(),
                NoteVariant::Verbatim => note.body_verbatim.clone(),
            };
            if let Some(prev) = self.undo_history.undo(&note.id, current) {
                self.update_selected_body(prev, false);
            }
        }
    }

    pub fn redo(&mut self) {
        if let Some(note) = self.selected_note() {
            let current = match self.note_variant {
                NoteVariant::Smart => note.body_smart.clone(),
                NoteVariant::Verbatim => note.body_verbatim.clone(),
            };
            if let Some(next) = self.undo_history.redo(&note.id, current) {
                self.update_selected_body(next, false);
            }
        }
    }

    pub fn find_and_replace(&mut self, find: &str, replace_with: &str) {
        if let Some(note) = self.selected_note() {
            let src = match self.note_variant {
                NoteVariant::Smart => &note.body_smart,
                NoteVariant::Verbatim => &note.body_verbatim,
            };
            let (updated, count) = replace_all_in_note(src, find, replace_with);
            if count > 0 {
                self.snapshot_selected_revision("find_replace");
                self.update_selected_body(updated, true);
                self.set_toast(format!("Заменено совпадений: {count}"), None);
            } else {
                self.set_toast("Совпадений не найдено", None);
            }
        }
    }
}
