use crate::{
    push_platform_event, AndroidPermissionState, AppPaths, PlatformAdapter, PlatformCapabilities,
    PlatformEvent, TargetOs,
};
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex, OnceLock,
};

static RECORDING_ACTIVE: AtomicBool = AtomicBool::new(false);
static ANDROID_DARK_THEME: AtomicBool = AtomicBool::new(true);
static ANDROID_ACCENT_HEX: OnceLock<Mutex<String>> = OnceLock::new();
static HAPTIC_HOOK: OnceLock<fn(bool)> = OnceLock::new();
static NOTIFY_HOOK: OnceLock<fn(&str, &str, &str, bool)> = OnceLock::new();
static ALARM_SCHEDULE_HOOK: OnceLock<fn(&str, &str, i64)> = OnceLock::new();
static ALARM_CANCEL_HOOK: OnceLock<fn(&str)> = OnceLock::new();
static BIOMETRIC_HOOK: OnceLock<fn(&str, &str) -> bool> = OnceLock::new();
static SHARE_TEXT_HOOK: OnceLock<fn(&str, &str) -> Result<(), String>> = OnceLock::new();
static POCKET_GUARD_HOOK: OnceLock<fn(bool)> = OnceLock::new();
static SAF_OPEN_HOOK: OnceLock<fn(&str, &str) -> bool> = OnceLock::new();
static SAF_SAVE_HOOK: OnceLock<fn(&str, &str, &str) -> bool> = OnceLock::new();
static WIDGET_NOTIFY_HOOK: OnceLock<fn()> = OnceLock::new();
static INSTALL_APK_HOOK: OnceLock<fn(&str) -> Result<String, String>> = OnceLock::new();

pub fn register_android_haptic_hook(cb: fn(bool)) {
    let _ = HAPTIC_HOOK.set(cb);
}

pub fn trigger_android_haptic(double_pulse: bool) {
    if let Some(cb) = HAPTIC_HOOK.get() {
        cb(double_pulse);
    }
}

pub fn register_android_notify_hook(cb: fn(&str, &str, &str, bool)) {
    let _ = NOTIFY_HOOK.set(cb);
}

pub fn trigger_android_notification(title: &str, body: &str, note_id: &str, is_todo: bool) {
    if let Some(cb) = NOTIFY_HOOK.get() {
        cb(title, body, note_id, is_todo);
    }
}

pub fn register_android_alarm_hooks(schedule: fn(&str, &str, i64), cancel: fn(&str)) {
    let _ = ALARM_SCHEDULE_HOOK.set(schedule);
    let _ = ALARM_CANCEL_HOOK.set(cancel);
}

pub fn schedule_android_task_alarm(note_id: &str, title: &str, due_ms: i64) {
    if let Some(cb) = ALARM_SCHEDULE_HOOK.get() {
        cb(note_id, title, due_ms);
    }
}

pub fn cancel_android_task_alarm(note_id: &str) {
    if let Some(cb) = ALARM_CANCEL_HOOK.get() {
        cb(note_id);
    }
}

pub fn register_android_biometric_hook(cb: fn(&str, &str) -> bool) {
    let _ = BIOMETRIC_HOOK.set(cb);
}

pub fn trigger_android_biometric(title: &str, subtitle: &str) -> bool {
    BIOMETRIC_HOOK.get().map(|cb| cb(title, subtitle)).unwrap_or(false)
}

pub fn register_android_share_hook(cb: fn(&str, &str) -> Result<(), String>) {
    let _ = SHARE_TEXT_HOOK.set(cb);
}

pub fn trigger_android_share_text(title: &str, text: &str) -> Result<(), String> {
    if let Some(cb) = SHARE_TEXT_HOOK.get() {
        cb(title, text)
    } else {
        Err("Android Share bridge недоступен".into())
    }
}

pub fn register_android_pocket_guard_hook(cb: fn(bool)) {
    let _ = POCKET_GUARD_HOOK.set(cb);
}

pub fn set_android_pocket_guard(active: bool) {
    if let Some(cb) = POCKET_GUARD_HOOK.get() {
        cb(active);
    }
}

pub fn register_android_saf_hooks(
    open_cb: fn(&str, &str) -> bool,
    save_cb: fn(&str, &str, &str) -> bool,
) {
    let _ = SAF_OPEN_HOOK.set(open_cb);
    let _ = SAF_SAVE_HOOK.set(save_cb);
}

pub fn trigger_android_saf_open(kind: &str, mime: &str) -> bool {
    SAF_OPEN_HOOK.get().map(|cb| cb(kind, mime)).unwrap_or(false)
}

pub fn trigger_android_saf_save(src_path: &str, suggested_name: &str, mime: &str) -> bool {
    SAF_SAVE_HOOK
        .get()
        .map(|cb| cb(src_path, suggested_name, mime))
        .unwrap_or(false)
}

pub fn register_android_widget_notify_hook(cb: fn()) {
    let _ = WIDGET_NOTIFY_HOOK.set(cb);
}

pub fn notify_android_tasks_widget_updated() {
    if let Some(cb) = WIDGET_NOTIFY_HOOK.get() {
        cb();
    }
}

pub fn register_android_install_apk_hook(cb: fn(&str) -> Result<String, String>) {
    let _ = INSTALL_APK_HOOK.set(cb);
}

pub fn trigger_android_install_apk(apk_path: &str) -> Result<String, String> {
    if let Some(cb) = INSTALL_APK_HOOK.get() {
        cb(apk_path)
    } else {
        Err("Android APK installer bridge недоступен".into())
    }
}

/// Updates cached Android system dark mode and Material You accent color from JNI.
pub fn update_android_system_appearance(is_dark: bool, accent_hex: String) {
    ANDROID_DARK_THEME.store(is_dark, Ordering::SeqCst);
    let lock = ANDROID_ACCENT_HEX.get_or_init(|| Mutex::new("#2563eb".into()));
    if let Ok(mut guard) = lock.lock() {
        if accent_hex.starts_with('#') && accent_hex.len() == 7 {
            *guard = accent_hex;
        }
    }
    push_platform_event(PlatformEvent::SystemAppearanceChanged);
}

/// Updates the shared atomic flag read by Android Quick Settings Tile and Foreground Service via JNI.
pub fn set_native_recording_active(active: bool) {
    RECORDING_ACTIVE.store(active, Ordering::SeqCst);
}

pub fn is_native_recording_active() -> bool {
    RECORDING_ACTIVE.load(Ordering::SeqCst)
}

/// Actions forwarded from the Kotlin Android host (`MainActivity`, Widget, Quick Tile, Share-in, Reminder).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AndroidIntentAction {
    ToggleRecording,
    StartRecording,
    StopRecording,
    CancelRecording,
    ShareInText(String),
    ShareInAudioPath(String),
    ProximityNear(bool),
    BiometricUnlockApproved,
    SafImportJex(String),
    SafImportMd(String),
    SafAttachFile(String),
    SafExportResult(String),
    PermissionsUpdated(AndroidPermissionState),
    CompleteTask(String),
    SnoozeTask(String, u32),
    StartVoiceTask,
    OpenNote(String),
    CreateQuickTask(String, String),
    TriggerSync,
}

/// Parses incoming `asrq://` (and legacy `voicenote://`) URIs used by shortcuts, Widget, Quick Tile, and Notifications.
pub fn parse_voicenote_uri(uri: &str) -> Option<AndroidIntentAction> {
    let trimmed = uri.trim();
    let normalized = if trimmed.to_lowercase().starts_with("asrq://") {
        format!("voicenote://{}", &trimmed["asrq://".len()..])
    } else {
        trimmed.to_string()
    };
    let lower = normalized.to_lowercase();
    if lower.starts_with("voicenote://voice-task") {
        Some(AndroidIntentAction::StartVoiceTask)
    } else if lower.starts_with("voicenote://open/") {
        let orig = normalized["voicenote://open/".len()..].trim_end_matches('/');
        Some(AndroidIntentAction::OpenNote(orig.to_string()))
    } else if lower.starts_with("voicenote://open") {
        Some(AndroidIntentAction::OpenNote(String::new()))
    } else if lower.starts_with("voicenote://sync") {
        Some(AndroidIntentAction::TriggerSync)
    } else if lower.starts_with("voicenote://toggle") {
        Some(AndroidIntentAction::ToggleRecording)
    } else if lower.starts_with("voicenote://record") {
        Some(AndroidIntentAction::StartRecording)
    } else if lower.starts_with("voicenote://complete/") {
        let orig = normalized["voicenote://complete/".len()..].trim_end_matches('/');
        (!orig.is_empty()).then(|| AndroidIntentAction::CompleteTask(orig.to_string()))
    } else if lower.starts_with("voicenote://snooze/") {
        let orig = normalized["voicenote://snooze/".len()..].trim_end_matches('/');
        (!orig.is_empty()).then(|| AndroidIntentAction::SnoozeTask(orig.to_string(), 15))
    } else {
        None
    }
}

/// Dispatches an Android action from JNI directly into the unified `PlatformEvent` queue.
pub fn dispatch_android_action(action: AndroidIntentAction) {
    let ev = match action {
        AndroidIntentAction::ToggleRecording => PlatformEvent::ToggleRecording,
        AndroidIntentAction::StartRecording => PlatformEvent::StartRecording,
        AndroidIntentAction::StopRecording => PlatformEvent::StopRecording,
        AndroidIntentAction::CancelRecording => PlatformEvent::CancelRecording,
        AndroidIntentAction::ShareInText(t) => PlatformEvent::ShareInText(t),
        AndroidIntentAction::ShareInAudioPath(p) => {
            PlatformEvent::IncomingAudioFile(PathBuf::from(p))
        }
        AndroidIntentAction::ProximityNear(near) => PlatformEvent::ProximityChanged(near),
        AndroidIntentAction::BiometricUnlockApproved => PlatformEvent::BiometricUnlockApproved,
        AndroidIntentAction::SafImportJex(p) => PlatformEvent::IncomingJexFile(PathBuf::from(p)),
        AndroidIntentAction::SafImportMd(p) => PlatformEvent::IncomingMarkdownFile(PathBuf::from(p)),
        AndroidIntentAction::SafAttachFile(p) => PlatformEvent::AttachDroppedFile(PathBuf::from(p)),
        AndroidIntentAction::SafExportResult(m) => PlatformEvent::AndroidSafExportResult(m),
        AndroidIntentAction::PermissionsUpdated(st) => {
            PlatformEvent::AndroidPermissionsUpdated(st)
        }
        AndroidIntentAction::CompleteTask(id) => PlatformEvent::CompleteTask(id),
        AndroidIntentAction::SnoozeTask(id, mins) => PlatformEvent::SnoozeTask(id, mins),
        AndroidIntentAction::StartVoiceTask => PlatformEvent::StartVoiceTaskFromWidget,
        AndroidIntentAction::OpenNote(id) => {
            if id.is_empty() {
                PlatformEvent::FocusMainWindow
            } else {
                PlatformEvent::FocusNote(id)
            }
        }
        AndroidIntentAction::CreateQuickTask(title, due_preset) => {
            PlatformEvent::CreateQuickTask { title, due_preset }
        }
        AndroidIntentAction::TriggerSync => PlatformEvent::TriggerSync,
    };
    push_platform_event(ev);
}

/// Android OS adapter using standard app-private storage (never portable next to binary).
pub struct AndroidPlatform {
    paths: AppPaths,
}

impl AndroidPlatform {
    pub fn new(override_data_dir: Option<PathBuf>) -> Self {
        let root = override_data_dir
            .or_else(|| std::env::var_os("VOICENOTE_ANDROID_DATA_DIR").map(PathBuf::from))
            .unwrap_or_else(|| PathBuf::from("/data/user/0/app.asrq/files/voicenote"));
        Self {
            paths: AppPaths::from_root(root),
        }
    }
}

impl PlatformAdapter for AndroidPlatform {
    fn target_os(&self) -> TargetOs {
        TargetOs::Android
    }

    fn is_mobile(&self) -> bool {
        true
    }

    fn capabilities(&self) -> PlatformCapabilities {
        PlatformCapabilities {
            has_system_tray: false,
            has_global_hotkeys: false,
            has_active_window_paste: false,
            has_auto_ducking: false,
            has_autostart_options: false,
            has_portable_userdata: false,
            has_dpapi_secrets: false,
            has_android_keystore: true,
            has_foreground_service: true,
            has_widget_and_tile: true,
            has_share_in: true,
            has_haptics: true,
        }
    }

    fn paths(&self) -> &AppPaths {
        &self.paths
    }

    fn os_prefers_dark(&self) -> bool {
        ANDROID_DARK_THEME.load(Ordering::SeqCst)
    }

    fn os_accent_hex(&self) -> String {
        let lock = ANDROID_ACCENT_HEX.get_or_init(|| Mutex::new("#2563eb".into()));
        lock.lock().map(|g| g.clone()).unwrap_or_else(|_| "#2563eb".into())
    }

    fn display_data_path(&self) -> String {
        format!("{} · Keystore", self.paths.data_root.display())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_voicenote_deep_links() {
        assert_eq!(
            parse_voicenote_uri("asrq://toggle"),
            Some(AndroidIntentAction::ToggleRecording)
        );
        assert_eq!(
            parse_voicenote_uri("voicenote://toggle"),
            Some(AndroidIntentAction::ToggleRecording)
        );
        assert_eq!(
            parse_voicenote_uri("asrq://record?mode=smart"),
            Some(AndroidIntentAction::StartRecording)
        );
        assert_eq!(
            parse_voicenote_uri("voicenote://complete/abc123"),
            Some(AndroidIntentAction::CompleteTask("abc123".into()))
        );
        assert_eq!(parse_voicenote_uri("https://example.com"), None);
    }

    #[test]
    fn dispatches_android_events_into_platform_queue() {
        dispatch_android_action(AndroidIntentAction::ShareInText("Quick thought".into()));
        let events = crate::drain_platform_events();
        assert!(events
            .iter()
            .any(|e| matches!(e, PlatformEvent::ShareInText(t) if t == "Quick thought")));
    }
}
