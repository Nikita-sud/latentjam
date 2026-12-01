/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import java.util.concurrent.atomic.AtomicLongArray
import kotlin.math.log10

/** Audio-owned primitive writes; UI snapshots are allocated only by an active collector. */
internal class EqualizerMeter {
    @Volatile private var sampleRate = 0
    @Volatile private var heldGain = 1f
    @Volatile private var lastReport = Long.MIN_VALUE
    private var lastPeak = Long.MIN_VALUE

    /** Recent processed levels, each packed as (milliseconds << 20) | (level + LEVEL_OFFSET); 0 is empty. */
    private val recent = AtomicLongArray(RECENT_SLOTS)
    @Volatile private var recentNext = 0
    @Volatile private var lastRecorded = NOTHING_PROCESSED
    @Volatile private var lastRecordedMs = 0L

    /** Audio thread, per processed buffer: the level it was rendered at. No allocation. */
    fun recordProcessed(levelMillibels: Int, nowMs: Long = System.nanoTime() / 1_000_000L) {
        if (levelMillibels == lastRecorded && nowMs - lastRecordedMs < RECORD_REFRESH_MS) return
        lastRecorded = levelMillibels
        lastRecordedMs = nowMs
        val slot = recentNext
        recent.set(slot, (nowMs shl 20) or (levelMillibels + LEVEL_OFFSET).toLong())
        recentNext = (slot + 1) % RECENT_SLOTS
    }

    /** The player released its output: nothing processed is buffered any more. */
    fun forgetProcessed() {
        for (i in 0 until RECENT_SLOTS) recent.set(i, 0L)
        lastRecorded = NOTHING_PROCESSED
    }

    /**
     * The loudest level among audio processed in the last [BUFFERED_WINDOW_MS] (what the output buffer may still
     * hold: a level lowered a moment ago leaves louder audio queued), in millibels, or [NOTHING_PROCESSED].
     */
    fun bufferedPreamp(nowMs: Long = System.nanoTime() / 1_000_000L): Int {
        var loudest = NOTHING_PROCESSED
        var newestMs = -1L
        var newestLevel = NOTHING_PROCESSED
        for (i in 0 until RECENT_SLOTS) {
            val packed = recent.get(i)
            if (packed == 0L) continue
            val ms = packed ushr 20
            val level = (packed and LEVEL_MASK).toInt() - LEVEL_OFFSET
            if (ms > newestMs) { newestMs = ms; newestLevel = level }
            if (nowMs - ms <= BUFFERED_WINDOW_MS && (loudest == NOTHING_PROCESSED || level > loudest)) loudest = level
        }
        // Older than the window: the newest level is still what the paused buffer holds.
        return if (loudest == NOTHING_PROCESSED) newestLevel else maxOf(loudest, newestLevel)
    }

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
        private const val RECENT_SLOTS = 16
        private const val RECORD_REFRESH_MS = 250L
        /** Longer than Media3's largest PCM AudioTrack buffer (750 ms) and the stage outputs before it. */
        const val BUFFERED_WINDOW_MS = 1_500L
        private const val LEVEL_OFFSET = 1 shl 19
        private const val LEVEL_MASK = (1L shl 20) - 1
        private const val HOLD_NANOS = 400_000_000L
        private const val STALE_NANOS = 500_000_000L
    }
}
