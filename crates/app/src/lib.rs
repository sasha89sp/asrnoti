pub mod action_history_controller;
pub mod ai_agent_controller;
pub mod ai_assistant_controller;
pub mod ai_local_bridge;
pub mod ai_panel_controller;
pub mod ai_panel_presenter;
pub mod ai_panel_state;
pub mod ai_panel_worker;
pub mod ai_preview_history;
pub mod ai_studio_apply;
pub mod ai_studio_context;
pub mod ai_studio_voice;
pub mod android_boot;
pub mod android_jni;
pub mod appearance_controller;
pub mod audio_controller;
pub mod audio_policy_pump;
pub mod boot_guard;
pub mod bottleneck_monitor;
pub mod coding_context;
pub mod coding_controller;
pub mod coding_ops_worker;
pub mod coding_presenter;
pub mod coding_state;
pub mod coding_worker;
pub mod controller;
pub mod dictation_controller;
pub mod display_prefs_controller;
pub mod drop_router;
pub mod editor_controller;
pub mod engine_popover_controller;
pub mod fast_refresh;
pub mod global_search_controller;
pub mod history_sync;
pub mod joplin_controller;
pub mod local_llm_controller;
pub mod modal_controller;
pub mod model_download_workers;
pub mod note_actions;
pub mod note_ai_actions;
pub mod note_export_paste;
pub mod platform_controller;
pub mod prefs_controller;
pub mod presenter;
pub mod presenter_editor;
pub mod presenter_extra;
pub mod presenter_lists;
pub mod settings_controller;
pub mod state;
pub mod stt_queue_worker;
pub mod sync_workers;
pub mod table_controller;
pub mod table_edit_controller;
pub mod table_eval_cache;
pub mod table_format_controller;
pub mod table_io_controller;
pub mod table_presenter;
pub mod table_presenter_overflow;
pub mod table_resize_controller;
pub mod table_sheet_controller;
pub mod table_state;
pub mod table_voice_controller;
pub mod table_window_controller;
pub mod table_workbook_ops;
pub mod todo_controller;
pub mod todo_scheduler;
pub mod update_controller;
pub mod update_worker;
pub mod vault_controller;
pub mod widget_controller;
pub mod workers;

use slint::{CloseRequestResponse, ComponentHandle};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use voicenote_infra::{AudioCaptureController, StreamingRecorder};
use voicenote_platform::{
    create_platform_adapter, focus_existing_voicenote_window, install_windows_drop_target,
    start_windows_tray,
};
use voicenote_ui::MainWindow;

static EVENT_LOOP_EXITED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(crate) fn is_event_loop_exited() -> bool {
    EVENT_LOOP_EXITED.load(std::sync::atomic::Ordering::SeqCst)
}

#[cfg(target_os = "android")]
fn boot_stage(msg: &str) {
    android_boot::record_android_boot_stage(msg);
}

#[cfg(not(target_os = "android"))]
fn boot_stage(_msg: &str) {}

#[inline(never)]
fn bootstrap_shared_state(override_data_dir: Option<PathBuf>) -> Arc<Mutex<state::AppState>> {
    let dir_fallback = override_data_dir.clone();
    let spawned = std::thread::Builder::new()
        .name("asrq-boot".into())
        .stack_size(8 * 1024 * 1024)
        .spawn(move || {
            let platform = create_platform_adapter(override_data_dir);
            Arc::new(Mutex::new(state::AppState::bootstrap(platform)))
        });
    match spawned {
        Ok(handle) => match handle.join() {
            Ok(shared) => shared,
            Err(payload) => std::panic::resume_unwind(payload),
        },
        Err(_) => {
            let platform = create_platform_adapter(dir_fallback);
            Arc::new(Mutex::new(state::AppState::bootstrap(platform)))
        }
    }
}

#[inline(never)]
fn build_main_window() -> Result<MainWindow, slint::PlatformError> {
    match MainWindow::new() {
        Ok(win) => Ok(win),
        Err(err) => {
            #[cfg(target_os = "android")]
            {
                android_boot::record_android_boot_stage(&format!(
                    "MainWindow::new failed on primary renderer: {err}; retrying software fallback"
                ));
                std::env::set_var("SLINT_BACKEND", "android-activity-software");
                MainWindow::new()
            }
            #[cfg(not(target_os = "android"))]
            Err(err)
        }
    }
}

#[inline(never)]
fn apply_initial_ui_state(
    app_state: &Arc<Mutex<state::AppState>>,
    window: &MainWindow,
    is_desktop: bool,
    start_minimized: bool,
) {
    if let Ok(mut s) = app_state.lock() {
        s.window_hidden = is_desktop && start_minimized;
        appearance_controller::apply_theme_and_accent_to_ui(&s, window);
        if is_desktop {
            appearance_controller::restore_window_geometry(window, &s.config);
        }
        window.set_gemini_api_key(s.gemini_api_key.clone().into());
        window.set_llm_api_key(s.local_llm_api_key.clone().into());
        window.set_webdav_password(s.webdav_password.clone().into());
        presenter::project_to_ui(&s, window);
        window.set_is_locked(s.vault_manager.is_initialized() && !s.vault_manager.is_unlocked());
    }
}

#[inline(never)]
fn install_desktop_close_handler(
    window: &MainWindow,
    app_state: &Arc<Mutex<state::AppState>>,
    widget_handle: &widget_controller::TasksWidgetHandle,
) {
    let st_close = app_state.clone();
    let weak_close = window.as_weak();
    let wh_close = widget_handle.clone();
    window.window().on_close_requested(move || {
        if let Some(w) = weak_close.upgrade() {
            w.invoke_capture_editor_view();
        }
        let minimize = if let (Ok(mut s), Some(w)) = (st_close.lock(), weak_close.upgrade()) {
            s.persist_editor_memory();
            let min_tray = s.config.windows.minimize_to_tray_on_close;
            if min_tray {
                s.window_hidden = true;
            } else {
                widget_controller::capture_widget_geometry(&mut s);
            }
            appearance_controller::capture_and_save_window_geometry(&w, &mut s);
            min_tray
        } else {
            false
        };
        if minimize {
            if let Some(w) = weak_close.upgrade() {
                let _ = w.hide();
            }
            CloseRequestResponse::KeepWindowShown
        } else {
            *wh_close.borrow_mut() = None;
            crate::table_window_controller::close_detached_table_window();
            voicenote_infra::shutdown_local_llm_server();
            let _ = slint::quit_event_loop();
            CloseRequestResponse::HideWindow
        }
    });
}

pub fn run_app(
    override_data_dir: Option<PathBuf>,
    start_minimized: bool,
) -> Result<(), slint::PlatformError> {
    let is_desktop = !cfg!(any(target_os = "android", target_os = "ios"));
    if is_desktop {
        let _ = start_windows_tray();
    }

    boot_stage("boot: bootstrap_shared_state start (8MB thread)");
    let app_state = bootstrap_shared_state(override_data_dir);
    if let Ok(s) = app_state.lock() {
        voicenote_platform::cleanup_old_update_artifacts(&s.platform.paths().data_root.join("updates"));
    }
    boot_stage("boot: AppState initialized; MainWindow::new start");

    let window = build_main_window()?;
    boot_stage("boot: MainWindow constructed; apply_initial_ui_state start");
    apply_initial_ui_state(&app_state, &window, is_desktop, start_minimized);
    boot_stage("boot: initial UI state applied; binding callbacks");

    let capture = Rc::new(RefCell::new(AudioCaptureController::new()));
    let recorder: Rc<RefCell<Option<StreamingRecorder>>> = Rc::new(RefCell::new(None));
    let widget_handle: widget_controller::TasksWidgetHandle = Rc::new(RefCell::new(None));
    controller::bind_callbacks(
        &window,
        app_state.clone(),
        capture.clone(),
        recorder.clone(),
        widget_handle.clone(),
    );
    boot_stage("boot: callbacks bound; starting platform event pump");

    if is_desktop {
        install_desktop_close_handler(&window, &app_state, &widget_handle);
    }

    let _pump_timer = platform_controller::start_platform_event_pump(
        &window,
        app_state.clone(),
        capture,
        recorder,
        widget_handle.clone(),
    );
    if is_desktop {
        if !start_minimized {
            window.show()?;
            if let Ok(s) = app_state.lock() {
                appearance_controller::restore_window_geometry(&window, &s.config);
            }
            focus_existing_voicenote_window();
            install_windows_drop_target();
        }
        let open_widget = app_state
            .lock()
            .map(|s| s.config.windows.tasks_widget.open_on_startup || s.config.windows.tasks_widget.open)
            .unwrap_or(false);
        if open_widget {
            widget_controller::open_desktop_widget(&app_state, &window, &widget_handle);
        }
        let res = slint::run_event_loop_until_quit();
        voicenote_infra::shutdown_local_llm_server();
        EVENT_LOOP_EXITED.store(true, std::sync::atomic::Ordering::SeqCst);
        res
    } else {
        boot_stage("boot: entering Slint Android window.run()");
        window.run()
    }
}

#[cfg(target_os = "android")]
#[no_mangle]
pub fn android_main(app: slint::android::AndroidApp) {
    android_boot::record_android_boot_stage("boot: android_main entered");
    let data_dir = app
        .internal_data_path()
        .or_else(|| app.external_data_path())
        .map(|p| p.join("voicenote"));
    let crash_log = data_dir
        .as_ref()
        .map(|d| d.join("crash.log"))
        .unwrap_or_else(|| PathBuf::from("/data/user/0/app.asrq/files/voicenote/crash.log"));

    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        android_boot::record_android_boot_stage("boot: slint::android::init start");
        if let Err(err) = slint::android::init(app) {
            let err_txt = format!("{err}");
            if !err_txt.contains("AlreadySet") && !err_txt.to_lowercase().contains("already") {
                let msg = format!("Slint Android init failed: {err_txt}");
                let _ = voicenote_platform::append_crash_entry(&crash_log, &msg);
                android_boot::report_android_startup_error(&msg);
                std::thread::sleep(std::time::Duration::from_millis(300));
                return;
            }
            android_boot::log_android_diagnostic(&format!("Slint platform already initialized: {err_txt}"));
        } else {
            android_boot::record_android_boot_stage("boot: slint::android::init OK");
        }
        if let Err(err) = run_app(data_dir, false) {
            let msg = format!("AsrQ Android run_app failed: {err}");
            let _ = voicenote_platform::append_crash_entry(&crash_log, &msg);
            android_boot::report_android_startup_error(&msg);
            std::thread::sleep(std::time::Duration::from_millis(300));
        }
    }));

    if let Err(payload) = outcome {
        let panic_msg = if let Some(s) = payload.downcast_ref::<&str>() {
            (*s).to_string()
        } else if let Some(s) = payload.downcast_ref::<String>() {
            s.clone()
        } else {
            "Unknown Rust panic in android_main".to_string()
        };
        let full = format!("AsrQ Android panic: {panic_msg}");
        let _ = voicenote_platform::append_crash_entry(
            &PathBuf::from("/data/user/0/app.asrq/files/voicenote/crash.log"),
            &full,
        );
        android_boot::report_android_startup_error(&full);
        std::thread::sleep(std::time::Duration::from_millis(300));
    }
}

