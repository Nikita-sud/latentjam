/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart.chain

/** Matrix indices follow the provisional order, with the successor fixed at index 10. */
internal class BlockSearch(
    private val original: IntArray,
    private val prefix: Int,
    private val sound: DoubleArray,
    private val tags: DoubleArray,
    private val shared: IntArray,
) {
    private val route = IntArray(11) { it }
    private val winner = route.copyOf()
    private var leastExcess = Int.MAX_VALUE
    private var leastPeak = Double.POSITIVE_INFINITY
    private var leastTotal = Double.POSITIVE_INFINITY
    private var leastMoves = Int.MAX_VALUE
    private var cap = 0
    private var capAll = 0
    private val scale = DoubleArray(6)
    private val score = DoubleArray(6)

    fun solve(): IntArray {
        if (leastExcess != Int.MAX_VALUE) return winner.copyOf()
        require(prefix == 1 || prefix == 2 || prefix == 5)
        require(original.size == 11 && original.last() == 10)
        require(sound.size == 121 && tags.size == 121 && shared.size == 121)
        for (j in 1..10) {
            val k = original[j-1]*11+original[j]
            if (j < 10) {
                scale[0] += sound[k]
                scale[1] = maxOf(scale[1],sound[k])
                scale[2] += tags[k]
                scale[3] = maxOf(scale[3],tags[k])
                cap += shared[k]
            }
            scale[4] = maxOf(scale[4],sound[k])
            scale[5] = maxOf(scale[5],tags[k])
            capAll += shared[k]
        }
        for (i in scale.indices) scale[i] = maxOf(scale[i],1e-12)
        visit(1,1022,0.0,0.0,0.0,0.0,0,0)
        check(leastExcess != Int.MAX_VALUE)
        return winner.copyOf()
    }

    private fun visit(pos: Int, remaining: Int, a: Double, b: Double, c: Double, d: Double, paid: Int, moves: Int) {
        val row = route[pos-1]*11
        if (pos == 10) {
            val e = row+10
            val excess = maxOf(0,paid-cap)+maxOf(0,paid+shared[e]-capAll)
            if (excess > leastExcess) return
            score[0] = a / scale[0]
            score[1] = b / scale[1]
            score[2] = c / scale[2]
            score[3] = d / scale[3]
            score[4] = maxOf(b,sound[e]) / scale[4]
            score[5] = maxOf(d,tags[e]) / scale[5]
            var peak = 0.0
            var total = 0.0
            for (x in score) {
                peak = maxOf(peak,x)
                total += x
            }
            if (excess == leastExcess) {
                if (peak > leastPeak) return
                if (peak == leastPeak && (total > leastTotal || (total == leastTotal && moves >= leastMoves))) return
            }
            leastExcess = excess
            leastPeak = peak
            leastTotal = total
            leastMoves = moves
            route.copyInto(winner)
            return
        }
        var choices = when {
            pos < prefix -> 1 shl pos
            pos < 5 -> remaining and 30
            else -> remaining
        }
        while (choices != 0) {
            val index = choices.countTrailingZeroBits()
            val bit = 1 shl index
            val k = row+index
            choices = choices xor bit
            route[pos] = index
            visit(pos+1,remaining xor bit,a+sound[k],maxOf(b,sound[k]),c+tags[k],maxOf(d,tags[k]),
                  paid+shared[k],moves+(remaining and (bit-1)).countOneBits())
        }
    }
}
