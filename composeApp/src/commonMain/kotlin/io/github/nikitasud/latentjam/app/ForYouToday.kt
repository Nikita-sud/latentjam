/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.history.ListenEvent
import io.github.nikitasud.latentjam.history.ListenStart
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.math.pow

/** Three recurring choices and the two most recent other choices the listener made. */
internal object ForYouToday {
    private const val HALF_LIFE_MS = 7.0 * 24 * 60 * 60 * 1000
    private const val FAMILIAR_COUNT = 3
    private const val RECENT_COUNT = 2

    private class Pick(val id: TrackId, var score: Double = 0.0, var lastMs: Long = 0L)

    fun select(
        byId: Map<TrackId, TrackDescriptor>,
        recentEvents: List<ListenEvent>,
        nowMs: Long,
        dayIndex: Int,
        excluded: Set<TrackId>,
    ): List<TrackDescriptor> {
        val picks = mutableMapOf<TrackId, Pick>()
        for (event in recentEvents) {
            if (event.skipped || event.origin?.start != ListenStart.USER_PICK) continue
            if (event.startedAtMs !in 0L..nowMs) continue
            val id = event.trackId
            if (id in excluded || id !in byId) continue
            val pick = picks.getOrPut(id) { Pick(id) }
            pick.score += 0.5.pow((nowMs - event.startedAtMs) / HALF_LIFE_MS)
            pick.lastMs = maxOf(pick.lastMs, event.startedAtMs)
        }
        if (picks.isEmpty()) return emptyList()

        val newest = compareByDescending<Pick> { it.lastMs }.thenBy { it.id.value }
        val ranked = picks.values.sortedWith(compareByDescending<Pick> { it.score }.then(newest))
        val familiar = ranked.take(FAMILIAR_COUNT)
        val recent = ranked.drop(FAMILIAR_COUNT).sortedWith(newest).take(RECENT_COUNT)
        // Keep the strongest choice first. Only the other familiar slots change with the local day.
        val front = if (familiar.size == 3 && dayIndex.mod(2) == 1) {
            listOf(familiar[0], familiar[2], familiar[1])
        } else {
            familiar
        }
        return (front + recent).map { byId.getValue(it.id) }
    }
}
