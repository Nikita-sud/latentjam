/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart.text

/**
 * Byte-addressable LJX4 index (tools/research/pack_aliases_ljx4.py). The LJENT3 key is split
 * into a 16-bit directory index and a 24-bit suffix. Each entry packs that suffix with a 19-bit
 * reference. IDs below [limit] are singletons. Higher numbers index shared Elias-Fano lists.
 * All fields are little endian. Neither parsing nor lookup copies the mapped asset.
 */
internal class AliasReader private constructor(
    private val data: AssetBytes,
    private val keys: Int,
    private val lists: Int,
    private val limit: Int,
    private val offsets: Int,
    private val payload: Int,
) {
    /** Lookup takes bits 8..47 of the same hash as LJENT3. */
    fun lookup(key: Long): IntArray {
        if (key < 0 || key ushr 40 != 0L) return EMPTY
        val bucket = HEADER + 3 * (key ushr 24).toInt()
        var low = u24(data, bucket)
        var high = u24(data, bucket + 3)
        if (low > high || high > keys) return EMPTY
        val target = key.toInt() and MASK
        while (low < high) {
            val mid = (low + high) ushr 1
            val entry = entry(mid)
            val suffix = entry.toInt() and MASK
            when {
                suffix < target -> low = mid + 1
                suffix > target -> high = mid
                else -> {
                    val ref = (entry ushr 24).toInt()
                    if (ref < limit) return intArrayOf(ref)
                    if (ref - limit >= lists) return EMPTY
                    return decode(ref - limit)
                }
            }
        }
        return EMPTY
    }

    private fun entry(index: Int): Long {
        // Eight entries occupy 43 bytes. There are always three offset bytes after the last group.
        val bit = index * 43
        val start = RECORDS + (bit ushr 3)
        val word = u24(data, start).toLong() or (u24(data, start + 3).toLong() shl 24) or
            ((data[start + 6].toLong() and 255L) shl 48)
        return (word ushr (bit and 7)) and ((1L shl 43) - 1)
    }

    private fun decode(index: Int): IntArray {
        val first = payload + u24(data, offsets + index * 3)
        val end = payload + u24(data, offsets + index * 3 + 3)
        if (end !in (first + 3)..data.size) return EMPTY
        val count = (data[first].toInt() and 255) or ((data[first + 1].toInt() and 255) shl 8)
        if (count !in 2..limit) return EMPTY
        val width = 31 - (limit / count).countLeadingZeroBits()
        // All low fields precede the one-bit positions of the high parts. The final one
        // cannot fall beyond the largest ID. Check both bounds before allocating or scanning.
        val lowBits = count * width
        val start = first + 2
        val maxHigh = (limit - 1) ushr width
        val maxBits = (end - start) * 8
        if (maxBits < lowBits + count || maxBits > lowBits + count + maxHigh + 7) return EMPTY
        val ids = IntArray(count)
        var upper = lowBits
        var previous = -1
        for (i in 0 until count) {
            while (upper < maxBits && ((data[start + (upper ushr 3)].toInt() ushr (upper and 7)) and 1) == 0) upper++
            if (upper == maxBits) return EMPTY
            val high = upper - lowBits - i
            if (high > maxHigh) return EMPTY
            upper++
            val at = i * width
            var low = 0
            var shift = -(at and 7)
            var byte = start + (at ushr 3)
            while (shift < width) {
                val part = data[byte++].toInt() and 255
                low = low or if (shift < 0) part ushr -shift else part shl shift
                shift += 8
            }
            val id = (high shl width) or (low and ((1 shl width) - 1))
            if (id <= previous || id >= limit) return EMPTY
            ids[i] = id
            previous = id
        }
        // Canonical storage ends at the last one, padded to a whole byte with zeros.
        if (maxBits - upper >= 8) return EMPTY
        if (upper < maxBits && ((data[end - 1].toInt() and 255) ushr (upper and 7)) != 0) return EMPTY
        return ids
    }

    companion object {
        private val EMPTY = IntArray(0)
        private val MAGIC = "LJX4\u0000\u0000\u0000\u0000".encodeToByteArray()
        private const val HEADER = 24
        private const val BUCKETS = 1 shl 16
        private const val RECORDS = HEADER + 3 * (BUCKETS + 1)
        private const val MASK = (1 shl 24) - 1
        private const val REFERENCES = 1 shl 19

        private fun u24(bytes: AssetBytes, at: Int): Int =
            (bytes[at].toInt() and 255) or ((bytes[at + 1].toInt() and 255) shl 8) or
                ((bytes[at + 2].toInt() and 255) shl 16)

        private fun u32(bytes: AssetBytes, at: Int): Int =
            u24(bytes, at) or (bytes[at + 3].toInt() shl 24)

        /** Validate both directories once. List contents are checked only when used, as for LJENT3. */
        fun parse(bytes: AssetBytes): AliasReader? {
            if (bytes.size < RECORDS || !MAGIC.indices.all { bytes[it] == MAGIC[it] }) return null
            val keys = u32(bytes, 8)
            val lists = u32(bytes, 12)
            val limit = u32(bytes, 16)
            val size = u32(bytes, 20)
            // Caps keep the products and all subsequent indices within signed Int, including bit offsets.
            if (keys !in 1..1_500_000 || limit !in 1..REFERENCES || size !in 0..MASK) return null
            if (lists !in 0..minOf(keys, REFERENCES - limit)) return null
            val offsets = RECORDS + ((keys + 7) / 8) * 43
            val payload = offsets + (lists + 1) * 3
            if (payload + size != bytes.size || u24(bytes, HEADER) != 0 || u24(bytes, offsets) != 0) return null
            val reader = AliasReader(bytes, keys, lists, limit, offsets, payload)
            var start = 0
            for (bucket in 1..BUCKETS) {
                val end = u24(bytes, HEADER + bucket * 3)
                if (end < start || end > keys) return null
                var previous = -1
                for (index in start until end) {
                    val entry = reader.entry(index)
                    val suffix = entry.toInt() and MASK
                    if (suffix <= previous || (entry ushr 24) >= limit + lists) return null
                    previous = suffix
                }
                start = end
            }
            if (start != keys) return null
            var last = 0
            for (i in 1..lists) {
                val next = u24(bytes, offsets + 3 * i)
                if (next < last + 3 || next > size) return null
                last = next
            }
            return if (last == size) reader else null
        }
    }
}
