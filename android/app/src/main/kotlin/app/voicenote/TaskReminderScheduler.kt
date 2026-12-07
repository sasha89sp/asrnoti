package app.voicenote

import android.Manifest
import android.app.AlarmManager
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat

/**
 * Schedules Android AlarmManager task reminders (persisted across reboots in SharedPreferences)
 * and renders heads-up OS notifications with quick "Выполнить" / "Отложить 15м" actions.
 */
object TaskReminderScheduler {

    const val CHANNEL_TASKS = "voicenote_tasks"
    const val CHANNEL_ALERTS = "voicenote_alerts"
    private const val PREFS_NAME = "voicenote_task_alarms"

    fun ensureChannels(context: Context) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return
        val nm = context.getSystemService(NotificationManager::class.java) ?: return
        val tasksChannel = NotificationChannel(
            CHANNEL_TASKS,
            context.getString(R.string.notification_channel_tasks),
            NotificationManager.IMPORTANCE_HIGH
        ).apply {
            enableVibration(true)
        }
        val alertsChannel = NotificationChannel(
            CHANNEL_ALERTS,
            context.getString(R.string.notification_channel_alerts),
            NotificationManager.IMPORTANCE_HIGH
        )
        nm.createNotificationChannel(tasksChannel)
        nm.createNotificationChannel(alertsChannel)
    }

    fun scheduleAlarm(context: Context, noteId: String, title: String, dueMs: Long) {
        if (noteId.isBlank() || dueMs <= 0L) return
        val prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        prefs.edit().putString(noteId, "$dueMs\n$title").apply()

        val am = context.getSystemService(Context.ALARM_SERVICE) as? AlarmManager ?: return
        val triggerAt = maxOf(dueMs, System.currentTimeMillis() + 1_000L)
        val pi = buildAlarmPendingIntent(context, noteId, title)
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                if (am.canScheduleExactAlarms()) {
                    am.setExactAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, triggerAt, pi)
                } else {
                    am.setAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, triggerAt, pi)
                }
            } else {
                am.setExactAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, triggerAt, pi)
            }
        } catch (_: SecurityException) {
            am.setAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, triggerAt, pi)
        }
    }

    fun cancelAlarm(context: Context, noteId: String) {
        if (noteId.isBlank()) return
        val prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        prefs.edit().remove(noteId).apply()
        val am = context.getSystemService(Context.ALARM_SERVICE) as? AlarmManager ?: return
        val pi = buildAlarmPendingIntent(context, noteId, "")
        am.cancel(pi)
        pi.cancel()
        NotificationManagerCompat.from(context).cancel(notificationIdFor(noteId))
    }

    fun removeStoredAlarm(context: Context, noteId: String) {
        context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .edit()
            .remove(noteId)
            .apply()
    }

    fun rescheduleAllFromPrefs(context: Context) {
        val prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        val now = System.currentTimeMillis()
        for ((noteId, raw) in prefs.all) {
            val str = raw as? String ?: continue
            val parts = str.split('\n', limit = 2)
            val dueMs = parts.getOrNull(0)?.toLongOrNull() ?: continue
            val title = parts.getOrNull(1)?.takeIf { it.isNotBlank() }
                ?: context.getString(R.string.app_name)
            if (dueMs > now - 24 * 60 * 60 * 1000L) {
                scheduleAlarm(context, noteId, title, dueMs)
            } else {
                removeStoredAlarm(context, noteId)
            }
        }
    }

    fun showOsNotification(
        context: Context,
        title: String,
        body: String,
        noteId: String,
        isTodo: Boolean
    ) {
        ensureChannels(context)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            val granted = ContextCompat.checkSelfPermission(
                context,
                Manifest.permission.POST_NOTIFICATIONS
            ) == PackageManager.PERMISSION_GRANTED
            if (!granted) return
        }

        val launchIntent = Intent(context, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP
        }
        val contentPi = PendingIntent.getActivity(
            context,
            notificationIdFor("open_$noteId"),
            launchIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        )

        val channelId = if (isTodo) CHANNEL_TASKS else CHANNEL_ALERTS
        val builder = NotificationCompat.Builder(context, channelId)
            .setSmallIcon(R.drawable.ic_stat_voicenote)
            .setContentTitle(title.ifBlank { context.getString(R.string.app_name) })
            .setContentText(body)
            .setStyle(NotificationCompat.BigTextStyle().bigText(body))
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .setCategory(if (isTodo) NotificationCompat.CATEGORY_REMINDER else NotificationCompat.CATEGORY_STATUS)
            .setAutoCancel(true)
            .setContentIntent(contentPi)

        if (isTodo && noteId.isNotBlank()) {
            val completeIntent = Intent(context, TaskReminderReceiver::class.java).apply {
                action = TaskReminderReceiver.ACTION_COMPLETE
                putExtra(TaskReminderReceiver.EXTRA_NOTE_ID, noteId)
                putExtra(TaskReminderReceiver.EXTRA_TITLE, title)
            }
            val completePi = PendingIntent.getBroadcast(
                context,
                notificationIdFor("done_$noteId"),
                completeIntent,
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
            )

            val snoozeIntent = Intent(context, TaskReminderReceiver::class.java).apply {
                action = TaskReminderReceiver.ACTION_SNOOZE
                putExtra(TaskReminderReceiver.EXTRA_NOTE_ID, noteId)
                putExtra(TaskReminderReceiver.EXTRA_TITLE, title)
            }
            val snoozePi = PendingIntent.getBroadcast(
                context,
                notificationIdFor("snooze_$noteId"),
                snoozeIntent,
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
            )

            builder.addAction(0, context.getString(R.string.action_task_done), completePi)
            builder.addAction(0, context.getString(R.string.action_task_snooze), snoozePi)
        }

        val id = if (noteId.isBlank()) {
            (System.currentTimeMillis() and 0x7FFFFFFF).toInt()
        } else {
            notificationIdFor(noteId)
        }
        try {
            NotificationManagerCompat.from(context).notify(id, builder.build())
        } catch (_: SecurityException) {
            // Ignored if POST_NOTIFICATIONS is revoked dynamically.
        }
    }

    private fun buildAlarmPendingIntent(
        context: Context,
        noteId: String,
        title: String
    ): PendingIntent {
        val intent = Intent(context, TaskReminderReceiver::class.java).apply {
            action = TaskReminderReceiver.ACTION_ALARM
            putExtra(TaskReminderReceiver.EXTRA_NOTE_ID, noteId)
            putExtra(TaskReminderReceiver.EXTRA_TITLE, title)
        }
        return PendingIntent.getBroadcast(
            context,
            notificationIdFor("alarm_$noteId"),
            intent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        )
    }

    fun notificationIdFor(key: String): Int {
        val hash = key.hashCode()
        return (hash and 0x7FFFFFFF).coerceAtLeast(10_000)
    }
}
