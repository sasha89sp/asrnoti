package app.voicenote

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import androidx.core.app.NotificationManagerCompat

/**
 * Handles scheduled task alarm triggers as well as notification "Выполнить" and "Отложить 15м" actions.
 */
class TaskReminderReceiver : BroadcastReceiver() {

    override fun onReceive(context: Context, intent: Intent?) {
        val action = intent?.action ?: return
        val noteId = intent.getStringExtra(EXTRA_NOTE_ID) ?: ""
        val title = intent.getStringExtra(EXTRA_TITLE) ?: context.getString(R.string.app_name)

        when (action) {
            ACTION_ALARM -> {
                if (noteId.isNotBlank()) {
                    TaskReminderScheduler.removeStoredAlarm(context, noteId)
                }
                TaskReminderScheduler.showOsNotification(
                    context = context,
                    title = title,
                    body = context.getString(R.string.notification_task_due_body),
                    noteId = noteId,
                    isTodo = true
                )
            }
            ACTION_COMPLETE -> {
                if (noteId.isNotBlank()) {
                    TaskReminderScheduler.cancelAlarm(context, noteId)
                    NotificationManagerCompat.from(context)
                        .cancel(TaskReminderScheduler.notificationIdFor(noteId))
                    TasksWidgetStorage.recordToggleOptimistic(context, noteId)
                    VoiceNoteWidgetProvider.notifyAllWidgets(context)
                    NativeBridge.initHost(context)
                    NativeBridge.pushAction("complete_task", noteId)
                }
            }
            ACTION_SNOOZE -> {
                if (noteId.isNotBlank()) {
                    NotificationManagerCompat.from(context)
                        .cancel(TaskReminderScheduler.notificationIdFor(noteId))
                    val snoozeAt = System.currentTimeMillis() + 15 * 60 * 1000L
                    TaskReminderScheduler.scheduleAlarm(context, noteId, title, snoozeAt)
                    NativeBridge.initHost(context)
                    NativeBridge.pushAction("snooze_task", noteId)
                }
            }
        }
    }

    companion object {
        const val ACTION_ALARM = "app.voicenote.action.TASK_ALARM"
        const val ACTION_COMPLETE = "app.voicenote.action.TASK_COMPLETE"
        const val ACTION_SNOOZE = "app.voicenote.action.TASK_SNOOZE"
        const val EXTRA_NOTE_ID = "note_id"
        const val EXTRA_TITLE = "task_title"
    }
}
