/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart.chain

/**
 * The chain's tunable terms, defaulting to the shipped constants.
 *
 * One place instead of scattered literals so the offline simulation can sweep candidate values
 * over a real exported library BEFORE a constant changes; production call sites never pass this
 * and always get the shipped behavior. Values here change only together with harness evidence.
 */
internal data class ChainTuning(
    /**
     * Experimental continuation policy for unmarked queues. Refill from the whole library and
     * leave the current neighborhood only when no eligible close tracks remain. Marked groups
     * retain the existing quota policy. Default stays off until the continuity benchmark passes.
     */
    val continueAfterExhaustion: Boolean = false,
    /**
     * How the continuation mode holds a queue to its neighbourhood. Infinity (the default) admits
     * only neighbourhood tracks while any remain. A finite value builds each hop's pool from every
     * channel around the reference, as the default chain does, and adds this many score units to
     * the neighbourhood's tracks: what the scorer and the descriptors know about what goes together
     * can then outbid sound alone. EXPERIMENTAL.
     */
    val neighbourhoodBonus: Float = Float.POSITIVE_INFINITY,
    /**
     * Scales the chain's semantic terms (descriptor and text gravity toward the reference and the
     * previous pick) against its sound terms; 1 is the shipped balance. EXPERIMENTAL.
     */
    val semanticWeight: Float = 1f,
    /**
     * The descriptor's share in the continuation mode's neighbourhood test, fused = (1 - w) audio +
     * w descriptor; 0.5 is the shipped equal weighting ([Reanchor.fusedCos]). EXPERIMENTAL.
     */
    val neighbourhoodDescriptorWeight: Float = 0.5f,
    /**
     * Rings: once the neighbourhood is spent, the continuation mode lowers the closeness threshold
     * around the same reference in steps of this size, down to [ringFloor], before it moves the
     * reference to the latest pick. The walk then reaches the nearest remaining style first, instead
     * of wherever its last pick leads. 0 keeps the move at once. EXPERIMENTAL.
     */
    val ringStep: Float = 0f,
    /** The widest ring, as a fused cosine to the reference; see [ringStep]. */
    val ringFloor: Float = 0.20f,
    /**
     * Seed gravity inside a widened ring, as a share of the usual: the ring already keeps the walk
     * near its reference, so a lower value lets the previous pick choose among the ring's tracks
     * and keeps the step smooth. 1 is the usual pull. EXPERIMENTAL.
     */
    val ringSeedPull: Float = 1f,
    /**
     * Style gate: a candidate whose artist descriptor is less similar than this (centred cosine) to
     * the previous pick's is passed over while the pool still holds one that is not, so a queue does
     * not jump genre, era or scene from one track to the next. Candidates without a descriptor pass.
     * Negative infinity is off. EXPERIMENTAL.
     */
    val styleGate: Float = Float.NEGATIVE_INFINITY,
    /**
     * Sound floor: a candidate whose audio (centred cosine) is less similar than this to the previous
     * pick's is passed over while the pool still holds one that is not, so a queue does not change
     * sound abruptly from one track to the next. Negative infinity is off. EXPERIMENTAL.
     */
    val soundFloor: Float = Float.NEGATIVE_INFINITY,
    /**
     * Runs of one artist: when the queue ends with k tracks in a row by one artist (the seed counts),
     * that artist's next candidate loses k times this many standard deviations of the hop's candidate
     * scores. Soft by design: a track that fits clearly better than every other artist's still
     * plays, so an artist with the only close tracks keeps them; each further one in a row must fit
     * better by more. JourneySequencer takes the same value for the order. 0 is off. EXPERIMENTAL.
     */
    val artistRunPenalty: Float = 0f,
    /** Whether an artist stops after [ChainConfig.CHAIN_ARTIST_QUEUE_CAP] songs in one queue; off only at Artist variety Off. */
    val artistQueueCap: Boolean = true,
    /** Kinds of track that jar after a seed outside them ([QueueClasses]); null is off. */
    val queueClasses: QueueClasses? = null,
    /** See [ChainConfig.CHAIN_HYGIENE]; the jarring half needs [queueClasses], the length half does not. 0 is off. */
    val hygiene: Float = ChainConfig.CHAIN_HYGIENE,
    /** A learned queue theme as a candidate channel ([ThemePool]); null is off. */
    val theme: ThemePool? = null,
    /** Research: every theme the walk computes, as (reference row, row-major features); the app never sets it. */
    val themeDump: ((Int, FloatArray) -> Unit)? = null,
    /**
     * A learned correction added to every candidate's score: one weight per [Rerank] feature, in
     * score units. Null is off. EXPERIMENTAL.
     */
    val rerankWeights: FloatArray? = null,
    /** See [ChainConfig.COMPANION_BONUS]. */
    val companionBonus: Float = ChainConfig.COMPANION_BONUS,
    /**
     * Marked playlists as points only ([CompanionPoints]): no quota turn, no raw [companionBonus],
     * the continuation mode keeps working with marked playlists, and the [artistRunPenalty] between
     * two tracks of one marked playlist shrinks to (1 - its specificity). Null keeps the shipped
     * mechanism. EXPERIMENTAL.
     */
    val companionPoints: CompanionPoints? = null,
    /**
     * How far (in score units, where 1.0 cosine ~ 3.0) a marked group's champion may trail the
     * hop's best candidate and still take a guaranteed quota turn. Infinity reproduces the
     * unconditional quota.
     */
    val quotaMargin: Float = ChainConfig.COMPANION_QUOTA_MARGIN,
    /** Whether extreme track durations are damped; the fixture's rows have no durations. */
    val durationSanity: Boolean = true,
    /**
     * EXPERIMENTAL personal-preference term for the offline simulation: `personalWeight * personalAffinity(row)`, added
     * after the core inside the personal stage's ±δ clamp (PLAN_PERSONAL §1). Null and 0 by default.
     */
    val personalAffinity: ((Int) -> Float)? = null,
    val personalWeight: Float = 0f,
    /** Tests only: a bonus added inside the core score, to make one candidate win a hop; the app never sets it. */
    val coreBonus: ((Int) -> Float)? = null,
    /**
     * The listener's personal term ([PersonalTerm]): recency and, with "Learn from my habits", habits and priors, as a
     * tie-breaker within δ of the core's best. Null keeps the old chain: recency as a multiplier inside the score.
     */
    val personal: PersonalTerm? = null,
    /** Engine B: theme on a fixed scale, artist-free semantic text when snapshot carries it. */
    val engineB: Boolean = false,
    /**
     * Allow MiniLM text retrieval alongside artist descriptors in the pool (filling the unused state channel turn
     * when no predictor runtime is loaded). Even when false, seeds without a descriptor now correctly use text retrieval.
     */
    val textPoolChannel: Boolean = false,
    /**
     * Real-time in-session skip/completion steering weight in centered audio space (Rocchio-style query shift away
     * from skipped session tracks and gently toward completed ones). 0 is off (legacy static seed ranking).
     */
    val sessionSteering: Float = 0f,
    /**
     * Apache-2.0 8-axis mood clash-hinge weight in hop scoring (`MoodClashHead`, Qwen2-Audio on clean FMA).
     * Penalizes only genuine mood clashes (< -0.5 SD vs reference mood profile). 0 is off.
     */
    val moodClashWeight: Float = 0f,
    /**
     * 3-axis lyric mood clash-hinge weight (`LyricMoodHead`, sadGate3d). Penalizes earnest/sad
     * vs upbeat/party lyric clashes without penalizing tracks missing lyrics or neutral/happy pairs.
     */
    val lyricMoodWeight: Float = 0f,
)

/**
 * Marked playlists ("Keep together in SMART") as points in a hop's score, in standard deviations of
 * the hop's candidate scores like [ChainTuning.artistRunPenalty], each times the playlist's
 * specificity ([CompanionMembership.weight]). Nothing is guaranteed: a candidate still has to fit.
 */
internal data class CompanionPoints(
    /** For a candidate that shares a marked playlist with the previous pick. */
    val together: Float,
    /**
     * For a candidate in a marked playlist of the walk's reference, per pick since that playlist
     * last played: a playlist that sounds unlike the walk gains with every pick it misses.
     */
    val comeback: Float,
) {
    companion object {
        /** The comeback part of the points is at most this many spreads (owner, PERSONALISATION_RULES v5.1). */
        const val COMEBACK_CAP: Float = 1.0f
    }
}

/**
 * Damping for tracks that are poor queue citizens regardless of sound: second-long jingles and
 * multi-movement suites. Log-space multiplier like the metadata verdicts — unknown stays neutral.
 */
internal fun durationSanityMultiplier(durationMs: Long?): Float {
    if (durationMs == null || durationMs <= 0) return 1f
    return when {
        durationMs < 60_000 -> 0.75f
        durationMs < 90_000 -> 0.9f
        durationMs > 12 * 60_000 -> 0.7f
        durationMs > 8 * 60_000 -> 0.85f
        else -> 1f
    }
}
