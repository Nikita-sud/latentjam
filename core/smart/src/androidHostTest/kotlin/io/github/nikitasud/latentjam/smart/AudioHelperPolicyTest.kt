// Copyright (c) 2026 LatentJam Project. SPDX-License-Identifier: Apache-2.0
package io.github.nikitasud.latentjam.smart

import kotlin.test.Test
import kotlin.test.assertFalse
import kotlin.test.assertTrue

class AudioHelperPolicyTest {
    @Test
    fun onlyLargeArm64DevicesWithThermalFeedbackAreCandidates() {
        assertTrue(AudioHelperPolicy.capable(api = 29, arm64 = true, cores = 6, lowRam = false))
        assertFalse(AudioHelperPolicy.capable(api = 28, arm64 = true, cores = 8, lowRam = false))
        assertFalse(AudioHelperPolicy.capable(api = 36, arm64 = false, cores = 8, lowRam = false))
        assertFalse(AudioHelperPolicy.capable(api = 36, arm64 = true, cores = 4, lowRam = false))
        assertFalse(AudioHelperPolicy.capable(api = 36, arm64 = true, cores = 8, lowRam = true))
    }

    @Test
    fun heatPowerPlaybackAndMemoryPressureEachParkTheHelper() {
        fun allowed(thermal: Int = 0, powerSave: Boolean = false, playing: Boolean = false, memoryLow: Boolean = false) =
            AudioHelperPolicy.allowed(thermal, powerSave, playing, memoryLow)

        assertTrue(allowed())
        assertTrue(allowed(thermal = 1))
        for (status in listOf(-1, 2, 3, 4, 5, 6, 7)) assertFalse(allowed(thermal = status))
        assertFalse(allowed(powerSave = true))
        assertFalse(allowed(playing = true))
        assertFalse(allowed(memoryLow = true))
        assertTrue(allowed())
    }
}
