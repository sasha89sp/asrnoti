use crate::controller::refresh;
use crate::state::AppState;
use slint::{Color, ComponentHandle, PhysicalPosition, PhysicalSize};
use std::sync::{Arc, Mutex};
use voicenote_core::{
    AppConfig, AutostartMethod, EditorFontSize, MobileStatusBarPos, ThemeMode,
};
use voicenote_infra::save_json_atomic;
use voicenote_platform::sync_windows_autostart;
use voicenote_ui::{MainWindow, Theme};

/// Parses `#rrggbb` into a Slint `Color` with fallback to Fluent Blue `#2563eb`.
pub fn parse_hex_color(hex: &str) -> (Color, Color) {
    let clean = hex.trim().trim_start_matches('#');
    if clean.len() >= 6 {
        if let (Ok(r), Ok(g), Ok(b)) = (
            u8::from_str_radix(&clean[0..2], 16),
            u8::from_str_radix(&clean[2..4], 16),
            u8::from_str_radix(&clean[4..6], 16),
        ) {
            return (
                Color::from_rgb_u8(r, g, b),
                Color::from_argb_u8(41, r, g, b),
            );
        }
    }
    (
        Color::from_rgb_u8(0x25, 0x63, 0xeb),
        Color::from_argb_u8(41, 0x25, 0x63, 0xeb),
    )
}

/// Applies configured theme (`System` / `Dark` / `Light`) and accent color (`OS` / custom hex) to Slint `Theme`.
pub fn apply_theme_and_accent_to_ui(state: &AppState, ui: &MainWindow) {
    let theme = ui.global::<Theme>();
    let is_dark = match state.config.theme {
        ThemeMode::System => state.platform.os_prefers_dark(),
        ThemeMode::Dark => true,
        ThemeMode::Light => false,
    };
    theme.set_is_dark(is_dark);

    let hex = if state.config.use_os_accent {
        state.platform.os_accent_hex()
    } else {
        state.config.accent_hex.clone()
    };
    let (c, soft) = parse_hex_color(&hex);
    theme.set_accent(c);
    theme.set_accent_soft(soft);
    theme.set_editor_font_size(state.config.editor_font_size.as_px());
}

/// Restores saved Windows size and position on startup.
pub fn restore_window_geometry(ui: &MainWindow, cfg: &AppConfig) {
    let w = cfg.windows.win_width.max(640);
    let h = cfg.windows.win_height.max(480);
    ui.window().set_size(PhysicalSize::new(w, h));
    if cfg.windows.win_x != -1 || cfg.windows.win_y != -1 {
        let x = cfg.windows.win_x.clamp(-3840, 7680);
        let y = cfg.windows.win_y.clamp(-2160, 4320);
        ui.window().set_position(PhysicalPosition::new(x, y));
    }
}

/// Captures current window size & position into `AppConfig` and persists atomically if changed.
pub fn capture_and_save_window_geometry(ui: &MainWindow, state: &mut AppState) {
    if state.platform.is_mobile() {
        return;
    }
    let size = ui.window().size();
    let pos = ui.window().position();
    if size.width < 320 || size.height < 240 {
        return;
    }
    let changed = state.config.windows.win_width != size.width
        || state.config.windows.win_height != size.height
        || state.config.windows.win_x != pos.x
        || state.config.windows.win_y != pos.y;
    if changed {
        state.config.windows.win_width = size.width;
        state.config.windows.win_height = size.height;
        state.config.windows.win_x = pos.x;
        state.config.windows.win_y = pos.y;
        let _ = save_json_atomic(&state.platform.paths().config_path, &state.config);
    }
}

pub fn bind_appearance_and_autostart(ui: &MainWindow, state: &Arc<Mutex<AppState>>) {
    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_set_theme_mode(move |mode| {
        if let (Ok(mut s), Some(w)) = (st.lock(), weak.upgrade()) {
            s.config.theme = match mode.as_str() {
                "dark" => ThemeMode::Dark,
                "light" => ThemeMode::Light,
                _ => ThemeMode::System,
            };
            s.bump_config_rev();
            apply_theme_and_accent_to_ui(&s, &w);
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_set_accent_choice(move |use_os, hex| {
        if let (Ok(mut s), Some(w)) = (st.lock(), weak.upgrade()) {
            s.config.use_os_accent = use_os;
            if !use_os {
                s.config.accent_hex = hex.to_string();
            }
            s.bump_config_rev();
            apply_theme_and_accent_to_ui(&s, &w);
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
            if use_os {
                let detected = s.platform.os_accent_hex();
                s.set_toast(format!("Применён акцент ОС ({detected})"), None);
            }
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_set_autostart_method(move |method| {
        if let Ok(mut s) = st.lock() {
            s.config.windows.autostart_method = if method.as_str() == "shortcut" {
                AutostartMethod::Shortcut
            } else {
                AutostartMethod::Registry
            };
            let use_shortcut = s.config.windows.autostart_method == AutostartMethod::Shortcut;
            if let Err(err) = sync_windows_autostart(
                s.config.windows.autostart_enabled,
                s.config.windows.autostart_minimized,
                use_shortcut,
            ) {
                s.record_error(format!("Ошибка автозапуска: {err}"));
                s.set_toast(format!("Ошибка автозапуска: {err}"), None);
            } else {
                let label = if use_shortcut { "Ярлык (.lnk)" } else { "Реестр" };
                s.set_toast(format!("Способ автозапуска: {label}"), None);
            }
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_set_backup_interval_hours(move |hrs| {
        if let Ok(mut s) = st.lock() {
            s.config.webdav.backup_interval_hours = hrs.clamp(0, 168) as u16;
            s.bump_config_rev();
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_set_editor_font_size(move |px| {
        if let (Ok(mut s), Some(w)) = (st.lock(), weak.upgrade()) {
            s.config.editor_font_size = if px < 11.8 {
                EditorFontSize::Small
            } else if px > 13.5 {
                EditorFontSize::Large
            } else {
                EditorFontSize::Medium
            };
            s.bump_config_rev();
            apply_theme_and_accent_to_ui(&s, &w);
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_set_mobile_statusbar_pos(move |pos| {
        if let Ok(mut s) = st.lock() {
            s.config.android.status_bar_pos = match pos.as_str() {
                "bottom" => MobileStatusBarPos::Bottom,
                "hidden" => MobileStatusBarPos::Hidden,
                _ => MobileStatusBarPos::Top,
            };
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_set_sidebar_mode(move |mode| {
        if let Ok(mut s) = st.lock() {
            s.config.windows.sidebar_mode = match mode.as_str() {
                "icons" => voicenote_core::SidebarMode::IconsOnly,
                "hidden" => voicenote_core::SidebarMode::Hidden,
                _ => voicenote_core::SidebarMode::Full,
            };
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_save_panel_layout(move |sidebar_w, split_ratio| {
        if let Ok(mut s) = st.lock() {
            s.config.windows.sidebar_width = (sidebar_w.clamp(175, 380)) as u32;
            let pct = (split_ratio.clamp(0.22, 0.72) * 100.0).round() as u16;
            s.config.windows.notes_list_ratio_pct = pct.clamp(22, 72);
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
        }
        refresh(&st, &weak);
    });
}
