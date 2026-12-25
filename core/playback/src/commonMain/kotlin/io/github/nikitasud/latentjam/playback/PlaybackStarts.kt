/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId

/**
 * Main-thread-owned record of how the playback instance at the playhead began.
 *
 * A transport command knows why the track it selects will play, but on Android the player reports
 * the resulting transition later, next to transitions no in-app command caused (a track ending, a
 * headset button). Commands therefore [announce] their intent, and whatever observes the player —
 * the playback service on Android, the controller itself on iOS — calls [begin] when a new instance
 * starts, passing its own reading of the transition for the rest.
 */
internal class PlaybackStartLedger {
    private var sequence = 0L
    private var announced: Announcement? = null
    private var returning: Return? = null
    private var unchosen: TrackId? = null

    /** The start of the instance at the playhead; null until the first one begins. */
    var current: PlaybackStart? = null
        private set

    /**
     * Tracks the listener queued by hand that have not begun since (issue #24). Kept per track, like
     * SMART's plan positions, because a queue edit names a track that plays later, after any number
     * of other transitions, where an [announce]ment lasts only until the next one.
     */
    private val queuedByHand = HashSet<TrackId>()

    /** The command about to run will make [target] current because of [cause]. */
    fun announce(cause: StartCause, target: TrackId) {
        announced = Announcement(cause, target)
    }

    /**
     * The listener put [trackId] in the queue's way: Play next, Add to queue, or a row moved closer
     * to the playhead. When playback reaches it by itself, it begins as [StartCause.QUEUED].
     */
    fun queuedByHand(trackId: TrackId) {
        queuedByHand += trackId
    }

    /** Whether the listener queued [trackId] by hand and it has not begun since. */
    fun isQueuedByHand(trackId: TrackId): Boolean = trackId in queuedByHand

    /** [trackId] left the queue; a later row of it is not the one the listener queued. */
    fun unqueued(trackId: TrackId) {
        queuedByHand -= trackId
    }

    /** A new queue replaced the one the listener edited. */
    fun forgetQueued() {
        queuedByHand.clear()
        // A move announced for a row of the old queue names nothing in the new one.
        unchosen = null
    }

    /**
     * The command about to run puts the playhead back on [target], which was playing before and did not finish:
     * a chain of unreadable rows moved playback off it, found nothing to play, and returns. [earlier] is the
     * start it had then, when known. See [begin].
     */
    fun announceReturn(target: TrackId, earlier: PlaybackStart?) {
        returning = Return(target, earlier?.takeIf { it.trackId == target }?.sequence)
    }

    /**
     * The command about to run makes [target] current though nobody chose it and nothing played up to it: its row
     * takes the place of the playing one, which is being taken out of the queue. It begins with no cause, as it does
     * where the player makes that move by itself ([playlistChanged]).
     */
    fun announceUnchosen(target: TrackId) {
        unchosen = target
    }

    /**
     * A new playback instance of [trackId] began. An announcement naming this track wins over
     * [observed]; either way the announcement is spent, so one that never came true — Next pressed
     * just as the track ended on its own — cannot label a later transition. An automatic advance onto
     * a track the listener queued by hand is [StartCause.QUEUED]; any start spends that mark.
     *
     * A return ([announceReturn]) that names this track is no new instance: the play that was interrupted is
     * re-described, under the number it had (a new one when that is not known) and with no cause, since nobody chose
     * the track again. Its first half was already recorded with its cause; the rest, heard after the return, then
     * counts as the same listen and not as a second one with a pick or an advance nobody made.
     */
    fun begin(trackId: TrackId, observed: StartCause?): PlaybackStart {
        val back = returning
        returning = null
        val nobodys = unchosen
        unchosen = null
        if (back != null && back.target == trackId) {
            announced = null
            return PlaybackStart(back.sequence ?: ++sequence, trackId, cause = null).also { current = it }
        }
        val queued = queuedByHand.remove(trackId)
        if (nobodys == trackId) {
            announced = null
            return PlaybackStart(++sequence, trackId, cause = null).also { current = it }
        }
        val cause = (announced?.takeIf { it.target == trackId }?.cause ?: observed)
            .let { if (queued && it == StartCause.AUTO_ADVANCE) StartCause.QUEUED else it }
        announced = null
        return PlaybackStart(++sequence, trackId, cause).also { current = it }
    }

    /**
     * The playlist changed and [trackId] is now current. The same track still at the playhead with no
     * command announcing a new start is the playing instance re-described — a queue edit around it,
     * a generated cover — so it keeps its start; anything else began a new play.
     */
    fun playlistChanged(trackId: TrackId) {
        if (current?.trackId == trackId && announced?.target != trackId) return
        begin(trackId, observed = null)
    }

    /** A queue-row tap that seeks within the current item emits no media-item transition. */
    fun restartIfAnnounced(trackId: TrackId): PlaybackStart? {
        val pick = announced ?: return null
        if (pick.target != trackId || pick.cause != StartCause.USER_PICK) return null
        return begin(trackId, observed = null)
    }

    private data class Announcement(val cause: StartCause, val target: TrackId)

    /** [sequence]: the number of the interrupted play, null when it is not known. */
    private data class Return(val target: TrackId, val sequence: Long?)
}

/**
 * Whether a song of Apple's player counts as playing, for the listening history above all: once its start is no longer
 * waited for ([waitedS] null). Asked to play, that player may never start (a song that cannot be fetched), and a state
 * that called it playing meanwhile left a listen the listener had "skipped". Its notice of the start can be missing
 * too, as when a pause and a Play come so close that its state never changed: after [MISSED_START_NOTICE_S] its own
 * word ([saysPlaying]) is enough. Not sooner: right after a load that word may still be about the song before.
 */
internal fun libraryStartConfirmed(waitedS: Double?, saysPlaying: () -> Boolean): Boolean =
    waitedS == null || (waitedS >= MISSED_START_NOTICE_S && saysPlaying())

internal const val MISSED_START_NOTICE_S: Double = 1.0

/** Where a song of Apple's player was when it was last seen playing: [positionMs], at [atS] of the monotonic clock. */
internal data class LibraryPosition(val positionMs: Long, val atS: Double)

/**
 * Whether Apple's player, which now says it is paused, has played its song of [durationMs] to the end. Since iOS 10
 * the end of its queue, here one song, is reported as a pause and no longer as a stop, with the position at the end or
 * back at the start; taken for a pause, the music stopped after every such song. A position at the start is the end
 * only if the song had come so far by [nowS], counted from where it was [seen] playing last: a control that takes it
 * back to the start in the middle is a pause. Asked only for a pause that the app itself did not ask for.
 */
internal fun libraryPauseIsEnd(seen: LibraryPosition?, positionMs: Long, durationMs: Long?, nowS: Double): Boolean {
    if (seen == null || durationMs == null || durationMs <= 0L) return false
    if (positionMs >= durationMs - LIBRARY_END_MS) return true
    val reachedMs = seen.positionMs + ((nowS - seen.atS) * 1000.0).toLong()
    return positionMs <= LIBRARY_REWOUND_MS && reachedMs >= durationMs - LIBRARY_END_BEHIND_MS
}

private const val LIBRARY_END_MS = 250L
private const val LIBRARY_REWOUND_MS = 500L

/** How far short of the end the counted position may be: tags give a length a little longer than what is played. */
private const val LIBRARY_END_BEHIND_MS = 1_500L

/**
 * What to book for the row at [row] that playback has moved on to from the one at [previousRow] because of [cause]. A
 * track that ended and is followed by its own row (a queue of one under repeat all) is played again, not advanced to:
 * Media3 reports that on Android as a repeat too, whichever repeat mode is on.
 */
internal fun startCauseAfterMove(previousRow: Int, row: Int, cause: StartCause): StartCause =
    if (cause == StartCause.AUTO_ADVANCE && row == previousRow) StartCause.REPEAT else cause

/**
 * Whether moving a queue row from [from] to [to] (its index after the move) asked to hear it sooner:
 * it lands ahead of the row playing at [current] and either moved up, or came from the rows already
 * played, which playback would otherwise never reach again. A row moved later, or behind the
 * playhead, is not. Taking a played row out moves the playing one up a place, so from there the
 * row right after it is index [current] itself.
 */
internal fun movedTowardPlayhead(from: Int, to: Int, current: Int?): Boolean = when {
    current == null || from == current -> false
    from < current -> to >= current
    else -> to in (current + 1) until from
}

/**
 * Reads a jump between queue rows that no in-app command announced — a headset, notification or car
 * button. Landing where the transport's Next or Previous would have gone is that skip; anywhere
 * else was chosen directly.
 */
internal fun seekStartCause(toIndex: Int, nextIndex: Int?, previousIndex: Int?): StartCause = when (toIndex) {
    nextIndex -> StartCause.SKIP_NEXT
    previousIndex -> StartCause.SKIP_PREVIOUS
    else -> StartCause.USER_PICK
}

/**
 * The row of [queue] that playback will start on when a controller outside the app installs it —
 * Android Auto's browse tree, a voice request, another app's media browser — and so the track that
 * controller picked. [startIndex] null leaves the choice to the player, which begins on the first
 * row, or on a random one when it shuffles several. That draw cannot be named in advance, so none
 * is: a wrong guess labels nothing, and if the draw is the track already playing, the guess stays
 * announced and could label a later start of the guessed track.
 */
internal fun <T> externalQueueStart(queue: List<T>, startIndex: Int?, shuffled: Boolean): T? = when {
    startIndex != null -> queue.getOrNull(startIndex)
    shuffled && queue.size > 1 -> null
    else -> queue.firstOrNull()
}

/**
 * Books the row SMART just appended for [trackId]: [choice]'s plan position when SMART recommended
 * it. A continuation ([choice] null) is no recommendation, so it clears any position the same track
 * left behind in an earlier row.
 */
internal fun recordSmartPlanPosition(
    positions: MutableMap<TrackId, Int>,
    trackId: TrackId,
    choice: SmartChoice?,
) {
    val position = choice?.planPosition
    if (position != null) positions[trackId] = position else positions.remove(trackId)
}

/**
 * The listener queued [trackId] by hand, so that play is theirs. Plan positions are kept per track,
 * not per row: without this, an earlier SMART pick played again through Play next or Add to queue
 * would reach the listening log as SMART's recommendation. A SMART row of the same track still
 * waiting in the queue loses its position too, because the listener chose that track as well.
 * Continuation labels are kept per track the same way, so the track stops wearing the badge of the
 * filler SMART fell back to, and stops counting against SMART's continuation budget. An earlier
 * removal of the track from this queue ([recordSmartRemoval]) is withdrawn: the listener wants it now.
 */
internal fun releaseSmartProvenance(
    positions: MutableMap<TrackId, Int>,
    continuationIds: MutableSet<TrackId>,
    removedIds: MutableSet<TrackId>,
    trackId: TrackId,
) {
    positions.remove(trackId)
    continuationIds.remove(trackId)
    removedIds.remove(trackId)
}

/**
 * Published SMART plan positions, rebuilt only after structural queue edits — the same contract as
 * [PlaybackContinuationSnapshot]. A row that left the queue takes its position with it, so a track
 * the listener later queues by hand is not mistaken for SMART's pick. A row sent to a player that
 * shows it only later ([sent]) keeps its position meanwhile, and is published once it is there.
 */
internal class PlaybackPlanPositionSnapshot {
    private var lastQueue: List<TrackDescriptor>? = null

    /** The positions as the last [get] left them, with those of rows on their way. */
    private var lastKept: Map<TrackId, Int> = emptyMap()
    private var lastPositions: Map<TrackId, Int> = emptyMap()
    private val onTheirWay = mutableSetOf<TrackId>()

    fun get(queue: List<TrackDescriptor>, positions: MutableMap<TrackId, Int>): Map<TrackId, Int> {
        if (queue === lastQueue && positions == lastKept) return lastPositions
        val shown = queue.mapTo(HashSet()) { it.id }
        onTheirWay.removeAll(shown)
        positions.keys.retainAll(shown + onTheirWay)
        onTheirWay.retainAll(positions.keys)
        lastQueue = queue
        lastKept = positions.toMap()
        lastPositions = lastKept.filterKeys { it in shown }
        return lastPositions
    }

    /** Rows of these tracks were sent to the player; its queue will show them later. */
    fun sent(trackIds: Collection<TrackId>) {
        onTheirWay.addAll(trackIds)
    }

    /** The player was through with rows sent to it and does not hold these: they will never show. */
    fun notTaken(trackIds: Collection<TrackId>) {
        if (onTheirWay.removeAll(trackIds.toSet())) lastQueue = null
    }

    /** Another queue took the player: nothing sent to the one before it is waited for. */
    fun forgetSent() {
        onTheirWay.clear()
    }
}
