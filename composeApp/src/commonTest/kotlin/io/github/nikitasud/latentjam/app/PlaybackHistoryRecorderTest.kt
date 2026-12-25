/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.history.ListenEvent
import io.github.nikitasud.latentjam.history.ListenOrigin
import io.github.nikitasud.latentjam.history.ListenStart
import io.github.nikitasud.latentjam.history.ListeningHistory
import io.github.nikitasud.latentjam.history.ListeningNormalization
import io.github.nikitasud.latentjam.playback.NowPlaying
import io.github.nikitasud.latentjam.playback.PlaybackController
import io.github.nikitasud.latentjam.playback.PlaybackStart
import io.github.nikitasud.latentjam.playback.RepeatMode
import io.github.nikitasud.latentjam.playback.ShuffleMode
import io.github.nikitasud.latentjam.playback.StartCause
import io.github.nikitasud.latentjam.playback.TEMPORARY_TRACK_ID_PREFIX
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest

internal class PlaybackHistoryRecorderTest {

    private val a = track("a")
    private val b = track("b")
    private val c = track("c")

    @Test
    fun `disabled recording never emits sessions`() {
        val gate = PlaybackHistoryGate(initiallyEnabled = false)

        assertNull(gate.onSnapshot(now(a, 0), enabled = false, nowMs = 1))
        assertNull(gate.onSnapshot(now(a, 90_000), enabled = false, nowMs = 2))
        assertNull(gate.onSnapshot(now(b, 0), enabled = false, nowMs = 3))
        assertNull(gate.onSnapshot(now(c, 0), enabled = false, nowMs = 4))
    }

    @Test
    fun `a song that was asked to play and never started leaves no listen`() {
        val gate = PlaybackHistoryGate(initiallyEnabled = true)
        fun waiting(track: TrackDescriptor) = now(track, 0).copy(isPlaying = false, showPauseButton = true)

        assertNull(gate.onSnapshot(now(a, 0), enabled = true, nowMs = 0))
        assertNull(gate.onSnapshot(now(a, 90_000), enabled = true, nowMs = 90_000))
        // b cannot be fetched: Pause shows and nothing sounds until the player passes over it.
        assertEquals(a.id, gate.onSnapshot(waiting(b), enabled = true, nowMs = 90_500)?.trackId)
        assertNull(gate.onSnapshot(waiting(b), enabled = true, nowMs = 95_000))
        assertNull(gate.onSnapshot(waiting(c), enabled = true, nowMs = 95_500))
        // c starts two seconds later: its listen begins there.
        assertNull(gate.onSnapshot(now(c, 0), enabled = true, nowMs = 97_500))
        assertNull(gate.onSnapshot(now(c, 60_000), enabled = true, nowMs = 157_500))
        val event = gate.onSnapshot(now(a, 0), enabled = true, nowMs = 157_500)
        assertEquals(c.id, event?.trackId)
        assertEquals(97_500, event?.startedAtMs)
        assertEquals(60_000, event?.listenedMs)
    }

    @Test
    fun `clearing the history forgets the listen in progress and records from the next track`() {
        val gate = PlaybackHistoryGate(initiallyEnabled = true)

        assertNull(gate.onSnapshot(now(a, 0), enabled = true, nowMs = 1))
        assertNull(gate.onSnapshot(now(a, 120_000), enabled = true, nowMs = 2))
        // "Clear listening history" while a is two minutes in.
        gate.forget(now(a, 120_000))
        assertNull(gate.onSnapshot(now(a, 180_000), enabled = true, nowMs = 3))
        // a ends: nothing of it, begun before the clear, goes back into the emptied log.
        assertNull(gate.onSnapshot(now(b, 0), enabled = true, nowMs = 4))
        assertNull(gate.onSnapshot(now(b, 60_000), enabled = true, nowMs = 5))

        val event = gate.onSnapshot(now(c, 0), enabled = true, nowMs = 6)
        assertEquals(b.id, event?.trackId)
        assertEquals(60_000, event?.playedMs)
    }

    @Test
    fun `clearing the history with a track resting unplayed still records that track`() {
        val gate = PlaybackHistoryGate(initiallyEnabled = true)
        // a was put in the player at launch and never started: there is no listen in progress to keep out.
        val resting = now(a, 0).copy(isPlaying = false)
        assertNull(gate.onSnapshot(resting, enabled = true, nowMs = 1))
        gate.forget(resting)
        assertNull(gate.onSnapshot(now(a, 0), enabled = true, nowMs = 2))
        assertNull(gate.onSnapshot(now(a, 90_000), enabled = true, nowMs = 3))

        val event = gate.onSnapshot(now(b, 0), enabled = true, nowMs = 4)
        assertEquals(a.id, event?.trackId)
        assertEquals(90_000, event?.playedMs)
    }

    @Test
    fun `clearing the history mid-track records the same track when it is started anew`() {
        val gate = PlaybackHistoryGate(initiallyEnabled = true)
        fun instance(sequence: Long, positionMs: Long) =
            now(a, positionMs).copy(playbackStart = PlaybackStart(sequence, a.id, StartCause.USER_PICK))

        assertNull(gate.onSnapshot(instance(1, 0), enabled = true, nowMs = 1))
        assertNull(gate.onSnapshot(instance(1, 80_000), enabled = true, nowMs = 2))
        gate.forget(instance(1, 80_000))
        // The rest of the play begun before the clear stays out.
        assertNull(gate.onSnapshot(instance(1, 95_000), enabled = true, nowMs = 3))
        // Picked again from a list: a new play of the same track, heard for a minute.
        assertNull(gate.onSnapshot(instance(2, 0), enabled = true, nowMs = 4))
        assertNull(gate.onSnapshot(instance(2, 60_000), enabled = true, nowMs = 5))

        val event = gate.onSnapshot(now(b, 0), enabled = true, nowMs = 6)
        assertEquals(a.id, event?.trackId)
        assertEquals(60_000, event?.playedMs)
    }

    @Test
    fun `the next tracks start arriving early does not let the forgotten play back in`() {
        val gate = PlaybackHistoryGate(initiallyEnabled = true)
        fun instance(sequence: Long, positionMs: Long) =
            now(a, positionMs).copy(playbackStart = PlaybackStart(sequence, a.id, StartCause.USER_PICK))

        assertNull(gate.onSnapshot(instance(1, 0), enabled = true, nowMs = 1))
        assertNull(gate.onSnapshot(instance(1, 30_000), enabled = true, nowMs = 2))
        gate.forget(instance(1, 30_000))
        // The service has announced the next track's start; the player's view still shows a, further on,
        // in the middle of the track: an end reached near the track's length is dropped by another rule.
        val nextStart = PlaybackStart(2, b.id, StartCause.SKIP_NEXT)
        assertNull(gate.onSnapshot(now(a, 45_000).copy(playbackStart = nextStart), enabled = true, nowMs = 3))
        // Nothing of a, begun before the clear, is written when b takes over.
        assertNull(gate.onSnapshot(now(b, 0).copy(playbackStart = nextStart), enabled = true, nowMs = 4))
    }

    @Test
    fun `disabling drops the current session and enabling waits for the next track`() {
        val gate = PlaybackHistoryGate(initiallyEnabled = true)

        assertNull(gate.onSnapshot(now(a, 0), enabled = true, nowMs = 1))
        assertNull(gate.onSnapshot(now(a, 90_000), enabled = true, nowMs = 2))
        assertNull(gate.onSnapshot(now(a, 90_000), enabled = false, nowMs = 3))
        assertNull(gate.onSnapshot(now(a, 95_000), enabled = true, nowMs = 4))
        assertNull(gate.onSnapshot(now(b, 0), enabled = true, nowMs = 5))
        assertNull(gate.onSnapshot(now(b, 60_000), enabled = true, nowMs = 6))

        val event = gate.onSnapshot(now(c, 0), enabled = true, nowMs = 7)
        assertEquals(b.id, event?.trackId)
        assertEquals(60_000, event?.playedMs)
    }

    @Test
    fun `recording enabled from launch keeps the normal transition behavior`() {
        val gate = PlaybackHistoryGate(initiallyEnabled = true)

        assertNull(gate.onSnapshot(now(a, 0), enabled = true, nowMs = 1))
        assertNull(gate.onSnapshot(now(a, 90_000), enabled = true, nowMs = 2))

        val event = gate.onSnapshot(now(b, 0), enabled = true, nowMs = 3)
        assertEquals(a.id, event?.trackId)
        assertEquals(90_000, event?.playedMs)
    }

    @Test
    fun `clearing the queue records the final listen exactly once`() {
        val gate = PlaybackHistoryGate(initiallyEnabled = true)
        gate.onSnapshot(now(a, 0), enabled = true, nowMs = 1_000)
        gate.onSnapshot(now(a, 20_000), enabled = true, nowMs = 21_000)

        val event = gate.onSnapshot(NowPlaying(), enabled = true, nowMs = 21_500)
        assertEquals(a.id, event?.trackId)
        assertEquals(20_500, event?.listenedMs)
        assertNull(gate.onSnapshot(NowPlaying(), enabled = true, nowMs = 22_000))
        assertNull(gate.flush())
    }

    @Test
    fun `playing the same track after an empty queue starts a separate listen`() {
        val gate = PlaybackHistoryGate(initiallyEnabled = true)
        gate.onSnapshot(now(a, 0), enabled = true, nowMs = 1_000)
        gate.onSnapshot(now(a, 20_000), enabled = true, nowMs = 21_000)
        gate.onSnapshot(NowPlaying(), enabled = true, nowMs = 21_500)
        gate.onSnapshot(now(a, 0), enabled = true, nowMs = 100_000)
        gate.onSnapshot(now(a, 5_000), enabled = true, nowMs = 105_000)

        val second = gate.flush()
        assertEquals(100_000, second?.startedAtMs)
        assertEquals(5_000, second?.listenedMs)
    }

    @Test
    fun `each listen records who chose the track and the collection it came from`() {
        val gate = PlaybackHistoryGate(initiallyEnabled = true)
        val pickedA = PlaybackStart(sequence = 1, trackId = a.id, cause = StartCause.USER_PICK)
        val advancedToB = PlaybackStart(sequence = 2, trackId = b.id, cause = StartCause.AUTO_ADVANCE)
        val planned = mapOf(b.id to 1)

        gate.onSnapshot(now(a, 0).copy(playbackStart = pickedA), true, nowMs = 1, parentId = "playlist:p")
        gate.onSnapshot(now(a, 90_000).copy(playbackStart = pickedA), true, nowMs = 2, parentId = "playlist:p")
        val finishedA = gate.onSnapshot(
            now(b, 0).copy(playbackStart = advancedToB, smartPlanPositions = planned),
            true,
            nowMs = 3,
            parentId = "playlist:p",
        )
        gate.onSnapshot(
            now(b, 60_000).copy(playbackStart = advancedToB, smartPlanPositions = planned),
            true,
            nowMs = 4,
            parentId = "playlist:p",
        )

        assertEquals(ListenOrigin(ListenStart.USER_PICK, null, "playlist:p"), finishedA?.origin)
        assertEquals(ListenOrigin(ListenStart.AUTO_ADVANCE, 1, "playlist:p"), gate.flush()?.origin)
    }

    @Test
    fun `every start cause is logged under its own name`() {
        for (cause in StartCause.entries) {
            val gate = PlaybackHistoryGate(initiallyEnabled = true)
            val start = PlaybackStart(sequence = 1, trackId = a.id, cause = cause)
            gate.onSnapshot(now(a, 0).copy(playbackStart = start), true, nowMs = 1, parentId = null)

            assertEquals(cause.name, gate.flush()?.origin?.start?.name)
        }
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun `one failed append does not stop later sessions from being recorded`() = runTest {
        val playback = FakePlaybackController()
        val history = FailFirstListeningHistory()
        var recordedCallbacks = 0
        val recorder = launchPlaybackHistoryRecorder(
            playback = playback,
            history = history,
            enabled = MutableStateFlow(true),
            onRecorded = { recordedCallbacks++ },
        )
        advanceUntilIdle()

        playback.emit(now(a, 0))
        advanceUntilIdle()
        playback.emit(now(a, 90_000))
        advanceUntilIdle()
        // Finishes A. Its append fails once, exercising the collector's recovery path.
        playback.emit(now(b, 0))
        advanceUntilIdle()

        playback.emit(now(b, 60_000))
        advanceUntilIdle()
        // Finishes B. This must still reach the same process-lifetime collector.
        playback.emit(now(c, 0))
        advanceUntilIdle()

        assertTrue(recorder.isActive)
        assertEquals(listOf(b.id), history.recorded.map(ListenEvent::trackId))
        assertEquals(1, recordedCallbacks, "only durable appends advance the history revision")
        recorder.cancel()
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun `a file opened from another app writes no listen and ends the one before it`() = runTest {
        val playback = FakePlaybackController()
        val history = FailFirstListeningHistory().apply { attempts = 1 }
        val followed = mutableListOf<TrackId?>()
        val recorder = launchPlaybackHistoryRecorder(
            playback = playback,
            history = history,
            enabled = MutableStateFlow(true),
            onSnapshot = { followed += it.track?.id },
        )
        val opened = track("${TEMPORARY_TRACK_ID_PREFIX}0123abcd")
        advanceUntilIdle()
        playback.emit(now(a, 0))
        advanceUntilIdle()
        playback.emit(now(a, 90_000))
        advanceUntilIdle()

        // The opened file replaces the queue: the listen of a is written as it stood.
        playback.emit(now(opened, 0))
        advanceUntilIdle()
        assertEquals(listOf(a.id), history.recorded.map(ListenEvent::trackId))
        playback.emit(now(opened, 95_000))
        advanceUntilIdle()

        // Played to the end and followed by a library track: nothing of the opened file is in the log.
        playback.emit(now(b, 0))
        advanceUntilIdle()
        playback.emit(now(b, 60_000))
        advanceUntilIdle()
        playback.emit(now(c, 0))
        advanceUntilIdle()
        assertEquals(listOf(a.id, b.id), history.recorded.map(ListenEvent::trackId))
        // SMART's impression log never saw it either.
        assertFalse(opened.id in followed)
        recorder.cancel()
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun `a pause with the app away records the listen with no track change`() = runTest {
        val playback = FakePlaybackController()
        val history = FailFirstListeningHistory().apply { attempts = 1 }
        var away = false
        val endedByPause = mutableListOf<Boolean>()
        val recorder = launchPlaybackHistoryRecorder(
            playback = playback,
            history = history,
            enabled = MutableStateFlow(true),
            sittingEndsAtPause = { away },
            onListen = { _, byPause -> endedByPause += byPause },
        )
        advanceUntilIdle()
        playback.emit(now(a, 0))
        advanceUntilIdle()
        playback.emit(now(a, 60_000))
        advanceUntilIdle()

        // Paused on screen: leaving the app is what would end the sitting, and that asks by itself.
        playback.emit(now(a, 60_000).copy(isPlaying = false))
        advanceUntilIdle()
        assertTrue(history.recorded.isEmpty())
        playback.emit(now(a, 60_000))
        advanceUntilIdle()

        // Paused from a headset with the app away: nothing else would ever write this listen.
        away = true
        playback.emit(now(a, 70_000).copy(isPlaying = false))
        advanceUntilIdle()
        assertEquals(listOf(a.id), history.recorded.map(ListenEvent::trackId))
        assertEquals(listOf(true), endedByPause)

        // The track after it is closed by the move to the next one, as always.
        playback.emit(now(b, 0))
        advanceUntilIdle()
        playback.emit(now(b, 50_000))
        advanceUntilIdle()
        playback.emit(now(c, 0))
        advanceUntilIdle()
        assertEquals(listOf(a.id, b.id), history.recorded.map(ListenEvent::trackId))
        assertEquals(listOf(true, false), endedByPause)
        recorder.cancel()
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun `a listen of a merged copy still in the queue is written under the survivor`() = runTest {
        val playback = FakePlaybackController()
        val history = FailFirstListeningHistory().apply { attempts = 1 }
        var merges: String? = null
        val followed = mutableListOf<TrackId>()
        val recorder = launchPlaybackHistoryRecorder(
            playback = playback,
            history = history,
            enabled = MutableStateFlow(true),
            onListen = { event, _ -> followed += event.trackId },
            writtenAs = { DuplicateMerges.decode(merges).survivorOf(it) },
        )
        advanceUntilIdle()
        playback.emit(now(a, 0))
        advanceUntilIdle()
        // Settings, Audio duplicates: a is merged into c while it plays. The queue keeps a, hidden, and plays it on.
        merges = DuplicateMerges.remember(merges, listOf(a.id to c.id))
        playback.emit(now(a, 90_000))
        advanceUntilIdle()
        playback.emit(now(b, 0))
        advanceUntilIdle()
        playback.emit(now(b, 60_000))
        advanceUntilIdle()
        playback.emit(now(a, 0))
        advanceUntilIdle()

        // a's listen is c's: under a, a track nobody can open, it counted in the totals and showed nowhere.
        assertEquals(listOf(c.id, b.id), history.recorded.map(ListenEvent::trackId))
        assertEquals(90_000, history.recorded.first().playedMs)
        // What follows the queue itself (SMART's log) still hears of the row that played.
        assertEquals(listOf(a.id, b.id), followed)
        recorder.cancel()
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun `a pause taken back at once is no end of a listen`() = runTest {
        val playback = FakePlaybackController()
        val history = FailFirstListeningHistory().apply { attempts = 1 }
        val recorder = launchPlaybackHistoryRecorder(
            playback = playback,
            history = history,
            enabled = MutableStateFlow(true),
            sittingEndsAtPause = { true },
        )
        advanceUntilIdle()
        playback.emit(now(a, 0))
        runCurrent()
        playback.emit(now(a, 60_000).copy(isPlaying = false))
        runCurrent()
        advanceTimeBy(500)
        playback.emit(now(a, 60_000))
        advanceUntilIdle()
        assertTrue(history.recorded.isEmpty())
        recorder.cancel()
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun `snapshots that waited behind a slow write keep the time they were taken at`() = runTest {
        val playback = FakePlaybackController()
        val writing = kotlinx.coroutines.CompletableDeferred<Unit>()
        val history = object : ListeningHistory {
            val recorded = mutableListOf<ListenEvent>()
            override suspend fun record(event: ListenEvent) {
                // The first write is slow: the log is being loaded, or an import holds it.
                if (recorded.isEmpty()) writing.await()
                recorded += event
            }
            override suspend fun stats() = emptyMap<TrackId, io.github.nikitasud.latentjam.history.TrackStats>()
            override suspend fun recentEvents(limit: Int) = recorded.takeLast(limit).reversed()
            override suspend fun replace(events: List<ListenEvent>) = Unit
            override suspend fun clear() = Unit
        }
        var wallMs = 1_000_000L
        val recorder = launchPlaybackHistoryRecorder(
            playback = playback,
            history = history,
            enabled = MutableStateFlow(true),
            clock = { wallMs },
        )
        runCurrent()
        playback.emit(now(a, 0))
        runCurrent()
        wallMs += 40_000
        playback.emit(now(a, 40_000))
        runCurrent()
        // B starts; writing A's listen takes forty seconds, and B's snapshots queue up behind it.
        wallMs += 1_000
        playback.emit(now(b, 0))
        runCurrent()
        repeat(40) {
            wallMs += 1_000
            playback.emit(now(b, (it + 1) * 1_000L))
            runCurrent()
        }
        writing.complete(Unit)
        runCurrent()
        wallMs += 1_000
        playback.emit(now(c, 0))
        runCurrent()

        val listenToB = history.recorded.single { it.trackId == b.id }
        assertTrue((listenToB.listenedMs ?: 0) >= 40_000, "forty seconds were heard, not ${listenToB.listenedMs} ms")
        assertEquals(false, listenToB.skipped)
        recorder.cancel()
    }

    // A listen was written only when playback left its track, or at a pause with the app away. A process that ended
    // while the track played (the app swiped away on iOS, a kill on Android) took the whole listen with it. The
    // listen in progress is now noted in one small record as it plays, and the next start writes what was left.

    private class MemoryCheckpoints(var payload: String? = null) : ListenCheckpointStore {
        /** Every write in order; null is a removal. */
        val writes = mutableListOf<String?>()
        override fun read(): String? = payload
        override fun write(payload: String?) {
            this.payload = payload
            writes += payload
        }
    }

    /** One process of the app over the same log and checkpoint: its player, its clock and its recorder. */
    private inner class Process(
        scope: kotlinx.coroutines.test.TestScope,
        val history: FailFirstListeningHistory,
        val checkpoints: MemoryCheckpoints,
        startedAtMs: Long,
        val enabled: MutableStateFlow<Boolean> = MutableStateFlow(true),
        writtenAs: suspend (TrackId) -> TrackId = { it },
    ) {
        val playback = FakePlaybackController()
        val leaving = MutableSharedFlow<Unit>(extraBufferCapacity = 1)
        val clearing = MutableSharedFlow<Unit>(extraBufferCapacity = 1)
        var wallMs = startedAtMs
        val recorder = scope.launchPlaybackHistoryRecorder(
            playback = playback,
            history = history,
            enabled = enabled,
            flushRequests = leaving,
            forgetRequests = clearing,
            writtenAs = writtenAs,
            checkpoints = checkpoints,
            clock = { wallMs },
        )

        /** A four-minute track at [positionMs], [afterMs] of wall time after the snapshot before. */
        fun at(track: TrackDescriptor, positionMs: Long, afterMs: Long, playing: Boolean = true): NowPlaying {
            wallMs += afterMs
            return now(track, positionMs).copy(durationMs = 240_000, isPlaying = playing).also(playback::emit)
        }

        /** The process is gone: nothing of it runs again. */
        fun dies() = recorder.cancel()
    }

    private fun log() = FailFirstListeningHistory().apply { attempts = 1 }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun `a process that dies mid-track leaves one listen up to the last checkpoint`() = runTest {
        val history = log()
        val checkpoints = MemoryCheckpoints()
        val first = Process(this, history, checkpoints, startedAtMs = 1_000_000)
        runCurrent()
        first.at(a, 0, afterMs = 0)
        runCurrent()
        // Three minutes and five seconds of a four-minute track, the player ticking every ten seconds.
        for (step in 1..18) {
            first.at(a, step * 10_000L, afterMs = 10_000)
            runCurrent()
        }
        first.at(a, 185_000, afterMs = 5_000)
        runCurrent()
        // The app is swiped away. Nothing was written: the track never ended.
        first.dies()
        runCurrent()
        assertTrue(history.recorded.isEmpty())

        val second = Process(this, history, checkpoints, startedAtMs = 2_000_000)
        runCurrent()
        val listen = history.recorded.single()
        assertEquals(a.id, listen.trackId)
        assertEquals(1_000_000, listen.startedAtMs)
        // As it stood at the last checkpoint, three minutes in.
        assertEquals(180_000, listen.playedMs)
        assertEquals(180_000, listen.listenedMs)
        assertFalse(listen.skipped)
        assertNull(checkpoints.payload)

        // Written once: a third start finds nothing left.
        second.dies()
        Process(this, history, checkpoints, startedAtMs = 3_000_000).also { runCurrent() }.dies()
        assertEquals(1, history.recorded.size)
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun `a track that ends normally leaves one listen and no checkpoint`() = runTest {
        val history = log()
        val checkpoints = MemoryCheckpoints()
        val first = Process(this, history, checkpoints, startedAtMs = 1_000_000)
        runCurrent()
        first.at(a, 0, afterMs = 0)
        runCurrent()
        for (step in 1..23) {
            first.at(a, step * 10_000L, afterMs = 10_000)
            runCurrent()
        }
        assertNotNull(checkpoints.payload)
        // The track ends and the next one begins.
        first.at(b, 0, afterMs = 10_000)
        runCurrent()
        assertEquals(listOf(a.id), history.recorded.map(ListenEvent::trackId))
        assertEquals(230_000, history.recorded.single().playedMs)
        assertNull(checkpoints.payload)

        // The process ends a moment into the next track: the finished listen does not come back from a checkpoint.
        first.dies()
        Process(this, history, checkpoints, startedAtMs = 2_000_000).also { runCurrent() }.dies()
        assertEquals(listOf(a.id), history.recorded.map(ListenEvent::trackId))
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun `a listen already in the log is not written again from the checkpoint beside it`() = runTest {
        // The process ended between writing the listen and removing its checkpoint.
        val written = ListenEvent(a.id, startedAtMs = 1_000_000, playedMs = 230_000, trackDurationMs = 240_000,
            completed = true, skipped = false, listenedMs = 230_000, origin = ListenOrigin())
        val history = log().apply { recorded += written }
        val checkpoints = MemoryCheckpoints(written.copy(playedMs = 210_000, listenedMs = 210_000).serialize())
        Process(this, history, checkpoints, startedAtMs = 2_000_000).also { runCurrent() }.dies()
        assertEquals(listOf(written), history.recorded)
        assertNull(checkpoints.payload)
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun `a listen that could not be written at the start waits for a later write or the next start`() = runTest {
        val left = ListenEvent(a.id, startedAtMs = 1_000_000, playedMs = 180_000, trackDurationMs = 240_000,
            completed = false, skipped = false, listenedMs = 180_000, origin = ListenOrigin())
        // The disk is full: the first write of the process fails.
        val history = FailFirstListeningHistory()
        val checkpoints = MemoryCheckpoints(left.serialize())
        val second = Process(this, history, checkpoints, startedAtMs = 2_000_000)
        runCurrent()
        assertTrue(history.recorded.isEmpty())
        assertEquals(left.serialize(), checkpoints.payload)
        // Another track plays for minutes: its own note does not take the place of the one listen still owed.
        for (step in 0..12) {
            second.at(b, step * 10_000L, afterMs = 10_000)
            runCurrent()
        }
        assertEquals(left.serialize(), checkpoints.payload)
        // The process ends here: the next one finds the listen.
        val copy = FailFirstListeningHistory().apply { attempts = 1 }
        Process(this, copy, MemoryCheckpoints(checkpoints.payload), startedAtMs = 3_000_000).also { runCurrent() }.dies()
        assertEquals(listOf(left), copy.recorded)

        // It goes on instead, and the track ends with room on the disk again: both are written, in order, once.
        second.at(a, 0, afterMs = 10_000)
        runCurrent()
        assertEquals(listOf(a.id, b.id), history.recorded.map(ListenEvent::trackId))
        assertEquals(left, history.recorded.first())
        assertNull(checkpoints.payload)
        // Notes go on as usual from there.
        for (step in 1..4) {
            second.at(a, step * 10_000L, afterMs = 10_000)
            runCurrent()
        }
        assertNotNull(checkpoints.payload)
        second.dies()
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun `a listen still owed goes with a cleared history and with history switched off`() = runTest {
        val left = ListenEvent(a.id, startedAtMs = 1_000_000, playedMs = 180_000, trackDurationMs = 240_000,
            completed = false, skipped = false, listenedMs = 180_000, origin = ListenOrigin())
        for (clear in listOf(true, false)) {
            val history = FailFirstListeningHistory()
            val checkpoints = MemoryCheckpoints(left.serialize())
            val process = Process(this, history, checkpoints, startedAtMs = 2_000_000)
            runCurrent()
            if (clear) process.clearing.tryEmit(Unit) else process.enabled.value = false
            runCurrent()
            assertNull(checkpoints.payload)
            process.enabled.value = true
            process.at(b, 0, afterMs = 1_000)
            runCurrent()
            for (step in 1..5) {
                process.at(b, step * 10_000L, afterMs = 10_000)
                runCurrent()
            }
            process.at(a, 0, afterMs = 1_000)
            runCurrent()
            assertTrue(history.recorded.none { it.startedAtMs == left.startedAtMs }, "${history.recorded}")
            process.dies()
        }
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun `nothing is checkpointed while history is off`() = runTest {
        val history = log()
        val checkpoints = MemoryCheckpoints()
        val off = Process(this, history, checkpoints, startedAtMs = 1_000_000, enabled = MutableStateFlow(false))
        runCurrent()
        off.at(a, 0, afterMs = 0)
        runCurrent()
        for (step in 1..9) {
            off.at(a, step * 10_000L, afterMs = 10_000)
            runCurrent()
        }
        off.leaving.tryEmit(Unit)
        runCurrent()
        assertTrue(checkpoints.writes.all { it == null }, "no listen was noted: ${checkpoints.writes}")
        off.dies()

        // Switched off mid-track: what was noted of the listen goes with the session.
        val on = Process(this, history, checkpoints, startedAtMs = 2_000_000)
        runCurrent()
        on.at(b, 0, afterMs = 0)
        runCurrent()
        for (step in 1..6) {
            on.at(b, step * 10_000L, afterMs = 10_000)
            runCurrent()
        }
        assertNotNull(checkpoints.payload)
        on.enabled.value = false
        runCurrent()
        assertNull(checkpoints.payload)
        on.dies()

        // A checkpoint a process left is not written once history has been switched off: it is dropped.
        val left = ListenEvent(c.id, startedAtMs = 1_500_000, playedMs = 60_000, trackDurationMs = 240_000,
            completed = false, skipped = false, listenedMs = 60_000, origin = ListenOrigin())
        checkpoints.payload = left.serialize()
        Process(this, history, checkpoints, startedAtMs = 3_000_000, enabled = MutableStateFlow(false))
            .also { runCurrent() }.dies()
        assertTrue(history.recorded.isEmpty())
        assertNull(checkpoints.payload)
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun `clearing the history removes the checkpoint with the log`() = runTest {
        val history = log()
        val checkpoints = MemoryCheckpoints()
        val first = Process(this, history, checkpoints, startedAtMs = 1_000_000)
        runCurrent()
        first.at(a, 0, afterMs = 0)
        runCurrent()
        for (step in 1..6) {
            first.at(a, step * 10_000L, afterMs = 10_000)
            runCurrent()
        }
        assertNotNull(checkpoints.payload)
        // "Clear listening history" a minute into the track.
        first.clearing.tryEmit(Unit)
        runCurrent()
        assertNull(checkpoints.payload)
        // The rest of that play stays out of the emptied log, and out of the checkpoint.
        for (step in 7..12) {
            first.at(a, step * 10_000L, afterMs = 10_000)
            runCurrent()
        }
        assertNull(checkpoints.payload)
        first.dies()
        Process(this, history, checkpoints, startedAtMs = 2_000_000).also { runCurrent() }.dies()
        assertTrue(history.recorded.isEmpty())
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun `a track resumed after the process died reads as the one listen it was`() = runTest {
        val history = log()
        val checkpoints = MemoryCheckpoints()
        val first = Process(this, history, checkpoints, startedAtMs = 1_000_000)
        runCurrent()
        first.at(a, 0, afterMs = 0)
        runCurrent()
        for (step in 1..18) {
            first.at(a, step * 10_000L, afterMs = 10_000)
            runCurrent()
        }
        // 3:07 in, the listener leaves the app, music playing: the listen is noted as it stands. Then the app is
        // swiped away.
        first.at(a, 187_000, afterMs = 7_000)
        runCurrent()
        first.leaving.tryEmit(Unit)
        runCurrent()
        first.dies()
        runCurrent()

        // The next start, five minutes later. The player reopens the track where its position was last saved, which
        // while playing is kept in ten-second steps: 3:00, seven seconds before the point the listen got to.
        val second = Process(this, history, checkpoints, startedAtMs = 1_187_000 + 300_000)
        runCurrent()
        assertEquals(187_000, history.recorded.single().playedMs)
        val restored = PlaybackStart(1, a.id, cause = null)
        fun resumed(positionMs: Long, afterMs: Long, playing: Boolean = true) {
            second.wallMs += afterMs
            second.playback.emit(
                now(a, positionMs).copy(durationMs = 240_000, isPlaying = playing, playbackStart = restored),
            )
        }
        resumed(180_000, afterMs = 0, playing = false)
        runCurrent()
        resumed(180_000, afterMs = 2_000)
        runCurrent()
        for (positionMs in 185_000L..235_000L step 5_000) {
            resumed(positionMs, afterMs = 5_000)
            runCurrent()
        }
        resumed(239_500, afterMs = 4_500)
        runCurrent()
        second.at(b, 0, afterMs = 500)
        runCurrent()

        // Two lines in the log, one listen: the second continues the first.
        assertEquals(listOf(a.id, a.id), history.recorded.map(ListenEvent::trackId))
        val listen = ListeningNormalization.joinResumed(history.recorded).single()
        assertEquals(239_500, listen.playedMs)
        assertTrue(listen.completed)
        assertFalse(listen.skipped)
        // Nothing heard is counted twice: the seven seconds played again are in the first line already.
        val heard = assertNotNull(listen.listenedMs)
        assertTrue(heard in 235_000..240_000, "heard $heard ms of a track played once through")
        assertNull(checkpoints.payload)
        second.dies()
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun `a track started anew after the process died is a listen of its own`() = runTest {
        val left = ListenEvent(a.id, startedAtMs = 1_000_000, playedMs = 20_000, trackDurationMs = 240_000,
            completed = false, skipped = true, listenedMs = 20_000, origin = ListenOrigin(ListenStart.USER_PICK))
        val history = log()
        val checkpoints = MemoryCheckpoints(left.serialize())
        val second = Process(this, history, checkpoints, startedAtMs = 2_000_000)
        runCurrent()
        // Picked again from a list, from its beginning: not the rest of the listen that was cut off.
        val picked = PlaybackStart(1, a.id, StartCause.USER_PICK)
        for (step in 0..6) {
            second.wallMs += 10_000
            second.playback.emit(now(a, step * 10_000L).copy(durationMs = 240_000, playbackStart = picked))
            runCurrent()
        }
        second.at(b, 0, afterMs = 1_000)
        runCurrent()
        assertEquals(2, history.recorded.size)
        val again = history.recorded.last()
        assertEquals(ListenStart.USER_PICK, again.origin?.start)
        assertEquals(60_000, again.playedMs)
        assertEquals(61_000, again.listenedMs)
        assertEquals(2, ListeningNormalization.joinResumed(history.recorded).size)
        second.dies()
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun `a checkpoint is rewritten no more often than its interval and when the app is left`() = runTest {
        val history = log()
        val checkpoints = MemoryCheckpoints()
        val first = Process(this, history, checkpoints, startedAtMs = 1_000_000)
        runCurrent()
        first.at(a, 0, afterMs = 0)
        runCurrent()
        // A hundred seconds of the player's two ticks a second.
        for (step in 1..200) {
            first.at(a, step * 500L, afterMs = 500)
            runCurrent()
        }
        assertEquals(3, checkpoints.writes.size, "one every thirty seconds: ${checkpoints.writes}")
        assertTrue(checkpoints.writes.none { it == null })
        // Leaving the app with music playing notes the listen at once, whatever the interval.
        first.at(a, 105_000, afterMs = 5_000)
        runCurrent()
        first.leaving.tryEmit(Unit)
        runCurrent()
        assertEquals(4, checkpoints.writes.size)
        assertEquals(105_000, ListenEvent.parse(checkpoints.writes.last()!!)?.playedMs)
        // Paused on screen, the listen stands still: asked again and again, the same record is not written again.
        first.at(a, 106_000, afterMs = 1_000, playing = false)
        runCurrent()
        val paused = checkpoints.writes.size
        repeat(5) {
            first.wallMs += 60_000
            first.leaving.tryEmit(Unit)
            runCurrent()
        }
        // Left while paused, the listen itself is written, as before, and its checkpoint goes.
        assertEquals(listOf(a.id), history.recorded.map(ListenEvent::trackId))
        assertEquals(paused + 1, checkpoints.writes.size)
        assertNull(checkpoints.payload)
        first.dies()
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun `a checkpoint of a merged copy is written under the track it went into`() = runTest {
        val left = ListenEvent(a.id, startedAtMs = 1_000_000, playedMs = 90_000, trackDurationMs = 240_000,
            completed = false, skipped = false, listenedMs = 90_000, origin = ListenOrigin())
        val history = log()
        val checkpoints = MemoryCheckpoints(left.serialize())
        Process(this, history, checkpoints, startedAtMs = 2_000_000, writtenAs = { if (it == a.id) c.id else it })
            .also { runCurrent() }.dies()
        assertEquals(listOf(left.copy(trackId = c.id)), history.recorded)
    }

    @Test
    fun `a listen left on a merged copy goes on under the track it went into`() {
        val left = ListenEvent(a.id, startedAtMs = 1_000, playedMs = 58_000, trackDurationMs = 100_000,
            completed = false, skipped = false, listenedMs = 58_000, origin = ListenOrigin())
        for (back in listOf(a, c)) {
            val gate = PlaybackHistoryGate(initiallyEnabled = true)
            gate.countedAtLaunch(left, writtenAs = c.id)
            gate.onSnapshot(now(back, 50_000), enabled = true, nowMs = 200_000)
            assertNull(gate.inProgress(200_000))
            gate.onSnapshot(now(back, 58_000), enabled = true, nowMs = 208_000)
            gate.onSnapshot(now(back, 90_000), enabled = true, nowMs = 240_000)
            assertEquals(32_000, gate.inProgress(240_000)?.listenedMs)
        }
    }

    @Test
    fun `the listen in progress is described without closing it`() {
        val gate = PlaybackHistoryGate(initiallyEnabled = true)
        assertNull(gate.inProgress(1))
        gate.onSnapshot(now(a, 0), enabled = true, nowMs = 1_000)
        gate.onSnapshot(now(a, 40_000), enabled = true, nowMs = 41_000)
        val standing = assertNotNull(gate.inProgress(41_000))
        assertEquals(a.id, standing.trackId)
        assertEquals(40_000, standing.playedMs)
        assertEquals(40_000, standing.listenedMs)
        // Asking changed nothing: the listen goes on and ends as one.
        gate.onSnapshot(now(a, 90_000), enabled = true, nowMs = 91_000)
        val event = gate.onSnapshot(now(b, 0), enabled = true, nowMs = 91_500)
        assertEquals(1_000, event?.startedAtMs)
        assertEquals(90_500, event?.listenedMs)
        // Nothing while recording is off, and nothing of a play that is being kept out.
        assertNull(gate.onSnapshot(now(b, 30_000), enabled = false, nowMs = 121_500))
        assertNull(gate.inProgress(121_500))
        gate.onSnapshot(now(b, 40_000), enabled = true, nowMs = 131_500)
        gate.onSnapshot(now(b, 50_000), enabled = true, nowMs = 141_500)
        assertNull(gate.inProgress(141_500))
    }

    private fun track(id: String) = TrackDescriptor(id = TrackId(id), title = id.uppercase())

    private fun now(track: TrackDescriptor, positionMs: Long) = NowPlaying(
        track = track,
        // These fixtures model live listening; a session only opens for a PLAYING track
        // (a restored-but-parked queue must not turn into phantom skips).
        isPlaying = true,
        positionMs = positionMs,
        durationMs = 100_000,
    )

    private class FailFirstListeningHistory : ListeningHistory {
        var attempts = 0
        val recorded = mutableListOf<ListenEvent>()

        override suspend fun record(event: ListenEvent) {
            if (attempts++ == 0) error("temporary write failure")
            recorded += event
        }

        override suspend fun stats() = emptyMap<TrackId, io.github.nikitasud.latentjam.history.TrackStats>()
        override suspend fun recentEvents(limit: Int) = recorded.takeLast(limit).reversed()
        override suspend fun replace(events: List<ListenEvent>) {
            recorded.clear()
            recorded += events
        }
        override suspend fun clear() = recorded.clear()
    }

    private class FakePlaybackController : PlaybackController {
        private val mutableState = MutableStateFlow(NowPlaying())
        override val state: StateFlow<NowPlaying> = mutableState

        fun emit(nowPlaying: NowPlaying) {
            mutableState.value = nowPlaying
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
        override suspend fun pause() = Unit
        override suspend fun next() = Unit
        override suspend fun previous() = Unit
        override suspend fun seekTo(positionMs: Long) = Unit
        override suspend fun playAt(queueIndex: Int) = Unit
        override suspend fun cycleShuffleMode() = ShuffleMode.OFF
        override suspend fun setShuffleMode(mode: ShuffleMode) = Unit
        override suspend fun restoreQueue(
            tracks: List<TrackDescriptor>,
            startIndex: Int,
            positionMs: Long,
            sourceTracks: List<TrackDescriptor>?,
            smartContinuationIds: Set<TrackId>,
            smartPlanPositions: Map<TrackId, Int>,
        ) = Unit
        override suspend fun cycleRepeatMode() = RepeatMode.OFF
        override suspend fun retainQueue(trackIds: Set<TrackId>) = Unit
        override suspend fun refreshTracks(tracks: List<TrackDescriptor>) = Unit
        override suspend fun playNext(track: TrackDescriptor) = Unit
        override suspend fun addToQueue(track: TrackDescriptor) = Unit
        override suspend fun moveQueueItem(from: Int, to: Int) = Unit
        override suspend fun removeQueueItem(index: Int) = Unit
    }

    // The log records a session only when playback moves OFF a track, so the final track of
    // every sitting was silently dropped when the app was backgrounded and killed. flush() is
    // the backgrounding hook: finalize what is in progress WITHOUT waiting for a transition.

    @Test
    fun `flush records the in-progress session and leaves the gate empty`() {
        val gate = PlaybackHistoryGate(initiallyEnabled = true)
        gate.onSnapshot(now(a, 0), enabled = true, nowMs = 1)
        gate.onSnapshot(now(a, 90_000), enabled = true, nowMs = 2)

        val event = gate.flush()
        assertEquals(a.id, event?.trackId)
        assertEquals(90_000, event?.playedMs)
        assertNull(gate.flush(), "a second flush has nothing left to record")
    }

    @Test
    fun `flush is silent while recording is disabled`() {
        val gate = PlaybackHistoryGate(initiallyEnabled = false)
        gate.onSnapshot(now(a, 0), enabled = false, nowMs = 1)
        assertNull(gate.flush())
    }

    @Test
    fun `flush does not disturb the waiting-for-next-track privacy rule`() {
        val gate = PlaybackHistoryGate(initiallyEnabled = false)
        // History enabled mid-track: that track stays ignored until the next one.
        gate.onSnapshot(now(a, 10_000), enabled = true, nowMs = 1)
        assertNull(gate.flush(), "the ignored track must not be recorded by a flush either")
        assertNull(
            gate.onSnapshot(now(a, 50_000), enabled = true, nowMs = 2),
            "and it stays ignored after the flush",
        )
    }
}
