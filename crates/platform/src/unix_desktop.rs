use crate::{AppPaths, PlatformAdapter, PlatformCapabilities, TargetOs};
use std::path::PathBuf;

/// Desktop platform adapter for Linux (XDG data dir) and macOS (Application Support).
pub struct UnixDesktopPlatform {
    os: TargetOs,
    paths: AppPaths,
}

impl UnixDesktopPlatform {
    pub fn new(override_data_dir: Option<PathBuf>) -> Self {
        let os = if cfg!(target_os = "macos") {
            TargetOs::MacOs
        } else {
            TargetOs::Linux
        };
        let root = override_data_dir.unwrap_or_else(|| resolve_unix_data_root(os));
        Self {
            os,
            paths: AppPaths::from_root(root),
        }
    }
}

fn resolve_unix_data_root(os: TargetOs) -> PathBuf {
    for env_key in ["ASRQ_DATA_DIR", "VOICENOTE_DATA_DIR"] {
        if let Ok(custom) = std::env::var(env_key) {
            if !custom.trim().is_empty() {
                return PathBuf::from(custom);
            }
        }
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    match os {
        TargetOs::MacOs => {
            let support = PathBuf::from(&home).join("Library").join("Application Support");
            let preferred = support.join("AsrQ");
            let legacy = support.join("VoiceNote");
            if !preferred.exists() && legacy.exists() {
                legacy
            } else {
                preferred
            }
        }
        _ => {
            let xdg = std::env::var("XDG_DATA_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|_| PathBuf::from(&home).join(".local").join("share"));
            let preferred = xdg.join("asrq");
            let legacy = xdg.join("voicenote");
            if !preferred.exists() && legacy.exists() {
                legacy
            } else {
                preferred
            }
        }
    }
}

impl PlatformAdapter for UnixDesktopPlatform {
    fn target_os(&self) -> TargetOs {
        self.os
    }

    fn is_mobile(&self) -> bool {
        false
    }

    fn capabilities(&self) -> PlatformCapabilities {
        PlatformCapabilities {
            has_system_tray: false,
            has_global_hotkeys: false,
            has_active_window_paste: false,
            has_auto_ducking: false,
            has_autostart_options: false,
            has_portable_userdata: true,
            has_dpapi_secrets: false,
            has_android_keystore: false,
            has_foreground_service: false,
            has_widget_and_tile: false,
            has_share_in: false,
            has_haptics: false,
        }
    }

    fn paths(&self) -> &AppPaths {
        &self.paths
    }

    fn os_prefers_dark(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            std::process::Command::new("defaults")
                .args(["read", "-g", "AppleInterfaceStyle"])
                .output()
                .ok()
                .map(|o| {
                    o.status.success()
                        && String::from_utf8_lossy(&o.stdout)
                            .trim()
                            .eq_ignore_ascii_case("Dark")
                })
                .unwrap_or(false)
        }
        #[cfg(not(target_os = "macos"))]
        {
            true
        }
    }

    fn os_accent_hex(&self) -> String {
        "#2563eb".into()
    }

    fn display_data_path(&self) -> String {
        self.paths.data_root.display().to_string()
    }
}
