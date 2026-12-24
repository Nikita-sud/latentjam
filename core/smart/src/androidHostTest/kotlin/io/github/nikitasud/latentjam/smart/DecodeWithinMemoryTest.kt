/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart

import java.util.concurrent.Executors
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertIs
import kotlin.test.assertTrue
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.test.runTest

class DecodeWithinMemoryTest {
    /** As the backend decodes a window: on a worker of its lane. */
    private suspend fun decode(block: () -> String): String {
        val lane = DeadlineDecoding(ExecutorDecodeWorkers(1) { Thread(it).apply { isDaemon = true } })
        try {
            return decodeWithinMemory { lane.decode { block() } }
        } finally {
            lane.close()
        }
    }

    @Test
    fun aTrackThatDoesNotFitTheHeapFailsAsItsOwnFailure() = runTest {
        val failure = assertFailsWith<SmartEngineException> { decode { throw OutOfMemoryError("Failed to allocate 7756812 bytes") } }
        val error = assertIs<EngineError.AudioUnavailable>(failure.error)
        assertTrue(error.trackLocal, "counted by the app's retry ledger")
        assertFalse(error.isAnalysisTimeout(), "no sign that the storage hangs")
    }

    @Test
    fun everythingElseGoesOnAsItWas() = runTest {
        assertEquals("pcm", decode { "pcm" })
        assertFailsWith<IllegalStateException> { decode { error("the model") } }
        assertFailsWith<StackOverflowError> { decode { throw StackOverflowError() } }
        assertFailsWith<CancellationException> { decode { throw CancellationException("stopped") } }
    }
}
