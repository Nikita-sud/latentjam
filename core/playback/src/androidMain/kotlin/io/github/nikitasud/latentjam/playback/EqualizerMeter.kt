/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import java.util.concurrent.atomic.AtomicLongArray
import kotlin.math.ceil
import kotlin.math.log10

/** Audio-owned primitive writes; UI snapshots are allocated only by an active collector. */
internal class EqualizerMeter {
    private val originNanos = System.nanoTime()
    @Volatile private var sampleRate = 0
    @Volatile private var heldGain = 1f
    @Volatile private var lastReport = Long.MIN_VALUE
    private var lastPeak = Long.MIN_VALUE

    /** The output AudioTrack's buffer, in microseconds, as the sink last reported it; [androidx.media3.common.C.TIME_UNSET] before. */
    @Volatile var outputBufferUs: Long = Long.MIN_VALUE + 1

    /**
     * Where the output stands, in the sink's own time (the presentation times the renderer hands it; they run on
     * across automatic track changes and start over at a reposition). [outputOfferedUs]: the end of the newest
     * buffer offered to the output. [outputPlayedUs]: what has left the device, as the sink last told the renderer.
     * Audio offered before a level drop has played out once the second passes what the first was at the drop.
     * [NO_OUTPUT_TIME] before either is known. Written by the playback thread only.
     */
    @Volatile var outputOfferedUs: Long = NO_OUTPUT_TIME
    @Volatile var outputPlayedUs: Long = NO_OUTPUT_TIME

    /** How often the output was emptied by a reposition (a seek, a new queue, a stop). */
    @Volatile var outputFlushes: Int = 0
        private set

    /** Playback thread: the output dropped everything it held; its times start over. */
    fun onOutputFlushed() {
        outputOfferedUs = NO_OUTPUT_TIME
        outputPlayedUs = NO_OUTPUT_TIME
        outputFlushes++
    }

    /**
     * The loudest level processed in each recent 100 ms bucket, packed as (shiftedBucket << 20) | (level + LEVEL_OFFSET),
     * in a ring indexed by bucket; 0 is empty. Only the audio thread writes; every slot is atomic.
     */
    private val buckets = AtomicLongArray(BUCKET_SLOTS)

    /**
     * The loudest level the audio thread may be rendering right now, or render next before a level published since
     * reaches it: a block's level is recorded only once it is rendered, and one rendered mid-rise is louder than
     * any before it. [NOTHING_PROCESSED] before the first block.
     */
    @Volatile private var expected = NOTHING_PROCESSED

    /** Audio thread, before a block is rendered: no louder than [levelMillibels], it and the block after it. */
    fun expectProcessed(levelMillibels: Int) {
        expected = levelMillibels
    }

    /**
     * Audio thread, per processed buffer: the loudest level it was rendered at. Mid-rise that is the level reached,
     * not the one it rises to. No allocation; safe for negative [nowMs].
     */
    fun recordProcessed(levelMillibels: Int, nowMs: Long = (System.nanoTime() - originNanos) / 1_000_000L) {
        val bucket = (Math.floorDiv(nowMs, BUCKET_MS) + BUCKET_ORIGIN).coerceIn(1L, MAX_SHIFTED_BUCKET)
        val slot = bucket.mod(BUCKET_SLOTS)
        val packed = buckets.get(slot)
        val level = if (packed != 0L && packed ushr 20 == bucket) maxOf(unpackLevel(packed), levelMillibels) else levelMillibels
        buckets.set(slot, (bucket shl 20) or (level + LEVEL_OFFSET).toLong())
    }

    /** The player released its output: nothing processed is buffered any more. */
    fun forgetProcessed() {
        for (i in 0 until BUCKET_SLOTS) buckets.set(i, 0L)
        expected = NOTHING_PROCESSED
    }

    /**
     * The loudest level among audio processed in the [BUFFERED_WINDOW_MS] up to the newest processed audio (what the
     * output buffer may still hold, also while paused: a level lowered a moment before leaves louder audio queued)
     * and the block being rendered now ([expectProcessed]), in millibels, or [NOTHING_PROCESSED].
     */
    fun bufferedPreamp(): Int {
        // First: a block recorded while this reads is then in one of the two.
        val expected = expected
        var newest = -1L
        for (i in 0 until BUCKET_SLOTS) {
            val packed = buckets.get(i)
            if (packed != 0L) newest = maxOf(newest, packed ushr 20)
        }
        if (newest < 0) return expected
        var loudest = NOTHING_PROCESSED
        for (i in 0 until BUCKET_SLOTS) {
            val packed = buckets.get(i)
            if (packed == 0L || newest - (packed ushr 20) > BUFFERED_WINDOW_MS / BUCKET_MS) continue
            val level = unpackLevel(packed)
            if (loudest == NOTHING_PROCESSED || level > loudest) loudest = level
        }
        // NOTHING_PROCESSED is below every level.
        return maxOf(loudest, expected)
    }

    private fun unpackLevel(packed: Long): Int = (packed and LEVEL_MASK).toInt() - LEVEL_OFFSET

    fun report(rate: Int, minimumGain: Float, now: Long = System.nanoTime()) {
        sampleRate = rate
        val gain = minimumGain.coerceIn(0.000001f, 1f)
        if (lastPeak == Long.MIN_VALUE || now - lastPeak >= HOLD_NANOS || gain <= heldGain) {
            heldGain = gain
            lastPeak = now
        }
        lastReport = now
    }

    fun snapshot(now: Long = System.nanoTime()): EqualizerProcessingState {
        val recent = lastReport != Long.MIN_VALUE && now - lastReport <= STALE_NANOS
        return EqualizerProcessingState(sampleRate.takeIf { it > 0 },
            if (recent && heldGain < 1f) (-20 * log10(heldGain.toDouble())).toFloat() else 0f)
    }

    companion object {
        const val NOTHING_PROCESSED = Int.MIN_VALUE

        /**
         * A linear gain in millibels, rounded up: never quieter than the gain itself, so a guard measured from it
         * is never too shallow. A gain that is a whole number of millibels (every steady level) stays that number.
         */
        fun millibelsAtLeast(gain: Double): Int = when {
            gain.isNaN() || gain >= 1.0 -> 0
            gain <= 0.0 -> SoftwareEqualizerSettings.MIN_PREAMP_MILLIBELS
            else -> ceil(2000.0 * log10(gain) - 1e-6).toInt()
                .coerceIn(SoftwareEqualizerSettings.MIN_PREAMP_MILLIBELS, SoftwareEqualizerSettings.MAX_PREAMP_MILLIBELS)
        }
        const val NO_OUTPUT_TIME = Long.MIN_VALUE
        private const val BUCKET_MS = 100L
        /** Two and a half seconds of buckets: more than the window, so it never wraps onto itself. */
        private const val BUCKET_SLOTS = 25
        /** Longer than Media3's largest PCM AudioTrack buffer (750 ms) and the stage outputs before it. */
        const val BUFFERED_WINDOW_MS = 1_500L
        private const val BUCKET_ORIGIN = 1L shl 41
        private const val MAX_SHIFTED_BUCKET = (1L shl 42) - 1
        private const val LEVEL_OFFSET = 1 shl 19
        private const val LEVEL_MASK = (1L shl 20) - 1
        private const val HOLD_NANOS = 400_000_000L
        private const val STALE_NANOS = 500_000_000L
    }
}
