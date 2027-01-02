/* Copyright (c) 2026 LatentJam Project. SPDX-License-Identifier: Apache-2.0 */
package io.github.nikitasud.latentjam.smart

import android.content.res.AssetFileDescriptor
import android.media.MediaExtractor
import android.media.MediaFormat
import kotlin.coroutines.cancellation.CancellationException

/** Synchronous JNI callback on the decoding thread. No references survive the call. */
internal class DecodeCancellation(private val check: () -> Boolean) {
    fun cancelled(): Boolean = check()
}

/** Optional exact-seek Desktop path. The caller still owns its selected extractor and descriptor.
 * A rejection leaves both ready for the original packet/MediaCodec path. */
internal object DesktopAnalysis {
    private external fun available(): Boolean
    private external fun windows(
        fd: Int, offset: Long, length: Long, startsMs: LongArray, kind: Int,
        samples: Array<FloatArray?>, token: DecodeCancellation,
    )

    /** Only populated for complete, validated windows. A fresh batch belongs to one worker. */
    class Batch(val startsMs: LongArray) {
        init {
            require(startsMs.size in 1..3)
        }
        val samples = arrayOfNulls<FloatArray>(startsMs.size)
    }

    internal val bundled: Boolean by lazy {
        try {
            System.loadLibrary("lj_equalizer")
            available()
        } catch (_: LinkageError) {
            false
        } catch (_: SecurityException) {
            false
        }
    }

    // A missing count or rate in an unknown MP4 entry may be read from the ALAC
    // cookie. Never bypass explicit multichannel or out-of-range metadata.
    private fun supported(format: MediaFormat, key: String, range: IntRange, kind: Int): Boolean {
        if (!format.containsKey(key)) return kind == 7
        val value = format.getInteger(key)
        return value in range || (kind == 7 && value in -1..0)
    }

    fun tryWindows(
        source: AssetFileDescriptor,
        extractor: MediaExtractor,
        format: MediaFormat,
        mime: String,
        batch: Batch,
        isCancelled: () -> Boolean,
    ): FloatArray? {
        val kind = when (mime) {
            MediaFormat.MIMETYPE_AUDIO_MPEG -> 1
            MediaFormat.MIMETYPE_AUDIO_AAC -> 2
            MediaFormat.MIMETYPE_AUDIO_FLAC -> 3
            MediaFormat.MIMETYPE_AUDIO_RAW, "audio/wav", "audio/x-wav" -> 4
            MediaFormat.MIMETYPE_AUDIO_VORBIS -> 5
            MediaFormat.MIMETYPE_AUDIO_OPUS -> 6
            // Some devices report a single ALAC track as audio/unknown. The Rust path
            // accepts only a clear MP4 with one explicit alac entry and a valid cookie.
            "audio/alac", "audio/x-alac", "audio/unknown" -> 7
            else -> return null
        }
        if (!bundled || batch.startsMs.first() < 0) return null
        return try {
            // Do not pick another audio stream or interpret video, protected or multichannel content.
            if (extractor.trackCount != 1 || extractor.drmInitData != null ||
                (extractor.sampleFlags and MediaExtractor.SAMPLE_FLAG_ENCRYPTED) != 0 ||
                !supported(format, MediaFormat.KEY_CHANNEL_COUNT, 1..2, kind) ||
                !supported(format, MediaFormat.KEY_SAMPLE_RATE, 8000..48000, kind) ||
                (kind == 2 && format.containsKey(MediaFormat.KEY_IS_ADTS) && format.getInteger(MediaFormat.KEY_IS_ADTS) != 0)
            ) return null
            windows(
                source.parcelFileDescriptor.fd, source.startOffset, source.declaredLength,
                batch.startsMs, kind, batch.samples, DecodeCancellation(isCancelled),
            )
            if (isCancelled()) throw CancellationException("Audio decoding cancelled")
            batch.samples.first()
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            null
        } catch (_: LinkageError) {
            null
        }
    }
}
