/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import kotlin.test.Test
import kotlin.test.assertEquals

/** What Search says under its field. */
class SearchContentModeTest {
    private fun mode(
        query: String,
        resultQuery: String = query,
        songsOnTheirWay: Boolean = false,
        searchPending: Boolean = false,
        lyricsPending: Boolean = false,
        showProgress: Boolean = false,
        hasResults: Boolean = false,
        hasRecent: Boolean = false,
        bySound: Boolean = false,
        soundReady: Boolean = false,
        soundStarting: Boolean = false,
    ) = searchContentMode(
        query, resultQuery, songsOnTheirWay, searchPending, lyricsPending, showProgress, hasResults, hasRecent,
        bySound, soundReady, soundStarting,
    )

    @Test
    fun aSearchBySoundOffersNoTextSearchesAndWaitsForTheAnalysis() {
        assertEquals(SearchContentMode.Blank, mode("", hasRecent = true, bySound = true, soundReady = true))
        assertEquals(SearchContentMode.Blank, mode("rain", bySound = true))
        assertEquals(SearchContentMode.Loading, mode("rain", songsOnTheirWay = true, bySound = true))
        assertEquals(SearchContentMode.Loading, mode("rain", resultQuery = "", searchPending = true, bySound = true, soundReady = true))
        assertEquals(SearchContentMode.Results, mode("rain", hasResults = true, bySound = true, soundReady = true))
    }

    @Test
    fun anAnalysisStillBeingReadIsWaitedFor() {
        assertEquals(
            SearchContentMode.Loading,
            mode("rain", resultQuery = "", searchPending = true, bySound = true, soundStarting = true),
        )
        assertEquals(SearchContentMode.Blank, mode("", bySound = true, soundStarting = true))
    }

    @Test
    fun aLibraryNotReadYetIsNotSaidToHoldNoMatch() {
        // The search over no songs has settled: only the wait for the library tells it from a real answer.
        assertEquals(SearchContentMode.Loading, mode("a", songsOnTheirWay = true))
        assertEquals(
            SearchContentMode.Loading,
            mode("ab", resultQuery = "a", songsOnTheirWay = true, searchPending = true),
        )
        // An empty library, or one that could not be read, does not spin.
        assertEquals(SearchContentMode.NoMatches, mode("a"))
    }

    @Test
    fun withoutAQueryTheWaitForTheLibraryChangesNothing() {
        assertEquals(SearchContentMode.Recent, mode("", songsOnTheirWay = true, hasRecent = true))
        assertEquals(SearchContentMode.Blank, mode("", songsOnTheirWay = true))
    }

    @Test
    fun aSettledAnswerStaysWhileTheNextOneIsMade() {
        val typed = "abc"
        assertEquals(SearchContentMode.Results, mode(typed, resultQuery = "ab", searchPending = true, hasResults = true))
        assertEquals(SearchContentMode.NoMatches, mode(typed, resultQuery = "ab", searchPending = true))
        assertEquals(SearchContentMode.Loading, mode(typed, resultQuery = "", searchPending = true, showProgress = true))
        assertEquals(SearchContentMode.Recent, mode(typed, resultQuery = "", searchPending = true, hasRecent = true))
        assertEquals(SearchContentMode.Loading, mode(typed, lyricsPending = true))
        assertEquals(SearchContentMode.Results, mode(typed, lyricsPending = true, hasResults = true))
    }
}
