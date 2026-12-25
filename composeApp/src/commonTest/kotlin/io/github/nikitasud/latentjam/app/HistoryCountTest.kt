/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.history.TrackStats
import kotlin.test.Test
import kotlin.test.assertEquals

class HistoryCountTest {
    private fun stats(plays: Int, listens: Int) =
        TrackStats(plays = plays, completions = 0, skips = plays - listens, totalPlayedMs = 0, lastPlayedAtMs = 0, listens = listens)

    @Test
    fun skippedStartsAreNoListensButCanBeCleared() {
        assertEquals(HistoryCount(listens = 2, isEmpty = false), HistoryCount(listOf(stats(plays = 4, listens = 2), stats(plays = 1, listens = 0))))
        assertEquals(HistoryCount(listens = 0, isEmpty = false), HistoryCount(listOf(stats(plays = 3, listens = 0))))
        assertEquals(HistoryCount.NONE, HistoryCount(emptyList()))
    }
}
