/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.nestedscroll.NestedScrollConnection
import androidx.compose.ui.input.nestedscroll.NestedScrollSource
import io.github.nikitasud.latentjam.library.tags.LyricLine
import io.github.nikitasud.latentjam.playback.NowPlaying
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlin.time.Duration.Companion.seconds
import kotlin.time.TimeMark
import kotlin.time.TimeSource

/** Build once per lyrics source; position ticks only need a binary search through timed rows. */
internal class LyricsTimeline(val lines: List<LyricLine>) {
    private val timedLines = lines.mapIndexedNotNull { index, line ->
        line.timeMs?.let { it to index }
    }.sortedBy { it.first }

    /** Index in time order of the first cue that has yet to light up, skipping ties together. */
    private fun nextCue(positionMs: Long): Int {
        val position = positionMs.coerceAtLeast(0L)
        val cue = if (position > Long.MAX_VALUE - LYRICS_LEAD_MS) Long.MAX_VALUE else position + LYRICS_LEAD_MS
        var low = 0
        var high = timedLines.size
        while (low < high) {
            val middle = low + (high - low) / 2
            if (timedLines[middle].first <= cue) low = middle + 1 else high = middle
        }
        return low
    }

    fun activeIndexAt(positionMs: Long): Int =
        timedLines.getOrNull(nextCue(positionMs) - 1)?.second ?: -1

    /** Playback time at the next highlight change, or null when only a seek can change it. */
    fun nextChangeAfter(positionMs: Long): Long? =
        timedLines.getOrNull(nextCue(positionMs))?.first?.minus(LYRICS_LEAD_MS)

    /**
     * The rows lit at [positionMs]: the active line with every line of its own time, and one unstamped line right
     * under them. A text in two languages has each line twice, with one stamp ("[00:12.00]原文" and
     * "[00:12.00]translation") or with the translation unstamped below: only the last row of such a group was lit
     * and scrolled to. Several unstamped lines in a row are not a translation (the credits under the last cue, a
     * stanza with one stamp) and stay unlit. Empty before the first cue.
     */
    fun litAt(positionMs: Long): IntRange {
        val active = activeIndexAt(positionMs)
        val time = lines.getOrNull(active)?.timeMs ?: return IntRange.EMPTY
        var first = active
        while (first > 0 && lines[first - 1].timeMs == time) first--
        var last = active
        while (last + 1 < lines.size && lines[last + 1].timeMs == time) last++
        fun unstamped(index: Int) = lines.getOrNull(index)?.let { it.timeMs == null && it.text.isNotBlank() } == true
        if (unstamped(last + 1) && !unstamped(last + 2)) last++
        return first..last
    }
}

/**
 * Between coarse playback updates only a cue can change the highlight. Sleep until that cue,
 * replacing the pending wait on a seek, pause or fresh position. A late wake skips straight to
 * the current cue instead of replaying missed ones.
 */
internal suspend fun LyricsTimeline.followPlayhead(
    states: Flow<NowPlaying>,
    clock: TimeSource = TimeSource.Monotonic,
    highlight: (IntRange) -> Unit,
) {
    states.map { it.positionMs to it.isPlaying }.distinctUntilChanged().collectLatest { (start, playing) ->
        val anchor = start.coerceAtLeast(0L)
        val since = clock.markNow()
        var position = anchor
        highlight(litAt(position))
        while (playing) {
            val next = nextChangeAfter(position) ?: break
            // A fresh playback sample can arrive just before a cue. Rate-limit only
            // consecutive timer wakes, and allow for sub-millisecond clock rounding.
            val minimum = if (position == anchor) 1L else MIN_LYRIC_INTERVAL_MS
            delay((next - position).coerceAtLeast(minimum))
            val elapsed = since.elapsedNow().inWholeMilliseconds.coerceAtMost(Long.MAX_VALUE - anchor)
            position = maxOf(next, anchor + elapsed)
            highlight(litAt(position))
        }
    }
}

internal data class LyricsFollowRequest(
    val activeIndex: Int,
    val interacting: Boolean,
    val interactionEndedAt: TimeMark?,
    val viewportHeight: Int,
    val reduceMotion: Boolean,
)

/**
 * A hold expires even if playback is paused or the same lyric lasts a long time. A new touch,
 * cue, or layout cancels any pending scroll and recalculates the remaining hold from its end.
 */
internal suspend fun followLyrics(
    requests: Flow<LyricsFollowRequest>,
    scroll: suspend (LyricsFollowRequest) -> Unit,
) {
    requests.collectLatest { request ->
        if (request.activeIndex < 0 || request.interacting || request.viewportHeight <= 0) return@collectLatest
        request.interactionEndedAt?.let { endedAt ->
            val remaining = LYRICS_SCROLL_HOLD - endedAt.elapsedNow()
            if (remaining.isPositive()) delay(remaining)
        }
        scroll(request)
    }
}

/**
 * Reports every scroll of the lyrics that the follower did not make, whatever asked for it: a finger, a wheel, a page
 * key, focus moved by a keyboard, or a screen reader, which sends no touch at all. All of these pass through the
 * list's nested scrolling; the follower moves the list's state itself and never does, nor does a new song. It only
 * watches, and takes no part of a scroll.
 */
internal class LyricsReadingScrolls(private val onScroll: () -> Unit) : NestedScrollConnection {
    override fun onPreScroll(available: Offset, source: NestedScrollSource): Offset {
        if (available != Offset.Zero) onScroll()
        return Offset.Zero
    }
}

/** Lines light up slightly before they are sung. */
private const val LYRICS_LEAD_MS = 150L
private const val MIN_LYRIC_INTERVAL_MS = 120L
private val LYRICS_SCROLL_HOLD = 4.seconds
