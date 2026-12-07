use crate::{
    push_platform_event, AndroidPermissionState, AppPaths, PlatformAdapter, PlatformCapabilities,
    PlatformEvent, TargetOs,
};
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    OnceLock,
};

static RECORDING_ACTIVE: AtomicBool = AtomicBool::new(false);
static HAPTIC_HOOK: OnceLock<fn(bool)> = OnceLock::new();
static NOTIFY_HOOK: OnceLock<fn(&str, &str, &str, bool)> = OnceLock::new();
static ALARM_SCHEDULE_HOOK: OnceLock<fn(&str, &str, i64)> = OnceLock::new();
static ALARM_CANCEL_HOOK: OnceLock<fn(&str)> = OnceLock::new();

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
    PermissionsUpdated(AndroidPermissionState),
    CompleteTask(String),
    SnoozeTask(String, u32),
}

/// Parses incoming `voicenote://` URIs used by the hardware side button, Widget, Quick Tile, and Notifications.
pub fn parse_voicenote_uri(uri: &str) -> Option<AndroidIntentAction> {
    let normalized = uri.trim();
    let lower = normalized.to_lowercase();
    if lower.starts_with("voicenote://toggle") {
        Some(AndroidIntentAction::ToggleRecording)
    } else if lower.starts_with("voicenote://record") {
        Some(AndroidIntentAction::StartRecording)
    } else if let Some(id) = lower.strip_prefix("voicenote://complete/") {
        let orig = normalized["voicenote://complete/".len()..].trim_end_matches('/');
        if orig.is_empty() {
            let _ = id;
            None
        } else {
            Some(AndroidIntentAction::CompleteTask(orig.to_string()))
        }
    } else if let Some(id) = lower.strip_prefix("voicenote://snooze/") {
        let orig = normalized["voicenote://snooze/".len()..].trim_end_matches('/');
        if orig.is_empty() {
            let _ = id;
            None
        } else {
            Some(AndroidIntentAction::SnoozeTask(orig.to_string(), 15))
        }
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
        AndroidIntentAction::PermissionsUpdated(st) => {
            PlatformEvent::AndroidPermissionsUpdated(st)
        }
        AndroidIntentAction::CompleteTask(id) => PlatformEvent::CompleteTask(id),
        AndroidIntentAction::SnoozeTask(id, mins) => PlatformEvent::SnoozeTask(id, mins),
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
            .unwrap_or_else(|| PathBuf::from("/data/user/0/app.voicenote/files/voicenote"));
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
        true
    }

    fn os_accent_hex(&self) -> String {
        "#2563eb".into()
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
            parse_voicenote_uri("voicenote://toggle"),
            Some(AndroidIntentAction::ToggleRecording)
        );
        assert_eq!(
            parse_voicenote_uri("voicenote://record?mode=smart"),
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
