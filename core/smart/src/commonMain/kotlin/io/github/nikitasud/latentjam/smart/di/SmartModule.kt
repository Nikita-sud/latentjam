/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart.di

import io.github.nikitasud.latentjam.smart.chain.BatchDotProducts
import io.github.nikitasud.latentjam.smart.DefaultSimilarityEngine
import io.github.nikitasud.latentjam.smart.InMemoryVectorIndex
import io.github.nikitasud.latentjam.smart.IndexStore
import io.github.nikitasud.latentjam.smart.NoopIndexStore
import io.github.nikitasud.latentjam.smart.SimilarityEngine
import io.github.nikitasud.latentjam.smart.SmartClock
import io.github.nikitasud.latentjam.smart.SmartEngineConfig
import io.github.nikitasud.latentjam.smart.VectorIndex
import io.github.nikitasud.latentjam.smart.text.ArtistKnowledge
import io.github.nikitasud.latentjam.smart.HalfRowStore
import io.github.nikitasud.latentjam.smart.RowStoreFactory
import io.github.nikitasud.latentjam.smart.text.TextEncoder
import kotlinx.coroutines.CoroutineDispatcher
import org.koin.core.module.Module
import org.koin.core.qualifier.StringQualifier
import org.koin.core.qualifier.named
import org.koin.dsl.module

/**
 * Qualifier of the engine's confined background [CoroutineDispatcher] in the
 * Koin graph. Public so advanced consumers (and tests) can resolve or replace
 * the exact dispatcher the engine runs on.
 */
public val smartEngineDispatcherQualifier: StringQualifier = named("smart-engine-dispatcher")

/**
 * Qualifier of the Map's long-running PCA/t-SNE worker. It is deliberately separate from the
 * engine worker: a cold O(n²) layout must not hold up playback-time SMART queries or indexing.
 */
public val smartMapLayoutDispatcherQualifier: StringQualifier = named("smart-map-layout-dispatcher")

/**
 * Qualifier of the chain's metadata-text vector index and its store. Separate from the audio
 * bindings because the two spaces differ in dimensionality and are persisted independently.
 */
public val smartTextIndexQualifier: StringQualifier = named("smart-text-index")

/**
 * Qualifier of the Map page's 2-D layout store. A third store rather than a field on an existing
 * one: the layout has its own version, its own invalidation trigger, and must survive an embedding
 * re-index untouched.
 */
public val smartLayoutQualifier: StringQualifier = named("smart-layout-index")

/** The cached semantic-head energy e per track (PLAN_AUDIO_ON §8.8). */
public val smartEnergyQualifier: StringQualifier = named("smart-energy")

/** The cached 3-float lyric mood tuple per track (`[valence, sadProb, partyProb]`). */
public val smartLyricMoodQualifier: StringQualifier = named("smart-lyric-mood")

/** Engine B's artist-free metadata-text store for SmartChain semantic z. */
public val smartEngineBTextQualifier: StringQualifier = named("smart-engineb-text")

/**
 * Koin module providing the SMART similarity engine.
 *
 * 100% common code — the only platform seam is the
 * [createEmbeddingBackend] expect/actual factory resolved inside. Install it
 * in your `startKoin { modules(smartEngineModule, ...) }` on both platforms;
 * no platform-specific companion module is required.
 *
 * ### What is bound
 * - [SmartEngineConfig] — defaults; override by registering your own
 *   `single { SmartEngineConfig(...) }` in a module listed AFTER this one
 *   (Koin's last-definition-wins override, the default since Koin 3.2).
 * - A confined background dispatcher (see below), qualified by
 *   [smartEngineDispatcherQualifier].
 * - [VectorIndex] — the in-memory baseline implementation.
 * - [SimilarityEngine] — THE engine singleton.
 *
 * The platform's `EmbeddingBackend` binding is NOT here — install
 * [io.github.nikitasud.latentjam.smart.smartEngineBackendModule] alongside
 * this module (tests override that binding with a fake).
 *
 * ### Threading guarantee
 * The engine singleton is created lazily (Koin `single` default) — resolving
 * it is cheap and allocation-only, safe even on the main thread. All heavy
 * work happens inside its suspend functions, which the engine confines to a
 * platform-owned single-parallelism background dispatcher:
 * - background: never the UI thread, so the Compose UI cannot be blocked;
 * - parallelism 1: serializes native tensor operations, which keeps the
 *   future ONNX/Core ML session usage trivially safe.
 * Android gives that worker OS background priority, so a library scan cannot
 * compete equally with rendering merely because both are native work.
 *
 * ### Lifecycle
 * The singleton lives as long as the Koin application. The graph owner is
 * responsible for calling [SimilarityEngine.release] on teardown (Koin's
 * `onClose` hook cannot suspend, so release is deliberately explicit).
 */
public val smartEngineModule: Module = module {

    single { SmartEngineConfig() }

    single<CoroutineDispatcher>(smartEngineDispatcherQualifier) {
        createPlatformSmartEngineDispatcher()
    }

    single<CoroutineDispatcher>(smartMapLayoutDispatcherQualifier) {
        createPlatformMapLayoutDispatcher()
    }

    single<VectorIndex> {
        // The audio vectors are kept as halves, as on disk (HalfFloat, LJIX v4): half the memory, float32 maths.
        get<SmartEngineConfig>().embeddingDim.let { dim -> InMemoryVectorIndex(dim = dim, store = HalfRowStore(dim)) }
    }

    // The chain's metadata-text vectors: same structure as the audio index, different
    // dimensionality, so it gets its own binding and its own persisted file.
    single<VectorIndex>(smartTextIndexQualifier) {
        InMemoryVectorIndex(dim = TextEncoder.TEXT_DIM)
    }

    single<VectorIndex>(smartEngineBTextQualifier) {
        InMemoryVectorIndex(dim = TextEncoder.TEXT_DIM)
    }

    // Overridden by platforms with a real store (Android's file-backed one,
    // bound in smartEngineBackendModule, listed after this module).
    single<IndexStore> { NoopIndexStore() }
    single<IndexStore>(smartTextIndexQualifier) { NoopIndexStore() }
    single<IndexStore>(smartLayoutQualifier) { NoopIndexStore() }
    single<io.github.nikitasud.latentjam.smart.cluster.MapRefreshStateStore> { io.github.nikitasud.latentjam.smart.cluster.NoMapRefreshStateStore }
    single<io.github.nikitasud.latentjam.smart.cluster.RegionIdentityStore> { io.github.nikitasud.latentjam.smart.cluster.NoRegionIdentityStore }
    single<IndexStore>(smartEnergyQualifier) { NoopIndexStore() }
    single<IndexStore>(smartLyricMoodQualifier) { NoopIndexStore() }
    single<IndexStore>(smartEngineBTextQualifier) { NoopIndexStore() }

    single<SimilarityEngine> {
        DefaultSimilarityEngine(
            backend = get(),
            index = get(),
            store = get(),
            config = get(),
            dispatcher = get(smartEngineDispatcherQualifier),
            textEncoder = getOrNull<TextEncoder>(),
            artistKnowledge = getOrNull<ArtistKnowledge>(),
            textIndex = get<VectorIndex>(smartTextIndexQualifier),
            textStore = get<IndexStore>(smartTextIndexQualifier),
            clock = getOrNull<SmartClock>() ?: SmartClock,
            batchDotProducts = getOrNull<BatchDotProducts>() ?: BatchDotProducts.Portable,
            energyStore = getOrNull<IndexStore>(smartEnergyQualifier),
            lyricMoodStore = if (get<SmartEngineConfig>().lyricMoodWeight > 0f) getOrNull<IndexStore>(smartLyricMoodQualifier) else null,
            // A second engine-priority thread: indexing's inference never holds the one reads use.
            inferenceDispatcher = createPlatformSmartEngineDispatcher(),
            scratchRows = getOrNull<RowStoreFactory>() ?: RowStoreFactory.Heap,
            // And a third for the background hub pass, which must not hold either.
            hubDispatcher = createPlatformSmartEngineDispatcher(),
            semTextStore = getOrNull<IndexStore>(smartEngineBTextQualifier),
            semTextIndex = if (get<SmartEngineConfig>().engineB) getOrNull<VectorIndex>(smartEngineBTextQualifier) else null,
        )
    }
}

/** Platform scheduling policy for long-running local inference. */
internal expect fun createPlatformSmartEngineDispatcher(): CoroutineDispatcher

/** Platform scheduling policy for the Map's long-running derived layout. */
internal expect fun createPlatformMapLayoutDispatcher(): CoroutineDispatcher
