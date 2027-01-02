/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart.chain

import kotlin.math.abs
import kotlin.math.sqrt

/**
 * Orders already selected recommendations into smoother local journeys. Selection still belongs
 * to [SmartChain]; this pass cannot add a track, repeat one, or shorten the queue.
 *
 * Work in short windows, retaining each window's first pick and destination. This preserves the
 * immediate recommendation and the tail from which playback plans its next batch. A plan that
 * continues a walk (`from`) has no immediate recommendation to keep: its first window starts from
 * the track already playing, so the step into the plan is smoothed like any other. Squared
 * distance makes one abrupt transition more expensive than several moderate ones. Descriptor
 * similarity helps keep musical themes together, while audio supplies most of the distance.
 *
 * The 0.35 descriptor weight was selected from 0/0.35/0.65 on separate discovery seeds, then
 * checked on 180 unseen seeds in three libraries. It improves adjacent audio/descriptor cosine;
 * those are continuity proxies, not a claim that listeners always prefer the reordered journey.
 */
internal object JourneySequencer {
    private const val WINDOW_SIZE = 12
    private const val SEMANTIC_WEIGHT = 0.35f
    private const val MIN_GAIN = 1e-6f

    /**
     * @param from the row playing right before [rows] when they continue a walk (the queue's last
     *   track), never one of [rows]; null keeps every window's first pick
     * @param preserveStart protect the opening rank on a fresh playback plan. The first pass only
     *   swaps neighbours. A second pass can improve places 6–10, keeping the first five, top-ten
     *   membership and the destination from that first pass.
     * @param sameArtistCost what two neighbours by one artist add to the journey's cost, in standard
     *   deviations of the window's step costs ([ChainTuning.artistRunPenalty]); 0 leaves the order alone
     * @param companions the listener's marked playlists: two neighbours sharing one pay [sameArtistCost] only
     *   times (1 - the playlist's specificity) and save [togetherCost] times its specificity, in the same unit
     *   ([CompanionPoints.together]); null leaves the order as without marked playlists
     */
    fun order(
        snapshot: SmartSnapshot,
        rows: List<Int>,
        from: Int? = null,
        sameArtistCost: Float = 0f,
        companions: CompanionMembership? = null,
        togetherCost: Float = 0f,
        preserveStart: Boolean = false,
    ): List<Int> =
        rows.chunked(WINDOW_SIZE).flatMapIndexed { index, window ->
            if (index == 0 && from != null) {
                orderWindow(snapshot, listOf(from) + window, sameArtistCost, companions, togetherCost).drop(1)
            } else {
                orderWindow(
                    snapshot, window, sameArtistCost, companions, togetherCost,
                    adjacentOnly = preserveStart && index == 0 && companions == null,
                )
            }
        }

    /** Called only by the personal, unmarked, fresh opening after its first pass. */
    fun orderOpening(snapshot: SmartSnapshot, rows: List<Int>, sameArtistCost: Float): List<Int> {
        if (rows.size !in 10..11) return order(snapshot, rows, sameArtistCost = sameArtistCost)
        return orderWindow(snapshot, rows, sameArtistCost, null, 0f, exactOpening = true)
    }

    private fun orderWindow(
        snapshot: SmartSnapshot,
        rows: List<Int>,
        sameArtistCost: Float,
        companions: CompanionMembership?,
        togetherCost: Float,
        adjacentOnly: Boolean = false,
        exactOpening: Boolean = false,
    ): List<Int> {
        if (rows.size < 4) return rows
        val n = rows.size
        val costs = Array(n) { FloatArray(n) }
        val refine = exactOpening || (adjacentOnly && n >= 8)
        val sound = if (refine) Array(n) { FloatArray(n) } else null
        val artists = if (refine) Array(n) { BooleanArray(n) } else null
        for (a in 0 until n) {
            for (b in 0 until a) {
                val audio = snapshot.centeredCosine(rows[a], rows[b]).coerceIn(-1f, 1f)
                if (sound != null && artists != null) {
                    sound[a][b] = audio
                    sound[b][a] = audio
                    val shared = snapshot.tracks[rows[a]].meta.sharesArtistWith(snapshot.tracks[rows[b]].meta)
                    artists[a][b] = shared
                    artists[b][a] = shared
                }
                val semantic = snapshot.descriptorCosine(rows[a], rows[b])
                val similarity = if (semantic == null) audio else
                    audio * (1f - SEMANTIC_WEIGHT) +
                        semantic.coerceIn(-1f, 1f) * SEMANTIC_WEIGHT
                val distance = 1f - similarity
                costs[a][b] = distance * distance
                costs[b][a] = costs[a][b]
            }
        }
        if (sameArtistCost > 0f || (companions != null && togetherCost > 0f)) {
            adjust(snapshot, rows, costs, sameArtistCost, companions, togetherCost, artists)
        }
        val route = rows.indices.toMutableList()
        // Symmetric costs make a reversal's gain depend only on its two boundary edges.
        // Bound the work even for unusual inputs; equal-cost alternatives retain original order.
        for (pass in 0 until n * 2) {
            var gain = MIN_GAIN
            var left = -1
            var right = -1
            for (i in 1 until n - 2) {
                val last = if (adjacentOnly) i + 1 else n - 2
                for (j in i + 1..last) {
                    // Check original positions to prevent successive swaps from moving a pick several slots.
                    if (adjacentOnly && (abs(route[j] - i) > 1 || abs(route[i] - j) > 1)) continue
                    val before = costs[route[i - 1]][route[i]] + costs[route[j]][route[j + 1]]
                    val after = costs[route[i - 1]][route[j]] + costs[route[i]][route[j + 1]]
                    if (before - after > gain) {
                        gain = before - after
                        left = i
                        right = j
                    }
                }
            }
            if (left < 0) break
            while (left < right) {
                val previous = route[left]
                route[left] = route[right]
                route[right] = previous
                left++
                right--
            }
        }
        if (sound != null && artists != null) {
            if (exactOpening) {
                ExactOpening.improve(route, costs, sound, artists, MIN_GAIN)
            } else {
                ProtectedTransitions.improve(route, costs, sound, artists)
            }
        }
        return route.map { rows[it] }
    }

    /** Same-artist neighbours cost more and neighbours from one marked playlist less, in spreads of the costs. */
    private fun adjust(
        snapshot: SmartSnapshot,
        rows: List<Int>,
        costs: Array<FloatArray>,
        weight: Float,
        companions: CompanionMembership?,
        togetherCost: Float,
        artists: Array<BooleanArray>?,
    ) {
        val n = rows.size
        var sum = 0.0
        var squares = 0.0
        var count = 0
        for (a in 0 until n) for (b in 0 until a) {
            sum += costs[a][b]
            squares += costs[a][b].toDouble() * costs[a][b]
            count++
        }
        val mean = sum / count
        val spread = sqrt((squares / count - mean * mean).coerceAtLeast(0.0)).toFloat()
        if (spread <= 0f) return
        for (a in 0 until n) for (b in 0 until a) {
            val together = companions?.takeIf { it.sharesGroup(rows[a], rows[b]) }?.weight(rows[a], rows[b]) ?: 0f
            val shared = weight > 0f && (artists?.get(a)?.get(b)
                ?: snapshot.tracks[rows[a]].meta.sharesArtistWith(snapshot.tracks[rows[b]].meta))
            if (shared) {
                costs[a][b] += if (together == 0f) weight * spread else weight * spread * (1f - together)
            }
            if (togetherCost > 0f) costs[a][b] -= togetherCost * together * spread
            costs[b][a] = costs[a][b]
        }
    }
}
