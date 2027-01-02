/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart.chain

import io.github.nikitasud.latentjam.smart.AUDIO_EMBEDDING_DIM
import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.math.PI
import kotlin.math.cos
import kotlin.math.sin
import kotlin.random.Random
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue

class ExactOpeningTest {
    private val gain = 1e-6f

    private class Edges(n: Int) {
        val cost = Array(n) { FloatArray(n) { 1f } }
        val audio = Array(n) { FloatArray(n) { 0.5f } }
        val shared = Array(n) { BooleanArray(n) }

        fun set(a: Int, b: Int, distance: Float, cosine: Float = 0.5f, repeat: Boolean = false) {
            cost[a][b] = distance
            cost[b][a] = distance
            audio[a][b] = cosine
            audio[b][a] = cosine
            shared[a][b] = repeat
            shared[b][a] = repeat
        }

        fun price(path: List<Int>) = path.zipWithNext().sumOf { (a, b) -> cost[a][b].toDouble() }
        fun worst(path: List<Int>) = path.zipWithNext().minOf { (a, b) -> audio[a][b] }
        fun repeats(path: List<Int>) = path.zipWithNext().count { (a, b) -> shared[a][b] }
    }

    private fun improve(data: Edges, route: List<Int>): List<Int> = route.toMutableList().also {
        ExactOpening.improve(it, data.cost, data.audio, data.shared, gain)
    }

    private fun feasible(data: Edges, before: List<Int>, after: List<Int>): Boolean =
        listOf(before.lastIndex, before.size).all { length ->
            val a = before.take(length)
            val b = after.take(length)
            data.price(a) - data.price(b) > gain &&
                data.worst(a) <= data.worst(b) && data.repeats(a) >= data.repeats(b)
        }

    @Test
    fun guardsAndTiesRetainTheIncumbent() {
        val before = listOf(0, 1, 2, 3)
        fun trial(change: Edges.() -> Unit): List<Int> {
            val graph = Edges(4)
            graph.set(0, 2, 0.5f)
            graph.set(1, 3, 0.5f)
            graph.change()
            return improve(graph, before)
        }
        assertEquals(listOf(0, 2, 1, 3), trial {})
        assertEquals(before, trial { set(0, 2, 1f) }) // no visible gain
        assertEquals(before, trial { set(1, 3, 1.5f) }) // tied total
        assertEquals(before, trial { set(0, 2, 1f - 5e-7f) })
        assertEquals(before, trial { set(1, 3, 0.5f, repeat = true) })
        assertEquals(before, trial { set(1, 3, 0.5f, cosine = -0.1f) })
        assertEquals(before, trial { set(0, 2, Float.NaN) })
        assertEquals(before, trial {
            set(2, 3, 1f, repeat = true)
            set(0, 2, 0.5f, repeat = true) // moving a repeat inside the ten is forbidden
        })
        assertEquals(before, trial {
            set(2, 3, 1f, cosine = -0.5f)
            set(0, 2, 0.5f, cosine = 0f) // unchanged overall floor, weaker prefix
        })
    }

    @Test
    fun nineMovableTracksHaveOneZeroCostOrder() {
        val graph = Edges(11)
        for (i in 1..10) graph.set(i - 1, i, 0f, repeat = true)
        for (i in 1..10) for (j in 0 until i - 1) graph.set(j, i, 1f, repeat = true)
        val before = listOf(0, 9, 2, 6, 8, 1, 3, 5, 4, 7, 10)
        val expected = (0..10).toList()
        assertEquals(expected, improve(graph, before))
        assertEquals(expected, improve(graph, expected))
    }

    @Test
    fun minimumAgreesWithExhaustiveEnumerationUnderBothSetsOfConstraints() {
        val random = Random(20261230)
        var improved = 0
        repeat(36) { sample ->
            val n = 4 + sample % 5
            val graph = Edges(n)
            for (i in 1 until n) for (j in 0 until i) {
                graph.set(i, j, random.nextInt(16) / 8f, random.nextInt(-4, 5) / 4f, random.nextBoolean())
            }
            val before = (0 until n).shuffled(random)
            val actual = improve(graph, before)
            assertEquals(before.first(), actual.first())
            assertEquals(before.last(), actual.last())
            assertEquals(before.sorted(), actual.sorted())
            assertEquals(actual, improve(graph, before))
            if (actual != before) {
                assertTrue(feasible(graph, before, actual))
                improved++
            }
            var best = graph.price(before)
            fun enumerate(prefix: List<Int>, remaining: List<Int>) {
                if (remaining.isEmpty()) {
                    val candidate = prefix + before.last()
                    if (feasible(graph, before, candidate)) best = minOf(best, graph.price(candidate))
                } else {
                    for (v in remaining) enumerate(prefix + v, remaining - v)
                }
            }
            enumerate(listOf(before.first()), before.drop(1).dropLast(1))
            assertEquals(best, graph.price(actual))
        }
        assertTrue(improved > 0)
    }

    @Test
    fun openingExtendsTwoOptOnlyForItsExplicitWindow() {
        val snapshot = requireNotNull(SmartSnapshot.build((0 until 31).map { row ->
            val angle = 2 * PI * row / 31
            val vector = FloatArray(AUDIO_EMBEDDING_DIM)
            vector[0] = cos(angle).toFloat()
            vector[1] = sin(angle).toFloat()
            val credit = if (row == 25) 0 else row
            SmartTrack(
                id = TrackId(row.toString()), audio = vector,
                meta = TrackMeta(
                    "Song $row", "Artist $credit", null, null, null,
                    artistSet = listOf("artist$credit"),
                ),
            )
        }))
        fun price(path: List<Int>) = path.zipWithNext().sumOf { (a, b) ->
            val d = 1f - snapshot.centeredCosine(a, b).coerceIn(-1f, 1f)
            (d * d).toDouble()
        }
        fun weakest(path: List<Int>) = path.zipWithNext().minOf { (a, b) ->
            snapshot.centeredCosine(a, b)
        }
        fun repeats(path: List<Int>) = path.zipWithNext().count { (a, b) ->
            snapshot.tracks[a].meta.sharesArtistWith(snapshot.tracks[b].meta)
        }
        fun verify(rows: List<Int>, incumbent: List<Int>, active: Boolean, penalty: Float = 0f) {
            val bridge = JourneySequencer.order(snapshot, rows, sameArtistCost = penalty)
            val exact = JourneySequencer.orderOpening(snapshot, rows, penalty)
            assertEquals(incumbent, bridge)
            assertEquals(bridge, JourneySequencer.order(snapshot, rows, sameArtistCost = penalty))
            assertEquals(exact, JourneySequencer.orderOpening(snapshot, rows, penalty))
            if (!active) {
                assertEquals(bridge, exact)
                return
            }
            assertEquals(bridge.first(), exact.first())
            assertEquals(bridge.last(), exact.last())
            assertEquals(bridge.sorted(), exact.sorted())
            if (rows.size == 10) assertEquals(listOf(25, 19, 21, 26, 0, 3, 4, 7, 10, 15), exact)
            // The absent descriptors make price the audio term. Fewer repeats can only
            // increase the gain once the non-negative artist penalty is added.
            for (length in listOf(rows.lastIndex, rows.size)) {
                val a = bridge.take(length)
                val b = exact.take(length)
                assertTrue(price(a) - price(b) > 0.1)
                assertTrue(weakest(b) >= weakest(a))
                assertTrue(repeats(b) <= repeats(a))
                if (rows.size == 10) {
                    assertTrue(weakest(b) - weakest(a) > 0.2f)
                    assertEquals(1, repeats(a))
                    assertEquals(0, repeats(b))
                }
            }
        }
        val ten = listOf(25, 0, 4, 7, 26, 10, 3, 19, 21, 15)
        val ordinary = listOf(25, 0, 4, 10, 7, 3, 26, 21, 19, 15)
        verify(ten, ordinary, active = true)
        verify(ten, ordinary, active = true, penalty = 0.125f)
        verify(
            listOf(28, 3, 17, 16, 9, 0, 22, 5, 1, 20, 18),
            listOf(28, 1, 5, 9, 3, 0, 22, 20, 17, 16, 18),
            active = true,
        )
        // This nine-row fixture has a better exact path, so the fallback check
        // would fail if the dispatch were accidentally extended down to nine.
        verify(
            listOf(3, 29, 30, 9, 4, 16, 26, 25, 23),
            listOf(3, 29, 30, 4, 9, 16, 25, 26, 23),
            active = false,
        )
    }
}
