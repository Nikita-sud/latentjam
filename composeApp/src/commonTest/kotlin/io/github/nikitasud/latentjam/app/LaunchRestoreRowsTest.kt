/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.playback.NowPlaying
import io.github.nikitasud.latentjam.playback.PlaybackController
import io.github.nikitasud.latentjam.playback.RepeatMode
import io.github.nikitasud.latentjam.playback.ShuffleMode
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.consumeAsFlow
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.toList
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest

/** A track queued by hand while the launch restore is still on its way joins the saved queue, which is never lost. */
@OptIn(ExperimentalCoroutinesApi::class)
class LaunchRestoreRowsTest {
    private val stored = ResumePlayback("b", "OFF", 0, queueTrackIds = listOf("a", "b", "c"), queueIndex = 1)
    private val settings = MutableStateFlow<ResumePlayback?>(stored)
    private val written = mutableListOf<List<String>?>()
    private val playback = FakePlayback()
    private val claim = SavedQueueClaim()
    private val attempt = LaunchRestoreAttempt()

    /** The app's writer of the saved session. */
    private fun TestScope.startWriter() {
        backgroundScope.launch(UnconfinedTestDispatcher(testScheduler)) {
            playback.state.map { now ->
                now.track?.let { ResumePlayback(it.id.value, "OFF", 0, queueTrackIds = now.queue.map { row -> row.id.value }) }
            }.resumePlaybackWrites(claim = claim).collect {
                written += it?.queueTrackIds
                settings.value = it
            }
        }
    }

    private var fileWaiting = false

    private suspend fun restore() = restoreAtLaunch(
        playback, attempt, claim, savedSession = { settings.value }, fileWaiting = { fileWaiting },
    ) { saved ->
        playback.restoreQueue(saved.queueTrackIds.map { TrackDescriptor(TrackId(it)) }, saved.queueIndex, 0, null, emptySet(), emptyMap())
    }

    @Test
    fun aRowQueuedWhileThePlayerConnectsJoinsTheSavedQueue() = runTest {
        claim.open { playback.state.value }
        startWriter()
        playback.connected = CompletableDeferred()
        val restore = launch { restore() }
        runCurrent()
        playback.playNext(TrackDescriptor(TrackId("x")))
        runCurrent()
        assertEquals(stored, settings.value, "the row alone is not written over the saved queue")
        playback.connected!!.complete(Unit)
        restore.join()
        runCurrent()
        assertEquals(listOf("a", "b", "x", "c"), playback.state.value.queue.map { it.id.value })
        assertEquals(listOf<List<String>?>(listOf("a", "b", "x", "c")), written)
    }

    @Test
    fun aRowQueuedDuringARestoreCutShortJoinsTheNextOne() = runTest {
        claim.open { playback.state.value }
        startWriter()
        playback.prepared = CompletableDeferred()
        val first = launch { restore() }
        runCurrent()
        playback.playNext(TrackDescriptor(TrackId("x")))
        runCurrent()
        // The library is published again.
        first.cancelAndJoin()
        runCurrent()
        assertFalse(attempt.spent)
        assertEquals(stored, settings.value)
        playback.prepared = null
        restore()
        runCurrent()
        assertEquals(listOf<List<String>?>(listOf("a", "b", "x", "c")), written)
    }

    @Test
    fun aRowTakenOutAgainBeforeTheRestoreLeavesTheSavedQueueStored() = runTest {
        claim.open { playback.state.value }
        startWriter()
        playback.playNext(TrackDescriptor(TrackId("x")))
        runCurrent()
        playback.show(NowPlaying())
        runCurrent()
        assertEquals(emptyList(), written)
        restore()
        runCurrent()
        assertEquals(listOf<List<String>?>(listOf("a", "b", "c")), written)
    }

    @Test
    fun withNoSavedQueueTheRowIsTheSession() = runTest {
        settings.value = null
        claim.open { playback.state.value }
        startWriter()
        playback.playNext(TrackDescriptor(TrackId("x")))
        runCurrent()
        assertEquals(emptyList(), written)
        restore()
        runCurrent()
        assertEquals(listOf<List<String>?>(listOf("x")), written, "stored once no restore is coming, without another edit")
        // A second screen of the same process owes no restore: the row must not be added to itself.
        restore()
        runCurrent()
        assertEquals(listOf("x"), playback.state.value.queue.map { it.id.value })
    }

    @Test
    fun aRowTheListenerPlaysIsStoredAtOnce() = runTest {
        claim.open { playback.state.value }
        startWriter()
        playback.playNext(TrackDescriptor(TrackId("x")))
        playback.show(playback.state.value.copy(isPlaying = true, showPauseButton = true, awaitsSavedQueue = false))
        runCurrent()
        restore()
        runCurrent()
        assertEquals(listOf<List<String>?>(listOf("x")), written)
    }

    @Test
    fun aFileThatCouldNotBeOpenedLeavesTheRestoreToTakeTheRowIn() = runTest {
        claim.open { playback.state.value }
        startWriter()
        playback.playNext(TrackDescriptor(TrackId("x")))
        fileWaiting = true
        restore()
        // The restore stands aside, so that the file can take its place, and give it back.
        assertFalse(attempt.spent)
        attempt.spendOnExternalOpen()
        attempt.externalOpenFoundNothing()
        assertFalse(attempt.spent)
        runCurrent()
        assertEquals(stored, settings.value)
        fileWaiting = false
        restore()
        runCurrent()
        assertEquals(listOf<List<String>?>(listOf("a", "b", "x", "c")), written)
    }

    @Test
    fun onceAFilePlayedInItsPlaceRowsAreStoredAsEver() = runTest {
        claim.open { playback.state.value }
        startWriter()
        fileWaiting = true
        restore()
        val file = TrackDescriptor(TrackId("file"))
        playback.show(NowPlaying(track = file, queue = listOf(file), queueIndex = 0, isPlaying = true))
        runCurrent()
        playback.show(NowPlaying())
        runCurrent()
        playback.playNext(TrackDescriptor(TrackId("x")))
        runCurrent()
        assertEquals(listOf(listOf("file"), null, listOf("x")), written)
    }

    @Test
    fun aRestoreWithNothingToBringBackLeavesTheRowStored() = runTest {
        claim.open { playback.state.value }
        startWriter()
        playback.playNext(TrackDescriptor(TrackId("x")))
        runCurrent()
        restoreAtLaunch(playback, attempt, claim, { settings.value }, { false }) { }
        runCurrent()
        assertEquals(listOf<List<String>?>(listOf("x")), written)
    }

    @Test
    fun aSessionOvertakenOnItsWayIsFollowedByTheNewerOne() = runTest {
        claim.open { playback.state.value }
        // The writer has yet to run when both queues came, and then sees each as it was made.
        val x = TrackDescriptor(TrackId("x"))
        val sessions = Channel<ResumePlayback?>(Channel.UNLIMITED)
        playback.show(NowPlaying(track = x, queue = listOf(x, x, x), queueIndex = 0))
        sessions.send(ResumePlayback("x", "OFF", 0, queueTrackIds = listOf("x")))
        sessions.send(ResumePlayback("x", "OFF", 0, queueTrackIds = listOf("x", "x", "x")))
        // From then on nothing is compared: a session of any length is stored.
        sessions.send(ResumePlayback("x", "OFF", 0, queueTrackIds = listOf("x", "x")))
        sessions.close()
        assertEquals(listOf(3, 2), sessions.consumeAsFlow().resumePlaybackWrites(claim = claim).toList().map { it?.queueTrackIds?.size })
    }

    @Test
    fun withoutAScreenRowsAreStoredAtOnce() = runTest {
        startWriter()
        playback.playNext(TrackDescriptor(TrackId("x")))
        runCurrent()
        assertEquals(listOf<List<String>?>(listOf("x")), written)
    }

    /** Answers like the real controllers: a row queued into the empty player is cued, and a restore adds it. */
    private class FakePlayback : PlaybackController {
        override val state = MutableStateFlow(NowPlaying())
        var connected: CompletableDeferred<Unit>? = null
        var prepared: CompletableDeferred<Unit>? = null

        fun show(now: NowPlaying) { state.value = now }

        override suspend fun synchronizeWithPlatformSession() { connected?.await() }
        override suspend fun playNext(track: TrackDescriptor) {
            show(NowPlaying(track = track, queue = listOf(track), queueIndex = 0, awaitsSavedQueue = true))
        }
        override suspend fun restoreQueue(
            tracks: List<TrackDescriptor>,
            startIndex: Int,
            positionMs: Long,
            sourceTracks: List<TrackDescriptor>?,
            smartContinuationIds: Set<TrackId>,
            smartPlanPositions: Map<TrackId, Int>,
        ) {
            prepared?.await()
            val waiting = state.value.takeIf { it.awaitsSavedQueue }?.queue.orEmpty()
            val queue = tracks.take(startIndex + 1) + waiting + tracks.drop(startIndex + 1)
            show(NowPlaying(track = queue[startIndex], queue = queue, queueIndex = startIndex))
        }

        override suspend fun play(tracks: List<TrackDescriptor>, startIndex: Int, smartPlanPositions: Map<TrackId, Int>) = Unit
        override suspend fun appendSmartPlan(tracks: List<TrackDescriptor>, smartPlanPositions: Map<TrackId, Int>) = Unit
        override suspend fun setSmartLibrary(tracks: List<TrackDescriptor>) = Unit
        override suspend fun setSmartQueueLength(length: Int) = Unit
        override suspend fun invalidateSmartFuture() = Unit
        override suspend fun togglePlayPause() = Unit
        override suspend fun pause() = Unit
        override suspend fun next() = Unit
        override suspend fun previous() = Unit
        override suspend fun seekTo(positionMs: Long) = Unit
        override suspend fun playAt(queueIndex: Int) = Unit
        override suspend fun cycleShuffleMode() = ShuffleMode.OFF
        override suspend fun setShuffleMode(mode: ShuffleMode) = Unit
        override suspend fun cycleRepeatMode() = RepeatMode.OFF
        override suspend fun retainQueue(trackIds: Set<TrackId>) = Unit
        override suspend fun refreshTracks(tracks: List<TrackDescriptor>) = Unit
        override suspend fun addToQueue(track: TrackDescriptor) = Unit
        override suspend fun moveQueueItem(from: Int, to: Int) = Unit
        override suspend fun removeQueueItem(index: Int) = Unit
    }
}
