/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.history.ListenEvent
import io.github.nikitasud.latentjam.history.ListeningHistory
import io.github.nikitasud.latentjam.history.TrackStats
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlinx.coroutines.test.runTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertSame

class HistoryOrderTest {
    private val now = 1_800_000_000_000L
    private fun listen(at: Long) = ListenEvent(TrackId("t$at"), at, 1_000, 1_000, completed = true, skipped = false)
    private fun starts(log: List<ListenEvent>) = inTimeOrder(log, now).map { it.startedAtMs }

    @Test
    fun aLogInOrderIsLeftAsItIs() {
        val log = listOf(listen(1), listen(1), listen(5), listen(now + 9))
        assertSame(log, inTimeOrder(log, now))
        assertEquals(emptyList(), inTimeOrder(emptyList(), now))
    }

    @Test
    fun aListenFromAWrongClockGoesToItsPlace() {
        assertEquals(listOf(1_000L, now - 20, now - 10), starts(listOf(listen(now - 20), listen(1_000), listen(now - 10))))
    }

    @Test
    fun listensDatedAfterNowAreLeftOutOnceTheClockIsRight() {
        assertEquals(listOf(now - 20, now - 10), starts(listOf(listen(now - 20), listen(now + 500), listen(now - 10))))
        // Most of the log lies ahead: it is the clock now that is behind, and nothing is dropped.
        assertEquals(listOf(now + 400, now + 500), starts(listOf(listen(now + 500), listen(now + 400))))
        assertEquals(listOf(now - 10, now + 400, now + 500), starts(listOf(listen(now + 400), listen(now + 500), listen(now - 10))))
    }

    @Test
    fun theHistorySmartReadsIsInStartOrderWithTheSeedLast() = runTest {
        // Written order, newest last: the middle one was recovered after a crash.
        val written = listOf(listen(now - 20), listen(1_000), listen(now - 10))
        val history = object : ListeningHistory {
            override suspend fun record(event: ListenEvent) = Unit
            override suspend fun replace(events: List<ListenEvent>) = Unit
            override suspend fun clear() = Unit
            override suspend fun stats(): Map<TrackId, TrackStats> = emptyMap()
            override suspend fun recentEvents(limit: Int): List<ListenEvent> = written.asReversed().take(limit)
        }
        val read = smartHistoryFor(history, TrackDescriptor(TrackId("seed"))) { now }
        assertEquals(listOf(1_000L, now - 20, now - 10, now), read.map { it.startedAtMs })
        assertEquals(TrackId("seed"), read.last().trackId)
    }
}
