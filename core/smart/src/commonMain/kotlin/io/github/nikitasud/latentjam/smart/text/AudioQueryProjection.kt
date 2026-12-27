/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart.text

import kotlin.math.abs
import kotlin.math.ln
import kotlin.math.pow
import kotlin.math.sqrt

/** Read-only, thread-safe projection into the audio index. All scratch space is per query. */
public class AudioQueryProjection private constructor(
    private val factors: FloatArray,
    private val words: Words?,
) {
    /** Returns null for an invalid, non-unit or degenerate query. */
    public fun project(query: String, text: FloatArray): FloatArray? {
        if (text.size != DIM || text.any { !it.isFinite() }) return null
        var norm = 0.0
        for (x in text) norm += x.toDouble() * x
        if (abs(sqrt(norm) - 1.0) > 0.00101) return null
        // Row zero is a constant shift of all audio candidates, irrelevant to ranking.
        val centered = FloatArray(DIM) { text[it] - factors[DIM + it] }
        val result = FloatArray(DIM)
        for (j in 0 until RANK) {
            val src = (2 + j) * DIM
            val dst = src + RANK * DIM
            var dot = 0f
            for (i in 0 until DIM) dot += factors[src + i] * centered[i]
            for (i in 0 until DIM) result[i] += dot * factors[dst + i]
        }
        if (!normalize(result)) return null
        words?.mix(query, result)
        return if (words == null || normalize(result)) result else null
    }

    public companion object {
        private const val DIM = 384
        private const val RANK = 129
        private const val COUNT = 235

        /** The linear matrix is little-endian binary16. Optional LJQ1 stores signed byte rows. */
        public fun fromBytes(linear: ByteArray, extra: ByteArray? = null): AudioQueryProjection {
            require(linear.size == (2 + 2 * RANK) * DIM * 2)
            val matrix = FloatArray(linear.size / 2) { i ->
                val h = (linear[2 * i].toInt() and 255) or ((linear[2 * i + 1].toInt() and 255) shl 8)
                val exp = (h ushr 10) and 31
                val mantissa = h and 1023
                require(exp != 31) { "Non-finite matrix entry" }
                val value = if (exp == 0) mantissa / 16777216f
                    else Float.fromBits(((exp + 112) shl 23) or (mantissa shl 13))
                if (h < 32768) value else -value
            }
            return AudioQueryProjection(matrix, extra?.let { Words(it) })
        }

        private fun normalize(x: FloatArray): Boolean {
            var norm = 0.0
            for (v in x) norm += v.toDouble() * v
            if (!norm.isFinite() || norm <= 0.0) return false
            val length = sqrt(norm)
            for (i in x.indices) x[i] = (x[i] / length).toFloat()
            return true
        }

        // Every accepted character fits in 11 bits. A key uniquely packs 3, 4 or 5 characters.
        private fun grams(text: String): Set<Long> {
            val unique = HashSet<Long>()
            val s = text.lowercase().replace('ё', 'е')
            var start = 0
            for (end in 0..s.length) {
                if (end < s.length && (s[end] in 'a'..'z' || s[end] in 'а'..'я' || s[end] in '0'..'9')) continue
                if (end - start >= 2) {
                    var key = '^'.code.toLong()
                    for (i in start..end) {
                        val ch = if (i == end) '$' else s[i]
                        key = (key shl 11) or ch.code.toLong()
                        for (n in 3..minOf(5, i - start + 2)) {
                            unique.add(key and ((1L shl (11 * n)) - 1))
                        }
                    }
                }
                start = end + 1
            }
            return unique
        }
    }

    private class Words(data: ByteArray) {
        private val power: Double
        private val gate: Double
        private val blend: Double
        private val scales = FloatArray(COUNT)
        private val vectors = ByteArray(COUNT * DIM)
        private val concept: IntArray
        private val mass: DoubleArray
        private val keys: LongArray
        private val idf: DoubleArray
        private val offset: IntArray
        private val hits: IntArray

        init {
            var pos = 0
            fun int(): Int {
                require(data.size - pos >= 4)
                var bits = 0
                for (i in 0..3) bits = bits or ((data[pos++].toInt() and 255) shl (8 * i))
                return bits
            }
            fun number(): Float = Float.fromBits(int()).also { require(it.isFinite()) }
            require(int() == 0x31514a4c) { "Expected LJQ1" }
            power = number().toDouble()
            gate = number().toDouble()
            blend = number().toDouble()
            require(power > 0 && gate > 0 && blend in 0.0..1.0 && int() == COUNT)
            val ids = ArrayList<Int>()
            val postings = HashMap<Long, MutableList<Int>>()
            for (j in 0 until COUNT) {
                val scale = number()
                require(scale > 0 && (scale * 128f).isFinite() && data.size - pos >= DIM)
                scales[j] = scale
                data.copyInto(vectors, j * DIM, pos, pos + DIM)
                pos += DIM
                val length = int()
                require(length in 1..(data.size - pos))
                val names = data.decodeToString(pos, pos + length, throwOnInvalidSequence = true)
                pos += length
                require('\n' !in names && '\r' !in names)
                for (alias in names.split('|')) {
                    require(alias.isNotBlank())
                    for (g in grams(alias)) postings.getOrPut(g) { ArrayList() }.add(ids.size)
                    ids.add(j)
                }
            }
            require(pos == data.size)
            concept = ids.toIntArray()
            mass = DoubleArray(ids.size)
            keys = postings.keys.toLongArray().also { it.sort() }
            idf = DoubleArray(keys.size)
            offset = IntArray(keys.size + 1)
            hits = IntArray(postings.values.sumOf { it.size })
            for (k in keys.indices) {
                val list = postings.getValue(keys[k])
                val weight = ln((ids.size + 1.0) / (list.size + 1.0)).pow(1.45)
                idf[k] = weight
                var cursor = offset[k]
                for (row in list) {
                    mass[row] += weight
                    hits[cursor++] = row
                }
                offset[k + 1] = cursor
            }
            for (i in mass.indices) mass[i] = maxOf(1.0, mass[i])
        }

        /** Where [gram] stands in the sorted [keys], or -1. The library's search of an array is there on the JVM only. */
        private fun indexOf(gram: Long): Int {
            var low = 0
            var high = keys.size - 1
            while (low <= high) {
                val middle = (low + high) ushr 1
                val key = keys[middle]
                if (key < gram) low = middle + 1 else if (key > gram) high = middle - 1 else return middle
            }
            return -1
        }

        fun mix(query: String, out: FloatArray) {
            val found = DoubleArray(mass.size)
            var total = 0.0
            for (g in grams(query)) {
                val k = indexOf(g)
                if (k < 0) {
                    total += 18.0
                    continue
                }
                total += idf[k]
                for (p in offset[k] until offset[k + 1]) found[hits[p]] += idf[k]
            }
            val scores = DoubleArray(COUNT)
            val cost = 0.34 * maxOf(1.0, total)
            for (i in found.indices) {
                val j = concept[i]
                scores[j] = maxOf(scores[j], found[i] / (cost + 0.66 * mass[i]))
            }
            val top = scores.maxOrNull() ?: return
            if (top <= 0.0) return
            var sum = 0.0
            for (j in scores.indices) {
                scores[j] = if (scores[j] >= 0.5 * top) scores[j].pow(power) else 0.0
                sum += scores[j]
            }
            val word = DoubleArray(DIM)
            for (j in scores.indices) {
                if (scores[j] == 0.0) continue
                val w = scores[j] / maxOf(sum, 1e-9)
                for (i in word.indices) word[i] += w * (vectors[j * DIM + i] * scales[j])
            }
            var square = 0.0
            for (v in word) square += v * v
            val norm = maxOf(sqrt(square), 1e-8)
            val z = blend * minOf(1.0, top / gate)
            for (i in out.indices) out[i] = ((1.0 - z) * out[i] + z * word[i] / norm).toFloat()
        }
    }
}
