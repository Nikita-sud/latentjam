/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.Player
import androidx.media3.common.Timeline
import io.github.nikitasud.latentjam.smart.TrackId
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch

/**
 * The service's pending pause, for the app's controller, the widget and the tile, kept like
 * [AndroidShuffleModeRegistry]. A pause fading out raises no player event and the session still says
 * playing until it lands; readers show it as paused at once. Main-thread only.
 */
internal object AndroidTransportFade {
    private val mutablePausePending = MutableStateFlow(false)

    val pausePending: StateFlow<Boolean> = mutablePausePending.asStateFlow()

    fun publish(pending: Boolean) {
        mutablePausePending.value = pending
    }
}

/**
 * Connection hint of the app's own MediaController. Media3's notification controller and the tile
 * share the app's package, so the package name cannot tell them apart.
 */
internal const val APP_CONTROLLER_HINT: String = "io.github.nikitasud.latentjam.APP_CONTROLLER"

/** A play this close to the start of its row is a start, at full level; further in, a resume. */
internal const val START_OF_ROW_MS: Long = 500L

/** How long an app Next at the tail waits for SMART's next row; a cold ranker plans within seconds. */
private const val NEXT_AT_TAIL_WAIT_MS: Long = 15_000L

/**
 * The pause, resume and manual-change fades for every source, owned by the service.
 *
 * [player] is the ExoPlayer itself: actions reach it directly, never the session player's
 * overrides. A command that may wait for its fade is *deferrable*; one from the app's own
 * controller, or from nobody, is not, because a masking controller would flicker back for the
 * length of the fade (the app asks for a deferred change through an ordered op instead). Every
 * command that runs at once runs before its call returns: Media3 calls the session player in
 * sequences that expect each call to have taken effect.
 *
 * Main thread only. [scope] must run on it ([kotlinx.coroutines.Dispatchers.Main.immediate]).
 */
internal class SessionTransportFades(
    private val player: Player,
    private val scope: CoroutineScope,
    private val nowMs: () -> Long,
    /** Next during an overlap: land on the point of the next track already heard, if there is one. */
    private val landNext: () -> Boolean = { false },
    /** See [phoneCallHoldsSound]. */
    private val heldByCall: () -> Boolean = { false },
    private val announce: (StartCause, Int) -> Unit = { cause, index ->
        AndroidPlaybackStarts.announce(cause, TrackId(player.getMediaItemAt(index).mediaId))
    },
    private val publishPausePending: (Boolean) -> Unit = AndroidTransportFade::publish,
    /** Played time a level-drop guard holds: sized from the output's real buffer where known. */
    private val routeGuardHoldMs: () -> Long = { ROUTE_GUARD_PLAYED_MS },
    /**
     * Where the output itself stands (how much audio it has taken, how large its buffer is, how often it was
     * emptied), when a sink reports it. With it a guard ends on audio the output took and on a flush that happened,
     * not on time alone.
     */
    private val output: EqualizerMeter? = null,
) {
    private val fade = TransportFadeState()
    private val changes = ManualChangeFades(
        fade = fade,
        scope = scope,
        nowMs = nowMs,
        playing = ::sounding,
        sounding = { player.isPlaying },
        onGain = ::updateGainLoop,
    )
    private var pendingPause: Job? = null
    private var gainJob: Job? = null

    /** An automatic advance landed while the changes waited for their silence. */
    private var autoAdvanced = false

    /**
     * A Next found no row after the playhead. The app's: the change before it (a pick of the last row,
     * an earlier Next) got there after the app looked. A headset's: SMART has yet to plan the row
     * ([nextKeyWaitsForSmart]). As the app's own Next at the tail does, it
     * waits for the row planned next — the app plans when it sees the new row — and goes there when
     * it arrives. Any other command, a pause or a transition drops it, and so does a row that comes
     * only after [NEXT_AT_TAIL_WAIT_MS] (SMART had nothing; a song queued by hand later must not be
     * skipped to).
     */
    private var nextAtTail: (() -> Unit)? = null
    private var nextAtTailUntilMs = 0L

    /** A queue edit or a shuffle change by the listener: a Next waiting at the tail is not for its rows. */
    fun dropNextAtTail() {
        nextAtTail = null
    }

    /** What the controllers set; the ExoPlayer plays at this times the fade's gain. */
    var baseVolume: Float = 1f
        private set
    private var unmutedVolume = 1f

    /** Below 1 while audio processed for the previous output is still playing out (see [guardLevelDrop]). */
    private var routeGuard = 1f
    private var routeGuardFrom = 0
    private var routeGuardJob: Job? = null

    /** Whether the guard under way lasts its least played time whatever the output took: any drop not made by hand. */
    private var routeGuardLeastTime = false

    val pausePending: Boolean get() = fade.pausePending

    private val listener = object : Player.Listener {
        override fun onIsPlayingChanged(isPlaying: Boolean) {
            if (isPlaying) fade.onPlaybackStarted(nowMs())
            updateGainLoop()
        }

        override fun onPlayWhenReadyChanged(playWhenReady: Boolean, reason: Int) {
            // Whoever paused — this envelope, focus loss, becoming noisy — the transport settled.
            if (!playWhenReady) reset()
            updateGainLoop()
        }

        override fun onPlaybackStateChanged(playbackState: Int) {
            // A stop, an error or the end released the output and its buffer: nothing old is left to guard.
            if (playbackState == Player.STATE_IDLE || playbackState == Player.STATE_ENDED) clearRouteGuard()
            // The app goes on from the end by itself as soon as SMART has planned: that is the move this Next asked for.
            if (playbackState == Player.STATE_ENDED) nextAtTail = null
        }

        override fun onPositionDiscontinuity(
            oldPosition: Player.PositionInfo,
            newPosition: Player.PositionInfo,
            reason: Int,
        ) {
            // A seek flushes the output buffer: what the guard covered is gone. A seek to the same place may be
            // skipped without a flush, so only a real move counts.
            val moved = oldPosition.mediaItemIndex != newPosition.mediaItemIndex || oldPosition.positionMs != newPosition.positionMs
            if (reason == Player.DISCONTINUITY_REASON_SEEK && moved) clearRouteGuardAfterFlush()
        }

        override fun onMediaItemTransition(mediaItem: MediaItem?, reason: Int) {
            nextAtTail = null
            if (reason == Player.MEDIA_ITEM_TRANSITION_REASON_AUTO && changes.pending) autoAdvanced = true
        }

        override fun onTimelineChanged(timeline: Timeline, reason: Int) {
            val waiting = nextAtTail ?: return
            if (nowMs() > nextAtTailUntilMs || AndroidShuffleModeRegistry.mode.value != ShuffleMode.SMART) {
                nextAtTail = null
                return
            }
            if (!player.hasNextMediaItem()) return
            nextAtTail = null
            next(deferrable = true, appOp = true, plain = waiting)
        }
    }

    init {
        player.addListener(listener)
    }

    fun release() {
        player.removeListener(listener)
        pendingPause?.cancel()
        pendingPause = null
        gainJob?.cancel()
        gainJob = null
        routeGuardJob?.cancel()
        routeGuardJob = null
        publishPausePending(false)
    }

    /**
     * The output changed to one with a lower level: audio already in the output buffer was processed at
     * [fromMillibels], the device now wants [toMillibels]. Up to [ROUTE_GUARD_PLAYED_MS] of it may still play: the
     * player volume (which acts on that buffer at once) drops by the difference until that much has played, then
     * rises back over [ROUTE_GUARD_RISE_MS]. In between, new audio is briefly quieter, never louder. A second change
     * while the guard holds measures from the loudest level still buffered, so guards do not multiply, and it can
     * only deepen the guard: the audio the first one covers is still in the buffer, whatever came after.
     *
     * Where the output reports ([output]), the played time is only the least the guard holds: it then stays until
     * the output has taken a whole buffer of audio rendered after the drop, or was emptied ([oldAudioGone]). A
     * playhead that Media3 keeps moving through a stalled output cannot end it early.
     *
     * [byHand]: the listener lowered the level of the output in use. No device is opening, so there is no stall to
     * leave room for: such a guard has no least played time and ends as soon as the old audio is gone. Dragging the
     * level down is a row of such drops, each starting the wait over; it ends half a second or so after the last
     * instead of a second and a half. A drop by hand that joins a guard with a least time keeps it, and where no
     * output reports the played time is all there is to go by.
     */
    fun guardLevelDrop(fromMillibels: Int, toMillibels: Int, byHand: Boolean = false) {
        if (toMillibels >= fromMillibels) return
        val active = routeGuardJob?.isActive == true
        val leastTime = !byHand || output == null || (active && routeGuardLeastTime)
        routeGuardLeastTime = leastTime
        val reference = if (active) maxOf(routeGuardFrom, fromMillibels) else fromMillibels
        routeGuardFrom = reference
        val ratio = AndroidEqualizerController.levelRatio(reference, toMillibels).coerceIn(MIN_ROUTE_GUARD, 1f)
        routeGuard = if (active) minOf(routeGuard, ratio) else ratio
        applyVolume()
        routeGuardJob?.cancel()
        val takenAtDrop = output?.stageTakenUs ?: 0L
        val flushesAtDrop = output?.outputFlushes ?: 0
        val putOutAtDrop = output?.stagePutOutUs ?: 0L
        routeGuardJob = scope.launch {
            // Played means the playhead moved. Media3 smooths it toward wall time, so a stall while the new device
            // opens still counts for most of its length: [ROUTE_GUARD_PLAYED_MS] leaves room for that. A jump (seek,
            // new track) counts as one tick. Paused, it looks less often.
            var played = 0L
            var lastIndex = player.currentMediaItemIndex
            var lastPosition = player.currentPosition
            val hold = routeGuardHoldMs()
            val least = if (leastTime) hold else 0L
            while (played < least || !oldAudioGone(takenAtDrop, flushesAtDrop, putOutAtDrop)) {
                delay(if (player.isPlaying) GAIN_RAMP_TICK_MS else ROUTE_GUARD_IDLE_TICK_MS)
                val index = player.currentMediaItemIndex
                val position = player.currentPosition
                val moved = position - lastPosition
                val speed = player.playbackParameters.speed.takeIf { it > 0f } ?: 1f
                played += when {
                    index != lastIndex || moved < 0 || moved > ROUTE_GUARD_MAX_TICK_MS -> if (player.isPlaying) GAIN_RAMP_TICK_MS else 0L
                    else -> (moved / speed).toLong()
                }
                lastIndex = index
                lastPosition = position
            }
            val from = routeGuard
            val start = nowMs()
            while (true) {
                val progress = ((nowMs() - start).toFloat() / ROUTE_GUARD_RISE_MS).coerceIn(0f, 1f)
                routeGuard = from + (1f - from) * progress
                applyVolume()
                if (progress >= 1f) break
                delay(GAIN_RAMP_TICK_MS)
            }
            routeGuard = 1f
            applyVolume()
        }
    }

    /**
     * Whether the audio rendered before a drop (it lies before [takenAtDrop], [EqualizerMeter.stageTakenUs] then)
     * has left the output's buffer. The buffer is first in, first out: it has, once the output took a whole buffer
     * of audio rendered since and [ROUTE_GUARD_NEW_AUDIO_US] more, or was emptied. That is a count of frames the
     * output accepted, not a position: no clock runs it on while the output stalls. True too where no output
     * reports, and once the stage put out [ROUTE_GUARD_OVERTIME_MS] more audio than that since the drop
     * ([putOutAtDrop], [EqualizerMeter.stagePutOutUs] then) without the output being known to have taken a buffer of
     * it (dropped at flush after flush): audio that never comes must not hold the music down for good. That, too, is
     * a count of audio and not of time. While an output stalls the stage is given nothing, however long the playhead
     * runs on: what was buffered before the stall is still to come, and stays guarded.
     */
    private fun oldAudioGone(takenAtDrop: Long, flushesAtDrop: Int, putOutAtDrop: Long): Boolean {
        val sink = output ?: return true
        if (sink.outputFlushes != flushesAtDrop) return true
        val bufferUs = sink.outputBufferUs.takeIf { it > 0L } ?: ROUTE_GUARD_LARGEST_BUFFER_US
        if (sink.stageWrittenUs - takenAtDrop >= bufferUs + ROUTE_GUARD_NEW_AUDIO_US) return true
        return sink.stagePutOutUs - putOutAtDrop >= bufferUs + ROUTE_GUARD_NEW_AUDIO_US + ROUTE_GUARD_OVERTIME_MS * 1_000L
    }

    /**
     * A seek or a new queue empties the output buffer on the playback thread just after the app's call. The guard
     * that was holding then, and only that one, ends once that has happened (where the output says so; otherwise
     * once it had time to); a newer guard stays. An output that is not emptied after all leaves the guard to run
     * its own course.
     */
    private fun clearRouteGuardAfterFlush() {
        val job = routeGuardJob?.takeIf { it.isActive } ?: return
        val sink = output
        val flushesBefore = sink?.outputFlushes ?: 0
        scope.launch {
            if (sink == null) {
                delay(ROUTE_GUARD_FLUSH_SETTLE_MS)
            } else {
                var waited = 0L
                while (sink.outputFlushes == flushesBefore) {
                    if (waited >= ROUTE_GUARD_FLUSH_WAIT_MS) return@launch
                    delay(GAIN_RAMP_TICK_MS)
                    waited += GAIN_RAMP_TICK_MS
                }
            }
            if (routeGuardJob === job) clearRouteGuard()
        }
    }

    private fun clearRouteGuard() {
        if (routeGuardJob == null && routeGuard == 1f) return
        routeGuardJob?.cancel()
        routeGuardJob = null
        routeGuard = 1f
        applyVolume()
    }

    /** The music is sounding and no pause is on its way. */
    private fun sounding(): Boolean = player.isPlaying && !fade.pausePending

    fun pause(deferrable: Boolean) {
        nextAtTail = null
        if (fade.pausePending) {
            // A second pause from a car or a notification must not cut the fade short.
            if (deferrable) return
            pendingPause?.cancel()
            pendingPause = null
        }
        runNow { changes.flush() }
        if (!deferrable || !player.isPlaying) {
            player.pause()
            reset()
            updateGainLoop()
            return
        }
        fade.beginPause(nowMs())
        publishPausePending(true)
        updateGainLoop()
        pendingPause = scope.launch {
            delay(TRANSPORT_FADE_OUT_MS)
            // Install silence before stopping; the last gain tick may have been delayed.
            applyVolume()
            pendingPause = null
            player.pause()
            reset()
            updateGainLoop()
        }
    }

    fun play() {
        // A redundant PLAY from a head unit or a voice request must not dip the music.
        if (player.playWhenReady && !fade.pausePending) {
            if (!heldByCall()) player.play()
            return
        }
        runNow { changes.flush() }
        when {
            fade.pausePending -> {
                pendingPause?.cancel()
                pendingPause = null
                fade.beginResume(nowMs(), startImmediately = player.isPlaying)
                publishPausePending(false)
            }
            // A new queue, a pick, a restart: the opening plays as it is.
            player.currentPosition <= START_OF_ROW_MS -> fade.reset()
            // A paused row resumed rises once playback actually runs.
            else -> fade.beginResume(nowMs(), startImmediately = player.isPlaying)
        }
        applyVolume()
        player.play()
        updateGainLoop()
    }

    fun setPlayWhenReady(playWhenReady: Boolean, deferrable: Boolean) {
        if (playWhenReady) play() else pause(deferrable)
    }

    /** Next. [appOp]: the app asked; history is told here, at the change. */
    fun next(deferrable: Boolean, appOp: Boolean = false, plain: () -> Unit) {
        nextAtTail = null
        val action = action@{
            if (appOp && !player.hasNextMediaItem()) {
                // Only SMART plans a row after the tail; elsewhere a Next there does nothing, as before.
                if (AndroidShuffleModeRegistry.mode.value != ShuffleMode.SMART) return@action
                nextAtTail = plain
                nextAtTailUntilMs = nowMs() + NEXT_AT_TAIL_WAIT_MS
                return@action
            }
            if (appOp) player.nextMediaItemIndex.takeIf { it != C.INDEX_UNSET }?.let { announce(StartCause.SKIP_NEXT, it) }
            if (!landNext()) plain()
            if (appOp) prepareIfIdle()
        }
        // Nowhere to go: no dip for a Next that does nothing.
        if (!changes.pending && !player.hasNextMediaItem()) {
            action()
            return
        }
        change(ManualChange.TRACK, deferrable, action = action)
    }

    /**
     * Previous: to the row before near the start of a track, else a restart. The first change of a
     * batch decides at the press, so the fade-out cannot push it past the threshold, and becomes a
     * pick by mediaId; later ones read the player as the changes before them left it.
     */
    fun previous(deferrable: Boolean, appOp: Boolean = false) {
        if (deferrable && !changes.pending && sounding()) {
            val toRowBefore = player.hasPreviousMediaItem() &&
                player.currentPosition <= player.maxSeekToPreviousPosition
            val index = if (toRowBefore) player.previousMediaItemIndex else player.currentMediaItemIndex
            val mediaId = player.mediaIdAt(index)
            if (mediaId != null) {
                change(
                    if (toRowBefore) ManualChange.TRACK else ManualChange.SEEK,
                    deferrable = true,
                    survivesAutoAdvance = true,
                ) {
                    val target = player.indexNear(mediaId, index) ?: return@change
                    if (appOp && toRowBefore) announce(StartCause.SKIP_PREVIOUS, target)
                    player.seekTo(target, 0L)
                    if (appOp) prepareIfIdle()
                }
                return
            }
        }
        change(ManualChange.TRACK, deferrable) {
            if (appOp && player.hasPreviousMediaItem() &&
                player.currentPosition <= player.maxSeekToPreviousPosition
            ) {
                announce(StartCause.SKIP_PREVIOUS, player.previousMediaItemIndex)
            }
            player.seekToPrevious()
            if (appOp) prepareIfIdle()
        }
    }

    /** Another row: resolved by its mediaId at the change, so a queue edit meanwhile cannot shift it. */
    fun pick(
        index: Int,
        positionMs: Long,
        deferrable: Boolean,
        mediaId: String? = player.mediaIdAt(index),
        appOp: Boolean = false,
    ) {
        change(ManualChange.TRACK, deferrable, survivesAutoAdvance = true) {
            val target = if (mediaId == null) {
                index.takeIf { it in 0 until player.mediaItemCount }
            } else {
                player.indexNear(mediaId, index)
            } ?: return@change
            if (appOp) announce(StartCause.USER_PICK, target)
            if (positionMs == C.TIME_UNSET) player.seekToDefaultPosition(target) else player.seekTo(target, positionMs)
            if (appOp) {
                prepareIfIdle()
                // Paused meanwhile by the system (becoming noisy, focus loss): the row is picked
                // but stays paused; a pause from a controller ran this pick before it.
                if (player.playWhenReady) play()
            }
        }
    }

    /** Another row by Media3's own traversal, e.g. Previous straight to the row before. */
    fun track(deferrable: Boolean, action: () -> Unit) = change(ManualChange.TRACK, deferrable, action = action)

    /** A move within the row. */
    fun seek(deferrable: Boolean, action: () -> Unit) = change(ManualChange.SEEK, deferrable, action = action)

    /**
     * A queue is installed or playback stops: what was asked before happens first, a pause on its
     * way lands now (the new queue must not start by itself), and the envelope starts over.
     */
    fun replaceQueue() {
        runNow { changes.flush() }
        if (fade.pausePending) {
            pendingPause?.cancel()
            pendingPause = null
            player.pause()
        }
        reset()
        // The new queue empties the output buffer just after this call, on the playback thread: let it, then clear.
        clearRouteGuardAfterFlush()
        updateGainLoop()
    }

    fun setVolume(volume: Float) {
        baseVolume = if (volume.isFinite()) volume.coerceIn(0f, 1f) else 1f
        applyVolume()
    }

    fun mute() {
        if (baseVolume > 0f) unmutedVolume = baseVolume
        setVolume(0f)
    }

    fun unmute() = setVolume(unmutedVolume)

    private fun change(
        kind: ManualChange,
        deferrable: Boolean,
        survivesAutoAdvance: Boolean = false,
        action: () -> Unit,
    ) {
        nextAtTail = null
        if (!deferrable) {
            // Never waits, but what was asked before it happens first and the sound comes back.
            runNow { changes.settle() }
            action()
            return
        }
        if (!changes.pending) autoAdvanced = false
        // After an automatic advance the listener already has a new track; a skip or seek meant for
        // the old one would land in the wrong song. A pick names its row and still runs.
        runNow { changes.run(kind) { if (survivesAutoAdvance || !autoAdvanced) action() } }
    }

    private fun prepareIfIdle() {
        if (player.playbackState == Player.STATE_IDLE) player.prepare()
    }

    private fun reset() {
        nextAtTail = null
        pendingPause?.cancel()
        pendingPause = null
        fade.reset()
        publishPausePending(false)
    }

    private fun applyVolume() {
        val volume = (baseVolume * fade.gainAt(nowMs()) * routeGuard).coerceIn(0f, 1f)
        if (player.volume != volume) player.volume = volume
    }

    /** Samples the envelope at 20 ms while it moves; idle otherwise. */
    private fun updateGainLoop() {
        gainJob?.cancel()
        gainJob = null
        applyVolume()
        if (!player.isPlaying || !fade.active) return
        gainJob = scope.launch {
            while (isActive && fade.active) {
                applyVolume()
                delay(GAIN_RAMP_TICK_MS)
            }
            applyVolume()
        }
    }

    /** Runs [block] before returning when it does not suspend, as every at-once path here does. */
    private fun runNow(block: suspend () -> Unit) {
        scope.launch(start = CoroutineStart.UNDISPATCHED) { block() }
    }
}

private fun Player.mediaIdAt(index: Int): String? =
    index.takeIf { it in 0 until mediaItemCount }?.let { getMediaItemAt(it).mediaId }

/** The row holding [mediaId] closest to [index], or null when it left the queue. */
private fun Player.indexNear(mediaId: String, index: Int): Int? {
    val count = mediaItemCount
    for (distance in 0 until count) {
        val before = index - distance
        if (before in 0 until count && getMediaItemAt(before).mediaId == mediaId) return before
        val after = index + distance
        if (after in 0 until count && getMediaItemAt(after).mediaId == mediaId) return after
    }
    return null
}

/**
 * The session's player: every transport command goes through [fades], so a pause, a resume, a skip
 * or a seek from the notification, a headset, a car or the tile fades like the app's own.
 * [deferrable] says whether the command now being handled may wait for its fade (see
 * [SessionTransportFades]).
 */
internal open class TransportFadingPlayer(
    player: Player,
    private val fades: SessionTransportFades,
    private val deferrable: () -> Boolean,
) : LoadedQueueKeeper(player) {

    override fun play() = fades.play()

    override fun pause() = fades.pause(deferrable())

    override fun setPlayWhenReady(playWhenReady: Boolean) =
        fades.setPlayWhenReady(playWhenReady, deferrable())

    override fun seekToNext() = fades.next(deferrable()) { wrappedPlayer.seekToNext() }

    override fun seekToNextMediaItem() = fades.next(deferrable()) { wrappedPlayer.seekToNextMediaItem() }

    override fun seekToPrevious() = fades.previous(deferrable())

    override fun seekToPreviousMediaItem() = fades.track(deferrable()) { wrappedPlayer.seekToPreviousMediaItem() }

    override fun seekTo(mediaItemIndex: Int, positionMs: Long) =
        fades.pick(mediaItemIndex, positionMs, deferrable())

    override fun seekToDefaultPosition(mediaItemIndex: Int) =
        fades.pick(mediaItemIndex, C.TIME_UNSET, deferrable())

    override fun seekTo(positionMs: Long) = fades.seek(deferrable()) { wrappedPlayer.seekTo(positionMs) }

    override fun seekToDefaultPosition() = fades.seek(deferrable()) { wrappedPlayer.seekToDefaultPosition() }

    override fun seekBack() = fades.seek(deferrable()) { wrappedPlayer.seekBack() }

    override fun seekForward() = fades.seek(deferrable()) { wrappedPlayer.seekForward() }

    override fun stop() {
        fades.replaceQueue()
        super.stop()
    }

    override fun onReplaceQueue() = fades.replaceQueue()

    // A row the listener moves into place is not the one a Next waiting at the tail was for.
    override fun moveMediaItem(currentIndex: Int, newIndex: Int) {
        fades.dropNextAtTail()
        wrappedPlayer.moveMediaItem(currentIndex, newIndex)
    }

    override fun moveMediaItems(fromIndex: Int, toIndex: Int, newIndex: Int) {
        fades.dropNextAtTail()
        wrappedPlayer.moveMediaItems(fromIndex, toIndex, newIndex)
    }

    override fun getVolume(): Float = fades.baseVolume

    override fun setVolume(volume: Float) = fades.setVolume(volume)

    override fun mute() = fades.mute()

    override fun unmute() = fades.unmute()
}

/**
 * Played time after an output change before the player volume comes back: Media3's largest PCM AudioTrack buffer
 * (750 ms) plus the stage outputs queued in front of it, plus room for a stall of up to about 0.7 s while the new
 * device opens (the playhead Media3 reports keeps moving through one at about 90 % of wall time).
 */
internal const val ROUTE_GUARD_PLAYED_MS: Long = 1_500L

/**
 * The guard's hold for an AudioTrack buffer of [bufferUs] (unknown: [ROUTE_GUARD_PLAYED_MS]): the buffer, 250 ms for
 * the stage outputs queued in front of it, and 450 ms for a stall while the new device opens. Media3's usual PCM
 * buffer is 250 ms, so the music is rarely held down a whole second longer than the old audio lasts.
 */
internal fun routeGuardHoldMs(bufferUs: Long): Long =
    if (bufferUs <= 0L) ROUTE_GUARD_PLAYED_MS else (bufferUs / 1000L + 700L).coerceAtMost(ROUTE_GUARD_PLAYED_MS)
internal const val ROUTE_GUARD_RISE_MS: Long = 300L
/** A playhead move larger than this in one tick is a jump (seek, catch-up), not playout. */
private const val ROUTE_GUARD_MAX_TICK_MS: Long = 200L
private const val ROUTE_GUARD_FLUSH_SETTLE_MS: Long = 200L
/** How long a guard waits to see the output emptied after a seek or a new queue before it carries on by itself. */
private const val ROUTE_GUARD_FLUSH_WAIT_MS: Long = 2_000L
/**
 * New audio the output must have taken beyond one whole buffer before the old audio counts as gone: the 20 ms a level
 * takes to fall and the limiter's delay in front of it (the first audio after a drop is still on its way down), and
 * room for an output that holds somewhat more than the buffer it reports.
 */
internal const val ROUTE_GUARD_NEW_AUDIO_US: Long = 250_000L
/** Media3's largest PCM AudioTrack buffer: assumed while the output has not reported its own. */
private const val ROUTE_GUARD_LARGEST_BUFFER_US: Long = 750_000L
/** Audio the output's last stage put out, beyond a buffer of it, after which a guard ends although the output is not known to have taken that buffer. */
internal const val ROUTE_GUARD_OVERTIME_MS: Long = 3_000L
private const val ROUTE_GUARD_IDLE_TICK_MS: Long = 200L
private const val MIN_ROUTE_GUARD: Float = 0.001f
