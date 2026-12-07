package app.voicenote

import android.app.Activity
import android.app.KeyguardManager
import android.content.Context
import android.hardware.biometrics.BiometricManager
import android.hardware.biometrics.BiometricPrompt
import android.os.Build
import android.os.CancellationSignal

/**
 * Native framework BiometricPrompt helper compatible directly with `NativeActivity`
 * (API 28+ BiometricPrompt + API 30+ Device Credential authenticators, zero extra Gradle deps).
 */
object AndroidBiometricHelper {

    fun authenticate(
        activity: Activity,
        title: String,
        subtitle: String,
        onSuccess: () -> Unit,
        onFailure: (String) -> Unit
    ) {
        activity.runOnUiThread {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                try {
                    val builder = BiometricPrompt.Builder(activity)
                        .setTitle(title)
                        .setSubtitle(subtitle)

                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                        builder.setAllowedAuthenticators(
                            BiometricManager.Authenticators.BIOMETRIC_STRONG or
                                BiometricManager.Authenticators.BIOMETRIC_WEAK or
                                BiometricManager.Authenticators.DEVICE_CREDENTIAL
                        )
                    } else if (Build.VERSION.SDK_INT == Build.VERSION_CODES.Q) {
                        @Suppress("DEPRECATION")
                        builder.setDeviceCredentialAllowed(true)
                    } else {
                        builder.setNegativeButton("Отмена", activity.mainExecutor) { _, _ ->
                            onFailure("Отменено пользователем")
                        }
                    }

                    val prompt = builder.build()
                    val cancel = CancellationSignal()
                    prompt.authenticate(
                        cancel,
                        activity.mainExecutor,
                        object : BiometricPrompt.AuthenticationCallback() {
                            override fun onAuthenticationSucceeded(
                                result: BiometricPrompt.AuthenticationResult?
                            ) {
                                onSuccess()
                            }

                            override fun onAuthenticationError(
                                errorCode: Int,
                                errString: CharSequence?
                            ) {
                                onFailure(errString?.toString() ?: "Ошибка биометрии ($errorCode)")
                            }
                        }
                    )
                } catch (e: Exception) {
                    onFailure(e.message ?: "Биометрия недоступна")
                }
            } else {
                val km = activity.getSystemService(Context.KEYGUARD_SERVICE) as? KeyguardManager
                if (km == null || !km.isDeviceSecure) {
                    onSuccess()
                } else {
                    onFailure("Биометрическая разблокировка требует Android 9+ (введите мастер-пароль)")
                }
            }
        }
    }
}
