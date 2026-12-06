package app.voicenote

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Intent
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.os.Build
import android.os.IBinder
import android.os.PowerManager
import androidx.core.app.NotificationCompat

/**
 * Foreground Service keeping microphone capture alive with screen off via partial WakeLock,
 * routing audio to a connected Bluetooth headset, pulsing haptics, and notifying Rust via NativeBridge.
 */
class RecordingForegroundService : Service() {

    private var wakeLock: PowerManager.WakeLock? = null
    private var recordingActive: Boolean = false

    override fun onCreate() {
        super.onCreate()
        NativeBridge.initHost(this)
        ensureChannel()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_STOP -> {
                NativeBridge.pushAction("stop")
                PermissionOnboardingHelper.triggerHapticPulse(this, doublePulse = true)
                stopRecordingService()
            }
            ACTION_CANCEL -> {
                NativeBridge.pushAction("cancel")
                PermissionOnboardingHelper.triggerHapticPulse(this, doublePulse = true)
                stopRecordingService()
            }
            ACTION_TOGGLE -> {
                if (recordingActive) {
                    PermissionOnboardingHelper.triggerHapticPulse(this, doublePulse = true)
                    stopRecordingService()
                } else {
                    startRecordingService()
                }
            }
            else -> startRecordingService()
        }
        return START_NOT_STICKY
    }

    private fun startRecordingService() {
        recordingActive = true
        acquireWakeLock()
        enableBluetoothMicIfConnected()
        startForeground(NOTIFICATION_ID, buildNotification())
    }

    private fun stopRecordingService() {
        recordingActive = false
        releaseBluetoothMic()
        releaseWakeLock()
        stopForeground(STOP_FOREGROUND_REMOVE)
        stopSelf()
    }

    private fun enableBluetoothMicIfConnected() {
        val audioManager = getSystemService(AUDIO_SERVICE) as? AudioManager ?: return
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            val btDevice = audioManager.availableCommunicationDevices.firstOrNull {
                it.type == AudioDeviceInfo.TYPE_BLUETOOTH_SCO ||
                    it.type == AudioDeviceInfo.TYPE_BLE_HEADSET
            }
            if (btDevice != null) {
                audioManager.setCommunicationDevice(btDevice)
            }
        } else {
            @Suppress("DEPRECATION")
            if (audioManager.isBluetoothScoAvailableOffCall) {
                audioManager.startBluetoothSco()
                audioManager.isBluetoothScoOn = true
            }
        }
    }

    private fun releaseBluetoothMic() {
        val audioManager = getSystemService(AUDIO_SERVICE) as? AudioManager ?: return
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            audioManager.clearCommunicationDevice()
        } else {
            @Suppress("DEPRECATION")
            if (audioManager.isBluetoothScoOn) {
                audioManager.isBluetoothScoOn = false
                audioManager.stopBluetoothSco()
            }
        }
    }

    private fun acquireWakeLock() {
        if (wakeLock?.isHeld == true) return
        val pm = getSystemService(POWER_SERVICE) as PowerManager
        wakeLock = pm.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "VoiceNote::PocketCapture").apply {
            acquire(60 * 60 * 1000L)
        }
    }

    private fun releaseWakeLock() {
        wakeLock?.let {
            if (it.isHeld) it.release()
        }
        wakeLock = null
    }

    private fun ensureChannel() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val channel = NotificationChannel(
                CHANNEL_ID,
                getString(R.string.notification_channel_recording),
                NotificationManager.IMPORTANCE_LOW
            )
            val manager = getSystemService(NotificationManager::class.java)
            manager.createNotificationChannel(channel)
        }
    }

    private fun buildNotification(): Notification {
        val stopIntent = PendingIntent.getService(
            this,
            1,
            Intent(this, RecordingForegroundService::class.java).setAction(ACTION_STOP),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        )
        val cancelIntent = PendingIntent.getService(
            this,
            2,
            Intent(this, RecordingForegroundService::class.java).setAction(ACTION_CANCEL),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        )
        return NotificationCompat.Builder(this, CHANNEL_ID)
            .setContentTitle(getString(R.string.app_name))
            .setContentText(getString(R.string.notification_recording_active))
            .setSmallIcon(android.R.drawable.ic_btn_speak_now)
            .setOngoing(true)
            .addAction(0, getString(R.string.action_stop), stopIntent)
            .addAction(0, getString(R.string.action_cancel), cancelIntent)
            .build()
    }

    override fun onDestroy() {
        releaseBluetoothMic()
        releaseWakeLock()
        super.onDestroy()
    }

    override fun onBind(intent: Intent?): IBinder? = null

    companion object {
        const val CHANNEL_ID = "voicenote_recording"
        const val NOTIFICATION_ID = 4201
        const val ACTION_START = "app.voicenote.action.START"
        const val ACTION_TOGGLE = "app.voicenote.action.TOGGLE"
        const val ACTION_STOP = "app.voicenote.action.STOP"
        const val ACTION_CANCEL = "app.voicenote.action.CANCEL"
    }
}
