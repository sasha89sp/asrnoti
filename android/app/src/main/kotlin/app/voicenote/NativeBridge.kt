package app.voicenote

import android.content.Context
import android.util.Log
import java.lang.ref.WeakReference

/**
 * JNI bridge connecting Kotlin Android components (MainActivity, ForegroundService,
 * QuickRecordTileService, AppWidget, Keystore, Biometrics, SAF, OS STT, Audio) to `voicenote_app`.
 */
object NativeBridge {

    @Volatile
    private var loaded: Boolean = false

    @Volatile
    private var hostInitialized: Boolean = false

    @Volatile
    private var appContext: Context? = null

    @Volatile
    private var activityRef: WeakReference<MainActivity>? = null

    @Volatile
    var lastLoadError: String? = null
        private set

    private fun ensureLoaded(): Boolean {
        if (loaded) return true
        try {
            System.loadLibrary("c++_shared")
        } catch (_: UnsatisfiedLinkError) {
            // Only needed when packaged with libc++_shared.so
        }
        return try {
            System.loadLibrary("voicenote_app")
            loaded = true
            lastLoadError = null
            appContext?.let { BootWatchdog.recordStage(it, "System.loadLibrary(voicenote_app) OK") }
            true
        } catch (err: Throwable) {
            val detail = "${err.javaClass.simpleName}: ${err.message}"
            lastLoadError = detail
            Log.e("AsrQ", "Failed to load libvoicenote_app.so: $detail", err)
            appContext?.let { BootWatchdog.markFailed(it, "loadLibrary failed: $detail") }
            false
        }
    }

    fun isHostInitialized(): Boolean = loaded && hostInitialized

    fun initHost(context: Context): Boolean {
        val ctx = context.applicationContext ?: context
        appContext = ctx
        if (ensureLoaded()) {
            return try {
                val useSoftware = BootWatchdog.isSoftwareModeEnabled(ctx)
                nativeInitHost(useSoftware)
                hostInitialized = true
                BootWatchdog.recordStage(ctx, "NativeBridge.initHost OK (software=$useSoftware)")
                true
            } catch (err: Throwable) {
                val detail = "nativeInitHost failed: ${err.javaClass.simpleName}: ${err.message}"
                lastLoadError = detail
                Log.e("AsrQ", detail, err)
                BootWatchdog.markFailed(ctx, detail)
                false
            }
        }
        return false
    }

    fun writeBootLog(context: Context, message: String) {
        BootWatchdog.appendBootLog(context, message)
    }

    @JvmStatic
    fun recordBootStage(stage: String) {
        appContext?.let { BootWatchdog.recordStage(it, stage) }
    }

    @JvmStatic
    fun markBootSucceeded() {
        appContext?.let { BootWatchdog.markRunning(it) }
        activityRef?.get()?.onNativeBootSucceeded()
    }

    @JvmStatic
    fun reportStartupError(message: String) {
        Log.e("AsrQ", "Startup error: $message")
        val ctx = activityRef?.get() ?: appContext
        if (ctx != null) {
            BootWatchdog.markFailed(ctx, message)
            try {
                StartupDiagnosticsActivity.launch(ctx, message)
            } catch (err: Throwable) {
                Log.e("AsrQ", "Failed to open StartupDiagnosticsActivity", err)
            }
        }
        activityRef?.get()?.let { act ->
            act.runOnUiThread {
                if (!act.isFinishing && !act.isDestroyed) {
                    act.finish()
                }
                android.os.Handler(android.os.Looper.getMainLooper()).postDelayed({
                    android.os.Process.killProcess(android.os.Process.myPid())
                }, 450L)
            }
        }
    }

    fun attachActivity(activity: MainActivity) {
        activityRef = WeakReference(activity)
    }

    fun detachActivity(activity: MainActivity) {
        if (activityRef?.get() === activity) {
            activityRef = null
        }
    }

    fun pushAction(action: String, payload: String = "") {
        if (ensureLoaded()) {
            try {
                nativePushAction(action, payload)
            } catch (_: UnsatisfiedLinkError) {
            }
        }
    }

    fun updatePermissions(mic: Boolean, notifications: Boolean, batteryUnrestricted: Boolean) {
        if (ensureLoaded()) {
            try {
                nativeUpdatePermissions(mic, notifications, batteryUnrestricted)
            } catch (_: UnsatisfiedLinkError) {
            }
        }
    }

    fun updateSystemAppearance(isDark: Boolean, accentHex: String) {
        if (ensureLoaded()) {
            try {
                nativeUpdateSystemAppearance(isDark, accentHex)
            } catch (_: UnsatisfiedLinkError) {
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
    fun promptAndroidBiometric(title: String, subtitle: String): Boolean {
        val act = activityRef?.get() ?: return false
        AndroidBiometricHelper.authenticate(
            activity = act,
            title = title,
            subtitle = subtitle,
            onSuccess = { pushAction("biometric_unlock", "") },
            onFailure = { err -> pushAction("saf_export_done", "Биометрия: $err") }
        )
        return true
    }

    @JvmStatic
    fun shareAndroidText(title: String, text: String): Boolean {
        val act = activityRef?.get() ?: return false
        act.shareTextOut(title, text)
        return true
    }

    @JvmStatic
    fun setAndroidPocketGuard(active: Boolean) {
        activityRef?.get()?.setPocketGuardActive(active)
    }

    @JvmStatic
    fun launchAndroidSafOpen(kind: String, mime: String): Boolean {
        val act = activityRef?.get() ?: return false
        act.launchSafOpen(kind, mime)
        return true
    }

    @JvmStatic
    fun launchAndroidSafSave(srcPath: String, suggestedName: String, mime: String): Boolean {
        val act = activityRef?.get() ?: return false
        act.launchSafSave(srcPath, suggestedName, mime)
        return true
    }

    @JvmStatic
    fun runAndroidOsStt(wavBytes: ByteArray, langHint: String): String {
        val ctx = appContext ?: return "ERR:Android context не инициализирован"
        return AndroidOsStt.transcribeWav(ctx, wavBytes, langHint)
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
    fun notifyTasksWidgetUpdated() {
        val ctx = appContext ?: return
        try {
            VoiceNoteWidgetProvider.notifyAllWidgets(ctx)
        } catch (_: Exception) {
        }
    }

    @JvmStatic
    fun installApkUpdate(apkPath: String): String {
        val ctx = activityRef?.get() ?: appContext ?: return "ERR:Android context не инициализирован"
        return ApkUpdateInstaller.installApk(ctx, apkPath)
    }

    @JvmStatic
    private external fun nativeInitHost(useSoftware: Boolean)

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
    private external fun nativeUpdateSystemAppearance(isDark: Boolean, accentHex: String)

    @JvmStatic
    private external fun nativeIsRecording(): Boolean
}
