/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue

class PlaybackBufferTest {
    private val mb = 1024L * 1024

    @Test
    fun aSmallHeapGetsASmallReadAhead() {
        assertEquals(3 * mb.toInt(), PlaybackBuffer.targetBytes(48 * mb))
        assertEquals(6 * mb.toInt(), PlaybackBuffer.targetBytes(96 * mb))
    }

    @Test
    fun aHeapWithRoomKeepsTheFigureMedia3Uses() {
        assertEquals(PlaybackBuffer.FULL_BYTES, PlaybackBuffer.targetBytes(256 * mb))
        assertEquals(PlaybackBuffer.FULL_BYTES, PlaybackBuffer.targetBytes(512 * mb))
        assertTrue(PlaybackBuffer.targetBytes(192 * mb) < PlaybackBuffer.FULL_BYTES)
    }

    @Test
    fun theReadAheadNeverFallsUnderElevenSecondsOfCdSound() {
        val cdBytesPerSecond = 44_100 * 2 * 2
        for (heap in longArrayOf(0, 8 * mb, 16 * mb, 24 * mb, 32 * mb)) {
            assertTrue(PlaybackBuffer.targetBytes(heap) >= 11 * cdBytesPerSecond, "heap $heap")
        }
    }

    @Test
    fun theTargetIsAWholeNumberOfSegments() {
        for (heap in longArrayOf(40 * mb, 50 * mb, 77 * mb, 100 * mb, 131 * mb, 200 * mb)) {
            assertEquals(0, PlaybackBuffer.targetBytes(heap) % PlaybackBuffer.SEGMENT_BYTES, "heap $heap")
        }
    }

    @Test
    fun whatIsReadBetweenTwoChecksDecodesToLessThanTheSmallestTarget() {
        // The thinnest AAC in use is about 64 kbit/s (HE-AAC); it reaches the queue as CD-rate PCM.
        val seconds = PlaybackBuffer.CHECK_INTERVAL_BYTES * 8.0 / 64_000
        val decodedBytes = seconds * 44_100 * 2 * 2
        assertTrue(decodedBytes < PlaybackBuffer.LEAST_BYTES, "decoded $decodedBytes")
    }
}
