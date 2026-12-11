/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull

class MiniProgressRedrawsTest {
    @Test
    fun aLongTrackIsRedrawnOncePerPixel() {
        // Four minutes on a line 900 pixels wide: one second is 3.75 pixels.
        assertEquals(4, miniProgressRedraws(deltaFraction = 1f / 240f, widthPx = 900))
        // An hour: a quarter of a pixel a second is still one redraw.
        assertEquals(1, miniProgressRedraws(deltaFraction = 1f / 3600f, widthPx = 900))
    }

    @Test
    fun aShortTrackIsRedrawnAtMostTwentyTimesAStep() {
        assertEquals(18, miniProgressRedraws(deltaFraction = 1f / 50f, widthPx = 900))
        assertEquals(20, miniProgressRedraws(deltaFraction = 20f / 900f, widthPx = 900))
    }

    @Test
    fun aJumpIsLeftToTheSweep() {
        assertNull(miniProgressRedraws(deltaFraction = 0.5f, widthPx = 900))
        assertNull(miniProgressRedraws(deltaFraction = 21.5f / 900f, widthPx = 900))
    }

    @Test
    fun beforeTheLineIsMeasuredNothingIsAssumed() {
        assertNull(miniProgressRedraws(deltaFraction = 0.01f, widthPx = 0))
    }

    @Test
    fun aSampleThatDidNotMoveIsOneRedraw() {
        assertEquals(1, miniProgressRedraws(deltaFraction = 0f, widthPx = 900))
    }

    @Test
    fun aSampleAfterALongSilenceMeansThePillWasAway() {
        assertEquals(false, miniProgressWasAway(null))
        assertEquals(false, miniProgressWasAway(1_000))
        assertEquals(false, miniProgressWasAway(2_000))
        assertEquals(true, miniProgressWasAway(2_001))
        assertEquals(true, miniProgressWasAway(600_000))
    }
}
