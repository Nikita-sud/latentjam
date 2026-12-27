/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.runTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertNotNull
import kotlin.test.assertNull

/** PLAN_AUDIO_ON §8.8: e = semantic head [6] − [5] on the stored vector, cached per track, persisted, invalidated. */
class EngineEnergyTest {
    /** A backend whose semantic head reports energy.high = v[0], energy.low = v[1]. */
    private class HeadBackend(val fake: FakeEmbeddingBackend = FakeEmbeddingBackend()) : EmbeddingBackend by fake {
        var classified = 0
        override suspend fun classify(embeddings: List<FloatArray>): Result<List<FloatArray>> {
            classified += embeddings.size
            return Result.success(embeddings.map { v -> FloatArray(27).also { it[6] = v[0]; it[5] = v[1] } })
        }
    }

    private val seed = TrackDescriptor(id = TrackId("seed"), audioUri = "test://seed")
    private val near = TrackDescriptor(id = TrackId("near"), audioUri = "test://near")
    private val far = TrackDescriptor(id = TrackId("far"), audioUri = "test://far")

    private fun engine(
        backend: EmbeddingBackend,
        store: IndexStore,
        energyStore: IndexStore,
        modelVersion: String = "test-model",
    ) = DefaultSimilarityEngine(
        inferenceDispatcher = Dispatchers.Default.limitedParallelism(1, "energy-inference"),
        backend = backend,
        index = InMemoryVectorIndex(dim = 3),
        store = store,
        config = SmartEngineConfig(embeddingDim = 3, modelVersion = modelVersion),
        dispatcher = Dispatchers.Default.limitedParallelism(1, "energy-engine"),
        energyStore = energyStore,
    )

    @Test
    fun previousReleaseAndSameWidthPreviewSurviveUpgradeUntilExplicitResetAcrossRestarts() = runTest {
        val files = mutableMapOf<String, FakeIndexStore>()
        fun store(name: String) = VersionedIndexStore(name) { files.getOrPut(it) { FakeIndexStore() } }
        fun audio() = store("smart_index")
        fun energy() = store("smart_energy")
        val old = "mnv4-960-clean-a0-fma-v1-p50q4aq"
        val oldEnergy = "semantic-energy-v1-$old"
        val ptq = "s384-c62500-b32-v1"
        val ptqEnergy = "semantic-27-s384c-b32-effects-pilot-v1-$ptq"
        val currentEnergy = AUDIO_ENERGY_VERSION
        assertEquals("$SEMANTIC_MODEL_VERSION-$AUDIO_MODEL_VERSION", currentEnergy)
        val unrelated = "unrelated-encoder"
        audio().save(old, mapOf(seed.id to FloatArray(960) { 1f }))
        energy().save(oldEnergy, mapOf(seed.id to floatArrayOf(1f)))
        audio().save(ptq, mapOf(seed.id to FloatArray(384) { 0.5f }))
        energy().save(ptqEnergy, mapOf(seed.id to floatArrayOf(-1f)))
        assertNull(audio().load(AUDIO_MODEL_VERSION))
        assertNull(energy().load(currentEnergy))
        audio().save(unrelated, mapOf(seed.id to floatArrayOf(1f)))
        energy().save("semantic-energy-v1-$unrelated", mapOf(seed.id to floatArrayOf(1f)))

        val backend = HeadBackend().also { it.fake.vectors[seed.id] = floatArrayOf(1f, 0f, 0f) }
        val upgraded = engine(backend, audio(), energy(), AUDIO_MODEL_VERSION)
        upgraded.initialize().getOrThrow()
        assertEquals(0 to 0, upgraded.energyCoverage())
        upgraded.indexLibrary(listOf(seed))
        assertEquals(1, upgraded.ensureEnergies())
        assertNotNull(audio().load(old))
        assertNotNull(energy().load(oldEnergy))
        assertEquals(384, audio().load(ptq)?.get(seed.id)?.size)
        assertEquals(-1f, energy().load(ptqEnergy)?.get(seed.id)?.single())
        assertNotNull(audio().load(AUDIO_MODEL_VERSION))
        assertNotNull(energy().load(currentEnergy))

        val restarted = engine(backend, audio(), energy(), AUDIO_MODEL_VERSION)
        restarted.initialize().getOrThrow()
        assertEquals(1 to 1, restarted.energyCoverage())
        restarted.clearAnalysis()
        assertEquals(0 to 0, restarted.energyCoverage())
        assertNull(audio().load(AUDIO_MODEL_VERSION))
        assertNull(audio().load(old))
        assertNull(energy().load(currentEnergy))
        assertNull(energy().load(oldEnergy))
        assertNull(audio().load(ptq))
        assertNull(energy().load(ptqEnergy))
        assertNotNull(audio().load(unrelated))
        assertNotNull(energy().load("semantic-energy-v1-$unrelated"))
    }

    @Test
    fun failedEnergyResetKeepsTheActiveSnapshotAndCanBeRetried() = runTest {
        val store = FakeIndexStore()
        val energy = FakeIndexStore()
        val backend = scoredLibrary(store, energy)
        val active = engine(backend, store, energy)
        active.initialize().getOrThrow()
        energy.clearFailuresRemaining = 1
        energy.failClearAfterDeletion = true
        assertFailsWith<IllegalStateException> { active.clearAnalysis() }
        assertEquals(3 to 3, active.energyCoverage())
        val recovered = engine(backend, store, energy)
        recovered.initialize().getOrThrow()
        assertEquals(3 to 3, recovered.energyCoverage())
        recovered.clearAnalysis()
        assertEquals(0, energy.snapshots.size)
        assertEquals(0, store.snapshots.size)
    }

    @Test
    fun energyIsComputedOncePersistedAndDroppedWithItsVector() = runTest {
        val backend = HeadBackend()
        backend.fake.vectors[seed.id] = floatArrayOf(0.9f, 0.1f, 0f)
        backend.fake.vectors[near.id] = floatArrayOf(0.5f, 0.5f, 0.1f)
        backend.fake.vectors[far.id] = floatArrayOf(0.1f, 0.8f, 0.2f)
        val store = FakeIndexStore()
        val energyStore = FakeIndexStore()
        val first = engine(backend, store, energyStore)
        first.initialize().getOrThrow()
        val report = first.indexLibrary(listOf(seed, near, far))
        assertEquals(3, report.indexed, "indexed: $report")
        assertNull(first.energy(seed.id), "no e before the pass")
        assertEquals(3, first.ensureEnergies())
        // On the vector as the index stores it (unit length), as the harness reads the stored A0.
        fun e(v: FloatArray): Float { val n = kotlin.math.sqrt(v.sumOf { (it * it).toDouble() }).toFloat(); return v[0] / n - v[1] / n }
        assertEquals(e(floatArrayOf(0.9f, 0.1f, 0f)), first.energy(seed.id)!!.toFloat(), 1e-6f)
        assertEquals(e(floatArrayOf(0.1f, 0.8f, 0.2f)), first.energy(far.id)!!.toFloat(), 1e-6f)
        assertEquals(3 to 3, first.energyCoverage())
        assertEquals(0, first.ensureEnergies(), "a second pass has nothing to do")

        // A restart restores e from its store without running the head again.
        val again = HeadBackend().also { it.fake.vectors.putAll(backend.fake.vectors) }
        val second = engine(again, store, energyStore)
        second.initialize().getOrThrow()
        assertEquals(0f, second.energy(near.id)!!.toFloat(), 1e-6f)
        assertEquals(0, second.ensureEnergies())
        assertEquals(0, again.classified)

        // A changed file (new revision) re-embeds the track and drops its old e until the next pass.
        val changed = listOf(seed, near.copy(sourceRevision = "r2"), far)
        second.synchronizeLibrary(changed, pruneMissing = true)
        second.indexLibrary(changed)
        assertNull(second.energy(near.id))
        assertEquals(1, second.ensureEnergies())
        assertEquals(3 to 3, second.energyCoverage())
    }

    /** A library analysed and scored by an earlier process: its index and energy stores, and the backend's vectors. */
    private suspend fun scoredLibrary(store: FakeIndexStore, energyStore: FakeIndexStore): HeadBackend {
        val backend = HeadBackend()
        backend.fake.vectors[seed.id] = floatArrayOf(0.9f, 0.1f, 0f)
        backend.fake.vectors[near.id] = floatArrayOf(0.5f, 0.5f, 0.1f)
        backend.fake.vectors[far.id] = floatArrayOf(0.1f, 0.8f, 0.2f)
        val first = engine(backend, store, energyStore)
        first.initialize().getOrThrow()
        first.indexLibrary(listOf(seed, near, far))
        assertEquals(3, first.ensureEnergies())
        return backend
    }

    @Test
    fun anIndexReadLateByThePassComesBackWithItsStoredEnergy() = runTest {
        val store = FakeIndexStore()
        val energyStore = FakeIndexStore()
        val before = scoredLibrary(store, energyStore)
        // Out of memory at launch: the index is not read, and so no stored score matches a vector.
        store.loadFailuresRemaining = 1
        val again = HeadBackend().also { it.fake.vectors.putAll(before.fake.vectors) }
        val engine = engine(again, store, energyStore)
        engine.initialize().getOrThrow()
        assertEquals(0 to 0, engine.energyCoverage())

        // The pass's one retry reads the file.
        engine.indexLibrary(listOf(seed, near, far))

        assertEquals(3 to 3, engine.energyCoverage())
        assertEquals(0, again.classified, "the stored scores are read, not computed again")
    }

    @Test
    fun anIndexReadLateByAPressComesBackWithItsStoredEnergy() = runTest {
        val store = FakeIndexStore()
        val energyStore = FakeIndexStore()
        val before = scoredLibrary(store, energyStore)
        // Out of memory at launch and at the pass's one retry.
        store.loadFailuresRemaining = 2
        val again = HeadBackend().also { it.fake.vectors.putAll(before.fake.vectors) }
        val engine = engine(again, store, energyStore).apply { restoreRetryGap = kotlin.time.Duration.ZERO }
        engine.initialize().getOrThrow()
        engine.indexLibrary(listOf(seed, near, far))
        assertEquals(0 to 0, engine.energyCoverage())

        engine.smartQueue(seed, listOf(seed, near, far), length = 2)

        assertEquals(3 to 3, engine.energyCoverage())
        assertEquals(0, again.classified, "the stored scores are read, not computed again")
    }

    @Test
    fun theStoredScoresAreNotWrittenOverWhileTheIndexCannotBeRead() = runTest {
        val store = FakeIndexStore()
        val energyStore = FakeIndexStore()
        val before = scoredLibrary(store, energyStore)
        // Out of memory at launch and at the pass's one retry; a press then embeds its seed into the empty index.
        store.loadFailuresRemaining = 2
        val again = HeadBackend().also { it.fake.vectors.putAll(before.fake.vectors) }
        val engine = engine(again, store, energyStore)
        engine.initialize().getOrThrow()
        engine.indexLibrary(listOf(seed, near, far))
        engine.smartQueue(seed, listOf(seed, near, far), length = 2)
        // The end of a pass scores what the index holds: the one live row.
        assertEquals(1, engine.ensureEnergies())

        // The next launch reads the index, and finds the scores of the whole library still stored.
        val next = HeadBackend().also { it.fake.vectors.putAll(before.fake.vectors) }
        val relaunched = engine(next, store, energyStore)
        relaunched.initialize().getOrThrow()
        assertEquals(3 to 3, relaunched.energyCoverage())
    }

    @Test
    fun aVerifiedTagEditKeepsTheStoredEnergyAcrossARestart() = runTest {
        val store = FakeIndexStore()
        val energyStore = FakeIndexStore()
        val before = scoredLibrary(store, energyStore)
        val backend = HeadBackend().also { it.fake.vectors.putAll(before.fake.vectors) }
        val engine = engine(backend, store, energyStore)
        engine.initialize().getOrThrow()
        val edited = near.copy(sourceRevision = "r2", sizeBytes = 12)
        val library = listOf(seed, edited, far)

        val result = engine.carryOverAudio(library, listOf(AudioCarryOver(near.id, near.sourceRevision, 12)))
        assertEquals(setOf(near.id), result.applied)
        assertEquals(0, engine.synchronizeLibrary(library))

        val next = HeadBackend().also { it.fake.vectors.putAll(before.fake.vectors) }
        val relaunched = engine(next, store, energyStore)
        relaunched.initialize().getOrThrow()
        assertEquals(3 to 3, relaunched.energyCoverage())
        assertEquals(0, next.classified)
    }

    @Test
    fun aColdProcessPlansWithTheStoredEnergyWithoutLoadingTheHead() = runTest {
        // The snapshot's width: vectors whose first two values carry the head's energy.high / energy.low.
        val dim = io.github.nikitasud.latentjam.smart.chain.SmartSnapshot.AUDIO_DIM
        fun v(high: Float, low: Float, axis: Int) = FloatArray(dim).also { it[0] = high; it[1] = low; it[2 + axis] = 0.5f }
        val backend = HeadBackend()
        backend.fake.vectors[seed.id] = v(0.9f, 0.1f, 0)
        backend.fake.vectors[near.id] = v(0.5f, 0.5f, 1)
        backend.fake.vectors[far.id] = v(0.1f, 0.8f, 2)
        val store = FakeIndexStore()
        val energyStore = FakeIndexStore()
        val library = listOf(seed, near, far)
        fun wide(backend: EmbeddingBackend) = DefaultSimilarityEngine(
            inferenceDispatcher = Dispatchers.Default.limitedParallelism(1, "energy-inference"),
            backend = backend,
            index = InMemoryVectorIndex(dim = dim),
            store = store,
            config = SmartEngineConfig(embeddingDim = dim, modelVersion = "test-model"),
            dispatcher = Dispatchers.Default.limitedParallelism(1, "energy-engine"),
            energyStore = energyStore,
        )
        val first = wide(backend)
        first.initialize().getOrThrow()
        first.synchronizeLibrary(library, pruneMissing = true)
        first.indexLibrary(library)
        assertEquals(3, first.ensureEnergies())

        // A new process: the index and the energies restore from their stores, nothing loads the semantic head.
        val again = HeadBackend().also { it.fake.vectors.putAll(backend.fake.vectors) }
        val cold = wide(again)
        cold.initialize().getOrThrow()
        cold.synchronizeLibrary(library, pruneMissing = true)
        val snapshot = kotlin.test.assertNotNull(cold.smartSnapshot(emptyList()))
        val energy = snapshot.tracks.associate { it.id to it.energy }
        kotlin.test.assertTrue(energy.values.none { it.isNaN() }, "the chain plans with energy: $energy")
        // The library percentile of e = high − low: far is the calmest, seed the most energetic.
        assertEquals(0f, energy.getValue(far.id))
        assertEquals(1f, energy.getValue(seed.id))
        assertEquals(0, again.classified, "the semantic head never ran")
    }

    @Test
    fun theEnergyPassReachesASnapshotBuiltBeforeIt() = runTest {
        // An upgrade: the index restores, the energy pass has not run yet, and a press builds the snapshot first.
        val dim = io.github.nikitasud.latentjam.smart.chain.SmartSnapshot.AUDIO_DIM
        fun v(high: Float, low: Float, axis: Int) = FloatArray(dim).also { it[0] = high; it[1] = low; it[2 + axis] = 0.5f }
        val backend = HeadBackend()
        backend.fake.vectors[seed.id] = v(0.9f, 0.1f, 0)
        backend.fake.vectors[near.id] = v(0.5f, 0.5f, 1)
        backend.fake.vectors[far.id] = v(0.1f, 0.8f, 2)
        val store = FakeIndexStore()
        val library = listOf(seed, near, far)
        fun wide(backend: EmbeddingBackend) = DefaultSimilarityEngine(
            inferenceDispatcher = Dispatchers.Default.limitedParallelism(1, "energy-inference"),
            backend = backend,
            index = InMemoryVectorIndex(dim = dim),
            store = store,
            config = SmartEngineConfig(embeddingDim = dim, modelVersion = "test-model"),
            dispatcher = Dispatchers.Default.limitedParallelism(1, "energy-engine"),
            energyStore = FakeIndexStore(),
        )
        val first = wide(backend)
        first.initialize().getOrThrow()
        first.synchronizeLibrary(library, pruneMissing = true)
        first.indexLibrary(library)

        val upgraded = wide(HeadBackend().also { it.fake.vectors.putAll(backend.fake.vectors) })
        upgraded.initialize().getOrThrow()
        upgraded.synchronizeLibrary(library, pruneMissing = true)
        val before = kotlin.test.assertNotNull(upgraded.smartSnapshot(emptyList()))
        kotlin.test.assertTrue(before.tracks.all { it.energy.isNaN() }, "no energy before the pass")
        assertEquals(3, upgraded.ensureEnergies())
        val after = kotlin.test.assertNotNull(upgraded.smartSnapshot(emptyList()))
        kotlin.test.assertTrue(after.tracks.none { it.energy.isNaN() }, "the next press plans with energy")
    }

    /** A backend whose inference waits on [gate] (indexing in the middle of a chunk). */
    private class SlowBackend(val fake: FakeEmbeddingBackend = FakeEmbeddingBackend()) : EmbeddingBackend by fake {
        val gate = kotlinx.coroutines.CompletableDeferred<Unit>()
        val entered = kotlinx.coroutines.CompletableDeferred<Unit>()
        var slow = false
        override suspend fun embed(descriptor: TrackDescriptor): Result<FloatArray> {
            if (slow) { entered.complete(Unit); gate.await() }
            return fake.embed(descriptor)
        }

        override suspend fun embedEach(
            tracks: List<TrackDescriptor>,
            onResult: suspend (TrackDescriptor, Result<FloatArray>) -> Unit,
        ) {
            for (track in tracks) onResult(track, embed(track))
        }
    }

    @Test
    fun audioReadsAreNotBlockedWhileIndexingRunsInference() = kotlinx.coroutines.runBlocking(Dispatchers.Default) {
        val backend = SlowBackend()
        backend.fake.vectors[seed.id] = floatArrayOf(1f, 0f, 0f)
        backend.fake.vectors[near.id] = floatArrayOf(0.9f, 0.1f, 0f)
        backend.fake.vectors[far.id] = floatArrayOf(0f, 1f, 0f)
        val engine = engine(backend, FakeIndexStore(), FakeIndexStore())
        engine.initialize().getOrThrow()
        engine.indexLibrary(listOf(seed, near))
        backend.slow = true
        val indexing = launch(Dispatchers.Default) { engine.indexLibrary(listOf(seed, near, far)) }
        kotlinx.coroutines.withTimeout(10_000) { backend.entered.await() }
        // Inference is stuck on far; the ranker's reads must still answer at once.
        val read = kotlinx.coroutines.withTimeoutOrNull(2_000) {
            engine.embedding(near.id) to engine.audioNeighbours(seed.id, 2)
        }
        kotlin.test.assertNotNull(read, "audio reads waited behind indexing inference")
        kotlin.test.assertNotNull(read.first)
        assertEquals(listOf(near.id), read.second.map { it.trackId })
        backend.gate.complete(Unit)
        indexing.join()
        assertEquals(3, engine.audioNeighbours(seed.id, 5).size + 1)
    }
}
