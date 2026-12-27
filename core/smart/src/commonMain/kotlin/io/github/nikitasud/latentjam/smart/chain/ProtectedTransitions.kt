/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart.chain

/** Refine a sequenced window without changing its first five, top-ten membership or destination. */
internal object ProtectedTransitions {
    private const val FIRST_MOVABLE = 5
    private const val TOP_TEN = 10
    private const val MIN_GAIN = 1e-6f

    /** All three matrices use the local row numbers stored in [route], not their positions. */
    fun improve(
        route: MutableList<Int>,
        costs: Array<FloatArray>,
        audio: Array<FloatArray>,
        sameArtist: Array<BooleanArray>,
    ) {
        val end = minOf(TOP_TEN, route.lastIndex) // exclusive, even for a partial final window
        if (end - FIRST_MOVABLE < 2) return
        val candidate = route.toIntArray()
        val original = Score()
        val trial = Score()
        original.measure(candidate, costs, audio, sameArtist)
        var best = original.cost

        // At most 5! orders. Restore each swap in place, retaining the winner in the caller's list.
        fun visit(start: Int) {
            if (start == end - 1) {
                trial.measure(candidate, costs, audio, sameArtist)
                if (trial.cost < best && original.cost - trial.cost >= MIN_GAIN &&
                    trial.similarity >= original.similarity && trial.weakest >= original.weakest &&
                    trial.adjacent <= original.adjacent && trial.twoApart <= original.twoApart
                ) {
                    best = trial.cost
                    for (k in FIRST_MOVABLE until end) route[k] = candidate[k]
                }
                return
            }
            val first = candidate[start]
            for (i in start until end) {
                candidate[start] = candidate[i]
                candidate[i] = first
                visit(start + 1)
                candidate[i] = candidate[start]
                candidate[start] = first
            }
        }
        visit(FIRST_MOVABLE)
    }

    private class Score {
        var cost = 0.0
        var similarity = 0.0
        var weakest = Float.POSITIVE_INFINITY
        var adjacent = 0
        var twoApart = 0

        // Include both edges of the moving band and any artist repeats across those edges.
        fun measure(
            rows: IntArray,
            costs: Array<FloatArray>,
            audio: Array<FloatArray>,
            sameArtist: Array<BooleanArray>,
        ) {
            cost = 0.0
            similarity = 0.0
            weakest = Float.POSITIVE_INFINITY
            adjacent = 0
            twoApart = 0
            for (i in 1 until rows.size) {
                val a = rows[i - 1]
                val b = rows[i]
                cost += costs[a][b]
                val sound = audio[a][b]
                similarity += sound
                weakest = minOf(weakest, sound)
                if (sameArtist[a][b]) adjacent++
                if (i >= 2 && sameArtist[rows[i - 2]][b]) twoApart++
            }
        }
    }
}
