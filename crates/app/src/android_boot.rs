#[cfg(target_os = "android")]
mod android_boot_impl {
    use crate::android_jni::{log_android_prio, with_bridge_class};
    use jni::objects::JValue;
    use std::sync::Once;

    static ENV_INIT: Once = Once::new();

    /// Called from `NativeBridge.nativeInitHost(useSoftware)` BEFORE `ANativeActivity_onCreate`
    /// spawns `android_main` and BEFORE `slint::android::init`.
    /// Setting `RUST_MIN_STACK=8388608` ensures `android_main` itself runs on an 8 MiB stack,
    /// protecting `MainWindow::new()`, `apply_initial_ui_state()`, and `bind_callbacks()` from
    /// 1-2 MiB Bionic/Rust default thread stack overflows.
    pub fn init_boot_env(use_software: bool) {
        ENV_INIT.call_once(|| {
            std::env::set_var("RUST_MIN_STACK", "8388608");
            log_android_prio(4, "boot: RUST_MIN_STACK=8388608 configured before android_main");
        });
        if use_software {
            std::env::set_var("SLINT_BACKEND", "android-activity-software");
            log_android_prio(4, "boot: SLINT_BACKEND=android-activity-software pre-selected");
        } else {
            std::env::remove_var("SLINT_BACKEND");
        }
    }

    pub fn record_boot_stage(stage: &str) {
        log_android_prio(4, stage);
        let _ = with_bridge_class(|env, cls| {
            if let Ok(j_stage) = env.new_string(stage) {
                let _ = env.call_static_method(
                    cls,
                    "recordBootStage",
                    "(Ljava/lang/String;)V",
                    &[JValue::Object(&j_stage)],
                );
            }
        });
    }

    pub fn mark_boot_succeeded() {
        log_android_prio(4, "boot: marking Android startup succeeded");
        let _ = with_bridge_class(|env, cls| {
            let _ = env.call_static_method(cls, "markBootSucceeded", "()V", &[]);
        });
    }

    pub fn report_startup_error(msg: &str) {
        log_android_prio(6, msg);
        let _ = with_bridge_class(|env, cls| {
            if let Ok(j_msg) = env.new_string(msg) {
                let _ = env.call_static_method(
                    cls,
                    "reportStartupError",
                    "(Ljava/lang/String;)V",
                    &[JValue::Object(&j_msg)],
                );
            }
        });
    }
}

#[cfg(target_os = "android")]
pub fn init_android_boot_env(use_software: bool) {
    android_boot_impl::init_boot_env(use_software);
}

#[cfg(target_os = "android")]
pub fn record_android_boot_stage(stage: &str) {
    android_boot_impl::record_boot_stage(stage);
}

#[cfg(target_os = "android")]
pub fn mark_android_boot_succeeded() {
    android_boot_impl::mark_boot_succeeded();
}

#[cfg(target_os = "android")]
pub fn report_android_startup_error(msg: &str) {
    android_boot_impl::report_startup_error(msg);
}

#[cfg(target_os = "android")]
pub fn log_android_diagnostic(msg: &str) {
    crate::android_jni::log_android_prio(6, msg);
}
