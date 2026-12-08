/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertTrue

internal class SampleBufferGuardTest {

    @Test
    fun aSampleThatFitsTheBufferIsRead() {
        assertTrue(sampleFits(sampleSize = 4_096L, capacity = 8_192))
        assertTrue(sampleFits(sampleSize = 8_192L, capacity = 8_192))
        assertTrue(sampleFits(sampleSize = 0L, capacity = 8_192))
    }

    @Test
    fun endOfStreamOrAnUnknownSizeIsLeftToTheExtractor() {
        assertTrue(sampleFits(sampleSize = -1L, capacity = 8_192))
        assertTrue(sampleFits(sampleSize = -1L, capacity = 0))
    }

    @Test
    fun aSampleLargerThanTheBufferIsNeverRead() {
        assertFalse(sampleFits(sampleSize = 8_193L, capacity = 8_192))
        assertFalse(sampleFits(sampleSize = Long.MAX_VALUE, capacity = Int.MAX_VALUE))
    }

    @Test
    fun aPacketThatFitsKeepsTheBuffer() {
        assertEquals(8_192, grownPacketCapacity(sampleSize = 8_192L, capacity = 8_192))
        assertEquals(8_192, grownPacketCapacity(sampleSize = -1L, capacity = 8_192))
    }

    @Test
    fun aPacketSlightlyTooLargeGrowsTheBufferWithHeadroom() {
        assertEquals(12_288, grownPacketCapacity(sampleSize = 8_193L, capacity = 8_192))
    }

    @Test
    fun aPacketFarTooLargeGrowsTheBufferToHoldIt() {
        assertEquals(100_000, grownPacketCapacity(sampleSize = 100_000L, capacity = 8_192))
    }

    @Test
    fun theGrownBufferAlwaysHoldsThePacketUpToTheCap() {
        for (capacity in listOf(0, 1, 7, 8_192, MAX_APP_PACKET_BYTES - 1)) {
            for (sample in listOf(1L, 8_193L, 1_000_000L, MAX_APP_PACKET_BYTES.toLong())) {
                val grown = grownPacketCapacity(sample, capacity)
                assertTrue(grown != null && grown >= sample && grown >= capacity && grown <= MAX_APP_PACKET_BYTES)
            }
        }
    }

    @Test
    fun aPacketBeyondTheCapIsABrokenSizeAndNotAllocated() {
        assertNull(grownPacketCapacity(sampleSize = MAX_APP_PACKET_BYTES + 1L, capacity = 8_192))
        assertNull(grownPacketCapacity(sampleSize = Long.MAX_VALUE, capacity = 8_192))
    }
}
