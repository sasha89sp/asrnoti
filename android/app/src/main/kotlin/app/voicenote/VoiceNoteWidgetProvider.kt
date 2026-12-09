package app.voicenote

import android.app.PendingIntent
import android.appwidget.AppWidgetManager
import android.appwidget.AppWidgetProvider
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.graphics.Color
import android.net.Uri
import android.widget.RemoteViews

/**
 * Interactive Home-Screen Tasks AppWidget (`Сегодня / 7д / 30д / Все`, `Вид: дата / список`,
 * instant voice task capture, quick text task modal, theme toggle, WebDAV sync, and live checkoff).
 */
class VoiceNoteWidgetProvider : AppWidgetProvider() {

    override fun onUpdate(
        context: Context,
        appWidgetManager: AppWidgetManager,
        appWidgetIds: IntArray
    ) {
        for (widgetId in appWidgetIds) {
            val views = buildWidgetRemoteViews(context, widgetId)
            appWidgetManager.updateAppWidget(widgetId, views)
        }
        appWidgetManager.notifyAppWidgetViewDataChanged(appWidgetIds, R.id.widget_tasks_list)
    }

    override fun onReceive(context: Context, intent: Intent?) {
        super.onReceive(context, intent)
        val action = intent?.action ?: return
        when (action) {
            ACTION_SET_PERIOD -> {
                val period = intent.getStringExtra(EXTRA_PERIOD) ?: TasksWidgetStorage.PERIOD_TODAY
                TasksWidgetStorage.setPeriod(context, period)
                notifyAllWidgets(context)
            }
            ACTION_TOGGLE_VIEW -> {
                TasksWidgetStorage.toggleViewMode(context)
                notifyAllWidgets(context)
            }
            ACTION_TOGGLE_THEME -> {
                TasksWidgetStorage.toggleDarkTheme(context)
                notifyAllWidgets(context)
            }
            ACTION_SYNC -> {
                PermissionOnboardingHelper.triggerHapticPulse(context, doublePulse = false)
                if (NativeBridge.isHostInitialized()) {
                    NativeBridge.pushAction("trigger_sync", "")
                } else {
                    val syncIntent = Intent(Intent.ACTION_VIEW, Uri.parse("voicenote://sync")).apply {
                        setClass(context, MainActivity::class.java)
                        addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP)
                    }
                    context.startActivity(syncIntent)
                }
            }
            ACTION_TOGGLE_TASK -> {
                val noteId = intent.getStringExtra(EXTRA_NOTE_ID) ?: return
                PermissionOnboardingHelper.triggerHapticPulse(context, doublePulse = false)
                val live = NativeBridge.isHostInitialized()
                TasksWidgetStorage.recordToggleOptimistic(context, noteId, recordPending = !live)
                TaskReminderScheduler.cancelAlarm(context, noteId)
                if (live) {
                    NativeBridge.pushAction("complete_task", noteId)
                }
                notifyAllWidgets(context)
            }
            ACTION_OPEN_TASK -> {
                val noteId = intent.getStringExtra(EXTRA_NOTE_ID) ?: ""
                val uri = if (noteId.isNotEmpty() && !noteId.startsWith("pending_")) {
                    Uri.parse("voicenote://open/$noteId")
                } else {
                    Uri.parse("voicenote://open")
                }
                val openIntent = Intent(Intent.ACTION_VIEW, uri).apply {
                    setClass(context, MainActivity::class.java)
                    addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP)
                }
                context.startActivity(openIntent)
            }
        }
    }

    private fun buildWidgetRemoteViews(context: Context, widgetId: Int): RemoteViews {
        val dark = TasksWidgetStorage.isDarkTheme(context)
        val period = TasksWidgetStorage.getPeriod(context)
        val viewMode = TasksWidgetStorage.getViewMode(context)

        val rv = RemoteViews(context.packageName, R.layout.widget_voicenote)
        rv.setInt(
            R.id.widget_root,
            "setBackgroundResource",
            if (dark) R.drawable.widget_bg_dark else R.drawable.widget_bg_light
        )
        rv.setTextColor(
            R.id.widget_title,
            Color.parseColor(if (dark) "#F8FAFC" else "#0F172A")
        )
        val btnBg = if (dark) R.drawable.widget_btn_dark else R.drawable.widget_btn_light
        rv.setInt(R.id.btn_widget_voice, "setBackgroundResource", btnBg)
        rv.setImageViewResource(
            R.id.btn_widget_voice,
            if (dark) R.drawable.ic_widget_mic_dark else R.drawable.ic_widget_mic_light
        )
        rv.setInt(R.id.btn_widget_theme, "setBackgroundResource", btnBg)
        rv.setImageViewResource(
            R.id.btn_widget_theme,
            if (dark) R.drawable.ic_widget_sun else R.drawable.ic_widget_moon
        )
        rv.setInt(R.id.btn_widget_sync, "setBackgroundResource", btnBg)
        rv.setImageViewResource(
            R.id.btn_widget_sync,
            if (dark) R.drawable.ic_widget_sync_dark else R.drawable.ic_widget_sync_light
        )

        val inactiveBg = if (dark) R.drawable.widget_pill_dark else R.drawable.widget_pill_light
        val inactiveText = Color.parseColor(if (dark) "#CBD5E1" else "#334155")
        val periodMap = listOf(
            R.id.pill_today to TasksWidgetStorage.PERIOD_TODAY,
            R.id.pill_7d to TasksWidgetStorage.PERIOD_7D,
            R.id.pill_30d to TasksWidgetStorage.PERIOD_30D,
            R.id.pill_all to TasksWidgetStorage.PERIOD_ALL
        )
        for ((id, code) in periodMap) {
            val active = period == code
            rv.setInt(id, "setBackgroundResource", if (active) R.drawable.widget_pill_active else inactiveBg)
            rv.setTextColor(id, if (active) Color.WHITE else inactiveText)
            val pi = broadcastPendingIntent(
                context,
                id,
                Intent(context, VoiceNoteWidgetProvider::class.java).apply {
                    action = ACTION_SET_PERIOD
                    putExtra(EXTRA_PERIOD, code)
                }
            )
            rv.setOnClickPendingIntent(id, pi)
        }

        rv.setInt(R.id.btn_widget_view_mode, "setBackgroundResource", inactiveBg)
        rv.setTextColor(
            R.id.btn_widget_view_mode,
            Color.parseColor(if (dark) "#E2E8F0" else "#1E293B")
        )
        rv.setTextViewText(
            R.id.btn_widget_view_mode,
            context.getString(
                if (viewMode == TasksWidgetStorage.VIEW_LIST) R.string.widget_view_list
                else R.string.widget_view_date
            )
        )
        rv.setOnClickPendingIntent(
            R.id.btn_widget_view_mode,
            broadcastPendingIntent(
                context,
                R.id.btn_widget_view_mode,
                Intent(context, VoiceNoteWidgetProvider::class.java).apply { action = ACTION_TOGGLE_VIEW }
            )
        )
        rv.setOnClickPendingIntent(
            R.id.btn_widget_theme,
            broadcastPendingIntent(
                context,
                R.id.btn_widget_theme,
                Intent(context, VoiceNoteWidgetProvider::class.java).apply { action = ACTION_TOGGLE_THEME }
            )
        )
        rv.setOnClickPendingIntent(
            R.id.btn_widget_sync,
            broadcastPendingIntent(
                context,
                R.id.btn_widget_sync,
                Intent(context, VoiceNoteWidgetProvider::class.java).apply { action = ACTION_SYNC }
            )
        )

        val voiceIntent = Intent(Intent.ACTION_VIEW, Uri.parse("voicenote://voice-task")).apply {
            setClass(context, MainActivity::class.java)
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP)
        }
        rv.setOnClickPendingIntent(
            R.id.btn_widget_voice,
            PendingIntent.getActivity(
                context,
                101,
                voiceIntent,
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
            )
        )

        val addIntent = Intent(context, QuickTaskWidgetActivity::class.java).apply {
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP)
        }
        rv.setOnClickPendingIntent(
            R.id.btn_widget_add,
            PendingIntent.getActivity(
                context,
                102,
                addIntent,
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
            )
        )

        val serviceIntent = Intent(context, TasksWidgetRemoteService::class.java).apply {
            putExtra(AppWidgetManager.EXTRA_APPWIDGET_ID, widgetId)
            data = Uri.parse(toUri(Intent.URI_INTENT_SCHEME))
        }
        rv.setRemoteAdapter(R.id.widget_tasks_list, serviceIntent)
        rv.setEmptyView(R.id.widget_tasks_list, R.id.widget_empty_view)
        rv.setTextColor(
            R.id.widget_empty_view,
            Color.parseColor(if (dark) "#94A3B8" else "#64748B")
        )

        val templateIntent = Intent(context, VoiceNoteWidgetProvider::class.java)
        val templatePi = PendingIntent.getBroadcast(
            context,
            200,
            templateIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_MUTABLE
        )
        rv.setPendingIntentTemplate(R.id.widget_tasks_list, templatePi)
        return rv
    }

    private fun broadcastPendingIntent(context: Context, reqCode: Int, intent: Intent): PendingIntent {
        return PendingIntent.getBroadcast(
            context,
            reqCode,
            intent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        )
    }

    companion object {
        const val ACTION_SET_PERIOD = "app.voicenote.widget.ACTION_SET_PERIOD"
        const val ACTION_TOGGLE_VIEW = "app.voicenote.widget.ACTION_TOGGLE_VIEW"
        const val ACTION_TOGGLE_THEME = "app.voicenote.widget.ACTION_TOGGLE_THEME"
        const val ACTION_SYNC = "app.voicenote.widget.ACTION_SYNC"
        const val ACTION_TOGGLE_TASK = "app.voicenote.widget.ACTION_TOGGLE_TASK"
        const val ACTION_OPEN_TASK = "app.voicenote.widget.ACTION_OPEN_TASK"
        const val EXTRA_PERIOD = "extra_period"
        const val EXTRA_NOTE_ID = "extra_note_id"

        fun notifyAllWidgets(context: Context) {
            val mgr = AppWidgetManager.getInstance(context) ?: return
            val cn = ComponentName(context, VoiceNoteWidgetProvider::class.java)
            val ids = mgr.getAppWidgetIds(cn)
            if (ids.isEmpty()) return
            val provider = VoiceNoteWidgetProvider()
            provider.onUpdate(context, mgr, ids)
        }
    }
}
