/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.history

import io.github.nikitasud.latentjam.smart.TrackId
import kotlinx.coroutines.test.runTest
import kotlin.test.Test
import kotlin.test.assertEquals

class FavoriteTimesTest {
    private class Memory(var lines: List<String> = emptyList()) : FavoriteTimeStore {
        override suspend fun read() = lines
        override suspend fun write(lines: List<String>) { this.lines = lines }
    }

    @Test
    fun heartsKeepTheirTimeAndReloadFromTheFile() = runTest {
        val store = Memory()
        val times = FavoriteTimes(store)
        times.update(listOf(TrackId("a"), TrackId("b|é")), emptyList(), 10)
        times.update(listOf(TrackId("c")), listOf(TrackId("a")), 20)
        assertEquals(mapOf(TrackId("b|é") to 10L, TrackId("c") to 20L), times.all())
        assertEquals(mapOf(TrackId("b|é") to 10L, TrackId("c") to 20L), FavoriteTimes(store).all())
        assertEquals(emptyMap(), FavoriteTimes(Memory(listOf("ft1|zz|1", "junk", "ft1|61|x"))).all())
    }

    @Test
    fun clearingForgetsEveryTimeInMemoryAndInTheFile() = runTest {
        val store = Memory()
        val times = FavoriteTimes(store)
        times.update(listOf(TrackId("a"), TrackId("b")), emptyList(), 10)
        times.clear()
        assertEquals(emptyMap(), times.all())
        assertEquals(emptyList(), store.lines)
        assertEquals(emptyMap(), FavoriteTimes(store).all())
        // A heart given after the clear is timed again.
        times.update(listOf(TrackId("c")), emptyList(), 30)
        assertEquals(mapOf(TrackId("c") to 30L), FavoriteTimes(store).all())
        // A file that could not be read is cleared all the same.
        val unread = FavoriteTimes(object : FavoriteTimeStore {
            override suspend fun read(): List<String> = error("unreadable")
            override suspend fun write(lines: List<String>) { store.lines = lines }
        })
        unread.clear()
        assertEquals(emptyList(), store.lines)
    }

    @Test
    fun aReadThatThrowsNeverWritesOverTheStoredTimes() = runTest {
        val good = Memory()
        FavoriteTimes(good).update(listOf(TrackId("a")), emptyList(), 10)
        val stored = good.lines
        var failReads = 1
        val store = object : FavoriteTimeStore {
            override suspend fun read(): List<String> = if (failReads-- > 0) throw OutOfMemoryError("simulated") else good.lines
            override suspend fun write(lines: List<String>) { good.lines = lines }
        }
        val times = FavoriteTimes(store)
        times.update(listOf(TrackId("b")), emptyList(), 20)
        assertEquals(stored, good.lines)
        times.update(listOf(TrackId("c")), emptyList(), 30)
        assertEquals(mapOf(TrackId("a") to 10L, TrackId("c") to 30L), FavoriteTimes(good).all())
    }

    @Test
    fun heartEventsRoundTripInTheSmartLog() {
        val e = SmartFavoriteEvent(7, "0011223344556677", true)
        assertEquals(e, SmartImpressionLog.parse(SmartImpressionLog.serialize(e)))
        assertEquals(e.copy(favourite = false), SmartImpressionLog.parse(SmartImpressionLog.serialize(e.copy(favourite = false))))
    }

    @Test
    fun movingAFavoritePreservesItsHeartTimestampAndKeepsTimelessHeartsTimeless() = runTest {
        val store = Memory()
        val times = FavoriteTimes(store)
        times.update(listOf(TrackId("old_timed")), emptyList(), 1_000L)

        // Move a timed favourite: observer update later sees added=[new_timed], removed=[old_timed] at t=9_999.
        times.move(listOf(TrackId("old_timed")), TrackId("new_timed"))
        times.update(listOf(TrackId("new_timed")), listOf(TrackId("old_timed")), 9_999L)
        assertEquals(mapOf(TrackId("new_timed") to 1_000L), times.all())
        assertEquals(mapOf(TrackId("new_timed") to 1_000L), FavoriteTimes(store).all())

        // Move a legacy timeless favourite (not in FavoriteTimes): observer update must not stamp it with nowMs.
        times.move(listOf(TrackId("old_timeless")), TrackId("new_timeless"))
        times.update(listOf(TrackId("new_timeless")), listOf(TrackId("old_timeless")), 9_999L)
        assertEquals(mapOf(TrackId("new_timed") to 1_000L), times.all())

        // If later unhearted and hearted anew, it gets the new timestamp normally.
        times.update(emptyList(), listOf(TrackId("new_timeless")), 10_000L)
        times.update(listOf(TrackId("new_timeless")), emptyList(), 12_345L)
        assertEquals(mapOf(TrackId("new_timed") to 1_000L, TrackId("new_timeless") to 12_345L), times.all())
    }

    @Test
    fun aLineThisBuildCannotReadStaysThroughEveryHeartUntilTheTimesAreCleared() = runTest {
        val later = "ft2|61|10|a field from the future"
        val store = Memory(listOf(later, "ft1|61|10", "", "damaged"))
        val times = FavoriteTimes(store)
        assertEquals(mapOf(TrackId("a") to 10L), times.all())

        times.update(listOf(TrackId("b")), listOf(TrackId("a")), 20)
        assertEquals(listOf("ft1|62|20", later, "damaged"), store.lines)
        times.move(listOf(TrackId("b")), TrackId("c"))
        assertEquals(listOf("ft1|63|20", later, "damaged"), store.lines)
        // The next launch reads and keeps the same.
        FavoriteTimes(store).update(emptyList(), listOf(TrackId("c")), 30)
        assertEquals(listOf(later, "damaged"), store.lines)

        times.clear()
        assertEquals(emptyList(), store.lines)
        times.update(listOf(TrackId("d")), emptyList(), 40)
        assertEquals(listOf("ft1|64|40"), store.lines)
    }
}
