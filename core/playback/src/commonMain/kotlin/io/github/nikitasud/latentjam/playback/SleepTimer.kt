/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import io.github.nikitasud.latentjam.smart.TrackId
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalForInheritanceCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.flow.FlowCollector
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.flow.updateAndGet
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull

/** User-visible sleep-timer state. The countdown value is intentionally minute-granular. */
public sealed interface SleepTimerState {
    public data object Off : SleepTimerState
    public data class Countdown(public val remainingMinutes: Int) : SleepTimerState
    public data object EndOfTrack : SleepTimerState
}

/**
 * App-lifetime, local sleep timer.
 *
 * It owns no platform player and calls [PlaybackController.pause], so expiry can never accidentally
 * start an already-paused queue. Replacing or cancelling a timer is immediate and idempotent.
 */
public class SleepTimerController(
    private val playback: PlaybackController,
    private val scope: CoroutineScope,
    /**
     * Milliseconds on a clock that counts real time since any fixed moment: it goes on while the device sleeps (a
     * timer set and then paused runs out all the same) and does not move when the time of day is set, which would
     * end the countdown at once or let the music play on.
     */
    private val elapsedMillis: () -> Long,
) {
    /**
     * What is shown and the timer that shows it, exchanged as one: timers run on the app scope's threads, and one
     * that was just cancelled or replaced may be between two of its steps. What it shows then must not land over
     * what the listener chose. Compared by identity, as [MutableStateFlow.compareAndSet] needs here.
     */
    private class Shown(val timer: Long, val state: SleepTimerState)

    private val shown = MutableStateFlow(Shown(timer = 0L, SleepTimerState.Off))
    public val state: StateFlow<SleepTimerState> = StateOf(shown) { it.state }

    private var job: Job? = null

    /** End-of-track timers in the order they were set; set from the caller's thread. */
    private var holdGenerations = 0L

    /** Which timer holds playback to its last track, and the newest that ever did; under [holdLock]. */
    private val holdLock = Mutex()
    private var heldBy = NO_HOLD
    private var newestHold = NO_HOLD

    /**
     * Stops playback after [minutes] of real time, by [elapsedMillis], paused or not. Non-positive values cancel the
     * timer.
     *
     * The wait between two looks at the clock stands still while the device sleeps, which it does once the music is
     * paused. The first the timer hears of its time being over may then be the listener pressing Play the next
     * morning: that ends it, and the music goes on. Music that comes back by itself after a call is still stopped.
     */
    public fun startCountdown(minutes: Int) {
        if (minutes <= 0) {
            cancel()
            return
        }
        replace { timer ->
            val deadline = elapsedMillis() + minutes.toLong() * MILLIS_PER_MINUTE
            // Nobody has pressed Play since the music last stopped.
            var unasked = false
            while (true) {
                val remainingMs = deadline - elapsedMillis()
                if (remainingMs <= 0L) break
                show(
                    timer,
                    SleepTimerState.Countdown(
                        remainingMinutes = ((remainingMs + MILLIS_PER_MINUTE - 1L) /
                            MILLIS_PER_MINUTE).toInt(),
                    ),
                )
                val startedAgain = withTimeoutOrNull(minOf(remainingMs, COUNTDOWN_REFRESH_MS)) {
                    playback.state.first { now ->
                        val rests = !now.isPlaying && !now.showPauseButton
                        val asked = unasked && !rests && !now.cameBackByItself
                        unasked = rests || now.cameBackByItself
                        asked
                    }
                } != null
                if (startedAgain && elapsedMillis() >= deadline) {
                    show(timer, SleepTimerState.Off)
                    return@replace
                }
            }
            playback.pause()
            show(timer, SleepTimerState.Off)
        }
    }

    /**
     * Stops when the currently selected queue entry finishes or is skipped.
     *
     * The timer follows the queue *row*, not its position: editing the queue elsewhere (removing
     * or moving a row above the playhead) or changing the shuffle order leaves the listener on the
     * same entry and must not stop playback. Only when the queue holds the same track twice does
     * the id stop being the row's identity, and then which of the track's rows is playing — how many
     * of them come before the playhead — is the only one the snapshot exposes. Edits to other rows
     * leave that count alone, wherever they move the playhead's index. Ambiguity is read from every
     * state rather than once: Play next on the playing track queues it again after the timer was
     * set, and the playhead moving on to that copy is still the end of this row.
     *
     * Neither is moving the playhead inside the row an end of it: a manual seek back, Previous
     * restarting the track, or tapping the row again all land at the start of a row that never
     * finished, and only a repeat-one wrap means the track was played out — see the wrap check.
     *
     * While armed, playback is told the track is the last ([PlaybackController.setFinishingCurrentTrack]):
     * a smooth transition would otherwise start the next track under this one's end, and the pause
     * would land seconds into it.
     */
    public fun startAtEndOfTrack() {
        val armedOn = playback.state.value
        if (armedOn.track == null) return
        val generation = ++holdGenerations
        replace { timer ->
            show(timer, SleepTimerState.EndOfTrack)
            try {
                // Set while the player rests at the end of a row it already played out (where this timer left it
                // the night before, on Android): that row has no end left to wait for. Held to it, Play could not
                // leave it, and the move to the next track would read as the listener skipping away, so the first
                // Play stopped at once and switched the timer off. The track to finish is the one that plays
                // next: the timer waits, holding nothing, until the playhead has left that row or gone back in it.
                // Not until the player stops saying it rests at the end: Play withdraws that word while the
                // finished row is still current, and for a file of unknown length nothing else says where it is.
                val restsAtEnd = !armedOn.isPlaying && armedOn.hasPlayedOut()
                val initial = if (restsAtEnd) playback.state.first { it.hasLeft(armedOn) } else armedOn
                val trackId = initial.track?.id
                if (trackId != null) {
                    hold(generation)
                    awaitEndOfTrack(initial, trackId)
                    playback.pause()
                }
                show(timer, SleepTimerState.Off)
            } finally {
                withContext(NonCancellable) { release(generation) }
            }
        }
    }

    /**
     * The row has nothing left to play: the player says it stopped at its end, or the position is within reach of
     * the known length. That reach is [isAtEndOfRow]'s: after a restart only the position is left to tell, and a
     * file whose audio ends a second short of its stated length rests there. A track paused by hand in its last
     * second and a half is taken for played out too; the timer then lets the next track finish, which is the lesser
     * harm beside a Play that is swallowed.
     */
    private fun NowPlaying.hasPlayedOut(): Boolean = isAtEndOfRow()

    /** Another row is current than the one [rest] rests at the end of, or that row is being played again. */
    private fun NowPlaying.hasLeft(rest: NowPlaying): Boolean =
        track?.id != rest.track?.id || positionMs + END_TOLERANCE_MS < rest.positionMs

    /**
     * The position within reach of the known length, or the player's own word that it stopped at the end of the
     * row: see [awaitEndOfTrack]. Well past that length the file outlasts what it states, and the position tells
     * nothing: a pause by hand there is no end of the row.
     */
    private fun NowPlaying.isAtEndOfRow(): Boolean =
        pausedAtItemEnd || (durationMs > 0L && positionMs >= (durationMs - END_TOLERANCE_MS).coerceAtLeast(0L) &&
            positionMs <= durationMs + STATED_LENGTH_SLACK_MS)

    /**
     * Holds playback to its last track for the end-of-track timer [generation]. Timers run on the
     * app scope's threads, so a replaced timer's steps can land after its successor's: a hold only
     * ever moves forward to a newer timer, and only the timer holding it lets it go.
     */
    private suspend fun hold(generation: Long) = holdLock.withLock {
        if (generation <= newestHold) return@withLock
        newestHold = generation
        heldBy = generation
        playback.setFinishingCurrentTrack(true)
    }

    private suspend fun release(generation: Long) = holdLock.withLock {
        if (heldBy != generation) return@withLock
        heldBy = NO_HOLD
        playback.setFinishingCurrentTrack(false)
    }

    private suspend fun awaitEndOfTrack(initial: NowPlaying, trackId: TrackId) {
        var rowOrdinal = initial.rowsOfTrackBeforePlayhead(trackId)
        var hasPlayed = initial.isPlaying
        var previousPositionMs = initial.positionMs
        var previousDurationMs = initial.durationMs
        var previousStart = initial.playbackStart
        playback.state.first { snapshot ->
            if (snapshot.isPlaying) hasPlayed = true
            // Only a duplicated id needs the row's place among the track's rows to tell them
            // apart. Everywhere else the id is the row's identity and its place is the first,
            // which is what a copy queued later is compared against.
            val ambiguousRow = snapshot.queue.count { it.id == trackId } > 1
            val ordinal = snapshot.rowsOfTrackBeforePlayhead(trackId)
            val movedAway = snapshot.track?.id != trackId ||
                (ambiguousRow && ordinal != rowOrdinal)
            if (!ambiguousRow) rowOrdinal = ordinal
            // The position within reach of the known length, or the player's own word that it stopped at the
            // end of the row: held to its last track it stops there by itself, also in a file whose length nobody
            // knows or whose stated length is longer than its audio. Waiting on, the timer would stay set and
            // pause the next track the moment the listener pressed Play.
            val naturallyEnded = hasPlayed && !snapshot.isPlaying && snapshot.isAtEndOfRow()
            // Repeat-one can jump directly from the end back to zero without ever publishing
            // a paused state or changing queue identity. Remember the previous ticker sample
            // so "end of track" still means one play, not an infinite loop. That jump is also
            // what a manual seek back or a Previous restart inside the last seconds looks
            // like, so the wrap counts only when it is a repeat of the row and not the same
            // instance being scrubbed — see [isRepeatOfRow].
            val wrappedToStart = snapshot.repeatMode == RepeatMode.ONE &&
                snapshot.positionMs <= END_TOLERANCE_MS &&
                previousDurationMs > 0L &&
                previousPositionMs >=
                (previousDurationMs - END_TOLERANCE_MS).coerceAtLeast(0L) &&
                snapshot.positionMs + END_TOLERANCE_MS < previousPositionMs
            val repeatedFromEnd = hasPlayed && wrappedToStart &&
                isRepeatOfRow(previousStart, snapshot.playbackStart)
            previousPositionMs = snapshot.positionMs
            previousDurationMs = snapshot.durationMs
            previousStart = snapshot.playbackStart
            movedAway || naturallyEnded || repeatedFromEnd
        }
    }

    public fun cancel() {
        job?.cancel()
        job = null
        shown.update { Shown(it.timer + 1, SleepTimerState.Off) }
    }

    /**
     * Whether [current] is the row playing out again rather than the same instance being moved.
     *
     * Repeat-one begins a new playback instance of the row and the controller books it as
     * [StartCause.REPEAT]; a seek back or a Previous restart only moves the playhead inside the
     * instance that is already playing and books nothing, and tapping the row again books
     * [StartCause.USER_PICK]. An instance that already repeated once keeps that cause, which is why
     * the [PlaybackStart.sequence] has to have grown as well. A state that publishes no start at all
     * (no ledger behind it) leaves the position wrap as the only signal there is.
     */
    private fun isRepeatOfRow(previous: PlaybackStart?, current: PlaybackStart?): Boolean = when {
        current == null -> true
        current.cause != StartCause.REPEAT -> false
        else -> current.sequence != previous?.sequence
    }

    /** How many rows of [trackId] come before the playhead: which of the track's rows is playing. */
    private fun NowPlaying.rowsOfTrackBeforePlayhead(trackId: TrackId): Int =
        queue.subList(0, queueIndex.coerceIn(0, queue.size)).count { it.id == trackId }

    private fun replace(block: suspend (timer: Long) -> Unit) {
        job?.cancel()
        // From here on the timer before shows nothing more; its last word stands until this one's first.
        val timer = shown.updateAndGet { Shown(it.timer + 1, it.state) }.timer
        job = scope.launch { block(timer) }
    }

    /** Shows [state] unless [timer] was cancelled or replaced. */
    private fun show(timer: Long, state: SleepTimerState) {
        shown.update { if (it.timer == timer) Shown(timer, state) else return }
    }

    private companion object {
        const val MILLIS_PER_MINUTE = 60_000L
        const val COUNTDOWN_REFRESH_MS = 15_000L
        const val END_TOLERANCE_MS = 1_500L
        const val NO_HOLD = 0L
    }
}

/** [source] as [read] sees it, without a scope of its own to run in. */
@OptIn(ExperimentalForInheritanceCoroutinesApi::class)
private class StateOf<S, T>(private val source: StateFlow<S>, private val read: (S) -> T) : StateFlow<T> {
    override val value: T get() = read(source.value)
    override val replayCache: List<T> get() = listOf(value)

    override suspend fun collect(collector: FlowCollector<T>): Nothing {
        var emitted = false
        var last: T? = null
        source.collect { from ->
            val next = read(from)
            if (!emitted || next != last) {
                emitted = true
                last = next
                collector.emit(next)
            }
        }
    }
}
