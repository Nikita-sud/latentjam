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

    /** Play next or Add to queue put [track] into a player that was empty before it, or was not. */
    fun queued(track: TrackDescriptor, insertion: SourceQueueInsertion, playerWasEmpty: Boolean) {
        // Rows queued before the player was emptied left with the rest of that queue.
        if (playerWasEmpty && restores == 0) rows.clear()
        if (playerWasEmpty || restores > 0 || rows.isNotEmpty()) rows += HandQueuedRow(track, insertion)
    }

    /** The queue lost its last row of these tracks. */
    fun removed(gone: (TrackId) -> Boolean) {
        rows.removeAll { gone(it.track.id) }
    }

    fun restoreBegins() {
        restores++
    }

    /** The restore installed its queue, or gave way to another: either way nothing waits for it any more. */
    fun restoreEnds() {
        restores = (restores - 1).coerceAtLeast(0)
        if (restores == 0) rows.clear()
    }

    /** Another queue took the player. */
    fun clear() {
        rows.clear()
    }

    fun take(): List<HandQueuedRow> = rows.toList().also { rows.clear() }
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
