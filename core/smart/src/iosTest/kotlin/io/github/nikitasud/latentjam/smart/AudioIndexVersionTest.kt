/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart

import kotlin.test.Test
import kotlin.test.assertNotEquals

internal class AudioIndexVersionTest {
    /** Vectors of the left channel alone, as 0.9.9 stored them, must not be taken for today's. */
    @Test
    fun theVectorsOfOneChannelAreNotReadAgain() {
        assertNotEquals(AUDIO_MODEL_VERSION, audioIndexVersion)
    }
}
