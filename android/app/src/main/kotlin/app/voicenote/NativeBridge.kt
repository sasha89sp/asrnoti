package app.voicenote

/**
 * JNI bridge connecting Kotlin Android components (MainActivity, ForegroundService,
 * QuickRecordTileService, AppWidget, Proximity & Share-in) to the Rust `voicenote_app` cdylib.
 */
object NativeBridge {

    @Volatile
    private var loaded: Boolean = false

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
