// SPDX-License-Identifier: Apache-2.0
package io.github.nikitasud.latentjam.smart.cluster

import kotlin.math.sqrt
import kotlin.random.Random
import org.junit.Test
import org.junit.Assert.*

/** JNI/packaging contracts only. This is not a normal-heap memory/performance benchmark. */
class MapNativeDeviceTest {
    @Test fun deterministicFiniteCoordinatesAndCooperativeCancellation() {
        val n = 80
        val dim = 7
        val rows = FloatArray(n * dim) { ((it * 19 % 101) - 50) / 50f }
        val first = FloatArray(n * 2)
        val second = FloatArray(n * 2)
        assertEquals(0, nativeMapEmbed(rows, n, dim, null, first, MapCancellation { true }))
        assertTrue(first.all(Float::isFinite))
        assertEquals(0, nativeMapEmbed(rows, n, dim, null, second, MapCancellation { true }))
        assertArrayEquals(first, second, 0f)
        for (stopAfter in listOf(0, 3, 95)) {
            var checks = 0
            val sentinel = FloatArray(n * 2) { 123f }
            assertEquals(1, nativeMapEmbed(rows, n, dim, first, sentinel,
                MapCancellation { checks++ < stopAfter }))
            assertTrue(sentinel.all { it == 123f })
        }
        assertEquals(2, nativeMapEmbed(FloatArray(3), n, dim, null, first, MapCancellation { true }))
    }

    @Test fun regionDistancesMatchFourSumOrderAcrossTileEdges() {
        val n = 131
        val random = Random(199)
        val active = MapCancellation { true }
        for (dim in listOf(33, 34, 35, 768)) {
            val rows = FloatArray(n * dim) { random.nextFloat() * 2f - 1f }
            // Duplicate and antipodal points check the two clamps.
            for (d in 0 until dim) {
                rows[dim + d] = rows[d]
                rows[2 * dim + d] = -rows[d]
            }
            val inv = DoubleArray(n) { i ->
                var norm2 = 0.0
                for (d in 0 until dim) norm2 += rows[i * dim + d].toDouble() * rows[i * dim + d]
                1.0 / sqrt(norm2)
            }
            val result = DoubleArray(n * (n - 1) / 2) { Double.NaN }
            val status = nativeRegionDistances(rows, n, dim, inv, result, active)
            if (System.getProperty("os.arch").orEmpty() !in setOf("aarch64", "arm64")) {
                assertEquals(3, status)
                return
            }
            assertEquals(0, status)
            var index = 0
            val sums = DoubleArray(4)
            for (i in 1 until n) for (j in 0 until i) {
                sums.fill(0.0)
                val full = dim - dim % 4
                for (d in 0 until full) sums[d % 4] += rows[i * dim + d].toDouble() * rows[j * dim + d]
                var dot = (sums[0] + sums[1]) + (sums[2] + sums[3])
                for (d in full until dim) dot += rows[i * dim + d].toDouble() * rows[j * dim + d]
                val expected = (1.0 - dot * (inv[i] * inv[j])).coerceIn(0.0, 2.0)
                assertEquals(expected.toBits(), result[index++].toBits())
            }
            var checks = 0
            assertEquals(1, nativeRegionDistances(rows, n, dim, inv, result, MapCancellation { ++checks < 4 }))
            assertEquals(4, checks)
            assertEquals(2, nativeRegionDistances(rows, n, dim, inv, DoubleArray(1), active))
        }
    }
}
