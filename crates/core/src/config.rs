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
        }
    }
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
    pub theme: ThemeMode,
    pub accent_hex: String,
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
            theme: ThemeMode::Dark,
            accent_hex: "#2563eb".into(),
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
