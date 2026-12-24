/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.library

import kotlinx.coroutines.launch
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.yield
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertTrue

class SlicedReadTest {
    @Test
    fun otherWorkOfTheThreadRunsBetweenSlices() = runTest {
        var frames = 0
        val drawing = launch { while (true) { frames++; yield() } }
        var mostAtOnce = 0
        var sinceFrame = 0
        var lastFrame = 0
        val read = readInSlices(revision = { 1 }, query = { (1..1_000).toList() }) { item ->
            if (frames != lastFrame) sinceFrame = 0
            lastFrame = frames
            mostAtOnce = maxOf(mostAtOnce, ++sinceFrame)
            item * 2
        }
        drawing.cancel()
        assertEquals((1..1_000).map { it * 2 }, read.items)
        assertEquals(1, read.steadyAt)
        assertTrue(mostAtOnce <= 50, "$mostAtOnce items in one go")
    }

    @Test
    fun aSourceThatChangedInAPauseIsReadFromTheStart() = runTest {
        var revision = 1
        var library = (1..120).toList()
        launch {
            revision = 2
            library = (1..120).filter { it != 3 }
        }
        val read = readInSlices(revision = { revision }, query = { library }) { it }
        assertEquals(library, read.items)
        assertFalse(3 in read.items)
        assertEquals(2, read.steadyAt)
    }

    @Test
    fun aSourceThatNeverRestsStillAnswersAndSaysSo() = runTest {
        var revision = 0
        var queries = 0
        val read = readInSlices(revision = { revision++ }, query = { queries++; (1..120).toList() }) { it }
        assertEquals((1..120).toList(), read.items)
        assertNull(read.steadyAt)
        assertEquals(3, queries)
    }

    @Test
    fun anItemReadAsNothingIsLeftOut() = runTest {
        assertEquals(listOf(2, 4), readInSlices({ 1 }, { listOf(1, 2, 3, 4) }) { it.takeIf { n -> n % 2 == 0 } }.items)
        assertTrue(readInSlices({ 1 }, { emptyList<Int>() }) { it }.items.isEmpty())
    }
}
