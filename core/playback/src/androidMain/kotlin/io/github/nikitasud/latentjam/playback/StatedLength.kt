/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import androidx.media3.common.C
import androidx.media3.common.Player
import androidx.media3.common.Timeline
import java.util.concurrent.ConcurrentHashMap

/**
 * How long Media3 lets a track play on past its stated length before it calls the player stuck and stops with an
 * error, which the app answers by moving to the next row.
 *
 * An MP3 of variable bitrate without a Xing or VBRI header states a length worked out from its first frame alone, and
 * may hold several times as much. Media3's own minute cut such a track off. A day is longer than any one file plays,
 * so only a player that never ends is stopped by it; a position that stands still has a detector of its own, left as it is.
 * Not [Int.MAX_VALUE], which reads as "off": Media3 then no longer holds the wake lock it takes by default.
 */
internal const val PLAYING_PAST_STATED_END_TIMEOUT_MS: Int = 24 * 60 * 60 * 1000

/**
 * The files whose audio was found to run on past the length they state, each with that length. The loader finds it out
 * well before the sound gets there: it reads up to 50 seconds ahead.
 *
 * No seam may be placed by such a length: a fade to it ends in silence while the track still plays, and an overlap
 * starts the next track in the middle of this one. Kept with the length, so a file replaced by another under the same
 * address is judged anew. Written on the loading threads, read on the playback and the main one.
 */
internal class UnderstatedLengths {
    private val known = ConcurrentHashMap.newKeySet<Pair<String, Long>>()

    /** What readings that did not begin at the start of their file found, each for as long as it lasts. */
    private val passing = ConcurrentHashMap<Any, Pair<String, Long>>()

    fun add(uri: String, statedUs: Long) {
        known.add(uri to statedUs)
    }

    /** Found by [reading], whose times are only near the truth: it holds until [forget]. */
    fun addFor(reading: Any, uri: String, statedUs: Long) {
        passing[reading] = uri to statedUs
    }

    fun forget(reading: Any) {
        passing.remove(reading)
    }

    private fun isEmpty(): Boolean = known.isEmpty() && passing.isEmpty()

    fun contains(uri: String?, statedUs: Long): Boolean {
        if (isEmpty() || uri == null || statedUs == C.TIME_UNSET) return false
        val file = uri to statedUs
        return file in known || passing.containsValue(file)
    }

    fun contains(window: Timeline.Window): Boolean =
        !isEmpty() && contains(window.mediaItem.localConfiguration?.uri?.toString(), window.durationUs)

    /** Whether the track [player] is on runs past the length it states. */
    fun containsCurrentOf(player: Player): Boolean {
        if (isEmpty()) return false
        val timeline = player.currentTimeline
        val index = player.currentMediaItemIndex
        return index in 0 until timeline.windowCount && contains(timeline.getWindow(index, Timeline.Window()))
    }

    companion object {
        /** The process's one list: every player of the app reads its files through [DecodedPcmExtractorsFactory]. */
        val shared = UnderstatedLengths()
    }
}

/**
 * Compares the audio one opened file yields with the length it states. Loading thread only, but for [released].
 *
 * Only a reading begun at the start of the file knows its times. After a seek an MP3's are taken from the table of its
 * Xing header, a hundred entries in steps of a 256th of the file, or from a constant bitrate: from about ten minutes
 * on, a file that states its true length ended seconds past it. In that play the sound does end later than the
 * position says, so no seam is placed by it; the next play of the file is judged anew.
 */
internal class StatedLengthCheck(private val uri: String, private val lengths: UnderstatedLengths = UnderstatedLengths.shared) {
    private var statedUs = C.TIME_UNSET
    private var furthestUs = 0L
    private var fromStart = true

    /** Reading goes on at [timeUs]. */
    fun sought(timeUs: Long) {
        furthestUs = 0L
        fromStart = timeUs <= 0L
        if (fromStart) lengths.forget(this)
    }

    /** The file is closed: its play is over. */
    fun released() {
        lengths.forget(this)
    }

    fun stated(durationUs: Long) {
        if (durationUs == statedUs) return
        statedUs = durationUs
        check()
    }

    /** A sample that plays at [timeUs] was read. */
    fun read(timeUs: Long) {
        if (timeUs <= furthestUs) return
        furthestUs = timeUs
        check()
    }

    private fun check() {
        if (statedUs == C.TIME_UNSET || statedUs <= 0L) return
        if (furthestUs <= statedUs + STATED_LENGTH_SLACK_MS * 1000L) return
        if (fromStart) lengths.add(uri, statedUs) else lengths.addFor(this, uri, statedUs)
    }
}

/** Where this queue starts in its first track; see [reachableStartMs]. */
internal fun MediaPlaybackResume.startPositionMs(): Long =
    reachableStartMs(positionMs, tracks.getOrNull(startIndex)?.durationMs)

/**
 * Where a track saved at [positionMs] starts again. Past the length it states no place in the file can be named: Media3
 * takes such a start for the end, and Play moved on to the next track with the rest of this one unheard. It starts
 * from the beginning instead.
 */
internal fun reachableStartMs(positionMs: Long, statedMs: Long?): Long =
    if (statedMs != null && statedMs > 0L && positionMs > statedMs + STATED_LENGTH_SLACK_MS) 0L else positionMs
