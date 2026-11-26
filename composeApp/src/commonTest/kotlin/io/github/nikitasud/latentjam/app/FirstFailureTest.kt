/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.test.runTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertNull

internal class FirstFailureTest {
    @Test
    fun everyStepRunsAndTheFirstFailureIsTheAnswer() = runTest {
        // "Clear listening history": the second store cannot be emptied. The three after it are emptied all the
        // same, and the listener is told that not everything went.
        val ran = ArrayList<Int>()
        val failure = firstFailureOf(
            { ran += 1 },
            { ran += 2; error("the log is still there") },
            { ran += 3 },
            { ran += 4; error("another one") },
            { ran += 5 },
        )
        assertEquals(listOf(1, 2, 3, 4, 5), ran)
        assertEquals("the log is still there", failure?.message)
        assertNull(firstFailureOf({ ran += 6 }))
        // A cancellation is no failure of a step: it ends the whole.
        assertFailsWith<CancellationException> { firstFailureOf({ throw CancellationException("left") }, { ran += 7 }) }
        assertEquals(listOf(1, 2, 3, 4, 5, 6), ran)
    }
}
