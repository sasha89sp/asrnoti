use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeMode {
    System,
    Dark,
    Light,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EditorFontSize {
    Small,
    Medium,
    Large,
}

impl EditorFontSize {
    pub fn as_px(self) -> f32 {
        match self {
            Self::Small => 11.0,
            Self::Medium => 12.5,
            Self::Large => 14.5,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Language {
    Ru,
    En,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SidebarMode {
    Full,
    IconsOnly,
    Hidden,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MobileStatusBarPos {
    Top,
    Bottom,
    Hidden,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PasteMode {
    ClipboardCtrlV,
    DirectInput,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AutostartMethod {
    Registry,
    Shortcut,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum OfflineSttMode {
    QueueOnly,
    LocalEngine,
    Hybrid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum JoplinImportStrategy {
    SkipExisting,
    UpdateIfNewer,
    SeparateFolder,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum UnlockMode {
    OsKeystore,
    StrictPassword,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HotkeyConfig {
    pub primary: String,
    pub primary_push_to_talk: bool,
    pub secondary_history: String,
    pub paste_last: String,
    pub cancel: String,
}

impl Default for HotkeyConfig {
    fn default() -> Self {
        Self {
            primary: "Ctrl + Alt + Space".into(),
            primary_push_to_talk: true,
            secondary_history: "Ctrl + Alt + H".into(),
            paste_last: "Ctrl + Alt + V".into(),
            cancel: "Esc".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GeminiConfig {
    pub stt_model: String,
    pub summary_model: String,
    pub proxy_url: String,
    pub custom_base_url: String,
    pub custom_dictionary: String,
    pub active_preset: String,
    pub compress_audio: bool,
    pub include_timestamps: bool,
}

impl Default for GeminiConfig {
    fn default() -> Self {
        Self {
            stt_model: "gemini-3.5-flash-lite".into(),
            summary_model: "gemini-3.5-flash-lite".into(),
            proxy_url: String::new(),
            custom_base_url: String::new(),
            custom_dictionary: "Slint, WebDAV, SQLCipher, Argon2id, GigaAM, Joplin, FTS5".into(),
            active_preset: "smart".into(),
            compress_audio: true,
            include_timestamps: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioPolicyConfig {
    pub walk_mode: bool,
    pub auto_stop_silence: bool,
    pub silence_timeout_ms: u32,
    pub stop_by_codeword: bool,
    pub codeword_phrase: String,
    pub max_duration_minutes: u16,
    pub min_press_ms: u32,
    pub stream_chunks_to_disk: bool,
    pub offline_mode: OfflineSttMode,
}

impl Default for AudioPolicyConfig {
    fn default() -> Self {
        Self {
            walk_mode: false,
            auto_stop_silence: false,
            silence_timeout_ms: 3500,
            stop_by_codeword: true,
            codeword_phrase: "стоп запись".into(),
            max_duration_minutes: 30,
            min_press_ms: 800,
            stream_chunks_to_disk: true,
            offline_mode: OfflineSttMode::Hybrid,
        }
    }
}

fn default_remote_root() -> String {
    "VoiceNote".into()
}

fn default_backup_interval_hours() -> u16 {
    24
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebDavConfig {
    pub endpoint_url: String,
    #[serde(default = "default_remote_root")]
    pub remote_root: String,
    pub username: String,
    pub auto_sync_triggers: bool,
    pub interval_minutes: u16,
    pub e2ee_enabled: bool,
    pub unlock_mode: UnlockMode,
    pub backup_retention_count: u16,
    pub backup_auto_upload: bool,
    #[serde(default = "default_backup_interval_hours")]
    pub backup_interval_hours: u16,
}

impl Default for WebDavConfig {
    fn default() -> Self {
        Self {
            endpoint_url: "https://webdav.yandex.ru".into(),
            remote_root: default_remote_root(),
            username: String::new(),
            auto_sync_triggers: true,
            interval_minutes: 15,
            e2ee_enabled: true,
            unlock_mode: UnlockMode::OsKeystore,
            backup_retention_count: 7,
            backup_auto_upload: true,
            backup_interval_hours: default_backup_interval_hours(),
        }
    }
}

fn default_win_width() -> u32 {
    1260
}

fn default_win_height() -> u32 {
    790
}

fn default_win_pos() -> i32 {
    -1
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowsConfig {
    pub sidebar_mode: SidebarMode,
    pub selected_microphone: String,
    pub paste_mode: PasteMode,
    pub protect_clipboard: bool,
    pub auto_ducking: bool,
    pub minimize_to_tray_on_close: bool,
    pub autostart_enabled: bool,
    pub autostart_minimized: bool,
    pub autostart_method: AutostartMethod,
    pub auto_repair_portable_path: bool,
    #[serde(default = "default_win_width")]
    pub win_width: u32,
    #[serde(default = "default_win_height")]
    pub win_height: u32,
    #[serde(default = "default_win_pos")]
    pub win_x: i32,
    #[serde(default = "default_win_pos")]
    pub win_y: i32,
    pub hotkeys: HotkeyConfig,
}

impl Default for WindowsConfig {
    fn default() -> Self {
        Self {
            sidebar_mode: SidebarMode::Full,
            selected_microphone: "System Default Microphone".into(),
            paste_mode: PasteMode::ClipboardCtrlV,
            protect_clipboard: true,
            auto_ducking: true,
            minimize_to_tray_on_close: true,
            autostart_enabled: false,
            autostart_minimized: true,
            autostart_method: AutostartMethod::Registry,
            auto_repair_portable_path: true,
            win_width: default_win_width(),
            win_height: default_win_height(),
            win_x: default_win_pos(),
            win_y: default_win_pos(),
            hotkeys: HotkeyConfig::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AndroidConfig {
    pub show_bottom_nav: bool,
    pub status_bar_pos: MobileStatusBarPos,
    pub side_button_toggle: bool,
    pub wakelock_and_bt_mic: bool,
    pub widget_and_quick_tile: bool,
    pub proximity_pocket_guard: bool,
    pub haptics_enabled: bool,
    pub biometric_keystore: bool,
}

impl Default for AndroidConfig {
    fn default() -> Self {
        Self {
            show_bottom_nav: true,
            status_bar_pos: MobileStatusBarPos::Top,
            side_button_toggle: true,
            wakelock_and_bt_mic: true,
            widget_and_quick_tile: true,
            proximity_pocket_guard: true,
            haptics_enabled: true,
            biometric_keystore: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default)]
    pub config_rev: u64,
    #[serde(default)]
    pub config_updated_by: String,
    pub theme: ThemeMode,
    pub accent_hex: String,
    #[serde(default)]
    pub use_os_accent: bool,
    pub editor_font_size: EditorFontSize,
    pub language: Language,
    pub joplin_import_strategy: JoplinImportStrategy,
    pub plain_md_export_enabled: bool,
    pub trash_retention_days: u16,
    pub gemini: GeminiConfig,
    pub audio: AudioPolicyConfig,
    pub webdav: WebDavConfig,
    pub windows: WindowsConfig,
    pub android: AndroidConfig,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            config_rev: 0,
            config_updated_by: String::new(),
            theme: ThemeMode::System,
            accent_hex: "#2563eb".into(),
            use_os_accent: false,
            editor_font_size: EditorFontSize::Medium,
            language: Language::Ru,
            joplin_import_strategy: JoplinImportStrategy::UpdateIfNewer,
            plain_md_export_enabled: false,
            trash_retention_days: 30,
            gemini: GeminiConfig::default(),
            audio: AudioPolicyConfig::default(),
            webdav: WebDavConfig::default(),
            windows: WindowsConfig::default(),
            android: AndroidConfig::default(),
        }
    }
}

/// Cross-device portable configuration subset synced via WebDAV using version counters (`config_rev`).
/// Excludes machine-local paths, window geometry, autostart, selected microphone, and API secrets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortableSyncConfig {
    pub config_rev: u64,
    pub config_updated_by: String,
    pub theme: ThemeMode,
    pub accent_hex: String,
    pub use_os_accent: bool,
    pub editor_font_size: EditorFontSize,
    pub language: Language,
    pub joplin_import_strategy: JoplinImportStrategy,
    pub plain_md_export_enabled: bool,
    pub trash_retention_days: u16,
    pub gemini: GeminiConfig,
    pub audio: AudioPolicyConfig,
    pub webdav_interval_minutes: u16,
    pub webdav_auto_sync_triggers: bool,
    pub webdav_backup_retention_count: u16,
    pub webdav_backup_auto_upload: bool,
    pub webdav_backup_interval_hours: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigMergeOutcome {
    KeepLocal,
    AcceptRemote(PortableSyncConfig),
}

impl AppConfig {
    pub fn bump_config_rev(&mut self, device_id: &str) {
        self.config_rev = self.config_rev.saturating_add(1);
        self.config_updated_by = device_id.to_string();
    }

    pub fn to_portable_sync(&self) -> PortableSyncConfig {
        PortableSyncConfig {
            config_rev: self.config_rev,
            config_updated_by: self.config_updated_by.clone(),
            theme: self.theme,
            accent_hex: self.accent_hex.clone(),
            use_os_accent: self.use_os_accent,
            editor_font_size: self.editor_font_size,
            language: self.language,
            joplin_import_strategy: self.joplin_import_strategy,
            plain_md_export_enabled: self.plain_md_export_enabled,
            trash_retention_days: self.trash_retention_days,
            gemini: self.gemini.clone(),
            audio: self.audio.clone(),
            webdav_interval_minutes: self.webdav.interval_minutes,
            webdav_auto_sync_triggers: self.webdav.auto_sync_triggers,
            webdav_backup_retention_count: self.webdav.backup_retention_count,
            webdav_backup_auto_upload: self.webdav.backup_auto_upload,
            webdav_backup_interval_hours: self.webdav.backup_interval_hours,
        }
    }

    pub fn apply_portable_sync(&mut self, remote: &PortableSyncConfig) {
        self.config_rev = remote.config_rev;
        self.config_updated_by = remote.config_updated_by.clone();
        self.theme = remote.theme;
        self.accent_hex = remote.accent_hex.clone();
        self.use_os_accent = remote.use_os_accent;
        self.editor_font_size = remote.editor_font_size;
        self.language = remote.language;
        self.joplin_import_strategy = remote.joplin_import_strategy;
        self.plain_md_export_enabled = remote.plain_md_export_enabled;
        self.trash_retention_days = remote.trash_retention_days;
        self.gemini = remote.gemini.clone();
        self.audio = remote.audio.clone();
        self.webdav.interval_minutes = remote.webdav_interval_minutes;
        self.webdav.auto_sync_triggers = remote.webdav_auto_sync_triggers;
        self.webdav.backup_retention_count = remote.webdav_backup_retention_count;
        self.webdav.backup_auto_upload = remote.webdav_backup_auto_upload;
        self.webdav.backup_interval_hours = remote.webdav_backup_interval_hours;
    }
}

/// Deterministic settings merge based strictly on monotonic `config_rev` counters
/// (with `config_updated_by` tie-breaker on equal counter) — immune to device clock drift.
pub fn merge_portable_configs(
    local: &PortableSyncConfig,
    remote: &PortableSyncConfig,
) -> ConfigMergeOutcome {
    if remote.config_rev > local.config_rev {
        return ConfigMergeOutcome::AcceptRemote(remote.clone());
    }
    if remote.config_rev < local.config_rev {
        return ConfigMergeOutcome::KeepLocal;
    }
    if remote != local && remote.config_updated_by > local.config_updated_by {
        ConfigMergeOutcome::AcceptRemote(remote.clone())
    } else {
        ConfigMergeOutcome::KeepLocal
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_uses_counters_and_preserves_local_machine_fields() {
        let mut a = AppConfig::default();
        a.windows.win_width = 900;
        a.windows.selected_microphone = "Local USB Mic".into();
        a.bump_config_rev("dev_a");

        let mut b = AppConfig::default();
        b.language = Language::En;
        b.theme = ThemeMode::Dark;
        b.bump_config_rev("dev_b");
        b.bump_config_rev("dev_b");

        match merge_portable_configs(&a.to_portable_sync(), &b.to_portable_sync()) {
            ConfigMergeOutcome::AcceptRemote(r) => a.apply_portable_sync(&r),
            ConfigMergeOutcome::KeepLocal => panic!("expected remote rev 2 to win over rev 1"),
        }
        assert_eq!(a.config_rev, 2);
        assert_eq!(a.language, Language::En);
        assert_eq!(a.theme, ThemeMode::Dark);
        assert_eq!(a.windows.win_width, 900);
        assert_eq!(a.windows.selected_microphone, "Local USB Mic");
    }
}

