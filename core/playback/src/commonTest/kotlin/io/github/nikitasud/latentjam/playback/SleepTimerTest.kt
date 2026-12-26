/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlin.test.Test
import kotlin.test.assertEquals

@OptIn(ExperimentalCoroutinesApi::class)
class SleepTimerTest {

    @Test
    fun `countdown pauses once and turns itself off`() = runTest {
        val playback = FakePlayback()
        val timer = SleepTimerController(playback, backgroundScope) { testScheduler.currentTime }

        timer.startCountdown(1)
        runCurrent()
        assertEquals(SleepTimerState.Countdown(1), timer.state.value)

        advanceTimeBy(60_000)
        runCurrent()
        assertEquals(1, playback.pauseCalls)
        assertEquals(SleepTimerState.Off, timer.state.value)
    }

    @Test
    fun `a countdown that ran out while the device slept lets the next Play go on`() = runTest {
        for (byItself in listOf(false, true)) {
            val playing = NowPlaying(track = TrackDescriptor(TrackId("one")), isPlaying = true)
            val playback = FakePlayback(playing)
            var slept = 0L
            val timer = SleepTimerController(playback, backgroundScope) { testScheduler.currentTime + slept }
            timer.startCountdown(15)
            advanceTimeBy(5_000)
            // Paused by hand, or silenced by a call, which looks the same; then the clock goes on and the timer's wait does not.
            playback.mutableState.value = playing.copy(isPlaying = false, showPauseButton = false)
            advanceTimeBy(1_000)
            slept = 8 * 3_600_000L
            // The listener presses Play, whatever stopped the music, or it comes back after the call.
            playback.mutableState.value = playing.copy(cameBackByItself = byItself)
            advanceTimeBy(20_000)
            runCurrent()
            assertEquals(if (byItself) 1 else 0, playback.pauseCalls)
            assertEquals(SleepTimerState.Off, timer.state.value)
        }
    }

    @Test
    fun `a Play first taken for the return after a call goes on as well`() = runTest {
        val playing = NowPlaying(track = TrackDescriptor(TrackId("one")), isPlaying = true)
        val playback = FakePlayback(playing)
        var slept = 0L
        val timer = SleepTimerController(playback, backgroundScope) { testScheduler.currentTime + slept }
        timer.startCountdown(15)
        advanceTimeBy(5_000)
        playback.mutableState.value = playing.copy(isPlaying = false, showPauseButton = false)
        advanceTimeBy(1_000)
        slept = 8 * 3_600_000L
        // One press of an AirPod: the system gives the sound back, and the press itself follows.
        playback.mutableState.value = playing.copy(cameBackByItself = true)
        advanceTimeBy(100)
        playback.mutableState.value = playing
        advanceTimeBy(20_000)
        assertEquals(0, playback.pauseCalls)
        assertEquals(SleepTimerState.Off, timer.state.value)
    }

    @Test
    fun `a pause and a Play before the time is over leave the countdown going`() = runTest {
        val playing = NowPlaying(track = TrackDescriptor(TrackId("one")), isPlaying = true)
        val playback = FakePlayback(playing)
        val timer = SleepTimerController(playback, backgroundScope) { testScheduler.currentTime }
        timer.startCountdown(1)
        advanceTimeBy(20_000)
        playback.mutableState.value = playing.copy(isPlaying = false, showPauseButton = false)
        advanceTimeBy(20_000)
        playback.mutableState.value = playing
        advanceTimeBy(19_000)
        assertEquals(0, playback.pauseCalls)
        advanceTimeBy(1_001)
        assertEquals(1, playback.pauseCalls)
        assertEquals(SleepTimerState.Off, timer.state.value)
    }

    @Test
    fun `replacing countdown prevents old timer firing`() = runTest {
        val playback = FakePlayback()
        val timer = SleepTimerController(playback, backgroundScope) { testScheduler.currentTime }

        timer.startCountdown(1)
        timer.startCountdown(2)
        advanceTimeBy(60_000)
        runCurrent()
        assertEquals(0, playback.pauseCalls)
        assertEquals(SleepTimerState.Countdown(1), timer.state.value)

        advanceTimeBy(60_000)
        runCurrent()
        assertEquals(1, playback.pauseCalls)
    }

    @Test
    fun `a countdown cancelled while it works out the minutes left stays off`() = runTest {
        // The timer runs on other threads than the listener's tap: the tap can land between any two of its steps.
        lateinit var timer: SleepTimerController
        var asked = 0
        timer = SleepTimerController(FakePlayback(), backgroundScope) {
            if (++asked == 3) timer.cancel()
            testScheduler.currentTime
        }

        timer.startCountdown(30)
        runCurrent()
        assertEquals(SleepTimerState.Countdown(30), timer.state.value)
        advanceTimeBy(20_000)
        runCurrent()
        assertEquals(SleepTimerState.Off, timer.state.value)
    }

    @Test
    fun `the state is told once per change to whoever watches it`() = runTest {
        val timer = SleepTimerController(FakePlayback(), backgroundScope) { testScheduler.currentTime }
        val seen = ArrayList<SleepTimerState>()
        backgroundScope.launch { timer.state.collect { seen += it } }
        runCurrent()

        timer.startCountdown(2)
        runCurrent()
        advanceTimeBy(119_000)
        timer.cancel()
        timer.cancel()
        runCurrent()
        assertEquals(
            listOf(SleepTimerState.Off, SleepTimerState.Countdown(2), SleepTimerState.Countdown(1), SleepTimerState.Off),
            seen,
        )
    }

    @Test
    fun `end of track follows the exact queue entry and stops after a skip`() = runTest {
        val first = TrackDescriptor(TrackId("one"))
        val second = TrackDescriptor(TrackId("two"))
        val playback = FakePlayback(
            initial = NowPlaying(
                track = first,
                isPlaying = true,
                queue = listOf(first, second),
                queueIndex = 0,
            ),
        )
        val timer = SleepTimerController(playback, backgroundScope) { testScheduler.currentTime }

        timer.startAtEndOfTrack()
        runCurrent()
        assertEquals(SleepTimerState.EndOfTrack, timer.state.value)

        playback.mutableState.value = playback.mutableState.value.copy(track = second, queueIndex = 1)
        runCurrent()
        assertEquals(1, playback.pauseCalls)
        assertEquals(SleepTimerState.Off, timer.state.value)
    }

    @Test
    fun `a pause well past a stated length that is too short is no end of the track`() = runTest {
        // An MP3 that states 99 s and plays 240: paused by hand at 150 the timer must still be waiting.
        val track = TrackDescriptor(TrackId("long"))
        val playback = FakePlayback(
            initial = NowPlaying(
                track = track,
                isPlaying = true,
                positionMs = 60_000,
                durationMs = 99_000,
                queue = listOf(track),
                queueIndex = 0,
            ),
        )
        val timer = SleepTimerController(playback, backgroundScope) { testScheduler.currentTime }

        timer.startAtEndOfTrack()
        runCurrent()
        playback.mutableState.value = playback.mutableState.value.copy(isPlaying = false, positionMs = 150_000)
        runCurrent()
        assertEquals(SleepTimerState.EndOfTrack, timer.state.value)

        // The player's own word that it stopped at the real end still counts.
        playback.mutableState.value = playback.mutableState.value.copy(positionMs = 240_000, pausedAtItemEnd = true)
        runCurrent()
        assertEquals(SleepTimerState.Off, timer.state.value)
    }

    @Test
    fun `end of track stops repeat one when the playhead wraps`() = runTest {
        val track = TrackDescriptor(TrackId("loop"))
        val playback = FakePlayback(
            initial = NowPlaying(
                track = track,
                isPlaying = true,
                repeatMode = RepeatMode.ONE,
                positionMs = 118_900,
                durationMs = 120_000,
                queue = listOf(track),
                queueIndex = 0,
            ),
        )
        val timer = SleepTimerController(playback, backgroundScope) { testScheduler.currentTime }

        timer.startAtEndOfTrack()
        runCurrent()
        playback.mutableState.value = playback.mutableState.value.copy(positionMs = 50)
        runCurrent()

        assertEquals(1, playback.pauseCalls)
        assertEquals(SleepTimerState.Off, timer.state.value)
    }

    @Test
    fun `end of track survives a queue edit that only shifts the current row`() = runTest {
        val first = TrackDescriptor(TrackId("one"))
        val second = TrackDescriptor(TrackId("two"))
        val third = TrackDescriptor(TrackId("three"))
        val playback = FakePlayback(
            initial = NowPlaying(
                track = third,
                isPlaying = true,
                queue = listOf(first, second, third),
                queueIndex = 2,
            ),
        )
        val timer = SleepTimerController(playback, backgroundScope) { testScheduler.currentTime }

        timer.startAtEndOfTrack()
        runCurrent()
        // The row above the playhead is removed: the same entry keeps playing at a new index.
        playback.mutableState.value = playback.mutableState.value.copy(
            queue = listOf(first, third),
            queueIndex = 1,
        )
        runCurrent()

        assertEquals(0, playback.pauseCalls)
        assertEquals(SleepTimerState.EndOfTrack, timer.state.value)

        // A shuffle reorder around the playhead is not a skip either.
        playback.mutableState.value = playback.mutableState.value.copy(
            queue = listOf(third, first),
            queueIndex = 0,
        )
        runCurrent()
        assertEquals(0, playback.pauseCalls)
        assertEquals(SleepTimerState.EndOfTrack, timer.state.value)

        // The track really playing out still ends the timer.
        playback.mutableState.value = playback.mutableState.value.copy(
            isPlaying = false,
            positionMs = 120_000,
            durationMs = 120_000,
        )
        runCurrent()
        assertEquals(1, playback.pauseCalls)
        assertEquals(SleepTimerState.Off, timer.state.value)
    }

    @Test
    fun `end of track still stops on a skip to another row of the same track`() = runTest {
        val track = TrackDescriptor(TrackId("dup"))
        val other = TrackDescriptor(TrackId("other"))
        val playback = FakePlayback(
            initial = NowPlaying(
                track = track,
                isPlaying = true,
                queue = listOf(track, other, track),
                queueIndex = 2,
            ),
        )
        val timer = SleepTimerController(playback, backgroundScope) { testScheduler.currentTime }

        timer.startAtEndOfTrack()
        runCurrent()
        // With the id in the queue twice, which of its rows plays is the only identity left, so a
        // jump to the other row of the same track counts as leaving the entry.
        playback.mutableState.value = playback.mutableState.value.copy(queueIndex = 0)
        runCurrent()

        assertEquals(1, playback.pauseCalls)
        assertEquals(SleepTimerState.Off, timer.state.value)
    }

    @Test
    fun `end of track stops when playback moves on to a copy queued after the timer was set`() =
        runTest {
            val track = TrackDescriptor(TrackId("again"))
            val other = TrackDescriptor(TrackId("other"))
            val playback = FakePlayback(
                initial = NowPlaying(
                    track = track,
                    isPlaying = true,
                    queue = listOf(track, other),
                    queueIndex = 0,
                ),
            )
            val timer = SleepTimerController(playback, backgroundScope) { testScheduler.currentTime }

            timer.startAtEndOfTrack()
            runCurrent()
            // Play next on the playing track: the same id now sits right behind it.
            playback.mutableState.value = playback.mutableState.value.copy(
                queue = listOf(track, track, other),
            )
            runCurrent()
            assertEquals(0, playback.pauseCalls)
            assertEquals(SleepTimerState.EndOfTrack, timer.state.value)

            // The row plays out and the queue advances to the copy.
            playback.mutableState.value = playback.mutableState.value.copy(queueIndex = 1)
            runCurrent()
            assertEquals(1, playback.pauseCalls)
            assertEquals(SleepTimerState.Off, timer.state.value)
        }

    @Test
    fun `end of track survives an edit above the row once the track is queued twice`() = runTest {
        val first = TrackDescriptor(TrackId("one"))
        val track = TrackDescriptor(TrackId("again"))
        val other = TrackDescriptor(TrackId("other"))
        val playback = FakePlayback(
            initial = NowPlaying(
                track = track,
                isPlaying = true,
                queue = listOf(first, track, other),
                queueIndex = 1,
            ),
        )
        val timer = SleepTimerController(playback, backgroundScope) { testScheduler.currentTime }

        timer.startAtEndOfTrack()
        runCurrent()
        // Play next on the playing track, then the row above it is removed: the playhead's index
        // moves, but it is still the first of the track's two rows.
        playback.mutableState.value = playback.mutableState.value.copy(
            queue = listOf(first, track, track, other),
        )
        runCurrent()
        playback.mutableState.value = playback.mutableState.value.copy(
            queue = listOf(track, track, other),
            queueIndex = 0,
        )
        runCurrent()
        assertEquals(0, playback.pauseCalls)
        assertEquals(SleepTimerState.EndOfTrack, timer.state.value)

        // The row plays out and the queue advances to the copy.
        playback.mutableState.value = playback.mutableState.value.copy(queueIndex = 1)
        runCurrent()
        assertEquals(1, playback.pauseCalls)
        assertEquals(SleepTimerState.Off, timer.state.value)
    }

    @Test
    fun `end of track compares a later copy against where the row is now`() = runTest {
        val first = TrackDescriptor(TrackId("one"))
        val track = TrackDescriptor(TrackId("again"))
        val playback = FakePlayback(
            initial = NowPlaying(
                track = track,
                isPlaying = true,
                queue = listOf(first, track),
                queueIndex = 1,
            ),
        )
        val timer = SleepTimerController(playback, backgroundScope) { testScheduler.currentTime }

        timer.startAtEndOfTrack()
        runCurrent()
        // The row above is removed, then the playing track is queued again behind itself.
        playback.mutableState.value = playback.mutableState.value.copy(
            queue = listOf(track),
            queueIndex = 0,
        )
        runCurrent()
        playback.mutableState.value = playback.mutableState.value.copy(
            queue = listOf(track, track),
        )
        runCurrent()
        assertEquals(0, playback.pauseCalls)
        assertEquals(SleepTimerState.EndOfTrack, timer.state.value)

        playback.mutableState.value = playback.mutableState.value.copy(queueIndex = 1)
        runCurrent()
        assertEquals(1, playback.pauseCalls)
        assertEquals(SleepTimerState.Off, timer.state.value)
    }
    @Test
    fun `end of track holds back the next track until it fires or is cancelled`() = runTest {
        val first = TrackDescriptor(TrackId("one"))
        val second = TrackDescriptor(TrackId("two"))
        val playback = FakePlayback(
            initial = NowPlaying(track = first, isPlaying = true, queue = listOf(first, second), queueIndex = 0),
        )
        val timer = SleepTimerController(playback, backgroundScope) { testScheduler.currentTime }

        timer.startAtEndOfTrack()
        runCurrent()
        assertEquals(listOf(true), playback.finishing)
        playback.mutableState.value = playback.mutableState.value.copy(track = second, queueIndex = 1)
        runCurrent()
        assertEquals(1, playback.pauseCalls)
        assertEquals(listOf(true, false), playback.finishing)

        playback.mutableState.value = playback.mutableState.value.copy(isPlaying = true)
        timer.startAtEndOfTrack()
        runCurrent()
        timer.cancel()
        runCurrent()
        assertEquals(listOf(true, false, true, false), playback.finishing)
        assertEquals(1, playback.pauseCalls)
    }
    @Test
    fun `rearming end of track keeps the hold whichever timer step lands first`() = runTest {
        val first = TrackDescriptor(TrackId("one"))
        val playback = FakePlayback(initial = NowPlaying(track = first, isPlaying = true, queue = listOf(first), queueIndex = 0))
        val timer = SleepTimerController(playback, backgroundScope) { testScheduler.currentTime }

        timer.startAtEndOfTrack()
        runCurrent()
        timer.startAtEndOfTrack()
        runCurrent()
        assertEquals(true, playback.finishing.last(), "the newer timer holds: ${playback.finishing}")
        // Replaced before it ever ran: the older timer leaves no trace.
        timer.startAtEndOfTrack()
        timer.startAtEndOfTrack()
        runCurrent()
        assertEquals(true, playback.finishing.last(), "still held: ${playback.finishing}")

        timer.cancel()
        runCurrent()
        assertEquals(false, playback.finishing.last())
        timer.startCountdown(5)
        runCurrent()
        assertEquals(false, playback.finishing.last(), "a countdown holds nothing")
    }
    @Test
    fun `end of track ends where the player stopped itself when the length is unknown`() = runTest {
        val first = TrackDescriptor(TrackId("one"))
        val second = TrackDescriptor(TrackId("two"))
        val playback = FakePlayback(
            initial = NowPlaying(
                track = first,
                isPlaying = true,
                positionMs = 10_000,
                durationMs = 0,
                queue = listOf(first, second),
                queueIndex = 0,
            ),
        )
        val timer = SleepTimerController(playback, backgroundScope) { testScheduler.currentTime }

        timer.startAtEndOfTrack()
        runCurrent()
        assertEquals(listOf(true), playback.finishing)

        // Held to its last track, the player paused itself at the end of the row. Nobody knows the file's length.
        playback.mutableState.value = playback.mutableState.value.copy(
            isPlaying = false,
            positionMs = 187_000,
            pausedAtItemEnd = true,
        )
        runCurrent()
        assertEquals(SleepTimerState.Off, timer.state.value)
        assertEquals(listOf(true, false), playback.finishing)
        assertEquals(1, playback.pauseCalls)

        // The next Play goes on to the next track, and nothing pauses it again.
        playback.mutableState.value = playback.mutableState.value.copy(
            track = second,
            queueIndex = 1,
            isPlaying = true,
            positionMs = 0,
            pausedAtItemEnd = false,
        )
        runCurrent()
        assertEquals(1, playback.pauseCalls)
    }

    @Test
    fun `end of track set on a row that already played out waits for the row that plays next`() = runTest {
        val first = TrackDescriptor(TrackId("one"))
        val second = TrackDescriptor(TrackId("two"))
        // Where last night's timer left the player: stopped at the end of the row, which stays current.
        val playback = FakePlayback(
            initial = NowPlaying(
                track = first,
                isPlaying = false,
                positionMs = 187_000,
                durationMs = 187_000,
                pausedAtItemEnd = true,
                queue = listOf(first, second),
                queueIndex = 0,
            ),
        )
        val timer = SleepTimerController(playback, backgroundScope) { testScheduler.currentTime }

        timer.startAtEndOfTrack()
        runCurrent()
        assertEquals(SleepTimerState.EndOfTrack, timer.state.value)
        // The finished row is not held to: Play has to be able to leave it.
        assertEquals(emptyList(), playback.finishing)

        // Play: the player reports playing before it has left the finished row, then the next track begins.
        playback.mutableState.value = playback.mutableState.value.copy(isPlaying = true, pausedAtItemEnd = false)
        runCurrent()
        playback.mutableState.value = playback.mutableState.value.copy(
            track = second,
            queueIndex = 1,
            positionMs = 0,
            durationMs = 200_000,
        )
        runCurrent()
        // That track is the one to finish, not a reason to stop.
        assertEquals(0, playback.pauseCalls)
        assertEquals(SleepTimerState.EndOfTrack, timer.state.value)
        assertEquals(listOf(true), playback.finishing)

        playback.mutableState.value = playback.mutableState.value.copy(
            isPlaying = false,
            positionMs = 200_000,
            pausedAtItemEnd = true,
        )
        runCurrent()
        assertEquals(1, playback.pauseCalls)
        assertEquals(SleepTimerState.Off, timer.state.value)
        assertEquals(listOf(true, false), playback.finishing)
    }

    @Test
    fun `end of track set on a played out row of unknown length waits for the next row too`() = runTest {
        val first = TrackDescriptor(TrackId("one"))
        val second = TrackDescriptor(TrackId("two"))
        // Nobody knows this file's length: only the player's own word says it rests at the end.
        val playback = FakePlayback(
            initial = NowPlaying(
                track = first,
                isPlaying = false,
                positionMs = 187_000,
                durationMs = 0,
                pausedAtItemEnd = true,
                queue = listOf(first, second),
                queueIndex = 0,
            ),
        )
        val timer = SleepTimerController(playback, backgroundScope) { testScheduler.currentTime }

        timer.startAtEndOfTrack()
        runCurrent()
        // Play withdraws that word before the row has changed: the finished row is still not the one to finish.
        playback.mutableState.value = playback.mutableState.value.copy(isPlaying = true, pausedAtItemEnd = false)
        runCurrent()
        assertEquals(emptyList(), playback.finishing)
        playback.mutableState.value = playback.mutableState.value.copy(track = second, queueIndex = 1, positionMs = 0)
        runCurrent()
        assertEquals(0, playback.pauseCalls)
        assertEquals(SleepTimerState.EndOfTrack, timer.state.value)
        assertEquals(listOf(true), playback.finishing)
    }

    @Test
    fun `end of track set on a row resting a second short of its stated length waits for the next row`() = runTest {
        val first = TrackDescriptor(TrackId("one"))
        val second = TrackDescriptor(TrackId("two"))
        // After a restart only the position says where the player rests, and this file's audio ended a second
        // before its stated length.
        val playback = FakePlayback(
            initial = NowPlaying(
                track = first, isPlaying = false, positionMs = 186_000, durationMs = 187_000,
                queue = listOf(first, second), queueIndex = 0,
            ),
        )
        val timer = SleepTimerController(playback, backgroundScope) { testScheduler.currentTime }

        timer.startAtEndOfTrack()
        runCurrent()
        assertEquals(emptyList(), playback.finishing)
        playback.mutableState.value = playback.mutableState.value.copy(track = second, queueIndex = 1, isPlaying = true, positionMs = 0)
        runCurrent()
        assertEquals(0, playback.pauseCalls)
        assertEquals(SleepTimerState.EndOfTrack, timer.state.value)
        assertEquals(listOf(true), playback.finishing)
    }

    @Test
    fun `end of track set on a played out row restored after a restart follows a replay of it`() = runTest {
        val only = TrackDescriptor(TrackId("one"))
        // After a restart nothing says the player stopped itself; the saved position is the track's length.
        val playback = FakePlayback(
            initial = NowPlaying(track = only, isPlaying = false, positionMs = 187_000, durationMs = 187_000, queue = listOf(only), queueIndex = 0),
        )
        val timer = SleepTimerController(playback, backgroundScope) { testScheduler.currentTime }

        timer.startAtEndOfTrack()
        runCurrent()
        // The last row of the queue: Play starts it again from the top.
        playback.mutableState.value = playback.mutableState.value.copy(isPlaying = true, positionMs = 0)
        runCurrent()
        assertEquals(0, playback.pauseCalls)
        assertEquals(SleepTimerState.EndOfTrack, timer.state.value)

        playback.mutableState.value = playback.mutableState.value.copy(isPlaying = false, positionMs = 187_000, pausedAtItemEnd = true)
        runCurrent()
        assertEquals(1, playback.pauseCalls)
        assertEquals(SleepTimerState.Off, timer.state.value)
    }

    @Test
    fun `a pause by hand in a track of unknown length keeps the end of track timer waiting`() = runTest {
        val first = TrackDescriptor(TrackId("one"))
        val playback = FakePlayback(
            initial = NowPlaying(track = first, isPlaying = true, positionMs = 10_000, durationMs = 0, queue = listOf(first), queueIndex = 0),
        )
        val timer = SleepTimerController(playback, backgroundScope) { testScheduler.currentTime }

        timer.startAtEndOfTrack()
        runCurrent()
        playback.mutableState.value = playback.mutableState.value.copy(isPlaying = false, positionMs = 60_000)
        runCurrent()

        assertEquals(SleepTimerState.EndOfTrack, timer.state.value)
        assertEquals(0, playback.pauseCalls)
    }
}

private class FakePlayback(initial: NowPlaying = NowPlaying()) : PlaybackController {
    val mutableState = MutableStateFlow(initial)
    override val state: StateFlow<NowPlaying> = mutableState
    var pauseCalls = 0
    val finishing = mutableListOf<Boolean>()

    override suspend fun setFinishingCurrentTrack(finishing: Boolean) {
        this.finishing += finishing
    }

    override suspend fun pause() {
        pauseCalls++
        mutableState.value = mutableState.value.copy(isPlaying = false)
    }

    override suspend fun setSmartLibrary(tracks: List<TrackDescriptor>) = Unit
    override suspend fun setSmartQueueLength(length: Int) = Unit
    override suspend fun invalidateSmartFuture() = Unit
    override suspend fun play(
        tracks: List<TrackDescriptor>,
        startIndex: Int,
        smartPlanPositions: Map<TrackId, Int>,
    ) = Unit
    override suspend fun togglePlayPause() = Unit
    override suspend fun next() = Unit
    override suspend fun previous() = Unit
    override suspend fun seekTo(positionMs: Long) = Unit
    override suspend fun playAt(queueIndex: Int) = Unit
    override suspend fun cycleShuffleMode(): ShuffleMode = ShuffleMode.OFF
    override suspend fun setShuffleMode(mode: ShuffleMode) = Unit
    override suspend fun retainQueue(trackIds: Set<TrackId>) = Unit
    override suspend fun refreshTracks(tracks: List<TrackDescriptor>) = Unit
    override suspend fun restoreQueue(
        tracks: List<TrackDescriptor>,
        startIndex: Int,
        positionMs: Long,
        sourceTracks: List<TrackDescriptor>?,
        smartContinuationIds: Set<TrackId>,
        smartPlanPositions: Map<TrackId, Int>,
    ) = Unit
    override suspend fun cycleRepeatMode(): RepeatMode = RepeatMode.OFF
    override suspend fun playNext(track: TrackDescriptor) = Unit
    override suspend fun addToQueue(track: TrackDescriptor) = Unit
    override suspend fun moveQueueItem(from: Int, to: Int) = Unit
    override suspend fun removeQueueItem(index: Int) = Unit
}
