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
import kotlin.test.assertTrue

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
    fun anEndWaitingForSmartOutlivesTheEchoOfAQueueEdit() = runTest {
        val pending = PendingPlaybackAdvance()
        val planning = CompletableDeferred<Unit>()
        var moves = 0
        launch { pending.whileEndPlans(item = 1L, plan = { planning.await() }) { moves++ } }
        runCurrent()
        // Media3's controller reports a removed or moved row as a jump once the session answers.
        pending.invalidate()
        planning.complete(Unit)
        runCurrent()
        assertEquals(1, moves)
        assertFalse(pending.owesMoveFrom(1L), "the debt ends with the planning")
    }

    @Test
    fun theMoveOwedStaysOwedWhenTheModeChangesTwiceWhileSmartPlans() = runTest {
        val pending = PendingPlaybackAdvance()
        val planning = CompletableDeferred<Unit>()
        launch { pending.whileEndPlans(item = 1L, plan = { planning.await() }) {} }
        runCurrent()
        // SMART is left, and the queue gets another number; nothing follows the song in the source either.
        pending.renumbered(from = 1L, to = 2L)
        assertTrue(pending.owesMoveFrom(2L), "the next change of mode moves on")
        assertFalse(pending.owesMoveFrom(1L))
        planning.complete(Unit)
        runCurrent()
        assertFalse(pending.owesMoveFrom(2L), "once the planning is through the queue has ended for good")
        pending.renumbered(from = 2L, to = 3L)
        assertFalse(pending.owesMoveFrom(3L))
    }

    @Test
    fun aRequestThatIsThroughEndsOnlyTheDebtItBooked() = runTest {
        val pending = PendingPlaybackAdvance()
        val firstPlan = CompletableDeferred<Unit>()
        val secondPlan = CompletableDeferred<Unit>()
        launch { pending.whileEndPlans(item = 1L, plan = { firstPlan.await() }) {} }
        runCurrent()
        // Left SMART and came back: the ended song asks for a plan of the new queue.
        pending.renumbered(from = 1L, to = 3L)
        launch { pending.whileEndPlans(item = 3L, plan = { secondPlan.await() }) {} }
        runCurrent()
        firstPlan.complete(Unit)
        runCurrent()
        assertTrue(pending.owesMoveFrom(3L), "the second plan is still under way")
        secondPlan.complete(Unit)
        runCurrent()
        assertFalse(pending.owesMoveFrom(3L))
    }

    @Test
    fun aQueueThatOwesNothingOwesNothingUnderItsNewNumber() {
        val pending = PendingPlaybackAdvance()
        pending.renumbered(from = 1L, to = 2L)
        assertFalse(pending.owesMoveFrom(2L))
    }

    /**
     * A SMART queue on its last row, topped up the way both controllers do it. [choose] gets the number of the request
     * and may change the queue before it answers, as the app does while the chooser works.
     */
    private class DryQueue(private val choose: (DryQueue, Int) -> String?) {
        val pending = PendingPlaybackAdvance()
        var mode = ShuffleMode.SMART
        var generation = 0L
        var rows = listOf(track("played"), track("playing"))
        var current = 1
        var asked = 0

        suspend fun next() = pending.afterPlanning(plan = ::topUp) { if (current < rows.lastIndex) current++ }

        private suspend fun topUp() {
            var guard = LOOKAHEAD
            while (guard-- > 0 && smartQueueNeedsTopUp(rows.size, current, LOOKAHEAD)) {
                val before = SmartAppendGuard(generation, rows.size, rows.last().id)
                val chosen = awaitPlaybackRecommendation { choose(this, ++asked) } ?: break
                if (!canCommitSmartAppend(mode, generation, rows, before, TrackId(chosen))) {
                    if (generation != before.queueGeneration && smartTopUpStartsAnew(mode, rows.size, current)) {
                        guard = LOOKAHEAD
                        continue
                    }
                    break
                }
                rows = rows + track(chosen)
                generation++
            }
        }

        val playing: String get() = rows[current].id.value

        companion object {
            const val LOOKAHEAD = 3
            fun track(id: String) = TrackDescriptor(id = TrackId(id))
        }
    }

    @Test
    fun aNextWaitingForSmartIsMadeAlsoWhenTheLibraryChangedMeanwhile() = runTest {
        val queue = DryQueue { queue, request ->
            if (request == 1) queue.generation++
            "pick-$request"
        }
        queue.next()
        assertEquals("pick-2", queue.playing)
        assertEquals(listOf("played", "playing", "pick-2", "pick-3", "pick-4"), queue.rows.map { it.id.value })
    }

    @Test
    fun aNextWaitingForSmartIsMadeAlsoWhenTheRowsPlannedForItWereDropped() = runTest {
        // Artist variety changed at the last row of the top-up: what it had added is taken out again.
        val queue = DryQueue { queue, request ->
            if (request == DryQueue.LOOKAHEAD) {
                queue.rows = queue.rows.take(2)
                queue.generation++
            }
            "pick-$request"
        }
        queue.next()
        assertEquals("pick-4", queue.playing)
    }

    @Test
    fun aRefusedTopUpIsNotRepeatedWithARowAheadOrOutsideSmartOrWithoutAChange() = runTest {
        val handQueued = DryQueue { queue, request ->
            queue.rows = queue.rows + DryQueue.track("by-hand")
            queue.generation++
            "pick-$request"
        }
        handQueued.next()
        assertEquals("by-hand", handQueued.playing)

        val leftSmart = DryQueue { queue, request ->
            queue.mode = ShuffleMode.OFF
            queue.generation++
            "pick-$request"
        }
        leftSmart.next()
        // The chooser answers with a row the queue holds: it would do so for ever.
        val stuck = DryQueue { _, _ -> "played" }
        stuck.next()
        val abstaining = DryQueue { queue, _ ->
            queue.generation++
            null
        }
        abstaining.next()
        for (queue in listOf(leftSmart, stuck, abstaining)) assertEquals("playing", queue.playing)
        for (queue in listOf(handQueued, leftSmart, stuck, abstaining)) assertEquals(1, queue.asked)
    }

    @Test
    fun aNextSupersededWhileItsTopUpStartedAnewIsNotMade() = runTest {
        val queue = DryQueue { queue, request ->
            if (request == 1) {
                queue.generation++
                queue.pending.invalidate() // Paused, or another song picked.
            }
            "pick-$request"
        }
        queue.next()
        assertEquals("playing", queue.playing)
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
