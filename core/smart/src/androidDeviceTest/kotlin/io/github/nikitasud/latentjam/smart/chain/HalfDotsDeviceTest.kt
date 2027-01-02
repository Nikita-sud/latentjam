// Copyright (c) 2026 LatentJam Project. SPDX-License-Identifier: Apache-2.0
package io.github.nikitasud.latentjam.smart.chain

import android.os.Build
import androidx.test.platform.app.InstrumentationRegistry
import io.github.nikitasud.latentjam.smart.ArrayVectorRow
import io.github.nikitasud.latentjam.smart.MappedHalfRowStore
import io.github.nikitasud.latentjam.smart.StoredVectorRow
import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.random.Random
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.Test

class HalfDotsDeviceTest {
    private val dim = SmartSnapshot.AUDIO_DIM

    @Test
    fun mappedAudioMatchesEveryScoreAndPlan() {
        assumeTrue(Build.SUPPORTED_ABIS.firstOrNull() == "arm64-v8a")
        assertEquals(256, AndroidBatchDotProducts.minBatchRows(dim))
        assertEquals(2_048, AndroidBatchDotProducts.minBatchRows(16))
        val random = Random(583)
        val dir = InstrumentationRegistry.getInstrumentation().targetContext.cacheDir
        val store = MappedHalfRowStore(dim, dir, "dots")
        val n = 1204
        try {
            repeat(2 * n) {
                store.append(FloatArray(dim) { d ->
                    when (d % 13) {
                        2 -> -0.0f
                        3 -> 0.00000006f
                        else -> random.nextFloat() - 0.5f
                    }
                })
            }
        } finally {
            store.seal()
        }
        // Neither the snapshot nor a query has storage order. Straddle mapping boundaries.
        val ix = (0 until 2 * n).shuffled(random)
        val vectors = Array(n) { store.row(ix[it]) }
        val scales = FloatArray(n) { random.nextFloat() + 0.1f }
        val centre = FloatArray(n) { random.nextFloat() + 0.2f }
        val mean = FloatArray(dim) { random.nextFloat() - 0.5f }
        val query = FloatArray(dim + 7) { random.nextFloat() - 0.5f }
        val ids = (0 until n).shuffled(random).toIntArray()
        val kernel = checkNotNull(AndroidBatchDotProducts.halfRows(vectors, scales, dim))
        // Replacing the store must not retarget rows held by a concurrent snapshot.
        store.compact(intArrayOf(8, 7, 6))
        store.clear()
        store.seal()
        val raw = ScaledRows(vectors, scales, dim)
        val centred = RecomputedCentredRows(raw, mean, centre, null)
        for (count in listOf(128, 255, 256, 257, 511, 514, n)) {
            for (subtract in listOf(true, false)) {
                val result = FloatArray(n) { -123.1f }
                val expected = result.copyOf()
                if (subtract) {
                    val q = query.copyOfRange(7, dim + 7)
                    repeat(count) { expected[ids[it]] = centred.dotWith(q, ids[it]) }
                } else {
                    raw.dots(query, 7, ids, count, expected)
                }
                assertTrue(kernel.compute(query, 7, ids, count, result,
                    if (subtract) mean else null, if (subtract) centre else null))
                assertArrayEquals(expected.bits(), result.bits())
            }
        }
        val mixed = Array<StoredVectorRow?>(n) { vectors[it] }
        mixed[17] = ArrayVectorRow(FloatArray(dim))
        assertNull(AndroidBatchDotProducts.halfRows(mixed, scales, dim))
        val tracks = vectors.mapIndexed { i, row ->
            SmartTrack(TrackId(i.toString()), row, meta = TrackMeta("T$i", "A${i % 28}", null, null, null))
        }
        val heap = MatrixCentredRows(FloatArray(n * dim) { random.nextFloat() - 0.5f }, dim)
        for (count in listOf(255, 256, 257, n)) {
            val expected = FloatArray(n) { -2f }
            val actual = expected.copyOf()
            heap.dots(7, ids, count, expected, null)
            heap.dots(7, ids, count, actual, AndroidBatchDotProducts)
            assertArrayEquals(expected.bits(), actual.bits())
        }
        val base = checkNotNull(SmartSnapshot.build(tracks, BatchDotProducts.Portable))
        val fast = checkNotNull(SmartSnapshot.build(tracks, AndroidBatchDotProducts))
        assertNotNull(fast.rawAudio.halfDots)
        val order = listOf(0, 824, n - 1)
        for (seed in order) {
            assertArrayEquals(base.centeredCosines(seed).bits(), fast.centeredCosines(seed).bits())
            fun plan(snapshot: SmartSnapshot) = SmartChain(snapshot, null).build(tracks[seed].id, 12, FloatArray(5))
            val previous = plan(base)
            val current = plan(fast)
            assertEquals(12, previous.rows.size)
            assertEquals(previous.pool, current.pool)
            assertEquals(previous.rows, current.rows)
        }
        // Opt-in interleaved timing, including reads of mapped rows, JNI and the new result array.
        if (InstrumentationRegistry.getArguments().getString("halfBenchmark") == "1") {
            val plans = Array(2) { DoubleArray(9) }
            for (i in 0 until 12) {
                val id = tracks[(37 * i) % n].id
                var checked: List<Int>? = null
                for (j in 0..1) {
                    val mode = (i + j) and 1
                    val s = if (mode == 0) base else fast
                    val start = System.nanoTime()
                    val plan = SmartChain(s, null).build(id, 12, FloatArray(5))
                    if (i >= 3) plans[mode][i - 3] = (System.nanoTime() - start) / 1e6
                    if (checked != null) assertEquals(checked, plan.rows)
                    checked = plan.rows
                }
            }
            println("LJ_PLAN tracks=$n portable_ms=${plans[0].sorted()[4]} fast_ms=${plans[1].sorted()[4]}")
            val ms = Array(2) { DoubleArray(15) }
            for (i in 0 until 20) for (j in 0..1) {
                val mode = (i + j) and 1
                val s = if (mode == 0) base else fast
                val start = System.nanoTime()
                val y = s.centeredCosines(i * 5)
                if (i >= 5) ms[mode][i - 5] = (System.nanoTime() - start) / 1e6
                assertTrue(y[i * 5] > 0.99f)
            }
            println("LJ_HALF tracks=$n portable_ms=${ms[0].sorted()[7]} fast_ms=${ms[1].sorted()[7]}")
        }
    }

    private fun FloatArray.bits() = IntArray(size) { this[it].toRawBits() }
}
