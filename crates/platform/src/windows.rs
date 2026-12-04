use crate::windows_sys_ops::{detect_windows_accent_hex, detect_windows_dark_theme};
use crate::{AppPaths, PlatformAdapter, PlatformCapabilities, TargetOs};
use std::path::PathBuf;

/// Windows portable adapter storing all user state strictly in `UserData/` next to the `.exe`.
pub struct WindowsPlatform {
    paths: AppPaths,
}

impl WindowsPlatform {
    pub fn new(override_data_dir: Option<PathBuf>) -> Self {
        let root = override_data_dir.unwrap_or_else(resolve_portable_userdata_dir);
        Self {
            paths: AppPaths::from_root(root),
        }
    }
}

fn resolve_portable_userdata_dir() -> PathBuf {
    if let Ok(exe_path) = std::env::current_exe() {
        if let Some(exe_dir) = exe_path.parent() {
            return exe_dir.join("UserData");
        }
    }
    PathBuf::from("UserData")
}

impl PlatformAdapter for WindowsPlatform {
    fn target_os(&self) -> TargetOs {
        TargetOs::Windows
    }

    fn is_mobile(&self) -> bool {
        false
    }

    fn capabilities(&self) -> PlatformCapabilities {
        PlatformCapabilities {
            has_system_tray: true,
            has_global_hotkeys: true,
            has_active_window_paste: true,
            has_auto_ducking: true,
            has_autostart_options: true,
            has_portable_userdata: true,
            has_dpapi_secrets: true,
            has_android_keystore: false,
            has_foreground_service: false,
            has_widget_and_tile: false,
            has_share_in: true,
            has_haptics: false,
        }
    }

    fn paths(&self) -> &AppPaths {
        &self.paths
    }

    fn os_prefers_dark(&self) -> bool {
        detect_windows_dark_theme()
    }

    fn os_accent_hex(&self) -> String {
        detect_windows_accent_hex()
    }

    fn display_data_path(&self) -> String {
        format!("{} · DPAPI", self.paths.data_root.display())
    }
}
