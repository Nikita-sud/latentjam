/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue

class LoadCheckPositionsTest {
    private val interval = 65_536
    private val pcm = 262_144

    /** Media3's loader: it asks when the position after a read is more than the interval past its mark. */
    private class Loader(private val interval: Int, start: Long) {
        var mark = start
        var asks = 0
        fun afterRead(position: Long) {
            if (position > mark + interval) {
                mark = position
                asks++
            }
        }
    }

    @Test
    fun aFileThatIsNotDecodedIsReportedAsItIs() {
        val checks = LoadCheckPositions(interval, pcm).apply { opened(0) }
        for (position in longArrayOf(10, 70_000, 200_000, 5_000_000)) {
            checks.read()
            assertEquals(position, checks.reported(position, pcmQueued = 0))
        }
    }

    @Test
    fun silenceIsAskedAboutByWhatItDecodesTo() {
        // Ten minutes of ALAC silence: 388 bytes of file for each 4096-frame packet, 16 KiB of PCM.
        val checks = LoadCheckPositions(interval, pcm).apply { opened(0) }
        val loader = Loader(interval, 0)
        var position = 0L
        var queued = 0L
        var mostBetweenAsks = 0L
        var atLastAsk = 0L
        repeat(6_460) {
            position += 36
            queued += 16_384
            checks.read()
            val asksBefore = loader.asks
            loader.afterRead(checks.reported(position, queued))
            if (loader.asks > asksBefore) atLastAsk = queued
            mostBetweenAsks = maxOf(mostBetweenAsks, queued - atLastAsk)
        }
        assertTrue(mostBetweenAsks <= pcm, "between asks $mostBetweenAsks")
        assertTrue(loader.asks > 300, "asks ${loader.asks}")
    }

    @Test
    fun thePositionToResumeFromIsAlwaysTheTrueOne() {
        val checks = LoadCheckPositions(interval, pcm).apply { opened(0) }
        checks.read()
        assertTrue(checks.reported(1_000, pcmQueued = 300_000) > interval)
        // The loader stores what it is given when no read came before: after the loop, twice.
        assertEquals(1_000, checks.reported(1_000, pcmQueued = 300_000))
        assertEquals(1_000, checks.reported(1_000, pcmQueued = 900_000))
    }

    @Test
    fun aReadThatFailedIsNotFollowedByAMovedPosition() {
        val checks = LoadCheckPositions(interval, pcm).apply { opened(0) }
        // read() is not reported: the adapter threw.
        assertEquals(1_000, checks.reported(1_000, pcmQueued = 900_000))
    }

    @Test
    fun anUnknownPositionStaysUnknown() {
        val checks = LoadCheckPositions(interval, pcm).apply { opened(0) }
        checks.read()
        assertEquals(-1, checks.reported(-1, pcmQueued = 900_000))
    }

    @Test
    fun aFileOpenedAgainCountsFromWhereItWasOpened() {
        val checks = LoadCheckPositions(interval, pcm).apply { opened(0) }
        val loader = Loader(interval, 0)
        checks.read()
        loader.afterRead(checks.reported(1_000, pcmQueued = 300_000))
        assertEquals(1, loader.asks)
        // A seek back: the loader starts again with its mark at the new position.
        checks.opened(500)
        val again = Loader(interval, 500)
        checks.read()
        again.afterRead(checks.reported(600, pcmQueued = 300_100))
        assertEquals(0, again.asks)
        checks.read()
        again.afterRead(checks.reported(700, pcmQueued = 600_000))
        assertEquals(1, again.asks)
    }
}
