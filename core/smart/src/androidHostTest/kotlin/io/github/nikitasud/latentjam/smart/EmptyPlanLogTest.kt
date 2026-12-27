/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.test.runTest
import java.io.ByteArrayOutputStream
import java.io.PrintStream
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue

internal class EmptyPlanLogTest {
    @Test
    fun `an empty audio plan says in the log that the metadata queue was given instead`() = runTest {
        // Every candidate is another copy of the seed's song, so the audio plan has nothing to pick.
        val library = (0 until 64).map { i ->
            TrackDescriptor(
                TrackId("copy-$i"), title = "Same Song", artist = "Same Artist",
                genre = "Rock", audioUri = "test://copy-$i",
            )
        }
        val store = FakeIndexStore().apply {
            snapshots[MODEL] = library.mapIndexed { i, track ->
                track.id to FloatArray(AUDIO_EMBEDDING_DIM).also { it[i % AUDIO_EMBEDDING_DIM] = 1f; it[(i * 31 + 17) % AUDIO_EMBEDDING_DIM] += 0.3f }
            }.toMap()
        }
        val engine = DefaultSimilarityEngine(
            backend = FakeEmbeddingBackend(), index = InMemoryVectorIndex(AUDIO_EMBEDDING_DIM), store = store,
            config = SmartEngineConfig(embeddingDim = AUDIO_EMBEDDING_DIM, modelVersion = MODEL), dispatcher = Dispatchers.Default,
        )
        assertTrue(engine.initialize().isSuccess)

        val log = ByteArrayOutputStream()
        val out = System.out
        val queue = try {
            System.setOut(PrintStream(log, true, "UTF-8"))
            engine.smartQueue(library.first(), library.drop(1), 12)
        } finally {
            System.setOut(out)
        }
        val lines = log.toString("UTF-8").lines().filter { it.startsWith("SMART: queue=") }
        // The line written before the plan stays as it was; a second one names the queue that was given.
        assertTrue(lines.first().startsWith("SMART: queue=audio-geometry "), lines.toString())
        assertEquals("SMART: queue=metadata, the audio plan came out empty", lines.last(), lines.toString())
        assertEquals(2, lines.size, lines.toString())
        assertTrue(queue.isEmpty())
    }

    private companion object {
        const val MODEL = "empty-plan-test"
    }
}
