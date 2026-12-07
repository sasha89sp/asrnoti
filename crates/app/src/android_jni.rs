#[cfg(target_os = "android")]
mod jni_exports {
    use jni::objects::{GlobalRef, JClass, JShortArray, JString, JValue};
    use jni::sys::jboolean;
    use jni::{JNIEnv, JavaVM};
    use std::sync::OnceLock;
    use voicenote_infra::{
        push_global_external_pcm, register_external_capture_hooks, register_external_playback_hooks,
    };
    use voicenote_platform::android::{
        dispatch_android_action, is_native_recording_active, register_android_alarm_hooks,
        register_android_haptic_hook, register_android_notify_hook, AndroidIntentAction,
    };
    use voicenote_platform::{
        register_external_secret_hooks, AndroidPermissionState, ExternalSecretHooks,
    };

    static ANDROID_VM: OnceLock<JavaVM> = OnceLock::new();
    static NATIVE_BRIDGE_CLASS: OnceLock<GlobalRef> = OnceLock::new();

    fn with_bridge_class<R>(f: impl FnOnce(&mut JNIEnv<'_>, JClass<'_>) -> R) -> Option<R> {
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
            let Ok(j_title) = env.new_string(title) else {
                return;
            };
            let Ok(j_body) = env.new_string(body) else {
                return;
            };
            let Ok(j_id) = env.new_string(note_id) else {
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
            let Ok(j_id) = env.new_string(note_id) else {
                return;
            };
            let Ok(j_title) = env.new_string(title) else {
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
            let _ = env.call_static_method(
                cls,
                "cancelAndroidTaskAlarm",
                "(Ljava/lang/String;)V",
                &[JValue::Object(&j_id)],
            );
        });
    }

    #[no_mangle]
    pub extern "system" fn Java_app_voicenote_NativeBridge_nativeInitHost(
        env: JNIEnv,
        class: JClass,
    ) {
        if let Ok(vm) = env.get_java_vm() {
            let _ = ANDROID_VM.set(vm);
        }
        if let Ok(global) = env.new_global_ref(class) {
            let _ = NATIVE_BRIDGE_CLASS.set(global);
        }
        register_external_secret_hooks(ExternalSecretHooks {
            put: jni_put_secret,
            get: jni_get_secret,
        });
        register_external_capture_hooks(jni_start_capture, jni_stop_capture);
        register_external_playback_hooks(jni_start_playback, jni_stop_playback);
        register_android_haptic_hook(jni_haptic);
        register_android_notify_hook(jni_show_notification);
        register_android_alarm_hooks(jni_schedule_alarm, jni_cancel_alarm);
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
            "complete_task" => Some(AndroidIntentAction::CompleteTask(payload_str)),
            "snooze_task" => Some(AndroidIntentAction::SnoozeTask(payload_str, 15)),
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
    pub extern "system" fn Java_app_voicenote_NativeBridge_nativeIsRecording(
        _env: JNIEnv,
        _class: JClass,
    ) -> jboolean {
        u8::from(is_native_recording_active())
    }
}
