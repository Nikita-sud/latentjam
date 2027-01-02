/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart

import org.koin.core.module.Module

/**
 * Platform seam for the similarity model: model loading and tensor operations
 * live behind this interface, with Android and iOS bindings to lj-infer.
 *
 * ### Contract
 * - [embed] returns a vector of exactly [SmartEngineConfig.embeddingDim]
 *   floats (384 in production, the chain's own hard audio width). The engine
 *   validates this and rejects misbehaving backends with
 *   [EngineError.BackendFailure].
 * - Failures are RETURNED, not thrown: wrap the typed reason as
 *   `Result.failure(SmartEngineException(error))`. Only cancellation is
 *   allowed to propagate as an exception.
 * - Implementations do not need to be thread-safe: the engine serializes all
 *   backend access on a single-parallelism background dispatcher.
 * - [close] must be idempotent and must release native resources (sessions, mapped files).
 */
public interface EmbeddingBackend {

    /**
     * Loads the model referenced by [SmartEngineConfig.modelLocator] into
     * memory, ready for [embed] calls. Heavy by design (tens of MB of
     * weights), which is why the engine calls it lazily — on the first
     * operation that needs [embed], not at initialization —
     * and at most once per successful load.
     */
    public suspend fun loadModel(): Result<Unit>

    /**
     * Loads only the compact classifier used by [classify]. Production backends override this so
     * classifying already-persisted embeddings does not wake the much larger audio encoder. The
     * default preserves compatibility for simple alternate backends that package both together.
     */
    public suspend fun loadSemanticModel(): Result<Unit> = loadModel()

    /**
     * Encodes one track into its embedding vector.
     *
     * Production backends decode audio from [TrackDescriptor.audioUri] and run
     * the CNN encoder; fallback strategies may embed from metadata fields.
     * The returned array is owned by the caller (no aliasing of internal
     * buffers).
     */
    public suspend fun embed(descriptor: TrackDescriptor): Result<FloatArray>

    /**
     * Embeds [tracks] in order, handing each result to [onResult] before the next one's: what [embed]
     * returns for every track, one by one. A backend may prepare later tracks while an earlier one
     * runs; the results and their order stay exactly [embed]'s.
     */
    public suspend fun embedEach(
        tracks: List<TrackDescriptor>,
        onResult: suspend (TrackDescriptor, Result<FloatArray>) -> Unit,
    ) {
        for (track in tracks) onResult(track, embed(track))
    }

    /**
     * Offers the backend the lock that serialises its native work. A backend that returns true takes [lock] itself
     * around each unit of inference (a window, or a whole track where decoding and inference are one native call), so
     * the engine no longer holds it around [embed] and [embedEach]: a SMART press then waits for one such unit, not a
     * chunk of analysis. False (the default) leaves the engine holding the lock around every call, as before.
     */
    public fun takeInferenceLock(lock: kotlinx.coroutines.sync.Mutex): Boolean = false

    /** Battery Saver: [slow] decodes one track at a time from the next call on (2e). Results are unchanged. */
    public fun setAnalysisPacing(slow: Boolean): Unit = Unit

    /**
     * [embedEach], told which tracks the next call will probably bring ([upcoming]): a backend that decodes ahead may
     * start on them once [tracks] are all started, and hand the decoded audio to that next call. Results stay exactly
     * [embedEach]'s; decoded audio nobody asks for is dropped.
     */
    public suspend fun embedEach(
        tracks: List<TrackDescriptor>,
        upcoming: List<TrackDescriptor>,
        onResult: suspend (TrackDescriptor, Result<FloatArray>) -> Unit,
    ): Unit = embedEach(tracks, onResult)

    /**
     * Runs the optional compact semantic head over stored audio embeddings.
     *
     * The default keeps alternate/test backends source-compatible and means a missing head only
     * removes semantic routing; it never disables SMART audio similarity.
     */
    public suspend fun classify(embeddings: List<FloatArray>): Result<List<FloatArray>> =
        Result.failure(SmartEngineException(EngineError.ModelUnavailable))

    /** Releases all native resources held by the backend. Idempotent. */
    public fun close()
}

/**
 * Koin bindings for this platform's [EmbeddingBackend] — the module's single
 * platform seam (same idiom as the library and playback modules).
 *
 * Android's implementation resolves an `android.content.Context` from the
 * graph for asset access and audio decoding; the app's platform module must
 * bind one. The iOS actual has no extra requirements. Tests substitute a fake
 * by overriding the binding (Koin last-definition-wins) instead of touching
 * platform code.
 */
public expect fun smartEngineBackendModule(): Module

/** A decoder change invalidates only remembered failures, never successfully indexed audio. */
internal interface DecoderRevision {
    val failureRevision: String?
}
