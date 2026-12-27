/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart.chain

import io.github.nikitasud.latentjam.smart.AUDIO_EMBEDDING_DIM
import kotlin.math.PI
import kotlin.math.cos
import kotlin.math.ln
import kotlin.math.sin

/**
 * The two-stage learned model the SMART chain can consult.
 *
 * Stage one encodes recent listening into a state vector; stage two scores a fixed block of
 * candidates against it. Splitting them is what makes the chain affordable: the state is re-encoded
 * once per hop, but scoring a hundred candidates is a single batched call rather than a hundred.
 *
 * The app binds no implementation and ships neither graph since 0.8.1 (their training data has not
 * passed a rights review, and blind comparisons on public libraries found queues planned without
 * them as good), so [SmartChain] plans on its own terms (`runtime = null`). The interface and its
 * tensor contract stay for the tests and the offline harnesses that replay recorded model outputs
 * through the chain.
 *
 * ### Tensor contract (fixed by the research-side export; do not drift)
 * State encoder:
 * - `history_small`  `[1, 4, 385]` — the last four plays, each 384-d audio embedding plus a trailing
 *   `played_pct` in `[0, 1]`
 * - `history_medium` `[1, 384]` — 30-day recency-weighted centroid
 * - `history_large`  `[1, 384]` — 365-day frequency-weighted centroid
 * - `time_features`  `[1, 5]` — see [timeFeatures]
 * - `session_features` `[1, 5]` — see [SESSION_FEATURES_COLD]
 * - output `[1, 384]`
 *
 * Scorer (semantics-aware fused graph, `scoring-semtext-v1`):
 * - `state` `[1, 768]` = `[384-d encoder state ⊕ unit-normalized session-text-centroid 384]`
 * - `candidates` `[1, 100, 768]` = `[384-d raw audio ⊕ unit-normalized 384-d text]`, the
 *   text half zero-filled where a track has no vector (a trained text-dropout path)
 * - output `[1, 100]` raw logits
 *
 * See [ScorerPacking] for the exact packing; a single scorer call replaces the former two-pass
 * acoustic + text-residual pipeline.
 *
 * Both take audio embeddings in their RAW (uncentered, unit-norm) form — the centered space is the
 * chain's own construction and the models never saw it.
 *
 * Threading: not thread-safe. The engine serializes all access on its single-parallelism dispatcher.
 */
public interface PredictorRuntime {

    /** Trailing `played_pct` slot makes a history token 385 wide. */
    public val tokenDim: Int get() = TOKEN_DIM

    /** Loads both graphs. Idempotent; heavy (tens of MB). */
    public suspend fun load(): Result<Unit>

    /**
     * @param historySmall [CONTEXT_K] × [tokenDim], flattened, oldest first
     * @return the `[384]` state vector
     */
    public fun encodeState(
        historySmall: FloatArray,
        historyMedium: FloatArray,
        historyLarge: FloatArray,
        timeFeatures: FloatArray,
        sessionFeatures: FloatArray,
    ): FloatArray

    /**
     * @param state the fused `[SCORER_INPUT_DIM]` scorer state (`384 audio ⊕ 384 text-centroid`)
     * @param candidates [POOL_SIZE] × [SCORER_INPUT_DIM], flattened; short pools are zero-padded
     * @return [POOL_SIZE] raw logits
     */
    public fun score(
        state: FloatArray,
        candidates: FloatArray,
    ): FloatArray

    /** Releases native resources. Idempotent. */
    public fun close()

    public companion object {
        public const val CONTEXT_K: Int = 4

        /** The 384-d audio encoder embedding — history/audio tensors and the encoder output. */
        public const val EMBEDDING_DIM: Int = AUDIO_EMBEDDING_DIM
        public const val TOKEN_DIM: Int = EMBEDDING_DIM + 1
        public const val POOL_SIZE: Int = 100

        /**
         * Fused scorer input width. The state encoder and all history/audio tensors stay
         * [EMBEDDING_DIM] (384); ONLY the semantics-aware scorer's state and candidate rows widen to
         * `384 audio ⊕ 384 text` = 768 (see [ScorerPacking]). Keep these two distinct — the text
         * half is a scorer concern and must never leak into the 384-d encoder path.
         */
        public const val SCORER_INPUT_DIM: Int = ScorerPacking.INPUT_DIM

        /**
         * Cold-start session features: `[ln(position + 1), previousSkipped,
         * ln(elapsedMinutes + 1), completionRate, meanPlayedPct]` for a session holding exactly the seed — second track,
         * nothing skipped, ~30 s elapsed, one clean completion.
         *
         * Zeroing these instead would put the encoder far outside its training distribution, where
         * it collapses onto popularity priors and ignores the seed entirely.
         */
        public val SESSION_FEATURES_COLD: FloatArray =
            floatArrayOf(ln(2f), 0f, ln(1.5f), 1f, 1f)

        /**
         * `[sin/cos of hour-of-day, sin/cos of day-of-week, isWeekend]`.
         *
         * @param hourOfDay 0..23
         * @param dayOfWeek Monday = 0 … Sunday = 6, matching the pandas convention used in training
         */
        public fun timeFeatures(hourOfDay: Int, dayOfWeek: Int): FloatArray {
            val twoPi = 2.0 * PI
            return floatArrayOf(
                sin(twoPi * hourOfDay / 24.0).toFloat(),
                cos(twoPi * hourOfDay / 24.0).toFloat(),
                sin(twoPi * dayOfWeek / 7.0).toFloat(),
                cos(twoPi * dayOfWeek / 7.0).toFloat(),
                if (dayOfWeek >= 5) 1f else 0f,
            )
        }
    }
}
