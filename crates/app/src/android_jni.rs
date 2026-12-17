#[cfg(target_os = "android")]
mod jni_exports {
    use jni::objects::{GlobalRef, JClass, JShortArray, JString, JValue};
    use jni::sys::jboolean;
    use jni::{JNIEnv, JavaVM};
    use std::sync::OnceLock;
    use voicenote_infra::{
        push_global_external_pcm, register_external_capture_hooks, register_external_os_stt_hook,
        register_external_playback_hooks,
    };
    use voicenote_platform::android::{
        dispatch_android_action, is_native_recording_active, register_android_alarm_hooks,
        register_android_biometric_hook, register_android_haptic_hook,
        register_android_install_apk_hook, register_android_notify_hook,
        register_android_pocket_guard_hook, register_android_saf_hooks,
        register_android_share_hook, register_android_widget_notify_hook,
        update_android_system_appearance, AndroidIntentAction,
    };
    use voicenote_platform::{
        register_external_secret_hooks, AndroidPermissionState, ExternalSecretHooks,
    };

    static ANDROID_VM: OnceLock<JavaVM> = OnceLock::new();
    static NATIVE_BRIDGE_CLASS: OnceLock<GlobalRef> = OnceLock::new();

    pub(crate) fn with_bridge_class<R>(f: impl FnOnce(&mut JNIEnv<'_>, JClass<'_>) -> R) -> Option<R> {
        let vm = ANDROID_VM.get()?;
        let cls_ref = NATIVE_BRIDGE_CLASS.get()?;
        let mut env = vm.attach_current_thread().ok()?;
        let local_obj = env.new_local_ref(cls_ref.as_obj()).ok()?;
        let cls = JClass::from(local_obj);
        Some(f(&mut env, cls))
    }

    fn jni_put_secret(alias: &str, value: &str) -> Result<(), String> {
        with_bridge_class(|env, cls| {
            let j_alias = env.new_string(alias).map_err(|e| e.to_string())?;
            let j_val = env.new_string(value).map_err(|e| e.to_string())?;
            let res = env
                .call_static_method(
                    cls,
                    "putVaultSecret",
                    "(Ljava/lang/String;Ljava/lang/String;)Z",
                    &[JValue::Object(&j_alias), JValue::Object(&j_val)],
                )
                .map_err(|e| e.to_string())?;
            if res.z().unwrap_or(false) {
                Ok(())
            } else {
                Err("AndroidKeystoreVault putVaultSecret failed".into())
            }
        })
        .unwrap_or_else(|| Err("Android JNI host not initialized".into()))
    }

    fn jni_get_secret(alias: &str) -> String {
        with_bridge_class(|env, cls| {
            let Ok(j_alias) = env.new_string(alias) else {
                return String::new();
            };
            let Ok(val) = env.call_static_method(
                cls,
                "getVaultSecret",
                "(Ljava/lang/String;)Ljava/lang/String;",
                &[JValue::Object(&j_alias)],
            ) else {
                return String::new();
            };
            let Ok(obj) = val.l() else {
                return String::new();
            };
            if obj.is_null() {
                return String::new();
            }
            let jstr = JString::from(obj);
            env.get_string(&jstr).map(Into::into).unwrap_or_default()
        })
        .unwrap_or_default()
    }

    fn jni_start_capture() -> Result<(), String> {
        with_bridge_class(|env, cls| {
            let ok = env
                .call_static_method(cls, "startAndroidAudioCapture", "()Z", &[])
                .map_err(|e| e.to_string())?
                .z()
                .map_err(|e| e.to_string())?;
            if ok {
                Ok(())
            } else {
                Err("Нет разрешения на запись с микрофона Android".into())
            }
        })
        .unwrap_or_else(|| Err("Android JNI host not initialized".into()))
    }

    fn jni_stop_capture() {
        let _ = with_bridge_class(|env, cls| {
            let _ = env.call_static_method(cls, "stopAndroidAudioCapture", "()V", &[]);
        });
    }

    fn jni_start_playback(pcm_bytes: &[u8], sample_rate: u32) -> Result<(), String> {
        with_bridge_class(|env, cls| {
            let jbytes = env
                .byte_array_from_slice(pcm_bytes)
                .map_err(|e| e.to_string())?;
            let ok = env
                .call_static_method(
                    cls,
                    "startAndroidAudioPlayback",
                    "([BI)Z",
                    &[JValue::Object(&jbytes), JValue::Int(sample_rate as i32)],
                )
                .map_err(|e| e.to_string())?
                .z()
                .map_err(|e| e.to_string())?;
            if ok {
                Ok(())
            } else {
                Err("Android AudioTrack error".into())
            }
        })
        .unwrap_or_else(|| Err("Android JNI host not initialized".into()))
    }

    fn jni_stop_playback() {
        let _ = with_bridge_class(|env, cls| {
            let _ = env.call_static_method(cls, "stopAndroidAudioPlayback", "()V", &[]);
        });
    }

    fn jni_haptic(double_pulse: bool) {
        let _ = with_bridge_class(|env, cls| {
            let _ = env.call_static_method(
                cls,
                "triggerAndroidHaptic",
                "(Z)V",
                &[JValue::Bool(u8::from(double_pulse))],
            );
        });
    }

    fn jni_show_notification(title: &str, body: &str, note_id: &str, is_todo: bool) {
        let _ = with_bridge_class(|env, cls| {
            let (Ok(j_title), Ok(j_body), Ok(j_id)) = (
                env.new_string(title),
                env.new_string(body),
                env.new_string(note_id),
            ) else {
                return;
            };
            let _ = env.call_static_method(
                cls,
                "showAndroidNotification",
                "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Z)V",
                &[
                    JValue::Object(&j_title),
                    JValue::Object(&j_body),
                    JValue::Object(&j_id),
                    JValue::Bool(u8::from(is_todo)),
                ],
            );
        });
    }

    fn jni_schedule_alarm(note_id: &str, title: &str, due_ms: i64) {
        let _ = with_bridge_class(|env, cls| {
            let (Ok(j_id), Ok(j_title)) = (env.new_string(note_id), env.new_string(title)) else {
                return;
            };
            let _ = env.call_static_method(
                cls,
                "scheduleAndroidTaskAlarm",
                "(Ljava/lang/String;Ljava/lang/String;J)V",
                &[
                    JValue::Object(&j_id),
                    JValue::Object(&j_title),
                    JValue::Long(due_ms),
                ],
            );
        });
    }

    fn jni_cancel_alarm(note_id: &str) {
        let _ = with_bridge_class(|env, cls| {
            let Ok(j_id) = env.new_string(note_id) else {
                return;
            };
            let _ = env.call_static_method(cls, "cancelAndroidTaskAlarm", "(Ljava/lang/String;)V", &[JValue::Object(&j_id)]);
        });
    }

    fn jni_notify_tasks_widget_updated() {
        let _ = with_bridge_class(|env, cls| {
            let _ = env.call_static_method(cls, "notifyTasksWidgetUpdated", "()V", &[]);
        });
    }

    fn jni_install_apk(apk_path: &str) -> Result<String, String> {
        with_bridge_class(|env, cls| {
            let j_path = env.new_string(apk_path).map_err(|e| e.to_string())?;
            let val = env
                .call_static_method(
                    cls,
                    "installApkUpdate",
                    "(Ljava/lang/String;)Ljava/lang/String;",
                    &[JValue::Object(&j_path)],
                )
                .map_err(|e| e.to_string())?;
            let obj = val.l().map_err(|e| e.to_string())?;
            if obj.is_null() {
                return Err("Пустой ответ от installApkUpdate".into());
            }
            let jstr = JString::from(obj);
            let res: String = env.get_string(&jstr).map_err(|e| e.to_string())?.into();
            Ok(res)
        })
        .unwrap_or_else(|| Err("Android JNI host not initialized".into()))
    }

    fn jni_prompt_biometric(title: &str, subtitle: &str) -> bool {
        with_bridge_class(|env, cls| {
            let (Ok(j_t), Ok(j_s)) = (env.new_string(title), env.new_string(subtitle)) else {
                return false;
            };
            env.call_static_method(
                cls,
                "promptAndroidBiometric",
                "(Ljava/lang/String;Ljava/lang/String;)Z",
                &[JValue::Object(&j_t), JValue::Object(&j_s)],
            )
            .ok()
            .and_then(|v| v.z().ok())
            .unwrap_or(false)
        })
        .unwrap_or(false)
    }

    fn jni_share_text(title: &str, text: &str) -> Result<(), String> {
        let ok = with_bridge_class(|env, cls| {
            let (Ok(j_t), Ok(j_body)) = (env.new_string(title), env.new_string(text)) else {
                return false;
            };
            env.call_static_method(
                cls,
                "shareAndroidText",
                "(Ljava/lang/String;Ljava/lang/String;)Z",
                &[JValue::Object(&j_t), JValue::Object(&j_body)],
            )
            .ok()
            .and_then(|v| v.z().ok())
            .unwrap_or(false)
        })
        .unwrap_or(false);
        if ok {
            Ok(())
        } else {
            Err("Не удалось открыть Android Share".into())
        }
    }

    fn jni_set_pocket_guard(active: bool) {
        let _ = with_bridge_class(|env, cls| {
            let _ = env.call_static_method(
                cls,
                "setAndroidPocketGuard",
                "(Z)V",
                &[JValue::Bool(u8::from(active))],
            );
        });
    }

    fn jni_saf_open(kind: &str, mime: &str) -> bool {
        with_bridge_class(|env, cls| {
            let (Ok(j_k), Ok(j_m)) = (env.new_string(kind), env.new_string(mime)) else {
                return false;
            };
            env.call_static_method(
                cls,
                "launchAndroidSafOpen",
                "(Ljava/lang/String;Ljava/lang/String;)Z",
                &[JValue::Object(&j_k), JValue::Object(&j_m)],
            )
            .ok()
            .and_then(|v| v.z().ok())
            .unwrap_or(false)
        })
        .unwrap_or(false)
    }

    fn jni_saf_save(src_path: &str, suggested_name: &str, mime: &str) -> bool {
        with_bridge_class(|env, cls| {
            let (Ok(j_p), Ok(j_n), Ok(j_m)) = (
                env.new_string(src_path),
                env.new_string(suggested_name),
                env.new_string(mime),
            ) else {
                return false;
            };
            env.call_static_method(
                cls,
                "launchAndroidSafSave",
                "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)Z",
                &[JValue::Object(&j_p), JValue::Object(&j_n), JValue::Object(&j_m)],
            )
            .ok()
            .and_then(|v| v.z().ok())
            .unwrap_or(false)
        })
        .unwrap_or(false)
    }

    fn jni_run_os_stt(wav_bytes: &[u8], lang_hint: &str) -> Result<String, String> {
        with_bridge_class(|env, cls| {
            let jbytes = env
                .byte_array_from_slice(wav_bytes)
                .map_err(|e| e.to_string())?;
            let jlang = env.new_string(lang_hint).map_err(|e| e.to_string())?;
            let val = env
                .call_static_method(
                    cls,
                    "runAndroidOsStt",
                    "([BLjava/lang/String;)Ljava/lang/String;",
                    &[JValue::Object(&jbytes), JValue::Object(&jlang)],
                )
                .map_err(|e| e.to_string())?;
            let obj = val.l().map_err(|e| e.to_string())?;
            if obj.is_null() {
                return Err("Пустой ответ Android SpeechRecognizer".into());
            }
            let jstr = JString::from(obj);
            let res: String = env.get_string(&jstr).map_err(|e| e.to_string())?.into();
            if let Some(err) = res.strip_prefix("ERR:") {
                Err(err.to_string())
            } else if res.trim().is_empty() {
                Err("Android SpeechRecognizer не распознал речь".into())
            } else {
                Ok(res)
            }
        })
        .unwrap_or_else(|| Err("Android JNI host not initialized".into()))
    }

    #[no_mangle]
    pub extern "system" fn Java_app_voicenote_NativeBridge_nativeInitHost(
        env: JNIEnv,
        class: JClass,
        use_software: jboolean,
    ) {
        if let Ok(vm) = env.get_java_vm() {
            let _ = ANDROID_VM.set(vm);
        }
        if let Ok(global) = env.new_global_ref(class) {
            let _ = NATIVE_BRIDGE_CLASS.set(global);
        }
        crate::android_boot::init_android_boot_env(use_software != 0);
        register_external_secret_hooks(ExternalSecretHooks {
            put: jni_put_secret,
            get: jni_get_secret,
        });
        register_external_capture_hooks(jni_start_capture, jni_stop_capture);
        register_external_playback_hooks(jni_start_playback, jni_stop_playback);
        register_external_os_stt_hook(jni_run_os_stt);
        register_android_haptic_hook(jni_haptic);
        register_android_notify_hook(jni_show_notification);
        register_android_alarm_hooks(jni_schedule_alarm, jni_cancel_alarm);
        register_android_biometric_hook(jni_prompt_biometric);
        register_android_share_hook(jni_share_text);
        register_android_pocket_guard_hook(jni_set_pocket_guard);
        register_android_saf_hooks(jni_saf_open, jni_saf_save);
        register_android_widget_notify_hook(jni_notify_tasks_widget_updated);
        register_android_install_apk_hook(jni_install_apk);
    }

    #[no_mangle]
    pub extern "system" fn Java_app_voicenote_NativeBridge_nativeFeedAudioPcm(
        env: JNIEnv,
        _class: JClass,
        samples: JShortArray,
    ) {
        let Ok(len) = env.get_array_length(&samples) else {
            return;
        };
        if len <= 0 {
            return;
        }
        let mut buf = vec![0_i16; len as usize];
        if env.get_short_array_region(&samples, 0, &mut buf).is_ok() {
            push_global_external_pcm(&buf);
        }
    }

    #[no_mangle]
    pub extern "system" fn Java_app_voicenote_NativeBridge_nativePushAction(
        mut env: JNIEnv,
        _class: JClass,
        action: JString,
        payload: JString,
    ) {
        let Ok(action_jstr) = env.get_string(&action) else {
            return;
        };
        let action_str: String = action_jstr.into();
        let payload_str: String = env
            .get_string(&payload)
            .map(Into::into)
            .unwrap_or_default();

        let mapped = match action_str.as_str() {
            "toggle" => Some(AndroidIntentAction::ToggleRecording),
            "record" | "start" => Some(AndroidIntentAction::StartRecording),
            "stop" => Some(AndroidIntentAction::StopRecording),
            "cancel" => Some(AndroidIntentAction::CancelRecording),
            "share_text" => Some(AndroidIntentAction::ShareInText(payload_str)),
            "share_audio" => Some(AndroidIntentAction::ShareInAudioPath(payload_str)),
            "proximity" => Some(AndroidIntentAction::ProximityNear(payload_str == "near")),
            "biometric_unlock" => Some(AndroidIntentAction::BiometricUnlockApproved),
            "saf_import_jex" => Some(AndroidIntentAction::SafImportJex(payload_str)),
            "saf_import_md" => Some(AndroidIntentAction::SafImportMd(payload_str)),
            "saf_attach_file" => Some(AndroidIntentAction::SafAttachFile(payload_str)),
            "saf_export_done" => Some(AndroidIntentAction::SafExportResult(payload_str)),
            "complete_task" => Some(AndroidIntentAction::CompleteTask(payload_str)),
            "snooze_task" => Some(AndroidIntentAction::SnoozeTask(payload_str, 15)),
            "voice_task" => Some(AndroidIntentAction::StartVoiceTask),
            "open_note" => Some(AndroidIntentAction::OpenNote(payload_str)),
            "trigger_sync" => Some(AndroidIntentAction::TriggerSync),
            "create_quick_task" => {
                let (t, p) = payload_str.split_once('\n').unwrap_or((payload_str.as_str(), "today"));
                Some(AndroidIntentAction::CreateQuickTask(t.trim().into(), p.trim().into()))
            }
            _ => None,
        };
        if let Some(ev) = mapped {
            dispatch_android_action(ev);
        }
    }

    #[no_mangle]
    pub extern "system" fn Java_app_voicenote_NativeBridge_nativeUpdatePermissions(
        _env: JNIEnv,
        _class: JClass,
        mic: jboolean,
        notifications: jboolean,
        battery_unrestricted: jboolean,
    ) {
        dispatch_android_action(AndroidIntentAction::PermissionsUpdated(
            AndroidPermissionState {
                record_audio_granted: mic != 0,
                notifications_granted: notifications != 0,
                battery_unrestricted: battery_unrestricted != 0,
            },
        ));
    }

    #[no_mangle]
    pub extern "system" fn Java_app_voicenote_NativeBridge_nativeUpdateSystemAppearance(
        mut env: JNIEnv,
        _class: JClass,
        is_dark: jboolean,
        accent_hex: JString,
    ) {
        let hex: String = env
            .get_string(&accent_hex)
            .map(Into::into)
            .unwrap_or_else(|_| "#2563eb".into());
        update_android_system_appearance(is_dark != 0, hex);
    }

    #[no_mangle]
    pub extern "system" fn Java_app_voicenote_NativeBridge_nativeIsRecording(
        _env: JNIEnv,
        _class: JClass,
    ) -> jboolean {
        u8::from(is_native_recording_active())
    }

    #[link(name = "log")]
    extern "C" {
        fn __android_log_write(prio: i32, tag: *const u8, text: *const u8) -> i32;
    }

    pub(crate) fn log_android_prio(prio: i32, msg: &str) {
        if let (Ok(tag), Ok(text)) = (std::ffi::CString::new("AsrQ"), std::ffi::CString::new(msg)) {
            unsafe { __android_log_write(prio, tag.as_ptr() as *const u8, text.as_ptr() as *const u8); }
        }
    }
}

#[cfg(target_os = "android")]
pub(crate) use jni_exports::{log_android_prio, with_bridge_class};

