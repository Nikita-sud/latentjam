/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull

class IndexingEtaTest {

    @Test
    fun `no estimate before any track has finished`() {
        // One sample is noise. Showing nothing beats showing a number that the
        // next chunk immediately contradicts.
        assertNull(IndexingEta(startedAtMs = 0).remainingMs(done = 0, total = 100, nowMs = 5_000))
    }

    @Test
    fun `no estimate once the work is done`() {
        val eta = IndexingEta(startedAtMs = 0)
        assertNull(eta.remainingMs(done = 100, total = 100, nowMs = 10_000))
        // Defensive: a caller that overshoots should not produce a negative ETA.
        assertNull(eta.remainingMs(done = 120, total = 100, nowMs = 10_000))
    }

    @Test
    fun `no estimate when no time has passed`() {
        // A clock that has not moved would divide by zero and report infinity.
        assertNull(IndexingEta(startedAtMs = 5_000).remainingMs(done = 10, total = 100, nowMs = 5_000))
        assertNull(IndexingEta(startedAtMs = 9_000).remainingMs(done = 10, total = 100, nowMs = 5_000))
    }

    @Test
    fun `extrapolates from the whole run so far`() {
        // 10 of 100 in 10s = 1s each, so 90 remain -> 90s.
        val eta = IndexingEta(startedAtMs = 0)
        assertEquals(90_000L, eta.remainingMs(done = 10, total = 100, nowMs = 10_000))
        // Halfway, having slowed to 2s each: 50 remain -> 100s.
        assertEquals(100_000L, eta.remainingMs(done = 50, total = 100, nowMs = 100_000))
    }

    @Test
    fun `is unaffected by where the clock starts`() {
        // Elapsed time, not absolute time — a device clock in the far future
        // must not change the estimate.
        val late = IndexingEta(startedAtMs = 1_700_000_000_000)
        assertEquals(90_000L, late.remainingMs(done = 10, total = 100, nowMs = 1_700_000_010_000))
    }

    @Test
    fun `minutes round up and never reach zero`() {
        // "1 minute left" that takes 90 seconds is a worse lie than "2".
        assertEquals(2, IndexingEta.minutesFrom(90_000))
        assertEquals(1, IndexingEta.minutesFrom(60_000))
        // Anything still running has at least a minute on the label; "0 min
        // left" next to a moving bar reads as stuck.
        assertEquals(1, IndexingEta.minutesFrom(1))
        assertEquals(1, IndexingEta.minutesFrom(0))
    }

    @Test
    fun aPassTakenUpAgainMeasuresItsPaceOverItsOwnWork() {
        // 10,000 tracks, 6,000 analysed by an earlier pass and walked past for nothing; this pass has analysed
        // eight at a second and a half each, and 3,992 are left.
        val eta = IndexingEta(startedAtMs = 0)
        assertEquals(3_992 * 1_500L, eta.remainingMsOfWork(worked = 8, left = 3_992, nowMs = 12_000))
        // Counting the walked-past tracks as done read about eight seconds.
        assertEquals(7_973L, eta.remainingMs(done = 6_008, total = 10_000, nowMs = 12_000))
        // Ten seconds went by before the first track (the engine loading): they are no track's time. Four tracks
        // in six seconds is a second and a half each, not four.
        val late = IndexingEta(startedAtMs = 0).apply { workBegins(10_000) }
        assertEquals(3_996 * 1_500L, late.remainingMsOfWork(worked = 4, left = 3_996, nowMs = 16_000))
        // Only the first track sets that clock.
        late.workBegins(15_000)
        assertEquals(3_996 * 1_500L, late.remainingMsOfWork(worked = 4, left = 3_996, nowMs = 16_000))
        // An hour of waiting (the screen, the battery, the heat) in the middle of the pass is no track's time
        // either: left out, the pace is still a second and a half.
        late.skip(3_600_000)
        assertEquals(3_992 * 1_500L, late.remainingMsOfWork(worked = 8, left = 3_992, nowMs = 3_600_000 + 22_000))
        // No work of its own yet, or none left: nothing to say.
        assertNull(eta.remainingMsOfWork(worked = 0, left = 4_000, nowMs = 12_000))
        assertNull(eta.remainingMsOfWork(worked = 8, left = 0, nowMs = 12_000))
    }
}
