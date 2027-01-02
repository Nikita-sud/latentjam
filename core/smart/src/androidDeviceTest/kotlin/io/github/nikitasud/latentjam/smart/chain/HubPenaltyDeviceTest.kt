/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart.chain

import android.os.Build
import androidx.test.platform.app.InstrumentationRegistry
import io.github.nikitasud.latentjam.smart.MappedRowStore
import io.github.nikitasud.latentjam.smart.RowStoreFactory
import kotlin.random.Random
import org.junit.Assert.assertArrayEquals
import org.junit.Assume.assumeTrue
import org.junit.Test

/** Compare packed, mapped and portable paths bit for bit, as they run on ART. */
class HubPenaltyDeviceTest {

    @Test
    fun packedHubMatchesOriginalKernelAcrossRaggedBlocksAndSampleBoundary() {
        assumeTrue(Build.SUPPORTED_ABIS.firstOrNull() == "arm64-v8a")
        val original = BatchDotProducts { m, dim, q, offset, rows, count, out ->
            AndroidBatchDotProducts.compute(m, dim, q, offset, rows, count, out)
        }
        val packed = object : BatchDotProducts {
            override fun packedHub(dim: Int, candidates: Int, anchors: IntArray?, k: Int): PackedHub =
                checkNotNull(AndroidBatchDotProducts.packedHub(dim, candidates, anchors, k))

            override fun compute(
                matrix: FloatArray, dim: Int, query: FloatArray, offset: Int,
                rows: IntArray, count: Int, out: FloatArray,
            ): Boolean = error("Packed kernel fell back during parity test")
        }
        val dim = SmartSnapshot.AUDIO_DIM
        val rng = Random(9235)
        for (n in listOf(798, 1024, 1025, 2047, 2048)) {
            val rows = MatrixCentredRows(FloatArray(n * dim) { rng.nextFloat() - 0.5f }, dim)
            val expected = SmartSnapshot.computeHubPenalty(rows, kernel = original)
            val result = SmartSnapshot.computeHubPenalty(rows, kernel = packed)
            assertArrayEquals("n=$n", expected.map(Float::toRawBits).toIntArray(), result.map(Float::toRawBits).toIntArray())
        }
    }

    @Test
    fun declinedPackedScoreRecoversTheOriginalAnchors() {
        assumeTrue(Build.SUPPORTED_ABIS.firstOrNull() == "arm64-v8a")
        val refusing = object : BatchDotProducts by BatchDotProducts.Portable {
            override fun packedHub(dim: Int, candidates: Int, anchors: IntArray?, k: Int): PackedHub {
                val packed = checkNotNull(AndroidBatchDotProducts.packedHub(dim, candidates, anchors, k))
                return object : PackedHub by packed {
                    override fun score(rows: FloatArray, start: Int, count: Int, penalty: FloatArray): Boolean = false
                }
            }
        }
        val rng = Random(12345)
        val rows = MatrixCentredRows(FloatArray(137 * 17) { rng.nextFloat() - 0.5f }, 17)
        val expected = SmartSnapshot.computeHubPenalty(rows, anchorLimit = 21)
        val result = SmartSnapshot.computeHubPenalty(rows, anchorLimit = 21, kernel = refusing)
        assertArrayEquals(expected.map(Float::toRawBits).toIntArray(), result.map(Float::toRawBits).toIntArray())
    }

    @Test
    fun nativeBlockedHubPenaltyMatchesTheScalarLoop() {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val n = 3_000
        val dim = SmartSnapshot.AUDIO_DIM
        val random = Random(20261020)
        val matrix = FloatArray(n * dim) { random.nextFloat() - 0.5f }
        val scratch = RowStoreFactory { d, name -> MappedRowStore.forIndex(context, d, name) }
        val actual = SmartSnapshot.computeHubPenalty(
            MatrixCentredRows(matrix, dim),
            scratch = scratch,
            kernel = BatchDotProducts { m, d, q, offset, rows, count, out ->
                AndroidBatchDotProducts.compute(m, d, q, offset, rows, count, out)
            },
        )
        assertArrayEquals(
            scalarHub(matrix, n, dim).map(Float::toRawBits).toIntArray(),
            actual.map(Float::toRawBits).toIntArray(),
        )
    }

    /** computeHubPenalty as it was before the blocks and the kernel. */
    private fun scalarHub(centered: FloatArray, n: Int, dim: Int): FloatArray {
        val limit = SmartSnapshot.HUB_ANCHOR_SAMPLE
        val perm = IntArray(n) { it }
        val rng = Random(0x1A7E47L)
        for (i in n - 1 downTo 1) {
            val j = rng.nextInt(i + 1)
            val tmp = perm[i]
            perm[i] = perm[j]
            perm[j] = tmp
        }
        val anchors = perm.copyOf(limit)
        val k = SmartSnapshot.HUB_TOPK
        val anchorRows = FloatArray(limit * dim)
        for (c in 0 until limit) centered.copyInto(anchorRows, c * dim, anchors[c] * dim, (anchors[c] + 1) * dim)
        val rowI = FloatArray(dim)
        val top = FloatArray(k)
        val penalty = FloatArray(n)
        for (i in 0 until n) {
            top.fill(Float.NEGATIVE_INFINITY)
            centered.copyInto(rowI, 0, i * dim, (i + 1) * dim)
            for (c in 0 until limit) {
                if (anchors[c] == i) continue
                var dot = 0f
                val baseJ = c * dim
                for (d in 0 until dim) dot += rowI[d] * anchorRows[baseJ + d]
                var minIdx = 0
                for (t in 1 until k) if (top[t] < top[minIdx]) minIdx = t
                if (dot > top[minIdx]) top[minIdx] = dot
            }
            var sum = 0f
            for (t in 0 until k) sum += top[t]
            penalty[i] = sum / k
        }
        var mean = 0f
        for (v in penalty) mean += v
        mean /= n
        for (i in 0 until n) penalty[i] -= mean
        return penalty
    }
}
