package app.voicenote

import android.content.Context

/**
 * JNI bridge connecting Kotlin Android components (MainActivity, ForegroundService,
 * QuickRecordTileService, AppWidget, Keystore, AudioRecord/AudioTrack) to the Rust `voicenote_app` cdylib.
 */
object NativeBridge {

    @Volatile
    private var loaded: Boolean = false

    @Volatile
    private var appContext: Context? = null

    private fun ensureLoaded(): Boolean {
        if (loaded) return true
        return try {
            System.loadLibrary("voicenote_app")
            loaded = true
            true
        } catch (_: UnsatisfiedLinkError) {
            false
        }
    }

    fun initHost(context: Context) {
        appContext = context.applicationContext
        if (ensureLoaded()) {
            try {
                nativeInitHost()
            } catch (_: UnsatisfiedLinkError) {
                // Native host init skipped if symbol unavailable.
            }
        }
    }

    fun pushAction(action: String, payload: String = "") {
        if (ensureLoaded()) {
            try {
                nativePushAction(action, payload)
            } catch (_: UnsatisfiedLinkError) {
                // Native entrypoint not yet attached.
            }
        }
    }

    fun updatePermissions(mic: Boolean, notifications: Boolean, batteryUnrestricted: Boolean) {
        if (ensureLoaded()) {
            try {
                nativeUpdatePermissions(mic, notifications, batteryUnrestricted)
            } catch (_: UnsatisfiedLinkError) {
                // Native entrypoint not yet attached.
            }
        }
    }

    fun isRecording(): Boolean {
        if (!ensureLoaded()) return false
        return try {
            nativeIsRecording()
        } catch (_: UnsatisfiedLinkError) {
            false
        }
    }

    fun feedAudioPcm(samples: ShortArray) {
        if (samples.isEmpty() || !ensureLoaded()) return
        try {
            nativeFeedAudioPcm(samples)
        } catch (_: UnsatisfiedLinkError) {
            // Native entrypoint not yet attached.
        }
    }

    @JvmStatic
    fun putVaultSecret(alias: String, value: String): Boolean {
        val ctx = appContext ?: return false
        return try {
            if (value.isEmpty()) {
                AndroidKeystoreVault.deleteSecret(ctx, alias)
            } else {
                AndroidKeystoreVault.putSecret(ctx, alias, value)
            }
            true
        } catch (_: Exception) {
            false
        }
    }

    @JvmStatic
    fun getVaultSecret(alias: String): String {
        val ctx = appContext ?: return ""
        return try {
            AndroidKeystoreVault.getSecret(ctx, alias) ?: ""
        } catch (_: Exception) {
            ""
        }
    }

    @JvmStatic
    fun triggerAndroidHaptic(doublePulse: Boolean) {
        val ctx = appContext ?: return
        try {
            PermissionOnboardingHelper.triggerHapticPulse(ctx, doublePulse)
        } catch (_: Exception) {
        }
    }

    @JvmStatic
    fun startAndroidAudioCapture(): Boolean {
        val ctx = appContext ?: return false
        return AndroidAudioCapture.startCapture(ctx)
    }

    @JvmStatic
    fun stopAndroidAudioCapture() {
        AndroidAudioCapture.stopCapture()
    }

    @JvmStatic
    fun startAndroidAudioPlayback(pcmBytes: ByteArray, sampleRate: Int): Boolean {
        return AndroidAudioCapture.startPlayback(pcmBytes, sampleRate)
    }

    @JvmStatic
    fun stopAndroidAudioPlayback() {
        AndroidAudioCapture.stopPlayback()
    }

    @JvmStatic
    fun showAndroidNotification(title: String, body: String, noteId: String, isTodo: Boolean) {
        val ctx = appContext ?: return
        try {
            TaskReminderScheduler.showOsNotification(ctx, title, body, noteId, isTodo)
        } catch (_: Exception) {
        }
    }

    @JvmStatic
    fun scheduleAndroidTaskAlarm(noteId: String, title: String, dueMs: Long) {
        val ctx = appContext ?: return
        try {
            TaskReminderScheduler.scheduleAlarm(ctx, noteId, title, dueMs)
        } catch (_: Exception) {
        }
    }

    @JvmStatic
    fun cancelAndroidTaskAlarm(noteId: String) {
        val ctx = appContext ?: return
        try {
            TaskReminderScheduler.cancelAlarm(ctx, noteId)
        } catch (_: Exception) {
        }
    }

    @JvmStatic
    private external fun nativeInitHost()

    @JvmStatic
    private external fun nativeFeedAudioPcm(samples: ShortArray)

    @JvmStatic
    private external fun nativePushAction(action: String, payload: String)

    @JvmStatic
    private external fun nativeUpdatePermissions(
        mic: Boolean,
        notifications: Boolean,
        batteryUnrestricted: Boolean
    )

    @JvmStatic
    private external fun nativeIsRecording(): Boolean
}
