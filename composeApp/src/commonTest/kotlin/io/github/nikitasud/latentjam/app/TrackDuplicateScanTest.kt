/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.library.tags.TrackRecordingIds
import io.github.nikitasud.latentjam.smart.ArrayVectorRow
import io.github.nikitasud.latentjam.smart.HalfFloat
import io.github.nikitasud.latentjam.smart.StoredVectorRow
import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.random.Random
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue

/** The scan reads the index's rows in place: the answers of the one that held them all, without holding them. */
internal class TrackDuplicateScanTest {

    private class Library(
        val vectors: Map<TrackId, FloatArray>,
        val durations: Map<TrackId, Long?>,
        val evidence: Map<TrackId, DuplicateEvidence>,
        val dismissed: DuplicateExclusions,
    )

    /**
     * Clusters whose pairs lie around both thresholds and whose lengths lie around every tolerance; rows as the index
     * stores them, some not at unit length, of no direction or of another size.
     */
    private fun library(seed: Int, size: Int, unknownLengths: Double): Library {
        val random = Random(seed)
        val dimensions = 61
        val centres = List(size / 12) { FloatArray(dimensions) { random.nextFloat() - 0.5f } }
        val lengths = LongArray(centres.size) { 150_000L + random.nextLong(120_000L) }
        val vectors = LinkedHashMap<TrackId, FloatArray>()
        val durations = HashMap<TrackId, Long?>()
        val evidence = HashMap<TrackId, DuplicateEvidence>()
        for (index in (0 until size).shuffled(random)) {
            val id = TrackId("t$index")
            val cluster = random.nextInt(centres.size)
            val spread = 0.02f + random.nextFloat() * 0.2f
            val row = FloatArray(dimensions) { centres[cluster][it] + spread * (random.nextFloat() - 0.5f) }
            val norm = kotlin.math.sqrt(row.sumOf { it.toDouble() * it }).toFloat()
            vectors[id] = when (random.nextInt(40)) {
                0 -> FloatArray(dimensions)
                1 -> row.copyOf(dimensions - 1)
                2 -> row
                3 -> FloatArray(dimensions) { Float.NaN }
                else -> FloatArray(dimensions) { HalfFloat.round(row[it] / norm) }
            }
            durations[id] = when {
                random.nextDouble() < unknownLengths -> if (random.nextBoolean()) null else 0L
                else -> lengths[cluster] + random.nextLong(-9_000L, 9_000L)
            }
            if (random.nextInt(3) == 0) {
                evidence[id] = DuplicateEvidence(
                    soundMs = if (random.nextBoolean()) lengths[cluster] + random.nextLong(3_000L) else null,
                    ids = if (random.nextBoolean()) TrackRecordingIds("recording $cluster", setOf("isrc")) else null,
                )
            }
        }
        val dismissed = List(20) { List(3) { TrackId("t${random.nextInt(size)}") }.distinct() }
        return Library(vectors, durations, evidence, DuplicateExclusions(dismissed))
    }

    @Test
    fun rowsReadInPlaceGiveExactlyTheGroupsAndUndecidedPairsOfVectorsHeldAtOnce() {
        val libraries = listOf(
            library(seed = 1, size = 2 * DUPLICATE_BLOCK_ROWS + 77, unknownLengths = 0.05),
            library(seed = 2, size = 2 * DUPLICATE_BLOCK_ROWS, unknownLengths = 0.0),
            library(seed = 3, size = DUPLICATE_BLOCK_ROWS + 1, unknownLengths = 1.0),
            library(seed = 4, size = 200, unknownLengths = 0.3),
        )
        for ((number, library) in libraries.withIndex()) {
            for (evidence in listOf(emptyMap(), library.evidence)) {
                for (maxUndecided in listOf(0, 25, MAX_UNDECIDED_DUPLICATE_PAIRS)) {
                    val expected = heldVectorsScan(
                        vectors = library.vectors,
                        durationsMs = library.durations,
                        dismissed = library.dismissed,
                        evidence = evidence,
                        maxUndecided = maxUndecided,
                    )
                    val found = scanAudioDuplicates(
                        vectors = library.vectors.mapValues { ArrayVectorRow(it.value) },
                        durationsMs = library.durations,
                        dismissed = library.dismissed,
                        evidence = evidence,
                        maxUndecided = maxUndecided,
                    )
                    assertTrue(expected.groups.size > 10, "library $number holds groups")
                    assertTrue(maxUndecided == 0 || expected.undecided.size >= 25, "library $number leaves pairs undecided")
                    assertEquals(expected.groups, found.groups, "library $number")
                    assertEquals(expected.undecided, found.undecided, "library $number")
                }
            }
        }
    }

    /** A row that counts the arrays rows are copied into. */
    private class CountedRow(private val values: FloatArray, private val arrays: MutableList<FloatArray>) : StoredVectorRow {
        override val size: Int get() = values.size
        override fun get(d: Int): Float = values[d]
        override fun copyInto(out: FloatArray, offset: Int) {
            if (arrays.none { it === out }) arrays += out
            values.copyInto(out, offset)
        }
    }

    @Test
    fun aLargeLibraryIsScannedWithOneBlockOfItsVectorsHeld() {
        val random = Random(5)
        val arrays = ArrayList<FloatArray>()
        val rows = (0 until 5_000).associate { index ->
            TrackId("t$index") to CountedRow(FloatArray(8) { random.nextFloat() - 0.5f }, arrays)
        }
        val durations = rows.keys.associateWith { 100_000L + random.nextLong(300_000L) }

        scanAudioDuplicates(vectors = rows, durationsMs = durations)

        assertTrue(arrays.size <= DUPLICATE_BLOCK_ROWS + 1, "${arrays.size} vectors were held for ${rows.size} tracks")
    }
}
