package app.voicenote

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.provider.Settings
import android.util.Log
import androidx.core.content.FileProvider
import java.io.File

/**
 * Installs downloaded & SHA-256 verified APK updates in-place using Android FileProvider
 * (`applicationId = "app.asrq"`, authority `"app.asrq.fileprovider"`).
 */
object ApkUpdateInstaller {

    private const val TAG = "AsrQ"
    private const val FILE_PROVIDER_AUTHORITY = "app.asrq.fileprovider"

    fun installApk(context: Context, rawPath: String): String {
        val src = File(rawPath)
        if (!src.exists() || !src.isFile || src.length() < 1024L) {
            return "ERR:Файл обновления APK не найден или повреждён"
        }

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val canInstall = try {
                context.packageManager.canRequestPackageInstalls()
            } catch (_: Exception) {
                false
            }
            if (!canInstall) {
                try {
                    val permIntent = Intent(
                        Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                        Uri.parse("package:${context.packageName}")
                    ).apply {
                        addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                    }
                    context.startActivity(permIntent)
                    return "PERM:Разрешите установку пакетов для AsrQ в настройках Android и нажмите «Обновить» снова"
                } catch (err: Exception) {
                    return "ERR:Не удалось открыть разрешение установки APK: ${err.message}"
                }
            }
        }

        val updatesDir = File(context.cacheDir, "updates").apply { mkdirs() }
        val stagedApk = File(updatesDir, "AsrQ-update.apk")
        try {
            if (src.canonicalPath != stagedApk.canonicalPath) {
                src.copyTo(stagedApk, overwrite = true)
            }
        } catch (err: Exception) {
            Log.e(TAG, "Failed to stage APK into cache/updates", err)
            return "ERR:Не удалось подготовить APK для установки: ${err.message}"
        }

        return try {
            val contentUri = FileProvider.getUriForFile(context, FILE_PROVIDER_AUTHORITY, stagedApk)
            val installIntent = Intent(Intent.ACTION_VIEW).apply {
                setDataAndType(contentUri, "application/vnd.android.package-archive")
                addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_GRANT_READ_URI_PERMISSION)
            }
            context.startActivity(installIntent)
            "OK"
        } catch (err: Exception) {
            Log.e(TAG, "Failed to start APK package installer", err)
            "ERR:Не удалось запустить установщик Android: ${err.message}"
        }
    }
}
