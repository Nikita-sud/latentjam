/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.asCoroutineDispatcher
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import java.util.concurrent.Executors
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue

/** One import at a time, whose end waits for a screen to show it. */
@OptIn(ExperimentalCoroutinesApi::class)
class VideoAudioImportRunTest {

    @Test
    fun `an import is busy until it ends and its outcome waits to be taken`() = runTest {
        val run = VideoAudioImportRun(backgroundScope)
        val gate = CompletableDeferred<VideoAudioImportOutcome>()

        assertTrue(run.start { gate.await() })
        runCurrent()
        assertTrue(run.busy.value)
        assertEquals(null, run.finished.value)

        gate.complete(VideoAudioImportOutcome.IMPORTED)
        runCurrent()

        assertFalse(run.busy.value)
        assertEquals(VideoAudioImportOutcome.IMPORTED, run.finished.value)
        // It stays until a screen has shown it, however long that takes.
        runCurrent()
        assertEquals(VideoAudioImportOutcome.IMPORTED, run.finished.value)
        run.acknowledge()
        assertEquals(null, run.finished.value)
    }

    @Test
    fun `a second import does not start while one runs`() = runTest {
        val run = VideoAudioImportRun(backgroundScope)
        val gate = CompletableDeferred<VideoAudioImportOutcome>()
        var second = false

        assertTrue(run.start { gate.await() })
        assertFalse(run.start { second = true; VideoAudioImportOutcome.IMPORTED })
        gate.complete(VideoAudioImportOutcome.NO_AUDIO)
        runCurrent()

        assertFalse(second)
        assertEquals(VideoAudioImportOutcome.NO_AUDIO, run.finished.value)
        // Once it is over the next one may start, and the old outcome does not outlive it.
        assertTrue(run.start { VideoAudioImportOutcome.IMPORTED })
        assertEquals(null, run.finished.value)
        runCurrent()
        assertEquals(VideoAudioImportOutcome.IMPORTED, run.finished.value)
    }

    @Test
    fun `a cancelled import ends without an outcome`() = runTest {
        val run = VideoAudioImportRun(backgroundScope)

        assertTrue(run.start { CompletableDeferred<VideoAudioImportOutcome>().await() })
        runCurrent()
        run.cancel()
        runCurrent()

        assertFalse(run.busy.value)
        assertEquals(null, run.finished.value)
        // Cancelling with nothing running is nothing.
        run.cancel()
        assertTrue(run.start { VideoAudioImportOutcome.IMPORTED })
    }

    @Test
    fun `an import that throws is a failed one`() = runTest {
        val run = VideoAudioImportRun(backgroundScope)

        assertTrue(run.start { throw IllegalStateException("the extractor gave up") })
        runCurrent()

        assertFalse(run.busy.value)
        assertEquals(VideoAudioImportOutcome.FAILED, run.finished.value)
    }

    @Test
    fun `an import that exhausts memory fails cleanly without escaping the run scope`() = runTest {
        val run = VideoAudioImportRun(backgroundScope)

        assertTrue(run.start { throw OutOfMemoryError("oversized sample buffer") })
        runCurrent()

        assertFalse(run.busy.value)
        assertEquals(VideoAudioImportOutcome.FAILED, run.finished.value)
    }

    @Test
    fun `a track published as the listener cancelled is an imported one`() = runTest {
        val worker = Executors.newSingleThreadExecutor { Thread(it, "import-worker") }.asCoroutineDispatcher()
        try {
            val run = VideoAudioImportRun(backgroundScope, worker)
            val ranOn = CompletableDeferred<String>()

            assertTrue(
                run.start {
                    // The tap lands while the track is being published: too late, it is in the library.
                    run.cancel()
                    ranOn.complete(Thread.currentThread().name)
                    VideoAudioImportOutcome.IMPORTED
                },
            )

            // The work runs where the run puts it, with nothing in between that could drop what it returned.
            // (With coroutine debugging on, the thread's name carries the coroutine's after it.)
            assertTrue(ranOn.await().startsWith("import-worker"))
            run.busy.first { !it }
            assertEquals(VideoAudioImportOutcome.IMPORTED, run.finished.value)
        } finally {
            worker.close()
        }
    }
}
