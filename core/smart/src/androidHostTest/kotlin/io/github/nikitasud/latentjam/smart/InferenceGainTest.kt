// Copyright (c) 2026 LatentJam Project. SPDX-License-Identifier: Apache-2.0
package io.github.nikitasud.latentjam.smart

import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertNull

class InferenceGainTest {
    @Test
    fun rejectedOrZeroOutputCanRecoverAtLowerGain() {
        val seen = mutableListOf<Float>()
        val result = inferWithAudioGains(floatArrayOf(1f, -0.5f)) { samples ->
            seen.add(samples.first())
            when (seen.size) {
                1 -> null
                2 -> floatArrayOf(0f)
                else -> samples
            }
        }
        assertEquals(listOf(1f, 0.5f, 0.25f), seen)
        assertContentEquals(floatArrayOf(0.25f, -0.125f), result)
    }

    @Test
    fun firstUsableResultStopsRetriesAndBadInputsStillThrow() {
        val wave = floatArrayOf(1f)
        assertContentEquals(floatArrayOf(1f), inferWithAudioGains(wave) { it })
        assertFailsWith<IllegalArgumentException> { inferWithAudioGains(wave) { require(false); null } }
        assertEquals(1f, wave.first())
    }

    @Test
    fun persistentNativeFailureIsDistinctFromInvalidAudio() {
        assertNull(inferWithAudioGains(floatArrayOf(0f)) { floatArrayOf(Float.NaN) })
        assertFailsWith<IllegalStateException> { inferWithAudioGains(floatArrayOf(1f)) { null } }
    }
}
