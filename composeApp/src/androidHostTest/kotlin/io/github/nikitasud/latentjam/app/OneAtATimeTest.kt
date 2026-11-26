/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import kotlin.test.Test
import kotlin.test.assertFalse
import kotlin.test.assertTrue

internal class OneAtATimeTest {
    @Test
    fun aSecondTapWhileTheFirstIsAtWorkIsTurnedAwayAndTheNextOneIsNot() {
        // The widget's Play on a dead process: the second tap came while the first was still starting the app,
        // and paused what it had just started.
        val toggle = OneAtATime()
        assertTrue(toggle.enter())
        assertFalse(toggle.enter())
        assertFalse(toggle.enter())
        toggle.leave()
        // The first is done: the next tap is a wish of its own.
        assertTrue(toggle.enter())
        toggle.leave()
    }
}
