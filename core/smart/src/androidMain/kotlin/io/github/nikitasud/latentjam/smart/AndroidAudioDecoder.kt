/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart

import android.content.Context
import android.media.AudioFormat
import android.media.MediaCodec
import android.media.MediaCodecList
import android.media.MediaExtractor
import android.media.MediaFormat
import android.net.Uri
import kotlin.coroutines.cancellation.CancellationException
import kotlin.math.abs
import kotlin.math.sqrt

/** Arithmetic mono is for embeddings; loudness must retain the power in every output channel. */
internal enum class AudioDownmixMode {
    AVERAGE,
    PRESERVE_CHANNEL_POWER,
}

/**
 * Collapses one interleaved frame without allowing opposite-phase channels to cancel its power.
 *
 * The dominant channel supplies only the sign; the magnitude is the RMS across channels. Keeping a
 * sign carrier avoids turning every waveform into a rectified envelope before resampling.
 */
internal inline fun channelPowerDownmix(
    channelCount: Int,
    sampleAt: (Int) -> Float,
): Float {
    if (channelCount <= 0) return 0f
    var sumSquares = 0.0
    var dominant = 0f
    repeat(channelCount) { channel ->
        val raw = sampleAt(channel)
        val sample = if (raw.isFinite()) raw.coerceIn(-1f, 1f) else 0f
        sumSquares += sample.toDouble() * sample
        if (abs(sample) > abs(dominant)) dominant = sample
    }
    val magnitude = sqrt(sumSquares / channelCount).toFloat()
    return if (dominant < 0f) -magnitude else magnitude
}

internal enum class DecodeLoopGuardResult {
    CONTINUE,
    CANCELLED,
    WALL_TIMEOUT,
    IDLE_TIMEOUT,
}

/**
 * One window decode outcome, kept typed until the embedding backend has considered every crop.
 *
 * [InvalidAudio] is reserved for deterministic facts about the current media bytes: there is no
 * audio stream, Android has no decoder for the declared stream, or a decoder reaches end of stream
 * without producing valid PCM. [Unavailable] covers failures that may disappear on a later run:
 * permission/storage access, codec allocation/configuration, liveness timeouts, and other platform
 * exceptions. This distinction is load-bearing because only deterministic track-local failures are
 * persisted by the engine.
 */
internal sealed interface AudioDecodeResult {
    data class Success(val waveform: FloatArray, val validSamples: Int) : AudioDecodeResult
    data class InvalidAudio(val detail: String) : AudioDecodeResult
    /**
     * [trackLocal]: the failure came while decoding this file, after its codec had started (a codec error on its
     * data, the decode loop's own time limits), and was no sign of contention. Such a failure is the file's own and
     * usually comes back at every try, so the caller may count the tries; a source that cannot be opened, a codec
     * that cannot be started and contention are not (the card may be away, the codecs busy).
     */
    data class Unavailable(val detail: String, val trackLocal: Boolean = false) : AudioDecodeResult
}

/** The operation that failed, used to keep parser rejection separate from transient access/codec. */
internal enum class AudioDecodeFailureStage {
    SOURCE_OPEN,
    SOURCE_PARSE,
    CODEC,

    /** The codec (or the app's decoder) had started: the failure came while decoding the file's data. */
    DECODE,
}

/** Pure classification seam covered by host tests; only a readable source's parser failure sticks. */
internal fun classifyAudioDecodeException(
    stage: AudioDecodeFailureStage,
    error: Throwable,
    startMs: Long,
    /** MediaCodec says the failure may pass (see [isCodecContention]); a parameter so host tests can say so. */
    contention: Boolean = error.isCodecContention(),
): AudioDecodeResult {
    val detail = buildString {
        append(error.javaClass.simpleName.ifBlank { "Audio decode failure" })
        error.message?.takeIf(String::isNotBlank)?.let { append(": ").append(it) }
        append(" at ").append(startMs).append("ms")
    }
    return if (
        stage == AudioDecodeFailureStage.SOURCE_PARSE &&
        !error.isSourceAccessFailure()
    ) {
        AudioDecodeResult.InvalidAudio(detail)
    } else {
        AudioDecodeResult.Unavailable(
            detail,
            trackLocal = stage == AudioDecodeFailureStage.DECODE && !contention && !error.isSourceAccessFailure(),
        )
    }
}

/** Permission and disappearance stay retryable even if the descriptor became invalid after open. */
private fun Throwable.isSourceAccessFailure(): Boolean {
    var cursor: Throwable? = this
    while (cursor != null) {
        if (cursor is SecurityException || cursor is java.io.FileNotFoundException) return true
        val next = cursor.cause
        if (next === cursor) return false
        cursor = next
    }
    return false
}

/**
 * When a codec that could not be created or started is tried again (docs/analysis-094-plan.md 1c, D5): the delay
 * before the next attempt, or null to give up and return the window `Unavailable` as 0.9.3 did.
 *
 * Only a failure that looks like contention is retried: one the codec calls transient, recoverable or short of
 * resources, or any failure while another of our codecs is live (an exhausted codec pool usually shows as a plain
 * IOException or RuntimeException from createByCodecName). Up to [CODEC_RETRY_DELAYS_MS] per window, and no more than
 * the track's [CodecBackoff] has left.
 */
internal fun codecRetryDelayMs(attempt: Int, contention: Boolean, othersLive: Boolean, leftMs: Long): Long? {
    if (!contention && !othersLive) return null
    return CODEC_RETRY_DELAYS_MS.getOrNull(attempt)?.takeIf { it <= leftMs }
}

internal val CODEC_RETRY_DELAYS_MS = longArrayOf(250L, 750L, 2_000L).asList()

/**
 * Our codecs alive right now, over every decoder and lane, by start time: contention is likely while another one runs.
 * One held longer than [STUCK_CODEC_NANOS] belongs to a worker that is stuck or abandoned and no longer counts.
 */
private val liveCodecs = java.util.concurrent.ConcurrentHashMap<MediaCodec, Long>()

/** A codec held this long belongs to a stuck worker (1c's 30 s). */
private const val STUCK_CODEC_NANOS = 30_000_000_000L

private fun othersLive(): Boolean {
    val now = System.nanoTime()
    return liveCodecs.values.any { now - it < STUCK_CODEC_NANOS }
}

/**
 * Whether [error], raised while another of our codecs runs, may be that contention: an exhausted pool shows as an
 * IOException or an IllegalStateException (or a CodecException). An IllegalArgumentException is the format refused.
 */
internal fun Throwable.mayBeContention(): Boolean =
    this is java.io.IOException || this is IllegalStateException

/**
 * Whether a decoder that did not start may start another time, so that the failure says nothing about the file: the
 * decoder could not be created or was busy. A state error counts only while other codecs are live; with none, and for a
 * format the decoder refuses, the answer stays the same on every pass.
 */
internal fun Throwable.startMayPass(othersLive: Boolean): Boolean =
    isCodecContention() || this is java.io.IOException ||
        (othersLive && this is IllegalStateException && this !is MediaCodec.CodecException)

/**
 * The first of [decoders] (name to the MIME types it reads, in the platform's order) that reads [mime], whatever
 * ranges it declares: what is tried when the platform's strict lookup names no decoder for a stream.
 */
internal fun decoderForMime(mime: String, decoders: List<Pair<String, List<String>>>): String? =
    decoders.firstOrNull { (_, types) -> types.any { it.equals(mime, ignoreCase = true) } }?.first

/** One track's back-off allowance over all its windows: 3 s in total (1c). Shared by its decode workers. */
internal class CodecBackoff(totalMs: Long = 3_000L) {
    private val left = java.util.concurrent.atomic.AtomicLong(totalMs)
    val leftMs: Long get() = left.get()

    /** Takes [ms] from the allowance; false (and nothing taken) when it does not cover them. */
    fun take(ms: Long): Boolean {
        while (true) {
            val now = left.get()
            if (ms > now) return false
            if (left.compareAndSet(now, now - ms)) return true
        }
    }
}

/** Whether [error] is MediaCodec saying it may work later: transient, recoverable, or out of resources. */
internal fun Throwable.isCodecContention(): Boolean {
    val codec = this as? MediaCodec.CodecException ?: return false
    return codec.isTransient || codec.isRecoverable ||
        codec.errorCode == MediaCodec.CodecException.ERROR_INSUFFICIENT_RESOURCE ||
        codec.errorCode == MediaCodec.CodecException.ERROR_RECLAIMED
}

/**
 * Monotonic liveness guard for the synchronous MediaCodec polling loop.
 *
 * The wall budget is absolute. The idle budget is reset only after input or
 * output was successfully handed across the codec boundary, so repeated
 * `INFO_TRY_AGAIN_LATER` results cannot keep a broken codec alive forever.
 */
internal class DecodeLoopGuard(
    private val wallBudgetNanos: Long,
    private val idleBudgetNanos: Long,
    private val nowNanos: () -> Long,
) {
    private val startedAtNanos = nowNanos()
    private var lastProgressAtNanos = startedAtNanos

    init {
        require(wallBudgetNanos > 0L) { "wallBudgetNanos must be positive" }
        require(idleBudgetNanos > 0L) { "idleBudgetNanos must be positive" }
    }

    fun observe(cancelled: Boolean, madeProgress: Boolean = false): DecodeLoopGuardResult {
        if (cancelled) return DecodeLoopGuardResult.CANCELLED
        val now = nowNanos()
        if (elapsedNanos(startedAtNanos, now) >= wallBudgetNanos) {
            return DecodeLoopGuardResult.WALL_TIMEOUT
        }
        if (madeProgress) lastProgressAtNanos = now
        if (elapsedNanos(lastProgressAtNanos, now) >= idleBudgetNanos) {
            return DecodeLoopGuardResult.IDLE_TIMEOUT
        }
        return DecodeLoopGuardResult.CONTINUE
    }

    private fun elapsedNanos(since: Long, now: Long): Long = (now - since).coerceAtLeast(0L)
}

/**
 * Where decoding spends its time, summed over calls; only diagnostics (the decode benchmark) pass one.
 * Every field is nanoseconds.
 */
internal class DecodeStageTimes {
    var open = 0L
    var extractor = 0L
    var lookup = 0L
    var start = 0L
    var inputWait = 0L
    var read = 0L
    var outputWait = 0L
    var convert = 0L
    var resample = 0L
    var release = 0L
    var sourceOpens = 0
    var desktopWindows = 0
    var windows = 0

    val total: Long get() = open + extractor + lookup + start + inputWait + read + outputWait + convert + resample + release
}

/**
 * Decodes one fixed-length mono window of a track for the embedding model,
 * using Desktop analysis when available and the normal packet or platform
 * decoders (MediaExtractor + MediaCodec) for unsupported windows.
 *
 * Behavior notes:
 * - Seeks are sync-frame fuzzy ([MediaExtractor.SEEK_TO_PREVIOUS_SYNC]); the
 *   encoder is trained multi-window, so ± a frame of start drift is fine.
 * - Output is resampled to the model rate by linear interpolation. Good
 *   enough per the embedding-equivalence gate; swap for windowed-sinc if that
 *   gate ever degrades.
 * - Short tracks are zero-padded to the window length, matching the training
 *   pipeline's padding.
 */
internal class AndroidAudioDecoder(
    private val context: Context,
    private val desktopAnalysis: Boolean = true,
) {



    /**
     * Creates, configures and starts [name] for [format], trying again after a back-off when the failure looks like
     * contention ([codecRetryDelayMs]); the last failure is thrown as 0.9.3 threw the first. A codec this returns
     * counts in [liveCodecs] until [releaseCodec].
     */
    private fun startCodec(
        name: String,
        format: MediaFormat,
        backoff: CodecBackoff?,
        isCancelled: () -> Boolean,
    ): MediaCodec {
        var attempt = 0
        while (true) {
            var codec: MediaCodec? = null
            try {
                codec = MediaCodec.createByCodecName(name)
                codec.configure(format, null, null, 0)
                codec.start()
                liveCodecs[codec] = System.nanoTime()
                return codec
            } catch (failure: Exception) {
                codec?.let { runCatching { it.release() } }
                val allowance = backoff ?: throw failure
                val delay = codecRetryDelayMs(
                    attempt,
                    contention = failure.isCodecContention(),
                    othersLive = failure.mayBeContention() && othersLive(),
                    leftMs = allowance.leftMs,
                )
                    ?.takeIf(allowance::take)
                    ?: throw failure
                attempt++
                val until = System.nanoTime() + delay * 1_000_000L
                while (System.nanoTime() < until) {
                    if (isCancelled()) throw CancellationException("Audio decoding cancelled")
                    try {
                        Thread.sleep(minOf(50L, delay))
                    } catch (interrupted: InterruptedException) {
                        // Workers being replaced: the window fails as the codec failure it was, Unavailable as in
                        // 0.9.3, never a cancellation that would end the chunk.
                        Thread.currentThread().interrupt()
                        throw failure
                    }
                }
            }
        }
    }

    private fun releaseCodec(codec: MediaCodec) {
        runCatching { codec.stop() }
        runCatching { codec.release() }
        liveCodecs.remove(codec)
    }

    private data class DecodedWindow(
        val waveform: FloatArray,
        val validSamples: Int,
    )

    /**
     * Returns exactly [targetSamples] mono float samples in `[-1, 1]` at [targetSampleRate],
     * starting near [startMs], or a typed track-local/platform failure.
     */
    fun decodeWindowMono(
        uri: Uri,
        startMs: Long,
        targetSampleRate: Int,
        targetSamples: Int,
        downmixMode: AudioDownmixMode = AudioDownmixMode.AVERAGE,
        isCancelled: () -> Boolean,
        stages: DecodeStageTimes? = null,
        /** The track's codec back-off allowance; null never retries a codec start (0.9.3). */
        backoff: CodecBackoff? = null,
    ): AudioDecodeResult = decode(
        uri, DesktopAnalysis.Batch(longArrayOf(startMs)), targetSampleRate, targetSamples,
        downmixMode, isCancelled, stages, backoff,
    )

    /**
     * The bounded prefetch lane already keeps up to three windows for one track. Let Desktop
     * seek on the same reader for all of them. If it declines the first, [decode] still owns
     * a fresh extractor to try the original path. Any unfilled tail gets independent attempts
     * with the same codec back-off allowance. No descriptor survives this synchronous call.
     */
    fun decodeAnalysisWindows(
        uri: Uri,
        startsMs: List<Long>,
        targetSampleRate: Int,
        targetSamples: Int,
        isCancelled: () -> Boolean,
        backoff: CodecBackoff,
        stages: DecodeStageTimes? = null,
    ): Map<Long, AudioDecodeResult> {
        val batch = DesktopAnalysis.Batch(startsMs.distinct().toLongArray())
        val result = LinkedHashMap<Long, AudioDecodeResult>(batch.startsMs.size)
        val first = batch.startsMs.first()
        result[first] = decode(
            uri, batch, targetSampleRate, targetSamples, AudioDownmixMode.AVERAGE, isCancelled, stages, backoff,
        )
        for (i in 1 until batch.startsMs.size) {
            if (isCancelled()) throw CancellationException("Audio decoding cancelled")
            val start = batch.startsMs[i]
            val samples = batch.samples[i]
            result[start] = if (samples != null) {
                if (stages != null) {
                    stages.windows++
                    stages.desktopWindows++
                }
                AudioDecodeResult.Success(samples, targetSamples)
            } else {
                decodeWindowMono(
                    uri, start, targetSampleRate, targetSamples, isCancelled = isCancelled,
                    backoff = backoff, stages = stages,
                )
            }
        }
        return result
    }

    private fun decode(
        uri: Uri,
        batch: DesktopAnalysis.Batch,
        targetSampleRate: Int,
        targetSamples: Int,
        downmixMode: AudioDownmixMode,
        isCancelled: () -> Boolean,
        stages: DecodeStageTimes?,
        backoff: CodecBackoff?,
    ): AudioDecodeResult {
        val startMs = batch.startsMs.first()
        if (isCancelled()) throw CancellationException("Audio decoding cancelled")
        if (stages != null) {
            stages.windows++
            stages.sourceOpens++
        }
        var mark = System.nanoTime()
        fun lap(add: (Long) -> Unit) {
            val now = System.nanoTime()
            add(now - mark)
            mark = now
        }
        val source = try {
            context.contentResolver.openAssetFileDescriptor(uri, "r")
        } catch (cancellation: CancellationException) {
            throw cancellation
        } catch (error: Exception) {
            return classifyAudioDecodeException(
                AudioDecodeFailureStage.SOURCE_OPEN,
                error,
                startMs,
            )
        } ?: return AudioDecodeResult.Unavailable(
            "Audio source is not locally readable at ${startMs}ms",
        )
        if (stages != null) lap { stages.open += it }

        val extractor = try {
            MediaExtractor()
        } catch (cancellation: CancellationException) {
            runCatching { source.close() }
            throw cancellation
        } catch (error: Exception) {
            runCatching { source.close() }
            return classifyAudioDecodeException(
                AudioDecodeFailureStage.CODEC,
                error,
                startMs,
            )
        }
        var failureStage = AudioDecodeFailureStage.SOURCE_PARSE
        return try {
            source.let { descriptor ->
                // Opening the descriptor is the readability preflight. Once local bytes are open,
                // MediaExtractor rejecting their container is deterministic for this unchanged
                // source; permission/missing/unmounted failures returned before this point do not
                // poison the durable track identity.
                if (!descriptor.fileDescriptor.valid()) {
                    return AudioDecodeResult.Unavailable(
                        "Audio source returned an invalid descriptor at ${startMs}ms",
                    )
                }
                if (descriptor.declaredLength >= 0L) {
                    extractor.setDataSource(
                        descriptor.fileDescriptor,
                        descriptor.startOffset,
                        descriptor.declaredLength,
                    )
                } else {
                    extractor.setDataSource(descriptor.fileDescriptor)
                }
                if (isCancelled()) throw CancellationException("Audio decoding cancelled")
                val trackIndex = (0 until extractor.trackCount).firstOrNull { index ->
                    extractor.getTrackFormat(index).getString(MediaFormat.KEY_MIME)
                        ?.startsWith("audio/") == true
                } ?: return AudioDecodeResult.InvalidAudio("No audio stream")
                extractor.selectTrack(trackIndex)
                val inputFormat = extractor.getTrackFormat(trackIndex)
                val mime = inputFormat.getString(MediaFormat.KEY_MIME)
                    ?: return AudioDecodeResult.InvalidAudio("Missing audio MIME")
                if (desktopAnalysis && downmixMode == AudioDownmixMode.AVERAGE &&
                    targetSampleRate == 32_000 && targetSamples == 320_000
                ) {
                    if (stages != null) lap { stages.extractor += it }
                    val samples = DesktopAnalysis.tryWindows(descriptor, extractor, inputFormat, mime, batch, isCancelled)
                    if (stages != null) lap { stages.convert += it }
                    if (samples != null) {
                        if (stages != null) stages.desktopWindows++
                        return AudioDecodeResult.Success(samples, targetSamples)
                    }
                }
                if (startMs > 0) {
                    extractor.seekTo(startMs * 1000L, MediaExtractor.SEEK_TO_PREVIOUS_SYNC)
                }
                if (stages != null) lap { stages.extractor += it }
                val storedBytesPerSample = when (inputFormat.containerPcm()) {
                    ContainerPcm.AS_THE_PLATFORM_SAYS -> null
                    ContainerPcm.PACKED_24 -> 3
                    ContainerPcm.INT_32 -> 4
                    ContainerPcm.UNREADABLE -> return AudioDecodeResult.InvalidAudio("Unsupported PCM layout ($mime)")
                }
                if (storedBytesPerSample != null) {
                    failureStage = AudioDecodeFailureStage.DECODE
                    val stored = StoredPcmDecoder(
                        channels = inputFormat.getInteger(MediaFormat.KEY_CHANNEL_COUNT),
                        sampleRate = inputFormat.getInteger(MediaFormat.KEY_SAMPLE_RATE),
                        bytesPerSample = storedBytesPerSample,
                    )
                    val decoded = decodePackets(stored, extractor, targetSampleRate, targetSamples, downmixMode, isCancelled)
                        ?: return AudioDecodeResult.InvalidAudio("No valid PCM at ${startMs}ms ($mime)")
                    mark = System.nanoTime()
                    return AudioDecodeResult.Success(decoded.waveform, decoded.validSamples)
                }
                failureStage = AudioDecodeFailureStage.CODEC
                // Resolve support separately from allocation. A null result is a stable property of
                // this device + stream format and may be remembered for unchanged bytes; failures
                // while creating/starting the chosen codec remain retryable availability failures.
                val decoderName = regularCodecs.findDecoderForFormat(inputFormat)
                // The platform lists no decoder for this stream: one the app brings (Apple Lossless) reads it. So it does
                // where the app prefers its own to the platform's (AAC).
                val ownFirst = AppPcmDecoders.factory?.preferred(mime) == true
                val own = if (decoderName == null || ownFirst) appDecoder(mime, inputFormat) else null
                if (own != null) {
                    if (stages != null) lap { stages.lookup += it }
                    failureStage = AudioDecodeFailureStage.DECODE
                    val decoded = own.use { decodePackets(it, extractor, targetSampleRate, targetSamples, downmixMode, isCancelled) }
                    if (decoded != null) {
                        mark = System.nanoTime()
                        return AudioDecodeResult.Success(decoded.waveform, decoded.validSamples)
                    }
                    // The app's decoder read nothing. Where the platform has one too, that one is tried from the same
                    // place; where it has none, this is all there is.
                    if (decoderName == null) {
                        return AudioDecodeResult.InvalidAudio("Decoder produced no valid PCM at ${startMs}ms ($mime)")
                    }
                    extractor.seekTo(startMs * 1000L, MediaExtractor.SEEK_TO_PREVIOUS_SYNC)
                    failureStage = AudioDecodeFailureStage.CODEC
                }
                // The lookup is strict: it refuses a stream outside the sample rates, bitrates or channel counts a
                // decoder declares, which the decoder often reads all the same (AAC at 96 kHz, PCM above 96 kHz on
                // Android 9 and earlier); playback, which only asks for the MIME type, plays such files, and the
                // analysis marked them invalid for good. So the first decoder for the MIME type is tried. Only when
                // there is none, or it refuses the stream, is that the stable fact about this device and these bytes.
                val byMime = if (decoderName == null) {
                    decoderForMime(mime, platformDecoders())
                        ?: return AudioDecodeResult.InvalidAudio("No decoder for $mime")
                } else {
                    null
                }
                if (stages != null) lap { stages.lookup += it }
                // After the lookup, which is strict about what a format names.
                inputFormat.askForLongPacketRoom()
                val codec = try {
                    startCodec(decoderName ?: byMime!!, inputFormat, backoff, isCancelled)
                } catch (refused: Exception) {
                    if (byMime == null || refused is CancellationException || refused.startMayPass(othersLive())) throw refused
                    return AudioDecodeResult.InvalidAudio("No decoder for $mime")
                }
                failureStage = AudioDecodeFailureStage.DECODE
                try {
                    if (stages != null) lap { stages.start += it }
                    val decoded = decodeLoop(
                        codec,
                        extractor,
                        targetSampleRate,
                        targetSamples,
                        downmixMode,
                        isCancelled,
                        stages,
                    ) ?: return AudioDecodeResult.InvalidAudio(
                        "Decoder produced no valid PCM at ${startMs}ms ($mime)",
                    )
                    mark = System.nanoTime()
                    AudioDecodeResult.Success(decoded.waveform, decoded.validSamples)
                } finally {
                    releaseCodec(codec)
                }
            }
        } catch (cancellation: CancellationException) {
            throw cancellation
        } catch (parseFailure: ReadableSourceParseException) {
            classifyAudioDecodeException(
                AudioDecodeFailureStage.SOURCE_PARSE,
                parseFailure.cause ?: parseFailure,
                startMs,
            )
        } catch (error: Exception) {
            classifyAudioDecodeException(failureStage, error, startMs)
        } finally {
            runCatching { extractor.release() }
            runCatching { source.close() }
            if (stages != null) lap { stages.release += it }
        }
    }

    /** The device's decoders with the MIME types each reads, in the platform's order. */
    private fun platformDecoders(): List<Pair<String, List<String>>> =
        regularCodecs.codecInfos.filterNot { it.isEncoder }.map { it.name to it.supportedTypes.toList() }

    /** The app's own decoder for [mime], configured from the container's codec data, or null. */
    private fun appDecoder(mime: String, format: MediaFormat): AppPcmDecoder? {
        val factory = AppPcmDecoders.factory ?: return null
        // Packets with an ADTS header each (AAC from a transport stream) or encrypted ones are not what the app's
        // decoders read; the platform's takes them as they are.
        if (format.containsKey(MediaFormat.KEY_IS_ADTS) && format.getInteger(MediaFormat.KEY_IS_ADTS) == 1) return null
        val csd = format.getByteBuffer("csd-0") ?: return null
        val configuration = ByteArray(csd.remaining()).also { csd.duplicate().get(it) }
        // A failure to open is not "no decoder": it goes on as a failure of the codec stage, which is tried again.
        // Only a missing native library (a build without it) is the stable fact that there is none.
        return try {
            factory.open(mime, configuration)
        } catch (missing: LinkageError) {
            null
        }
    }

    /**
     * [decodeLoop] for a decoder the app brings: the extractor's packets go straight through [decoder], with no codec
     * in another process to wait for. The same window, downmix and resampling as the platform path.
     */
    private fun decodePackets(
        decoder: AppPcmDecoder,
        extractor: MediaExtractor,
        targetSampleRate: Int,
        targetSamples: Int,
        downmixMode: AudioDownmixMode,
        isCancelled: () -> Boolean,
    ): DecodedWindow? {
        val sourceRate = decoder.sampleRate
        if (sourceRate <= 0 || decoder.channels <= 0) return null
        // +100 ms margin so interpolation never reads past the end.
        val sourceNeeded = (targetSamples.toLong() * sourceRate / targetSampleRate).toInt() + sourceRate / 10
        val started = System.nanoTime()
        val packet = java.nio.ByteBuffer.allocate(decoder.maxPacketBytes)
        val bytes = ByteArray(packet.capacity())
        val chunks = ArrayList<FloatArray>()
        var collected = 0
        while (collected < sourceNeeded) {
            if (isCancelled()) throw CancellationException("Audio decoding cancelled")
            if (System.nanoTime() - started > DECODE_WALL_BUDGET_NANOS) {
                throw DecodeLoopTimeoutException("Decoder exceeded the 30 second wall budget")
            }
            packet.clear()
            // A packet too large for its stream's configuration is refused by the extractor: these bytes are not that.
            val size = try {
                extractor.readSampleData(packet, 0)
            } catch (cancellation: CancellationException) {
                throw cancellation
            } catch (error: Exception) {
                throw ReadableSourceParseException(error)
            }
            if (size < 0) break
            packet.position(0)
            packet.get(bytes, 0, size)
            // An empty sample holds no audio and is passed over, as the platform's codec passes it. One damaged
            // packet ends the window with what was read; none read at all is no valid PCM.
            val pcm = if (size == 0) null else decoder.decode(bytes, size) ?: break
            if (pcm != null && pcm.length > 0) {
                val mono = monoFromPcmBytes(pcm.bytes, pcm.length, decoder.channels, decoder.bytesPerSample, downmixMode)
                chunks.add(mono)
                collected += mono.size
            }
            try {
                if (!extractor.advance()) break
            } catch (cancellation: CancellationException) {
                throw cancellation
            } catch (error: Exception) {
                throw ReadableSourceParseException(error)
            }
        }
        if (collected == 0) return null
        val source = FloatArray(collected)
        var position = 0
        for (chunk in chunks) {
            chunk.copyInto(source, position)
            position += chunk.size
        }
        return resampleLinear(source, sourceRate, targetSampleRate, targetSamples)
    }

    private fun decodeLoop(
        codec: MediaCodec,
        extractor: MediaExtractor,
        targetSampleRate: Int,
        targetSamples: Int,
        downmixMode: AudioDownmixMode,
        isCancelled: () -> Boolean,
        stages: DecodeStageTimes? = null,
    ): DecodedWindow? {
        var mark = System.nanoTime()
        fun lap(add: (Long) -> Unit) {
            if (stages == null) return
            val now = System.nanoTime()
            add(now - mark)
            mark = now
        }
        var sourceRate = 0
        var sourceChannels = 0
        var pcmFloat = false
        var sourceNeeded = Int.MAX_VALUE
        val chunks = ArrayList<FloatArray>()
        var collected = 0
        var inputDone = false
        var outputDone = false
        val info = MediaCodec.BufferInfo()
        val stage = SampleStage()
        var staged = false
        var stagedSize = 0
        var stagedTime = 0L
        val guard = DecodeLoopGuard(
            wallBudgetNanos = DECODE_WALL_BUDGET_NANOS,
            idleBudgetNanos = DECODE_IDLE_BUDGET_NANOS,
            nowNanos = { System.nanoTime() },
        )

        fun checkLiveness(madeProgress: Boolean = false) {
            when (guard.observe(cancelled = isCancelled(), madeProgress = madeProgress)) {
                DecodeLoopGuardResult.CONTINUE -> Unit
                DecodeLoopGuardResult.CANCELLED -> {
                    throw CancellationException("Audio decoding cancelled")
                }
                DecodeLoopGuardResult.WALL_TIMEOUT -> {
                    throw DecodeLoopTimeoutException("Decoder exceeded the 30 second wall budget")
                }
                DecodeLoopGuardResult.IDLE_TIMEOUT -> {
                    throw DecodeLoopTimeoutException("Decoder made no progress for 5 seconds")
                }
            }
        }

        fun readOutputFormat() {
            val format = codec.outputFormat
            if (
                !format.containsKey(MediaFormat.KEY_SAMPLE_RATE) ||
                !format.containsKey(MediaFormat.KEY_CHANNEL_COUNT)
            ) {
                error("Decoder reported incomplete PCM format")
            }
            sourceRate = format.getInteger(MediaFormat.KEY_SAMPLE_RATE)
            sourceChannels = format.getInteger(MediaFormat.KEY_CHANNEL_COUNT)
            if (sourceRate <= 0 || sourceChannels <= 0) {
                error(
                    "Decoder reported invalid PCM format: rate=$sourceRate channels=$sourceChannels",
                )
            }
            pcmFloat = format.containsKey(MediaFormat.KEY_PCM_ENCODING) &&
                format.getInteger(MediaFormat.KEY_PCM_ENCODING) == AudioFormat.ENCODING_PCM_FLOAT
            // +100 ms margin so interpolation never reads past the end.
            sourceNeeded = (targetSamples.toLong() * sourceRate / targetSampleRate).toInt() +
                sourceRate / 10
        }

        fun <T> readSource(operation: () -> T): T = try {
            operation()
        } catch (cancellation: CancellationException) {
            throw cancellation
        } catch (error: Exception) {
            // The source descriptor was already opened and MediaExtractor accepted its container.
            // A later extractor read/advance rejection is still a deterministic property of these
            // bytes; keep it distinct from MediaCodec allocation/configuration/runtime failures.
            throw ReadableSourceParseException(error)
        }

        // Hand the codec every input buffer it will take and drain every output it has ready before
        // waiting: one frame in flight per round trip leaves the codec, often in another process,
        // idle most of the time. The samples collected are the same; only the waiting changes.
        fun handleOutput(outputIndex: Int): Boolean {
            when {
                outputIndex == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED -> {
                    readOutputFormat()
                    checkLiveness(madeProgress = true)
                    return true
                }
                outputIndex >= 0 -> {
                    if (sourceRate == 0) readOutputFormat()
                    if (info.size > 0) {
                        val buffer = codec.getOutputBuffer(outputIndex)
                            ?: error("Codec returned no output buffer for index $outputIndex")
                        buffer.position(info.offset)
                        buffer.limit(info.offset + info.size)
                        val mono = if (pcmFloat) {
                            monoFromFloat(buffer, sourceChannels, downmixMode)
                        } else {
                            monoFromPcm16(buffer, sourceChannels, downmixMode)
                        }
                        chunks.add(mono)
                        collected += mono.size
                    }
                    codec.releaseOutputBuffer(outputIndex, false)
                    checkLiveness(madeProgress = true)
                    if (info.flags and MediaCodec.BUFFER_FLAG_END_OF_STREAM != 0 ||
                        collected >= sourceNeeded
                    ) {
                        outputDone = true
                    }
                    return true
                }
                // INFO_TRY_AGAIN_LATER, or the deprecated INFO_OUTPUT_BUFFERS_CHANGED.
                else -> return outputIndex != MediaCodec.INFO_TRY_AGAIN_LATER
            }
        }

        while (!outputDone) {
            checkLiveness()
            var progressed = false
            while (!inputDone) {
                lap { stages!!.convert += it }
                // The file is read into the app's own buffer, before the codec is asked for one of its: see
                // [SampleStage]. A sample read while the codec had no buffer free waits here for the next round.
                if (!staged) {
                    stagedSize = readSource { stage.read(extractor) }
                    if (stagedSize >= 0) stagedTime = readSource { extractor.sampleTime }
                    staged = true
                    lap { stages!!.read += it }
                    checkLiveness()
                }
                val inputIndex = codec.dequeueInputBuffer(0)
                lap { stages!!.inputWait += it }
                if (inputIndex < 0) break
                if (stagedSize < 0) {
                    codec.queueInputBuffer(
                        inputIndex, 0, 0, 0, MediaCodec.BUFFER_FLAG_END_OF_STREAM,
                    )
                    inputDone = true
                } else {
                    val buffer = codec.getInputBuffer(inputIndex)
                        ?: error("Codec returned no input buffer for index $inputIndex")
                    stage.copyInto(buffer, stagedSize)
                    codec.queueInputBuffer(inputIndex, 0, stagedSize, stagedTime, 0)
                    staged = false
                    readSource { extractor.advance() }
                }
                lap { stages!!.read += it }
                checkLiveness(madeProgress = true)
                progressed = true
            }
            while (!outputDone) {
                lap { stages!!.convert += it }
                val outputIndex = codec.dequeueOutputBuffer(info, 0)
                lap { stages!!.outputWait += it }
                if (!handleOutput(outputIndex)) break
                progressed = true
            }
            if (!progressed && !outputDone) {
                // Nothing moved: let the codec work, waking as soon as it has output.
                lap { stages!!.convert += it }
                val outputIndex = codec.dequeueOutputBuffer(info, DEQUEUE_TIMEOUT_US)
                lap { stages!!.outputWait += it }
                checkLiveness()
                handleOutput(outputIndex)
            }
        }

        lap { stages!!.convert += it }
        checkLiveness()
        if (sourceRate == 0 || collected == 0) return null
        val source = FloatArray(collected)
        var position = 0
        for (chunk in chunks) {
            chunk.copyInto(source, position)
            position += chunk.size
        }
        checkLiveness()
        return resampleLinear(source, sourceRate, targetSampleRate, targetSamples).also { lap { stages!!.resample += it } }
    }

    private fun monoFromPcm16(
        buffer: java.nio.ByteBuffer,
        channels: Int,
        downmixMode: AudioDownmixMode,
    ): FloatArray {
        // One bulk copy, then plain array reads: a buffer read per sample costs more than the decode.
        val view = buffer.order(java.nio.ByteOrder.LITTLE_ENDIAN).asShortBuffer()
        val shorts = ShortArray(view.remaining())
        view.get(shorts)
        val frames = shorts.size / channels
        val mono = FloatArray(frames)
        for (frame in 0 until frames) {
            mono[frame] = when (downmixMode) {
                AudioDownmixMode.AVERAGE -> {
                    var sum = 0f
                    for (channel in 0 until channels) {
                        sum += shorts[frame * channels + channel] / 32768f
                    }
                    sum / channels
                }
                AudioDownmixMode.PRESERVE_CHANNEL_POWER -> channelPowerDownmix(channels) { channel ->
                    shorts[frame * channels + channel] / 32768f
                }
            }
        }
        return mono
    }

    private fun monoFromFloat(
        buffer: java.nio.ByteBuffer,
        channels: Int,
        downmixMode: AudioDownmixMode,
    ): FloatArray {
        val view = buffer.order(java.nio.ByteOrder.LITTLE_ENDIAN).asFloatBuffer()
        val floats = FloatArray(view.remaining())
        view.get(floats)
        val frames = floats.size / channels
        val mono = FloatArray(frames)
        for (frame in 0 until frames) {
            mono[frame] = when (downmixMode) {
                AudioDownmixMode.AVERAGE -> {
                    var sum = 0f
                    for (channel in 0 until channels) {
                        sum += floats[frame * channels + channel]
                    }
                    // Float decoders may legally overshoot full scale. The embedding graph's
                    // trained contract is strictly finite [-1, 1].
                    val sample = sum / channels
                    if (sample.isFinite()) sample.coerceIn(-1f, 1f) else 0f
                }
                AudioDownmixMode.PRESERVE_CHANNEL_POWER -> channelPowerDownmix(channels) { channel ->
                    floats[frame * channels + channel]
                }
            }
        }
        return mono
    }

    private fun resampleLinear(
        source: FloatArray,
        sourceRate: Int,
        targetRate: Int,
        targetSamples: Int,
    ): DecodedWindow {
        val output = FloatArray(targetSamples) // zero-padded past the source end
        if (sourceRate == targetRate) {
            val validSamples = minOf(source.size, targetSamples)
            source.copyInto(output, 0, 0, validSamples)
            return DecodedWindow(output, validSamples)
        }
        val ratio = sourceRate.toDouble() / targetRate
        var validSamples = 0
        for (i in 0 until targetSamples) {
            val sourcePosition = i * ratio
            val index = sourcePosition.toInt()
            if (index >= source.size - 1) break
            val fraction = (sourcePosition - index).toFloat()
            output[i] = source[index] * (1f - fraction) + source[index + 1] * fraction
            validSamples = i + 1
        }
        return DecodedWindow(output, validSamples)
    }

    private companion object {
        /**
         * The device's codec list, built once per process instead of once per window
         * (docs/analysis-094-plan.md 2a.1). The framework already shares one static list between
         * instances, so this saves only the per-window copy; the lookup itself is unchanged. Every
         * window therefore still gets the decoder a fresh list would name, and the lookup only
         * reads the list, from any thread. A failed build is retried on the next window, as before.
         */
        val regularCodecs: MediaCodecList by lazy { MediaCodecList(MediaCodecList.REGULAR_CODECS) }

        const val DEQUEUE_TIMEOUT_US = 10_000L
        const val DECODE_WALL_BUDGET_NANOS = 30_000_000_000L
        const val DECODE_IDLE_BUDGET_NANOS = 5_000_000_000L
    }
}

private class DecodeLoopTimeoutException(message: String) : Exception(message)

/** Wraps extractor rejection after a descriptor has already proven locally readable. */
private class ReadableSourceParseException(cause: Throwable) : Exception(cause)
