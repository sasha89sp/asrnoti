#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

use std::path::PathBuf;
use voicenote_app::platform_controller::enqueue_cli_file_args;
use voicenote_platform::{
    append_crash_entry, append_update_log, cleanup_old_update_artifacts,
    install_panic_crash_logger, register_single_instance_guard, show_fatal_error_dialog,
    wait_for_process_exit, PlatformError, SingleInstanceGuard,
};

fn early_user_data_dir() -> PathBuf {
    voicenote_platform::create_platform_adapter(None)
        .paths()
        .data_root
        .clone()
}

fn parse_wait_exit_pid() -> Option<u32> {
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--wait-exit-pid" {
            return args.next().and_then(|v| v.parse::<u32>().ok());
        }
        if let Some(rest) = arg.strip_prefix("--wait-exit-pid=") {
            return rest.parse::<u32>().ok();
        }
    }
    None
}

fn acquire_instance_with_retry(after_update: bool) -> Result<SingleInstanceGuard, PlatformError> {
    let max_attempts = if after_update { 150 } else { 1 };
    for attempt in 0..max_attempts {
        match SingleInstanceGuard::acquire() {
            Ok(guard) => return Ok(guard),
            Err(PlatformError::AlreadyRunning) if attempt + 1 < max_attempts => {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            Err(err) => return Err(err),
        }
    }
    Err(PlatformError::AlreadyRunning)
}

fn main() {
    let data_dir = early_user_data_dir();
    let crash_log = data_dir.join("crash.log");
    install_panic_crash_logger(crash_log.clone());

    let wait_pid = parse_wait_exit_pid();
    if let Some(pid) = wait_pid {
        append_update_log(&data_dir, &format!("Новый процесс запущен, ожидание завершения PID={pid}"));
        wait_for_process_exit(pid, 15_000);
        append_update_log(&data_dir, &format!("Ожидание PID={pid} завершено"));
    }
    cleanup_old_update_artifacts(&data_dir.join("updates"));

    let single_instance = match acquire_instance_with_retry(wait_pid.is_some()) {
        Ok(guard) => {
            if wait_pid.is_some() {
                append_update_log(&data_dir, "Перезапуск после обновления успешно захвачен");
            }
            guard
        }
        Err(PlatformError::AlreadyRunning) => {
            if wait_pid.is_some() {
                append_update_log(&data_dir, "Не удалось захватить single-instance после обновления");
            }
            std::process::exit(0);
        }
        Err(err) => {
            let msg = format!("AsrQ instance guard error: {err}");
            let _ = append_crash_entry(&crash_log, &msg);
            show_fatal_error_dialog("AsrQ — Ошибка запуска", &msg);
            std::process::exit(1);
        }
    };
    register_single_instance_guard(single_instance);

    let start_minimized = enqueue_cli_file_args();
    if let Err(err) = voicenote_app::run_app(None, start_minimized) {
        let msg = format!("Не удалось открыть окно AsrQ: {err}");
        let _ = append_crash_entry(&crash_log, &msg);
        show_fatal_error_dialog("AsrQ — Ошибка запуска", &msg);
        std::process::exit(1);
    }
}
