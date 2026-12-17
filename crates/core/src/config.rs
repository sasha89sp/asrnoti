pub use crate::coding_workspace::CodingWorkspaceConfig;
pub use crate::config_sync::{merge_portable_configs, ConfigMergeOutcome, PortableSyncConfig};
pub use crate::local_llm_config::{
    LocalLlmConfig, LocalLlmGpuBackend, LocalLlmProvider, LocalLlmUsageMode,
};
pub use crate::widget::DesktopWidgetConfig;
use crate::events::SortOrder;
use serde::{Deserialize, Serialize};

fn default_true() -> bool { true }
fn default_notes_sort_order() -> SortOrder { SortOrder::UpdatedDesc }
fn default_todo_sort_order() -> SortOrder { SortOrder::DueAsc }
fn default_revision_retention_days() -> u16 { 90 }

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

fn default_dictate_clipboard_hk() -> String {
    "Ctrl + Alt + D".into()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HotkeyConfig {
    pub primary: String,
    pub primary_push_to_talk: bool,
    #[serde(default = "default_dictate_clipboard_hk")]
    pub dictate_clipboard: String,
    #[serde(default = "default_true")]
    pub dictate_clipboard_push_to_talk: bool,
    pub secondary_history: String,
    pub paste_last: String,
    pub cancel: String,
}

impl Default for HotkeyConfig {
    fn default() -> Self {
        Self {
            primary: "Ctrl + Alt + Space".into(),
            primary_push_to_talk: true,
            dictate_clipboard: default_dictate_clipboard_hk(),
            dictate_clipboard_push_to_talk: true,
            secondary_history: "Ctrl + Alt + H".into(),
            paste_last: "Ctrl + Alt + V".into(),
            cancel: "Esc".into(),
        }
    }
}

fn default_voice_task_triggers() -> String {
    "задача, создай задачу, поставь задачу, напомни".into()
}

fn default_notif_duration_secs() -> u16 {
    8
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NotificationDeliveryMode {
    Overlay,
    SystemOs,
    Both,
}

impl Default for NotificationDeliveryMode {
    fn default() -> Self {
        Self::Overlay
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_true")]
    pub notify_tasks: bool,
    #[serde(default = "default_true")]
    pub notify_transcription_done: bool,
    #[serde(default = "default_true")]
    pub notify_errors: bool,
    #[serde(default)]
    pub delivery_mode: NotificationDeliveryMode,
    #[serde(default = "default_true")]
    pub sound_enabled: bool,
    #[serde(default = "default_notif_duration_secs")]
    pub duration_secs: u16,
    #[serde(default = "default_true")]
    pub sticky_tasks: bool,
}

impl Default for NotificationConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            notify_tasks: true,
            notify_transcription_done: true,
            notify_errors: true,
            delivery_mode: NotificationDeliveryMode::Overlay,
            sound_enabled: true,
            duration_secs: default_notif_duration_secs(),
            sticky_tasks: true,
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
    #[serde(default = "default_true")]
    pub smart_voice_task_triggers_enabled: bool,
    #[serde(default = "default_voice_task_triggers")]
    pub smart_voice_task_triggers: String,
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
            smart_voice_task_triggers_enabled: true,
            smart_voice_task_triggers: default_voice_task_triggers(),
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
    #[serde(default)]
    pub preferred_offline_model_id: String,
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
            preferred_offline_model_id: String::new(),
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

fn default_sidebar_width() -> u32 {
    244
}

fn default_notes_list_ratio_pct() -> u16 {
    42
}

fn default_clipboard_history_retention_days() -> u32 {
    30
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowsConfig {
    pub sidebar_mode: SidebarMode,
    #[serde(default = "default_sidebar_width")]
    pub sidebar_width: u32,
    #[serde(default = "default_notes_list_ratio_pct")]
    pub notes_list_ratio_pct: u16,
    pub selected_microphone: String,
    pub paste_mode: PasteMode,
    pub protect_clipboard: bool,
    #[serde(default)]
    pub clipboard_dictation_auto_paste: bool,
    #[serde(default = "default_clipboard_history_retention_days")]
    pub clipboard_history_retention_days: u32,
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
    #[serde(default)]
    pub tasks_widget: DesktopWidgetConfig,
}

impl Default for WindowsConfig {
    fn default() -> Self {
        Self {
            sidebar_mode: SidebarMode::Full,
            sidebar_width: default_sidebar_width(),
            notes_list_ratio_pct: default_notes_list_ratio_pct(),
            selected_microphone: "System Default Microphone".into(),
            paste_mode: PasteMode::ClipboardCtrlV,
            protect_clipboard: true,
            clipboard_dictation_auto_paste: false,
            clipboard_history_retention_days: default_clipboard_history_retention_days(),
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
            tasks_widget: DesktopWidgetConfig::default(),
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
    #[serde(default = "default_revision_retention_days")]
    pub revision_retention_days: u16,
    #[serde(default)]
    pub compact_list_mode: bool,
    #[serde(default)]
    pub show_tasks_in_all_notes: bool,
    #[serde(default)]
    pub show_tasks_in_notebooks: bool,
    #[serde(default)]
    pub ai_studio_sidebar_captures_context: bool,
    #[serde(default = "default_notes_sort_order")]
    pub notes_sort_order: SortOrder,
    #[serde(default = "default_todo_sort_order")]
    pub todo_sort_order: SortOrder,
    #[serde(default = "default_true")]
    pub voice_tasks_as_separate_cards: bool,
    #[serde(default = "default_true")]
    pub trash_originals_on_merge: bool,
    #[serde(default = "default_true")]
    pub notifications_enabled: bool,
    #[serde(default)]
    pub notifications: NotificationConfig,
    pub gemini: GeminiConfig,
    pub audio: AudioPolicyConfig,
    #[serde(default)]
    pub local_llm: LocalLlmConfig,
    pub webdav: WebDavConfig,
    pub windows: WindowsConfig,
    pub android: AndroidConfig,
    #[serde(default = "crate::update::default_github_update_repo_string")]
    pub github_update_repo: String,
    #[serde(default = "default_true")]
    pub github_update_include_prereleases: bool,
    #[serde(default)]
    pub last_installed_update_id: String,
    #[serde(default)]
    pub engines: crate::engine_config::EnginesConfig,
    #[serde(default)]
    pub ai_coding: CodingWorkspaceConfig,
    #[serde(default)]
    pub display: crate::display_prefs::DisplayPrefs,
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
            revision_retention_days: default_revision_retention_days(),
            compact_list_mode: false,
            show_tasks_in_all_notes: false,
            show_tasks_in_notebooks: false,
            ai_studio_sidebar_captures_context: false,
            notes_sort_order: default_notes_sort_order(),
            todo_sort_order: default_todo_sort_order(),
            voice_tasks_as_separate_cards: true,
            trash_originals_on_merge: true,
            notifications_enabled: true,
            notifications: NotificationConfig::default(),
            gemini: GeminiConfig::default(),
            audio: AudioPolicyConfig::default(),
            local_llm: LocalLlmConfig::default(),
            webdav: WebDavConfig::default(),
            windows: WindowsConfig::default(),
            android: AndroidConfig::default(),
            github_update_repo: crate::update::default_github_update_repo_string(),
            github_update_include_prereleases: true,
            last_installed_update_id: String::new(),
            engines: crate::engine_config::EnginesConfig::default(),
            ai_coding: CodingWorkspaceConfig::default(),
            display: crate::display_prefs::DisplayPrefs::default(),
        }
    }
}
