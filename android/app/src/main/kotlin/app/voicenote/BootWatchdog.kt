package app.voicenote

import android.app.ActivityManager
import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import android.util.Log
import java.io.File
import java.io.FileInputStream
import java.io.FileOutputStream
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.Properties

/**
 * Process-safe, synchronously flushed startup watchdog and diagnostic collector.
 * Stored in `filesDir` (always accessible across `:app` and `:diag` without Scoped Storage issues).
 */
object BootWatchdog {

    const val EXTRA_BOOT_ARMED = "app.voicenote.EXTRA_BOOT_ARMED"
    const val EXTRA_DIAG_ERROR = "app.voicenote.EXTRA_DIAG_ERROR"

    const val STATUS_IDLE = "IDLE"
    const val STATUS_BOOTING = "BOOTING"
    const val STATUS_RUNNING = "RUNNING"
    const val STATUS_FAILED = "FAILED"

    private const val TAG = "VoiceNote"
    private const val STATE_FILE = "boot_guard_state.properties"
    private const val BOOT_LOG_FILE = "voicenote_boot.log"
    private const val MAX_LOG_BYTES = 65_536L
    private const val KEEP_LOG_TAIL_BYTES = 24_576

    private val lock = Any()

    data class BootState(
        val status: String = STATUS_IDLE,
        val stage: String = "",
        val error: String = "",
        val softwareMode: Boolean = false,
        val bootAttempts: Int = 0,
        val updatedAt: String = ""
    )

    fun readState(context: Context): BootState = synchronized(lock) {
        readStateUnlocked(context)
    }

    fun shouldOpenDiagnosticsOnLaunch(context: Context): Boolean = synchronized(lock) {
        val st = readStateUnlocked(context)
        st.status == STATUS_BOOTING || st.status == STATUS_FAILED
    }

    fun isSoftwareModeEnabled(context: Context): Boolean = synchronized(lock) {
        readStateUnlocked(context).softwareMode
    }

    fun beginBoot(context: Context) {
        synchronized(lock) {
            val prev = readStateUnlocked(context)
            val next = prev.copy(
                status = STATUS_BOOTING,
                stage = "LauncherActivity -> запуск MainActivity",
                error = "",
                bootAttempts = prev.bootAttempts + 1,
                updatedAt = nowIso()
            )
            writeStateUnlocked(context, next)
            appendBootLogUnlocked(
                context,
                "--- BOOT ATTEMPT #${next.bootAttempts} (software=${next.softwareMode}) ---"
            )
        }
    }

    fun ensureBootArmedIfDirectEntry(context: Context) {
        synchronized(lock) {
            val prev = readStateUnlocked(context)
            if (prev.status != STATUS_BOOTING) {
                val next = prev.copy(
                    status = STATUS_BOOTING,
                    stage = "MainActivity (прямой вход)",
                    error = "",
                    bootAttempts = prev.bootAttempts + 1,
                    updatedAt = nowIso()
                )
                writeStateUnlocked(context, next)
                appendBootLogUnlocked(
                    context,
                    "--- DIRECT BOOT #${next.bootAttempts} (software=${next.softwareMode}) ---"
                )
            }
        }
    }

    fun prepareRetry(context: Context, softwareMode: Boolean) {
        synchronized(lock) {
            val prev = readStateUnlocked(context)
            val next = prev.copy(
                status = STATUS_BOOTING,
                stage = if (softwareMode) {
                    "Повторный запуск (Software-рендерер)"
                } else {
                    "Повторный запуск (стандартный)"
                },
                error = "",
                softwareMode = softwareMode,
                bootAttempts = prev.bootAttempts + 1,
                updatedAt = nowIso()
            )
            writeStateUnlocked(context, next)
            appendBootLogUnlocked(
                context,
                "--- RETRY ATTEMPT #${next.bootAttempts} (software=$softwareMode) ---"
            )
        }
    }

    fun recordStage(context: Context, stage: String) {
        Log.i(TAG, stage)
        synchronized(lock) {
            val prev = readStateUnlocked(context)
            if (prev.status == STATUS_BOOTING || prev.status == STATUS_IDLE) {
                writeStateUnlocked(
                    context,
                    prev.copy(stage = stage, updatedAt = nowIso())
                )
            }
            appendBootLogUnlocked(context, stage)
        }
    }

    fun markRunning(context: Context) {
        Log.i(TAG, "boot: UI event loop active -> RUNNING")
        synchronized(lock) {
            val prev = readStateUnlocked(context)
            writeStateUnlocked(
                context,
                prev.copy(
                    status = STATUS_RUNNING,
                    stage = "UI запущен и отвечает",
                    error = "",
                    bootAttempts = 0,
                    updatedAt = nowIso()
                )
            )
            appendBootLogUnlocked(context, "boot: MARKED RUNNING (UI loop alive)")
        }
    }

    fun markFailed(context: Context, errorMessage: String) {
        Log.e(TAG, "boot FAILED: $errorMessage")
        synchronized(lock) {
            val prev = readStateUnlocked(context)
            writeStateUnlocked(
                context,
                prev.copy(
                    status = STATUS_FAILED,
                    error = errorMessage.take(2048),
                    updatedAt = nowIso()
                )
            )
            appendBootLogUnlocked(context, "STARTUP FAILED: $errorMessage")
        }
    }

    fun appendBootLog(context: Context, message: String) {
        Log.i(TAG, message)
        synchronized(lock) {
            appendBootLogUnlocked(context, message)
        }
    }

    fun clearLogs(context: Context) {
        synchronized(lock) {
            writeStateUnlocked(context, BootState(status = STATUS_IDLE, updatedAt = nowIso()))
            val appCtx = context.applicationContext ?: context
            listOfNotNull(
                File(appCtx.filesDir, BOOT_LOG_FILE),
                appCtx.getExternalFilesDir(null)?.let { File(it, BOOT_LOG_FILE) },
                File(File(appCtx.filesDir, "voicenote"), "crash.log")
            ).forEach { file ->
                try {
                    if (file.exists()) file.writeText("")
                } catch (_: Exception) {
                }
            }
        }
    }

    fun buildFullDiagnosticReport(context: Context): String = synchronized(lock) {
        val appCtx = context.applicationContext ?: context
        val st = readStateUnlocked(appCtx)
        val sb = StringBuilder(4096)

        sb.appendLine("=== VoiceNote Android Startup Diagnostics ===")
        sb.appendLine("Generated: ${nowIso()}")

        val pkgInfo = readPackageInfo(appCtx)
        val verName = pkgInfo?.versionName ?: "?"
        val verCode = pkgInfo?.let { readVersionCode(it) } ?: -1L
        sb.appendLine("App: ${appCtx.packageName} v$verName (code=$verCode)")
        sb.appendLine("Device: ${Build.MANUFACTURER} ${Build.MODEL} (${Build.DEVICE})")
        sb.appendLine("Android: ${Build.VERSION.RELEASE} (SDK ${Build.VERSION.SDK_INT})")
        sb.appendLine("ABIs: ${Build.SUPPORTED_ABIS.joinToString(", ")}")

        val memInfo = ActivityManager.MemoryInfo()
        val am = appCtx.getSystemService(Context.ACTIVITY_SERVICE) as? ActivityManager
        if (am != null) {
            am.getMemoryInfo(memInfo)
            val availMb = memInfo.availMem / (1024L * 1024L)
            val totalMb = memInfo.totalMem / (1024L * 1024L)
            sb.appendLine("RAM: avail=${availMb}MB / total=${totalMb}MB (lowMemory=${memInfo.lowMemory})")
        }

        val nativeDirPath = appCtx.applicationInfo?.nativeLibraryDir.orEmpty()
        sb.appendLine("nativeLibraryDir: $nativeDirPath")
        val nativeFiles = File(nativeDirPath).listFiles()
        if (nativeFiles.isNullOrEmpty()) {
            sb.appendLine("  (empty on disk; expected with extractNativeLibs=false)")
        } else {
            nativeFiles.sortedBy { it.name }.forEach { f ->
                sb.appendLine("  - ${f.name} (${f.length()} bytes)")
            }
        }
        val apkPath = appCtx.applicationInfo?.sourceDir.orEmpty()
        if (apkPath.isNotBlank()) {
            sb.appendLine("APK lib/ entries:")
            try {
                java.util.zip.ZipFile(apkPath).use { zip ->
                    val libs = zip.entries().asSequence()
                        .filter { it.name.startsWith("lib/") && it.name.endsWith(".so") }
                        .sortedBy { it.name }
                        .toList()
                    if (libs.isEmpty()) {
                        sb.appendLine("  (NO .so libraries packed in APK!)")
                    } else {
                        libs.forEach { e -> sb.appendLine("  - ${e.name} (${e.size} bytes)") }
                    }
                }
            } catch (err: Exception) {
                sb.appendLine("  (APK inspect failed: ${err.message})")
            }
        }

        sb.appendLine("filesDir: ${appCtx.filesDir.absolutePath} (writable=${appCtx.filesDir.canWrite()})")
        val extDir = appCtx.getExternalFilesDir(null)
        sb.appendLine("externalFilesDir: ${extDir?.absolutePath ?: "null"} (writable=${extDir?.canWrite() == true})")

        sb.appendLine()
        sb.appendLine("--- Boot Watchdog State ---")
        sb.appendLine("status=${st.status}")
        sb.appendLine("stage=${st.stage}")
        sb.appendLine("softwareMode=${st.softwareMode}")
        sb.appendLine("bootAttempts=${st.bootAttempts}")
        sb.appendLine("updatedAt=${st.updatedAt}")
        if (st.error.isNotBlank()) {
            sb.appendLine("error=${st.error}")
        }

        sb.appendLine()
        sb.appendLine("--- voicenote_boot.log ---")
        val internalLog = File(appCtx.filesDir, BOOT_LOG_FILE)
        val extLog = extDir?.let { File(it, BOOT_LOG_FILE) }
        val logText = when {
            internalLog.exists() && internalLog.length() > 0 -> safeReadTail(internalLog, 32_768)
            extLog != null && extLog.exists() && extLog.length() > 0 -> safeReadTail(extLog, 32_768)
            else -> "(empty — native code has not written checkpoints yet)"
        }
        sb.appendLine(logText.trimEnd())

        val crashFile = File(File(appCtx.filesDir, "voicenote"), "crash.log")
        if (crashFile.exists() && crashFile.length() > 0) {
            sb.appendLine()
            sb.appendLine("--- crash.log (tail) ---")
            sb.appendLine(safeReadTail(crashFile, 12_288).trimEnd())
        }
        sb.toString()
    }

    @Suppress("DEPRECATION")
    private fun readVersionCode(pkgInfo: android.content.pm.PackageInfo): Long =
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) pkgInfo.longVersionCode else pkgInfo.versionCode.toLong()

    private fun readPackageInfo(ctx: Context) = try {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            ctx.packageManager.getPackageInfo(ctx.packageName, PackageManager.PackageInfoFlags.of(0))
        } else {
            @Suppress("DEPRECATION")
            ctx.packageManager.getPackageInfo(ctx.packageName, 0)
        }
    } catch (_: Exception) {
        null
    }

    private fun readStateUnlocked(context: Context): BootState {
        val appCtx = context.applicationContext ?: context
        val file = File(appCtx.filesDir, STATE_FILE)
        if (!file.exists()) return BootState()
        return try {
            val props = Properties()
            FileInputStream(file).use { props.load(it) }
            BootState(
                status = props.getProperty("status", STATUS_IDLE),
                stage = props.getProperty("stage", ""),
                error = props.getProperty("error", ""),
                softwareMode = props.getProperty("software_mode", "false") == "true",
                bootAttempts = props.getProperty("boot_attempts", "0").toIntOrNull() ?: 0,
                updatedAt = props.getProperty("updated_at", "")
            )
        } catch (_: Exception) {
            BootState()
        }
    }

    private fun writeStateUnlocked(context: Context, state: BootState) {
        val appCtx = context.applicationContext ?: context
        val dir = appCtx.filesDir.apply { mkdirs() }
        val target = File(dir, STATE_FILE)
        val tmp = File(dir, "$STATE_FILE.tmp")
        val props = Properties().apply {
            setProperty("status", state.status)
            setProperty("stage", state.stage)
            setProperty("error", state.error)
            setProperty("software_mode", state.softwareMode.toString())
            setProperty("boot_attempts", state.bootAttempts.toString())
            setProperty("updated_at", state.updatedAt)
        }
        try {
            FileOutputStream(tmp).use { fos ->
                props.store(fos, "VoiceNote Boot Watchdog")
                fos.flush()
                fos.fd.sync()
            }
            if (!tmp.renameTo(target)) {
                tmp.copyTo(target, overwrite = true)
                tmp.delete()
            }
        } catch (_: Exception) {
        }
    }

    private fun appendBootLogUnlocked(context: Context, message: String) {
        val appCtx = context.applicationContext ?: context
        val line = "[${nowTimestamp()}] $message\n".toByteArray(Charsets.UTF_8)
        appendSynced(File(appCtx.filesDir.apply { mkdirs() }, BOOT_LOG_FILE), line)
        appCtx.getExternalFilesDir(null)?.let { extDir ->
            if (extDir.exists() || extDir.mkdirs()) {
                appendSynced(File(extDir, BOOT_LOG_FILE), line)
            }
        }
    }

    private fun appendSynced(file: File, bytes: ByteArray) {
        try {
            if (file.exists() && file.length() > MAX_LOG_BYTES) {
                val tail = safeReadTail(file, KEEP_LOG_TAIL_BYTES)
                FileOutputStream(file, false).use { fos ->
                    fos.write("[...earlier boot log lines trimmed...]\n".toByteArray(Charsets.UTF_8))
                    fos.write(tail.toByteArray(Charsets.UTF_8))
                    fos.flush()
                    fos.fd.sync()
                }
            }
            FileOutputStream(file, true).use { fos ->
                fos.write(bytes)
                fos.flush()
                fos.fd.sync()
            }
        } catch (_: Exception) {
        }
    }

    private fun safeReadTail(file: File, maxBytes: Int): String {
        return try {
            val len = file.length()
            val start = (len - maxBytes).coerceAtLeast(0L)
            FileInputStream(file).use { fis ->
                if (start > 0) fis.skip(start)
                val buf = fis.readBytes()
                String(buf, Charsets.UTF_8)
            }
        } catch (_: Exception) {
            ""
        }
    }

    private fun nowTimestamp(): String =
        SimpleDateFormat("yyyy-MM-dd HH:mm:ss.SSS", Locale.US).format(Date())

    private fun nowIso(): String =
        SimpleDateFormat("yyyy-MM-dd'T'HH:mm:ss", Locale.US).format(Date())
}
