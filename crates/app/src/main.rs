#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

use std::path::PathBuf;
use voicenote_app::platform_controller::enqueue_cli_file_args;
use voicenote_platform::{
    append_crash_entry, install_panic_crash_logger, show_fatal_error_dialog, PlatformError,
    SingleInstanceGuard,
};

fn early_crash_log_path() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("UserData").join("crash.log")))
        .unwrap_or_else(|| PathBuf::from("UserData").join("crash.log"))
}

fn main() {
    let crash_log = early_crash_log_path();
    install_panic_crash_logger(crash_log.clone());

    let _single_instance = match SingleInstanceGuard::acquire() {
        Ok(guard) => guard,
        Err(PlatformError::AlreadyRunning) => {
            std::process::exit(0);
        }
        Err(err) => {
            let msg = format!("VoiceNote instance guard error: {err}");
            let _ = append_crash_entry(&crash_log, &msg);
            show_fatal_error_dialog("VoiceNote — Ошибка запуска", &msg);
            std::process::exit(1);
        }
    };

    let start_minimized = enqueue_cli_file_args();
    if let Err(err) = voicenote_app::run_app(None, start_minimized) {
        let msg = format!("Не удалось открыть окно VoiceNote: {err}");
        let _ = append_crash_entry(&crash_log, &msg);
        show_fatal_error_dialog("VoiceNote — Ошибка запуска", &msg);
        std::process::exit(1);
    }
}
