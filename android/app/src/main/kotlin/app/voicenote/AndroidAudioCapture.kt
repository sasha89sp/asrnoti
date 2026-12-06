package app.voicenote

import android.content.Context
import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.AudioTrack
import android.media.MediaRecorder
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.math.max

/**
 * Native Android microphone capture (AudioRecord PCM16 @ 16kHz) and
 * in-memory AudioTrack playback driven by Rust via NativeBridge.
 */
object AndroidAudioCapture {

    private const val SAMPLE_RATE = 16_000
    private val capturing = AtomicBoolean(false)
    private val playing = AtomicBoolean(false)
    @Volatile
    private var activeTrack: AudioTrack? = null

    fun startCapture(context: Context): Boolean {
        if (!PermissionOnboardingHelper.hasMicPermission(context)) {
            return false
        }
        if (capturing.getAndSet(true)) {
            return true
        }

        val minBufBytes = AudioRecord.getMinBufferSize(
            SAMPLE_RATE,
            AudioFormat.CHANNEL_IN_MONO,
            AudioFormat.ENCODING_PCM_16BIT
        ).coerceAtLeast(3200)
        val bufBytes = max(minBufBytes, 6400)

        val record = createAudioRecord(bufBytes)
        if (record == null) {
            capturing.set(false)
            return false
        }

        val thread = Thread({
            val chunk = ShortArray(1024)
            try {
                record.startRecording()
                while (capturing.get()) {
                    val readCount = record.read(chunk, 0, chunk.size)
                    if (readCount > 0) {
                        NativeBridge.feedAudioPcm(
                            if (readCount == chunk.size) chunk else chunk.copyOf(readCount)
                        )
                    } else if (readCount < 0) {
                        break
                    }
                }
            } catch (_: Exception) {
                // Capture aborted or audio focus lost.
            } finally {
                try {
                    record.stop()
                } catch (_: Exception) {
                }
                try {
                    record.release()
                } catch (_: Exception) {
                }
                capturing.set(false)
            }
        }, "voicenote-android-mic")
        thread.isDaemon = true
        thread.start()
        return true
    }

    fun stopCapture() {
        capturing.set(false)
    }

    private fun createAudioRecord(bufBytes: Int): AudioRecord? {
        val sources = intArrayOf(
            MediaRecorder.AudioSource.VOICE_RECOGNITION,
            MediaRecorder.AudioSource.MIC
        )
        for (src in sources) {
            try {
                val rec = AudioRecord(
                    src,
                    SAMPLE_RATE,
                    AudioFormat.CHANNEL_IN_MONO,
                    AudioFormat.ENCODING_PCM_16BIT,
                    bufBytes
                )
                if (rec.state == AudioRecord.STATE_INITIALIZED) {
                    return rec
                }
                rec.release()
            } catch (_: SecurityException) {
                return null
            } catch (_: Exception) {
                // Try fallback audio source.
            }
        }
        return null
    }

    fun startPlayback(pcmBytes: ByteArray, sampleRate: Int): Boolean {
        stopPlayback()
        if (pcmBytes.isEmpty()) return false

        val rate = sampleRate.coerceAtLeast(8_000)
        val minBuf = AudioTrack.getMinBufferSize(
            rate,
            AudioFormat.CHANNEL_OUT_MONO,
            AudioFormat.ENCODING_PCM_16BIT
        ).coerceAtLeast(4096)

        val track = try {
            AudioTrack.Builder()
                .setAudioAttributes(
                    AudioAttributes.Builder()
                        .setUsage(AudioAttributes.USAGE_MEDIA)
                        .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
                        .build()
                )
                .setAudioFormat(
                    AudioFormat.Builder()
                        .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                        .setSampleRate(rate)
                        .setChannelMask(AudioFormat.CHANNEL_OUT_MONO)
                        .build()
                )
                .setBufferSizeInBytes(minBuf)
                .setTransferMode(AudioTrack.MODE_STREAM)
                .build()
        } catch (_: Exception) {
            return false
        }

        activeTrack = track
        playing.set(true)

        val thread = Thread({
            try {
                track.play()
                var offset = 0
                val step = 4096
                while (playing.get() && offset < pcmBytes.size) {
                    val count = (pcmBytes.size - offset).coerceAtMost(step)
                    val written = track.write(pcmBytes, offset, count)
                    if (written <= 0) break
                    offset += written
                }
            } catch (_: Exception) {
                // Playback interrupted.
            } finally {
                playing.set(false)
                try {
                    track.stop()
                } catch (_: Exception) {
                }
                try {
                    track.release()
                } catch (_: Exception) {
                }
                if (activeTrack === track) {
                    activeTrack = null
                }
            }
        }, "voicenote-android-play")
        thread.isDaemon = true
        thread.start()
        return true
    }

    fun stopPlayback() {
        playing.set(false)
        activeTrack?.let { tr ->
            try {
                tr.pause()
                tr.flush()
                tr.stop()
            } catch (_: Exception) {
            }
        }
        activeTrack = null
    }
}
