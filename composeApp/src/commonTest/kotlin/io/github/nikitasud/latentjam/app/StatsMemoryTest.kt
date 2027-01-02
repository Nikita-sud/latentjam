/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNotEquals

internal class StatsMemoryTest {
    private val playlists = listOf("a")
    private val favorites = listOf("b")
    private val inputs = StatsMemory.Inputs(7, StatsDay(100, "Europe/Paris"), playlists, favorites)

    @Test
    fun equalInputsMatch() {
        assertEquals(inputs, StatsMemory.Inputs(7, StatsDay(100, "Europe/Paris"), playlists, favorites))
    }

    @Test
    fun inputsDifferWhenWhatTheResultsDependOnDiffers() {
        assertNotEquals(inputs, StatsMemory.Inputs(8, StatsDay(100, "Europe/Paris"), playlists, favorites), "a new listen")
        assertNotEquals(inputs, StatsMemory.Inputs(7, StatsDay(101, "Europe/Paris"), playlists, favorites), "a new day")
        assertNotEquals(inputs, StatsMemory.Inputs(7, StatsDay(100, "Asia/Tokyo"), playlists, favorites), "another time zone")
        // Equal contents, but published anew: an edit always publishes a new list.
        assertNotEquals(inputs, StatsMemory.Inputs(7, StatsDay(100, "Europe/Paris"), listOf("a"), favorites), "edited playlists")
        assertNotEquals(inputs, StatsMemory.Inputs(7, StatsDay(100, "Europe/Paris"), playlists, listOf("b")), "edited favourites")
    }
}
