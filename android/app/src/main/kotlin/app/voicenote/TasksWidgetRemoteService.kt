package app.voicenote

import android.content.Context
import android.content.Intent
import android.graphics.Color
import android.graphics.Paint
import android.view.View
import android.widget.RemoteViews
import android.widget.RemoteViewsService

/**
 * Provides scrollable task rows (`date` cards or `list` items) for Android Home-Screen AppWidget.
 */
class TasksWidgetRemoteService : RemoteViewsService() {
    override fun onGetViewFactory(intent: Intent): RemoteViewsFactory {
        return TasksWidgetViewsFactory(applicationContext)
    }
}

private class TasksWidgetViewsFactory(
    private val context: Context
) : RemoteViewsService.RemoteViewsFactory {

    private var items: List<WidgetTaskItem> = emptyList()
    private var darkTheme: Boolean = true
    private var viewMode: String = TasksWidgetStorage.VIEW_DATE

    override fun onCreate() {
        reload()
    }

    override fun onDataSetChanged() {
        reload()
    }

    private fun reload() {
        darkTheme = TasksWidgetStorage.isDarkTheme(context)
        viewMode = TasksWidgetStorage.getViewMode(context)
        val period = TasksWidgetStorage.getPeriod(context)
        items = TasksWidgetStorage.loadFilteredTasks(context, period)
    }

    override fun onDestroy() {
        items = emptyList()
    }

    override fun getCount(): Int = items.size

    override fun getViewAt(position: Int): RemoteViews {
        val item = items.getOrNull(position)
            ?: return RemoteViews(context.packageName, R.layout.widget_task_item_list)

        val stripeRes = when (item.tone) {
            2 -> R.drawable.widget_stripe_done
            1 -> R.drawable.widget_stripe_urgent
            else -> R.drawable.widget_stripe_normal
        }
        val checkBgRes = if (item.isDone) {
            R.drawable.widget_check_done
        } else if (darkTheme) {
            R.drawable.widget_check_unchecked_dark
        } else {
            R.drawable.widget_check_unchecked_light
        }
        val cardBgRes = if (darkTheme) R.drawable.widget_card_dark else R.drawable.widget_card_light
        val titleColor = if (item.isDone) {
            Color.parseColor("#94A3B8")
        } else if (darkTheme) {
            Color.parseColor("#F8FAFC")
        } else {
            Color.parseColor("#0F172A")
        }
        val dueColor = if (item.isOverdue && !item.isDone) {
            Color.parseColor("#F97316")
        } else if (darkTheme) {
            Color.parseColor("#94A3B8")
        } else {
            Color.parseColor("#64748B")
        }
        val toggleFillIn = Intent().apply {
            action = VoiceNoteWidgetProvider.ACTION_TOGGLE_TASK
            putExtra(VoiceNoteWidgetProvider.EXTRA_NOTE_ID, item.id)
        }
        val openFillIn = Intent().apply {
            action = VoiceNoteWidgetProvider.ACTION_OPEN_TASK
            putExtra(VoiceNoteWidgetProvider.EXTRA_NOTE_ID, item.id)
        }

        return if (viewMode == TasksWidgetStorage.VIEW_LIST) {
            val rv = RemoteViews(context.packageName, R.layout.widget_task_item_list)
            rv.setInt(R.id.item_list_root, "setBackgroundResource", cardBgRes)
            rv.setInt(R.id.item_list_stripe, "setBackgroundResource", stripeRes)
            rv.setInt(R.id.item_list_check, "setBackgroundResource", checkBgRes)
            rv.setImageViewResource(
                R.id.item_list_check,
                if (item.isDone) R.drawable.ic_widget_check else android.R.color.transparent
            )
            rv.setTextViewText(R.id.item_list_title, item.title)
            rv.setTextColor(R.id.item_list_title, titleColor)
            val flags = Paint.ANTI_ALIAS_FLAG or if (item.isDone) Paint.STRIKE_THRU_TEXT_FLAG else 0
            rv.setInt(R.id.item_list_title, "setPaintFlags", flags)
            rv.setTextViewText(R.id.item_list_due, item.dueLabel)
            rv.setTextColor(R.id.item_list_due, dueColor)
            rv.setViewVisibility(
                R.id.item_list_due,
                if (item.dueLabel.isBlank()) View.GONE else View.VISIBLE
            )
            rv.setOnClickFillInIntent(R.id.item_list_toggle_area, toggleFillIn)
            rv.setOnClickFillInIntent(R.id.item_list_open_area, openFillIn)
            rv
        } else {
            val rv = RemoteViews(context.packageName, R.layout.widget_task_item_date)
            rv.setInt(R.id.item_card_root, "setBackgroundResource", cardBgRes)
            rv.setInt(R.id.item_stripe, "setBackgroundResource", stripeRes)
            rv.setInt(R.id.item_check, "setBackgroundResource", checkBgRes)
            rv.setImageViewResource(
                R.id.item_check,
                if (item.isDone) R.drawable.ic_widget_check else android.R.color.transparent
            )
            rv.setTextViewText(R.id.item_title, item.title)
            rv.setTextColor(R.id.item_title, titleColor)
            val flags = Paint.ANTI_ALIAS_FLAG or if (item.isDone) Paint.STRIKE_THRU_TEXT_FLAG else 0
            rv.setInt(R.id.item_title, "setPaintFlags", flags)
            rv.setTextViewText(R.id.item_due, item.dueLabel)
            rv.setTextColor(R.id.item_due, dueColor)
            rv.setViewVisibility(
                R.id.item_due,
                if (item.dueLabel.isBlank()) View.GONE else View.VISIBLE
            )
            rv.setOnClickFillInIntent(R.id.item_toggle_area, toggleFillIn)
            rv.setOnClickFillInIntent(R.id.item_open_area, openFillIn)
            rv
        }
    }

    override fun getLoadingView(): RemoteViews? = null
    override fun getViewTypeCount(): Int = 2
    override fun getItemId(position: Int): Long = position.toLong()
    override fun hasStableIds(): Boolean = false
}
