/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId

/** A row the listener queued by hand, and where. */
internal data class HandQueuedRow(val track: TrackDescriptor, val insertion: SourceQueueInsertion)

/**
 * What the listener queued by hand while the saved queue was not in the player yet: into an empty player, or while a
 * restore prepared. The restore replaces the whole queue, so it adds these rows to the saved one instead of
 * dropping them. Main thread only.
 */
internal class RowsAwaitingRestore {
    private val rows = mutableListOf<HandQueuedRow>()
    private var restores = 0

    /** Rows sent to a player that has a queue and does not show them there yet. */
    private val onTheirWay = mutableListOf<HandQueuedRow>()

    /** Whether the player holds nothing but what was queued into it while it was empty, and has not played it. */
    private var alone = false

    /**
     * Play next or Add to queue put [track] into a player that was empty before it, or was not. [shownLater]: the
     * player's queue will have it only after a while, which [shown] tells.
     */
    fun queued(track: TrackDescriptor, insertion: SourceQueueInsertion, playerWasEmpty: Boolean, shownLater: Boolean = false) {
        // Rows queued before the player was emptied left with the rest of that queue.
        if (playerWasEmpty && restores == 0) rows.clear()
        val row = HandQueuedRow(track, insertion)
        if (playerWasEmpty || restores > 0 || rows.isNotEmpty()) rows += row else if (shownLater) onTheirWay += row
        if (playerWasEmpty) alone = true
    }

    /**
     * Whether what the player holds may still join the saved queue ([NowPlaying.awaitsSavedQueue]). Once the
     * listener plays it, it is the queue they chose.
     */
    fun awaitsSavedQueue(playing: Boolean): Boolean {
        if (alone && playing) {
            alone = false
            if (restores == 0) rows.clear()
        }
        return alone
    }

    /** The rows a queue taking the player now has to bring along; none once the listener plays them ([awaitsSavedQueue]). */
    fun waiting(playing: Boolean): List<HandQueuedRow> = if (awaitsSavedQueue(playing)) rows.toList() else emptyList()

    /** The player's queue changed and holds the tracks [inQueue] by now. */
    fun shown(inQueue: () -> Set<TrackId>) {
        if (onTheirWay.isEmpty()) return
        val ids = inQueue()
        onTheirWay.removeAll { it.track.id in ids }
    }

    /** The queue lost its last row of these tracks. */
    fun removed(gone: (TrackId) -> Boolean) {
        onTheirWay.removeAll { gone(it.track.id) }
        rows.removeAll { gone(it.track.id) }
    }

    /** The queue being restored was made from what the player shows: a row still on its way there is not in it. */
    fun restoreBegins() {
        if (restores == 0) rows += onTheirWay
        onTheirWay.clear()
        restores++
    }

    /**
     * The restore installed its queue, or gave way to another: either way nothing waits for it any more. One that
     * was [cutShort] is made again, and the rows that are alone in the player go on waiting for that one.
     */
    fun restoreEnds(cutShort: Boolean) {
        restores = (restores - 1).coerceAtLeast(0)
        if (restores == 0 && !(cutShort && alone)) clear()
    }

    /** Another queue took the player. */
    fun clear() {
        rows.clear()
        onTheirWay.clear()
        alone = false
    }

    /** The rows for the saved queue that is now installed. */
    fun take(): List<HandQueuedRow> = rows.toList().also { clear() }
}

/** This queue with [queued] added the way the player adds them: Play next right after the current row, the latest first. */
internal fun <T> List<T>.withHandQueued(currentIndex: Int, queued: List<HandQueuedRow>, row: (TrackDescriptor) -> T): List<T> {
    if (queued.isEmpty()) return this
    val result = toMutableList()
    for (added in queued) {
        when (added.insertion) {
            SourceQueueInsertion.PLAY_NEXT -> result.add((currentIndex + 1).coerceIn(0, result.size), row(added.track))
            SourceQueueInsertion.APPEND -> result.add(row(added.track))
        }
    }
    return result
}

/** The source of a restored queue once [queued] is added to it; see [sourceQueueAfterManualInsert]. */
internal fun sourceWithHandQueued(
    source: List<TrackDescriptor>,
    currentId: TrackId?,
    queued: List<HandQueuedRow>,
): List<TrackDescriptor> = queued.fold(source) { rows, added ->
    sourceQueueAfterManualInsert(rows, currentId, added.track, added.insertion)
}
