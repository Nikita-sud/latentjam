/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import io.github.nikitasud.latentjam.playback.SourceQueueInsertion.APPEND
import io.github.nikitasud.latentjam.playback.SourceQueueInsertion.PLAY_NEXT
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.test.Test
import kotlin.test.assertEquals

class HandQueuedRowsTest {
    private val awaiting = RowsAwaitingRestore()

    private fun track(id: String) = TrackDescriptor(TrackId(id))
    private fun queue(vararg ids: String) = ids.map(::track)
    private fun restored(saved: List<TrackDescriptor>, current: Int, queued: List<HandQueuedRow>) =
        saved.withHandQueued(current, queued) { it }.map { it.id.value }

    @Test
    fun rowsQueuedWhileTheSavedQueueIsPreparedJoinIt() {
        awaiting.restoreBegins()
        awaiting.queued(track("x"), PLAY_NEXT, playerWasEmpty = true)
        awaiting.queued(track("y"), APPEND, playerWasEmpty = false)
        awaiting.queued(track("z"), PLAY_NEXT, playerWasEmpty = false)
        val queued = awaiting.take()
        assertEquals(listOf("a", "b", "z", "x", "c", "y"), restored(queue("a", "b", "c"), 1, queued))
        assertEquals(
            listOf("a", "b", "z", "x", "c", "y"),
            sourceWithHandQueued(queue("a", "b", "c"), TrackId("b"), queued).map { it.id.value },
        )
    }

    @Test
    fun aRowQueuedIntoTheEmptyPlayerJustBeforeTheRestoreJoinsToo() {
        awaiting.queued(track("x"), APPEND, playerWasEmpty = true)
        awaiting.queued(track("y"), APPEND, playerWasEmpty = false)
        awaiting.restoreBegins()
        assertEquals(listOf("a", "x", "y"), restored(queue("a"), 0, awaiting.take()))
    }

    @Test
    fun rowsOfAQueueThatIsInThePlayerAreNotAddedTwice() {
        awaiting.restoreBegins()
        awaiting.restoreEnds()
        awaiting.queued(track("x"), PLAY_NEXT, playerWasEmpty = false)
        awaiting.restoreBegins()
        assertEquals(emptyList(), awaiting.take())
    }

    @Test
    fun aRowTakenOutAgainOrReplacedByAnotherQueueDoesNotComeBack() {
        awaiting.queued(track("x"), APPEND, playerWasEmpty = true)
        awaiting.queued(track("y"), APPEND, playerWasEmpty = false)
        awaiting.removed { it == TrackId("x") }
        assertEquals(listOf("y"), awaiting.take().map { it.track.id.value })
        awaiting.queued(track("x"), APPEND, playerWasEmpty = true)
        awaiting.clear()
        assertEquals(emptyList(), awaiting.take())
        // A player emptied since has none of the rows queued into it before.
        awaiting.queued(track("x"), APPEND, playerWasEmpty = true)
        awaiting.queued(track("y"), APPEND, playerWasEmpty = true)
        assertEquals(listOf("y"), awaiting.take().map { it.track.id.value })
    }

    @Test
    fun withNothingQueuedTheSavedQueueIsRestoredAsItWas() {
        val saved = queue("a", "b", "a")
        assertEquals(saved, saved.withHandQueued(1, emptyList()) { it })
        assertEquals(saved, sourceWithHandQueued(saved, TrackId("b"), emptyList()))
    }
}
