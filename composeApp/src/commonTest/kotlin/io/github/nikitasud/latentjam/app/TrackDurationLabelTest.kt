/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import kotlin.test.Test
import kotlin.test.assertEquals

internal class TrackDurationLabelTest {
    @Test
    fun aLengthIsMinutesAndSecondsAndFromAnHourOnHoursToo() {
        assertEquals("0:00", formatDuration(0))
        assertEquals("0:07", formatDuration(7_900))
        assertEquals("3:07", formatDuration(187_000))
        assertEquals("59:59", formatDuration(3_599_999))
        assertEquals("1:00:00", formatDuration(3_600_000))
        // A two-hour mix read "125:07".
        assertEquals("2:05:07", formatDuration(7_507_000))
        assertEquals("0:00", formatDuration(-5))
    }
}
