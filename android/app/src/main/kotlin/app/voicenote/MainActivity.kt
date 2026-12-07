package app.voicenote

import android.app.NativeActivity
import android.content.Context
import android.content.Intent
import android.hardware.Sensor
import android.hardware.SensorEvent
import android.hardware.SensorEventListener
import android.hardware.SensorManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import androidx.core.content.ContextCompat
import java.io.File

/**
 * Thin Android host over Rust + Slint (`libvoicenote_app.so`).
 * Bridges runtime permissions, `voicenote://toggle` / `voicenote://record` deep links,
 * Share-in intents (audio and text MIME types), proximity sensor, and haptics into `NativeBridge`.
 */
class MainActivity : NativeActivity(), SensorEventListener {

    private var sensorManager: SensorManager? = null
    private var proximitySensor: Sensor? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        NativeBridge.initHost(this)
        super.onCreate(savedInstanceState)
        TaskReminderScheduler.ensureChannels(this)

        sensorManager = getSystemService(Context.SENSOR_SERVICE) as? SensorManager
        proximitySensor = sensorManager?.getDefaultSensor(Sensor.TYPE_PROXIMITY)
        intent?.let { handleIncomingIntent(it) }

        window?.decorView?.post {
            PermissionOnboardingHelper.requestMissingRuntimePermissions(this)
            PermissionOnboardingHelper.syncPermissionsToNative(this)
        }
    }

    override fun onResume() {
        super.onResume()
        PermissionOnboardingHelper.syncPermissionsToNative(this)
        proximitySensor?.let { sensor ->
            sensorManager?.registerListener(this, sensor, SensorManager.SENSOR_DELAY_NORMAL)
        }
    }

    override fun onPause() {
        sensorManager?.unregisterListener(this)
        super.onPause()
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

    override fun onSensorChanged(event: SensorEvent?) {
        val sensor = proximitySensor ?: return
        if (event?.sensor?.type == Sensor.TYPE_PROXIMITY) {
            val isNear = event.values.firstOrNull()?.let { it < sensor.maximumRange } ?: false
            NativeBridge.pushAction("proximity", if (isNear) "near" else "far")
        }
    }

    override fun onAccuracyChanged(sensor: Sensor?, accuracy: Int) {
        // Not required for binary near/far proximity pocket detection.
    }

    private fun handleIncomingIntent(intent: Intent) {
        val dataUri = intent.dataString
        if (dataUri != null) {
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
                    copySharedAudioToCache(streamUri)?.let { cachedPath ->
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

    private fun copySharedAudioToCache(uri: Uri): String? {
        return try {
            val shareDir = File(cacheDir, "share_in").apply { mkdirs() }
            val outFile = File(shareDir, "shared_${System.currentTimeMillis()}.audio")
            val maxBytes = 50L * 1024L * 1024L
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
