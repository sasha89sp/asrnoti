package app.voicenote

import android.content.Context
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.util.Calendar

data class WidgetTaskItem(
    val id: String,
    val title: String,
    val dueMs: Long?,
    val dueLabel: String,
    val isDone: Boolean,
    val isOverdue: Boolean,
    val priority: Int,
    val tone: Int
)

object TasksWidgetStorage {
    private const val PREFS_NAME = "voicenote_tasks_widget_prefs"
    private const val KEY_PERIOD = "period"
    private const val KEY_VIEW_MODE = "view_mode"
    private const val KEY_DARK_THEME = "dark_theme"

    const val PERIOD_TODAY = "today"
    const val PERIOD_7D = "7d"
    const val PERIOD_30D = "30d"
    const val PERIOD_ALL = "all"

    const val VIEW_DATE = "date"
    const val VIEW_LIST = "list"

    fun dataRoot(context: Context): File = File(context.filesDir, "voicenote")

    private fun snapshotFile(context: Context): File = File(dataRoot(context), "tasks_widget_state.json")
    private fun pendingTogglesFile(context: Context): File = File(dataRoot(context), "widget_pending_toggles.json")
    private fun pendingTasksFile(context: Context): File = File(dataRoot(context), "widget_pending_tasks.json")

    fun getPeriod(context: Context): String =
        context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .getString(KEY_PERIOD, PERIOD_TODAY) ?: PERIOD_TODAY

    fun setPeriod(context: Context, period: String) {
        val valid = when (period) {
            PERIOD_TODAY, PERIOD_7D, PERIOD_30D, PERIOD_ALL -> period
            else -> PERIOD_TODAY
        }
        context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .edit().putString(KEY_PERIOD, valid).apply()
    }

    fun getViewMode(context: Context): String =
        context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .getString(KEY_VIEW_MODE, VIEW_DATE) ?: VIEW_DATE

    fun toggleViewMode(context: Context): String {
        val next = if (getViewMode(context) == VIEW_LIST) VIEW_DATE else VIEW_LIST
        context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .edit().putString(KEY_VIEW_MODE, next).apply()
        return next
    }

    fun isDarkTheme(context: Context): Boolean =
        context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .getBoolean(KEY_DARK_THEME, true)

    fun toggleDarkTheme(context: Context): Boolean {
        val next = !isDarkTheme(context)
        context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .edit().putBoolean(KEY_DARK_THEME, next).apply()
        return next
    }

    fun loadAllTasks(context: Context): MutableList<WidgetTaskItem> {
        val file = snapshotFile(context)
        if (!file.exists()) return mutableListOf()
        return try {
            val root = JSONObject(file.readText(Charsets.UTF_8))
            val arr = root.optJSONArray("tasks") ?: JSONArray()
            val list = ArrayList<WidgetTaskItem>(arr.length())
            for (i in 0 until arr.length()) {
                val obj = arr.optJSONObject(i) ?: continue
                val dueVal = if (obj.isNull("due_ms")) null else obj.optLong("due_ms")
                list.add(
                    WidgetTaskItem(
                        id = obj.optString("id"),
                        title = obj.optString("title"),
                        dueMs = dueVal,
                        dueLabel = obj.optString("due_label"),
                        isDone = obj.optBoolean("is_done", false),
                        isOverdue = obj.optBoolean("is_overdue", false),
                        priority = obj.optInt("priority", 0),
                        tone = obj.optInt("tone", 0)
                    )
                )
            }
            list
        } catch (_: Exception) {
            mutableListOf()
        }
    }

    fun loadFilteredTasks(context: Context, period: String): List<WidgetTaskItem> {
        val all = loadAllTasks(context)
        val cal = Calendar.getInstance().apply {
            set(Calendar.HOUR_OF_DAY, 23)
            set(Calendar.MINUTE, 59)
            set(Calendar.SECOND, 59)
            set(Calendar.MILLISECOND, 999)
        }
        val endTodayMs = cal.timeInMillis
        val horizonMs: Long? = when (period) {
            PERIOD_TODAY -> endTodayMs
            PERIOD_7D -> endTodayMs + 6L * 86_400_000L
            PERIOD_30D -> endTodayMs + 29L * 86_400_000L
            else -> null
        }
        return all.filter { item ->
            horizonMs == null || (item.dueMs != null && item.dueMs <= horizonMs)
        }.sortedWith(
            compareBy<WidgetTaskItem> { it.isDone }
                .thenBy { it.dueMs ?: Long.MAX_VALUE }
                .thenByDescending { it.priority }
        )
    }

    fun recordToggleOptimistic(context: Context, noteId: String, recordPending: Boolean = true) {
        if (noteId.isBlank()) return
        val dir = dataRoot(context).apply { mkdirs() }
        val snap = snapshotFile(context)
        if (snap.exists()) {
            try {
                val root = JSONObject(snap.readText(Charsets.UTF_8))
                val arr = root.optJSONArray("tasks") ?: JSONArray()
                for (i in 0 until arr.length()) {
                    val obj = arr.optJSONObject(i) ?: continue
                    if (obj.optString("id") == noteId) {
                        val nextDone = !obj.optBoolean("is_done", false)
                        obj.put("is_done", nextDone)
                        val overdue = obj.optBoolean("is_overdue", false)
                        val prio = obj.optInt("priority", 0)
                        obj.put("tone", if (nextDone) 2 else if (overdue || prio >= 2) 1 else 0)
                        break
                    }
                }
                writeAtomic(snap, root.toString())
            } catch (_: Exception) {
            }
        }
        if (!recordPending) return
        val qFile = File(dir, pendingTogglesFile(context).name)
        val arr = try {
            if (qFile.exists()) JSONArray(qFile.readText(Charsets.UTF_8)) else JSONArray()
        } catch (_: Exception) {
            JSONArray()
        }
        arr.put(noteId)
        writeAtomic(qFile, arr.toString())
    }

    fun recordQuickTaskOptimistic(
        context: Context,
        title: String,
        duePreset: String,
        recordPending: Boolean = true
    ) {
        val trimmed = title.trim()
        if (trimmed.isEmpty()) return
        val dir = dataRoot(context).apply { mkdirs() }
        val nowMs = System.currentTimeMillis()
        val (dueMs, dueLabel) = computePresetDue(duePreset)

        val snap = snapshotFile(context)
        val root = try {
            if (snap.exists()) JSONObject(snap.readText(Charsets.UTF_8)) else JSONObject()
        } catch (_: Exception) {
            JSONObject()
        }
        val arr = root.optJSONArray("tasks") ?: JSONArray()
        val item = JSONObject().apply {
            put("id", "pending_$nowMs")
            put("title", trimmed)
            if (dueMs != null) put("due_ms", dueMs) else put("due_ms", JSONObject.NULL)
            put("due_label", dueLabel)
            put("is_done", false)
            put("is_overdue", false)
            put("priority", 0)
            put("tone", 0)
        }
        arr.put(item)
        root.put("updated_at_ms", nowMs)
        root.put("tasks", arr)
        writeAtomic(snap, root.toString())
        if (!recordPending) return

        val qFile = File(dir, pendingTasksFile(context).name)
        val pending = try {
            if (qFile.exists()) JSONArray(qFile.readText(Charsets.UTF_8)) else JSONArray()
        } catch (_: Exception) {
            JSONArray()
        }
        pending.put(
            JSONObject().apply {
                put("title", trimmed)
                put("due_preset", duePreset)
                put("created_at_ms", nowMs)
            }
        )
        writeAtomic(qFile, pending.toString())
    }

    private fun computePresetDue(preset: String): Pair<Long?, String> {
        val cal = Calendar.getInstance()
        return when (preset) {
            "today" -> {
                cal.set(Calendar.HOUR_OF_DAY, 18)
                cal.set(Calendar.MINUTE, 0)
                cal.set(Calendar.SECOND, 0)
                cal.set(Calendar.MILLISECOND, 0)
                cal.timeInMillis to "Сегодня · 18:00"
            }
            "tomorrow" -> {
                cal.add(Calendar.DAY_OF_YEAR, 1)
                cal.set(Calendar.HOUR_OF_DAY, 9)
                cal.set(Calendar.MINUTE, 0)
                cal.set(Calendar.SECOND, 0)
                cal.set(Calendar.MILLISECOND, 0)
                cal.timeInMillis to "Завтра · 09:00"
            }
            else -> null to ""
        }
    }

    private fun writeAtomic(target: File, content: String) {
        val tmp = File(target.parentFile, "${target.name}.tmp")
        tmp.writeText(content, Charsets.UTF_8)
        if (!tmp.renameTo(target)) {
            target.writeText(content, Charsets.UTF_8)
            tmp.delete()
        }
    }
}
