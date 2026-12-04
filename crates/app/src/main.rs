#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

use voicenote_app::platform_controller::enqueue_cli_file_args;
use voicenote_platform::{PlatformError, SingleInstanceGuard};

fn main() {
    let _single_instance = match SingleInstanceGuard::acquire() {
        Ok(guard) => guard,
        Err(PlatformError::AlreadyRunning) => {
            std::process::exit(0);
        }
        Err(err) => {
            eprintln!("VoiceNote instance guard warning: {err}");
            std::process::exit(1);
        }
    };

    let start_minimized = enqueue_cli_file_args();
    if let Err(err) = voicenote_app::run_app(None, start_minimized) {
        eprintln!("VoiceNote fatal startup error: {err}");
        std::process::exit(1);
    }
}
