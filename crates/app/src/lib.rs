pub mod android_jni;
pub mod audio_controller;
pub mod controller;
pub mod platform_controller;
pub mod presenter;
pub mod settings_controller;
pub mod state;
pub mod sync_workers;
pub mod vault_controller;
pub mod workers;

use slint::{CloseRequestResponse, ComponentHandle};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use voicenote_platform::{
    create_platform_adapter, start_windows_hotkeys, start_windows_tray,
};
use voicenote_ui::{MainWindow, Theme};

pub fn run_app(override_data_dir: Option<PathBuf>, start_minimized: bool) -> Result<(), slint::PlatformError> {
    let platform = create_platform_adapter(override_data_dir);
    let is_desktop = !platform.is_mobile();
    let prefers_dark = platform.os_prefers_dark();
    let hotkey_status = if is_desktop {
        start_windows_hotkeys()
    } else {
        voicenote_platform::HotkeyStatus::default()
    };
    if is_desktop {
        let _ = start_windows_tray();
    }

    let app_state = Arc::new(Mutex::new(state::AppState::bootstrap(
        platform,
        hotkey_status,
    )));

    let window = MainWindow::new()?;
    window.global::<Theme>().set_is_dark(prefers_dark);

    if let Ok(s) = app_state.lock() {
        window.set_gemini_api_key(s.gemini_api_key.clone().into());
        window.set_webdav_password(s.webdav_password.clone().into());
        presenter::project_to_ui(&s, &window);
    }
    controller::bind_callbacks(&window, app_state.clone());

    if is_desktop {
        let st_close = app_state.clone();
        let weak_close = window.as_weak();
        window.window().on_close_requested(move || {
            let minimize = st_close
                .lock()
                .map(|s| s.config.windows.minimize_to_tray_on_close)
                .unwrap_or(false);
            if minimize {
                if let Some(w) = weak_close.upgrade() {
                    let _ = w.hide();
                }
                CloseRequestResponse::KeepWindowShown
            } else {
                let _ = slint::quit_event_loop();
                CloseRequestResponse::HideWindow
            }
        });
    }

    let _pump_timer = platform_controller::start_platform_event_pump(&window, app_state);
    if is_desktop {
        if !start_minimized {
            window.show()?;
        }
        slint::run_event_loop_until_quit()
    } else {
        window.run()
    }
}

#[cfg(target_os = "android")]
#[no_mangle]
pub fn android_main(app: slint::android::AndroidApp) {
    let data_dir = app.internal_data_path();
    slint::android::init(app).expect("Failed to initialize Slint Android backend");
    let _ = run_app(data_dir, false);
}
