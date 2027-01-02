/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.library.tags.LyricLine
import io.github.nikitasud.latentjam.playback.NowPlaying
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull

@OptIn(ExperimentalCoroutinesApi::class)
internal class LyricsPlayheadTest {
    private val timeline = LyricsTimeline(
        listOf(LyricLine(1_000, "First"), LyricLine(1_000, "Translation"), LyricLine(5_000, "Last")),
    )

    @Test
    fun betweenPlaybackUpdatesOnlyNewCuesWakeTheHighlighter() = runTest {
        val playback = MutableStateFlow(NowPlaying(isPlaying = true))
        val highlights = mutableListOf<IntRange>()
        backgroundScope.launch {
            timeline.followPlayhead(playback, testScheduler.timeSource) { highlights += it }
        }
        advanceTimeBy(849)
        assertEquals(listOf(IntRange.EMPTY), highlights)
        advanceTimeBy(1)
        runCurrent()
        assertEquals(listOf(IntRange.EMPTY, 0..1), highlights)
        advanceTimeBy(60_000)
        assertEquals(listOf(IntRange.EMPTY, 0..1, 2..2), highlights)
    }

    @Test
    fun pauseDropsPendingCueAndSeekingBackReanchorsTheClock() = runTest {
        val playback = MutableStateFlow(NowPlaying(isPlaying = true))
        val highlights = mutableListOf<IntRange>()
        backgroundScope.launch {
            timeline.followPlayhead(playback, testScheduler.timeSource) { highlights += it }
        }
        advanceTimeBy(400)
        playback.value = NowPlaying(positionMs = 400)
        runCurrent()
        val paused = highlights.size
        advanceTimeBy(10_000)
        assertEquals(paused, highlights.size)
        assertEquals(IntRange.EMPTY, highlights.last())
        playback.value = NowPlaying(positionMs = 5_000)
        runCurrent()
        assertEquals(2..2, highlights.last())
        playback.value = NowPlaying(positionMs = 600, isPlaying = true)
        advanceTimeBy(249)
        assertEquals(IntRange.EMPTY, highlights.last())
        advanceTimeBy(1)
        runCurrent()
        assertEquals(0..1, highlights.last())
    }

    @Test
    fun aFreshSampleJustBeforeACueDoesNotDelayTheHighlight() = runTest {
        val playback = MutableStateFlow(NowPlaying(positionMs = 840, isPlaying = true))
        val highlights = mutableListOf<IntRange>()
        backgroundScope.launch {
            timeline.followPlayhead(playback, testScheduler.timeSource) { highlights += it }
        }
        advanceTimeBy(10)
        runCurrent()
        assertEquals(listOf(IntRange.EMPTY, 0..1), highlights)
    }

    @Test
    fun nextChangeUsesTimeOrderSkipsTiesAndStopsAfterTheLastCue() {
        val lines = LyricsTimeline(
            listOf(LyricLine(2_000, "Later"), LyricLine(null, "Text"), LyricLine(500, "Earlier")),
        )
        assertEquals(350L, lines.nextChangeAfter(-1))
        assertEquals(1_850L, lines.nextChangeAfter(350))
        assertEquals(4_850L, timeline.nextChangeAfter(850))
        assertNull(timeline.nextChangeAfter(4_850))
        assertNull(timeline.nextChangeAfter(Long.MAX_VALUE))
    }
}
