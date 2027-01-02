/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.nestedscroll.NestedScrollSource
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.time.Duration
import kotlin.time.Duration.Companion.milliseconds
import kotlin.time.TestTimeSource

class ScreenQuietTest {
    private val time = TestTimeSource()
    private val quiet = ScreenQuiet(time = time)

    @Test
    fun aStillScreenBecomesQuiet() {
        assertEquals(ScreenQuiet.QUIET, quiet.remaining())
        time += 300.milliseconds
        assertEquals(ScreenQuiet.QUIET - 300.milliseconds, quiet.remaining())
        time += 5_000.milliseconds
        assertEquals(Duration.ZERO, quiet.remaining())
    }

    @Test
    fun aFingerThatRestsIsNotQuiet() {
        quiet.touched(pressed = true)
        time += 10_000.milliseconds
        assertEquals(ScreenQuiet.QUIET, quiet.remaining())
        quiet.touched(pressed = false)
        assertEquals(ScreenQuiet.QUIET, quiet.remaining())
        time += ScreenQuiet.QUIET
        assertEquals(Duration.ZERO, quiet.remaining())
    }

    @Test
    fun aFlingKeepsTheScreenBusyAndLosesNothing() {
        time += 5_000.milliseconds
        assertEquals(Offset.Zero, quiet.onPreScroll(Offset(0f, -40f), NestedScrollSource.SideEffect))
        assertEquals(ScreenQuiet.QUIET, quiet.remaining())
    }

    @Test
    fun whatAppearsOnAStillScreenWaitsForItsOwnEntrance() {
        time += 5_000.milliseconds
        assertEquals(ScreenQuiet.QUIET, quiet.remaining(asked = 5_000.milliseconds))
        assertEquals(Duration.ZERO, quiet.remaining())
    }

    @Test
    fun onePieceAtATime() {
        time += 5_000.milliseconds
        quiet.stepped()
        assertEquals(ScreenQuiet.BETWEEN, quiet.remaining())
        time += ScreenQuiet.BETWEEN
        assertEquals(Duration.ZERO, quiet.remaining())
    }

    @Test
    fun pagesThatRecordOrComputeWaitForTheListener() {
        listOf(StartPage.FOR_YOU, StartPage.MAP, StartPage.STATISTICS).forEach { assertFalse(it.preparedAhead) }
    }
}
