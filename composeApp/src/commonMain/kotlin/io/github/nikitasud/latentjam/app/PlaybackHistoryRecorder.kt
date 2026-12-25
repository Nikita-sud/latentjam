/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.history.HistorySessionTracker
import io.github.nikitasud.latentjam.history.ListenEvent
import io.github.nikitasud.latentjam.history.ListenStart
import io.github.nikitasud.latentjam.history.ListenStartSignal
import io.github.nikitasud.latentjam.history.ListeningHistory
import io.github.nikitasud.latentjam.history.epochMillis
import io.github.nikitasud.latentjam.playback.NowPlaying
import io.github.nikitasud.latentjam.playback.PlaybackController
import io.github.nikitasud.latentjam.playback.PlaybackStart
import io.github.nikitasud.latentjam.playback.StartCause
import io.github.nikitasud.latentjam.smart.TrackId
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.emptyFlow
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.merge
import kotlinx.coroutines.flow.transformLatest
import kotlinx.coroutines.launch

/**
 * Bridges playback to the listening history — the single place the two meet
 * (mirror of [EngineNextTrackChooser] on the engine side). Collects the
 * now-playing snapshots, lets the pure [HistorySessionTracker] detect track
 * transitions, and records the finished sessions.
 *
 * The ticker inside the playback controller refreshes positions ~2×/s while
 * playing, which keeps the tracker's furthest-position measurement honest.
 */
@OptIn(ExperimentalCoroutinesApi::class)
fun CoroutineScope.launchPlaybackHistoryRecorder(
    playback: PlaybackController,
    history: ListeningHistory,
    enabled: StateFlow<Boolean>,
    /** Each emission asks the gate to finalize the in-progress session (see [PlaybackHistoryGate.flush]). */
    flushRequests: Flow<Unit> = emptyFlow(),
    /** Each emission drops the in-progress session unrecorded: the history was cleared (see [PlaybackHistoryGate.forget]). */
    forgetRequests: Flow<Unit> = emptyFlow(),
    /**
     * Stable id of the collection the current queue was started from, or null. Sampled with each
     * snapshot rather than combined into the stream: an extra snapshot for a label change would
     * look like a stalled playhead and shave listening time off the session.
     */
    parentId: () -> String? = { null },
    onRecorded: () -> Unit = {},
    /** Each snapshot while history is on (SMART's impression log follows the queue and the playhead). */
    onSnapshot: suspend (NowPlaying) -> Unit = {},
    /** Each listen once recorded, and whether a pause closed it (it may then go on later as a second listen). */
    onListen: suspend (event: ListenEvent, endedByPause: Boolean) -> Unit = { _, _ -> },
    /**
     * Whether a pause now ends the sitting: the app is not on screen, so nothing would ask for a flush when the
     * listener walks away. A pause from a headset, the notification, a widget, the sleep timer, or the queue running
     * out then closes the listen itself; without it the last track of such a sitting was written only if the app
     * was opened again before the process was reclaimed.
     */
    sittingEndsAtPause: () -> Boolean = { false },
    /** Adds what the player cannot see to a finished listen before it is recorded (PersonalSignals). */
    annotate: (ListenEvent) -> ListenEvent = { it },
    /**
     * The track a listen of [TrackId] is written under: itself, or the track a duplicate merge put it into
     * ([DuplicateMerges]). A merged copy that was playing, or still stands in the queue, plays on under its own id;
     * asked as the listen is written, so the tracker and SMART's log go on following the queue's own ids.
     */
    writtenAs: suspend (TrackId) -> TrackId = { it },
    /** Where the listen in progress is noted, for the process that does not live to write it ([ListenCheckpoint]). */
    checkpoints: ListenCheckpointStore? = null,
    /** Wall time, read when a snapshot or a flush is emitted. */
    clock: () -> Long = ::epochMillis,
): Job = launch {
    val gate = PlaybackHistoryGate(initiallyEnabled = enabled.value)
    val checkpoint = checkpoints?.let { ListenCheckpoint(it, annotate) }
    // First, before any snapshot of this process: the listen the last one did not live to write. With the switch as
    // it is now; a listen noted while history was on is not written after it was switched off.
    // [owed] until the log has it: one that could not be written (a full disk) keeps its record, and is tried again
    // with the next listen that ends, or by the next process.
    var owed = checkpoint?.left()?.takeIf { enabled.value }
    suspend fun writeOwed(again: Boolean) {
        val left = owed ?: return
        try {
            val written = left.copy(trackId = runCatching { writtenAs(left.trackId) }.getOrDefault(left.trackId))
            // A process can end between writing a listen and removing its checkpoint: that listen is in the log.
            fun List<ListenEvent>.holdIt() = any { it.trackId == written.trackId && it.startedAtMs == written.startedAtMs }
            if (!history.recentEvents(CHECKPOINT_LOOK_BACK).holdIt()) {
                if (again) {
                    // Not appended: the append that failed may have left its line in the file, unknown to this
                    // process, and a second one would count the listen twice. The whole log is written anew instead.
                    history.merge(listOf(written), Int.MAX_VALUE) { existing, listen -> existing + listen }
                } else {
                    history.record(written)
                }
                onRecorded()
            }
            owed = null
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (failure: Throwable) {
            println(
                "Listening history could not take the listen a closed session left: " +
                    (failure.message ?: failure::class.simpleName.orEmpty()),
            )
        }
    }
    owed?.let { left ->
        writeOwed(again = false)
        // Not onListen: what follows the queue was told of this play, if at all, by the process that played it.
        // The queue comes back on the track a merged copy went into, or on the copy where that is shown again.
        gate.countedAtLaunch(left, runCatching { writtenAs(left.trackId) }.getOrDefault(left.trackId))
    }
    if (owed == null) checkpoint?.clear()
    // One merged stream, one collector: snapshots and flushes are serialized through the same
    // coroutine, so the gate needs no synchronization.
    merge(
        playback.state.combine(enabled) { now, isEnabled ->
            // The time is read here, with the position it belongs to. Read when the snapshot was processed, the
            // snapshots that had waited behind a slow write (the log being loaded, an import holding it) all got
            // one time: the tracker counts no more listening than wall time allows, and counted none for them.
            // A temporary track (a file opened from another app, see [withoutTemporaryTracks]) is no listening: to the
            // history and to SMART's log it reads as nothing playing, which ends the listen before it as a stop does.
            HistoryCommand.Snapshot(withoutTemporaryTracks(now), isEnabled, parentId(), clock())
        },
        flushRequests.map { HistoryCommand.Flush(clock()) },
        forgetRequests.map { HistoryCommand.Forget(withoutTemporaryTracks(playback.state.value)) },
        playback.state.map { it.isPlaying }.distinctUntilChanged().transformLatest<Boolean, HistoryCommand> { playing ->
            if (playing) return@transformLatest
            // A pause taken back within a moment (a call that is declined, a wrong press) is not an end.
            delay(PAUSE_SETTLE_MS)
            if (sittingEndsAtPause()) emit(HistoryCommand.Flush(clock()))
        },
    ).collect { command ->
        if (command is HistoryCommand.Snapshot && command.enabled) runCatching { onSnapshot(command.now) }
        val finished = when (command) {
            is HistoryCommand.Snapshot ->
                gate.onSnapshot(command.now, command.enabled, command.atMs, command.parentId)
            is HistoryCommand.Flush ->
                // A flush while sound is still playing is premature: the eventual transition
                // records the session with its full played time, and until then the checkpoint
                // below holds it as it stands, for a process that ends first. Backgrounding
                // while PAUSED is the real signal that the sitting is over.
                if (playback.state.value.isPlaying) null else gate.flush(command.nowMs)
            is HistoryCommand.Forget -> {
                gate.forget(command.now)
                null
            }
        }
        if (owed != null) {
            // Cleared or switched off, the history wants no listen from before; otherwise the owed one goes first.
            if (command is HistoryCommand.Forget || (command is HistoryCommand.Snapshot && !command.enabled)) owed = null
            else if (finished != null) writeOwed(again = true)
        }
        finished?.let(annotate)?.let { event ->
            try {
                val written = runCatching { writtenAs(event.trackId) }.getOrDefault(event.trackId)
                history.record(if (written == event.trackId) event else event.copy(trackId = written))
                onRecorded()
                runCatching { onListen(event, command is HistoryCommand.Flush) }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (failure: Throwable) {
                // This is the one process-lifetime history collector. A transient private-storage
                // failure may cost this finished session, but must not cancel the collector and
                // silently discard every later session until the app is restarted. Keep consuming
                // playback snapshots so the next transition gets an independent durable attempt.
                println(
                    "Listening history append failed; recording will continue: " +
                        (failure.message ?: failure::class.simpleName.orEmpty()),
                )
            }
        }
        // After the log: a listen just written is no longer in progress, and its checkpoint goes only now. While a
        // listen is still owed the one record there is stays its own.
        checkpoint?.takeIf { owed == null }?.let { note ->
            val atMs = when (command) {
                is HistoryCommand.Snapshot -> command.atMs
                is HistoryCommand.Flush -> command.nowMs
                is HistoryCommand.Forget -> clock()
            }
            note.note(gate.inProgress(atMs), atMs, leaving = command is HistoryCommand.Flush)
        }
    }
}

/**
 * Privacy boundary between the always-live player state and the durable listening log.
 *
 * Disabling history drops the in-progress session immediately. Re-enabling during a track waits for
 * the next play (another track, or this one started anew) instead of treating the existing absolute playhead
 * position as newly listened time.
 * This makes the switch honest even when it is changed with music already playing.
 */
internal class PlaybackHistoryGate(initiallyEnabled: Boolean) {

    private var recording = initiallyEnabled
    private var tracker = HistorySessionTracker()
    private var ignoredTrackAfterEnabling: TrackId? = null

    /** The listen a checkpoint brought into the log at this start; see [countedAtLaunch]. */
    private var counted: CountedListen? = null

    private class CountedListen(val trackIds: Set<TrackId>, val untilMs: Long)

    /** The play of [ignoredTrackAfterEnabling] that is being kept out; a later start of that track is a new listen. */
    private var ignoredStart: Long? = null

    fun onSnapshot(now: NowPlaying, enabled: Boolean, nowMs: Long, parentId: String? = null) = when {
        !enabled -> {
            if (recording) tracker = HistorySessionTracker()
            recording = false
            ignoredTrackAfterEnabling = null
            counted = null
            null
        }

        !recording -> {
            recording = true
            tracker = HistorySessionTracker()
            // A null current track arms the tracker immediately; otherwise begin with the next one.
            ignorePlayInProgress(now)
            null
        }

        ignoredTrackAfterEnabling != null && ignoredTrackAfterEnabling == now.track?.id &&
            !startsIgnoredTrackAnew(now.playbackStart) -> null

        // Heard and written already: the session opens where the written listen ends.
        replaysCounted(now) -> null

        else -> {
            ignoredTrackAfterEnabling = null
            val trackId = now.track?.id
            tracker.onSnapshot(
                trackId = trackId,
                positionMs = now.positionMs,
                trackDurationMs = now.durationMs,
                currentShuffleMode = now.shuffleMode.name,
                nowMs = nowMs,
                isPlaying = now.isPlaying,
                start = now.playbackStart?.toListenStartSignal(),
                smartPlanPosition = trackId?.let(now.smartPlanPositions::get),
                parentId = parentId,
            )
        }
    }

    /**
     * Finalizes the in-progress session without waiting for a track transition — the
     * backgrounding hook. Without it the log only gains a session when playback moves OFF a
     * track, so the last track of every sitting was silently dropped when the app was killed.
     *
     * Honors the privacy boundary exactly as [onSnapshot] does: nothing is recorded while
     * recording is off, and a track that is being ignored until the next one stays ignored —
     * the tracker simply has no session open for it.
     */
    fun flush(nowMs: Long? = null): ListenEvent? {
        if (!recording) return null
        return tracker.flush(nowMs)
    }

    /** The listen in progress as it stands at [nowMs], nothing closed; null while recording is off or none is open. */
    fun inProgress(nowMs: Long? = null): ListenEvent? = if (recording) tracker.inProgress(nowMs) else null

    /**
     * [left] is a listen the last process did not live to write, put into the log at this start from its checkpoint:
     * it holds the track up to [ListenEvent.playedMs]. The player reopens that track a little before that point (its
     * saved position moves in ten-second steps while a track plays, see [resumePositionMs]), so going on with the
     * track first plays a few seconds the written listen already has. They are not heard into a new listen: its
     * session opens when the playhead reaches the end of the written one. The rest then begins where that one
     * stopped, which is what makes the log read the two as one listen
     * ([io.github.nikitasud.latentjam.history.ListeningNormalization.joinResumed]) and count no second twice.
     * [writtenAs] is the track it is in the log under, another one where [left] was heard on a merged copy.
     */
    fun countedAtLaunch(left: ListenEvent, writtenAs: TrackId = left.trackId) {
        if (recording) counted = CountedListen(setOf(left.trackId, writtenAs), left.playedMs)
    }

    /**
     * Whether [now] plays what the listen written at launch already holds ([countedAtLaunch]): its track, going on
     * (no cause: nobody chose it again), at most [RETURN_WINDOW_MS] before the point that listen reached. Anything
     * else playing ends the matter: another track, the track picked anew, a position further back (a restart) or
     * past that point (the rest of the listen, which is recorded).
     */
    private fun replaysCounted(now: NowPlaying): Boolean {
        val listen = counted ?: return false
        // At rest nothing is heard and nothing is decided: the restored track waits for Play.
        if (!now.isPlaying) return false
        val track = now.track?.id
        val chosenAnew = now.playbackStart?.takeIf { it.trackId == track }?.cause != null
        val before = listen.untilMs - now.positionMs
        if (track in listen.trackIds && !chosenAnew && before > 0 && before <= RETURN_WINDOW_MS) return true
        counted = null
        return false
    }

    /**
     * The listening history was cleared: the session in progress began before that, and is not written back into the
     * emptied log when its track ends. Recording goes on with the next play, as after the switch is turned on.
     */
    fun forget(now: NowPlaying) {
        counted = null
        if (!recording) return
        tracker = HistorySessionTracker()
        ignorePlayInProgress(now)
    }

    /**
     * Keeps the play of [now]'s track that is under way out of the log. Only that play: the track resting at its
     * start, never played (put in the player at launch), has none, and picking the track again or its next round
     * under repeat is a new one. Ignoring the track itself until another one played left every such listen out.
     */
    /**
     * Whether [start] is a new play of the track being kept out: a start of that very track, numbered otherwise than
     * the play that was under way. The start of the NEXT track can be announced while the player's view still shows
     * the old one further on; taken for a new play, that let the rest of the forgotten one into the log. With no
     * start known when the play was set aside there is nothing to tell a new one by, and the track waits for the next.
     */
    private fun startsIgnoredTrackAnew(start: PlaybackStart?): Boolean {
        val ignored = ignoredStart ?: return false
        return start != null && start.trackId == ignoredTrackAfterEnabling && start.sequence != ignored
    }

    private fun ignorePlayInProgress(now: NowPlaying) {
        val nothingHeard = !now.isPlaying && now.positionMs <= 0L
        ignoredTrackAfterEnabling = now.track?.id?.takeUnless { nothingHeard }
        ignoredStart = now.playbackStart?.sequence
    }
}

/** The log's own words for how a play began: history does not depend on playback. */
private fun PlaybackStart.toListenStartSignal() = ListenStartSignal(
    sequence = sequence,
    trackId = trackId,
    start = when (cause) {
        StartCause.USER_PICK -> ListenStart.USER_PICK
        StartCause.AUTO_ADVANCE -> ListenStart.AUTO_ADVANCE
        StartCause.SKIP_NEXT -> ListenStart.SKIP_NEXT
        StartCause.SKIP_PREVIOUS -> ListenStart.SKIP_PREVIOUS
        StartCause.REPEAT -> ListenStart.REPEAT
        StartCause.QUEUED -> ListenStart.QUEUED
        null -> null
    },
)

/** How long playback must stay paused before the pause may close the listen. */
private const val PAUSE_SETTLE_MS = 1_000L

/**
 * How far before the end of a listen written at launch its track may be reopened and still be going on with it: two of
 * the ten-second steps the saved position moves in (the last one may not have reached storage) and some slack.
 */
private const val RETURN_WINDOW_MS = 30_000L

/** How many of the newest listens are looked at for the one a checkpoint describes: it would be the last or nearly. */
private const val CHECKPOINT_LOOK_BACK = 16

/** The recorder's single-collector input alphabet: a playback snapshot or a flush request. */
private sealed interface HistoryCommand {
    data class Snapshot(val now: NowPlaying, val enabled: Boolean, val parentId: String?, val atMs: Long) : HistoryCommand
    data class Flush(val nowMs: Long) : HistoryCommand
    data class Forget(val now: NowPlaying) : HistoryCommand
}
