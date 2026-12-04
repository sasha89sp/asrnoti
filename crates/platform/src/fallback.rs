use crate::{AppPaths, PlatformAdapter, PlatformCapabilities, TargetOs};
use std::path::PathBuf;

/// Modular fallback adapter for future Linux, macOS, and iOS targets with graceful degradation.
pub struct FallbackPlatform {
    paths: AppPaths,
    os: TargetOs,
}

impl FallbackPlatform {
    pub fn new(override_data_dir: Option<PathBuf>) -> Self {
        let os = if cfg!(target_os = "macos") {
            TargetOs::MacOs
        } else if cfg!(target_os = "ios") {
            TargetOs::Ios
        } else {
            TargetOs::Linux
        };

        let root = override_data_dir.unwrap_or_else(|| {
            std::env::var_os("XDG_DATA_HOME")
                .map(PathBuf::from)
                .or_else(|| {
                    std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share"))
                })
                .unwrap_or_else(|| PathBuf::from("."))
                .join("voicenote")
        });

        Self {
            paths: AppPaths::from_root(root),
            os,
        }
    }
}

impl PlatformAdapter for FallbackPlatform {
    fn target_os(&self) -> TargetOs {
        self.os
    }

    fn is_mobile(&self) -> bool {
        matches!(self.os, TargetOs::Ios)
    }

    fn capabilities(&self) -> PlatformCapabilities {
        PlatformCapabilities {
            has_system_tray: !self.is_mobile(),
            has_global_hotkeys: !self.is_mobile(),
            has_active_window_paste: false,
            has_auto_ducking: false,
            has_autostart_options: false,
            has_portable_userdata: false,
            has_dpapi_secrets: false,
            has_android_keystore: false,
            has_foreground_service: false,
            has_widget_and_tile: false,
            has_share_in: false,
            has_haptics: self.is_mobile(),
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
        self.paths.data_root.display().to_string()
    }
}
