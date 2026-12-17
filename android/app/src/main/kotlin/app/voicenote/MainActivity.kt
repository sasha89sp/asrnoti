package app.voicenote

import android.app.Activity
import android.app.NativeActivity
import android.content.Context
import android.content.Intent
import android.content.res.Configuration
import android.hardware.Sensor
import android.hardware.SensorEvent
import android.hardware.SensorEventListener
import android.hardware.SensorManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.PowerManager
import android.provider.OpenableColumns
import android.util.Log
import androidx.core.content.ContextCompat
import java.io.File
import java.io.PrintWriter
import java.io.StringWriter

/**
 * Thin Android host over Rust + Slint (`libvoicenote_app.so`).
 * Bridges runtime permissions, deep links, Share-in/Share-out, SAF file pickers,
 * proximity pocket screen-off wake lock, Material You theme/accent, biometrics, and haptics.
 */
class MainActivity : NativeActivity(), SensorEventListener {

    companion object {
        private const val REQ_SAF_OPEN_JEX = 4101
        private const val REQ_SAF_ATTACH = 4102
        private const val REQ_SAF_EXPORT = 4103
        private const val REQ_SAF_OPEN_MD = 4104
    }

    private var sensorManager: SensorManager? = null
    private var proximitySensor: Sensor? = null
    private var proximityWakeLock: PowerManager.WakeLock? = null
    @Volatile
    private var pendingExportSrcPath: String? = null
    @Volatile
    private var startupErrorHandled: Boolean = false

    override fun onCreate(savedInstanceState: Bundle?) {
        installCrashLogger()
        BootWatchdog.ensureBootArmedIfDirectEntry(this)
        BootWatchdog.recordStage(this, "MainActivity.onCreate start (SDK=${Build.VERSION.SDK_INT})")
        val nativeOk = NativeBridge.initHost(this)
        NativeBridge.attachActivity(this)
        if (!nativeOk) {
            val msg = NativeBridge.lastLoadError ?: "Не удалось загрузить libvoicenote_app.so"
            handleFatalBootError(msg)
            return
        }
        try {
            super.onCreate(savedInstanceState)
        } catch (err: Throwable) {
            val sw = StringWriter()
            err.printStackTrace(PrintWriter(sw))
            val trace = sw.toString()
            Log.e("AsrQ", "NativeActivity.onCreate crashed", err)
            val msg = NativeBridge.lastLoadError ?: "${err.javaClass.simpleName}: ${err.message}"
            handleFatalBootError("NativeActivity.onCreate CRASH: $msg\n$trace")
            return
        }
        BootWatchdog.recordStage(this, "MainActivity.onCreate super.onCreate OK")
        TaskReminderScheduler.ensureChannels(this)

        sensorManager = getSystemService(Context.SENSOR_SERVICE) as? SensorManager
        proximitySensor = sensorManager?.getDefaultSensor(Sensor.TYPE_PROXIMITY)
        syncSystemAppearanceToNative()
        intent?.let { handleIncomingIntent(it) }
    }

    private fun handleFatalBootError(message: String) {
        startupErrorHandled = true
        BootWatchdog.markFailed(this, message)
        try {
            StartupDiagnosticsActivity.launch(this, message)
        } catch (err: Throwable) {
            Log.e("AsrQ", "Failed to launch StartupDiagnosticsActivity", err)
        }
        finish()
        try {
            Thread.sleep(200L)
        } catch (_: InterruptedException) {
        }
        android.os.Process.killProcess(android.os.Process.myPid())
    }

    fun onNativeBootSucceeded() {
        runOnUiThread {
            if (!isFinishing && !isDestroyed) {
                PermissionOnboardingHelper.syncPermissionsToNative(this)
                PermissionOnboardingHelper.requestMissingRuntimePermissions(this)
            }
        }
    }

    private fun installCrashLogger() {
        val prev = Thread.getDefaultUncaughtExceptionHandler()
        Thread.setDefaultUncaughtExceptionHandler { thread, throwable ->
            if (!startupErrorHandled) {
                try {
                    val sw = StringWriter()
                    throwable.printStackTrace(PrintWriter(sw))
                    val msg = "Uncaught Java crash (${thread.name}): ${throwable.javaClass.simpleName}: ${throwable.message}"
                    BootWatchdog.markFailed(applicationContext, "$msg\n$sw")
                    StartupDiagnosticsActivity.launch(applicationContext, msg)
                    Thread.sleep(200L)
                } catch (_: Exception) {
                }
            }
            prev?.uncaughtException(thread, throwable)
        }
    }

    override fun onResume() {
        super.onResume()
        NativeBridge.attachActivity(this)
        syncSystemAppearanceToNative()
        PermissionOnboardingHelper.syncPermissionsToNative(this)
        proximitySensor?.let { sensor ->
            sensorManager?.registerListener(this, sensor, SensorManager.SENSOR_DELAY_NORMAL)
        }
    }

    override fun onPause() {
        sensorManager?.unregisterListener(this)
        super.onPause()
    }

    override fun onDestroy() {
        setPocketGuardActive(false)
        NativeBridge.detachActivity(this)
        super.onDestroy()
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        syncSystemAppearanceToNative()
    }

    override fun onRequestPermissionsResult(
        requestCode: Int,
        permissions: Array<out String>,
        grantResults: IntArray
    ) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        PermissionOnboardingHelper.syncPermissionsToNative(this)
        if (!PermissionOnboardingHelper.isBatteryUnrestricted(this)) {
            PermissionOnboardingHelper.requestBatteryExemptionIfNeeded(this)
        }
    }

    override fun onNewIntent(intent: Intent?) {
        super.onNewIntent(intent)
        if (intent != null) {
            setIntent(intent)
            handleIncomingIntent(intent)
        }
    }

    @Suppress("DEPRECATION")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        super.onActivityResult(requestCode, resultCode, data)
        if (resultCode != Activity.RESULT_OK) {
            if (requestCode == REQ_SAF_EXPORT) {
                pendingExportSrcPath?.let { File(it).delete() }
                pendingExportSrcPath = null
            }
            return
        }
        val uri = data?.data ?: return
        when (requestCode) {
            REQ_SAF_OPEN_JEX -> {
                copyUriToCache(uri, "saf_in", "import_${System.currentTimeMillis()}.jex", 100L * 1024L * 1024L)
                    ?.let { NativeBridge.pushAction("saf_import_jex", it) }
            }
            REQ_SAF_OPEN_MD -> {
                val displayName = queryDisplayName(uri) ?: "import_${System.currentTimeMillis()}.md"
                copyUriToCache(uri, "saf_in", displayName, 20L * 1024L * 1024L)
                    ?.let { NativeBridge.pushAction("saf_import_md", it) }
            }
            REQ_SAF_ATTACH -> {
                val displayName = queryDisplayName(uri) ?: "attachment_${System.currentTimeMillis()}.bin"
                copyUriToCache(uri, "saf_in", displayName, 25L * 1024L * 1024L)
                    ?.let { NativeBridge.pushAction("saf_attach_file", it) }
            }
            REQ_SAF_EXPORT -> {
                val srcPath = pendingExportSrcPath
                pendingExportSrcPath = null
                if (srcPath != null) {
                    val srcFile = File(srcPath)
                    try {
                        contentResolver.openOutputStream(uri)?.use { out ->
                            srcFile.inputStream().use { input -> input.copyTo(out) }
                        }
                        NativeBridge.pushAction("saf_export_done", "Экспорт сохранён через Android SAF")
                    } catch (e: Exception) {
                        NativeBridge.pushAction("saf_export_done", "Ошибка SAF-экспорта: ${e.message}")
                    } finally {
                        srcFile.delete()
                    }
                }
            }
        }
    }

    fun setPocketGuardActive(active: Boolean) {
        try {
            if (active) {
                if (proximityWakeLock?.isHeld == true) return
                val pm = getSystemService(Context.POWER_SERVICE) as? PowerManager ?: return
                if (pm.isWakeLockLevelSupported(PowerManager.PROXIMITY_SCREEN_OFF_WAKE_LOCK)) {
                    val wl = pm.newWakeLock(
                        PowerManager.PROXIMITY_SCREEN_OFF_WAKE_LOCK,
                        "AsrQ:PocketProximityGuard"
                    )
                    wl.setReferenceCounted(false)
                    wl.acquire(60L * 60L * 1000L)
                    proximityWakeLock = wl
                }
            } else {
                proximityWakeLock?.let { wl ->
                    if (wl.isHeld) {
                        wl.release(PowerManager.RELEASE_FLAG_WAIT_FOR_NO_PROXIMITY)
                    }
                }
                proximityWakeLock = null
            }
        } catch (_: Exception) {
        }
    }

    fun shareTextOut(title: String, text: String) {
        runOnUiThread {
            try {
                val send = Intent(Intent.ACTION_SEND).apply {
                    type = "text/plain"
                    if (title.isNotBlank()) putExtra(Intent.EXTRA_SUBJECT, title)
                    putExtra(Intent.EXTRA_TEXT, text)
                }
                startActivity(Intent.createChooser(send, title.ifBlank { "Поделиться заметкой" }))
            } catch (_: Exception) {
            }
        }
    }

    @Suppress("DEPRECATION")
    fun launchSafOpen(kind: String, mimeType: String) {
        runOnUiThread {
            try {
                val intent = Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
                    addCategory(Intent.CATEGORY_OPENABLE)
                    type = mimeType.ifBlank { "*/*" }
                }
                val code = when (kind) {
                    "jex" -> REQ_SAF_OPEN_JEX
                    "md" -> REQ_SAF_OPEN_MD
                    else -> REQ_SAF_ATTACH
                }
                startActivityForResult(intent, code)
            } catch (_: Exception) {
            }
        }
    }

    @Suppress("DEPRECATION")
    fun launchSafSave(srcPath: String, suggestedName: String, mimeType: String) {
        pendingExportSrcPath = srcPath
        runOnUiThread {
            try {
                val intent = Intent(Intent.ACTION_CREATE_DOCUMENT).apply {
                    addCategory(Intent.CATEGORY_OPENABLE)
                    type = mimeType.ifBlank { "application/octet-stream" }
                    putExtra(Intent.EXTRA_TITLE, suggestedName)
                }
                startActivityForResult(intent, REQ_SAF_EXPORT)
            } catch (_: Exception) {
                pendingExportSrcPath = null
            }
        }
    }

    private fun syncSystemAppearanceToNative() {
        val isDark = (resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK) ==
            Configuration.UI_MODE_NIGHT_YES
        val accentHex = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            try {
                val colorInt = getColor(android.R.color.system_accent1_500)
                String.format("#%06x", colorInt and 0xFFFFFF)
            } catch (_: Exception) {
                "#2563eb"
            }
        } else {
            "#2563eb"
        }
        NativeBridge.updateSystemAppearance(isDark, accentHex)
    }

    override fun onSensorChanged(event: SensorEvent?) {
        val sensor = proximitySensor ?: return
        if (event?.sensor?.type == Sensor.TYPE_PROXIMITY) {
            val isNear = event.values.firstOrNull()?.let { it < sensor.maximumRange } ?: false
            NativeBridge.pushAction("proximity", if (isNear) "near" else "far")
        }
    }

    override fun onAccuracyChanged(sensor: Sensor?, accuracy: Int) {}

    private fun handleIncomingIntent(intent: Intent) {
        val rawUri = intent.dataString
        if (rawUri != null) {
            val dataUri = if (rawUri.startsWith("asrq://")) {
                "voicenote://" + rawUri.removePrefix("asrq://")
            } else {
                rawUri
            }
            if (dataUri.startsWith("voicenote://voice-task")) {
                PermissionOnboardingHelper.triggerHapticPulse(this, doublePulse = false)
                NativeBridge.pushAction("voice_task")
                startRecordingServiceAction(RecordingForegroundService.ACTION_START)
                return
            }
            if (dataUri.startsWith("voicenote://open/")) {
                val noteId = dataUri.removePrefix("voicenote://open/").trimEnd('/')
                if (noteId.isNotEmpty()) {
                    NativeBridge.pushAction("open_note", noteId)
                }
                return
            }
            if (dataUri.startsWith("voicenote://open")) {
                NativeBridge.pushAction("open_note", "")
                return
            }
            if (dataUri.startsWith("voicenote://sync")) {
                NativeBridge.pushAction("trigger_sync", "")
                return
            }
            if (dataUri.startsWith("voicenote://toggle")) {
                PermissionOnboardingHelper.triggerHapticPulse(this, doublePulse = false)
                NativeBridge.pushAction("toggle")
                startRecordingServiceAction(RecordingForegroundService.ACTION_TOGGLE)
                return
            }
            if (dataUri.startsWith("voicenote://record")) {
                PermissionOnboardingHelper.triggerHapticPulse(this, doublePulse = false)
                NativeBridge.pushAction("record")
                startRecordingServiceAction(RecordingForegroundService.ACTION_START)
                return
            }
            if (dataUri.startsWith("voicenote://complete/")) {
                val noteId = dataUri.removePrefix("voicenote://complete/").trimEnd('/')
                if (noteId.isNotEmpty()) {
                    NativeBridge.pushAction("complete_task", noteId)
                    TaskReminderScheduler.cancelAlarm(this, noteId)
                    VoiceNoteWidgetProvider.notifyAllWidgets(this)
                }
                return
            }
            if (dataUri.startsWith("voicenote://snooze/")) {
                val noteId = dataUri.removePrefix("voicenote://snooze/").trimEnd('/')
                if (noteId.isNotEmpty()) {
                    NativeBridge.pushAction("snooze_task", noteId)
                }
                return
            }
        }

        if (intent.action == Intent.ACTION_SEND) {
            val mime = intent.type ?: return
            if (mime.startsWith("text/")) {
                val sharedText = intent.getStringExtra(Intent.EXTRA_TEXT)?.trim()
                if (!sharedText.isNullOrEmpty()) {
                    NativeBridge.pushAction("share_text", sharedText)
                }
            } else if (mime.startsWith("audio/")) {
                val streamUri: Uri? = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                    intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
                } else {
                    @Suppress("DEPRECATION")
                    intent.getParcelableExtra(Intent.EXTRA_STREAM)
                }
                if (streamUri != null) {
                    copyUriToCache(
                        streamUri,
                        "share_in",
                        "shared_${System.currentTimeMillis()}.audio",
                        50L * 1024L * 1024L
                    )?.let { cachedPath ->
                        NativeBridge.pushAction("share_audio", cachedPath)
                    }
                }
            }
        }
    }

    private fun startRecordingServiceAction(action: String) {
        val svc = Intent(this, RecordingForegroundService::class.java).apply {
            this.action = action
        }
        ContextCompat.startForegroundService(this, svc)
    }

    private fun queryDisplayName(uri: Uri): String? {
        return try {
            contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)
                ?.use { cursor ->
                    if (cursor.moveToFirst()) {
                        val raw = cursor.getString(0)?.trim().orEmpty()
                        raw.replace(Regex("[^a-zA-Z0-9._\\-а-яА-ЯёЁ ]"), "_").takeIf { it.isNotBlank() }
                    } else null
                }
        } catch (_: Exception) {
            null
        }
    }

    private fun copyUriToCache(uri: Uri, subDir: String, fileName: String, maxBytes: Long): String? {
        return try {
            val dir = File(cacheDir, subDir).apply { mkdirs() }
            val safeName = File(fileName).name
            val outFile = File(dir, safeName)
            var copied = 0L
            contentResolver.openInputStream(uri)?.use { input ->
                outFile.outputStream().use { output ->
                    val buf = ByteArray(16 * 1024)
                    while (true) {
                        val read = input.read(buf)
                        if (read <= 0) break
                        copied += read
                        if (copied > maxBytes) {
                            outFile.delete()
                            return null
                        }
                        output.write(buf, 0, read)
                    }
                }
            } ?: return null
            outFile.absolutePath
        } catch (_: Exception) {
            null
        }
    }
}
