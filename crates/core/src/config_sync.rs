use crate::config::{
    AppConfig, AudioPolicyConfig, EditorFontSize, GeminiConfig, JoplinImportStrategy, Language,
    NotificationConfig, ThemeMode,
};
use crate::display_prefs::DisplayPrefs;
use crate::engine_config::EnginesConfig;
use crate::local_llm_config::LocalLlmUsageMode;
use serde::{Deserialize, Serialize};

fn default_true() -> bool {
    true
}

/// Cross-device portable configuration subset synced via WebDAV using version counters (`config_rev`).
/// Excludes machine-local paths, window geometry, autostart, selected microphone, device LLM endpoints, and API secrets.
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
    #[serde(default)]
    pub compact_list_mode: bool,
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
    pub local_llm_usage_mode: LocalLlmUsageMode,
    #[serde(default = "default_true")]
    pub local_llm_postprocess_smart_text: bool,
    #[serde(default = "default_true")]
    pub local_llm_extract_tasks: bool,
    #[serde(default)]
    pub local_llm_use_for_clipboard_dictation: bool,
    #[serde(default)]
    pub local_llm_use_for_ai_assistant_and_summary: bool,
    pub webdav_interval_minutes: u16,
    pub webdav_auto_sync_triggers: bool,
    pub webdav_backup_retention_count: u16,
    pub webdav_backup_auto_upload: bool,
    pub webdav_backup_interval_hours: u16,
    #[serde(default = "crate::update::default_github_update_repo_string")]
    pub github_update_repo: String,
    #[serde(default = "default_true")]
    pub github_update_include_prereleases: bool,
    #[serde(default)]
    pub engines: EnginesConfig,
    #[serde(default)]
    pub display: DisplayPrefs,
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
            compact_list_mode: self.compact_list_mode,
            voice_tasks_as_separate_cards: self.voice_tasks_as_separate_cards,
            trash_originals_on_merge: self.trash_originals_on_merge,
            notifications_enabled: self.notifications_enabled,
            notifications: self.notifications.clone(),
            gemini: self.gemini.clone(),
            audio: self.audio.clone(),
            local_llm_usage_mode: self.local_llm.usage_mode,
            local_llm_postprocess_smart_text: self.local_llm.postprocess_smart_text,
            local_llm_extract_tasks: self.local_llm.extract_tasks,
            local_llm_use_for_clipboard_dictation: self.local_llm.use_for_clipboard_dictation,
            local_llm_use_for_ai_assistant_and_summary: self.local_llm.use_for_ai_assistant_and_summary,
            webdav_interval_minutes: self.webdav.interval_minutes,
            webdav_auto_sync_triggers: self.webdav.auto_sync_triggers,
            webdav_backup_retention_count: self.webdav.backup_retention_count,
            webdav_backup_auto_upload: self.webdav.backup_auto_upload,
            webdav_backup_interval_hours: self.webdav.backup_interval_hours,
            github_update_repo: self.github_update_repo.clone(),
            github_update_include_prereleases: self.github_update_include_prereleases,
            engines: self.engines,
            display: self.display.clone(),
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
        self.compact_list_mode = remote.compact_list_mode;
        self.voice_tasks_as_separate_cards = remote.voice_tasks_as_separate_cards;
        self.trash_originals_on_merge = remote.trash_originals_on_merge;
        self.notifications_enabled = remote.notifications_enabled;
        self.notifications = remote.notifications.clone();
        self.gemini = remote.gemini.clone();
        self.audio = remote.audio.clone();
        self.local_llm.usage_mode = remote.local_llm_usage_mode;
        self.local_llm.postprocess_smart_text = remote.local_llm_postprocess_smart_text;
        self.local_llm.extract_tasks = remote.local_llm_extract_tasks;
        self.local_llm.use_for_clipboard_dictation = remote.local_llm_use_for_clipboard_dictation;
        self.local_llm.use_for_ai_assistant_and_summary = remote.local_llm_use_for_ai_assistant_and_summary;
        self.webdav.interval_minutes = remote.webdav_interval_minutes;
        self.webdav.auto_sync_triggers = remote.webdav_auto_sync_triggers;
        self.webdav.backup_retention_count = remote.webdav_backup_retention_count;
        self.webdav.backup_auto_upload = remote.webdav_backup_auto_upload;
        self.webdav.backup_interval_hours = remote.webdav_backup_interval_hours;
        self.github_update_repo = remote.github_update_repo.clone();
        self.github_update_include_prereleases = remote.github_update_include_prereleases;
        self.engines = remote.engines;
        self.display = remote.display.clone();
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
        a.windows.sidebar_width = 310;
        a.windows.notes_list_ratio_pct = 55;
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
        assert_eq!(a.windows.sidebar_width, 310);
        assert_eq!(a.windows.notes_list_ratio_pct, 55);
        assert_eq!(a.windows.selected_microphone, "Local USB Mic");
    }

    #[test]
    fn syncs_cleared_github_update_repo_without_reverting_to_default() {
        let mut a = AppConfig::default();
        a.bump_config_rev("dev_a");
        let mut b = AppConfig::default();
        b.github_update_repo.clear();
        b.bump_config_rev("dev_b");
        b.bump_config_rev("dev_b");

        match merge_portable_configs(&a.to_portable_sync(), &b.to_portable_sync()) {
            ConfigMergeOutcome::AcceptRemote(r) => a.apply_portable_sync(&r),
            ConfigMergeOutcome::KeepLocal => panic!("expected remote rev 2 to win"),
        }
        assert_eq!(a.github_update_repo, "");
    }
}
