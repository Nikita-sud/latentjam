/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertSame

@OptIn(ExperimentalCoroutinesApi::class)
internal class PlaybackPendingWorkTest {
    @Test
    fun delayedNextCannotSkipAReplacementTrack() = runTest {
        val pending = PendingPlaybackAdvance()
        val planning = CompletableDeferred<Unit>()
        var currentTrack = "original"
        val next = launch {
            pending.afterPlanning(plan = { planning.await() }) { currentTrack = "unexpected-next" }
        }
        runCurrent()
        pending.invalidate() // The listener selects another song while SMART is working.
        currentTrack = "replacement"
        planning.complete(Unit)
        next.join()
        assertEquals("replacement", currentTrack)

        pending.afterPlanning(plan = {}) { currentTrack = "expected-next" }
        assertEquals("expected-next", currentTrack)
    }

    @Test
    fun cancelledNextNeverCommitsEvenIfPlannerSwallowsCancellation() = runTest {
        val pending = PendingPlaybackAdvance()
        var advances = 0
        val job = launch {
            pending.afterPlanning(plan = {
                try { CompletableDeferred<Unit>().await() } catch (_: CancellationException) { }
            }) { advances++ }
        }
        runCurrent()
        job.cancelAndJoin()
        assertEquals(0, advances)
    }

    @Test
    fun newerNextSupersedesAnOlderCommandWaitingForTheSamePlanner() = runTest {
        val pending = PendingPlaybackAdvance()
        val planning = CompletableDeferred<Unit>()
        val advances = mutableListOf<String>()
        val old = launch {
            pending.afterPlanning(plan = { planning.await() }) { advances += "old" }
        }
        runCurrent()
        pending.invalidate()
        val latest = launch {
            pending.afterPlanning(plan = { planning.await() }) { advances += "latest" }
        }
        runCurrent()
        planning.complete(Unit)
        old.join()
        latest.join()
        assertEquals(listOf("latest"), advances)
    }

    /** A track, item 1, that has played out while SMART still plans; [end] asks for its move as the controller does. */
    private class EndedTrack(private val scope: TestScope) {
        val pending = PendingPlaybackAdvance()
        val planning = CompletableDeferred<Unit>()
        var item = 1L
        var playing = true
        var moves = 0

        fun end() {
            pending.ended(item)
            askAgain()
            scope.runCurrent()
        }

        fun askAgain() {
            val ended = item
            scope.launch {
                pending.afterEnd(ended, stands = { playing && item == ended }, plan = { planning.await() }) {
                    moves++
                    item++
                }
            }
        }

        fun planned() {
            planning.complete(Unit)
            scope.runCurrent()
        }
    }

    @Test
    fun aTrackThatEndedMovesOnOnceAlsoWhenTheModeChangedWhileItWaited() = runTest {
        val track = EndedTrack(this)
        track.end()
        // Shuffle pressed twice: each time the waiting move is superseded and asked for again.
        repeat(2) {
            track.pending.invalidate()
            track.askAgain()
            runCurrent()
        }
        track.planned()
        assertEquals(1, track.moves)
        assertFalse(track.pending.owesMoveFrom(track.item), "the next track owes nothing")
    }

    @Test
    fun anEndAskedForTwiceWithoutBeingSupersededStillMovesOnce() = runTest {
        val track = EndedTrack(this)
        track.end()
        track.askAgain()
        runCurrent()
        track.planned()
        assertEquals(1, track.moves)
    }

    @Test
    fun aModeChangeNeverMovesATrackThatWasPausedSoughtOrReplacedAfterItsEnd() = runTest {
        val paused = EndedTrack(this)
        paused.end()
        paused.playing = false
        val sought = EndedTrack(this)
        sought.end()
        sought.pending.endTakenBack()
        val replaced = EndedTrack(this)
        replaced.end()
        replaced.item = 7L
        for (track in listOf(paused, sought, replaced)) {
            track.pending.invalidate()
            track.askAgain()
            runCurrent()
            track.planned()
            assertEquals(0, track.moves)
        }
        // In the middle of a track nothing is owed, and a mode change moves nothing.
        val sounding = EndedTrack(this)
        sounding.askAgain()
        sounding.planned()
        assertEquals(0, sounding.moves)
    }

    @Test
    fun failedRecommendationAbstainsButCancellationPropagates() = runTest {
        assertNull(awaitPlaybackRecommendation { error("Unavailable local model") })
        assertFailsWith<CancellationException> {
            awaitPlaybackRecommendation { throw CancellationException("Obsolete request") }
        }
    }

    /** What the platform's OutOfMemoryError is to common code, which cannot name it: an [Error] of that name. */
    private class OutOfMemoryError : Error("out of memory")

    @Test
    fun aRecommendationTheHeapHasNoRoomForAbstainsAndAnyOtherErrorGoesOn() = runTest {
        assertNull(awaitPlaybackRecommendation { throw OutOfMemoryError() })
        assertFailsWith<AssertionError> { awaitPlaybackRecommendation { throw AssertionError("a bug") } }
    }

    @Test
    fun progressTicksReuseMetadataAndQueueRemovalPrunesContinuationLabels() {
        val first = TrackDescriptor(id = TrackId("first"))
        val second = TrackDescriptor(id = TrackId("second"))
        val queue = listOf(first, second)
        val ids = mutableSetOf(second.id)
        val cache = PlaybackContinuationSnapshot()
        val initial = cache.get(queue, ids)
        repeat(20) { assertSame(initial, cache.get(queue, ids)) }

        assertEquals(emptySet(), cache.get(listOf(first), ids))
        assertEquals(emptySet(), ids)
        // Previously published state remains immutable after a removal.
        assertEquals(setOf(second.id), initial)
    }
}
