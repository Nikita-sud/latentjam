/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart.chain

import io.github.nikitasud.latentjam.smart.SmartHistoryEvent
import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.random.Random
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNotNull
import kotlin.test.assertSame
import kotlin.test.assertTrue

class ArrangeTest {
    private val now = 1_800_000_000_000L
    private val minute = 60_000L
    private val random = Random(7)
    private val tracks = List(40) { i ->
        SmartTrack(
            id = TrackId("song$i"),
            audio = FloatArray(SmartSnapshot.AUDIO_DIM) { if (it < 10) random.nextFloat() - 0.5f else 0f },
            text = FloatArray(SmartSnapshot.TEXT_DIM).also { it[i] = 1f },
            meta = TrackMeta("Track $i", "Artist ${i % 9}", null, "Jazz", 2010),
        )
    }
    private val snapshot = assertNotNull(SmartSnapshot.build(tracks))
    private val profiles = tracks.associate { it.id to FloatArray(27) { random.nextFloat() } }

    private fun event(row: Int, minutesAgo: Long, skip: Boolean = false) =
        SmartHistoryEvent(TrackId("song$row"), now - minutesAgo * minute, if (skip) 0f else 1f, !skip, skip)

    /** Prefix 1: the last listen is long ago. 2: one just ended. 5: the listener has just skipped one. */
    private val histories = mapOf(
        1 to listOf(event(30, 300), event(0, 0)),
        2 to listOf(event(30, 5), event(0, 0)),
        5 to listOf(event(30, 5, skip = true), event(0, 0)),
    )

    @Test
    fun onlyTheUnprotectedPlacesOfTheFirstTenChange() {
        var moved = 0
        for ((prefix, history) in histories) {
            assertEquals(prefix, ListeningContext.protectedCount(history))
            repeat(20) { round ->
                for (size in listOf(11, 12, 24)) {
                    val base = (1 until tracks.size).shuffled(Random(round)).take(size)
                    val out = Arrange.apply(snapshot, base, history) { profiles[it] }
                    assertEquals(base.take(prefix), out.take(prefix))
                    assertEquals(base.drop(10), out.drop(10))
                    assertEquals(base.toSet(), out.toSet())
                    assertEquals(base.size, out.size)
                    assertEquals(out, Arrange.apply(snapshot, base, history) { profiles[it] })
                    if (out != base) moved++
                }
            }
        }
        assertTrue(moved > 0)
    }

    @Test
    fun aShortPlanOrAMissingProfileLeavesTheOrder() {
        val history = histories.getValue(1)
        val base = (1..12).toList()
        for (size in 0..10) assertSame(base, base.also { b ->
            val short = b.take(size)
            assertSame(short, Arrange.apply(snapshot, short, history) { profiles[it] })
        })
        assertSame(base, Arrange.apply(snapshot, base, emptyList()) { profiles[it] })
        for (gap in 0..10) {
            val without = tracks[base[gap]].id
            assertSame(base, Arrange.apply(snapshot, base, history) { id -> profiles[id].takeIf { id != without } })
        }
        // The twelfth track needs none.
        val last = tracks[base[11]].id
        assertEquals(
            Arrange.apply(snapshot, base, history) { profiles[it] },
            Arrange.apply(snapshot, base, history) { id -> profiles[id].takeIf { id != last } },
        )
    }

    /** A song that earlier sessions played to the end after the same seed moves ahead of one they skipped. */
    @Test
    fun earlierSessionsDecideBetweenTheSongsOfTheOpening() {
        val day = 24 * 60L
        val base = (1..12).toList()
        val history = (1..3).flatMap { d ->
            listOf(event(0, d * day), event(4, d * day - 4), event(3, d * day - 8, skip = true))
        }.sortedBy { it.startedAtMs } + event(0, 0)
        val out = SessionOrder.apply(snapshot, base, history)
        assertTrue(out.indexOf(4) < out.indexOf(3), "$out")
        assertEquals(base.toSet(), out.toSet())
        assertEquals(base.drop(10), out.drop(10))
        assertEquals(base.first(), out.first())
        // Out of start order, or with nothing before the seed, it reads nothing.
        assertSame(base, SessionOrder.apply(snapshot, base, history.reversed()))
        assertSame(base, SessionOrder.apply(snapshot, base, listOf(event(0, 0))))
    }

    @Test
    fun theSearchFindsTheSmoothPathAndKeepsTheSmoothOne() {
        // Eleven points on a line: in order every step is 1, the shuffled path jumps.
        fun line(order: List<Int>) = DoubleArray(121) { kotlin.math.abs(order[it / 11] - order[it % 11]).toDouble() }
        val smooth = (0..10).toList()
        val same = IntArray(11) { it }
        val none = IntArray(121)
        assertEquals(smooth, BlockSearch(same, 1, line(smooth), line(smooth), none).solve().toList())
        // Places 2 to 5 and 6 to 10 are two blocks; each is put right by itself.
        val mixed = listOf(0, 3, 1, 4, 2, 9, 5, 7, 6, 8, 10)
        val route = BlockSearch(same, 1, line(mixed), line(mixed), none).solve()
        assertEquals(smooth, route.map { mixed[it] })
        for (prefix in listOf(2, 5)) {
            val kept = BlockSearch(same, prefix, line(mixed), line(mixed), none).solve()
            assertEquals(same.take(prefix), kept.take(prefix))
            assertEquals(same.toSet(), kept.toSet())
            assertEquals(10, kept.last())
        }
    }
}
