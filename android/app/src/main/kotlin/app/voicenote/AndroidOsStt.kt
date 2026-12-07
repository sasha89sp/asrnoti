package app.voicenote

import android.content.Context
import android.content.Intent
import android.media.AudioFormat
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.ParcelFileDescriptor
import android.speech.RecognitionListener
import android.speech.RecognizerIntent
import android.speech.SpeechRecognizer
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicReference

/**
 * On-device Android `SpeechRecognizer` bridge (API 33+ `EXTRA_AUDIO_SOURCE` PCM pipe).
 * Returns plain recognized UTF-8 text, or `"ERR:<message>"` on failure.
 */
object AndroidOsStt {

    fun transcribeWav(context: Context, wavBytes: ByteArray, langHint: String): String {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) {
            return "ERR:Офлайн-распознавание аудиофайла через Android SpeechRecognizer доступно на Android 13+ (API 33). Используйте Gemini API."
        }
        val parsed = parseWavPcm(wavBytes)
            ?: return "ERR:Некорректный WAV PCM16 буфер для Android SpeechRecognizer."

        val latch = CountDownLatch(1)
        val resultRef = AtomicReference<String?>(null)
        val errorRef = AtomicReference<String?>(null)
        val recognizerRef = AtomicReference<SpeechRecognizer?>(null)
        val mainHandler = Handler(Looper.getMainLooper())

        val pipe = try {
            ParcelFileDescriptor.createPipe()
        } catch (e: Exception) {
            return "ERR:Не удалось создать аудио-канал Android STT: ${e.message}"
        }
        val readFd = pipe[0]
        val writeFd = pipe[1]

        val langTag = when {
            langHint.startsWith("en", ignoreCase = true) -> "en-US"
            langHint.startsWith("ru", ignoreCase = true) -> "ru-RU"
            langHint.isNotBlank() -> langHint
            else -> "ru-RU"
        }

        mainHandler.post {
            try {
                val recognizer = if (SpeechRecognizer.isOnDeviceRecognitionAvailable(context)) {
                    SpeechRecognizer.createOnDeviceSpeechRecognizer(context)
                } else {
                    SpeechRecognizer.createSpeechRecognizer(context)
                }
                recognizerRef.set(recognizer)

                recognizer.setRecognitionListener(object : RecognitionListener {
                    override fun onReadyForSpeech(params: Bundle?) {}
                    override fun onBeginningOfSpeech() {}
                    override fun onRmsChanged(rmsdB: Float) {}
                    override fun onBufferReceived(buffer: ByteArray?) {}
                    override fun onEndOfSpeech() {}
                    override fun onEvent(eventType: Int, params: Bundle?) {}
                    override fun onPartialResults(partialResults: Bundle?) {}

                    override fun onResults(results: Bundle?) {
                        val matches = results?.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION)
                        val text = matches?.firstOrNull()?.trim().orEmpty()
                        if (text.isNotEmpty()) {
                            resultRef.set(text)
                        } else {
                            errorRef.set("Android SpeechRecognizer вернул пустой результат")
                        }
                        latch.countDown()
                    }

                    override fun onError(error: Int) {
                        errorRef.set("Android SpeechRecognizer error code=$error")
                        latch.countDown()
                    }
                })

                val intent = Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH).apply {
                    putExtra(
                        RecognizerIntent.EXTRA_LANGUAGE_MODEL,
                        RecognizerIntent.LANGUAGE_MODEL_FREE_FORM
                    )
                    putExtra(RecognizerIntent.EXTRA_LANGUAGE, langTag)
                    putExtra(RecognizerIntent.EXTRA_PREFER_OFFLINE, true)
                    putExtra(RecognizerIntent.EXTRA_AUDIO_SOURCE, readFd)
                    putExtra(RecognizerIntent.EXTRA_AUDIO_SOURCE_CHANNEL_COUNT, 1)
                    putExtra(
                        RecognizerIntent.EXTRA_AUDIO_SOURCE_ENCODING,
                        AudioFormat.ENCODING_PCM_16BIT
                    )
                    putExtra(RecognizerIntent.EXTRA_AUDIO_SOURCE_SAMPLING_RATE, parsed.sampleRate)
                }
                recognizer.startListening(intent)

                Thread {
                    try {
                        ParcelFileDescriptor.AutoCloseOutputStream(writeFd).use { out ->
                            out.write(parsed.pcmData)
                            out.flush()
                        }
                    } catch (_: Exception) {
                        try {
                            writeFd.close()
                        } catch (_: Exception) {
                        }
                    }
                }.start()
            } catch (e: Exception) {
                errorRef.set("Android SpeechRecognizer init failed: ${e.message}")
                try {
                    writeFd.close()
                } catch (_: Exception) {
                }
                latch.countDown()
            }
        }

        val finished = latch.await(30, TimeUnit.SECONDS)
        mainHandler.post {
            try {
                recognizerRef.getAndSet(null)?.destroy()
            } catch (_: Exception) {
            }
            try {
                readFd.close()
            } catch (_: Exception) {
            }
        }

        if (!finished) {
            return "ERR:Таймаут ожидания Android SpeechRecognizer (30 сек)."
        }
        resultRef.get()?.let { return it }
        return "ERR:${errorRef.get() ?: "Не удалось распознать речь через Android ОС"}"
    }

    private data class WavPcm(val sampleRate: Int, val pcmData: ByteArray)

    private fun parseWavPcm(bytes: ByteArray): WavPcm? {
        if (bytes.size < 44) return null
        if (bytes[0].toInt() != 'R'.code || bytes[1].toInt() != 'I'.code ||
            bytes[2].toInt() != 'F'.code || bytes[3].toInt() != 'F'.code
        ) {
            return null
        }
        val bb = ByteBuffer.wrap(bytes).order(ByteOrder.LITTLE_ENDIAN)
        var sampleRate = 16000
        var offset = 12
        while (offset + 8 <= bytes.size) {
            val id = String(bytes, offset, 4, Charsets.US_ASCII)
            val size = bb.getInt(offset + 4)
            val dataStart = offset + 8
            if (size < 0 || dataStart + size > bytes.size) break
            if (id == "fmt " && size >= 16) {
                sampleRate = bb.getInt(dataStart + 4).coerceIn(8000, 48000)
            } else if (id == "data") {
                return WavPcm(sampleRate, bytes.copyOfRange(dataStart, dataStart + size))
            }
            offset = dataStart + size + (size and 1)
        }
        return WavPcm(sampleRate, bytes.copyOfRange(44, bytes.size))
    }
}
