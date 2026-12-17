pub mod android;
pub mod clipboard_image;
pub mod diagnostics;
pub mod fallback;
pub mod unix_desktop;
pub mod updater;
pub mod windows;
pub mod windows_dialogs;
pub mod windows_drop;
pub mod windows_ducking;
pub mod windows_hotkeys;
pub mod windows_notifications;
pub mod windows_overlay_toast;
pub mod windows_paste;
pub mod windows_secrets;
pub mod windows_sys_ops;
pub mod windows_tray;
pub mod windows_widget;

use chrono::Utc;
use std::collections::VecDeque;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use thiserror::Error;

pub use diagnostics::{
    build_sanitized_diagnostic_report, clear_crash_log, collect_process_diagnostics,
    current_process_cpu_pct, current_process_ram_mb, get_pid_ram_mb, get_process_handle_count,
    read_crash_log_tail, sanitize_log_text, verify_dir_writable, ProcessDiagnostics,
};
pub use windows_dialogs::{
    open_directory_in_shell, open_file_in_shell, open_url_in_browser, pick_folder, pick_open_file,
    pick_open_files, pick_save_file,
};
pub use windows_drop::install_windows_drop_target;
pub use windows_ducking::WindowsAutoDucker;
pub use windows_hotkeys::{parse_hotkey_chord, start_windows_hotkeys};
pub use windows_notifications::{show_windows_notification_with_options, show_windows_os_notification};
pub use clipboard_image::read_clipboard_image_png;
pub use windows_paste::{
    capture_foreground_window, copy_text_to_clipboard, paste_into_window,
    paste_into_window_with_options, read_rich_clipboard_payload, read_table_clipboard_payload,
    read_text_from_clipboard, send_shift_left_keys, ClipboardRichPayload, ClipboardTablePayload,
};
pub use windows_secrets::{
    load_dpapi_secrets, register_external_secret_hooks, save_dpapi_secrets, ExternalSecretHooks,
    StoredSecrets,
};
pub use updater::{
    append_update_log, apply_verified_update, cleanup_old_update_artifacts, read_update_log_tail,
    ApplyUpdateOutcome,
};
pub use windows_sys_ops::{
    detect_windows_accent_hex, detect_windows_dark_theme, focus_existing_voicenote_window,
    register_single_instance_guard, release_single_instance_guard, show_fatal_error_dialog,
    sync_windows_autostart, wait_for_process_exit, windows_virtual_screen_bounds,
    SingleInstanceGuard,
};
pub use windows_tray::{show_tray_balloon, shutdown_windows_tray, start_windows_tray};
pub use windows_widget::{
    apply_widget_window_opacity, apply_widget_window_placement, apply_widget_window_style,
    begin_widget_drag_or_resize, capture_widget_window_rect, drag_widget_window_by_title,
    end_widget_drag_or_resize, update_widget_drag_or_resize,
};

/// Delivery options for OS-level and always-on-top notifications.
#[derive(Debug, Clone)]
pub struct NotificationOptions {
    pub delivery_mode: String, // "overlay" | "system" | "both"
    pub sound_enabled: bool,
    pub duration_secs: u16,
    pub sticky: bool,
    pub dark_theme: bool,
    pub accent_hex: String,
}

impl Default for NotificationOptions {
    fn default() -> Self {
        Self {
            delivery_mode: "overlay".into(),
            sound_enabled: true,
            duration_secs: 8,
            sticky: true,
            dark_theme: true,
            accent_hex: "#2563eb".into(),
        }
    }
}

/// Displays an OS-level / always-on-top notification respecting user delivery, sound, and timeout options.
pub fn show_os_notification_ex(
    title: &str,
    body: &str,
    note_id: &str,
    is_todo: bool,
    opts: &NotificationOptions,
) {
    #[cfg(target_os = "windows")]
    {
        show_windows_notification_with_options(title, body, note_id, is_todo, opts);
    }
    #[cfg(target_os = "android")]
    {
        let _ = opts;
        android::trigger_android_notification(title, body, note_id, is_todo);
    }
    #[cfg(not(any(target_os = "windows", target_os = "android")))]
    {
        let _ = (title, body, note_id, is_todo, opts);
    }
}

/// Displays an OS-level notification overlay/toast above other applications (Windows & Android).
pub fn show_os_notification(title: &str, body: &str, note_id: &str, is_todo: bool) {
    let opts = NotificationOptions::default();
    show_os_notification_ex(title, body, note_id, is_todo, &opts);
}

/// Shares text via native OS share sheet on Android, or copies formatted text to clipboard on desktop.
pub fn share_text_os(title: &str, text: &str) -> Result<(), String> {
    #[cfg(target_os = "android")]
    {
        android::trigger_android_share_text(title, text)
    }
    #[cfg(not(target_os = "android"))]
    {
        let payload = if title.trim().is_empty() {
            text.to_string()
        } else {
            format!("# {}\n\n{}", title.trim(), text)
        };
        copy_text_to_clipboard(&payload)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetOs {
    Windows,
    Android,
    Linux,
    MacOs,
    Ios,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlatformCapabilities {
    pub has_system_tray: bool,
    pub has_global_hotkeys: bool,
    pub has_active_window_paste: bool,
    pub has_auto_ducking: bool,
    pub has_autostart_options: bool,
    pub has_portable_userdata: bool,
    pub has_dpapi_secrets: bool,
    pub has_android_keystore: bool,
    pub has_foreground_service: bool,
    pub has_widget_and_tile: bool,
    pub has_share_in: bool,
    pub has_haptics: bool,
}

#[derive(Debug, Clone)]
pub struct HotkeyStatus {
    pub registered: bool,
    pub summary: String,
}

impl Default for HotkeyStatus {
    fn default() -> Self {
        Self {
            registered: false,
            summary: "Не активированы".into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AndroidPermissionState {
    pub record_audio_granted: bool,
    pub notifications_granted: bool,
    pub battery_unrestricted: bool,
}

/// Asynchronous OS-level events delivered from Windows (hotkeys, tray, drop) or Android JNI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlatformEvent {
    ToggleRecording,
    StartRecording,
    StopRecording,
    ToggleClipboardDictation,
    StartClipboardDictation,
    StopClipboardDictation,
    CancelRecording,
    FocusMainWindow,
    FocusNote(String),
    RepasteLastTranscript,
    TriggerSync,
    RequestExit,
    ShareInText(String),
    IncomingAudioFile(PathBuf),
    IncomingJexFile(PathBuf),
    IncomingMarkdownFile(PathBuf),
    AttachDroppedFile(PathBuf),
    DroppedFolder(PathBuf),
    ProximityChanged(bool),
    SystemAppearanceChanged,
    BiometricUnlockApproved,
    AndroidSafExportResult(String),
    AndroidPermissionsUpdated(AndroidPermissionState),
    CompleteTask(String),
    SnoozeTask(String, u32),
    ToggleTasksWidget,
    StartVoiceTaskFromWidget,
    CreateQuickTask { title: String, due_preset: String },
}

static EVENT_QUEUE: OnceLock<Mutex<VecDeque<PlatformEvent>>> = OnceLock::new();

pub fn push_platform_event(ev: PlatformEvent) {
    let queue = EVENT_QUEUE.get_or_init(|| Mutex::new(VecDeque::new()));
    if let Ok(mut q) = queue.lock() {
        q.push_back(ev);
    }
}

pub fn drain_platform_events() -> Vec<PlatformEvent> {
    let Some(queue) = EVENT_QUEUE.get() else {
        return Vec::new();
    };
    if let Ok(mut q) = queue.lock() {
        q.drain(..).collect()
    } else {
        Vec::new()
    }
}

#[derive(Debug, Clone)]
pub struct AppPaths {
    pub data_root: PathBuf,
    pub db_dir: PathBuf,
    pub blobs_dir: PathBuf,
    pub models_dir: PathBuf,
    pub backups_dir: PathBuf,
    pub config_path: PathBuf,
    pub version_meta_path: PathBuf,
    pub crash_log_path: PathBuf,
    pub secrets_path: PathBuf,
}

impl AppPaths {
    pub fn from_root(root: PathBuf) -> Self {
        Self {
            db_dir: root.join("db"),
            blobs_dir: root.join("blobs"),
            models_dir: root.join("models"),
            backups_dir: root.join("backups"),
            config_path: root.join("config.json"),
            version_meta_path: root.join("version.meta"),
            crash_log_path: root.join("crash.log"),
            secrets_path: root.join("db").join("secrets.dpapi"),
            data_root: root,
        }
    }

    pub fn ensure_dirs(&self) -> Result<(), PlatformError> {
        fs::create_dir_all(&self.data_root)?;
        fs::create_dir_all(&self.db_dir)?;
        fs::create_dir_all(&self.blobs_dir)?;
        fs::create_dir_all(&self.models_dir)?;
        fs::create_dir_all(&self.backups_dir)?;
        Ok(())
    }
}

#[derive(Debug, Error)]
pub enum PlatformError {
    #[error("Filesystem error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Another instance of AsrQ is already running")]
    AlreadyRunning,
    #[error("Data directory is not writable: {0}")]
    NotWritable(String),
}

pub trait PlatformAdapter: Send + Sync {
    fn target_os(&self) -> TargetOs;
    fn is_mobile(&self) -> bool;
    fn capabilities(&self) -> PlatformCapabilities;
    fn paths(&self) -> &AppPaths;
    fn os_prefers_dark(&self) -> bool;
    fn os_accent_hex(&self) -> String;
    fn display_data_path(&self) -> String;
}

/// Installs a global panic hook that appends sanitized crash entries to `crash.log`.
pub fn install_panic_crash_logger(crash_log_path: PathBuf) {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let sanitized = sanitize_log_text(&format!("PANIC: {info}"));
        let _ = append_crash_entry(&crash_log_path, &sanitized);
        previous(info);
    }));
}

pub fn append_crash_entry(crash_log_path: &Path, message: &str) -> Result<(), std::io::Error> {
    if let Some(parent) = crash_log_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(crash_log_path)?;
    let ts = Utc::now().to_rfc3339();
    writeln!(file, "[{ts}] {}", sanitize_log_text(message))
}

pub fn create_platform_adapter(override_data_dir: Option<PathBuf>) -> Box<dyn PlatformAdapter> {
    #[cfg(target_os = "windows")]
    {
        Box::new(windows::WindowsPlatform::new(override_data_dir))
    }
    #[cfg(target_os = "android")]
    {
        Box::new(android::AndroidPlatform::new(override_data_dir))
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        Box::new(unix_desktop::UnixDesktopPlatform::new(override_data_dir))
    }
    #[cfg(not(any(
        target_os = "windows",
        target_os = "android",
        target_os = "linux",
        target_os = "macos"
    )))]
    {
        Box::new(fallback::FallbackPlatform::new(override_data_dir))
    }
}
