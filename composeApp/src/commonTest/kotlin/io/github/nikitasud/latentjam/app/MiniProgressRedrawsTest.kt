/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull

class MiniProgressRedrawsTest {
    private fun redraws(durationS: Int, steps: Float = 1f, widthPx: Int = 900): Int? =
        miniProgressRedraws(deltaFraction = steps / durationS, widthPx = widthPx, stepFraction = 1f / durationS)

    @Test
    fun aLongTrackIsRedrawnOncePerPixel() {
        // Four minutes on a line 900 pixels wide: one second is 3.75 pixels.
        assertEquals(4, redraws(durationS = 240))
        // An hour: a quarter of a pixel a second is still one redraw.
        assertEquals(1, redraws(durationS = 3600))
    }

    @Test
    fun aShortTrackIsRedrawnAtMostTwentyTimesAStep() {
        assertEquals(18, redraws(durationS = 50))
        // Forty seconds is 22.5 pixels a second, ten seconds is 90: still ordinary playback, not a jump.
        assertEquals(20, redraws(durationS = 40))
        assertEquals(20, redraws(durationS = 10))
    }

    @Test
    fun aLateSampleIsStillPlayback() {
        assertEquals(8, redraws(durationS = 240, steps = 2f))
    }

    @Test
    fun aSeekIsLeftToTheSweep() {
        assertNull(redraws(durationS = 240, steps = 3f))
        assertNull(redraws(durationS = 240, steps = 120f))
        assertNull(redraws(durationS = 10, steps = 3f))
    }

    @Test
    fun beforeTheLineIsMeasuredNothingIsAssumed() {
        assertNull(redraws(durationS = 240, widthPx = 0))
    }

    @Test
    fun aSampleThatDidNotMoveIsOneRedraw() {
        assertEquals(1, redraws(durationS = 240, steps = 0f))
    }

    @Test
    fun aTrackOfUnknownLengthShowsNothingAndStepsNowhere() {
        val sample = miniProgressSample(trackId = null, positionMs = 5_000, durationMs = 0)
        assertEquals(0f, sample.fraction)
        assertEquals(0f, sample.stepFraction)
    }

    @Test
    fun theSampleIsCoarseToTheStep() {
        val sample = miniProgressSample(trackId = null, positionMs = 30_900, durationMs = 120_000)
        assertEquals(0.25f, sample.fraction)
        assertEquals(1f / 120f, sample.stepFraction)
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
