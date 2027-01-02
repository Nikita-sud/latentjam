/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart

import io.github.nikitasud.latentjam.smart.chain.PredictorRuntime
import io.github.nikitasud.latentjam.smart.chain.SmartSnapshot
import io.github.nikitasud.latentjam.smart.text.ArtistKnowledge
import io.github.nikitasud.latentjam.smart.text.AssetBytes
import io.github.nikitasud.latentjam.smart.text.EntityIndexBytes
import io.github.nikitasud.latentjam.smart.text.KnowledgePackBytes
import io.github.nikitasud.latentjam.smart.text.MusicEntityResolver
import io.github.nikitasud.latentjam.smart.text.TextEncoder
import io.github.nikitasud.latentjam.smart.personal.PersonalInputs
import io.github.nikitasud.latentjam.smart.personal.PersonalModel
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.test.runTest
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertFailsWith
import kotlin.test.assertIs
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

internal class DefaultSimilarityEngineTest {

    private val seed = TrackDescriptor(id = TrackId("seed"), audioUri = "test://seed")
    private val near = TrackDescriptor(id = TrackId("near"), audioUri = "test://near")
    private val far = TrackDescriptor(id = TrackId("far"), audioUri = "test://far")

    private class Harness {
        val backend = FakeEmbeddingBackend()
        val index = InMemoryVectorIndex(dim = 3)
        val store = FakeIndexStore()
        val engine = DefaultSimilarityEngine(
            backend = backend,
            index = index,
            store = store,
            config = SmartEngineConfig(embeddingDim = 3, modelVersion = "test-model"),
            dispatcher = Dispatchers.Default.limitedParallelism(1, "test-smart-engine"),
        )
    }

    private fun engine(
        backend: EmbeddingBackend,
        store: IndexStore,
        textEncoder: TextEncoder? = null,
        textIndex: VectorIndex? = null,
        textStore: IndexStore? = null,
        modelVersion: String = "test-model",
        artistKnowledge: ArtistKnowledge? = null,
    ) = DefaultSimilarityEngine(
        backend = backend,
        index = InMemoryVectorIndex(dim = 3),
        store = store,
        config = SmartEngineConfig(embeddingDim = 3, modelVersion = modelVersion),
        dispatcher = Dispatchers.Default.limitedParallelism(1, "restart-smart-engine"),
        textEncoder = textEncoder,
        textIndex = textIndex,
        textStore = textStore,
        artistKnowledge = artistKnowledge,
    )

    private fun Harness.registerTriangle() {
        backend.vectors[seed.id] = floatArrayOf(1f, 0f, 0f)
        backend.vectors[near.id] = floatArrayOf(0.9f, 0.1f, 0f)
        backend.vectors[far.id] = floatArrayOf(0f, 1f, 0f)
    }

    // ---------------------------------------------------------------- a restore that fails

    @Test
    fun aRestoreThatCannotReadKeepsTheStoredIndexAndEmbedsNothing() = runTest {
        val first = Harness()
        first.registerTriangle()
        first.engine.initialize()
        first.engine.indexLibrary(listOf(seed, near, far))
        val stored = first.store.snapshots.getValue("test-model").mapValues { it.value.toList() }
        val store = first.store
        val saves = store.saveCalls
        // Out of memory on launch and on the one retry: nothing is embedded or saved over the file.
        store.loadFailuresRemaining = 2
        val backend = FakeEmbeddingBackend().apply { vectors.putAll(first.backend.vectors) }
        val failing = engine(backend, store).apply { restoreRetryGap = kotlin.time.Duration.ZERO }
        assertTrue(failing.initialize().isSuccess)
        assertEquals(EngineState.Ready(indexedCount = 0), failing.state.value)
        val report = failing.indexLibrary(listOf(seed, near, far))
        assertEquals(0, report.indexed)
        assertEquals(saves, store.saveCalls)
        assertEquals(stored, store.snapshots.getValue("test-model").mapValues { it.value.toList() })
        // The next launch reads the same file.
        val next = engine(backend, store)
        next.initialize()
        assertEquals(EngineState.Ready(indexedCount = 3), next.state.value)
    }

    @Test
    fun aRestoreThatFailsOnceIsReadAgainBeforeIndexing() = runTest {
        val first = Harness()
        first.registerTriangle()
        first.engine.initialize()
        first.engine.indexLibrary(listOf(seed, near))
        first.store.loadFailuresRemaining = 1
        val backend = FakeEmbeddingBackend().apply { vectors.putAll(first.backend.vectors) }
        val engine = engine(backend, first.store).apply { restoreRetryGap = kotlin.time.Duration.ZERO }
        engine.initialize()
        assertEquals(EngineState.Ready(indexedCount = 0), engine.state.value)
        val report = engine.indexLibrary(listOf(seed, near, far))
        // The retry restored seed and near; only far is new.
        assertEquals(1, report.indexed)
        assertEquals(3, first.store.snapshots.getValue("test-model").size)
    }

    @Test
    fun aSmartPressReadsAStoredIndexThatTheLaunchAndThePassCouldNotRead() = runTest {
        val first = Harness()
        first.registerTriangle()
        first.engine.initialize()
        first.engine.indexLibrary(listOf(seed, near, far))
        val store = first.store
        // Out of memory on launch and on the indexing pass's one retry.
        store.loadFailuresRemaining = 2
        val backend = FakeEmbeddingBackend().apply { vectors.putAll(first.backend.vectors) }
        val engine = engine(backend, store).apply { restoreRetryGap = kotlin.time.Duration.ZERO }
        engine.initialize()
        assertEquals(0, engine.indexLibrary(listOf(seed, near, far)).indexed)
        assertTrue(engine.audioIndexUnreadable)

        val queue = engine.smartQueue(seed, listOf(seed, near, far), length = 2)

        // The press read the file: nothing was embedded for it, and the index is whole for the rest of the session.
        assertEquals(0, backend.embedCalls)
        assertFalse(engine.audioIndexUnreadable)
        assertEquals(EngineState.Ready(indexedCount = 3), engine.state.value)
        // And the queue is the one an engine that read the file at launch builds.
        assertEquals(first.engine.smartQueue(seed, listOf(seed, near, far), length = 2), queue)
    }

    @Test
    fun aRestoreRetryStillReadsAfterASeedWasEmbeddedOnDemand() = runTest {
        val first = Harness()
        first.registerTriangle()
        first.engine.initialize()
        first.engine.indexLibrary(listOf(seed, near))
        val store = first.store
        store.loadFailuresRemaining = 1
        val backend = FakeEmbeddingBackend().apply { vectors.putAll(first.backend.vectors) }
        val engine = engine(backend, store)
        engine.initialize()
        // A SMART press before the first indexing chunk embeds its seed into the empty index.
        engine.smartQueue(seed, listOf(seed, near, far), length = 1)
        assertEquals(1, backend.embedCalls)

        val report = engine.indexLibrary(listOf(seed, near, far))

        // The retry read the file: near is restored, not embedded again; only far is new.
        assertEquals(3, store.loadCalls)
        assertEquals(1, report.indexed)
        assertEquals(2, backend.embedCalls)
        assertEquals(setOf(seed.id, near.id, far.id), store.snapshots.getValue("test-model").keys)
    }

    @Test
    fun rebuildAfterAnUnreadableStoredIndexAnalysesTheLibraryThisSession() = runTest {
        val first = Harness()
        first.registerTriangle()
        first.engine.initialize()
        first.engine.indexLibrary(listOf(seed, near, far))
        val store = first.store
        // Out of memory on launch and on the one retry: analysis waits for the stored file.
        store.loadFailuresRemaining = 2
        val backend = FakeEmbeddingBackend().apply { vectors.putAll(first.backend.vectors) }
        val engine = engine(backend, store)
        engine.initialize()
        assertEquals(0, engine.indexLibrary(listOf(seed, near, far)).indexed)
        val saves = store.saveCalls

        // Rebuild analysis deletes the file, so nothing is left to protect and the library is analysed now.
        engine.clearAnalysis()
        val report = engine.indexLibrary(listOf(seed, near, far))

        assertEquals(3, report.indexed)
        assertTrue(store.saveCalls > saves)
        assertEquals(setOf(seed.id, near.id, far.id), store.snapshots.getValue("test-model").keys)
    }

    @Test
    fun anAudioIndexUnreadableAfterItsRetryIsReportedUntilAnalysisIsRebuilt() = runTest {
        val first = Harness()
        first.registerTriangle()
        first.engine.initialize()
        first.engine.indexLibrary(listOf(seed, near, far))
        val store = first.store
        store.loadFailuresRemaining = 2
        val backend = FakeEmbeddingBackend().apply { vectors.putAll(first.backend.vectors) }
        val engine = engine(backend, store)
        engine.initialize()
        // The launch read failed, but its retry has not run yet.
        assertFalse(engine.audioIndexUnreadable)

        engine.indexLibrary(listOf(seed, near, far))
        assertTrue(engine.audioIndexUnreadable)

        engine.clearAnalysis()
        assertFalse(engine.audioIndexUnreadable)
    }

    @Test
    fun aRetryReadCancelledMidReadIsTriedAgainByTheNextPass() = runTest {
        val first = Harness()
        first.registerTriangle()
        first.engine.initialize()
        first.engine.indexLibrary(listOf(seed, near))
        val store = first.store
        store.loadFailuresRemaining = 1
        val engine = engine(FakeEmbeddingBackend().apply { vectors.putAll(first.backend.vectors) }, store)
        engine.initialize()
        store.cancelNextLoad = true
        assertFailsWith<CancellationException> { engine.indexLibrary(listOf(seed, near, far)) }

        val report = engine.indexLibrary(listOf(seed, near, far))

        // The retry still ran: seed and near restored, far analysed, the file saved with all three.
        assertEquals(1, report.indexed)
        assertFalse(engine.audioIndexUnreadable)
        assertEquals(3, store.snapshots.getValue("test-model").size)
    }

    @Test
    fun anAudioIndexReadOnItsRetryIsNotReportedUnreadable() = runTest {
        val first = Harness()
        first.registerTriangle()
        first.engine.initialize()
        first.engine.indexLibrary(listOf(seed, near))
        first.store.loadFailuresRemaining = 1
        val engine = engine(FakeEmbeddingBackend().apply { vectors.putAll(first.backend.vectors) }, first.store)
        engine.initialize()

        engine.indexLibrary(listOf(seed, near, far))

        assertFalse(engine.audioIndexUnreadable)
    }

    @Test
    fun anUnreadableMetadataIndexIsEncodedAgainThisSession() = runTest {
        val rock = seed.copy(genre = "Rock")
        val textStore = FakeIndexStore().apply {
            snapshots[TEXT_INDEX_VERSION] = mapOf(rock.id to FloatArray(TextEncoder.TEXT_DIM).also { it[0] = 1f })
            loadFailuresRemaining = 1
        }
        val engine = engine(
            backend = FakeEmbeddingBackend(mutableMapOf(seed.id to floatArrayOf(1f, 0f, 0f))),
            store = FakeIndexStore(),
            textEncoder = FakeTextEncoder(),
            textIndex = InMemoryVectorIndex(TextEncoder.TEXT_DIM),
            textStore = textStore,
        )
        engine.initialize()
        engine.indexLibrary(listOf(rock))

        // A quick, deterministic re-encode: the session has its metadata vectors and saves them again.
        assertTrue(textStore.saveCalls > 0, "the re-encoded metadata vectors were saved")
        assertEquals(setOf(rock.id), textStore.snapshots[TEXT_INDEX_VERSION]?.keys)
        assertFalse(engine.audioIndexUnreadable)
    }

    @Test
    fun tracksSharingAMetadataStringAreEncodedOnceAndStoreTheSameRows() = runTest {
        // An album: three tracks whose text string is the same ("Rock; Band").
        val album = listOf(seed, near, far).map { it.copy(genre = "Rock", artist = "Band") }
        val other = TrackDescriptor(id = TrackId("other"), audioUri = "test://other", genre = "Dance", artist = "DJ")
        val encoder = FakeTextEncoder()
        val textStore = FakeIndexStore()
        val engine = engine(
            backend = FakeEmbeddingBackend(
                mutableMapOf(
                    seed.id to floatArrayOf(1f, 0f, 0f), near.id to floatArrayOf(0.9f, 0.1f, 0f),
                    far.id to floatArrayOf(0f, 1f, 0f), other.id to floatArrayOf(0f, 0f, 1f),
                ),
            ),
            store = FakeIndexStore(),
            textEncoder = encoder,
            textIndex = InMemoryVectorIndex(TextEncoder.TEXT_DIM),
            textStore = textStore,
        )
        engine.initialize()
        engine.indexLibrary(album + other)

        assertEquals(listOf("Rock; Band", "Dance; DJ"), encoder.encodedMetadata)
        val rows = assertNotNull(textStore.snapshots[TEXT_INDEX_VERSION])
        assertEquals((album + other).map { it.id }, rows.keys.toList())
        val fresh = FakeTextEncoder()
        for (track in album + other) {
            val expected = fresh.encode(if (track === other) "Dance; DJ" else "Rock; Band")
            assertContentEquals(expected, rows.getValue(track.id), "row ${track.id.value}")
        }
    }

    @Test
    fun aFailedTextEncodeIsNeverReusedAndACachedRowIsACopy() = runTest {
        val album = listOf(seed, near, far).map { it.copy(genre = "Rock", artist = "Band") }
        var calls = 0
        // Fails the first time, then returns a vector that is not unit length (so the store normalises it).
        val encoder = object : TextEncoder {
            override suspend fun load(): Result<Unit> = Result.success(Unit)
            override fun encode(metadata: String): FloatArray? =
                if (calls++ == 0) null else FloatArray(TextEncoder.TEXT_DIM) { (it % 7 + 1).toFloat() }
            override fun close() = Unit
        }
        val textIndex = InMemoryVectorIndex(TextEncoder.TEXT_DIM)
        val engine = engine(
            backend = FakeEmbeddingBackend(
                mutableMapOf(seed.id to floatArrayOf(1f, 0f, 0f), near.id to floatArrayOf(0.9f, 0.1f, 0f), far.id to floatArrayOf(0f, 1f, 0f)),
            ),
            store = FakeIndexStore(),
            textEncoder = encoder,
            textIndex = textIndex,
            textStore = FakeIndexStore(),
        )
        engine.initialize()
        engine.indexLibrary(album)
        // The failure was not cached: the second track encoded again, and the third reused that output.
        assertEquals(2, calls)
        assertTrue(seed.id !in textIndex)
        val second = assertNotNull(textIndex.vector(near.id))
        assertContentEquals(second, assertNotNull(textIndex.vector(far.id)))
    }

    @Test
    fun aFailedRestoreIsReadAgainByALaterAudioReadAfterTheGap() = runTest {
        val first = Harness()
        first.registerTriangle()
        first.engine.initialize()
        first.engine.indexLibrary(listOf(seed, near, far))
        first.store.loadFailuresRemaining = 1
        val engine = engine(FakeEmbeddingBackend(), first.store).apply { restoreRetryGap = kotlin.time.Duration.ZERO }
        engine.initialize()
        assertEquals(EngineState.Ready(indexedCount = 0), engine.state.value)
        // A press's audio read retries the load and finds every row.
        assertEquals(3, engine.audioRows(listOf(seed.id, near.id, far.id)).vectors.size)
        assertEquals(EngineState.Ready(indexedCount = 3), engine.state.value)
    }

    @Test
    fun rowsReadInPlaceStayWhatTheyWereWhenTheirTracksAreReplacedOrRemoved() = runTest {
        val harness = Harness()
        harness.registerTriangle()
        harness.engine.initialize()
        harness.engine.indexLibrary(listOf(seed, near, far))
        val copied = listOf(seed, near, far).associate { it.id to assertNotNull(harness.engine.embedding(it.id)) }

        val rows = harness.engine.storedAudioRows(listOf(seed, near, far, far.copy(id = TrackId("not indexed"))))
        harness.index.upsert(near.id, floatArrayOf(0f, 0f, 1f))
        harness.index.remove(far.id)
        harness.engine.clearAnalysis()

        assertEquals(copied.keys, rows.keys)
        for ((id, vector) in copied) assertContentEquals(vector, rows.getValue(id).toFloatArray())
    }

    @Test
    fun theSoundOfAFileReplacedSinceIsNotReadAsItsOwn() = runTest {
        val harness = Harness()
        harness.registerTriangle()
        harness.engine.initialize()
        harness.engine.indexLibrary(listOf(seed, near, far))
        // The same track with another file under it, before the next sync has dropped what was analysed.
        val replaced = near.copy(sourceRevision = "another recording")
        assertEquals(setOf(seed.id, far.id), harness.engine.storedAudioRows(listOf(seed, replaced, far)).keys)
    }

    // ---------------------------------------------------------------- initialize

    @Test
    fun initializeTransitionsToReady() = runTest {
        val harness = Harness()
        assertEquals(EngineState.Uninitialized, harness.engine.state.value)
        assertTrue(harness.engine.initialize().isSuccess)
        assertEquals(EngineState.Ready(indexedCount = 0), harness.engine.state.value)
    }

    @Test
    fun initializeIsIdempotentAndNeverTouchesTheAudioBackend() = runTest {
        val harness = Harness()
        assertTrue(harness.engine.initialize().isSuccess)
        assertTrue(harness.engine.initialize().isSuccess)
        assertEquals(0, harness.backend.loadModelCalls, "launch must not pay for the audio model")
    }

    @Test
    fun preparingAudioAnalysisLoadsTheModelOnceAndOnlyOnAReadyEngine() = runTest {
        val harness = Harness()
        harness.engine.prepareAudioAnalysis()
        assertEquals(0, harness.backend.loadModelCalls, "nothing is loaded before the engine is ready")
        assertTrue(harness.engine.initialize().isSuccess)
        harness.engine.prepareAudioAnalysis()
        harness.engine.prepareAudioAnalysis()
        assertEquals(1, harness.backend.loadModelCalls)
    }

    @Test
    fun brokenAudioModelFailsPerOperationNotStartup() = runTest {
        val harness = Harness()
        harness.registerTriangle()
        harness.backend.loadModelResult =
            Result.failure(SmartEngineException(EngineError.ModelUnavailable))

        // A corrupt audio model must not brick the engine: restored vectors and
        // the metadata fallback still serve queries without it.
        assertTrue(harness.engine.initialize().isSuccess)
        assertEquals(EngineState.Ready(indexedCount = 0), harness.engine.state.value)

        // The failure surfaces, typed, on the operation that actually needed the model…
        val report = harness.engine.indexLibrary(listOf(seed, near))
        assertEquals(0, report.indexed)
        assertEquals(2, report.failed)
        assertTrue(report.errors.values.all { it == EngineError.ModelUnavailable })
        assertEquals(EngineState.Ready(indexedCount = 0), harness.engine.state.value)

        // …and is never latched: the next operation retries the load.
        harness.backend.loadModelResult = Result.success(Unit)
        val retried = harness.engine.indexLibrary(listOf(seed, near))
        assertEquals(2, retried.indexed)
        assertEquals(2, harness.backend.loadModelCalls)
    }

    @Test
    fun fullyIndexedLibraryNeverLoadsTheAudioModel() = runTest {
        val harness = Harness()
        harness.store.snapshots["test-model"] = mapOf(
            seed.id to floatArrayOf(1f, 0f, 0f),
            near.id to floatArrayOf(0.9f, 0.1f, 0f),
            far.id to floatArrayOf(0f, 1f, 0f),
        )
        harness.engine.initialize()

        val features = assertNotNull(
            harness.engine.libraryMixFeatures(listOf(seed.id, near.id, far.id)),
        )
        assertEquals(3, features.vectorSpace.size)
        assertTrue(features.semantics.isEmpty())
        val report = harness.engine.indexLibrary(listOf(seed, near, far))
        assertEquals(3, report.skipped)
        val result = harness.engine.nextTrack(ListeningContext(seed = seed))
        assertEquals(near.id, assertIs<NextTrackResult.Match>(result).trackId)
        assertEquals(
            0,
            harness.backend.loadModelCalls,
            "restored vectors and optional background mix semantics must keep the model lazy",
        )
        assertEquals(0, harness.backend.loadSemanticModelCalls)
    }

    @Test
    fun explicitSemanticMixOptInMayLoadTheModelForUsefulClassification() = runTest {
        val harness = Harness()
        harness.store.snapshots["test-model"] = mapOf(
            seed.id to floatArrayOf(1f, 0f, 0f),
        )
        harness.engine.initialize()

        assertNotNull(
            harness.engine.libraryMixFeatures(
                ids = listOf(seed.id),
                loadMissingSemantics = true,
            ),
        )

        assertEquals(0, harness.backend.loadModelCalls, "semantic routing must not load audio")
        assertEquals(1, harness.backend.loadSemanticModelCalls)
    }

    @Test
    fun audioModelLoadsOnceAcrossEmbeddingBatches() = runTest {
        val harness = Harness()
        harness.registerTriangle()
        harness.engine.initialize()

        harness.engine.indexLibrary(listOf(seed, near))
        harness.engine.indexLibrary(listOf(seed, near, far))

        assertEquals(1, harness.backend.loadModelCalls)
        assertEquals(EngineState.Ready(indexedCount = 3), harness.engine.state.value)
    }

    @Test
    fun `unchanged audio decode failure survives restart without loading model again`() = runTest {
        val store = FakeIndexStore()
        val broken = TrackDescriptor(
            id = TrackId("broken-file"),
            audioUri = "content://media/42",
            durationMs = 12_345,
            sourceRevision = "android-mediastore-v1:100:200:3",
        )
        val firstBackend = FakeEmbeddingBackend().apply {
            failures[broken.id] = EngineError.InvalidAudio("decoder rejected test input")
        }
        val first = engine(firstBackend, store)
        first.initialize()

        val firstReport = first.indexLibrary(listOf(broken))

        assertEquals(1, firstReport.failed)
        assertIs<EngineError.InvalidAudio>(firstReport.errors[broken.id])
        assertEquals(1, firstBackend.loadModelCalls)
        assertEquals(1, firstBackend.embedCalls)
        assertEquals(setOf(broken.id), store.failureSnapshots["test-model"]?.keys)

        val restartedBackend = FakeEmbeddingBackend(
            mutableMapOf(broken.id to floatArrayOf(1f, 0f, 0f)),
        )
        val restarted = engine(restartedBackend, store)
        restarted.initialize()
        restarted.synchronizeLibrary(listOf(broken))

        assertEquals(0, restarted.missingFromIndex(listOf(broken.id)))
        val rememberedReport = restarted.indexLibrary(listOf(broken))
        assertEquals(1, rememberedReport.failed)
        assertIs<EngineError.InvalidAudio>(rememberedReport.errors[broken.id])
        assertEquals(0, restartedBackend.loadModelCalls)
        assertEquals(0, restartedBackend.embedCalls)
    }

    @Test
    fun `tracks without audio URI never load the model and remain remembered`() = runTest {
        val store = FakeIndexStore()
        val protected = TrackDescriptor(
            id = TrackId("protected-library-row"),
            audioUri = null,
            durationMs = 12_345,
            sourceRevision = "protected-v1",
        )
        val firstBackend = FakeEmbeddingBackend()
        val first = engine(firstBackend, store)
        first.initialize()

        val firstReport = first.indexLibrary(listOf(protected))

        assertIs<EngineError.InvalidAudio>(firstReport.errors[protected.id])
        assertEquals(0, firstBackend.loadModelCalls)
        assertEquals(0, firstBackend.embedCalls)
        assertEquals(setOf(protected.id), store.failureSnapshots["test-model"]?.keys)

        val restartedBackend = FakeEmbeddingBackend()
        val restarted = engine(restartedBackend, store)
        restarted.initialize()
        restarted.synchronizeLibrary(listOf(protected))
        assertEquals(0, restarted.missingFromIndex(listOf(protected.id)))
        assertIs<EngineError.InvalidAudio>(
            restarted.indexLibrary(listOf(protected)).errors[protected.id],
        )
        assertEquals(0, restartedBackend.loadModelCalls)
        assertEquals(0, restartedBackend.embedCalls)
    }

    @Test
    fun `unindexed seed without audio URI never loads model for direct or smart query`() = runTest {
        val store = FakeIndexStore().apply {
            snapshots["test-model"] = mapOf(
                near.id to floatArrayOf(0.9f, 0.1f, 0f),
                far.id to floatArrayOf(0f, 1f, 0f),
            )
        }
        val backend = FakeEmbeddingBackend()
        val engine = engine(backend, store)
        engine.initialize()
        val protectedSeed = TrackDescriptor(
            id = TrackId("protected-seed"),
            title = "Protected seed",
            genre = "Rock",
            audioUri = null,
        )

        assertIs<EngineError.InvalidAudio>(
            assertIs<NextTrackResult.Failure>(
                engine.nextTrack(ListeningContext(seed = protectedSeed)),
            ).error,
        )
        engine.smartQueue(protectedSeed, listOf(near, far), length = 1)
        assertEquals(0, backend.loadModelCalls)
        assertEquals(0, backend.embedCalls)
    }

    @Test
    fun `ambiguous empty scan preserves remembered audio failure until authoritative scan`() = runTest {
        val store = FakeIndexStore()
        val broken = TrackDescriptor(
            id = TrackId("permission-hidden-failure"),
            audioUri = "content://media/73",
            sourceRevision = "android-mediastore-v1:10:20:3",
        )
        val firstBackend = FakeEmbeddingBackend().apply {
            failures[broken.id] = EngineError.InvalidAudio("unsupported stream")
        }
        val first = engine(firstBackend, store)
        first.initialize()
        first.indexLibrary(listOf(broken))

        val restarted = engine(FakeEmbeddingBackend(), store)
        restarted.initialize()
        restarted.synchronizeLibrary(emptyList(), pruneMissing = false)

        assertEquals(setOf(broken.id), store.failureSnapshots["test-model"]?.keys)
        assertEquals(
            1,
            restarted.missingFromIndex(listOf(broken.id)),
            "legacy untyped markers are intentionally retried after classification migration",
        )

        restarted.synchronizeLibrary(emptyList(), pruneMissing = true)

        assertTrue(store.failureSnapshots["test-model"].orEmpty().isEmpty())
        assertEquals(1, restarted.missingFromIndex(listOf(broken.id)))
    }

    @Test
    fun `changed failed track is retried and replaces its failure marker`() = runTest {
        val store = FakeIndexStore()
        val original = TrackDescriptor(
            id = TrackId("replaced-file"),
            audioUri = "file:///music/replaced.mp3",
            durationMs = 1_000,
            sourceRevision = "size=10|mtime=20",
        )
        val firstBackend = FakeEmbeddingBackend().apply {
            failures[original.id] = EngineError.InvalidAudio("truncated")
        }
        val first = engine(firstBackend, store)
        first.initialize()
        first.indexLibrary(listOf(original))

        val changed = original.copy(sourceRevision = "size=12|mtime=21")
        val restartedBackend = FakeEmbeddingBackend(
            mutableMapOf(changed.id to floatArrayOf(0f, 1f, 0f)),
        )
        val restarted = engine(restartedBackend, store)
        restarted.initialize()
        restarted.synchronizeLibrary(listOf(changed))

        assertEquals(1, restarted.missingFromIndex(listOf(changed.id)))
        val report = restarted.indexLibrary(listOf(changed))
        assertEquals(1, report.indexed)
        assertEquals(0, report.failed)
        assertEquals(1, restartedBackend.loadModelCalls)
        assertEquals(1, restartedBackend.embedCalls)
        assertTrue(store.failureSnapshots["test-model"].orEmpty().isEmpty())
        assertContentEquals(floatArrayOf(0f, 1f, 0f), restarted.embedding(changed.id))
    }

    @Test
    fun `backend failures stay retryable across restart`() = runTest {
        val store = FakeIndexStore()
        val track = TrackDescriptor(
            TrackId("transient-backend-failure"),
            audioUri = "test://transient-backend-failure",
        )
        val first = engine(FakeEmbeddingBackend(), store)
        first.initialize()
        assertIs<EngineError.BackendFailure>(first.indexLibrary(listOf(track)).errors[track.id])
        assertTrue(store.failureSnapshots["test-model"].orEmpty().isEmpty())

        val restartedBackend = FakeEmbeddingBackend(
            mutableMapOf(track.id to floatArrayOf(1f, 0f, 0f)),
        )
        val restarted = engine(restartedBackend, store)
        restarted.initialize()
        restarted.synchronizeLibrary(listOf(track))

        assertEquals(1, restarted.indexLibrary(listOf(track)).indexed)
        assertEquals(1, restartedBackend.loadModelCalls)
        assertEquals(1, restartedBackend.embedCalls)
    }

    @Test
    fun `temporary audio failure stays retryable across restart`() = runTest {
        val store = FakeIndexStore()
        val track = TrackDescriptor(
            TrackId("temporarily-unreadable"),
            audioUri = "test://temporarily-unreadable",
        )
        val firstBackend = FakeEmbeddingBackend().apply {
            failures[track.id] = EngineError.AudioUnavailable("permission temporarily unavailable")
        }
        val first = engine(firstBackend, store)
        first.initialize()

        assertIs<EngineError.AudioUnavailable>(first.indexLibrary(listOf(track)).errors[track.id])
        assertTrue(store.failureSnapshots["test-model"].orEmpty().isEmpty())

        val restartedBackend = FakeEmbeddingBackend(
            mutableMapOf(track.id to floatArrayOf(1f, 0f, 0f)),
        )
        val restarted = engine(restartedBackend, store)
        restarted.initialize()
        restarted.synchronizeLibrary(listOf(track))

        assertEquals(1, restarted.missingFromIndex(listOf(track.id)))
        assertEquals(1, restarted.indexLibrary(listOf(track)).indexed)
        assertEquals(1, restartedBackend.loadModelCalls)
        assertEquals(1, restartedBackend.embedCalls)
    }

    @Test
    fun `explicit retry clears unchanged invalid-audio marker durably`() = runTest {
        val store = FakeIndexStore()
        val track = TrackDescriptor(
            id = TrackId("retry-invalid-audio"),
            audioUri = "file:///music/retry.mp3",
            sourceRevision = "size=10|mtime=20",
        )
        val failedBackend = FakeEmbeddingBackend().apply {
            failures[track.id] = EngineError.InvalidAudio("no decodable audio")
        }
        val first = engine(failedBackend, store)
        first.initialize()
        first.indexLibrary(listOf(track))
        assertEquals(setOf(track.id), store.failureSnapshots["test-model"]?.keys)

        val retryBackend = FakeEmbeddingBackend(
            mutableMapOf(track.id to floatArrayOf(0f, 1f, 0f)),
        )
        val retrying = engine(retryBackend, store)
        retrying.initialize()
        retrying.synchronizeLibrary(listOf(track))

        assertEquals(1, retrying.retryFailedTracks(listOf(track.id, track.id)))
        assertTrue(store.failureSnapshots["test-model"].orEmpty().isEmpty())
        assertEquals(1, retrying.missingFromIndex(listOf(track.id)))
        assertEquals(1, retrying.indexLibrary(listOf(track)).indexed)
        assertEquals(1, retryBackend.loadModelCalls)
        assertEquals(1, retryBackend.embedCalls)
    }

    @Test
    fun `legacy untyped failure marker is retried`() = runTest {
        val store = FakeIndexStore().apply {
            snapshots["test-model"] = emptyMap()
            failureSnapshots["test-model"] = mapOf(
                seed.id to "audio-v1|legacy-marker-from-untyped-failure-cache",
            )
        }
        val backend = FakeEmbeddingBackend(
            mutableMapOf(seed.id to floatArrayOf(1f, 0f, 0f)),
        )
        val restarted = engine(backend, store)
        restarted.initialize()

        restarted.synchronizeLibrary(listOf(seed))

        assertEquals(1, restarted.missingFromIndex(listOf(seed.id)))
        assertTrue(store.failureSnapshots["test-model"].orEmpty().isEmpty())
        assertEquals(1, restarted.indexLibrary(listOf(seed)).indexed)
    }

    // --------------------------------------------------------------- indexLibrary

    @Test
    fun indexLibraryEmbedsAndReports() = runTest {
        val harness = Harness()
        harness.registerTriangle()
        val unknown = TrackDescriptor(id = TrackId("unknown"), audioUri = "test://unknown")
        harness.engine.initialize()

        val report = harness.engine.indexLibrary(listOf(seed, near, far, unknown))

        assertEquals(3, report.indexed)
        assertEquals(1, report.failed)
        assertIs<EngineError.BackendFailure>(report.errors[unknown.id])
        assertEquals(EngineState.Ready(indexedCount = 3), harness.engine.state.value)
    }

    @Test
    fun indexLibraryWithoutInitializeFailsEveryTrack() = runTest {
        val harness = Harness()
        harness.registerTriangle()
        val report = harness.engine.indexLibrary(listOf(seed, near))
        assertEquals(0, report.indexed)
        assertEquals(2, report.failed)
        assertTrue(report.errors.values.all { it == EngineError.ModelUnavailable })
    }

    @Test
    fun indexLibraryRejectsWrongDimensionVectors() = runTest {
        val harness = Harness()
        harness.registerTriangle()
        harness.backend.vectors[far.id] = floatArrayOf(1f, 0f) // wrong dim
        harness.engine.initialize()

        val report = harness.engine.indexLibrary(listOf(seed, near, far))

        assertEquals(2, report.indexed)
        assertEquals(1, report.failed)
        assertIs<EngineError.BackendFailure>(report.errors[far.id])
    }

    @Test
    fun libraryMixMatrixCannotMutateTheLiveIndex() = runTest {
        val harness = Harness()
        harness.registerTriangle()
        harness.engine.initialize()
        harness.engine.indexLibrary(listOf(seed, near))

        val space = assertNotNull(harness.engine.libraryMixVectors(listOf(seed.id, near.id)))
        val detached = assertNotNull(space.vector(seed.id))
        assertContentEquals(floatArrayOf(1f, 0f, 0f), detached)
        detached[0] = 0f

        assertContentEquals(floatArrayOf(1f, 0f, 0f), harness.engine.embedding(seed.id))
    }

    // ----------------------------------------------------------------- nextTrack

    @Test
    fun nextTrackReturnsNearestNeighbor() = runTest {
        val harness = Harness()
        harness.registerTriangle()
        harness.engine.initialize()
        harness.engine.indexLibrary(listOf(seed, near, far))

        val result = harness.engine.nextTrack(ListeningContext(seed = seed))

        val match = assertIs<NextTrackResult.Match>(result)
        assertEquals(near.id, match.trackId)
        assertTrue(match.similarity > 0.9f)
    }

    @Test
    fun nextTrackUsesStoredSeedVectorWithoutReEmbedding() = runTest {
        val harness = Harness()
        harness.registerTriangle()
        harness.engine.initialize()
        harness.engine.indexLibrary(listOf(seed, near, far))
        val embedCallsAfterIndexing = harness.backend.embedCalls

        harness.engine.nextTrack(ListeningContext(seed = seed))

        assertEquals(embedCallsAfterIndexing, harness.backend.embedCalls)
    }

    @Test
    fun nextTrackEmbedsUnindexedSeedOnTheFly() = runTest {
        val harness = Harness()
        harness.registerTriangle()
        harness.engine.initialize()
        harness.engine.indexLibrary(listOf(near, far)) // seed NOT indexed
        val embedCallsAfterIndexing = harness.backend.embedCalls

        val result = harness.engine.nextTrack(ListeningContext(seed = seed))

        assertEquals(near.id, assertIs<NextTrackResult.Match>(result).trackId)
        assertEquals(embedCallsAfterIndexing + 1, harness.backend.embedCalls)
    }

    @Test
    fun nextTrackHonorsExclusions() = runTest {
        val harness = Harness()
        harness.registerTriangle()
        harness.engine.initialize()
        harness.engine.indexLibrary(listOf(seed, near, far))

        val skippingNear = harness.engine.nextTrack(
            ListeningContext(seed = seed, recentTrackIds = listOf(near.id)),
        )
        assertEquals(far.id, assertIs<NextTrackResult.Match>(skippingNear).trackId)

        val skippingEverything = harness.engine.nextTrack(
            ListeningContext(
                seed = seed,
                recentTrackIds = listOf(near.id),
                excludedTrackIds = setOf(far.id),
            ),
        )
        assertEquals(NextTrackResult.NoCandidates, skippingEverything)
    }

    @Test
    fun nextTrackFailsTypedWhenNotReadyOrNotIndexed() = runTest {
        val harness = Harness()
        harness.registerTriangle()

        val beforeInitialize = harness.engine.nextTrack(ListeningContext(seed = seed))
        assertEquals(NextTrackResult.Failure(EngineError.ModelUnavailable), beforeInitialize)

        harness.engine.initialize()
        val beforeIndexing = harness.engine.nextTrack(ListeningContext(seed = seed))
        assertEquals(NextTrackResult.Failure(EngineError.NotIndexed), beforeIndexing)
    }

    @Test
    fun nextTrackPropagatesBackendFailureForUnknownSeed() = runTest {
        val harness = Harness()
        harness.registerTriangle()
        harness.engine.initialize()
        harness.engine.indexLibrary(listOf(near, far))

        val unknownSeed = TrackDescriptor(
            id = TrackId("not-registered"),
            audioUri = "test://not-registered",
        )
        val result = harness.engine.nextTrack(ListeningContext(seed = unknownSeed))

        assertIs<EngineError.BackendFailure>(assertIs<NextTrackResult.Failure>(result).error)
    }

    // ------------------------------------------------------------------- release

    @Test
    fun releaseResetsEngineAndAllowsReInitialize() = runTest {
        val harness = Harness()
        harness.registerTriangle()
        harness.engine.initialize()
        harness.engine.indexLibrary(listOf(seed, near, far))

        harness.engine.release()

        assertEquals(EngineState.Uninitialized, harness.engine.state.value)
        assertTrue(harness.backend.closed)
        assertEquals(
            NextTrackResult.Failure(EngineError.ModelUnavailable),
            harness.engine.nextTrack(ListeningContext(seed = seed)),
        )

        assertTrue(harness.engine.initialize().isSuccess)
        // release() clears the in-memory index but NOT the persisted snapshot:
        // re-initialize restores the three indexed tracks from the store, and the
        // restored vectors mean the audio model is not reloaded either.
        assertEquals(EngineState.Ready(indexedCount = 3), harness.engine.state.value)
        assertEquals(1, harness.backend.loadModelCalls)
    }

    /** Finish the audio work, then run a lifecycle operation before the engine installs this chunk. */
    private fun beforeIndexCommit(action: suspend () -> Unit): EmbeddingBackend =
        object : EmbeddingBackend by FakeEmbeddingBackend() {
            override fun takeInferenceLock(lock: kotlinx.coroutines.sync.Mutex): Boolean = true

            override suspend fun embedEach(
                tracks: List<TrackDescriptor>,
                onResult: suspend (TrackDescriptor, Result<FloatArray>) -> Unit,
            ) {
                for (track in tracks) onResult(track, Result.success(floatArrayOf(1f, 0f, 0f)))
                action()
            }
        }

    @Test
    fun aStaleChunkCannotReopenTextOrRestoreReadyAfterReleaseOrClear() = runTest {
        for (release in listOf(true, false)) {
            lateinit var subject: DefaultSimilarityEngine
            val backend = beforeIndexCommit {
                if (release) subject.release() else subject.clearAnalysis()
            }
            val text = FakeTextEncoder()
            val store = FakeIndexStore()
            subject = engine(backend, FakeIndexStore(), text, InMemoryVectorIndex(TextEncoder.TEXT_DIM), store)
            subject.initialize()
            val report = subject.indexLibrary(listOf(seed.copy(genre = "Rock")))

            assertEquals(0, report.indexed)
            assertEquals(if (release) EngineState.Uninitialized else EngineState.Ready(0), subject.state.value)
            assertEquals(0, text.loads)
            assertTrue(subject.metadataVectors().isEmpty())
            assertEquals(0, store.saveCalls)
        }
    }

    @Test
    fun aRescanDuringAudioIndexingKeepsOnlyCurrentMetadata() = runTest {
        val edited = seed.copy(genre = "Dance")
        lateinit var subject: DefaultSimilarityEngine
        val backend = beforeIndexCommit { subject.synchronizeLibrary(listOf(edited), pruneMissing = true) }
        val text = FakeTextEncoder()
        subject = engine(backend, FakeIndexStore(), text, InMemoryVectorIndex(TextEncoder.TEXT_DIM), FakeIndexStore())
        subject.initialize()
        val report = subject.indexLibrary(listOf(seed.copy(genre = "Rock"), near.copy(genre = "Jazz")))

        assertEquals(1, report.indexed)
        assertEquals(setOf(seed.id), subject.metadataVectors().keys)
        assertEquals(listOf("Dance"), text.encodedMetadata)
    }

    // --------------------------------------------------------------- persistence

    @Test
    fun initializeRestoresPersistedSnapshot() = runTest {
        val harness = Harness()
        harness.store.snapshots["test-model"] = mapOf(
            near.id to floatArrayOf(0.9f, 0.1f, 0f),
            far.id to floatArrayOf(0f, 1f, 0f),
        )
        harness.registerTriangle()

        harness.engine.initialize()

        assertEquals(EngineState.Ready(indexedCount = 2), harness.engine.state.value)
        // Query works purely from restored vectors: seed embeds on the fly,
        // neighbors come from the snapshot.
        val result = harness.engine.nextTrack(ListeningContext(seed = seed))
        assertEquals(near.id, assertIs<NextTrackResult.Match>(result).trackId)
    }

    @Test
    fun `cancelled audio snapshot restore propagates instead of latching an empty ready engine`() =
        runTest {
            val backing = FakeIndexStore().apply {
                snapshots["test-model"] = mapOf(near.id to floatArrayOf(0.9f, 0.1f, 0f))
            }
            var cancelRestore = true
            val store = object : IndexStore by backing {
                override suspend fun loadSnapshot(modelVersion: String): StoredIndexSnapshot? {
                    if (cancelRestore) throw CancellationException("cancelled restore")
                    return backing.loadSnapshot(modelVersion)
                }

                // The engine restores by streaming rows; a cancelled restore cancels there.
                override suspend fun loadRows(
                    modelVersion: String,
                    row: (id: TrackId, vector: FloatArray, identity: String?) -> Unit,
                ): Map<TrackId, String>? {
                    if (cancelRestore) throw CancellationException("cancelled restore")
                    return backing.loadRows(modelVersion, row)
                }
            }
            val engine = engine(FakeEmbeddingBackend(), store)

            assertFailsWith<CancellationException> { engine.initialize() }

            assertEquals(
                EngineState.Initializing,
                engine.state.value,
                "cancellation must not be published as Ready(0)",
            )

            // Not latched: the next attempt restores the snapshot that was never read.
            cancelRestore = false
            assertTrue(engine.initialize().isSuccess)
            assertEquals(EngineState.Ready(indexedCount = 1), engine.state.value)
        }

    @Test
    fun `cancelled metadata snapshot restore propagates instead of latching an empty ready engine`() =
        runTest {
            val textStore = object : IndexStore by FakeIndexStore() {
                override suspend fun loadSnapshot(modelVersion: String): StoredIndexSnapshot? {
                    throw CancellationException("cancelled metadata restore")
                }

                override suspend fun loadRows(
                    modelVersion: String,
                    row: (id: TrackId, vector: FloatArray, identity: String?) -> Unit,
                ): Map<TrackId, String>? = throw CancellationException("cancelled metadata restore")
            }
            val engine = engine(
                backend = FakeEmbeddingBackend(),
                store = FakeIndexStore(),
                textEncoder = FakeTextEncoder(),
                textIndex = InMemoryVectorIndex(TextEncoder.TEXT_DIM),
                textStore = textStore,
            )

            assertFailsWith<CancellationException> { engine.initialize() }

            assertEquals(
                EngineState.Initializing,
                engine.state.value,
                "cancellation must not be published as Ready(0)",
            )
        }

    @Test
    fun clearAnalysisDeletesMemoryAndPersistedSnapshotWithoutUnloadingModel() = runTest {
        val harness = Harness()
        harness.registerTriangle()
        harness.engine.initialize()
        harness.engine.indexLibrary(listOf(seed, near))
        assertTrue(harness.store.snapshots.isNotEmpty())

        harness.engine.clearAnalysis()

        assertEquals(EngineState.Ready(indexedCount = 0), harness.engine.state.value)
        assertEquals(null, harness.engine.embedding(seed.id))
        assertTrue(harness.store.snapshots.isEmpty())
        assertEquals(1, harness.backend.loadModelCalls, "clearing analysis must not reload the model")
    }

    @Test
    fun `cancelled clear analysis propagates instead of reporting a clear failure`() = runTest {
        val backing = FakeIndexStore()
        val store = object : IndexStore by backing {
            override suspend fun clear() {
                throw CancellationException("cancelled clear")
            }
        }
        val engine = engine(
            FakeEmbeddingBackend(mutableMapOf(seed.id to floatArrayOf(1f, 0f, 0f))),
            store,
        )
        engine.initialize()
        engine.indexLibrary(listOf(seed))

        assertFailsWith<CancellationException> { engine.clearAnalysis() }

        // The clear was cancelled, not failed: nothing was deleted and the live index survives.
        assertEquals(EngineState.Ready(indexedCount = 1), engine.state.value)
        assertNotNull(engine.embedding(seed.id))
        assertEquals(setOf(seed.id), backing.snapshots["test-model"]?.keys)
    }

    @Test
    fun `a clear cancelled after its deletion writes both snapshots back from memory`() = runTest {
        // The audio store deletes its snapshot, then the caller's scope is cancelled on the way back.
        val audioBacking = FakeIndexStore()
        val audioStore = object : IndexStore by audioBacking {
            override suspend fun clear() {
                audioBacking.clear()
                throw CancellationException("cancelled after deletion")
            }
        }
        val textStore = FakeIndexStore()
        val engine = engine(
            backend = FakeEmbeddingBackend(mutableMapOf(seed.id to floatArrayOf(1f, 0f, 0f))),
            store = audioStore,
            textEncoder = FakeTextEncoder(),
            textIndex = InMemoryVectorIndex(TextEncoder.TEXT_DIM),
            textStore = textStore,
        )
        engine.initialize()
        engine.indexLibrary(listOf(seed.copy(genre = "Rock")))

        assertFailsWith<CancellationException> { engine.clearAnalysis() }
        assertTrue(audioBacking.snapshots.isEmpty(), "the fixture must delete before cancelling")
        assertNotNull(engine.embedding(seed.id))

        // The next checkpoint repairs the deletion; the two snapshots stay one generation.
        engine.persistPendingAnalysis()

        assertEquals(setOf(seed.id), audioBacking.snapshots["test-model"]?.keys)
        assertEquals(setOf(seed.id), textStore.snapshots[TEXT_INDEX_VERSION]?.keys)
    }

    @Test
    fun indexLibrarySkipsAlreadyIndexedTracks() = runTest {
        val harness = Harness()
        harness.registerTriangle()
        harness.engine.initialize()
        harness.engine.indexLibrary(listOf(seed, near))
        val embedCallsAfterFirst = harness.backend.embedCalls

        val report = harness.engine.indexLibrary(listOf(seed, near, far))

        assertEquals(1, report.indexed, "only the new track embeds")
        assertEquals(2, report.skipped)
        assertEquals(0, report.failed)
        assertEquals(embedCallsAfterFirst + 1, harness.backend.embedCalls)
    }

    @Test
    fun indexLibraryPersistsSnapshotAfterBatch() = runTest {
        val harness = Harness()
        harness.registerTriangle()
        harness.engine.initialize()

        harness.engine.indexLibrary(listOf(seed, near, far))

        assertEquals(1, harness.store.saveCalls)
        assertEquals(3, harness.store.snapshots["test-model"]?.size)
    }

    @Test
    fun synchronizeLibraryPrunesStalePersistedFingerprintsAndUpdatesState() = runTest {
        val harness = Harness()
        harness.registerTriangle()
        harness.engine.initialize()
        harness.engine.indexLibrary(listOf(seed, near, far))

        val removed = harness.engine.synchronizeLibrary(listOf(seed, near))

        assertEquals(1, removed)
        assertEquals(null, harness.engine.embedding(far.id))
        assertEquals(EngineState.Ready(indexedCount = 2), harness.engine.state.value)
        assertEquals(setOf(seed.id, near.id), harness.store.snapshots["test-model"]?.keys)
    }

    @Test
    fun aTrackOutOfSightKeepsItsAnalysisAndATrackThatIsGoneLosesIt() = runTest {
        val harness = Harness()
        harness.registerTriangle()
        harness.engine.initialize()
        harness.engine.indexLibrary(listOf(seed, near, far))

        // near is hidden (or its folder is switched off); far was deleted.
        val removed = harness.engine.synchronizeLibrary(listOf(seed), pruneMissing = true, notShown = setOf(near.id))

        assertEquals(1, removed)
        assertNotNull(harness.engine.embedding(near.id))
        assertEquals(null, harness.engine.embedding(far.id))
        assertEquals(setOf(seed.id, near.id), harness.store.snapshots["test-model"]?.keys)
        assertEquals(EngineState.Ready(indexedCount = 1), harness.engine.state.value, "the shown tracks analysed")
        // A partial scan cannot list what is out of sight, and takes nothing away.
        harness.engine.synchronizeLibrary(listOf(seed), pruneMissing = false)
        assertEquals(EngineState.Ready(indexedCount = 1), harness.engine.state.value)
        // Shown again: there at once.
        assertEquals(0, harness.engine.synchronizeLibrary(listOf(seed, near), pruneMissing = true))
        assertEquals(EngineState.Ready(indexedCount = 2), harness.engine.state.value)
        assertEquals(0, harness.engine.missingFromIndexOf(listOf(seed, near)))
    }

    @Test
    fun ambiguousPartialScanPreservesMissingVectorsButInvalidatesChangedVisibleRows() = runTest {
        val harness = Harness()
        harness.registerTriangle()
        harness.engine.initialize()
        harness.engine.indexLibrary(listOf(seed, near, far))
        val changedSeed = seed.copy(audioUri = "file:///changed-seed.mp3")

        val removed = harness.engine.synchronizeLibrary(
            library = listOf(changedSeed),
            pruneMissing = false,
        )

        assertEquals(1, removed, "the supplied changed row is still reconciled")
        assertEquals(null, harness.engine.embedding(seed.id))
        assertNotNull(harness.engine.embedding(near.id))
        assertNotNull(harness.engine.embedding(far.id))
        assertEquals(setOf(near.id, far.id), harness.store.snapshots["test-model"]?.keys)
    }

    @Test
    fun ambiguousEmptyScanPreservesDurableVectors() = runTest {
        val harness = Harness()
        harness.registerTriangle()
        harness.engine.initialize()
        harness.engine.indexLibrary(listOf(seed, near, far))

        val removed = harness.engine.synchronizeLibrary(emptyList(), pruneMissing = false)

        assertEquals(0, removed)
        assertEquals(EngineState.Ready(indexedCount = 3), harness.engine.state.value)
        assertEquals(setOf(seed.id, near.id, far.id), harness.store.snapshots["test-model"]?.keys)
    }

    @Test
    fun authoritativeEmptyScanClearsDurableVectors() = runTest {
        val harness = Harness()
        harness.registerTriangle()
        harness.engine.initialize()
        harness.engine.indexLibrary(listOf(seed, near, far))

        val removed = harness.engine.synchronizeLibrary(emptyList(), pruneMissing = true)

        assertEquals(3, removed)
        assertEquals(EngineState.Ready(indexedCount = 0), harness.engine.state.value)
        assertEquals(emptySet(), harness.store.snapshots["test-model"]?.keys)
    }

    @Test
    fun decoderChangeLetsFailedTracksRetryAndKeepsSuccessfulEmbeddings() = runTest {
        val tracks = listOf(seed, near)
        val first = Harness()
        first.backend.vectors[seed.id] = floatArrayOf(1f, 0f, 0f)
        first.engine.initialize()
        first.engine.synchronizeLibrary(tracks)
        first.engine.indexLibrary(listOf(seed))
        first.engine.rememberAudioFailures(listOf(near))
        assertEquals(setOf(near.id), first.engine.rememberedAudioFailures(tracks).keys)
        first.engine.release()

        val updated = object : EmbeddingBackend by FakeEmbeddingBackend(), DecoderRevision {
            override val failureRevision = "new-decoders"
        }
        val restarted = engine(updated, first.store)
        restarted.initialize()
        restarted.synchronizeLibrary(tracks)
        assertTrue(restarted.rememberedAudioFailures(tracks).isEmpty())
        assertEquals(0, restarted.missingFromIndex(listOf(seed.id)))
        assertEquals(1, restarted.missingFromIndex(listOf(near.id)))
        restarted.release()
    }

    @Test
    fun soundSearchCanBeFirstAfterRestoreAndRetriesACancelledLoad() = runTest {
        val audio = FloatArray(AUDIO_EMBEDDING_DIM).also { it[0] = 1f }
        var loads = 0
        var broken = false
        val encoder = object : TextEncoder by FakeTextEncoder() {
            override val supportsSoundSearch = true
            override suspend fun load(): Result<Unit> =
                if (++loads == 1) Result.failure(CancellationException("cancelled")) else Result.success(Unit)
            override fun encodeAudioQuery(query: String): FloatArray =
                if (broken) error("no memory") else audio.copyOf()
        }
        val engine = DefaultSimilarityEngine(
            backend = FakeEmbeddingBackend(),
            index = InMemoryVectorIndex(AUDIO_EMBEDDING_DIM),
            store = FakeIndexStore().apply { snapshots[AUDIO_MODEL_VERSION] = mapOf(seed.id to audio) },
            config = SmartEngineConfig(modelVersion = AUDIO_MODEL_VERSION),
            dispatcher = Dispatchers.Default.limitedParallelism(1, "lazy-sound-search"),
            textEncoder = encoder,
        )
        engine.initialize()
        assertTrue(engine.supportsSoundSearch)
        assertEquals(emptyList(), engine.soundSearch(" ", 1))
        assertEquals(0, loads)
        assertFailsWith<CancellationException> { engine.soundSearch("rock", 1) }
        repeat(2) { assertEquals(seed.id, engine.soundSearch("rock", 1)?.single()?.trackId) }
        assertEquals(2, loads)
        broken = true
        assertEquals(null, engine.soundSearch("rock", 1), "a failure is not \"nothing found\"")
        engine.release()
    }

    @Test
    fun missingEncoderDoesNotReopenForEachQueryOrInvalidateStoredRows() = runTest {
        val store = FakeIndexStore().apply {
            snapshots[TEXT_INDEX_VERSION] = mapOf(seed.id to FloatArray(TextEncoder.TEXT_DIM).also { it[0] = 1f })
        }
        var loads = 0
        val failed = object : TextEncoder by FakeTextEncoder() {
            override suspend fun load(): Result<Unit> {
                loads++
                return Result.failure(IllegalStateException("missing model"))
            }
        }
        val engine = engine(FakeEmbeddingBackend(), FakeIndexStore(), failed, InMemoryVectorIndex(TextEncoder.TEXT_DIM), store)
        engine.initialize()
        assertEquals(0, loads)
        repeat(2) { assertTrue(engine.semanticSearch("rock", 1).isEmpty()) }
        assertEquals(1, loads)
        engine.release()
        assertEquals(setOf(seed.id), store.snapshots[TEXT_INDEX_VERSION]?.keys)
    }

    @Test
    fun aTextEncoderThatFailedToLoadOnceIsTriedAgainLater() = runTest {
        val store = FakeIndexStore().apply {
            snapshots[TEXT_INDEX_VERSION] = mapOf(seed.id to FloatArray(TextEncoder.TEXT_DIM).also { it[0] = 1f })
        }
        var loads = 0
        val encoder = object : TextEncoder by FakeTextEncoder() {
            override suspend fun load(): Result<Unit> =
                if (++loads == 1) Result.failure(IllegalStateException("no memory")) else Result.success(Unit)
        }
        val engine = engine(FakeEmbeddingBackend(), FakeIndexStore(), encoder, InMemoryVectorIndex(TextEncoder.TEXT_DIM), store)
            .apply { textEncoderRetryGap = kotlin.time.Duration.ZERO }
        engine.initialize()
        assertTrue(engine.semanticSearch("rock", 1).isEmpty())
        repeat(2) { assertEquals(seed.id, engine.semanticSearch("rock", 1).single().trackId) }
        assertEquals(2, loads)
        engine.release()
    }

    @Test
    fun openingSearchWarmsOnceWithoutEncodingOrStartingAudio() = runTest {
        val store = FakeIndexStore().apply {
            snapshots[TEXT_INDEX_VERSION] = mapOf(seed.id to FloatArray(TextEncoder.TEXT_DIM).also { it[0] = 1f })
        }
        val backend = FakeEmbeddingBackend()
        val encoder = FakeTextEncoder()
        val engine = engine(backend, FakeIndexStore(), encoder, InMemoryVectorIndex(TextEncoder.TEXT_DIM), store)
        engine.warmSearch()
        assertEquals(EngineState.Uninitialized, engine.state.value)
        engine.initialize()
        assertEquals(0, encoder.loads)

        repeat(2) { engine.warmSearch() }
        assertEquals(1, encoder.loads)
        assertTrue(encoder.encodedMetadata.isEmpty())
        assertEquals(seed.id, engine.semanticSearch("guitars", 1).single().trackId)
        assertEquals(1, encoder.loads)
        assertEquals(0, backend.loadModelCalls)

        engine.release()
        engine.warmSearch()
        assertEquals(1, encoder.loads)
        assertEquals(EngineState.Uninitialized, engine.state.value)
    }

    @Test
    fun semanticSearchEncodesTheQueryAgainstTheStoredTextIndex() = runTest {
        val textEncoder = FakeTextEncoder()
        val engine = DefaultSimilarityEngine(
            backend = FakeEmbeddingBackend(),
            index = InMemoryVectorIndex(dim = 3),
            store = FakeIndexStore(),
            config = SmartEngineConfig(embeddingDim = 3, modelVersion = "semantic-test"),
            dispatcher = Dispatchers.Default.limitedParallelism(1, "semantic-test-engine"),
            textEncoder = textEncoder,
            textIndex = InMemoryVectorIndex(dim = TextEncoder.TEXT_DIM),
            textStore = FakeIndexStore(),
        )
        val rock = TrackDescriptor(TrackId("rock"), genre = "Rock", artist = "Band")
        val dance = TrackDescriptor(TrackId("dance"), genre = "Dance", artist = "DJ")
        engine.initialize()
        assertTrue(engine.semanticSearch("guitars", 2).isEmpty())
        assertEquals(0, textEncoder.loads)
        engine.ensureMetadataVectors(listOf(dance, rock))

        val results = engine.semanticSearch("guitars", limit = 2)

        assertEquals(1, textEncoder.loads)
        assertEquals(rock.id, results.first().trackId)
        assertTrue(results.first().score > results.last().score)
    }

    @Test
    fun engineBKeepsArtistInSearchTextIndexWhileStagingArtistFreeSemanticVectors() = runTest {
        val textEncoder = FakeTextEncoder()
        val semStore = FakeIndexStore()
        val openedRowStores = mutableListOf<String>()
        val engine = DefaultSimilarityEngine(
            backend = FakeEmbeddingBackend(),
            index = InMemoryVectorIndex(dim = 3),
            store = FakeIndexStore(),
            config = SmartEngineConfig(embeddingDim = 3, modelVersion = "engineb-text-test", engineB = true),
            dispatcher = Dispatchers.Default.limitedParallelism(1, "engineb-text-engine"),
            textEncoder = textEncoder,
            textIndex = InMemoryVectorIndex(dim = TextEncoder.TEXT_DIM),
            textStore = FakeIndexStore(),
            scratchRows = RowStoreFactory { dim, name ->
                openedRowStores += name
                HeapRowStore(dim)
            },
            semTextStore = semStore,
        )
        val queen = TrackDescriptor(TrackId("q1"), genre = "Rock", artist = "Queen", title = "Bohemian Rhapsody")
        engine.initialize()
        engine.ensureMetadataVectors(listOf(queen))

        assertTrue("sem_text" in openedRowStores, "semTextIndex uses RowStoreFactory so Android maps it off heap: $openedRowStores")
        assertTrue(textEncoder.encodedMetadata.any { it.contains("Queen") }, "search textIndex keeps artist even with engineB: ${textEncoder.encodedMetadata}")
        assertTrue(textEncoder.encodedMetadata.any { !it.contains("Queen") && it.contains("Rock") }, "engineB also stages artist-free semantic vector: ${textEncoder.encodedMetadata}")
        assertTrue(semStore.snapshots.values.single().containsKey(queen.id))
        assertEquals(listOf(queen.id), engine.semanticSearch("Queen", limit = 2).map { it.trackId })
    }

    @Test
    fun synchronizeLibraryReencodesChangedMetadataForSemanticSearch() = runTest {
        val textEncoder = FakeTextEncoder()
        val engine = DefaultSimilarityEngine(
            backend = FakeEmbeddingBackend(),
            index = InMemoryVectorIndex(dim = 3),
            store = FakeIndexStore(),
            config = SmartEngineConfig(embeddingDim = 3, modelVersion = "metadata-refresh-test"),
            dispatcher = Dispatchers.Default.limitedParallelism(1, "metadata-refresh-engine"),
            textEncoder = textEncoder,
            textIndex = InMemoryVectorIndex(dim = TextEncoder.TEXT_DIM),
            textStore = FakeIndexStore(),
        )
        val original = TrackDescriptor(TrackId("same-id"), genre = "Dance", artist = "DJ")
        val edited = original.copy(genre = "Rock", artist = "Band")
        engine.initialize()
        engine.ensureMetadataVectors(listOf(original))
        val scoreBefore = engine.semanticSearch("guitars", limit = 1).single().score

        engine.synchronizeLibrary(listOf(edited))
        engine.ensureMetadataVectors(listOf(edited))
        val scoreAfter = engine.semanticSearch("guitars", limit = 1).single().score

        assertTrue(scoreBefore < 0.1f)
        assertTrue(scoreAfter > 0.99f)
    }

    @Test
    fun synchronizeLibraryReembedsChangedAudioSourceWithTheSameId() = runTest {
        val harness = Harness()
        harness.registerTriangle()
        val original = seed.copy(audioUri = "file:///old", durationMs = 1_000)
        val replaced = original.copy(audioUri = "file:///new", durationMs = 2_000)
        harness.engine.initialize()
        harness.engine.indexLibrary(listOf(original))
        val callsBefore = harness.backend.embedCalls

        val removed = harness.engine.synchronizeLibrary(listOf(replaced))
        val report = harness.engine.indexLibrary(listOf(replaced))

        assertEquals(1, removed)
        assertEquals(1, report.indexed)
        assertEquals(callsBefore + 1, harness.backend.embedCalls)
    }

    @Test
    fun `restart invalidates audio vector when same source gets a new content revision`() = runTest {
        val store = FakeIndexStore()
        val id = TrackId("opaque,|\u0000id")
        val original = TrackDescriptor(
            id = id,
            audioUri = "file:///same/path",
            durationMs = 1_000,
            sourceRevision = "size=10|mtime=20",
        )
        val changed = original.copy(sourceRevision = "size=10|mtime=21")
        val firstBackend = FakeEmbeddingBackend(mutableMapOf(id to floatArrayOf(1f, 0f, 0f)))
        val first = engine(firstBackend, store)
        first.initialize()
        first.indexLibrary(listOf(original))

        val secondBackend = FakeEmbeddingBackend(mutableMapOf(id to floatArrayOf(0f, 1f, 0f)))
        val restarted = engine(secondBackend, store)
        restarted.initialize()
        assertNotNull(restarted.embedding(id), "the persisted vector restores before reconciliation")

        assertEquals(1, restarted.synchronizeLibrary(listOf(changed)))
        assertEquals(null, restarted.embedding(id))
        val report = restarted.indexLibrary(listOf(changed))
        assertEquals(1, report.indexed)
        assertEquals(1, secondBackend.embedCalls)
        assertContentEquals(floatArrayOf(0f, 1f, 0f), restarted.embedding(id))
    }

    @Test
    fun `restart reuses audio vector when persisted identity is unchanged`() = runTest {
        val store = FakeIndexStore()
        val track = TrackDescriptor(
            id = TrackId("same"),
            audioUri = "content://media/1",
            durationMs = 1_000,
            sourceRevision = "android-mediastore-v1:10:20:30",
        )
        val firstBackend = FakeEmbeddingBackend(
            mutableMapOf(track.id to floatArrayOf(1f, 0f, 0f)),
        )
        val first = engine(firstBackend, store)
        first.initialize()
        first.indexLibrary(listOf(track))

        val secondBackend = FakeEmbeddingBackend()
        val restarted = engine(secondBackend, store)
        restarted.initialize()

        assertEquals(0, restarted.synchronizeLibrary(listOf(track)))
        val report = restarted.indexLibrary(listOf(track))
        assertEquals(1, report.skipped)
        assertEquals(0, secondBackend.embedCalls)
        assertContentEquals(floatArrayOf(1f, 0f, 0f), restarted.embedding(track.id))
    }

    @Test
    fun `only one-window tracks stored by 0_9_3 are analysed again`() = runTest {
        val store = FakeIndexStore()
        val short = TrackDescriptor(id = TrackId("short"), audioUri = "content://media/2", durationMs = 6_000, sourceRevision = "r")
        val long = TrackDescriptor(id = TrackId("long"), audioUri = "content://media/3", durationMs = 200_000, sourceRevision = "r")
        val first = engine(FakeEmbeddingBackend(mutableMapOf(short.id to floatArrayOf(1f, 0f, 0f), long.id to floatArrayOf(0f, 1f, 0f))), store)
        first.initialize()
        first.indexLibrary(listOf(short, long))
        // As 0.9.3 recorded it (a raw identity reads as its digest): the short track's vector came from a zero-padded
        // window.
        store.identitySnapshots["test-model"] = mapOf(
            short.id to "audio-v1|17:content://media/2|4:6000|1:r",
            long.id to "audio-v1|17:content://media/3|6:200000|1:r",
        )

        val backend = FakeEmbeddingBackend(mutableMapOf(short.id to floatArrayOf(0f, 0f, 1f)))
        val restarted = engine(backend, store)
        restarted.initialize()
        assertEquals(1, restarted.synchronizeLibrary(listOf(short, long)))
        assertEquals(1, restarted.indexLibrary(listOf(short, long)).indexed)
        assertEquals(1, backend.embedCalls)
        assertContentEquals(floatArrayOf(0f, 1f, 0f), restarted.embedding(long.id))
    }

    @Test
    fun `rows recorded under an iOS container that has since moved are kept`() = runTest {
        val oldRoot = "file:///private/var/mobile/Containers/Data/Application/0A1B2C3D-4E5F-6071-8293-A4B5C6D7E8F9/"
        val newRoot = "file:///private/var/mobile/Containers/Data/Application/FFFFFFFF-0000-1111-2222-333333333333/"
        fun track(name: String, root: String, revision: String = "ios-import-v1:10:20") = TrackDescriptor(
            id = TrackId("Imported/$name.mp3"), audioUri = "${root}Documents/Imported/$name.mp3", durationMs = 200_000, sourceRevision = revision,
        )
        fun legacy(track: TrackDescriptor, version: String) = buildString {
            append(version)
            for (field in listOf(track.audioUri, track.durationMs.toString(), track.sourceRevision)) append('|').append(field!!.length).append(':').append(field)
        }
        val kept = track("kept", oldRoot)
        val edited = track("edited", oldRoot)
        val failed = track("failed", oldRoot)
        // As 0.9.3 recorded them: absolute URLs in the old container.
        fun store() = FakeIndexStore().apply {
            snapshots["test-model"] = mapOf(kept.id to floatArrayOf(1f, 0f, 0f), edited.id to floatArrayOf(0f, 1f, 0f))
            identitySnapshots["test-model"] = mapOf(kept.id to legacy(kept, "audio-v1"), edited.id to legacy(edited, "audio-v1"))
            failureSnapshots["test-model"] = mapOf(failed.id to legacy(failed, "audio-failure-v2"))
        }
        val now = listOf(track("kept", newRoot), track("edited", newRoot, revision = "ios-import-v1:11:21"), track("failed", newRoot))

        // The old root is known (from the loudness cache): the unchanged rows stay, the edited file is analysed again.
        val withRoot = store()
        val backend = FakeEmbeddingBackend(mutableMapOf(now[1].id to floatArrayOf(0f, 0f, 1f)))
        val engine = engine(backend, withRoot)
        engine.initialize()
        engine.rememberLegacyContainerRoots(listOf(oldRoot))
        assertEquals(1, engine.synchronizeLibrary(now), "only the edited row is dropped")
        engine.indexLibrary(now)
        assertEquals(1, backend.embedCalls, "only the edited file")
        assertContentEquals(floatArrayOf(1f, 0f, 0f), engine.embedding(kept.id))
        assertEquals(setOf(failed.id), engine.rememberedAudioFailures(now).keys, "the failure is still remembered")

        // Re-recorded container-relative: the next move needs no root at all.
        val later = now.map { it.copy(audioUri = it.audioUri!!.replace(newRoot, "file:///var/mobile/Containers/Data/Application/12345678-1234-1234-1234-123456789ABC/")) }
        val restarted = FakeEmbeddingBackend()
        val again = engine(restarted, withRoot)
        again.initialize()
        again.synchronizeLibrary(later)
        again.indexLibrary(later)
        assertEquals(0, restarted.embedCalls)

        // Without the old root nothing can be verified: the rows are analysed again, as before.
        val unknown = FakeEmbeddingBackend(now.associate { it.id to floatArrayOf(0.5f, 0.5f, 0f) }.toMutableMap())
        val cold = engine(unknown, store())
        cold.initialize()
        cold.synchronizeLibrary(now)
        cold.indexLibrary(now)
        assertEquals(3, unknown.embedCalls)
    }

    @Test
    fun `a tag edit pending across the upgrade still keeps a row recorded with its absolute URL`() = runTest {
        val root = "file:///private/var/mobile/Containers/Data/Application/0A1B2C3D-4E5F-6071-8293-A4B5C6D7E8F9/"
        val before = TrackDescriptor(id = TrackId("Imported/t.mp3"), audioUri = "${root}Documents/Imported/t.mp3", durationMs = 200_000, sourceRevision = "ios-import-v1:10:1", sizeBytes = 10)
        val after = before.copy(sourceRevision = "ios-import-v1:10:2")
        val legacy = buildString {
            append("audio-v1")
            for (f in listOf(before.audioUri!!, "200000", before.sourceRevision!!)) append('|').append(f.length).append(':').append(f)
        }
        val store = FakeIndexStore().apply {
            snapshots["test-model"] = mapOf(before.id to floatArrayOf(1f, 0f, 0f))
            identitySnapshots["test-model"] = mapOf(before.id to legacy)
        }
        val backend = FakeEmbeddingBackend()
        val engine = engine(backend, store)
        engine.initialize()
        val result = engine.carryOverAudio(listOf(after), listOf(AudioCarryOver(before.id, before.sourceRevision, 10)))
        assertEquals(setOf(before.id), result.applied)
        assertEquals(0, engine.synchronizeLibrary(listOf(after)))
        engine.indexLibrary(listOf(after))
        assertEquals(0, backend.embedCalls)
    }

    @Test
    fun `a failure recorded in an old container is forgotten when its file changed`() = runTest {
        val oldRoot = "file:///private/var/mobile/Containers/Data/Application/0A1B2C3D-4E5F-6071-8293-A4B5C6D7E8F9/"
        val newRoot = "file:///var/mobile/Containers/Data/Application/FFFFFFFF-0000-1111-2222-333333333333/"
        val old = TrackDescriptor(id = TrackId("Imported/f.mp3"), audioUri = "${oldRoot}Documents/Imported/f.mp3", durationMs = 200_000, sourceRevision = "ios-import-v1:1:1")
        val legacy = buildString {
            append("audio-failure-v2")
            for (f in listOf(old.audioUri!!, "200000", old.sourceRevision!!)) append('|').append(f.length).append(':').append(f)
        }
        val store = FakeIndexStore().apply { failureSnapshots["test-model"] = mapOf(old.id to legacy) }
        val now = old.copy(audioUri = "${newRoot}Documents/Imported/f.mp3", sourceRevision = "ios-import-v1:2:2")
        val engine = engine(FakeEmbeddingBackend(mutableMapOf(now.id to floatArrayOf(1f, 0f, 0f))), store)
        engine.initialize()
        engine.rememberLegacyContainerRoots(listOf(oldRoot))
        engine.synchronizeLibrary(listOf(now))
        assertEquals(emptySet(), engine.rememberedAudioFailures(listOf(now)).keys)
        assertEquals(1, engine.indexLibrary(listOf(now)).indexed)
    }

    @Test
    fun `legacy restart snapshot is reindexed on first full synchronization`() = runTest {
        val store = FakeIndexStore()
        store.snapshots["test-model"] = mapOf(seed.id to floatArrayOf(1f, 0f, 0f))
        val backend = FakeEmbeddingBackend(
            mutableMapOf(seed.id to floatArrayOf(0f, 1f, 0f)),
        )
        val restarted = engine(backend, store)
        restarted.initialize()

        assertEquals(1, restarted.synchronizeLibrary(listOf(seed)))
        assertEquals(null, restarted.embedding(seed.id))
        assertEquals(1, restarted.indexLibrary(listOf(seed)).indexed)
    }

    @Test
    fun `restart invalidates metadata vector after tag edit and reuses unchanged identity`() = runTest {
        val audioStore = FakeIndexStore()
        val textStore = FakeIndexStore()
        val original = TrackDescriptor(TrackId("meta|id"), genre = "Dance", artist = "DJ")
        val edited = original.copy(genre = "Rock", artist = "Band")

        val first = engine(
            backend = FakeEmbeddingBackend(),
            store = audioStore,
            textEncoder = FakeTextEncoder(),
            textIndex = InMemoryVectorIndex(TextEncoder.TEXT_DIM),
            textStore = textStore,
        )
        first.initialize()
        assertEquals(1, first.ensureMetadataVectors(listOf(original)))

        val unchanged = engine(
            backend = FakeEmbeddingBackend(),
            store = audioStore,
            textEncoder = FakeTextEncoder(),
            textIndex = InMemoryVectorIndex(TextEncoder.TEXT_DIM),
            textStore = textStore,
        )
        unchanged.initialize()
        unchanged.synchronizeLibrary(listOf(original))
        assertEquals(0, unchanged.ensureMetadataVectors(listOf(original)))

        val changedAfterRestart = engine(
            backend = FakeEmbeddingBackend(),
            store = audioStore,
            textEncoder = FakeTextEncoder(),
            textIndex = InMemoryVectorIndex(TextEncoder.TEXT_DIM),
            textStore = textStore,
        )
        changedAfterRestart.initialize()
        changedAfterRestart.synchronizeLibrary(listOf(edited))
        assertEquals(1, changedAfterRestart.ensureMetadataVectors(listOf(edited)))
        assertTrue(changedAfterRestart.semanticSearch("guitars", 1).single().score > 0.99f)
    }

    @Test
    fun `the pack's language and decade enter the string and only a changed string re-encodes`() = runTest {
        val audioStore = FakeIndexStore()
        val textStore = FakeIndexStore()
        val knowledge = ArtistKnowledge(MusicEntityResolver { AssetBytes.of(EntityIndexBytes.of("alpha" to intArrayOf(0))) }) {
            AssetBytes.of(KnowledgePackBytes.tiny())
        }
        val track = TrackDescriptor(TrackId("pack|id"), genre = "Pop", artist = "Alpha")
        fun restart(knowledge: ArtistKnowledge?, encoder: FakeTextEncoder) = engine(
            backend = FakeEmbeddingBackend(), store = audioStore, textEncoder = encoder,
            textIndex = InMemoryVectorIndex(TextEncoder.TEXT_DIM), textStore = textStore, artistKnowledge = knowledge,
        )

        val firstEncoder = FakeTextEncoder()
        val first = restart(knowledge, firstEncoder)
        first.initialize()
        assertEquals(1, first.ensureMetadataVectors(listOf(track)))
        assertEquals(listOf("Pop; Alpha; romanian; 1980s"), firstEncoder.encodedMetadata)

        val sameEncoder = FakeTextEncoder()
        val same = restart(knowledge, sameEncoder)
        same.initialize()
        same.synchronizeLibrary(listOf(track))
        assertEquals(0, same.ensureMetadataVectors(listOf(track)))
        assertTrue(sameEncoder.encodedMetadata.isEmpty())

        // Without the pack the string is different, so the stored vector no longer describes the track.
        val packlessEncoder = FakeTextEncoder()
        val packless = restart(null, packlessEncoder)
        packless.initialize()
        packless.synchronizeLibrary(listOf(track))
        assertEquals(1, packless.ensureMetadataVectors(listOf(track)))
        assertEquals(listOf("Pop; Alpha"), packlessEncoder.encodedMetadata)
    }

    @Test
    fun `restart reencodes original year and language edits while audio stays warm`() = runTest {
        val original = seed.copy(
            title = "Song", artist = "Band", genre = "Rock", year = 2012,
            originalYear = 1987, language = "rus",
        )
        val edits = listOf(
            original.copy(originalYear = 1988) to "Rock; Band; 1988; russian",
            original.copy(language = "eng") to "Rock; Band; 1987; english",
            original.copy(originalYear = null) to "Rock; Band; 2012; russian",
            original.copy(language = null) to "Rock; Band; 1987",
        )
        for ((edited, expectedText) in edits) {
            val audioStore = FakeIndexStore()
            val textStore = FakeIndexStore()
            val firstEncoder = FakeTextEncoder()
            val first = engine(
                backend = FakeEmbeddingBackend(mutableMapOf(seed.id to floatArrayOf(1f, 0f, 0f))),
                store = audioStore, textEncoder = firstEncoder,
                textIndex = InMemoryVectorIndex(TextEncoder.TEXT_DIM), textStore = textStore,
            )
            first.initialize()
            first.indexLibrary(listOf(original))
            assertEquals(listOf("Rock; Band; 1987; russian"), firstEncoder.encodedMetadata)

            val encoder = FakeTextEncoder()
            val backend = FakeEmbeddingBackend()
            val restarted = engine(
                backend = backend, store = audioStore, textEncoder = encoder,
                textIndex = InMemoryVectorIndex(TextEncoder.TEXT_DIM), textStore = textStore,
            )
            restarted.initialize()
            assertEquals(0, restarted.synchronizeLibrary(listOf(edited)))
            assertEquals(1, restarted.ensureMetadataVectors(listOf(edited)))
            assertEquals(listOf(expectedText), encoder.encodedMetadata)
            assertNotNull(restarted.embedding(seed.id))
            assertEquals(0, backend.embedCalls)
            assertEquals(0, backend.loadModelCalls)

            val warmEncoder = FakeTextEncoder()
            val warm = engine(
                backend = FakeEmbeddingBackend(), store = audioStore, textEncoder = warmEncoder,
                textIndex = InMemoryVectorIndex(TextEncoder.TEXT_DIM), textStore = textStore,
            )
            warm.initialize()
            warm.synchronizeLibrary(listOf(edited))
            assertEquals(0, warm.ensureMetadataVectors(listOf(edited)))
            assertTrue(warmEncoder.encodedMetadata.isEmpty())
        }
    }

    @Test
    fun `text v1 snapshot migrates once independently of the audio snapshot`() = runTest {
        val audioStore = FakeIndexStore()
        val textStore = FakeIndexStore()
        val track = seed.copy(title = "Song", artist = "Band", genre = "Rock", year = 2012)
        val first = engine(
            backend = FakeEmbeddingBackend(mutableMapOf(seed.id to floatArrayOf(1f, 0f, 0f))),
            store = audioStore, textEncoder = FakeTextEncoder(),
            textIndex = InMemoryVectorIndex(TextEncoder.TEXT_DIM), textStore = textStore,
        )
        first.initialize()
        first.indexLibrary(listOf(track))
        textStore.identitySnapshots[TEXT_INDEX_VERSION] = mapOf(
            track.id to "text-v1|4:Song|4:Band|4:Rock|4:2012",
        )
        for (pass in 0..1) {
            val backend = FakeEmbeddingBackend()
            val encoder = FakeTextEncoder()
            val restarted = engine(
                backend = backend, store = audioStore, textEncoder = encoder,
                textIndex = InMemoryVectorIndex(TextEncoder.TEXT_DIM), textStore = textStore,
            )
            restarted.initialize()
            restarted.synchronizeLibrary(listOf(track))
            assertEquals(if (pass == 0) 1 else 0, restarted.ensureMetadataVectors(listOf(track)))
            assertEquals(if (pass == 0) listOf("Rock; Band; 2012") else emptyList(), encoder.encodedMetadata)
            assertNotNull(restarted.embedding(track.id))
            assertEquals(0, backend.embedCalls)
        }
    }

    @Test
    fun `index save failure is observable to the indexing caller`() = runTest {
        val failingStore = object : IndexStore {
            override suspend fun load(modelVersion: String): Map<TrackId, FloatArray>? = null
            override suspend fun save(modelVersion: String, entries: Map<TrackId, FloatArray>) {
                error("disk full")
            }
            override suspend fun clear(): Unit = Unit
        }
        val backend = FakeEmbeddingBackend(
            mutableMapOf(seed.id to floatArrayOf(1f, 0f, 0f)),
        )
        val engine = engine(backend, failingStore)
        engine.initialize()

        kotlin.test.assertFailsWith<IllegalStateException> {
            engine.indexLibrary(listOf(seed))
        }
    }

    /**
     * Stands in for the file-backed stores' 64 MiB envelope: a snapshot over [maxRows] rows is
     * refused with the [IllegalArgumentException] a `require` raises — before anything is written —
     * and a snapshot inside the envelope is stored through the [FakeIndexStore] backing.
     */
    private class EnvelopeLimitedIndexStore(
        private val maxRows: Int,
        private val backing: FakeIndexStore = FakeIndexStore(),
    ) : IndexStore by backing {
        /** Every saveSnapshot call, refused or accepted. */
        var saveAttempts = 0
            private set

        /** Snapshots actually written. */
        val writes: Int get() = backing.saveCalls

        val snapshots: Map<String, Map<TrackId, FloatArray>> get() = backing.snapshots

        override suspend fun saveSnapshot(modelVersion: String, snapshot: StoredIndexSnapshot) {
            saveAttempts++
            require(snapshot.entries.size <= maxRows) {
                "Index snapshot is too large: ${snapshot.entries.size} rows (limit $maxRows)"
            }
            backing.saveSnapshot(modelVersion, snapshot)
        }
    }

    @Test
    fun `snapshot envelope refusal keeps the analysis pass running on the in-memory index`() = runTest {
        val extra = TrackDescriptor(id = TrackId("extra"), audioUri = "test://extra")
        val store = EnvelopeLimitedIndexStore(maxRows = 2)
        val engine = engine(
            backend = FakeEmbeddingBackend(
                mutableMapOf(
                    seed.id to floatArrayOf(1f, 0f, 0f),
                    near.id to floatArrayOf(0.9f, 0.1f, 0f),
                    far.id to floatArrayOf(0f, 1f, 0f),
                    extra.id to floatArrayOf(0f, 0f, 1f),
                ),
            ),
            store = store,
        )
        engine.initialize()

        // The pass stages batch by batch and checkpoints with persistPendingAnalysis; AppGraph
        // reads any throw from that checkpoint as an interrupted analysis.
        engine.stageLibraryIndex(listOf(seed, near))
        engine.persistPendingAnalysis()
        assertEquals(setOf(seed.id, near.id), store.snapshots["test-model"]?.keys)
        assertEquals(1, store.writes)

        // The next batch pushes the snapshot past the store envelope. The refusal must end neither
        // the pass nor the checkpoint that is already durable.
        engine.stageLibraryIndex(listOf(far))
        engine.persistPendingAnalysis()
        engine.stageLibraryIndex(listOf(extra))
        engine.persistPendingAnalysis()

        assertEquals(EngineState.Ready(indexedCount = 4), engine.state.value)
        assertNotNull(engine.embedding(seed.id))
        assertNotNull(engine.embedding(far.id))
        assertNotNull(engine.embedding(extra.id))
        assertEquals(setOf(seed.id, near.id), store.snapshots["test-model"]?.keys)
        // Attempted once, then remembered: the once-per-episode report is not a per-batch alarm,
        // and a growing library does not rebuild the whole snapshot at every checkpoint.
        assertEquals(2, store.saveAttempts)
        assertEquals(1, store.writes)
    }

    @Test
    fun `an index that shrinks under the envelope retries the refused checkpoint`() = runTest {
        val store = EnvelopeLimitedIndexStore(maxRows = 2)
        val engine = engine(
            backend = FakeEmbeddingBackend(
                mutableMapOf(
                    seed.id to floatArrayOf(1f, 0f, 0f),
                    near.id to floatArrayOf(0.9f, 0.1f, 0f),
                    far.id to floatArrayOf(0f, 1f, 0f),
                ),
            ),
            store = store,
        )
        engine.initialize()
        engine.stageLibraryIndex(listOf(seed, near, far))
        engine.persistPendingAnalysis()

        assertEquals(1, store.saveAttempts)
        assertEquals(0, store.writes, "an oversized snapshot is never written")

        // Reconciliation prunes one row. The dirty flag survived the refusal, so the smaller
        // snapshot is written instead of the analysis silently losing its durable cache.
        engine.synchronizeLibrary(listOf(seed, near), pruneMissing = true)

        assertEquals(2, store.saveAttempts)
        assertEquals(1, store.writes)
        assertEquals(setOf(seed.id, near.id), store.snapshots["test-model"]?.keys)
        assertEquals(EngineState.Ready(indexedCount = 2), engine.state.value)
    }

    @Test
    fun `a real checkpoint write failure stays visible and is retried`() = runTest {
        val store = FakeIndexStore().apply { saveFailuresRemaining = 1 }
        val engine = engine(
            backend = FakeEmbeddingBackend(
                mutableMapOf(
                    seed.id to floatArrayOf(1f, 0f, 0f),
                    near.id to floatArrayOf(0.9f, 0.1f, 0f),
                ),
            ),
            store = store,
        )
        engine.initialize()
        engine.stageLibraryIndex(listOf(seed, near))

        // The checkpoint the indexing pass uses must not hide a genuine write failure, and the
        // dirty flag has to survive it so the retry persists the vectors already in memory.
        assertFailsWith<IllegalStateException> { engine.persistPendingAnalysis() }
        assertTrue(store.snapshots.isEmpty())

        engine.persistPendingAnalysis()

        assertEquals(2, store.saveCalls)
        assertEquals(setOf(seed.id, near.id), store.snapshots["test-model"]?.keys)
    }

    @Test
    fun `a cancelled checkpoint still propagates through the refusal handling`() = runTest {
        val store = object : IndexStore by FakeIndexStore() {
            override suspend fun saveSnapshot(modelVersion: String, snapshot: StoredIndexSnapshot) {
                throw CancellationException("cancelled checkpoint")
            }
        }
        val engine = engine(
            backend = FakeEmbeddingBackend(mutableMapOf(seed.id to floatArrayOf(1f, 0f, 0f))),
            store = store,
        )
        engine.initialize()
        engine.stageLibraryIndex(listOf(seed))

        assertFailsWith<CancellationException> { engine.persistPendingAnalysis() }
    }

    @Test
    fun `staged audio and metadata become restart durable at explicit checkpoint`() = runTest {
        val audioStore = FakeIndexStore()
        val textStore = FakeIndexStore()
        val track = seed.copy(title = "Checkpoint", artist = "LatentJam", genre = "Electronic")
        val first = engine(
            backend = FakeEmbeddingBackend(
                mutableMapOf(track.id to floatArrayOf(1f, 0f, 0f)),
            ),
            store = audioStore,
            textEncoder = FakeTextEncoder(),
            textIndex = InMemoryVectorIndex(TextEncoder.TEXT_DIM),
            textStore = textStore,
        )
        first.initialize()

        assertEquals(1, first.stageMetadataVectors(listOf(track)))
        assertEquals(1, first.stageLibraryIndex(listOf(track)).indexed)
        assertEquals(0, audioStore.saveCalls)
        assertEquals(0, textStore.saveCalls)

        // Model a hard process death before the cadence boundary: a fresh engine cannot see the
        // staged in-memory rows because no snapshot has been committed yet.
        val beforeCheckpoint = engine(
            backend = FakeEmbeddingBackend(),
            store = audioStore,
            textEncoder = FakeTextEncoder(),
            textIndex = InMemoryVectorIndex(TextEncoder.TEXT_DIM),
            textStore = textStore,
        )
        beforeCheckpoint.initialize()
        assertEquals(null, beforeCheckpoint.embedding(track.id))
        assertTrue(beforeCheckpoint.metadataVectors().isEmpty())

        first.persistPendingAnalysis()
        assertEquals(1, audioStore.saveCalls)
        assertEquals(1, textStore.saveCalls)

        val restarted = engine(
            backend = FakeEmbeddingBackend(),
            store = audioStore,
            textEncoder = FakeTextEncoder(),
            textIndex = InMemoryVectorIndex(TextEncoder.TEXT_DIM),
            textStore = textStore,
        )
        restarted.initialize()

        assertNotNull(restarted.embedding(track.id))
        assertEquals(setOf(track.id), restarted.metadataVectors().keys)
    }

    @Test
    fun `failed audio snapshot save is retried even when every track is already indexed`() = runTest {
        val store = FakeIndexStore().apply { saveFailuresRemaining = 1 }
        val backend = FakeEmbeddingBackend(
            mutableMapOf(seed.id to floatArrayOf(1f, 0f, 0f)),
        )
        val engine = engine(backend, store)
        engine.initialize()

        assertFailsWith<IllegalStateException> {
            engine.indexLibrary(listOf(seed))
        }
        assertEquals(1, store.saveCalls)
        assertTrue(store.snapshots.isEmpty())

        val retry = engine.indexLibrary(listOf(seed))

        assertEquals(0, retry.indexed)
        assertEquals(1, retry.skipped)
        assertEquals(2, store.saveCalls)
        assertEquals(setOf(seed.id), store.snapshots["test-model"]?.keys)
    }

    @Test
    fun `failed metadata snapshot save is retried without reencoding the vector`() = runTest {
        val textStore = FakeIndexStore().apply { saveFailuresRemaining = 1 }
        val engine = engine(
            backend = FakeEmbeddingBackend(),
            store = FakeIndexStore(),
            textEncoder = FakeTextEncoder(),
            textIndex = InMemoryVectorIndex(TextEncoder.TEXT_DIM),
            textStore = textStore,
        )
        val track = TrackDescriptor(TrackId("metadata-retry"), genre = "Rock")
        engine.initialize()

        assertFailsWith<IllegalStateException> {
            engine.ensureMetadataVectors(listOf(track))
        }
        assertEquals(1, textStore.saveCalls)
        assertTrue(textStore.snapshots.isEmpty())

        assertEquals(0, engine.ensureMetadataVectors(listOf(track)))
        assertEquals(2, textStore.saveCalls)
        assertEquals(setOf(track.id), textStore.snapshots[TEXT_INDEX_VERSION]?.keys)
    }

    @Test
    fun `smart queue retries a dirty metadata snapshot before returning`() = runTest {
        val textStore = FakeIndexStore().apply { saveFailuresRemaining = 1 }
        val engine = engine(
            backend = FakeEmbeddingBackend(),
            store = FakeIndexStore(),
            textEncoder = FakeTextEncoder(),
            textIndex = InMemoryVectorIndex(TextEncoder.TEXT_DIM),
            textStore = textStore,
        )
        val track = TrackDescriptor(TrackId("metadata-smart-retry"), genre = "Rock")
        engine.initialize()
        assertFailsWith<IllegalStateException> {
            engine.ensureMetadataVectors(listOf(track))
        }

        engine.smartQueue(track, listOf(track), length = 1, history = emptyList())

        assertEquals(2, textStore.saveCalls)
        assertEquals(setOf(track.id), textStore.snapshots[TEXT_INDEX_VERSION]?.keys)
    }

    @Test
    fun `partial durable clear is repaired while memory stays live and retry clears everything`() =
        runTest {
            val audioStore = FakeIndexStore()
            val textStore = FakeIndexStore()
            val backend = FakeEmbeddingBackend(
                mutableMapOf(seed.id to floatArrayOf(1f, 0f, 0f)),
            )
            val engine = engine(
                backend = backend,
                store = audioStore,
                textEncoder = FakeTextEncoder(),
                textIndex = InMemoryVectorIndex(TextEncoder.TEXT_DIM),
                textStore = textStore,
            )
            engine.initialize()
            engine.indexLibrary(listOf(seed.copy(genre = "Rock")))
            audioStore.clearFailuresRemaining = 1
            audioStore.failClearAfterDeletion = true

            assertFailsWith<IllegalStateException> { engine.clearAnalysis() }

            assertEquals(1, audioStore.clearCalls)
            assertEquals(1, textStore.clearCalls, "the second store must still be attempted")
            assertEquals(EngineState.Ready(indexedCount = 1), engine.state.value)
            assertNotNull(engine.embedding(seed.id))
            assertEquals(setOf(seed.id), engine.metadataVectors().keys)
            assertEquals(setOf(seed.id), audioStore.snapshots["test-model"]?.keys)
            assertEquals(setOf(seed.id), textStore.snapshots[TEXT_INDEX_VERSION]?.keys)

            engine.clearAnalysis()

            assertEquals(2, audioStore.clearCalls)
            assertEquals(2, textStore.clearCalls)
            assertEquals(EngineState.Ready(indexedCount = 0), engine.state.value)
            assertEquals(null, engine.embedding(seed.id))
            assertTrue(engine.metadataVectors().isEmpty())
            assertTrue(audioStore.snapshots.isEmpty())
            assertTrue(textStore.snapshots.isEmpty())
        }

    @Test
    fun `57 track library uses the zero padded learned scorer`() = runTest {
        val predictor = CountingPredictor()
        val tracks = smartLibrary(57)
        val backend = FakeEmbeddingBackend(
            tracks.associateTo(mutableMapOf()) { track ->
                track.id to FloatArray(PredictorRuntime.EMBEDDING_DIM).also { vector ->
                    vector[track.id.value.removePrefix("smart-").toInt()] = 1f
                }
            },
        )
        val engine = DefaultSimilarityEngine(
            backend = backend,
            index = InMemoryVectorIndex(PredictorRuntime.EMBEDDING_DIM),
            store = FakeIndexStore(),
            config = SmartEngineConfig(
                embeddingDim = PredictorRuntime.EMBEDDING_DIM,
                modelVersion = "short-pool-test",
            ),
            dispatcher = Dispatchers.Default.limitedParallelism(1, "short-pool-test"),
            predictor = predictor,
        )
        engine.initialize()
        engine.indexLibrary(tracks)

        val queue = engine.smartQueue(tracks.first(), tracks.drop(1), length = 5)

        assertEquals(5, queue.size)
        assertTrue(predictor.scoreCalls > 0, "57 local tracks must reach the trained scorer")
    }

    @Test
    fun `a SMART queue never loads the semantic head just to read energy`() = runTest {
        val tracks = smartLibrary(57)
        val backend = FakeEmbeddingBackend(
            tracks.associateTo(mutableMapOf()) { track ->
                track.id to FloatArray(PredictorRuntime.EMBEDDING_DIM).also { vector ->
                    vector[track.id.value.removePrefix("smart-").toInt()] = 1f
                }
            },
        )
        val engine = DefaultSimilarityEngine(
            backend = backend,
            index = InMemoryVectorIndex(PredictorRuntime.EMBEDDING_DIM),
            store = FakeIndexStore(),
            config = SmartEngineConfig(
                embeddingDim = PredictorRuntime.EMBEDDING_DIM,
                modelVersion = "energy-lazy-test",
            ),
            dispatcher = Dispatchers.Default.limitedParallelism(1, "energy-lazy-test"),
            predictor = CountingPredictor(),
        )
        engine.initialize()
        engine.indexLibrary(tracks)

        assertEquals(5, engine.smartQueue(tracks.first(), tracks.drop(1), length = 5).size)
        assertEquals(
            0,
            backend.loadSemanticModelCalls,
            "energy only sequences the queue; building one must never wait on loading the head",
        )
    }

    @Test
    fun `fully indexed tiny audio corpus uses the zero padded scorer`() = runTest {
        val predictor = CountingPredictor()
        val tracks = smartLibrary(23)
        val backend = FakeEmbeddingBackend(
            tracks.associateTo(mutableMapOf()) { track ->
                track.id to FloatArray(PredictorRuntime.EMBEDDING_DIM).also { vector ->
                    vector[track.id.value.removePrefix("smart-").toInt()] = 1f
                }
            },
        )
        val engine = DefaultSimilarityEngine(
            backend = backend,
            index = InMemoryVectorIndex(PredictorRuntime.EMBEDDING_DIM),
            store = FakeIndexStore(),
            config = SmartEngineConfig(
                embeddingDim = PredictorRuntime.EMBEDDING_DIM,
                modelVersion = "tiny-pool-test",
            ),
            dispatcher = Dispatchers.Default.limitedParallelism(1, "tiny-pool-test"),
            predictor = predictor,
        )
        engine.initialize()
        engine.indexLibrary(tracks)

        val queue = engine.smartQueue(tracks.first(), tracks.drop(1), length = 5)

        assertEquals(5, queue.size)
        assertEquals(5, queue.toSet().size)
        assertTrue(predictor.scoreCalls > 0)
    }

    @Test
    fun `partially indexed small library metadata fallback still honors marked playlist quota`() = runTest {
        val tracks = smartLibrary(23)
        val remote = tracks.last().copy(genre = "Dance")
        val library = tracks.dropLast(1) + remote
        val backend = FakeEmbeddingBackend(
            library.associateTo(mutableMapOf()) { track ->
                track.id to FloatArray(PredictorRuntime.EMBEDDING_DIM).also { vector ->
                    vector[track.id.value.removePrefix("smart-").toInt()] = 1f
                }
            },
        )
        val engine = DefaultSimilarityEngine(
            backend = backend,
            index = InMemoryVectorIndex(PredictorRuntime.EMBEDDING_DIM),
            store = FakeIndexStore(),
            config = SmartEngineConfig(
                embeddingDim = PredictorRuntime.EMBEDDING_DIM,
                modelVersion = "metadata-companion-test",
            ),
            dispatcher = Dispatchers.Default.limitedParallelism(1, "metadata-companion-test"),
            textEncoder = FakeTextEncoder(),
            textIndex = InMemoryVectorIndex(TextEncoder.TEXT_DIM),
            textStore = FakeIndexStore(),
        )
        engine.initialize()
        engine.indexLibrary(library.dropLast(1))
        engine.ensureMetadataVectors(library)
        val seed = library.first()

        val queue = engine.smartQueue(
            seed = seed,
            library = library.drop(1),
            length = 3,
            companionGroups = listOf(setOf(seed.id, remote.id)),
        )

        assertEquals(remote.id, queue[2])
    }

    private fun smartLibrary(size: Int): List<TrackDescriptor> = (0 until size).map { row ->
        TrackDescriptor(
            id = TrackId("smart-$row"),
            title = "Track $row",
            artist = "Artist $row",
            genre = if (row % 2 == 0) "Rock" else "Electronic",
            audioUri = "test://smart-$row",
        )
    }

    private class CountingPredictor : PredictorRuntime {
        var scoreCalls = 0

        override suspend fun load(): Result<Unit> = Result.success(Unit)

        override fun encodeState(
            historySmall: FloatArray,
            historyMedium: FloatArray,
            historyLarge: FloatArray,
            timeFeatures: FloatArray,
            sessionFeatures: FloatArray,
        ): FloatArray = historySmall.copyOfRange(
            (PredictorRuntime.CONTEXT_K - 1) * PredictorRuntime.TOKEN_DIM,
            (PredictorRuntime.CONTEXT_K - 1) * PredictorRuntime.TOKEN_DIM +
                PredictorRuntime.EMBEDDING_DIM,
        )

        override fun score(
            state: FloatArray,
            candidates: FloatArray,
        ): FloatArray {
            scoreCalls++
            return FloatArray(PredictorRuntime.POOL_SIZE)
        }

        override fun close(): Unit = Unit
    }

    @Test
    fun `placeholder migration retains unrelated rows removes empty rows and encodes changed text just once`() = runTest {
        val dim = SmartSnapshot.AUDIO_DIM
        fun track(key: String, artist: String, genre: String) = TrackDescriptor(
            id = TrackId(key), audioUri = "test://$key", title = "Track 01", artist = artist, genre = genre,
        )
        val kept = track("kept", "Band", "Rock")
        val edited = track("edited", "Solo", "Unknown")
        val blank = track("blank", "Неизвестный исполнитель", "Other")
        val library = listOf(kept, edited, blank)
        val audioMap = library.withIndex().associateTo(mutableMapOf()) { (i, t) ->
            t.id to FloatArray(dim) { d -> if (d == i) 1f else 0.01f }
        }
        // A real disk snapshot keeps only the digest of the previous encoder input.
        fun legacy(suffix: String, inputs: List<String>) = FakeIndexStore().apply {
            val version = TEXT_INDEX_VERSION + suffix
            snapshots[version] = library.associate { t ->
                t.id to FloatArray(TextEncoder.TEXT_DIM).also { it[5] = 1f }
            }
            identitySnapshots[version] = library.zip(inputs).associate { (t, input) ->
                t.id to IdentityDigests.tokenOf("text-v3$suffix|${input.length}:$input")
            }
        }
        val text = legacy("", listOf("Rock; Band", "Unknown; Solo", "Other; Неизвестный исполнитель; russian"))
        val sem = legacy("-b", listOf("Rock", "Unknown", "Other; russian"))
        val audio = FakeIndexStore()
        repeat(2) { pass ->
            val encoder = FakeTextEncoder()
            val backend = FakeEmbeddingBackend(audioMap)
            val engine = DefaultSimilarityEngine(
                backend = backend,
                index = InMemoryVectorIndex(dim),
                store = audio,
                config = SmartEngineConfig(embeddingDim = dim, modelVersion = "tag-guard", engineB = true, artistSets = true),
                dispatcher = Dispatchers.Default.limitedParallelism(1, "tag-guard"),
                textEncoder = encoder,
                textIndex = InMemoryVectorIndex(TextEncoder.TEXT_DIM),
                textStore = text,
                semTextStore = sem,
            )
            engine.initialize()
            engine.synchronizeLibrary(library)
            assertEquals(if (pass == 0) setOf(kept.id) else setOf(kept.id, edited.id), engine.metadataVectors().keys)
            assertEquals(if (pass == 0) 1 else 0, engine.ensureMetadataVectors(library))
            assertEquals(setOf(kept.id, edited.id), text.snapshots.getValue(TEXT_INDEX_VERSION).keys)
            assertEquals(setOf(kept.id), sem.snapshots.getValue("$TEXT_INDEX_VERSION-b").keys)
            assertEquals(1f, engine.metadataVectors().getValue(kept.id)[5])
            engine.indexLibrary(library)
            assertEquals(if (pass == 0) library.size else 0, backend.embedCalls)
            assertEquals(if (pass == 0) listOf("Solo") else emptyList(), encoder.encodedMetadata)
            val snapshot = assertNotNull(engine.smartSnapshot(emptyList()))
            val row = snapshot.rowOf(blank.id)
            assertFalse(assertNotNull(snapshot.hasText)[row])
            assertEquals("en", snapshot.tracks[row].meta.language)
        }
    }

    @Test
    fun `a placeholder display tag preserves facts of a separately credited real primary artist`() = runTest {
        val resolver = MusicEntityResolver {
            AssetBytes.of(EntityIndexBytes.of("unknown artist" to intArrayOf(1), "alpha" to intArrayOf(0), entityCount = 3))
        }
        val dim = SmartSnapshot.AUDIO_DIM
        val encoder = FakeTextEncoder()
        val unknown = TrackDescriptor(id = TrackId("a"), audioUri = "test://a", artist = "Unknown Artist", genre = "Rock")
        val credited = unknown.copy(id = TrackId("b"), audioUri = "test://b", artists = listOf("Alpha"))
        val engine = DefaultSimilarityEngine(
            backend = FakeEmbeddingBackend(mutableMapOf(
                unknown.id to FloatArray(dim) { if (it == 0) 1f else 0f },
                credited.id to FloatArray(dim) { if (it == 1) 1f else 0f },
            )),
            index = InMemoryVectorIndex(dim),
            store = FakeIndexStore(),
            config = SmartEngineConfig(embeddingDim = dim, modelVersion = "separate-credit", engineB = true, artistSets = true),
            dispatcher = Dispatchers.Default.limitedParallelism(1, "separate-credit"),
            textEncoder = encoder,
            textIndex = InMemoryVectorIndex(TextEncoder.TEXT_DIM),
            textStore = FakeIndexStore(),
            semTextStore = FakeIndexStore(),
            artistKnowledge = ArtistKnowledge(resolver) { AssetBytes.of(KnowledgePackBytes.tiny()) },
        )
        engine.initialize()
        engine.indexLibrary(listOf(unknown, credited))
        // No literal display artist remains, so both indexes can reuse the same encoding.
        assertEquals(listOf("Rock", "Rock; romanian; 1980s"), encoder.encodedMetadata.sorted())
        val snapshot = assertNotNull(engine.smartSnapshot(emptyList()))
        val a = snapshot.rowOf(unknown.id)
        val b = snapshot.rowOf(credited.id)
        assertTrue(snapshot.tracks[a].meta.artistLanguages.isNullOrEmpty())
        assertEquals(setOf("ro"), snapshot.tracks[b].meta.artistLanguages)
        val descriptors = assertNotNull(snapshot.hasDescriptor)
        assertFalse(descriptors[a])
        assertTrue(descriptors[b])
    }

    private class FakeTextEncoder : TextEncoder {
        val encodedMetadata = mutableListOf<String>()
        var loads = 0
        override suspend fun load(): Result<Unit> {
            loads++
            return Result.success(Unit)
        }

        override fun encode(metadata: String): FloatArray = FloatArray(TextEncoder.TEXT_DIM).also { vector ->
            encodedMetadata += metadata
            when {
                metadata.contains("Rock", ignoreCase = true) ||
                    metadata.equals("guitars", ignoreCase = true) -> vector[0] = 1f
                metadata.contains("Dance", ignoreCase = true) -> vector[1] = 1f
                else -> vector[2] = 1f
            }
        }

        override fun close(): Unit = Unit
    }

    @Test
    fun missingFromIndexCountsOnlyUnembeddedTracks() = runTest {
        val harness = Harness()
        harness.engine.initialize()
        val indexed = TrackDescriptor(id = TrackId("indexed"))
        val absent = TrackDescriptor(id = TrackId("absent"))
        harness.backend.vectors[indexed.id] = floatArrayOf(1f, 0f, 0f)
        harness.engine.indexLibrary(listOf(indexed))

        assertEquals(1, harness.engine.missingFromIndex(listOf(indexed.id, absent.id)))
        assertEquals(0, harness.engine.missingFromIndex(listOf(indexed.id)))
        assertEquals(0, harness.engine.missingFromIndex(emptyList()))
    }

    // ---------------------------------------------------------------- memory

    /** A real index that counts the calls copying every vector it holds, and the rows handed over to it. */
    private class CopyCountingIndex(private val inner: InMemoryVectorIndex) : VectorIndex by inner {
        var wholeIndexCopies = 0
            private set
        var adopted = 0
            private set

        override fun entries(): Map<TrackId, FloatArray> {
            wholeIndexCopies++
            return inner.entries()
        }

        override fun adopt(id: TrackId, vector: FloatArray) {
            adopted++
            inner.adopt(id, vector)
        }
    }

    @Test
    fun `a launch restores and reconciles and checkpoints without copying either index`() = runTest {
        val audioStore = FakeIndexStore()
        val textStore = FakeIndexStore()
        val rock = seed.copy(genre = "Rock")
        val dance = near.copy(genre = "Dance")
        val jazz = far.copy(genre = "Jazz")
        val first = engine(
            backend = FakeEmbeddingBackend(
                mutableMapOf(
                    seed.id to floatArrayOf(1f, 0f, 0f),
                    near.id to floatArrayOf(0.9f, 0.1f, 0f),
                    far.id to floatArrayOf(0f, 1f, 0f),
                ),
            ),
            store = audioStore,
            textEncoder = FakeTextEncoder(),
            textIndex = InMemoryVectorIndex(TextEncoder.TEXT_DIM),
            textStore = textStore,
        )
        first.initialize()
        assertEquals(3, first.indexLibrary(listOf(rock, dance, jazz)).indexed)

        // The next launch, as the app runs it: restore, reconcile against a library that lost a
        // track, encode what is new, checkpoint.
        val audio = CopyCountingIndex(InMemoryVectorIndex(dim = 3))
        val text = CopyCountingIndex(InMemoryVectorIndex(TextEncoder.TEXT_DIM))
        val launch = DefaultSimilarityEngine(
            backend = FakeEmbeddingBackend(),
            index = audio,
            store = audioStore,
            config = SmartEngineConfig(embeddingDim = 3, modelVersion = "test-model"),
            dispatcher = Dispatchers.Default.limitedParallelism(1, "launch-smart-engine"),
            textEncoder = FakeTextEncoder(),
            textIndex = text,
            textStore = textStore,
        )
        launch.initialize()
        assertEquals(1, launch.synchronizeLibrary(listOf(rock, dance), pruneMissing = true))
        val added = TrackDescriptor(TrackId("added"), genre = "Rock")
        assertEquals(1, launch.stageMetadataVectors(listOf(rock, dance, added)))
        launch.persistPendingAnalysis()

        assertEquals(0, audio.wholeIndexCopies, "an audio vector copy per track is a second audio index")
        assertEquals(0, text.wholeIndexCopies, "a text vector copy per track is a second text index")
        assertEquals(3, audio.adopted, "restored audio rows are handed over, not copied")
        assertEquals(3, text.adopted, "restored text rows are handed over, not copied")
        // …and nothing about the result changed: the checkpoints hold exactly the reconciled indexes.
        assertEquals(listOf(seed.id, near.id), assertNotNull(audioStore.snapshots["test-model"]).keys.toList())
        assertEquals(
            listOf(seed.id, near.id, added.id),
            assertNotNull(textStore.snapshots[TEXT_INDEX_VERSION]).keys.toList(),
        )
        assertTrue(launch.semanticSearch("guitars", 2).map { it.trackId }.containsAll(listOf(seed.id, added.id)))
    }

    // ---------------------------------------------------------------- tag-edit carry-over

    private val edited = TrackId("edited")
    private val beforeEdit = TrackDescriptor(
        id = edited,
        audioUri = "content://media/1",
        durationMs = 1_000,
        sourceRevision = "android-mediastore-v1:10:20:30",
        sizeBytes = 10,
    )
    private val afterEdit = beforeEdit.copy(sourceRevision = "android-mediastore-v1:12:25:31", sizeBytes = 12, title = "New")

    @Test
    fun aVerifiedTagEditKeepsTheAudioVectorAcrossARestart() = runTest {
        val store = FakeIndexStore()
        val first = engine(FakeEmbeddingBackend(mutableMapOf(edited to floatArrayOf(1f, 0f, 0f))), store)
        first.initialize()
        first.indexLibrary(listOf(beforeEdit))

        val result = first.carryOverAudio(listOf(afterEdit), listOf(AudioCarryOver(edited, beforeEdit.sourceRevision, 12)))
        assertEquals(setOf(edited), result.applied)
        assertEquals(setOf(edited), result.settled)
        assertEquals(0, first.synchronizeLibrary(listOf(afterEdit)))
        assertContentEquals(floatArrayOf(1f, 0f, 0f), first.embedding(edited))

        val secondBackend = FakeEmbeddingBackend()
        val restarted = engine(secondBackend, store)
        restarted.initialize()
        assertEquals(0, restarted.synchronizeLibrary(listOf(afterEdit)))
        assertEquals(1, restarted.indexLibrary(listOf(afterEdit)).skipped)
        assertEquals(0, secondBackend.embedCalls)
    }

    @Test
    fun aFileThatChangedAgainIsReanalysed() = runTest {
        val engine = engine(FakeEmbeddingBackend(mutableMapOf(edited to floatArrayOf(1f, 0f, 0f))), FakeIndexStore())
        engine.initialize()
        engine.indexLibrary(listOf(beforeEdit))
        val changedAgain = afterEdit.copy(sizeBytes = 13)
        val result = engine.carryOverAudio(listOf(changedAgain), listOf(AudioCarryOver(edited, beforeEdit.sourceRevision, 12)))
        assertEquals(emptySet(), result.applied)
        assertEquals(setOf(edited), result.settled)
        assertEquals(1, engine.synchronizeLibrary(listOf(changedAgain)))
    }

    @Test
    fun aVectorUnderAnyOfTheSavesThatWentOnFromOneAnotherIsKept() = runTest {
        val between = beforeEdit.copy(sourceRevision = "android-mediastore-v1:11:22:30", sizeBytes = 11)
        val both = AudioCarryOver(edited, between.sourceRevision, 12, earlier = listOf(beforeEdit.sourceRevision))
        for (analysed in listOf(beforeEdit, between)) {
            val engine = engine(FakeEmbeddingBackend(mutableMapOf(edited to floatArrayOf(1f, 0f, 0f))), FakeIndexStore())
            engine.initialize()
            engine.indexLibrary(listOf(analysed))
            // The library has read the first save only: nothing is settled, and the vector is not lost to the sync.
            assertEquals(emptySet(), engine.carryOverAudio(listOf(between), listOf(both)).settled)
            assertEquals(0, engine.synchronizeLibrary(listOf(between)))
            val result = engine.carryOverAudio(listOf(afterEdit), listOf(both))
            assertEquals(AudioCarryOverResult(setOf(edited), setOf(edited)), result)
            assertEquals(0, engine.synchronizeLibrary(listOf(afterEdit)))
        }
        // Straight from the analysis to the last save.
        val engine = engine(FakeEmbeddingBackend(mutableMapOf(edited to floatArrayOf(1f, 0f, 0f))), FakeIndexStore())
        engine.initialize()
        engine.indexLibrary(listOf(beforeEdit))
        assertEquals(setOf(edited), engine.carryOverAudio(listOf(afterEdit), listOf(both)).applied)
    }

    @Test
    fun aCarryOverWaitsWhileItsTrackStillShowsTheOldRevision() = runTest {
        val engine = engine(FakeEmbeddingBackend(mutableMapOf(edited to floatArrayOf(1f, 0f, 0f))), FakeIndexStore())
        engine.initialize()
        engine.indexLibrary(listOf(beforeEdit))
        val result = engine.carryOverAudio(listOf(beforeEdit), listOf(AudioCarryOver(edited, beforeEdit.sourceRevision, 12)))
        assertEquals(AudioCarryOverResult(emptySet(), emptySet()), result)
    }

    @Test
    fun `foreign-script title ignores Latin-language pack facts during metadata encoding`() = runTest {
        val entities = MusicEntityResolver {
            AssetBytes.of(EntityIndexBytes.of("beta" to intArrayOf(1), entityCount = 3))
        }
        val knowledge = ArtistKnowledge(entities) { AssetBytes.of(KnowledgePackBytes.tiny()) }
        val textEncoder = FakeTextEncoder()
        val eng = engine(
            backend = FakeEmbeddingBackend(
                mutableMapOf(
                    TrackId("cyr") to floatArrayOf(1f, 0f, 0f),
                    TrackId("lat") to floatArrayOf(0f, 1f, 0f),
                ),
            ),
            store = FakeIndexStore(),
            textEncoder = textEncoder,
            textIndex = InMemoryVectorIndex(dim = TextEncoder.TEXT_DIM),
            textStore = FakeIndexStore(),
            artistKnowledge = knowledge,
        )
        eng.initialize()
        val tracks = listOf(
            TrackDescriptor(id = TrackId("cyr"), audioUri = "test://cyr", title = "Твори Добро", artist = "Beta", genre = "Pop"),
            TrackDescriptor(id = TrackId("lat"), audioUri = "test://lat", title = "Leave Light", artist = "Beta", genre = "Pop"),
        )
        eng.indexLibrary(tracks)
        assertEquals(2, textEncoder.encodedMetadata.size)
        assertTrue(textEncoder.encodedMetadata[0].contains("russian"), "foreign Cyrillic title must fall back to script language, not 'english': ${textEncoder.encodedMetadata[0]}")
        assertFalse(textEncoder.encodedMetadata[0].contains("english"), "foreign Cyrillic title must ignore Latin pack 'en': ${textEncoder.encodedMetadata[0]}")
        assertTrue(textEncoder.encodedMetadata[1].contains("english"), "Latin title keeps pack 'en': ${textEncoder.encodedMetadata[1]}")
    }

    @Test
    fun `foreign-script title suppresses Latin pack entity descriptor while preserving Latin title`() = runTest {
        val entities = MusicEntityResolver {
            AssetBytes.of(EntityIndexBytes.of("beta" to intArrayOf(1), entityCount = 3))
        }
        val knowledge = ArtistKnowledge(entities) { AssetBytes.of(KnowledgePackBytes.tiny()) }
        val dim = SmartSnapshot.AUDIO_DIM
        val eng = DefaultSimilarityEngine(
            backend = FakeEmbeddingBackend(
                mutableMapOf(
                    TrackId("cyr") to FloatArray(dim) { if (it == 0) 1f else 0f },
                    TrackId("lat") to FloatArray(dim) { if (it == 1) 1f else 0f },
                ),
            ),
            index = InMemoryVectorIndex(dim = dim),
            store = FakeIndexStore(),
            config = SmartEngineConfig(embeddingDim = dim, modelVersion = "foreign-desc-test"),
            dispatcher = Dispatchers.Default.limitedParallelism(1, "foreign-desc-engine"),
            textEncoder = FakeTextEncoder(),
            textIndex = InMemoryVectorIndex(dim = TextEncoder.TEXT_DIM),
            textStore = FakeIndexStore(),
            artistKnowledge = knowledge,
        )
        eng.initialize()
        val tracks = listOf(
            TrackDescriptor(id = TrackId("cyr"), audioUri = "test://cyr", title = "Твори Добро", artist = "Beta", genre = "Pop"),
            TrackDescriptor(id = TrackId("lat"), audioUri = "test://lat", title = "Leave Light", artist = "Beta", genre = "Pop"),
        )
        eng.indexLibrary(tracks)
        val snapshot = assertNotNull(eng.smartSnapshot(emptyList()))
        val hasDesc = assertNotNull(snapshot.hasDescriptor)
        val cyrRow = snapshot.rowOf(TrackId("cyr"))
        val latRow = snapshot.rowOf(TrackId("lat"))
        assertFalse(hasDesc[cyrRow], "without an adapter, foreign Cyrillic title suppresses the Latin pack entity descriptor")
        assertTrue(hasDesc[latRow], "Latin title keeps pack entity descriptor")
    }

    @Test
    fun `foreign-script title falls back to adapter descriptor when adapter is present`() = runTest {
        val entities = MusicEntityResolver {
            AssetBytes.of(EntityIndexBytes.of("beta" to intArrayOf(1), entityCount = 3))
        }
        fun residualPassAdapter(width: Int): ByteArray {
            val out = ArrayList<Byte>()
            fun u16(v: Int) { out += (v and 0xff).toByte(); out += (v shr 8).toByte() }
            "LJADPT1\u0000".encodeToByteArray().forEach { out += it }
            u16(1); u16(0); u16(width); u16(1)
            // W1 [1, width] = 0, b1 [1] = 0, W2 [width, 1] = 0, b2 [width] = 0 -> normalize(text)
            repeat(width + 1 + width + width) { u16(0) }
            return out.toByteArray()
        }
        val knowledge = ArtistKnowledge(
            entities,
            loadAdapter = { residualPassAdapter(TextEncoder.TEXT_DIM) },
            loadPack = { AssetBytes.of(KnowledgePackBytes.tiny()) },
        )
        val dim = SmartSnapshot.AUDIO_DIM
        val eng = DefaultSimilarityEngine(
            backend = FakeEmbeddingBackend(
                mutableMapOf(
                    TrackId("cyr") to FloatArray(dim) { if (it == 0) 1f else 0f },
                    TrackId("unk") to FloatArray(dim) { if (it == 1) 1f else 0f },
                ),
            ),
            index = InMemoryVectorIndex(dim = dim),
            store = FakeIndexStore(),
            config = SmartEngineConfig(embeddingDim = dim, modelVersion = "foreign-adapter-test"),
            dispatcher = Dispatchers.Default.limitedParallelism(1, "foreign-adapter-engine"),
            textEncoder = FakeTextEncoder(),
            textIndex = InMemoryVectorIndex(dim = TextEncoder.TEXT_DIM),
            textStore = FakeIndexStore(),
            artistKnowledge = knowledge,
        )
        eng.initialize()
        val tracks = listOf(
            TrackDescriptor(id = TrackId("cyr"), audioUri = "test://cyr", title = "Твори Добро", artist = "Beta", genre = "Pop"),
            TrackDescriptor(id = TrackId("unk"), audioUri = "test://unk", title = "Ясный День", artist = "UnknownBand", genre = "Rock"),
        )
        eng.indexLibrary(tracks)
        val snapshot = assertNotNull(eng.smartSnapshot(emptyList()))
        val hasDesc = assertNotNull(snapshot.hasDescriptor)
        assertEquals(TextEncoder.TEXT_DIM, snapshot.descriptorDim)
        assertTrue(hasDesc[snapshot.rowOf(TrackId("cyr"))], "foreign-script homonym must fall back to adapterDescriptor")
        assertTrue(hasDesc[snapshot.rowOf(TrackId("unk"))])
    }

    @Test
    fun `engineB stays on Engine A until semTextIndex covers knownTracks and persists across restart`() = runTest {
        val dim = SmartSnapshot.AUDIO_DIM
        val tracks = (0 until 10).map { i ->
            TrackDescriptor(
                id = TrackId("t$i"),
                audioUri = "test://t$i",
                title = "Song $i",
                artist = "Artist $i",
                genre = if (i % 2 == 0) "Rock" else "Dance",
            )
        }
        val audioMap = tracks.withIndex().associateTo(mutableMapOf()) { (i, t) ->
            t.id to FloatArray(dim) { d -> if (d == i) 1f else 0.01f }
        }
        val audioStore = FakeIndexStore()
        val textStore = FakeIndexStore()
        val semStore = FakeIndexStore()

        // Simulate 0.9.6 state on disk: audioStore and textStore populated, semStore empty.
        val legacyEngine = DefaultSimilarityEngine(
            backend = FakeEmbeddingBackend(audioMap),
            index = InMemoryVectorIndex(dim = dim),
            store = audioStore,
            config = SmartEngineConfig(embeddingDim = dim, modelVersion = "upgrade-test", engineB = false),
            dispatcher = Dispatchers.Default.limitedParallelism(1, "upgrade-legacy"),
            textEncoder = FakeTextEncoder(),
            textIndex = InMemoryVectorIndex(dim = TextEncoder.TEXT_DIM),
            textStore = textStore,
        )
        legacyEngine.initialize()
        legacyEngine.indexLibrary(tracks)

        // Upgrade to 0.9.7 (engineB = true) and press SMART before stageMetadataVectors has run.
        val upgraded = DefaultSimilarityEngine(
            backend = FakeEmbeddingBackend(audioMap),
            index = InMemoryVectorIndex(dim = dim),
            store = audioStore,
            config = SmartEngineConfig(embeddingDim = dim, modelVersion = "upgrade-test", engineB = true),
            dispatcher = Dispatchers.Default.limitedParallelism(1, "upgrade-097"),
            textEncoder = FakeTextEncoder(),
            textIndex = InMemoryVectorIndex(dim = TextEncoder.TEXT_DIM),
            textStore = textStore,
            semTextStore = semStore,
        )
        upgraded.initialize()
        upgraded.synchronizeLibrary(tracks)
        val queueBeforeStaging = upgraded.smartQueue(tracks.first(), tracks, length = 4, history = emptyList())
        assertTrue(queueBeforeStaging.isNotEmpty())
        val snapshotBeforeStaging = assertNotNull(upgraded.smartSnapshot(emptyList()))
        assertNull(snapshotBeforeStaging.semanticText, "partial semTextIndex (1/10) must stay on Engine A instead of collapsing centeredText")
        assertNotNull(snapshotBeforeStaging.centeredText, "full 0.9.6 centeredText must remain active until semTextIndex is complete")

        // Background metadata staging completes and checkpoints semStore.
        upgraded.stageMetadataVectors(tracks)
        upgraded.persistPendingAnalysis()
        val snapshotAfterStaging = assertNotNull(upgraded.smartSnapshot(emptyList()))
        assertNotNull(snapshotAfterStaging.semanticText, "complete semTextIndex activates Engine B")

        // Next cold start (including headless Android Auto / Bluetooth) restores semStore immediately.
        val restarted = DefaultSimilarityEngine(
            backend = FakeEmbeddingBackend(audioMap),
            index = InMemoryVectorIndex(dim = dim),
            store = audioStore,
            config = SmartEngineConfig(embeddingDim = dim, modelVersion = "upgrade-test", engineB = true),
            dispatcher = Dispatchers.Default.limitedParallelism(1, "upgrade-restart"),
            textEncoder = FakeTextEncoder(),
            textIndex = InMemoryVectorIndex(dim = TextEncoder.TEXT_DIM),
            textStore = textStore,
            semTextStore = semStore,
        )
        restarted.initialize()
        restarted.synchronizeLibrary(tracks)
        val snapshotAfterRestart = assertNotNull(restarted.smartSnapshot(emptyList()))
        assertNotNull(snapshotAfterRestart.semanticText, "Engine B restores from semTextStore on cold start without re-staging")
    }

    @Test
    fun `engineB activates despite a failed encode and keeps active Engine B and continuations across tag edits and imports`() = runTest {
        val dim = SmartSnapshot.AUDIO_DIM
        val baseTracks = (0 until 30).map { i ->
            TrackDescriptor(
                id = TrackId("b$i"),
                audioUri = "test://b$i",
                title = "Track $i",
                artist = "Artist ${i % 6}",
                genre = if (i % 2 == 0) "Synthpop" else "Disco",
                year = 1982,
            )
        }
        val importedTrack = TrackDescriptor(
            id = TrackId("b30"),
            audioUri = "test://b30",
            title = "Fresh Import",
            artist = "Artist 1",
            genre = "Disco",
            year = 1984,
        )
        val audioMap = (baseTracks + importedTrack).withIndex().associateTo(mutableMapOf()) { (i, t) ->
            t.id to FloatArray(dim) { d -> if (d == i % dim) 1f else 0.05f }
        }
        val failingEncoder = object : TextEncoder {
            val delegate = FakeTextEncoder()
            override suspend fun load(): Result<Unit> = Result.success(Unit)
            override fun encode(metadata: String): FloatArray {
                if ("Track 29" in metadata) error("simulated single-track encode failure")
                return delegate.encode(metadata)
            }
            override fun close() = Unit
        }
        val eng = DefaultSimilarityEngine(
            backend = FakeEmbeddingBackend(audioMap),
            index = InMemoryVectorIndex(dim = dim),
            store = FakeIndexStore(),
            config = SmartEngineConfig(
                embeddingDim = dim,
                modelVersion = "straggler-test",
                engineB = true,
                continueAfterExhaustion = true,
                judgedScoring = true,
            ),
            dispatcher = Dispatchers.Default.limitedParallelism(1, "straggler"),
            textEncoder = failingEncoder,
            textIndex = InMemoryVectorIndex(dim = TextEncoder.TEXT_DIM),
            textStore = FakeIndexStore(),
            semTextStore = FakeIndexStore(),
        )
        eng.initialize()
        eng.indexLibrary(baseTracks)

        // 29/30 tracks encoded (Track 29 failed): Engine B still activates cleanly withoutTrack 29's row.
        val snapInitial = assertNotNull(eng.smartSnapshot(emptyList()))
        assertNotNull(snapInitial.semanticText, "1 failed track out of 30 must not disable Engine B")

        val start = eng.smartQueue(baseTracks[0], baseTracks, length = 6, history = emptyList())
        assertEquals(6, start.size)

        // Edit one track's title, wipe another track's tags to blank, and add a newly imported track (audio indexed,
        // semText not yet staged for edited/imported tracks) without running stageMetadataVectors yet.
        eng.indexLibrary(listOf(importedTrack))
        val mutatedLibrary = baseTracks.map { t ->
            when (t.id.value) {
                "b5" -> t.copy(title = "Retitled Song 5")
                "b6" -> t.copy(title = null, artist = null, genre = null, year = null)
                else -> t
            }
        } + importedTrack

        val tail = mutatedLibrary.first { it.id == start.last() }
        val rest = mutatedLibrary.filter { it.id !in start && it.id != baseTracks[0].id }
        val topUp = eng.continueSmartQueue(
            seed = tail,
            library = rest,
            length = 6,
            history = emptyList(),
            precedingTrackIds = listOf(baseTracks[0].id) + start.dropLast(1),
        )
        assertEquals(6, topUp.size)
        val snapAfterEdits = assertNotNull(eng.smartSnapshot(emptyList()))
        assertNotNull(snapAfterEdits.semanticText, "tag edits, blanked tags, and new imports must keep Engine B active")
    }

    @Test
    fun `only a fresh SMART playback protects the opening order after a cache miss`() = runTest {
        val dim = SmartSnapshot.AUDIO_DIM
        val tracks = (0 until 72).map { i ->
            TrackDescriptor(
                id = TrackId("opening$i"), audioUri = "test://opening$i",
                title = "Song $i", artist = "Artist $i", genre = if (i % 2 == 0) "Disco" else "Rock",
            )
        }
        val random = kotlin.random.Random(42)
        val audio = tracks.associateTo(mutableMapOf()) { track ->
            track.id to FloatArray(dim) { if (it < 12) random.nextFloat() - 0.5f else 0f }
        }
        val engine = DefaultSimilarityEngine(
            backend = FakeEmbeddingBackend(audio),
            index = InMemoryVectorIndex(dim = dim),
            store = FakeIndexStore(),
            config = SmartEngineConfig(
                embeddingDim = dim, modelVersion = "opening", engineB = true,
                continueAfterExhaustion = true, judgedScoring = true,
            ),
            dispatcher = Dispatchers.Default.limitedParallelism(1),
            textEncoder = FakeTextEncoder(),
            textIndex = InMemoryVectorIndex(dim = TextEncoder.TEXT_DIM),
            textStore = FakeIndexStore(),
            semTextStore = FakeIndexStore(),
        )
        engine.initialize()
        engine.indexLibrary(tracks)
        assertNotNull(engine.smartSnapshot(emptyList())?.semanticText)
        // A smooth unrestricted route can already agree with the protected one. Exercise several
        // seeds and require a difference in the protected prefix, independent of later smoothing.
        var distinctOpening = false
        for (seed in tracks.take(6)) {
            val previous = listOf(TrackId("earlier"))
            suspend fun play(before: List<TrackId>, groups: List<Set<TrackId>> = emptyList()): List<TrackId> {
                engine.forgetWalks()
                return engine.continueSmartQueue(seed, tracks, 12, emptyList(), groups, precedingTrackIds = before)
            }
            val unrestricted = engine.smartQueue(seed, tracks, length = 12, history = emptyList())
            val opening = play(emptyList())
            assertEquals(12, opening.size)
            assertEquals(unrestricted.toSet(), opening.toSet())
            if (opening.take(5) != unrestricted.take(5)) distinctOpening = true
            assertEquals(unrestricted, play(previous))
            assertEquals(opening, play(emptyList(), listOf(setOf(TrackId("other1"), TrackId("other2")))))
            val marked = listOf(setOf(seed.id, opening[2], opening[3]))
            assertEquals(play(previous, marked), play(emptyList(), marked))
        }
        assertTrue(distinctOpening)
        engine.release()
    }

    /** A head whose 27 scores follow the vector, so that they have a say in the order. */
    private class ProfileBackend(
        val fake: FakeEmbeddingBackend,
        private val works: Boolean = true,
    ) : EmbeddingBackend by fake {
        var classified = 0
        override suspend fun classify(embeddings: List<FloatArray>): Result<List<FloatArray>> {
            classified += embeddings.size
            if (!works) return Result.failure(SmartEngineException(EngineError.ModelUnavailable))
            return Result.success(embeddings.map { v -> FloatArray(27) { (v[(it * 5) % 12] + 1f) / 2f } })
        }
    }

    @Test
    fun `a restart keeps the opening order without classifying the library again`() = runTest {
        val dim = SmartSnapshot.AUDIO_DIM
        val tracks = (0 until 72).map { i ->
            TrackDescriptor(
                id = TrackId("profile$i"), audioUri = "test://profile$i",
                title = "Song $i", artist = "Artist $i", genre = if (i % 2 == 0) "Disco" else "Rock",
            )
        }
        val random = kotlin.random.Random(42)
        val audio = tracks.associateTo(mutableMapOf()) { track ->
            track.id to FloatArray(dim) { if (it < 12) random.nextFloat() - 0.5f else 0f }
        }
        val stores = List(4) { FakeIndexStore() }
        fun engine(backend: EmbeddingBackend) = DefaultSimilarityEngine(
            backend = backend,
            index = InMemoryVectorIndex(dim = dim),
            store = stores[0],
            config = SmartEngineConfig(
                embeddingDim = dim, modelVersion = "profiles", engineB = true,
                continueAfterExhaustion = true, judgedScoring = true,
            ),
            dispatcher = Dispatchers.Default.limitedParallelism(1),
            textEncoder = FakeTextEncoder(),
            textIndex = InMemoryVectorIndex(dim = TextEncoder.TEXT_DIM),
            textStore = stores[1],
            semTextStore = stores[2],
            energyStore = stores[3],
        )
        val personal = PersonalInputs(PersonalModel.EMPTY, hearts = setOf(tracks.last().id))
        suspend fun DefaultSimilarityEngine.press(seed: TrackDescriptor): List<TrackId> {
            forgetWalks()
            val now = 1_800_000_000_000L
            val history = listOf(tracks[70], seed).mapIndexed { i, t ->
                SmartHistoryEvent(t.id, now - (1 - i) * 3_600_000L, 1f, completed = true, skipped = false)
            }
            return continueSmartQueue(seed, tracks, 12, history, emptyList(), emptyList(), personal)
        }
        val seeds = tracks.take(8)
        val first = engine(ProfileBackend(FakeEmbeddingBackend(audio)))
        first.initialize()
        first.indexLibrary(tracks)
        assertEquals(tracks.size, first.ensureEnergies())
        val expected = seeds.map { first.press(it) }
        first.release()

        val backend = ProfileBackend(FakeEmbeddingBackend(audio))
        val restarted = engine(backend)
        restarted.initialize()
        restarted.synchronizeLibrary(tracks)
        assertEquals(0, restarted.ensureEnergies(), "every energy came back, so nothing else loads the head")
        assertEquals(expected, seeds.map { restarted.press(it) })
        assertEquals(seeds.size * 11, backend.classified, "the opening and the track after it, not the library")
        restarted.release()

        // Without the scores the order differs for some seed: the assertion above is not empty.
        val without = engine(ProfileBackend(FakeEmbeddingBackend(audio), works = false))
        without.initialize()
        without.synchronizeLibrary(tracks)
        val plain = seeds.map { without.press(it) }
        assertTrue(plain != expected)
        assertEquals(expected.map { it.toSet() }, plain.map { it.toSet() })
        without.release()
    }
}
