/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import kotlin.test.Test
import kotlin.test.assertEquals

internal class ElapsedLabelTest {
    @Test
    fun theElapsedTimeIsTheClockAndNotTheHandle() {
        // Nobody knows the length: the handle stays at the start, the clock runs.
        assertEquals(95_000L, elapsedLabelMs(positionMs = 95_000, heldMs = null, durationMs = 0))
        // The library's length is shorter than the audio: the clock goes on past it.
        assertEquals(200_500L, elapsedLabelMs(positionMs = 200_500, heldMs = null, durationMs = 180_000))
        assertEquals(60_000L, elapsedLabelMs(positionMs = 60_000, heldMs = null, durationMs = 180_000))
        assertEquals(0L, elapsedLabelMs(positionMs = -40, heldMs = null, durationMs = 180_000))
        // While scrubbing, where the finger holds the handle, which is on the bar.
        assertEquals(170_000L, elapsedLabelMs(positionMs = 60_000, heldMs = 170_000, durationMs = 180_000))
        assertEquals(180_000L, elapsedLabelMs(positionMs = 60_000, heldMs = 999_000, durationMs = 180_000))
    }
}
