package app.voicenote

import android.app.Activity
import android.content.Intent
import android.os.Bundle

/**
 * Pure-Kotlin launcher trampoline (never calls `System.loadLibrary("voicenote_app")`).
 * Inspects `BootWatchdog` state before touching `NativeActivity`: if the previous launch
 * failed or aborted mid-boot (e.g. SIGSEGV / OpenGL / stack overflow), routes directly
 * to `StartupDiagnosticsActivity` in the isolated `:diag` process.
 */
class LauncherActivity : Activity() {

    companion object {
        const val ACTION_OPEN_DIAGNOSTICS = "app.voicenote.action.OPEN_DIAGNOSTICS"
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        if (intent?.action == ACTION_OPEN_DIAGNOSTICS) {
            StartupDiagnosticsActivity.launch(this, null)
            finish()
            return
        }

        if (BootWatchdog.shouldOpenDiagnosticsOnLaunch(this)) {
            val st = BootWatchdog.readState(this)
            val summary = if (st.error.isNotBlank()) {
                st.error
            } else {
                "Предыдущий запуск оборвался на этапе: «${st.stage.ifBlank { "инициализация" }}» (вероятно, нативный сбой SIGSEGV / EGL / стек)."
            }
            StartupDiagnosticsActivity.launch(this, summary)
            finish()
            return
        }

        BootWatchdog.beginBoot(this)
        val mainIntent = Intent(this, MainActivity::class.java).apply {
            putExtra(BootWatchdog.EXTRA_BOOT_ARMED, true)
            intent?.data?.let { setDataAndType(it, intent?.type) }
            intent?.extras?.let { putExtras(it) }
        }
        try {
            startActivity(mainIntent)
        } catch (err: Throwable) {
            val msg = "Не удалось открыть MainActivity: ${err.javaClass.simpleName}: ${err.message}"
            BootWatchdog.markFailed(this, msg)
            StartupDiagnosticsActivity.launch(this, msg)
        }
        finish()
    }
}
