/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.smart.ScoredTrack
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.test.Test
import kotlin.test.assertEquals

class SoundMatchesTest {
    @Test
    fun keepsSoundOrderAndOnlyPlayableVisibleTracks() {
        val rows = (0..40).map { TrackDescriptor(id = TrackId("id$it"), title = "Song $it") }
        val candidates = listOf(
            ScoredTrack(TrackId("absent"), 1f),
            ScoredTrack(rows[0].id, Float.NaN),
            ScoredTrack(rows.last().id, 0.99f),
        ) + rows.reversed().map { ScoredTrack(it.id, 0.5f) }
        assertEquals(rows.reversed().take(24), soundMatches(rows.associateBy { it.id }, candidates))
        assertEquals(emptyList(), soundMatches(emptyMap(), candidates))
    }
}
