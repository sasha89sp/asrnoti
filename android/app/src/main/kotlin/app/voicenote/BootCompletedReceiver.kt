package app.voicenote

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent

/**
 * Re-schedules persisted task reminders after device reboot or app package upgrade.
 */
class BootCompletedReceiver : BroadcastReceiver() {

    override fun onReceive(context: Context, intent: Intent?) {
        val action = intent?.action ?: return
        if (action == Intent.ACTION_BOOT_COMPLETED || action == Intent.ACTION_MY_PACKAGE_REPLACED) {
            TaskReminderScheduler.rescheduleAllFromPrefs(context)
        }
    }
}
