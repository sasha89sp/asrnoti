#[cfg(target_os = "android")]
mod jni_exports {
    use jni::objects::{JClass, JString};
    use jni::sys::jboolean;
    use jni::JNIEnv;
    use voicenote_platform::android::{
        dispatch_android_action, is_native_recording_active, AndroidIntentAction,
    };
    use voicenote_platform::AndroidPermissionState;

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
