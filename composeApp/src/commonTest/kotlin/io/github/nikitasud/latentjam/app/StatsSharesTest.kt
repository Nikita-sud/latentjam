/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue

internal class StatsSharesTest {

    @Test
    fun oneFinishedAndSevenSkippedOfEightStartsAddUpToAHundred() {
        // 12.5 and 87.5 both round up: 13 + 0 + 88 was 101.
        assertEquals(Triple(13, 0, 87), listeningShares(1 / 8f, 7 / 8f))
    }

    @Test
    fun theThreeSharesAlwaysAddUpToAHundred() {
        for (starts in 1..120) {
            for (finished in 0..starts) {
                for (skipped in 0..(starts - finished)) {
                    val (f, p, s) = listeningShares(finished.toFloat() / starts, skipped.toFloat() / starts)
                    assertTrue(f >= 0 && p >= 0 && s >= 0, "$finished and $skipped of $starts")
                    assertEquals(100, f + p + s, "$finished and $skipped of $starts")
                }
            }
        }
    }

    @Test
    fun sharesThatNeedNoCorrectionStayAsTheyRound() {
        assertEquals(Triple(33, 34, 33), listeningShares(1 / 3f, 1 / 3f))
        assertEquals(Triple(100, 0, 0), listeningShares(1f, 0f))
        assertEquals(Triple(0, 100, 0), listeningShares(0f, 0f))
    }

    @Test
    fun partsOfAWholeAddUpToAHundred() {
        // The four parts of the day under "When you listen": rounded each by itself they read 33 33 33 0, or 102.
        assertEquals(listOf(34, 33, 33, 0), wholePercents(listOf(1L, 1L, 1L, 0L)))
        assertEquals(listOf(12, 12, 38, 38), wholePercents(listOf(125L, 125L, 375L, 375L)))
        assertEquals(listOf(100, 0, 0, 0), wholePercents(listOf(7L, 0L, 0L, 0L)))
        assertEquals(listOf(25, 25, 25, 25), wholePercents(listOf(9L, 9L, 9L, 9L)))
        assertEquals(listOf(0, 0, 0, 0), wholePercents(listOf(0L, 0L, 0L, 0L)))
        for (parts in listOf(listOf(1L, 2L, 3L, 5L), listOf(999L, 1L, 1L, 1L), listOf(3L, 3L, 3L, 1L))) {
            assertEquals(100, wholePercents(parts).sum())
        }
    }

    @Test
    fun theDecadesShownAddUpWithTheRestToAHundred() {
        // Rounded one by one, one play of the eighties and seven of the nineties read 13 % and 88 %.
        assertEquals(listOf(1980 to 12, 1990 to 88), decadeShares(listOf(1980 to 1, 1990 to 7)))
        assertEquals(100, decadeShares(listOf(1970 to 1, 1980 to 1, 1990 to 1)).sumOf { it.second })
        // The five most played, in the order of the years; their shares are shares of everything.
        val seven = listOf(1950 to 1, 1960 to 10, 1970 to 20, 1980 to 30, 1990 to 25, 2000 to 12, 2010 to 2)
        assertEquals(listOf(1960, 1970, 1980, 1990, 2000), decadeShares(seven).map { it.first })
        assertEquals(listOf(10, 20, 30, 25, 12), decadeShares(seven).map { it.second })
        assertEquals(emptyList(), decadeShares(emptyList()))
    }
}
