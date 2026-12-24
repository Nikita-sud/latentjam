/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import kotlin.test.Test
import kotlin.test.assertFalse
import kotlin.test.assertTrue

internal class TrackRowStateTest {

    @Test
    fun thePlayingTrackIsSpokenAsSelectedOrNotWhileSelecting() {
        // The row's spoken state is one text. "Now playing" set there silenced "Selected" and "Not selected".
        assertFalse(marksNowPlaying(isCurrent = true, selectionState = true))
        assertFalse(marksNowPlaying(isCurrent = true, selectionState = false))
        assertTrue(marksNowPlaying(isCurrent = true, selectionState = null))
        assertFalse(marksNowPlaying(isCurrent = false, selectionState = null))
    }
}
