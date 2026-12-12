package app.voicenote

import android.app.Activity
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.os.Bundle
import android.view.Gravity
import android.view.View
import android.widget.Button
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import android.widget.Toast

/**
 * Isolated pure-Kotlin startup diagnostics screen (`android:process=":diag"`).
 * Never loads `libvoicenote_app.so`, so it reliably opens even after SIGSEGV / linker / EGL crashes
 * and lets the user copy/share the boot report or retry in Software renderer mode.
 */
class StartupDiagnosticsActivity : Activity() {

    companion object {
        fun launch(context: Context, errorSummary: String?) {
            val intent = Intent(context, StartupDiagnosticsActivity::class.java).apply {
                addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP)
                if (!errorSummary.isNullOrBlank()) {
                    putExtra(BootWatchdog.EXTRA_DIAG_ERROR, errorSummary)
                }
            }
            context.startActivity(intent)
        }
    }

    private lateinit var summaryTextView: TextView
    private lateinit var reportTextView: TextView
    private var currentReport: String = ""

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        buildUi()
        refreshReport(intent?.getStringExtra(BootWatchdog.EXTRA_DIAG_ERROR))
    }

    override fun onNewIntent(intent: Intent?) {
        super.onNewIntent(intent)
        setIntent(intent)
        refreshReport(intent?.getStringExtra(BootWatchdog.EXTRA_DIAG_ERROR))
    }

    private fun buildUi() {
        val root = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(Color.parseColor("#121215"))
            setPadding(dp(16), dp(20), dp(16), dp(16))
        }

        val title = TextView(this).apply {
            text = getString(R.string.diag_activity_title)
            textSize = 20f
            setTypeface(null, Typeface.BOLD)
            setTextColor(Color.parseColor("#F4F4F6"))
        }
        root.addView(title)

        val subtitle = TextView(this).apply {
            text = "Изолированный экран диагностики (без нативной библиотеки)"
            textSize = 12f
            setTextColor(Color.parseColor("#9CA3AF"))
            setPadding(0, dp(2), 0, dp(10))
        }
        root.addView(subtitle)

        summaryTextView = TextView(this).apply {
            textSize = 13f
            setTextColor(Color.parseColor("#FCA5A5"))
            setTextIsSelectable(true)
            background = cardDrawable("#2A1619", "#7F1D1D")
            setPadding(dp(12), dp(10), dp(12), dp(10))
        }
        root.addView(summaryTextView, LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT,
            LinearLayout.LayoutParams.WRAP_CONTENT
        ).apply { bottomMargin = dp(10) })

        val row1 = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        row1.addView(makeBtn("Скопировать лог", "#2563EB", true) { copyReport() }, weightedParams(rightMargin = dp(6)))
        row1.addView(makeBtn("Поделиться", "#26262C", false) { shareReport() }, weightedParams(leftMargin = dp(6)))
        root.addView(row1, rowParams())

        val row2 = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        row2.addView(
            makeBtn("Запуск (Software)", "#1D4ED8", false) { retryLaunch(software = true) },
            weightedParams(rightMargin = dp(6))
        )
        row2.addView(
            makeBtn("Повторить запуск", "#26262C", false) { retryLaunch(software = false) },
            weightedParams(leftMargin = dp(6))
        )
        root.addView(row2, rowParams())

        val row3 = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        row3.addView(makeBtn("Очистить логи", "#26262C", false) {
            BootWatchdog.clearLogs(this)
            refreshReport(null)
            Toast.makeText(this, "Логи запуска очищены", Toast.LENGTH_SHORT).show()
        }, weightedParams(rightMargin = dp(6)))
        row3.addView(makeBtn("Закрыть", "#1C1C20", false) { finish() }, weightedParams(leftMargin = dp(6)))
        root.addView(row3, rowParams(bottom = dp(10)))

        val scroll = ScrollView(this).apply {
            background = cardDrawable("#1C1C20", "#2E2E36")
            setPadding(dp(10), dp(10), dp(10), dp(10))
        }
        reportTextView = TextView(this).apply {
            textSize = 11.5f
            typeface = Typeface.MONOSPACE
            setTextColor(Color.parseColor("#E5E7EB"))
            setTextIsSelectable(true)
        }
        scroll.addView(reportTextView)
        root.addView(scroll, LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT,
            0,
            1f
        ))

        setContentView(root)
    }

    private fun refreshReport(explicitError: String?) {
        val st = BootWatchdog.readState(this)
        val summary = when {
            !explicitError.isNullOrBlank() -> explicitError
            st.error.isNotBlank() -> st.error
            st.status == BootWatchdog.STATUS_BOOTING ->
                "Запуск оборвался на этапе: «${st.stage.ifBlank { "неизвестно" }}». Возможен нативный сбой (SIGSEGV / OpenGL / нехватка стека)."
            else -> "Последний статус: ${st.status}. Нажмите «Скопировать лог», чтобы отправить отчёт."
        }
        summaryTextView.text = summary
        currentReport = BootWatchdog.buildFullDiagnosticReport(this)
        reportTextView.text = currentReport
    }

    private fun copyReport() {
        try {
            val cm = getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
            cm?.setPrimaryClip(ClipData.newPlainText("VoiceNote Boot Diagnostics", currentReport))
            Toast.makeText(this, "Диагностический лог скопирован в буфер", Toast.LENGTH_SHORT).show()
        } catch (err: Exception) {
            Toast.makeText(this, "Ошибка копирования: ${err.message}", Toast.LENGTH_SHORT).show()
        }
    }

    private fun shareReport() {
        try {
            val send = Intent(Intent.ACTION_SEND).apply {
                type = "text/plain"
                putExtra(Intent.EXTRA_SUBJECT, "VoiceNote Android Boot Diagnostics")
                putExtra(Intent.EXTRA_TEXT, currentReport)
            }
            startActivity(Intent.createChooser(send, "Отправить диагностику"))
        } catch (err: Exception) {
            Toast.makeText(this, "Не удалось открыть Поделиться: ${err.message}", Toast.LENGTH_SHORT).show()
        }
    }

    private fun retryLaunch(software: Boolean) {
        BootWatchdog.prepareRetry(this, software)
        val mainIntent = Intent(this, MainActivity::class.java).apply {
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK)
            putExtra(BootWatchdog.EXTRA_BOOT_ARMED, true)
        }
        startActivity(mainIntent)
        finish()
    }

    private fun makeBtn(label: String, bgHex: String, bold: Boolean, onClick: () -> Unit): Button {
        return Button(this).apply {
            text = label
            isAllCaps = false
            textSize = 13f
            if (bold) setTypeface(null, Typeface.BOLD)
            setTextColor(Color.WHITE)
            gravity = Gravity.CENTER
            minHeight = dp(42)
            background = cardDrawable(bgHex, "#3F3F46")
            setOnClickListener { onClick() }
        }
    }

    private fun cardDrawable(fillHex: String, strokeHex: String): GradientDrawable =
        GradientDrawable().apply {
            setColor(Color.parseColor(fillHex))
            setStroke(dp(1), Color.parseColor(strokeHex))
            cornerRadius = dp(8).toFloat()
        }

    private fun weightedParams(leftMargin: Int = 0, rightMargin: Int = 0) =
        LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply {
            this.leftMargin = leftMargin
            this.rightMargin = rightMargin
        }

    private fun rowParams(bottom: Int = dp(8)) =
        LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT,
            LinearLayout.LayoutParams.WRAP_CONTENT
        ).apply { bottomMargin = bottom }

    private fun dp(v: Int): Int = (v * resources.displayMetrics.density).toInt().coerceAtLeast(1)
}
