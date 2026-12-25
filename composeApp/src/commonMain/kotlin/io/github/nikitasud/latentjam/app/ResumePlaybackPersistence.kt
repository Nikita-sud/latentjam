/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.library.LibraryScan
import io.github.nikitasud.latentjam.playback.NowPlaying
import io.github.nikitasud.latentjam.playback.PlaybackController
import io.github.nikitasud.latentjam.playback.PlaybackStart
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.concurrent.Volatile
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.dropWhile
import kotlinx.coroutines.flow.emitAll
import kotlinx.coroutines.flow.filter
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.merge
import kotlinx.coroutines.flow.transformWhile

/** Queues beyond this are effectively "the whole library" and are cheaper to rebuild than store. */
// Keep this aligned with the collision-safe decoder cap. A 10k-id source is still a modest
// preferences value (opaque ids dominate size), and persisting it is more truthful than inferring
// the order of a shuffled/sorted/multi-selected Tracks or Search queue after restart.
private const val MAX_RESUME_QUEUE = 10_000

/**
 * The session to save as [playback] stands, null while nothing is loaded. [rememberSearches] is one of the flows and
 * not read at each step: a paused player says nothing new, and a search query saved before the setting was switched
 * off stayed in storage and came back with the next launch.
 */
internal fun resumeSessions(
    playback: Flow<NowPlaying>,
    source: Flow<QueueSource?>,
    rememberSearches: Flow<Boolean>,
): Flow<ResumePlayback?> {
    // Android's ticker reuses immutable queue snapshots between actual queue edits.
    // Preserve their projected ids too: otherwise a 10k-row queue allocates 20k string
    // references every half-second merely because playback position advanced.
    var cachedLiveQueue: List<TrackDescriptor>? = null
    var cachedLiveQueueIds: List<String> = emptyList()
    var cachedSourceQueue: List<TrackDescriptor>? = null
    var cachedSourceQueueIds: List<String> = emptyList()
    return combine(playback, source, rememberSearches) { now, from, searchesKept ->
        if (now.track == null) {
            // Release a stopped session's potentially 10k-row descriptor graphs.
            cachedLiveQueue = null
            cachedLiveQueueIds = emptyList()
            cachedSourceQueue = null
            cachedSourceQueueIds = emptyList()
        }
        now.track?.let { track ->
            val persistableLiveQueue = now.queue
                .takeIf { it.size in 1..MAX_RESUME_QUEUE }
            val liveQueueIds = if (persistableLiveQueue == null) {
                cachedLiveQueue = null
                cachedLiveQueueIds = emptyList()
                cachedLiveQueueIds
            } else if (persistableLiveQueue === cachedLiveQueue) {
                cachedLiveQueueIds
            } else {
                cachedLiveQueue = persistableLiveQueue
                persistableLiveQueue.mapTo(ArrayList(persistableLiveQueue.size)) {
                    it.id.value
                }.also { cachedLiveQueueIds = it }
            }
            // Empty is a real source after every original playlist row was deleted;
            // null means an oversized source was deliberately omitted and restore must
            // use its backward-compatible fallback instead.
            val persistedSourceQueue = now.sourceQueue
                .takeIf { it.size <= MAX_RESUME_QUEUE }
            val sourceQueueIds = if (persistedSourceQueue == null) {
                cachedSourceQueue = null
                cachedSourceQueueIds = emptyList()
                cachedSourceQueueIds
            } else if (persistedSourceQueue === cachedSourceQueue) {
                cachedSourceQueueIds
            } else {
                cachedSourceQueue = persistedSourceQueue
                persistedSourceQueue.mapTo(ArrayList(persistedSourceQueue.size)) {
                    it.id.value
                }.also { cachedSourceQueueIds = it }
            }
            ResumePlayback(
                trackId = track.id.value,
                shuffleMode = now.shuffleMode.name,
                positionMs = resumePositionMs(now.positionMs, now.isPlaying),
                sourceKind = from?.kind?.name,
                sourceName = from?.savedName(searchesKept),
                sourceReference = from?.reference,
                // The queue itself, so a restart resumes the playlist that was
                // actually playing. A whole-library queue is exactly what the
                // fallback restore rebuilds anyway, so oversized ones are skipped.
                queueTrackIds = liveQueueIds,
                queueIndex = now.queueIndex.takeIf { liveQueueIds.isNotEmpty() } ?: -1,
                // SMART's live queue is a generated path, not its durable source. Save
                // the latter independently so SMART -> OFF after restart returns to the
                // originating playlist/collection instead of the recommendation tail.
                sourceQueueTrackIds = sourceQueueIds,
                sourceQueuePersisted = persistedSourceQueue != null,
                smartContinuationIds = if (persistableLiveQueue == null) emptySet() else {
                    now.smartContinuationIds.mapTo(HashSet()) { it.value }
                },
                smartPlanPositions = if (persistableLiveQueue == null) emptyMap() else {
                    now.smartPlanPositions.mapKeys { (id, _) -> id.value }
                },
                queueId = now.queueId,
            )
        }
    }
}

/**
 * Startup must not erase a saved session; emptying an established queue must erase it. While [hold] keeps a
 * queue that was restored without some of its rows, what is written is the stored queue, not the shortened one.
 * Rows that wait to join the stored queue ([claim]) are not written over it.
 */
internal fun Flow<ResumePlayback?>.resumePlaybackWrites(
    hold: MutableStateFlow<HeldResumeQueue?>? = null,
    claim: SavedQueueClaim = savedQueueClaim,
): Flow<ResumePlayback?> =
    withoutRowsAwaiting(claim).dropWhile { it == null }.map { live -> (hold?.storedFor(live) ?: live)?.copy(queueId = 0L) }
        .distinctUntilChanged()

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
 * It lasts while the player holds the queue the restore gave it ([ResumePlayback.queueId]), whatever the listener or
 * SMART adds to it, takes out of it or moves in it: the rows that wait stay behind the row they stood behind. Only
 * another queue ends it, and is stored as it is.
 */
internal class HeldResumeQueue(
    /** The session as it was stored when it was restored. */
    val saved: ResumePlayback,
    /** For each restored row, its place in [saved]'s queue. */
    val restoredIndices: List<Int>,
    /** The same for the source of [saved]'s queue. */
    private val restoredSourceIndices: List<Int>,
    /** What the player said of the listener's hand when the hold was made; null where that was not taken. */
    val madeAt: ResumeHoldMoment? = null,
) {
    /** The ids of the rows the player was given, in order. */
    val restoredIds: List<String> = restoredIndices.map { saved.queueTrackIds[it] }

    /** The stored rows the player was not given. */
    private val missingIds: Set<String> = saved.queueTrackIds.toHashSet().apply { removeAll(restoredIds.toSet()) }

    /** The player's number for the restored queue, once it was seen there. */
    @Volatile private var queueId: Long? = null

    /** The last live queue merged and its result: the live lists are the same instances until the queue changes. */
    @Volatile private var merged: MergedQueue? = null

    /**
     * Whether [live] is still the restored queue. The first time it is known by its rows ([isAsRestored]), from then
     * on by its number.
     */
    fun holds(live: ResumePlayback): Boolean {
        if (live.queueTrackIds.isEmpty()) return false
        queueId?.let { return it == live.queueId }
        return isAsRestored(live.queueTrackIds).also { if (it) queueId = live.queueId }
    }

    /**
     * Whether [liveIds] are the restored rows as a restore leaves them: with what the listener had queued before it in
     * one run behind the current row, and at the end. A row the player was not given is no such addition: with it the
     * queue is the stored one coming back whole.
     */
    private fun isAsRestored(liveIds: List<String>): Boolean {
        if (liveIds.any { it in missingIds }) return false
        val before = liveIds.zip(restoredIds).takeWhile { (live, restored) -> live == restored }.size
        val after = restoredIds.subList(before, restoredIds.size)
        if (before == 0 || after.isEmpty()) return before > 0
        return (before..liveIds.size - after.size).any { liveIds.subList(it, it + after.size) == after }
    }

    /**
     * What to store while the player shows [live]: its rows with the waiting ones among them, and the live track,
     * position, mode and source. Null when [live] is another queue.
     */
    fun storedFor(live: ResumePlayback): ResumePlayback? {
        if (!holds(live)) return null
        // Null where the live source is too long to be saved: its rows are not known then.
        val liveSourceIds = live.sourceQueueTrackIds.takeIf { live.sourceQueuePersisted }
        val now = merged?.takeIf { it.liveIds === live.queueTrackIds && it.liveSourceIds === liveSourceIds }
            ?: merge(live.queueTrackIds, liveSourceIds).also { merged = it }
        return saved.copy(
            trackId = live.trackId,
            shuffleMode = live.shuffleMode,
            positionMs = live.positionMs,
            sourceKind = live.sourceKind,
            sourceName = live.sourceName,
            sourceReference = live.sourceReference,
            queueTrackIds = now.ids,
            queueIndex = now.places.getOrElse(live.queueIndex) { -1 },
            sourceQueueTrackIds = now.sourceIds,
            // A row in the player has the marks it has there; only the waiting ones still have the stored ones.
            smartContinuationIds = live.smartContinuationIds + now.waitingContinuations,
            smartPlanPositions = live.smartPlanPositions + now.waitingPlanPositions,
        )
    }

    private class MergedQueue(
        val liveIds: List<String>,
        val liveSourceIds: List<String>?,
        val ids: List<String>,
        /** For each live row, its place in [ids]. */
        val places: IntArray,
        val sourceIds: List<String>,
        val waitingContinuations: Set<String>,
        val waitingPlanPositions: Map<String, Int>,
    )

    private fun merge(liveIds: List<String>, liveSourceIds: List<String>?): MergedQueue {
        val queue = mergeRows(saved.queueTrackIds, restoredIndices, liveIds)
        // The source follows the listener as the queue does: a row they removed or moved stays so. A source that was
        // not stored is built anew from its name.
        val sourceIds = if (saved.sourceQueuePersisted && liveSourceIds != null) {
            mergeRows(saved.sourceQueueTrackIds, restoredSourceIndices, liveSourceIds).ids
        } else {
            saved.sourceQueueTrackIds
        }
        return MergedQueue(
            liveIds, liveSourceIds, queue.ids, queue.places, sourceIds,
            waitingContinuations = saved.smartContinuationIds.filterTo(HashSet()) { it in queue.waitingIds },
            waitingPlanPositions = saved.smartPlanPositions.filterKeys { it in queue.waitingIds },
        )
    }

    private class MergedRows(val ids: List<String>, val places: IntArray, val waitingIds: Set<String>)

    /** [liveIds] with the rows of [savedIds] among them that the player was not given, which is all but [restoredIndices]. */
    private fun mergeRows(savedIds: List<String>, restoredIndices: List<Int>, liveIds: List<String>): MergedRows {
        val stored = storedPlaces(savedIds, restoredIndices, liveIds)
        val inPlayer = liveIds.toHashSet()
        val kept = stored.toHashSet()
        val restored = restoredIndices.toHashSet()
        // The waiting rows by the stored row they stand behind, the nearest one before them that is still there; the
        // ones behind none (-1) open the queue. A track that is in the player by now waits no longer.
        val waiting = HashMap<Int, MutableList<String>>()
        var behind = -1
        savedIds.forEachIndexed { index, id ->
            if (index in restored) {
                if (index in kept) behind = index
            } else if (id !in inPlayer) {
                waiting.getOrPut(behind) { mutableListOf() } += id
            }
        }
        val waitingIds = waiting.values.flatten().toHashSet()

        val ids = ArrayList<String>(liveIds.size + waitingIds.size)
        val places = IntArray(liveIds.size)
        ids += waiting[-1].orEmpty()
        var next = 0
        while (next < liveIds.size) {
            // One row, and the ones added right behind it. "Play next" is meant to play next, so the waiting rows come
            // after those; but at the end of the queue rows are added to the end, and the waiting ones come first.
            val row = next
            do places[next] = ids.size + (next - row) while (++next < liveIds.size && stored[next] < 0)
            val behindRow = waiting[stored[row]].takeIf { stored[row] >= 0 }.orEmpty()
            if (next < liveIds.size) {
                ids += liveIds.subList(row, next)
                ids += behindRow
            } else {
                ids += liveIds[row]
                ids += behindRow
                ids += liveIds.subList(row + 1, next)
                for (added in row + 1 until next) places[added] += behindRow.size
            }
        }
        return MergedRows(ids, places, waitingIds)
    }

    /**
     * For each live row its place in [savedIds], -1 for one added since. Rows that stand as they did at the
     * start and at the end are those; what is left between them, where an edit was made, is told by id.
     */
    private fun storedPlaces(savedIds: List<String>, restoredIndices: List<Int>, liveIds: List<String>): IntArray {
        val restoredIds = restoredIndices.map { savedIds[it] }
        val places = IntArray(liveIds.size) { -1 }
        var from = 0
        while (from < liveIds.size && from < restoredIds.size && liveIds[from] == restoredIds[from]) {
            places[from] = restoredIndices[from]
            from++
        }
        var liveEnd = liveIds.size
        var restoredEnd = restoredIds.size
        while (liveEnd > from && restoredEnd > from && liveIds[liveEnd - 1] == restoredIds[restoredEnd - 1]) {
            places[--liveEnd] = restoredIndices[--restoredEnd]
        }
        val left = HashMap<String, ArrayDeque<Int>>()
        for (row in from until restoredEnd) left.getOrPut(restoredIds[row]) { ArrayDeque() }.addLast(restoredIndices[row])
        for (row in from until liveEnd) places[row] = left[liveIds[row]]?.removeFirstOrNull() ?: -1
        return places
    }
}

/**
 * The hold for a session about to be restored with the rows at [restoredIndices] of its stored queue: null when
 * the scan shows every row of the queue and of its source ([known]), or can vouch for itself ([authoritative]: what
 * it does not show is gone). Such a scan still names the songs of a card the system no longer lists ([outOfReach]):
 * those rows are waited for, and only those; the other missing ones leave the stored queue as ever.
 */
internal fun heldResumeQueue(
    saved: ResumePlayback,
    restoredIndices: List<Int>,
    known: (String) -> Boolean,
    authoritative: Boolean,
    madeAt: ResumeHoldMoment? = null,
    outOfReach: Set<TrackId> = emptySet(),
): HeldResumeQueue? {
    if (restoredIndices.isEmpty()) return null
    if (authoritative) {
        if (outOfReach.isEmpty()) return null
        val restored = restoredIndices.toHashSet()
        val kept = saved.queueTrackIds.indices.filter { it in restored || TrackId(saved.queueTrackIds[it]) in outOfReach }
        val waited = saved.copy(
            queueTrackIds = kept.map { saved.queueTrackIds[it] },
            queueIndex = kept.indexOf(saved.queueIndex),
            sourceQueueTrackIds = saved.sourceQueueTrackIds.filter { known(it) || TrackId(it) in outOfReach },
        )
        return heldResumeQueue(waited, kept.indices.filter { kept[it] in restored }, known, authoritative = false, madeAt)
    }
    val shortened = restoredIndices.size < saved.queueTrackIds.size || saved.sourceQueueTrackIds.any { !known(it) }
    if (!shortened) return null
    val restoredSourceIndices = saved.sourceQueueTrackIds.indices.filter { known(saved.sourceQueueTrackIds[it]) }
    return HeldResumeQueue(saved, restoredIndices, restoredSourceIndices, madeAt)
}

/**
 * Whether a row of [saved]'s queue or source that the player ([liveIds], [liveSourceIds]) lacks is still on a card
 * that is out ([outOfReach]). Nothing is settled then: the hold stays until the card is back.
 */
internal fun waitsForStorage(
    saved: ResumePlayback,
    outOfReach: Set<TrackId>,
    liveIds: List<String>,
    liveSourceIds: List<String>,
): Boolean = outOfReach.isNotEmpty() &&
    regainsRows(saved, outOfReach.mapTo(HashSet()) { it.value }, liveIds, liveSourceIds)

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

/**
 * The session with every merged copy standing as the track it went into ([survivorOf], [DuplicateMergeMap.survivorOf]).
 * A merge that hides its copies leaves them in the library, known and never shown again: a queue that stood on one
 * waited for it at every start, and the player stayed empty until another queue was started. A track is not repeated
 * for it: the row the session stands on is the one that stays, else the track's own row, else its first copy's.
 */
internal fun ResumePlayback.withMergedCopies(survivorOf: (TrackId) -> TrackId): ResumePlayback {
    fun standing(id: String): String = survivorOf(TrackId(id)).value
    val rows = queueTrackIds.map(::standing)
    val sources = sourceQueueTrackIds.map(::TrackId).withMergedCopies(survivorOf).map { it.value }
    val current = standing(trackId)
    if (current == trackId && rows == queueTrackIds && sources == sourceQueueTrackIds) return this
    val currentRow = queueIndex.takeIf { queueTrackIds.getOrNull(it) == trackId } ?: queueTrackIds.indexOf(trackId)
    val replaced = rows.indices.filterTo(HashSet()) { rows[it] != queueTrackIds[it] }
    val stays = HashMap<String, Int>()
    for (index in rows.indices) if (index !in replaced) stays.getOrPut(rows[index]) { index }
    for (index in replaced.sorted()) stays.getOrPut(rows[index]) { index }
    if (currentRow in replaced) stays[current] = currentRow
    // A row no merge touched stays, a repeat too, unless the session stands on a copy of that very track.
    val kept = rows.indices.filter {
        if (it in replaced) stays[rows[it]] == it else currentRow !in replaced || rows[it] != current
    }
    return copy(
        trackId = current,
        queueTrackIds = kept.map { rows[it] },
        queueIndex = if (currentRow >= 0) kept.indexOf(currentRow) else queueIndex,
        sourceQueueTrackIds = sources,
        smartContinuationIds = kept.filter { queueTrackIds[it] in smartContinuationIds }.mapTo(LinkedHashSet()) { rows[it] },
        smartPlanPositions = kept.mapNotNull { row -> smartPlanPositions[queueTrackIds[row]]?.let { rows[row] to it } }.toMap(),
    )
}

/** The row a restored queue starts on, among the rows the library still has, and the place in its track. */
internal class ResumeStart(val index: Int, val positionMs: Long)

/**
 * Where [saved]'s queue starts when it is restored with [resolved], its stored rows the library still has (each
 * with its place in the stored queue): on the saved row, at the saved place ([restoredPositionMs]). Null when the
 * saved row is not among them, with one exception. A saved track that is gone for good (the scan can vouch for
 * itself, [authoritative], or the device was asked for this one, [savedTrackIsGone], and the library does not have
 * it at all, not [trackKnown]) took the whole queue with
 * it: the player was empty at every launch until another queue was started. The rest of the queue starts on the
 * row that followed it, from the beginning, or on the last row when none followed. A track the library has but
 * does not show now (hidden, its folder switched off, its file being repaired after an interrupted save, on a card
 * that is out and no longer listed) is [trackKnown]: its queue is not touched, and comes back with it.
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

/** Whether the library has [id], shown or not ([LibraryScan.notShown]: hidden, its folder switched off, its card out). */
internal fun LibraryScan.knows(id: TrackId): Boolean = id in notShown || tracks.any { it.id == id }

/**
 * Whether the saved track [id] may be taken for gone by [resumeStart]: the scan can vouch for itself
 * ([authoritative]), or the track is not [trackKnown] and the device is certain of this one ([missing],
 * MusicLibrary.missingTrackIds). On an iPhone without Music access, or without a Music song, no scan ever vouches
 * for itself: with the deleted song still saved as the current one, every launch had an empty player.
 */
internal suspend fun savedTrackIsGone(
    id: String,
    authoritative: Boolean,
    trackKnown: Boolean,
    missing: suspend (Collection<TrackId>) -> Set<TrackId>,
): Boolean = authoritative || (!trackKnown && TrackId(id).let { it in missing(listOf(it)) })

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

/**
 * Puts the stored queue back over a held one with [restore], once the player is at rest; nothing is done when the
 * listener has used the player since [made]. [restore] makes the queue from the player's state it is given and asks
 * right before it hands it over whether that still stands. When the listener has queued, moved or removed a row
 * meanwhile it does not: that queue would undo the edit, so it is made again from the new one.
 */
internal suspend fun putBackHeldQueue(
    playback: PlaybackController,
    made: ResumeHoldMoment?,
    restore: suspend (now: NowPlaying, stillWanted: () -> Boolean) -> Unit,
) {
    do {
        val now = awaitRestForHeldQueue(playback, made) ?: return
        var edited = false
        restore(now) {
            val queue = playback.state.value.queue
            edited = queue !== now.queue && queue.map { it.id } != now.queue.map { it.id }
            !edited && playback.atRestSince(made)
        }
    } while (edited)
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
