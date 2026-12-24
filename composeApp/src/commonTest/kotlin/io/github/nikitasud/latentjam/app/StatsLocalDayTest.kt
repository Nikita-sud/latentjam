/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.history.localTimePoint
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.currentTime
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue

/** The day the Statistics page calls today: the waits run on a clock that stands still while the phone sleeps. */
@OptIn(ExperimentalCoroutinesApi::class)
internal class StatsLocalDayTest {
    private val evening = 1_782_000_000_000L
    private val day = 24L * 60 * 60 * 1000

    @Test
    fun aPageLookedAtAgainAfterANightAsleepShowsTheNewDayAtOnce() = runTest {
        var shown = localTimePoint(evening).epochDay
        // Unlocked in the morning: the wait starts over, and no awake time has passed since.
        val follow = launch { followLocalDay(nowMs = { evening + day }) { shown = it } }
        runCurrent()
        assertEquals(localTimePoint(evening + day).epochDay, shown)
        follow.cancel()
    }

    @Test
    fun aClockMovedWhileThePageIsOpenIsNoticedWithinAMinute() = runTest {
        var moved = 0L
        var shown = 0L
        val follow = launch { followLocalDay(nowMs = { evening + moved + currentTime }) { shown = it } }
        runCurrent()
        moved = 2 * day
        advanceTimeBy(60_001)
        assertEquals(localTimePoint(evening + 2 * day).epochDay, shown)
        moved = -day
        advanceTimeBy(60_001)
        assertEquals(localTimePoint(evening - day).epochDay, shown)
        follow.cancel()
    }

    @Test
    fun midnightIsNotWaitedOutAndTheClockIsNotAskedAllTheTime() = runTest {
        var asked = 0
        var shown = 0L
        val follow = launch { followLocalDay(nowMs = { asked++; evening + currentTime }) { shown = it } }
        advanceTimeBy(day)
        runCurrent()
        assertEquals(localTimePoint(evening + day).epochDay, shown)
        assertTrue(asked <= 2 * (24 * 60 + 3), "$asked")
        follow.cancel()
    }
}
