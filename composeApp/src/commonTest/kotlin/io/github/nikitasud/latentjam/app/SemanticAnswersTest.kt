/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.smart.ScoredTrack
import io.github.nikitasud.latentjam.smart.TrackId
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.runTest
import kotlin.test.Test
import kotlin.test.assertEquals

/** When an open search asks the descriptive tier, and what it is shown. */
@OptIn(ExperimentalCoroutinesApi::class)
class SemanticAnswersTest {
    private val found = listOf(ScoredTrack(TrackId("calm"), 0.5f))

    /** An index of which [done] chunks are made, and whose text vectors are [ready]. */
    private data class Index(val ready: Boolean, val done: Int = 0)

    private val smart = MutableStateFlow(true)
    private val index = MutableStateFlow(Index(ready = false))
    private var asked = 0
    private val shown = ArrayList<List<ScoredTrack>?>()

    private fun TestScope.search() = backgroundScope.launch {
        semanticAnswers(
            smartOn = smart,
            vectorsReady = index.map { it.ready },
            ask = {
                asked++
                if (index.value.ready) found else emptyList()
            },
            show = { shown += it },
        )
    }

    @Test
    fun aSearchMadeBeforeTheVectorsAreReadyIsAnsweredOnceTheyAre() = runTest {
        search()
        testScheduler.advanceTimeBy(1_000)
        assertEquals(listOf<List<ScoredTrack>?>(emptyList()), shown)

        // The analysis goes on: it is not asked for each step of it.
        repeat(5) { chunk ->
            index.value = Index(ready = false, done = chunk + 1)
            testScheduler.advanceTimeBy(1_000)
        }
        assertEquals(1, asked)

        index.value = Index(ready = true)
        testScheduler.advanceTimeBy(1_000)
        // Nothing is shown between the two answers.
        assertEquals(listOf<List<ScoredTrack>?>(emptyList(), found), shown)

        repeat(5) { chunk ->
            index.value = Index(ready = true, done = chunk + 1)
            testScheduler.advanceTimeBy(1_000)
        }
        assertEquals(2, asked)
    }

    @Test
    fun aSearchMadeWithTheVectorsReadyAsksOnce() = runTest {
        index.value = Index(ready = true)
        search()
        testScheduler.advanceTimeBy(1_000)
        // A pass made again for the same songs takes the readiness back for a while.
        index.value = Index(ready = false)
        testScheduler.advanceTimeBy(1_000)
        index.value = Index(ready = true)
        testScheduler.advanceTimeBy(1_000)

        assertEquals(1, asked)
        assertEquals(listOf<List<ScoredTrack>?>(found), shown)
    }

    @Test
    fun switchingSmartOnUnderAnOpenSearchAsksAndSwitchingItOffTakesTheAnswerBack() = runTest {
        smart.value = false
        index.value = Index(ready = true)
        search()
        testScheduler.advanceTimeBy(1_000)
        assertEquals(0, asked)
        assertEquals(listOf<List<ScoredTrack>?>(null), shown)

        smart.value = true
        testScheduler.advanceTimeBy(1_000)
        smart.value = false
        testScheduler.advanceTimeBy(1_000)
        assertEquals(1, asked)
        assertEquals(listOf(null, found, null), shown)
    }
}
