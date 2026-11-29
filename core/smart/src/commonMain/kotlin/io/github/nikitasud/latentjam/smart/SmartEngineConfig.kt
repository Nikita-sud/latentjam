/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart

/**
 * Static configuration of the similarity engine.
 *
 * Provided once through dependency injection; treated as immutable for the
 * lifetime of the engine singleton. To customize, register your own instance
 * AFTER [io.github.nikitasud.latentjam.smart.di.smartEngineModule] in your
 * Koin application — Koin's last-definition-wins override replaces the default.
 *
 * @property embeddingDim Dimensionality of the track embeddings. Must match
 *   the output of the similarity model (960 for the production MNv4 encoder;
 *   the app graph configures this) and the chain's own hard 960: its snapshot admits
 *   rows of exactly that width, so any other value leaves the audio index out of every
 *   queue, silently. 960 is the shipped default; lower it only for a model whose head
 *   really is narrower. The engine validates every backend-produced vector against this
 *   value.
 * @property modelLocator Platform-interpreted hint for where the model lives
 *   (an Android asset path, an iOS bundle resource name, an absolute file
 *   path, …). `null` lets the platform backend fall back to its built-in
 *   default location. The common layer never interprets this string.
 * @property modelVersion Version string of the embedding model, used to key
 *   persisted index snapshots ([IndexStore]) — embeddings from different
 *   model versions must never mix. Keep in sync with the shipped model asset.
 * @property typicalityWeight EXPERIMENT FLAG, off at `0f`. How strongly the
 *   chain prefers tracks that are typical of the library, in standard
 *   deviations of that library's own spread. The chain measures every cosine
 *   in a mean-centered space, which discards how central a track is; measured
 *   against 717 real listening transitions that discarded axis predicts
 *   whether a track is kept at AUC 0.633, with keep rate climbing 0.393 →
 *   0.550 → 0.644 across terciles. Offline sweeps show no niche collapse up to
 *   `0.8f` (genre-family retention, language retention and cross-seed overlap
 *   all flat), but no offline judge can confirm it *helps* — the only
 *   validated predictor is typicality itself, so scoring it with typicality
 *   would be circular. It ships behind this flag to be settled on device.
 * @property continueAfterExhaustion The continuation mode: the chain spends every suitable track near
 *   the listener's pick before it moves on, and the engine carries that walk from one plan to the
 *   next when [SimilarityEngine.continueSmartQueue] explicitly continues from the last track of the
 *   plan it answered (the app tops up the queue that way). Off by default here, which is the 0.7.1 chain
 *   exactly; the app turns it on (AppGraph).
 * @property judgedScoring With [continueAfterExhaustion]: the chain adds the correction learned from a
 *   listening judge's choices (Rerank.JUDGED_WEIGHTS), passes over a candidate that sounds far from the
 *   previous pick while another remains (a sound floor), and weighs the pick's neighbourhood instead of
 *   restricting the pool to it. Queues of listener-marked playlists keep the shipped chain. Off by default.
 * @property artistRunPenalty How strongly a judged-scoring queue avoids several tracks in a row by one artist
 *   (ChainTuning.artistRunPenalty) until [SimilarityEngine.setArtistRunPenalty] changes it; 0 is off.
 * @property queueClassPenalty With [judgedScoring]: standard deviations of a hop's scores a candidate loses for a kind
 *   of track that jars after its seed (ChainTuning.queueClasses); 0 is off.
 * @property judgedCorrection With [judgedScoring]: whether the learned correction (Rerank.JUDGED_WEIGHTS) is added.
 * @property correctionWeights With [judgedCorrection]: weights used in place of Rerank.JUDGED_WEIGHTS, one per Rerank
 *   feature; null keeps them.
 */
public data class SmartEngineConfig(
    public val embeddingDim: Int = 960,
    public val modelLocator: String? = null,
    public val modelVersion: String = "unversioned",
    public val typicalityWeight: Float = 0f,
    public val continueAfterExhaustion: Boolean = false,
    public val judgedScoring: Boolean = false,
    public val artistRunPenalty: Float = 0f,
    public val queueClassPenalty: Float = 0f,
    public val judgedCorrection: Boolean = true,
    public val correctionWeights: List<Float>? = null,
    /**
     * The chain's artist identity from the artist list (ArtistSets over the pack's named entities): a credit's every
     * artist counts for the cap, the run penalty, the spacing and same-artist, so "Queen feat. David Bowie" is Queen and
     * Bowie. Off keeps the one display-string key.
     */
    public val artistSets: Boolean = false,
    /** With [judgedScoring]: the learned queue theme's weights, one per ThemePool feature (null is off). */
    public val themeWeights: List<Float>? = null,
    /** How many of the pool's rows the theme may take. */
    public val themeSlots: Int = 25,
    /** With [themeWeights]: spreads of a hop's scores per unit of a candidate's theme z-score (0: a pool channel only). */
    public val themeBonus: Float = 0f,
    /**
     * The hub penalty (SmartSnapshot.computeHubPenalty, 1.9 s at 20k rows on an emulator) is kept for the audio rows it
     * was computed for: a snapshot rebuilt over the same rows (a tag edit, new semantics, history) reuses it, a build over
     * other rows computes it inline as 0.9.3 did (the first press after an audio change pays it). A plan never uses a
     * stand-in (review 0.9.4). Off computes it inside every snapshot build, as 0.9.3. Unused for now, kept for a later
     * return: the block-wise background pass (startHub/runHub, its dispatcher) and SimilarityEngine.warmSmart, which the
     * app no longer calls (a snapshot at every launch cost memory for listeners who never press SMART).
     */
    public val backgroundHub: Boolean = false,
    /** Engine B: fixed theme unit (2.4), no theme energy double-count, artist-free semantic text when available. */
    public val engineB: Boolean = false,
    /** SMART v2: allow MiniLM text retrieval alongside artist descriptors in the candidate pool. */
    public val textPoolChannel: Boolean = false,
    /** SMART v2: real-time in-session skip/completion steering weight in centered audio space (0 = off). */
    public val sessionSteering: Float = 0f,
    /** SMART v2: energy continuity weight in JourneySequencer 2-opt cost (0 = legacy audio+descriptor only). */
    public val sequencerEnergyWeight: Float = 0f,
    /** SMART v2: genre-family continuity weight in JourneySequencer 2-opt cost (0 = off). */
    public val sequencerGenreWeight: Float = 0f,
    /** SMART v2: Apache-2.0 8-axis mood clash-hinge weight in hop scoring (0 = off). */
    public val moodClashWeight: Float = 0f,
    /** SMART v2: 3-axis lyric mood clash-hinge weight (`LyricMoodHead`, sadGate3d, 0 = off). */
    public val lyricMoodWeight: Float = 0f,
)
