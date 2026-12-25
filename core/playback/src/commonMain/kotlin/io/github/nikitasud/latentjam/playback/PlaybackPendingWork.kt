/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive

/**
 * Main-thread-owned fence for a move to the next row that must wait for SMART planning: a Next, or the natural end of
 * a track. A Next that is superseded is gone. An end is not: the track is over, so its move stays owed ([owesMoveFrom])
 * until it is made or the listener does something else with the track, and is asked for again ([afterEnd]).
 */
internal class PendingPlaybackAdvance {
    private var revision = 0L

    /** The playback item that played out and has not been moved on from, or null. */
    private var endedItem: Long? = null

    /** The newest debt booked, so that the request behind an older one leaves it alone. */
    private var debt = 0L

    /** [item] played out while playing: playback owes the move to the next row. */
    fun ended(item: Long) {
        endedItem = item
        debt++
    }

    /** The track was sought or started again: it is no longer one that has just played out. */
    fun endTakenBack() { endedItem = null }

    /** Whether [item], the current one, played out and playback has not moved on. An item loaded since owes nothing. */
    fun owesMoveFrom(item: Long): Boolean = endedItem == item

    /** The item called [from] is called [to] from now on. A move owed for it stays owed, for as long as it was to be. */
    fun renumbered(from: Long, to: Long) {
        if (endedItem == from) endedItem = to
    }

    /** A newer transport action or native item transition supersedes the pending command. */
    fun invalidate() { revision++ }

    suspend fun afterPlanning(plan: suspend () -> Unit, advance: () -> Unit) {
        val requestedRevision = revision
        plan()
        currentCoroutineContext().ensureActive()
        if (requestedRevision == revision) advance()
    }

    /**
     * Makes the move owed for [item] once [plan] is through. May be asked for again after whatever superseded it, also
     * while an earlier request still waits: the first to come through moves on, and then [stands] (still playing, and
     * [item] still the current one) is false for the rest.
     */
    suspend fun afterEnd(item: Long, stands: () -> Boolean, plan: suspend () -> Unit, advance: () -> Unit) {
        if (!owesMoveFrom(item) || !stands()) return
        afterPlanning(plan) { if (owesMoveFrom(item) && stands()) advance() }
    }

    /**
     * [item] played out: runs [plan], then [advance], and the move is owed only until then, unless the song
     * ended once more or was asked for again meanwhile: that debt is the newer request's. [advance] is called also
     * after an [invalidate] and has to look for itself whether the song still rests at its end. Media3's controller
     * reports a row removed or moved elsewhere in the queue as a jump once the session answers, so there an
     * invalidation does not say that the listener did something with the track.
     */
    suspend fun whileEndPlans(item: Long, plan: suspend () -> Unit, advance: () -> Unit) {
        ended(item)
        val booked = debt
        plan()
        currentCoroutineContext().ensureActive()
        advance()
        if (debt == booked) endTakenBack()
    }
}

/**
 * Whether a top-up whose choice was refused, because the queue or the library changed while the chooser worked, plans
 * anew instead of giving up. It does while no row follows the playing one: a Next or the end of the track may be waiting
 * for this very top-up, and makes its move as soon as it is through, before the one the change itself asked for.
 */
internal fun smartTopUpStartsAnew(mode: ShuffleMode, queueSize: Int, currentIndex: Int): Boolean =
    mode == ShuffleMode.SMART && smartQueueNeedsTopUp(queueSize, currentIndex, lookahead = 1)

/** Failed inference is an abstention; cancelled inference must never append a fallback row. */
internal suspend fun <T : Any> awaitPlaybackRecommendation(
    recommend: suspend () -> T?,
): T? {
    currentCoroutineContext().ensureActive()
    val chosen = try {
        recommend()
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (_: Exception) {
        null
    } catch (exhausted: Error) {
        // Only the heap running out (which common Kotlin cannot name): the callers' scopes have no handler, so it
        // ended the process and the music for one queue row. Any other Error is a bug and goes on.
        if (exhausted::class.simpleName != "OutOfMemoryError") throw exhausted
        null
    }
    currentCoroutineContext().ensureActive()
    return chosen
}

/** Immutable metadata reused by progress ticks; queue work happens only after structural edits. */
internal class PlaybackContinuationSnapshot {
    private var lastQueue: List<TrackDescriptor>? = null
    private var lastIds: Set<TrackId> = emptySet()

    fun get(queue: List<TrackDescriptor>, continuationIds: MutableSet<TrackId>): Set<TrackId> {
        if (queue === lastQueue && continuationIds == lastIds) return lastIds
        if (continuationIds.isNotEmpty()) {
            continuationIds.retainAll(queue.mapTo(HashSet()) { it.id })
        }
        lastQueue = queue
        lastIds = continuationIds.toSet()
        return lastIds
    }
}
