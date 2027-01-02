/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart.chain

import io.github.nikitasud.latentjam.smart.SmartHistoryEvent

/** Reorder only the unprotected part of an existing top ten on a fresh personal plan. */
internal object SessionOrder {
    private const val GAP = 30L * 60_000
    private const val RECENT = 28L * 24 * 60 * 60_000
    private const val LIMIT = 10

    private class Counts {
        val plays = IntArray(LIMIT)
        val skips = IntArray(LIMIT)
        fun prefers(a: Int, b: Int): Boolean =
            plays[a] >= plays[b] && skips[a] <= skips[b] && (plays[a] > plays[b] || skips[a] < skips[b])
    }

    fun apply(snapshot: SmartSnapshot, base: List<Int>, events: List<SmartHistoryEvent>): List<Int> {
        if (events.size < 2 || base.size <= LIMIT) return base
        val seed = events.last()
        var stop = 0
        for (i in 0 until events.lastIndex) {
            val t = events[i].startedAtMs
            val next = events[i+1].startedAtMs
            if (t < 0 || t >= seed.startedAtMs || t > next) return base
            if (next - t > GAP) stop = i+1
        }
        if (stop < 2) return base
        val positions = (0 until LIMIT).associateBy { snapshot.tracks[base[it]].id }
        if (positions.size != LIMIT) return base
        val past = Counts()
        val recent = Counts()
        var seen = 0
        var start = -1
        for (i in 0 until events.lastIndex) {
            val e = events[i]
            if (i > 0 && e.startedAtMs - events[i-1].startedAtMs > GAP) {
                seen = 0
                start = -1
            }
            if (seed.trackId == e.trackId) {
                start = if (e.completed && !e.skipped) i else -1
                continue
            }
            if (!e.completed && !e.skipped) continue
            val k = positions[e.trackId] ?: continue
            if (seed.startedAtMs - e.startedAtMs <= RECENT) {
                if (e.skipped) recent.skips[k]++ else recent.plays[k]++
            }
            if (i >= stop || start < 0 || i-start > LIMIT ||
                e.startedAtMs - events[start].startedAtMs !in 1L..GAP ||
                (seen and (1 shl k)) != 0
            ) continue
            if (e.skipped) past.skips[k]++ else past.plays[k]++
            seen = seen or (1 shl k)
        }
        val prefix = ListeningContext.protectedCount(events)
        val order = IntArray(LIMIT) { it }
        var moved = false
        for (b in prefix+1 until LIMIT) {
            var j = b
            while (j > prefix) {
                val a = order[j-1]
                if (!past.prefers(b,a) || recent.prefers(a,b)) break
                order[j] = a
                moved = true
                j--
            }
            order[j] = b
        }
        if (!moved) return base
        return base.toMutableList().also { out ->
            for (i in prefix until LIMIT) out[i] = base[order[i]]
        }
    }
}
