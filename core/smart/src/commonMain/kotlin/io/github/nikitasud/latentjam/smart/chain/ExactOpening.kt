/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart.chain

/**
 * Held–Karp path with fixed endpoints. The incumbent is the ordinary 2-opt bridge.
 * Keep its artist-repeat budget and weakest audio transition, both inside the first
 * ten and across all eleven. Require a gain on each of these two spans.
 */
internal object ExactOpening {
    private const val MAX_INTERIOR = 9

    /** [route] holds local matrix indices. Bits name positions in the incumbent. */
    fun improve(
        route: MutableList<Int>,
        costs: Array<FloatArray>,
        audio: Array<FloatArray>,
        sameArtist: Array<BooleanArray>,
        minGain: Float,
    ) {
        val n = route.size - 2
        if (n !in 2..MAX_INTERIOR) return
        val original = route.toIntArray()
        val start = original.first()
        val end = original.last()
        // Only the unmarked opening is eligible: no negative companion rewards.
        for (i in 1 until original.size) for (j in 0 until i) {
            val a = original[i]
            val b = original[j]
            if (!costs[a][b].isFinite() || costs[a][b] < 0f || !audio[a][b].isFinite()) return
        }
        var prefix = 0.0
        var floor = Float.POSITIVE_INFINITY
        var budget = 0
        for (i in 1..n) {
            val a = original[i - 1]
            val b = original[i]
            prefix += costs[a][b]
            floor = minOf(floor, audio[a][b])
            if (sameArtist[a][b]) budget++
        }
        if (prefix <= minGain) return
        val total = prefix + costs[original[n]][end]
        val totalFloor = minOf(floor, audio[original[n]][end])
        val totalBudget = budget + if (sameArtist[original[n]][end]) 1 else 0

        // dp[mask, last, repeats] holds the least prefix cost. All future choices
        // depend only on these three coordinates. Every step is non-negative.
        val all = (1 shl n) - 1
        val stride = budget + 1
        fun index(mask: Int, last: Int, repeats: Int) = (mask * n + last) * stride + repeats
        val dp = DoubleArray((all + 1) * n * stride) { Double.POSITIVE_INFINITY }
        val previous = ByteArray(dp.size)
        for (v in 0 until n) {
            val row = original[v + 1]
            val count = if (sameArtist[start][row]) 1 else 0
            if (count <= budget && audio[start][row] >= floor) {
                dp[index(1 shl v, v, count)] = costs[start][row].toDouble()
            }
        }
        for (mask in 1 until all) {
            var tails = mask
            while (tails != 0) {
                val last = tails.countTrailingZeroBits()
                tails = tails and (tails - 1)
                val a = original[last + 1]
                for (used in 0..budget) {
                    val soFar = dp[index(mask, last, used)]
                    if (prefix - soFar <= minGain) continue
                    var left = all xor mask
                    while (left != 0) {
                        val v = left.countTrailingZeroBits()
                        left = left and (left - 1)
                        val b = original[v + 1]
                        if (audio[a][b] < floor) continue
                        val next = used + if (sameArtist[a][b]) 1 else 0
                        if (next > budget) continue
                        val at = index(mask or (1 shl v), v, next)
                        val candidate = soFar + costs[a][b]
                        if (candidate < dp[at]) {
                            dp[at] = candidate
                            previous[at] = last.toByte()
                        }
                    }
                }
            }
        }

        // The last edge leaves the visible ten. It must respect the whole-span limits.
        var best = total
        var winner = -1
        var count = 0
        for (v in 0 until n) {
            val row = original[v + 1]
            if (audio[row][end] < totalFloor) continue
            val repeat = if (sameArtist[row][end]) 1 else 0
            for (used in 0..budget) {
                if (used + repeat > totalBudget) continue
                val visible = dp[index(all, v, used)]
                val candidate = visible + costs[row][end]
                if (prefix - visible > minGain && total - candidate > minGain && candidate < best) {
                    best = candidate
                    winner = v
                    count = used
                }
            }
        }
        if (winner < 0) return
        var mask = all
        for (i in n downTo 1) {
            route[i] = original[winner + 1]
            if (i == 1) break
            val predecessor = previous[index(mask, winner, count)].toInt()
            if (sameArtist[original[predecessor + 1]][route[i]]) count--
            mask = mask xor (1 shl winner)
            winner = predecessor
        }
    }
}
