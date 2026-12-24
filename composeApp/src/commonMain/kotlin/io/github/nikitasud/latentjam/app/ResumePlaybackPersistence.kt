/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.playback.NowPlaying
import io.github.nikitasud.latentjam.playback.PlaybackController
import io.github.nikitasud.latentjam.playback.PlaybackStart
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import kotlin.concurrent.Volatile
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.dropWhile
import kotlinx.coroutines.flow.emitAll
import kotlinx.coroutines.flow.filter
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.merge
import kotlinx.coroutines.flow.transformWhile

/**
 * Startup must not erase a saved session; emptying an established queue must erase it. While [hold] keeps a
 * queue that was restored without some of its rows, what is written is the stored queue, not the shortened one.
 * Rows that wait to join the stored queue ([claim]) are not written over it.
 */
internal fun Flow<ResumePlayback?>.resumePlaybackWrites(
    hold: MutableStateFlow<HeldResumeQueue?>? = null,
    claim: SavedQueueClaim = savedQueueClaim,
): Flow<ResumePlayback?> =
    withoutRowsAwaiting(claim).dropWhile { it == null }.map { live -> hold?.storedFor(live) ?: live }.distinctUntilChanged()

/**
 * The saved session's claim to the player at launch. Until the launch restore has run its course, a track queued into
 * the empty player is no new session: the restore adds it to the saved queue. Stored at once, it replaced that queue,
 * which was then gone for good if the restore was cut short, or never came.
 *
 * It ends when the restore is done, or as soon as another session is stored: the saved one is then replaced anyway.
 * A process no screen has opened makes no launch restore, so there it never begins.
 */
internal class SavedQueueClaim {
    @Volatile private var now: (() -> NowPlaying)? = null

    private val settledOnce = MutableStateFlow(false)
    val settled: StateFlow<Boolean> = settledOnce

    /** A screen is open and will restore the saved session, once per process. [now] is what the player shows. */
    fun open(now: () -> NowPlaying) {
        this.now = now
    }

    val owed: Boolean get() = now != null && !settledOnce.value

    fun settle() {
        settledOnce.value = true
    }

    /** Whether [live] only waits for the saved queue. */
    fun holdsBack(live: ResumePlayback): Boolean =
        owed && (now?.invoke()?.awaitsSavedQueue == true || isOvertaken(live))

    /**
     * Whether the player has another queue by now, and [live] was on its way when that one came. [live] can be let
     * go: the player's state only ever moves on, and the session made of the newer one is still to come.
     */
    fun isOvertaken(live: ResumePlayback): Boolean {
        val queue = now?.invoke()?.queue ?: return false
        return live.queueTrackIds.isNotEmpty() && live.queueTrackIds.size != queue.size
    }
}

/** This process's claim: opened and settled by the launch restore, read by the writer of the saved session. */
internal val savedQueueClaim = SavedQueueClaim()

private sealed interface SessionEvent {
    class Live(val session: ResumePlayback?) : SessionEvent
    data object ClaimSettled : SessionEvent
    data object Ended : SessionEvent
}

/** The live sessions without those [claim] holds back; the last of them follows if the claim ends with it still live. */
private fun Flow<ResumePlayback?>.withoutRowsAwaiting(claim: SavedQueueClaim): Flow<ResumePlayback?> = flow {
    var heldBack: ResumePlayback? = null
    val live = flow<SessionEvent> {
        this@withoutRowsAwaiting.collect { emit(SessionEvent.Live(it)) }
        emit(SessionEvent.Ended)
    }
    val events = merge(live, claim.settled.filter { it }.map { SessionEvent.ClaimSettled })
    emitAll(
        events.transformWhile { event ->
            when (event) {
                is SessionEvent.Live -> {
                    val session = event.session
                    heldBack = session?.takeIf(claim::holdsBack)
                    if (heldBack == null) {
                        if (session != null) claim.settle()
                        emit(session)
                    }
                }
                SessionEvent.ClaimSettled -> {
                    heldBack?.takeUnless(claim::isOvertaken)?.let { emit(it) }
                    heldBack = null
                }
                SessionEvent.Ended -> Unit
            }
            event !is SessionEvent.Ended
        },
    )
}

/**
 * A saved session restored from a library scan that could not see every song (a card that is out or still being
 * checked, a grant that is missing): the player got the rows that could be found, and the stored queue keeps the
 * others, so they are back with the storage. Without this the shortened queue was written over the stored one at
 * once and the missing rows were gone for good.
 *
 * It lasts while the player's queue is still the restored rows, with or without rows added after them (a SMART
 * top-up). Any other queue is the listener's new one and is stored as it is.
 */
internal class HeldResumeQueue(
    /** The session as it was stored when it was restored. */
    val saved: ResumePlayback,
    /** For each restored row, its place in [saved]'s queue. */
    val restoredIndices: List<Int>,
    /** What the player said of the listener's hand when the hold was made; null where that was not taken. */
    val madeAt: ResumeHoldMoment? = null,
) {
    /** The ids of the rows the player was given, in order. */
    val restoredIds: List<String> = restoredIndices.map { saved.queueTrackIds[it] }

    /** The stored rows the player was not given. */
    private val missingIds: Set<String> = saved.queueTrackIds.toHashSet().apply { removeAll(restoredIds.toSet()) }

    /** The last live queue merged and its result: the live list is the same instance until the queue changes. */
    @Volatile private var merged: Pair<List<String>, List<String>?>? = null

    /**
     * Whether [liveIds] is still the restored queue, possibly with rows added after it. A row the player was not
     * given is not such an addition: with it the queue is the stored one coming back, not the restored one grown.
     */
    fun holds(liveIds: List<String>): Boolean =
        liveIds.size >= restoredIds.size && liveIds.subList(0, restoredIds.size) == restoredIds &&
            (restoredIds.size until liveIds.size).none { liveIds[it] in missingIds }

    /**
     * What to store while the player shows [live]: the stored queue with the rows added since after it, and the
     * live track, position, mode and source. Null when [live] is another queue.
     */
    fun storedFor(live: ResumePlayback): ResumePlayback? {
        val liveIds = live.queueTrackIds
        val queue = merged?.takeIf { it.first === liveIds }?.second ?: run {
            val result = when {
                !holds(liveIds) -> null
                liveIds.size == restoredIds.size -> saved.queueTrackIds
                else -> saved.queueTrackIds + liveIds.subList(restoredIds.size, liveIds.size)
            }
            merged = liveIds to result
            result
        } ?: return null
        val index = live.queueIndex
        return saved.copy(
            trackId = live.trackId,
            shuffleMode = live.shuffleMode,
            positionMs = live.positionMs,
            sourceKind = live.sourceKind,
            sourceName = live.sourceName,
            sourceReference = live.sourceReference,
            queueTrackIds = queue,
            queueIndex = when {
                index < 0 -> index
                index < restoredIndices.size -> restoredIndices[index]
                else -> saved.queueTrackIds.size + (index - restoredIndices.size)
            },
            smartContinuationIds = saved.smartContinuationIds.plusNew(live.smartContinuationIds),
            smartPlanPositions = if (saved.smartPlanPositions.keys.containsAll(live.smartPlanPositions.keys)) {
                saved.smartPlanPositions
            } else {
                live.smartPlanPositions + saved.smartPlanPositions
            },
        )
    }

    private fun Set<String>.plusNew(other: Set<String>): Set<String> = if (containsAll(other)) this else this + other
}

/**
 * The hold for a session about to be restored with the rows at [restoredIndices] of its stored queue: null when
 * the scan can vouch for itself ([authoritative]: what it does not show is gone), or when it shows every row of
 * the queue and of its source ([known]).
 */
internal fun heldResumeQueue(
    saved: ResumePlayback,
    restoredIndices: List<Int>,
    known: (String) -> Boolean,
    authoritative: Boolean,
    madeAt: ResumeHoldMoment? = null,
): HeldResumeQueue? {
    if (authoritative || restoredIndices.isEmpty()) return null
    val shortened = restoredIndices.size < saved.queueTrackIds.size || saved.sourceQueueTrackIds.any { !known(it) }
    return if (shortened) HeldResumeQueue(saved, restoredIndices, madeAt) else null
}

/**
 * Where a restored session starts in its track. A queue that played out with repeat off was saved at the very end
 * of its last track. Restored there, Play sounded nothing (iOS played one frame and paused; on Android a headset,
 * tile or widget press after the process had gone ended at once) and only a second press started the track again.
 * Such a session starts its last track from the beginning. Any other row keeps its place, its end too: Play there
 * moves on to the next track.
 */
internal fun restoredPositionMs(savedMs: Long, track: TrackDescriptor?, lastRow: Boolean): Long {
    val saved = savedMs.coerceAtLeast(0L)
    val duration = track?.durationMs?.takeIf { it > 0 } ?: return saved
    val playedOutFrom = (duration - PLAYED_OUT_MARGIN_MS).coerceAtLeast(duration / 2)
    return if (lastRow && saved >= playedOutFrom) 0L else saved
}

private const val PLAYED_OUT_MARGIN_MS = 1_500L

/** The row a restored queue starts on, among the rows the library still has, and the place in its track. */
internal class ResumeStart(val index: Int, val positionMs: Long)

/**
 * Where [saved]'s queue starts when it is restored with [resolved], its stored rows the library still has (each
 * with its place in the stored queue): on the saved row, at the saved place ([restoredPositionMs]). Null when the
 * saved row is not among them, with one exception. A saved track that is gone for good (the scan can vouch for
 * itself, [authoritative], and the library does not have it at all, not [trackKnown]) took the whole queue with
 * it: the player was empty at every launch until another queue was started. The rest of the queue starts on the
 * row that followed it, from the beginning, or on the last row when none followed. A track the library has but
 * does not show now (hidden, its folder switched off, its file being repaired after an interrupted save) is
 * [trackKnown]: its queue is not touched, and comes back with it.
 */
internal fun resumeStart(
    saved: ResumePlayback,
    resolved: List<Pair<Int, TrackDescriptor>>,
    authoritative: Boolean,
    trackKnown: Boolean,
): ResumeStart? {
    val own = resolved.indexOfFirst { (stored, track) -> stored == saved.queueIndex && track.id.value == saved.trackId }
        .takeIf { it >= 0 } ?: resolved.indexOfFirst { it.second.id.value == saved.trackId }
    if (own >= 0) {
        return ResumeStart(own, restoredPositionMs(saved.positionMs, resolved[own].second, lastRow = own == resolved.lastIndex))
    }
    if (!authoritative || trackKnown || resolved.isEmpty() || saved.queueIndex < 0) return null
    return ResumeStart(resolved.count { it.first < saved.queueIndex }.coerceAtMost(resolved.lastIndex), 0L)
}

/**
 * What the player said of the listener's hand at one moment: how many requests this app had made of it
 * ([PlaybackController.userPlaybackRevision]; it stays 0 where the player reports a start at once) and the start
 * at the playhead.
 */
internal class ResumeHoldMoment(val userPlaybackRevision: Long, val startSequence: Long?)

internal fun PlaybackController.resumeHoldMoment(): ResumeHoldMoment =
    ResumeHoldMoment(userPlaybackRevision, state.value.playbackStart?.sequence)

/**
 * Whether the listener has used the player since [made]. Putting the stored queue back loads it paused and, on
 * Android, cancels a play request still preparing its queue and a Next still waiting for its track: over the
 * listener's own command that would be a tap that does nothing.
 *
 * Any request this app made of the player counts ([userPlaybackRevision]), at once, before the player shows
 * anything of it. Where requests are not counted, a new start with a cause counts ([start]): a pick, Next,
 * Previous, or a track that followed while playing. The start a restore itself makes has no cause. A hold whose
 * moment was not taken ([made] null: a resume no screen started, which the listener asked for) always counts.
 */
internal fun listenerActedSince(made: ResumeHoldMoment?, userPlaybackRevision: Long, start: PlaybackStart?): Boolean {
    if (made == null || userPlaybackRevision != made.userPlaybackRevision) return true
    return start != null && start.sequence != made.startSequence && start.cause != null
}

/** Whether [now] is a player at rest: no sound and no intent to play (buffering after Play, or a seek, shows Pause). */
private fun NowPlaying.atRest(): Boolean = !isPlaying && !showPauseButton

/** Whether the stored queue may be put back over the held one right now; see [listenerActedSince]. */
internal fun PlaybackController.atRestSince(made: ResumeHoldMoment?): Boolean =
    state.value.let { now -> now.atRest() && !listenerActedSince(made, userPlaybackRevision, now.playbackStart) }

/**
 * The player's state once it is at rest, for putting the stored queue back over a held one; null as soon as the
 * listener has used the player since [made], however long ago. The hold then simply stays, and the next start
 * of the app restores the stored queue.
 */
internal suspend fun awaitRestForHeldQueue(playback: PlaybackController, made: ResumeHoldMoment?): NowPlaying? {
    val now = playback.state.first { now ->
        listenerActedSince(made, playback.userPlaybackRevision, now.playbackStart) || now.atRest()
    }
    return now.takeIf { it.atRest() && !listenerActedSince(made, playback.userPlaybackRevision, it.playbackStart) }
}

/** The hold of this process, if a restore made one: set by the restore, read by the writer of the saved session. */
internal val resumeQueueHold = MutableStateFlow<HeldResumeQueue?>(null)

/** What to write for [live]; a queue the hold no longer covers, or none at all, ends the hold. */
private fun MutableStateFlow<HeldResumeQueue?>.storedFor(live: ResumePlayback?): ResumePlayback? {
    val held = value ?: return live
    val stored = live?.let(held::storedFor)
    if (stored == null) compareAndSet(held, null)
    return stored ?: live
}

/** Keep disk writes bounded during playback, but resume at the actual pause/seek position. */
internal fun resumePositionMs(positionMs: Long, isPlaying: Boolean): Long =
    positionMs.coerceAtLeast(0).let { if (isPlaying) it - it % 10_000 else it }
