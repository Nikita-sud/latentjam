/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart

import io.github.nikitasud.latentjam.smart.chain.MetadataFallbackQueue
import io.github.nikitasud.latentjam.smart.text.TextEncoder
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.test.runTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertTrue
import kotlin.time.Duration.Companion.minutes

internal class SmartQueueAvailabilityTest {
    @Test
    fun `upgrading audio never adopts equal width metadata or stale embeddings`() = runTest {
        val library = tracks(64)
        val old = "mnv4-960-clean-a0-fma-v1-p50q4aq"
        val stores = mutableMapOf<String, FakeIndexStore>()
        val audio = VersionedIndexStore("smart_index") { stores.getOrPut(it) { FakeIndexStore() } }
        val text = FakeIndexStore()
        audio.save(old, library.associate { track -> track.id to FloatArray(960).also { it[3] = 1f } })
        fun newEngine() = DefaultSimilarityEngine(
            backend = FakeEmbeddingBackend(library.mapIndexed { i, track -> track.id to vector(i) }.toMap().toMutableMap()),
            index = InMemoryVectorIndex(AUDIO_EMBEDDING_DIM), store = audio,
            config = SmartEngineConfig(modelVersion = AUDIO_MODEL_VERSION), dispatcher = Dispatchers.Default,
            textEncoder = TestTextEncoder(), textIndex = InMemoryVectorIndex(TextEncoder.TEXT_DIM), textStore = text,
        )
        val first = newEngine()
        first.initialize().getOrThrow()
        first.ensureMetadataVectors(library)
        assertEquals(library.size, first.metadataVectors().size)
        assertEquals(library.size, first.missingFromIndexOf(library))
        assertEquals(library.size, first.indexLibrary(library).indexed)
        first.persistPendingAnalysis()
        first.release()

        val next = newEngine()
        next.initialize().getOrThrow()
        next.synchronizeLibrary(library, pruneMissing = false)
        val id = library[1].id
        assertEquals(0, next.missingFromIndexOf(library))
        assertTrue(next.metadataVectors().getValue(id)[0] > 0.99f)
        assertTrue(requireNotNull(next.embedding(id))[1] > 0.9f)
        assertEquals(960, audio.load(old)?.get(id)?.size)
        val queue = next.smartQueue(library.first(), library.drop(1), 12)
        assertEquals(12, queue.toSet().size)
        assertTrue(library.first().id !in queue)
        next.release()
    }

    @Test
    fun `fully indexed library keeps refilling through its last remaining track`() = runTest(timeout = 20.minutes) {
        // This exhausts a real 3,000-track corpus through 250 queue plans on Dispatchers.Default;
        // virtual time cannot accelerate it. The limit is the one SmartNeverStopsTest gives the same
        // kind of work: the native debug build needs about a minute on an Apple Silicon Mac, and
        // GitHub's macOS runner, which runs this module's suite 2.8 times slower (27 minutes
        // against 9.5), went past the three minutes this test used to have on 2026-11-24.
        val library = tracks(3_000)
        val harness = harness(library, includeText = false)
        val byId = library.associateBy { it.id }
        val used = mutableSetOf(library.first().id)
        var seed = library.first()
        var calls = 0
        while (used.size < library.size) {
            val candidates = library.filter { it.id !in used }
            val queue = harness.engine.smartQueue(seed, candidates, 12)
            assertTrue(queue.isNotEmpty(), "Premature abstention with ${candidates.size} candidates")
            assertTrue(queue.all { it !in used })
            assertEquals(queue.size, queue.toSet().size)
            used.addAll(queue)
            seed = byId.getValue(queue.last())
            calls++
        }
        assertEquals(library.size, used.size)
        assertEquals(250, calls)
    }

    @Test
    fun `short indexed tail with unknown artists still uses its audio vectors`() = runTest {
        val library = tracks(64).map { it.copy(artist = null) }
        val harness = harness(library)
        val candidates = library.takeLast(22)
        val queue = harness.engine.smartQueue(library.first(), candidates, 12)
        assertEquals(12, queue.size)
        assertTrue(queue.all { id -> candidates.any { it.id == id } })
    }

    @Test
    fun `equal normalized titles by different artists do not exhaust the queue`() = runTest {
        val library = tracks(64).mapIndexed { i, track -> track.copy(title = "Intro (Version $i)") }
        val harness = harness(library)
        assertEquals(12, harness.engine.smartQueue(library.first(), library.drop(1), 12).size)
    }

    @Test
    fun `failed metadata checkpoint leaves audio recommendations available and remains retryable`() = runTest {
        val library = tracks(64)
        val harness = harness(library)
        val expected = harness.engine.smartQueue(library.first(), library.drop(1), 12)
        val pending = TrackDescriptor(TrackId("pending-metadata"), genre = "Folk")
        harness.textStore.saveFailuresRemaining = 2
        assertFailsWith<IllegalStateException> { harness.engine.ensureMetadataVectors(listOf(pending)) }
        val savesBeforeQuery = harness.textStore.saveCalls

        assertEquals(expected, harness.engine.smartQueue(library.first(), library.drop(1), 12))
        assertEquals(savesBeforeQuery + 1, harness.textStore.saveCalls)
        assertEquals(EngineState.Ready(64), harness.engine.state.value)
        harness.engine.persistPendingAnalysis()
        assertEquals(savesBeforeQuery + 2, harness.textStore.saveCalls)
        assertTrue(pending.id in harness.textStore.snapshots.getValue(TEXT_INDEX_VERSION))
    }

    @Test
    fun `failed audio checkpoint after embedding the seed still returns a queue`() = runTest {
        val library = tracks(64)
        val audioStore = FakeIndexStore().apply {
            snapshots[MODEL] = library.drop(1).mapIndexed { i, track -> track.id to vector(i + 1) }.toMap()
            saveFailuresRemaining = 1
        }
        val engine = DefaultSimilarityEngine(
            backend = FakeEmbeddingBackend(mutableMapOf(library.first().id to vector(0))),
            index = InMemoryVectorIndex(AUDIO_EMBEDDING_DIM),
            store = audioStore,
            config = SmartEngineConfig(embeddingDim = AUDIO_EMBEDDING_DIM, modelVersion = MODEL),
            dispatcher = Dispatchers.Default,
        )
        engine.initialize()
        assertEquals(12, engine.smartQueue(library.first(), library.drop(1), 12).size)
        assertEquals(EngineState.Ready(64), engine.state.value)
        assertEquals(1, audioStore.saveCalls)
        engine.persistPendingAnalysis()
        assertEquals(2, audioStore.saveCalls)
        assertEquals(64, audioStore.snapshots.getValue(MODEL).size)
    }

    @Test
    fun `query checkpoint cancellation propagates and does not discard pending metadata`() = runTest {
        val library = tracks(24)
        val backing = FakeIndexStore()
        var cancelSave = true
        val textStore = object : IndexStore by backing {
            override suspend fun saveSnapshot(modelVersion: String, snapshot: StoredIndexSnapshot) {
                if (cancelSave) throw CancellationException("cancelled checkpoint")
                backing.saveSnapshot(modelVersion, snapshot)
            }
        }
        val audioStore = FakeIndexStore().apply {
            snapshots[MODEL] = library.mapIndexed { i, track -> track.id to vector(i) }.toMap()
        }
        val engine = DefaultSimilarityEngine(
            backend = FakeEmbeddingBackend(), index = InMemoryVectorIndex(AUDIO_EMBEDDING_DIM), store = audioStore,
            config = SmartEngineConfig(embeddingDim = AUDIO_EMBEDDING_DIM, modelVersion = MODEL), dispatcher = Dispatchers.Default,
            textEncoder = TestTextEncoder(), textIndex = InMemoryVectorIndex(384), textStore = textStore,
        )
        engine.initialize()
        assertFailsWith<CancellationException> { engine.smartQueue(library.first(), library.drop(1), 12) }
        cancelSave = false
        engine.persistPendingAnalysis()
        assertTrue(library.first().id in backing.snapshots.getValue(TEXT_INDEX_VERSION))
    }

    @Test
    fun `a snapshot that runs out of memory plans from metadata and the next press from audio again`() = runTest {
        val library = tracks(64)
        val expected = harness(library).engine.smartQueue(library.first(), library.drop(1), 12)
        val index = FailingSnapshotIndex(InMemoryVectorIndex(AUDIO_EMBEDDING_DIM))
        val harness = harness(library, index = index)

        index.failure = HeapExhausted()
        val fallback = harness.engine.smartQueue(library.first(), library.drop(1), 12)
        assertEquals(12, fallback.size)
        assertEquals(MetadataFallbackQueue.build(library.first(), library.drop(1), 12, harness.textIndex), fallback)

        // The failed build left nothing behind: with the memory back, the press is the audio plan.
        index.failure = null
        assertEquals(expected, harness.engine.smartQueue(library.first(), library.drop(1), 12))
    }

    @Test
    fun `a plan that runs out of memory after its snapshot plans from metadata and the next press from audio again`() = runTest {
        val library = tracks(64)
        val expected = harness(library).engine.smartQueue(library.first(), library.drop(1), 12)
        // The clock is read after the snapshot is built, where the walk allocates its own arrays.
        var exhausted = true
        val clock = object : SmartClock {
            override fun timeFeatures(): FloatArray {
                if (exhausted) throw OutOfMemoryError()
                return SmartClock.timeFeatures()
            }
        }
        val harness = harness(library, clock = clock)

        val fallback = harness.engine.smartQueue(library.first(), library.drop(1), 12)
        assertEquals(12, fallback.size)
        assertEquals(MetadataFallbackQueue.build(library.first(), library.drop(1), 12, harness.textIndex), fallback)

        exhausted = false
        assertEquals(expected, harness.engine.smartQueue(library.first(), library.drop(1), 12))
    }

    @Test
    fun `an error in a plan that is not memory reaches the caller and is no metadata queue`() = runTest {
        // A VerifyError or NoClassDefFoundError from a shrunk build, an AssertionError, a StackOverflowError: a bug to
        // be seen, not a text-only SMART with a log line about memory.
        val library = tracks(64)
        val clock = object : SmartClock {
            override fun timeFeatures(): FloatArray = throw HeapExhausted()
        }
        val harness = harness(library, clock = clock)
        assertFailsWith<HeapExhausted> { harness.engine.smartQueue(library.first(), library.drop(1), 12) }
    }

    @Test
    fun `a snapshot that fails with an exception still reaches the caller`() = runTest {
        val library = tracks(64)
        val index = FailingSnapshotIndex(InMemoryVectorIndex(AUDIO_EMBEDDING_DIM))
        val harness = harness(library, index = index)
        index.failure = IllegalStateException("unreadable row")
        assertFailsWith<IllegalStateException> { harness.engine.smartQueue(library.first(), library.drop(1), 12) }
    }

    private data class Harness(
        val engine: DefaultSimilarityEngine,
        val textStore: FakeIndexStore,
        val textIndex: VectorIndex? = null,
    )

    private suspend fun harness(
        library: List<TrackDescriptor>,
        includeText: Boolean = true,
        index: VectorIndex = InMemoryVectorIndex(AUDIO_EMBEDDING_DIM),
        clock: SmartClock = SmartClock,
    ): Harness {
        val audioStore = FakeIndexStore().apply {
            snapshots[MODEL] = library.mapIndexed { i, track -> track.id to vector(i) }.toMap()
        }
        val textStore = FakeIndexStore()
        val textIndex = if (includeText) InMemoryVectorIndex(384) else null
        val engine = DefaultSimilarityEngine(
            backend = FakeEmbeddingBackend(), index = index, store = audioStore,
            config = SmartEngineConfig(embeddingDim = AUDIO_EMBEDDING_DIM, modelVersion = MODEL), dispatcher = Dispatchers.Default,
            textEncoder = if (includeText) TestTextEncoder() else null,
            textIndex = textIndex,
            textStore = if (includeText) textStore else null,
            clock = clock,
        )
        assertTrue(engine.initialize().isSuccess)
        if (includeText) engine.ensureMetadataVectors(library)
        assertEquals(EngineState.Ready(library.size), engine.state.value)
        return Harness(engine, textStore, textIndex)
    }

    /** Hands out its stored rows, the SMART snapshot's first read, only while [failure] is unset. */
    private class FailingSnapshotIndex(private val inner: InMemoryVectorIndex) : VectorIndex by inner {
        var failure: Throwable? = null

        override fun storedEntries(): Map<TrackId, FloatArray> {
            failure?.let { throw it }
            return inner.storedEntries()
        }

        /** The snapshot reads rows in place; it fails where it reads them. */
        override fun storedRow(id: TrackId): StoredVectorRow? {
            failure?.let { throw it }
            return inner.storedRow(id)
        }
    }

    /** What OutOfMemoryError is to common code, which cannot name it: an [Error]. */
    private class HeapExhausted : Error("test heap exhausted")

    /** The platform's own error, by the name the engine tells it by. */
    private class OutOfMemoryError : Error("out of memory")

    private class TestTextEncoder : TextEncoder {
        override suspend fun load() = Result.success(Unit)
        override fun encode(metadata: String) = FloatArray(384).also { it[0] = 1f }
        override fun close() = Unit
    }

    private fun tracks(count: Int) = (0 until count).map { i ->
        TrackDescriptor(
            TrackId("availability-$i"), title = "Track $i", artist = "Artist $i",
            genre = "Rock", audioUri = "test://availability-$i",
        )
    }

    private fun vector(i: Int) = FloatArray(AUDIO_EMBEDDING_DIM).also {
        it[i % AUDIO_EMBEDDING_DIM] = 1f
        it[(i * 31 + 17) % AUDIO_EMBEDDING_DIM] += 0.3f
    }

    private companion object {
        const val MODEL = "availability-test"
    }
}
