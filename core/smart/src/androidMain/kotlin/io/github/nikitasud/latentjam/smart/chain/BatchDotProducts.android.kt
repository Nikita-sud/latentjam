/* Copyright (c) 2026 LatentJam Project; SPDX-License-Identifier: Apache-2.0 */
package io.github.nikitasud.latentjam.smart.chain

import io.github.nikitasud.latentjam.smart.MappedHalfRowStore
import io.github.nikitasud.latentjam.smart.StoredVectorRow
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.ShortBuffer
import java.util.IdentityHashMap

internal object AndroidBatchDotProducts : BatchDotProducts {
    private val available by lazy { runCatching { System.loadLibrary("lj_infer") }.isSuccess }

    override fun compute(
        matrix: FloatArray, dim: Int, query: FloatArray, offset: Int,
        rows: IntArray, count: Int, out: FloatArray,
    ): Boolean {
        if (!available) return false
        require(dim > 0 && offset >= 0 && offset <= query.size - dim)
        require(count in 0..rows.size && matrix.size % dim == 0)
        require(out !== matrix && out !== query)
        val size = matrix.size / dim
        for (i in 0 until count) require(rows[i] in 0 until size && rows[i] < out.size)
        if (count == 0) return true
        return nativeCompute(matrix, dim, query, offset, rows, count, out)
    }

    private external fun nativeCompute(
        matrix: FloatArray, dim: Int, query: FloatArray, offset: Int,
        rows: IntArray, count: Int, out: FloatArray,
    ): Boolean

    private val supportsHub by lazy {
        available && try { nativeHasHub() } catch (_: UnsatisfiedLinkError) { false }
    }

    // The ARM64 kernel amortises its checks and JNI crossing in one full block for wide vectors.
    override fun minBatchRows(dim: Int): Int = if (dim >= 384 && supportsHub) CentredRows.BLOCK else 2_048

    override fun halfRows(vectors: Array<out StoredVectorRow?>, scales: FloatArray, dim: Int): HalfRowDots? {
        if (dim != 384 || vectors.size < MIN_HALF_ROWS || !supportsHub || scales.size != vectors.size) return null
        // Rows may have been removed, reordered or compacted. Index the exact backing buffers by
        // identity (ShortBuffer.equals compares contents), never assume consecutive physical rows.
        val slots = IdentityHashMap<ShortBuffer, Int>()
        val segments = ArrayList<ShortBuffer>()
        val locations = IntArray(vectors.size)
        for (i in vectors.indices) {
            val row = vectors[i] as? MappedHalfRowStore.MappedHalfRow ?: return null
            val buffer = row.segment
            if (row.size != dim || row.offset !in 0..0xffffff || row.offset > buffer.limit() - dim) return null
            val slot = slots[buffer] ?: run {
                if (segments.size >= 256 || !buffer.isDirect || buffer.order() != ByteOrder.nativeOrder()) return null
                val index = segments.size
                slots[buffer] = index
                segments.add(buffer)
                index
            }
            locations[i] = (slot shl 24) or row.offset
        }
        return MappedDots(segments.toTypedArray(), locations, scales)
    }

    private const val MIN_HALF_ROWS = 128

    private class MappedDots(
        private val segments: Array<ShortBuffer>,
        private val locations: IntArray,
        private val raw: FloatArray,
    ) : HalfRowDots {
        override fun compute(
            query: FloatArray, offset: Int, rows: IntArray, count: Int, out: FloatArray,
            mean: FloatArray?, centeredScales: FloatArray?,
        ): Boolean {
            if (count < MIN_HALF_ROWS || count > rows.size || query === out || mean === out) return false
            if ((mean == null) != (centeredScales == null)) return false
            val block = minOf(count, 256)
            val refs = IntArray(block)
            val weights = FloatArray(2 * block)
            val result = FloatArray(block)
            var start = 0
            while (start < count) {
                val n = minOf(block, count - start)
                for (j in 0 until n) {
                    val id = rows[start + j]
                    refs[j] = locations[id]
                    weights[j * 2] = raw[id]
                    weights[j * 2 + 1] = centeredScales?.get(id) ?: 1f
                }
                val success = try {
                    nativeHalfDots(segments, refs, weights, query, offset, mean, result, n)
                } catch (_: UnsatisfiedLinkError) {
                    return false
                }
                if (!success) return false
                for (j in 0 until n) out[rows[start + j]] = result[j]
                start += n
            }
            return true
        }
    }

    private external fun nativeHalfDots(
        segments: Array<ShortBuffer>, locations: IntArray, scales: FloatArray, query: FloatArray,
        offset: Int, mean: FloatArray?, output: FloatArray, count: Int,
    ): Boolean

    override fun packedHub(dim: Int, candidates: Int, anchors: IntArray?, k: Int): PackedHub? {
        // Stay with mapped scratch on a tight heap. The largest packed pass has 1.5 MiB of
        // anchors and one 12 KiB packing tile, independent of library size.
        if (dim !in 1..384 || candidates !in 8..1024 || k !in 1..10 || k >= candidates || !supportsHub) return null
        val runtime = Runtime.getRuntime()
        if (runtime.maxMemory() - runtime.totalMemory() + runtime.freeMemory() < 8L * 1024 * 1024) return null
        return try {
            Packed(dim, anchors ?: IntArray(candidates) { it }, k)
        } catch (_: OutOfMemoryError) {
            null
        }
    }

    // Same groups as lj-smart-kernels::transpose_anchors. Store no second copy of the
    // anchors. Absolute reads from the packed buffer also support the per-anchor fallback.
    private class Packed(private val dim: Int, private val ids: IntArray, private val k: Int) : PackedHub {
        private val tile = FloatArray(8 * dim)
        private val bytes = ByteBuffer.allocateDirect(((ids.size + 7) / 8) * tile.size * Float.SIZE_BYTES)
            .order(ByteOrder.nativeOrder())
        private val groups = bytes.asFloatBuffer()
        private var size = 0

        override fun add(row: FloatArray) {
            check(size < ids.size && row.size == dim)
            val lane = size++ % 8
            for (d in 0 until dim) tile[d * 8 + lane] = row[d]
            if (lane == 7 || size == ids.size) {
                if (lane != 7) for (d in 0 until dim) tile.fill(0f, d * 8 + lane + 1, (d + 1) * 8)
                groups.put(tile)
            }
        }

        override fun copyAnchor(c: Int, out: FloatArray) {
            val base = c / 8 * tile.size + c % 8
            for (d in 0 until dim) out[d] = groups.get(base + d * 8)
        }

        override fun score(rows: FloatArray, start: Int, count: Int, penalty: FloatArray): Boolean {
            check(size == ids.size)
            return nativeHub(bytes, ids, dim, rows, start, count, k, penalty)
        }
    }

    private external fun nativeHasHub(): Boolean
    private external fun nativeHub(
        packed: ByteBuffer, ids: IntArray, dim: Int, rows: FloatArray, start: Int,
        count: Int, k: Int, output: FloatArray,
    ): Boolean
}
