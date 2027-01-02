/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId

/** A queue reorder together with the row that must remain current. */
internal data class PlaybackQueueOrder(
    val tracks: List<TrackDescriptor>,
    val currentIndex: Int,
)

/** Non-current rows to splice around a platform player's already-loaded current item. */
internal data class PlaybackQueueSplice(
    val beforeCurrent: List<TrackDescriptor>,
    val current: TrackDescriptor,
    val afterCurrent: List<TrackDescriptor>,
)

/**
 * Plans a playlist replacement that never removes/reloads the current media item.
 *
 * Platform controllers apply [beforeCurrent] and [afterCurrent] around their existing native
 * current item. That preserves decoder state, position and playWhenReady while SMART's generated
 * queue is exchanged for source order (or source/shuffle history is exchanged for SMART order).
 */
internal fun playbackQueueSplice(order: PlaybackQueueOrder): PlaybackQueueSplice? {
    if (order.currentIndex !in order.tracks.indices) return null
    return PlaybackQueueSplice(
        beforeCurrent = order.tracks.take(order.currentIndex),
        current = order.tracks[order.currentIndex],
        afterCurrent = order.tracks.drop(order.currentIndex + 1),
    )
}

/** Physical permutation installed after the persisted ON traversal is materialized as the queue. */
internal fun restoredOnIdentityTraversal(queueSize: Int): IntArray =
    IntArray(queueSize.coerceAtLeast(0)) { it }

/** Keeps the exact occurrence after filtering; if removed, selects the next surviving row. */
internal fun retainedQueueIndex(
    rows: List<TrackDescriptor>,
    currentIndex: Int,
    retainedIds: Set<TrackId>,
): Int {
    val remaining = rows.count { it.id in retainedIds }
    if (remaining == 0) return -1
    val preceding = rows.take(currentIndex.coerceIn(0, rows.size)).count { it.id in retainedIds }
    return preceding.coerceAtMost(remaining - 1)
}

/**
 * [source] without the songs [keep] refuses; the very same list when none of them goes. The source is looked at
 * for itself: in SMART the queue does not show it, and a deleted song that only it still held came back into the
 * queue when SMART was switched off.
 */
internal fun sourceQueueAfterRetain(
    source: List<TrackDescriptor>,
    keep: (TrackId) -> Boolean,
): List<TrackDescriptor> = if (source.all { keep(it.id) }) source else source.filter { keep(it.id) }

/** The row playback goes to when its own is taken out of the queue, and whether it goes on playing there. */
internal data class RowAfterRemoval(val index: Int, val keepsPlaying: Boolean)

/**
 * Taking the playing row out of the queue behaves like that track ending. With a row after it, that row now
 * lies in its place and plays. With none, the queue has ended: under repeat-all it starts over at the first row,
 * and otherwise it stops, resting on the last row that is left. It used to start that row from 0:00 instead, so
 * swiping away the last track while it played brought the one before it back.
 *
 * [survivorsBefore] is how many rows that stay lay before the removed one, which is also where the row after it
 * now lies; [sizeAfter] is the queue's size once it is gone (at least 1).
 */
internal fun rowAfterRemovingCurrent(sizeAfter: Int, survivorsBefore: Int, repeatAll: Boolean): RowAfterRemoval = when {
    survivorsBefore < sizeAfter -> RowAfterRemoval(survivorsBefore.coerceAtLeast(0), keepsPlaying = true)
    repeatAll -> RowAfterRemoval(0, keepsPlaying = true)
    else -> RowAfterRemoval((sizeAfter - 1).coerceAtLeast(0), keepsPlaying = false)
}

/** The row (as the queue shows it before the removal) a player is sent to before its own row is taken out. */
internal data class MoveBeforeRemoval(val row: Int, val keepsPlaying: Boolean)

/**
 * For a player that moves on by itself when its current row is removed (Media3): the move to make first, in the
 * cases where its own would be the wrong one; null where its own is right. Its own follows its "next row", which
 * under repeat one is the removed row itself and after the last row, without repeat all, is none: it then ends and
 * rests on the queue's first row, so swiping the playing track away stopped the music and showed the first track.
 * The row is the one [rowAfterRemovingCurrent] names: the first that stays after the playing one, which plays on,
 * or with none after it the last that stays, at rest.
 *
 * [current] is the playing row among [size] rows as the queue shows them, [removed] says which of them go.
 */
internal fun moveBeforeRemovingCurrent(size: Int, current: Int, removed: (Int) -> Boolean, repeat: RepeatMode): MoveBeforeRemoval? {
    if (current !in 0 until size || !removed(current)) return null
    val next = (current + 1 until size).firstOrNull { !removed(it) }
    if (next != null) return if (repeat == RepeatMode.ONE) MoveBeforeRemoval(next, keepsPlaying = true) else null
    if (repeat == RepeatMode.ALL) return null
    val last = (current - 1 downTo 0).firstOrNull { !removed(it) } ?: return null
    return MoveBeforeRemoval(last, keepsPlaying = false)
}

/** Complete launch-resume inputs shared by both platform controllers. */
internal data class PlaybackResumePlan(
    val liveQueue: List<TrackDescriptor>,
    val sourceQueue: List<TrackDescriptor>,
    val currentIndex: Int,
    val smartContinuationIds: Set<TrackId> = emptySet(),
    val smartPlanPositions: Map<TrackId, Int> = emptyMap(),
)

/**
 * Keeps a persisted SMART queue separate from its canonical source during launch restore.
 *
 * Sessions written before source persistence pass a null [sourceQueue] and deliberately fall back
 * to the live queue. An explicitly empty source remains empty so deleting every original playlist
 * row cannot turn a generated SMART tail into the new source. Copying both lists prevents a mutable
 * caller from changing a committed player/source pair after the restore returns.
 */
internal fun playbackResumePlan(
    liveQueue: List<TrackDescriptor>,
    currentIndex: Int,
    sourceQueue: List<TrackDescriptor>?,
    smartContinuationIds: Set<TrackId> = emptySet(),
    smartPlanPositions: Map<TrackId, Int> = emptyMap(),
): PlaybackResumePlan {
    val stableLive = liveQueue.toList()
    val stableSource = sourceQueue?.toList() ?: stableLive
    // Row labels describe the saved live queue only: a deleted or source-only row keeps none.
    val liveIds = stableLive.mapTo(HashSet()) { it.id }
    return PlaybackResumePlan(
        liveQueue = stableLive,
        sourceQueue = stableSource,
        currentIndex = if (stableLive.isEmpty()) -1 else currentIndex.coerceIn(stableLive.indices),
        smartContinuationIds = smartContinuationIds.intersect(liveIds),
        smartPlanPositions = smartPlanPositions.filterKeys { it in liveIds },
    )
}

/**
 * Restores source order without inventing a different current track.
 *
 * A manual or SMART-generated current item need not belong to [source]. In that case it remains at
 * the playhead and the source follows it; coercing a missing lookup to index zero would make state
 * claim the first source row while the backend continues playing [current].
 */
internal fun sourceOrderKeepingCurrent(
    source: List<TrackDescriptor>,
    current: TrackDescriptor,
): PlaybackQueueOrder {
    val sourceIndex = source.indexOfFirst { it.id == current.id }
    return if (sourceIndex >= 0) {
        PlaybackQueueOrder(tracks = source, currentIndex = sourceIndex)
    } else {
        PlaybackQueueOrder(
            tracks = listOf(current) + source.filterNot { it.id == current.id },
            currentIndex = 0,
        )
    }
}

/** The two user-facing ways to extend the durable OFF/ON source queue. */
internal enum class SourceQueueInsertion { PLAY_NEXT, APPEND }

/**
 * Incorporates a manual queue command into the source order used by future mode transitions.
 *
 * The live backend queue is edited separately because ON shuffle has its own traversal order. This
 * helper updates the canonical natural source without duplicating an existing identity: Play Next
 * inserts a genuinely new row after the current source row (or appends when current is external),
 * while Add to Queue appends it. Supplying an existing id is deliberately a no-op; one queue row is
 * one track identity, and otherwise SMART-to-OFF reconstruction could manufacture duplicates.
 */
internal fun sourceQueueAfterManualInsert(
    source: List<TrackDescriptor>,
    currentId: TrackId?,
    track: TrackDescriptor,
    insertion: SourceQueueInsertion,
): List<TrackDescriptor> {
    val stable = source.distinctBy { it.id }
    if (stable.any { it.id == track.id }) return stable
    if (insertion == SourceQueueInsertion.APPEND) return stable + track

    val currentIndex = currentId?.let { id -> stable.indexOfFirst { it.id == id } } ?: -1
    val insertAt = if (currentIndex >= 0) currentIndex + 1 else stable.size
    return stable.toMutableList().apply { add(insertAt, track) }
}

/**
 * Applies a visible queue reorder to the canonical source without leaking SMART recommendations.
 *
 * Under OFF every visible row is the source, so its new order can be adopted directly. ON exposes
 * a shuffled traversal and SMART exposes generated/history rows, so neither is allowed to rewrite
 * the natural source order merely because the listener rearranged that mode's live queue.
 */
internal fun sourceQueueAfterVisibleReorder(
    source: List<TrackDescriptor>,
    visibleQueue: List<TrackDescriptor>,
    mode: ShuffleMode,
): List<TrackDescriptor> = when (mode) {
    ShuffleMode.ON, ShuffleMode.SMART -> source
    ShuffleMode.OFF -> visibleQueue.toList()
}

/**
 * Retains actual shuffle history through the current row before SMART takes ownership.
 *
 * A Media3 playlist is stored in physical source order, while its user-visible/current traversal is
 * a permutation. Truncating physical indices when entering SMART therefore either forgets already
 * played rows or keeps future rows as fake history. This projection uses the traversal snapshot and
 * degrades to the current row alone when that row cannot be resolved.
 */
internal fun <T : Any> traversalHistoryThroughCurrent(
    rows: List<T>,
    currentRowIndex: Int,
): List<T> = if (currentRowIndex in rows.indices) {
    rows.take(currentRowIndex + 1)
} else {
    emptyList()
}

/**
 * What entering SMART keeps of the outgoing queue — and therefore what it BANS from being
 * recommended, because everything queued is excluded from the candidate pool.
 *
 * Bounded to the immediate window REGARDLESS of the outgoing mode. Rows above the current one
 * are usually not played history at all: under OFF they are the source's layout (tap row 900
 * of a library list and 899 "predecessors" masquerade as history), and the UI cycle reaches
 * SMART THROUGH ON, whose freshly minted permutation prefix is equally unplayed. Retaining
 * them bloated the queue to library size and barred those rows from ever being recommended
 * that session — the reported bug. Only the immediate tail can plausibly have just played;
 * anything older is the recommender's to offer again.
 */
internal fun <T : Any> smartRetainedHistory(
    traversal: List<T>,
    currentRowIndex: Int,
    recentWindow: Int,
): List<T> = traversalHistoryThroughCurrent(traversal, currentRowIndex)
    .takeLast(recentWindow + 1)

/**
 * The rows a SMART policy change removes, as indices of [ids] from the last one down, so each stays valid while the
 * ones after it go: every row after the current one that SMART put there ([smartOwned]: it has a plan position or a
 * continuation mark), except one the listener has taken over ([queuedByHand]: Play next, Add to queue, a row they
 * moved). A moved slider or a changed playlist says what SMART should plan from here on; it does not take back what
 * the listener asked to hear: a row queued by hand, or the rest of a For You row ([PlaybackController.playInOrder]).
 * SMART's marks are saved with the session and the listener's are not, so after a restart only SMART's can tell.
 *
 * Without a current row (a media backend still preparing) the first one is kept: a SMART queue is never emptied.
 */
internal fun smartFutureRowsToDrop(
    ids: List<String>,
    currentRowIndex: Int,
    smartOwned: (String) -> Boolean,
    queuedByHand: (String) -> Boolean,
): List<Int> {
    val current = currentRowIndex.takeIf { it in ids.indices } ?: 0
    return (ids.lastIndex downTo current + 1).filter { smartOwned(ids[it]) && !queuedByHand(ids[it]) }
}

/** Whether a restored/active SMART queue is short enough to require another chooser call. */
internal fun smartQueueNeedsTopUp(
    queueSize: Int,
    currentIndex: Int,
    lookahead: Int,
): Boolean = queueSize > 0 &&
    currentIndex in 0 until queueSize &&
    queueSize - 1 - currentIndex < lookahead.coerceAtLeast(1)

/**
 * Bounded forward recovery candidates after a backend fails its current media item.
 *
 * The failed item is never returned. Repeat-all may wrap, but every other row appears at most once,
 * so a queue made entirely from unreadable files cannot enter an infinite prepare/error loop.
 */
internal fun playbackErrorRecoveryTraversal(
    queueSize: Int,
    failedIndex: Int,
    repeatAll: Boolean,
    traversalOrder: IntArray = IntArray(queueSize) { it },
): IntArray {
    if (queueSize <= 1 || failedIndex !in 0 until queueSize) return IntArray(0)
    val natural = IntArray(queueSize) { it }
    val validTraversal = traversalOrder.size == queueSize &&
        traversalOrder.all { it in 0 until queueSize } &&
        traversalOrder.toSet().size == queueSize
    val stableTraversal = if (validTraversal) traversalOrder else natural
    val failedPosition = stableTraversal.indexOf(failedIndex)
    if (failedPosition < 0) return IntArray(0)

    val result = ArrayList<Int>(queueSize - 1)
    for (offset in 1 until queueSize) {
        val position = failedPosition + offset
        if (position >= queueSize && !repeatAll) break
        result += stableTraversal[position % queueSize]
    }
    return result.toIntArray()
}

/** Physical queue identities tried by an error chain, stable across row removals/reordering. */
internal fun nextPlaybackErrorRecoveryIndex(
    mediaIds: List<String>,
    failedIndex: Int,
    repeatAll: Boolean,
    traversalOrder: IntArray,
    failedIds: Set<String>,
): Int? {
    if (failedIndex !in mediaIds.indices) return null
    return playbackErrorRecoveryTraversal(
        queueSize = mediaIds.size,
        failedIndex = failedIndex,
        repeatAll = repeatAll,
        traversalOrder = traversalOrder,
    ).firstOrNull { candidate -> mediaIds[candidate] !in failedIds }
}

/**
 * Source-order replacement needed when a backend leaves SMART shuffle.
 *
 * SMART owns and truncates the live queue, so merely disabling a platform shuffle flag cannot
 * recover source rows it removed. ON also requests a replacement: ordinary ON yields the same
 * physical source order, while a restored ON session may have materialized its saved traversal
 * physically and must therefore reconstruct canonical source order on the way back to OFF.
 */
internal fun sourceOrderForShuffleTransition(
    previousMode: ShuffleMode,
    requestedMode: ShuffleMode,
    source: List<TrackDescriptor>,
    current: TrackDescriptor?,
): PlaybackQueueOrder? =
    if (
        previousMode != ShuffleMode.OFF &&
        requestedMode == ShuffleMode.OFF &&
        current != null
    ) {
        sourceOrderKeepingCurrent(source, current)
    } else {
        null
    }

/** State captured immediately before SMART suspends in the local chooser. */
internal data class SmartAppendGuard(
    val queueGeneration: Long,
    val queueSize: Int,
    val tailId: TrackId,
)

/**
 * True only when a recommendation still belongs to the queue for which it was computed.
 *
 * The chooser is suspending work. A play request, shuffle change, manual edit, or eligibility
 * refresh can replace its inputs while it runs, so every structural assumption is checked again
 * before committing the result.
 */
internal fun canCommitSmartAppend(
    mode: ShuffleMode,
    queueGeneration: Long,
    queue: List<TrackDescriptor>,
    guard: SmartAppendGuard,
    chosenId: TrackId,
): Boolean =
    mode == ShuffleMode.SMART &&
        queueGeneration == guard.queueGeneration &&
        queue.size == guard.queueSize &&
        queue.lastOrNull()?.id == guard.tailId &&
        queue.none { it.id == chosenId }

/**
 * Bounded candidate order for a backend load attempt.
 *
 * Each row appears at most once, including when [wrap] is enabled, so an entirely unreadable queue
 * always terminates instead of repeatedly retrying the same dead files.
 */
internal fun playbackQueueTraversal(
    queueSize: Int,
    startIndex: Int,
    direction: Int,
    wrap: Boolean,
): IntArray {
    require(direction == -1 || direction == 1) { "direction must be -1 or 1" }
    if (queueSize <= 0) return IntArray(0)

    var index = startIndex
    if (index !in 0 until queueSize) {
        if (!wrap) return IntArray(0)
        index = if (direction > 0) 0 else queueSize - 1
    }

    val traversal = IntArray(queueSize)
    var count = 0
    while (count < queueSize && index in 0 until queueSize) {
        traversal[count++] = index
        index += direction
        if (wrap && index !in 0 until queueSize) {
            index = if (direction > 0) 0 else queueSize - 1
        }
    }
    return if (count == traversal.size) traversal else traversal.copyOf(count)
}

/**
 * Materialises a backend's linked traversal as one bounded permutation.
 *
 * Media3 exposes shuffle as `first` plus `next(index)`, while the app queue is an indexed list.
 * A corrupt, stale, or temporarily incomplete backend traversal must not leak duplicate/out-of-
 * range row indices into that list, so any malformed chain falls back to natural order.
 */
internal fun boundedQueueOrder(
    queueSize: Int,
    firstIndex: Int,
    nextIndex: (Int) -> Int,
): IntArray {
    if (queueSize <= 0) return IntArray(0)
    val natural = IntArray(queueSize) { it }
    val seen = BooleanArray(queueSize)
    val order = IntArray(queueSize)
    var index = firstIndex
    for (position in 0 until queueSize) {
        if (index !in 0 until queueSize || seen[index]) return natural
        seen[index] = true
        order[position] = index
        if (position < queueSize - 1) index = nextIndex(index)
    }
    return order
}

/** A fresh shuffled session has no played prefix: rotate the random path to its selected seed. */
internal fun shuffleOrderStartingAt(
    existingOrder: IntArray,
    currentMediaItemIndex: Int,
): IntArray {
    val size = existingOrder.size
    val seen = BooleanArray(size)
    val valid = existingOrder.all { index ->
        if (index !in 0 until size || seen[index]) false else {
            seen[index] = true
            true
        }
    }
    val order = if (valid) existingOrder else IntArray(size) { it }
    val start = order.indexOf(currentMediaItemIndex)
    if (start <= 0) return order.copyOf()
    return IntArray(size) { order[(start + it) % size] }
}

/** Queue rows plus their corresponding indices in the platform player's physical playlist. */
internal data class PlaybackQueueSnapshot<T : Any>(
    val rows: List<T>,
    val mediaItemIndices: List<Int>,
    val currentRowIndex: Int,
)

/** Descriptor recovered from a platform session before the app's complete library is available. */
internal fun provisionalTrackDescriptor(
    mediaId: String,
    title: String?,
    artist: String?,
    album: String?,
    genre: String?,
    durationMs: Long?,
    audioUri: String?,
    artworkUri: String?,
    year: Int?,
): TrackDescriptor? {
    if (mediaId.isBlank()) return null
    return TrackDescriptor(
        id = TrackId(mediaId),
        title = title,
        artist = artist,
        album = album,
        genre = genre,
        durationMs = durationMs?.takeIf { it > 0L },
        audioUri = audioUri,
        artworkUri = artworkUri,
        year = year,
    )
}

/**
 * Projects physical playlist entries into the order the transport actually traverses.
 *
 * Null entries are deliberately omitted together with their media-index mapping. This keeps
 * [currentRowIndex] aligned even if an old media session contains an id the current library can no
 * longer resolve.
 */
internal fun <T : Any> playbackQueueSnapshot(
    physicalRows: List<T?>,
    traversalOrder: IntArray,
    currentMediaItemIndex: Int,
): PlaybackQueueSnapshot<T> {
    val rows = ArrayList<T>(physicalRows.size)
    val mediaItemIndices = ArrayList<Int>(physicalRows.size)
    for (mediaItemIndex in traversalOrder) {
        val row = physicalRows.getOrNull(mediaItemIndex) ?: continue
        rows += row
        mediaItemIndices += mediaItemIndex
    }
    return PlaybackQueueSnapshot(
        rows = rows,
        mediaItemIndices = mediaItemIndices,
        currentRowIndex = mediaItemIndices.indexOf(currentMediaItemIndex),
    )
}

/**
 * Extends a valid shuffle permutation so an item appended physically is traversed next.
 *
 * ExoPlayer's default `cloneAndInsert` intentionally chooses a random traversal position, which
 * does not implement a Play Next command. The service appends at physical index `size`, then uses
 * this order to place that index immediately after the current item while preserving every other
 * relative traversal position.
 */
internal fun shuffleOrderAppendingNext(
    existingOrder: IntArray,
    currentMediaItemIndex: Int,
): IntArray {
    val size = existingOrder.size
    val valid = existingOrder.all { it in 0 until size } && existingOrder.toSet().size == size
    val stableOrder = if (valid) existingOrder else IntArray(size) { it }
    val currentPosition = stableOrder.indexOf(currentMediaItemIndex)
    val insertAt = if (currentPosition >= 0) currentPosition + 1 else stableOrder.size
    return IntArray(size + 1) { position ->
        when {
            position < insertAt -> stableOrder[position]
            position == insertAt -> size
            else -> stableOrder[position - 1]
        }
    }
}

/** Reorders traversal only, retaining physical occurrence indices and the loaded current item. */
internal fun shuffleOrderMovingRow(
    existingOrder: IntArray,
    fromMediaItemIndex: Int,
    toMediaItemIndex: Int,
): IntArray {
    val from = existingOrder.indexOf(fromMediaItemIndex)
    val to = existingOrder.indexOf(toMediaItemIndex)
    if (from < 0 || to < 0 || from == to) return existingOrder.copyOf()
    return existingOrder.toMutableList().apply { add(to, removeAt(from)) }.toIntArray()
}

/** Pure state behind restarting an AVAudioPlayerNode segment after natural completion. */
internal fun shouldRestartConsumedSegment(pausedFrame: Long, fileLength: Long): Boolean =
    fileLength >= 0L && pausedFrame >= fileLength

/**
 * The iOS file player's playhead in frames. [playedFrames] is what its node reports since the segment began, or null
 * when it reports nothing: the node is paused or not rendering yet, or the system stopped the graph under a playing
 * track (an interruption, a route change), which takes the render clock away before this app hears of it.
 * [lastRenderedFrame] is the last frame the node did report since it was cued or paused here, null when none: where a
 * stopped graph really is, while [pausedFrame] is only where it was last cued or paused.
 */
internal fun playheadFrame(
    playedFrames: Long?,
    segmentStartFrame: Long,
    pausedFrame: Long,
    lastRenderedFrame: Long?,
    fileLength: Long,
): Long {
    val frame = if (playedFrames != null) segmentStartFrame + playedFrames else lastRenderedFrame ?: pausedFrame
    return frame.coerceIn(0L, fileLength.coerceAtLeast(0L))
}

/** What became of loading one queue row into the iOS players. */
internal enum class RowLoad {
    LOADED,

    /** The file is not there or cannot be read (moved, deleted, damaged), or the Music library no longer has the song. */
    UNREADABLE,

    /** The file is there, and this device cannot decode it. */
    UNSUPPORTED,

    /** The row was never tried: the audio output could not be started (a call in progress, say). Not the row's fault. */
    NO_OUTPUT,
}

/**
 * Whether the scan that met this row goes on to one that will sound: the row's own file was at fault and a start is
 * wanted. The audio output is kept for it then.
 */
internal fun RowLoad.nextRowStarts(startWanted: Boolean): Boolean =
    startWanted && (this == RowLoad.UNREADABLE || this == RowLoad.UNSUPPORTED)

/**
 * Loads the first of [candidates] that will open, with [load], and says whether one did. A row whose file is at fault
 * is passed over and handed to [unplayable] (with whether its format is the reason). An output that cannot start is
 * no row's fault and every later row would meet it too: that row is loaded once more, paused, and so is any row after
 * it, instead of the whole queue being tried and given up one row at a time.
 */
internal fun loadFirstPlayableRow(
    candidates: IntArray,
    autoPlay: Boolean,
    load: (index: Int, autoPlay: Boolean) -> RowLoad,
    unplayable: (index: Int, unsupportedFormat: Boolean) -> Unit,
): Boolean {
    var play = autoPlay
    for (index in candidates) {
        var result = load(index, play)
        if (result == RowLoad.NO_OUTPUT && play) {
            play = false
            result = load(index, false)
        }
        when (result) {
            RowLoad.LOADED -> return true
            RowLoad.UNREADABLE -> unplayable(index, false)
            RowLoad.UNSUPPORTED -> unplayable(index, true)
            // Not even a paused cue: nothing a later row could change.
            RowLoad.NO_OUTPUT -> return false
        }
    }
    return false
}

/** True only for an end/notification callback issued by the still-current playback item. */
internal fun isCurrentPlaybackItemGeneration(expected: Long, current: Long): Boolean =
    expected == current

/** The row nearest to [index] among [size] rows that [matches], the earlier one of two as near; null when none does. */
internal inline fun nearestRow(size: Int, index: Int, matches: (Int) -> Boolean): Int? {
    for (distance in 0..maxOf(index, size - 1 - index)) {
        val before = index - distance
        if (before in 0 until size && matches(before)) return before
        val after = index + distance
        if (after in 0 until size && matches(after)) return after
    }
    return null
}

/** Manual Previous follows queue order (including repeat-all), or restarts the current row. */
internal fun previousPlaybackQueueIndex(
    queueSize: Int,
    currentIndex: Int,
    positionMs: Long,
    repeatMode: RepeatMode,
): Int {
    if (currentIndex !in 0 until queueSize) return -1
    if (positionMs > PREVIOUS_RESTART_THRESHOLD_MS) return currentIndex
    if (currentIndex > 0) return currentIndex - 1
    return if (repeatMode == RepeatMode.ALL) queueSize - 1 else currentIndex
}

/** A failure of the audio output while the track [id] played, [atMs] on a clock that only runs forward. */
internal data class OutputFailure(val id: String, val atMs: Long)

internal enum class OutputFailureStep {
    /** The same track again, from the same place. */
    RETRY,

    /** The next row: this one may be in a format the output does not take. */
    SKIP,

    /** Playback pauses: every later row would meet the same. */
    STOP,
}

/**
 * What to do when the audio output fails while the track [id] plays, [last] being its failure before this one. An
 * output that stays broken must not run the player through the whole queue, nor SMART through the library.
 * [mayBeFormat]: the output could not be opened, which may be this track's doing; one that took sound and then failed
 * is not.
 */
internal fun outputFailureStep(last: OutputFailure?, id: String, nowMs: Long, mayBeFormat: Boolean): OutputFailureStep = when {
    last == null || nowMs - last.atMs >= OUTPUT_FAILURES_APART_MS -> OutputFailureStep.RETRY
    last.id == id && mayBeFormat -> OutputFailureStep.SKIP
    else -> OutputFailureStep.STOP
}

/** Failures this far apart are two, not one that lasts. */
private const val OUTPUT_FAILURES_APART_MS = 30_000L
