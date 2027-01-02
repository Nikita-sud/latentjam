/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart.chain

/**
 * Additional evidence for the active reference of a SMART walk. The two text encodings
 * overlap. The track-only view refines the artist descriptor, while the credit-inclusive
 * view shares one vote with that pair. All spaces are standardized separately.
 */
internal class IntentAffinity(
    val reference: Int,
    private val audio: FloatArray,
    private val credits: CentredRows,
) {
    // A refill usually retains most of the current 100 candidates. Cache the extra text
    // dot products for this reference only, with bounded storage even for a long walk.
    private val keys = IntArray(256) { -1 }
    private val similarities = FloatArray(keys.size)

    private fun creditCosine(row: Int): Float {
        if (!credits.present(row)) return Float.NaN
        val slot = row % keys.size
        if (keys[slot] != row) {
            keys[slot] = row
            similarities[slot] = credits.dot(reference, row)
        }
        return similarities[slot]
    }

    fun adjustment(pool: IntArray, semantic: FloatArray, trackText: FloatArray, omitSound: Boolean = false): FloatArray? {
        if (pool.size < SemanticZ.MIN_VALID || !credits.present(reference)) return null
        val names = SemanticZ.standardize(FloatArray(pool.size) { creditCosine(pool[it]) }) ?: return null
        val sound = SemanticZ.standardize(FloatArray(pool.size) { audio[pool[it]] }) ?: return null
        return FloatArray(pool.size) { i ->
            adjustment(audio[pool[i]], if (omitSound) 0f else sound[i], semantic[i], trackText[i], names[i])
        }
    }

    companion object {
        /**
         * The theme already accounts for the artist. Shift half the semantic term toward
         * track tags when sound supports it. Missing evidence never counts as agreement.
         */
        internal fun adjustment(cosine: Float, soundZ: Float, semanticZ: Float, textZ: Float, creditZ: Float): Float {
            if (!cosine.isFinite() || cosine < Rerank.SOUND_FLOOR || !textZ.isFinite() || !semanticZ.isFinite()) return 0f
            val track = 0.5f * ChainConfig.SEM_CHAIN_SEED_GRAVITY * (textZ - semanticZ)
            if (!creditZ.isFinite() || !soundZ.isFinite()) return 0f
            val context = 0.5f * (creditZ + semanticZ)
            return track + (soundZ + context).coerceIn(0f, ChainConfig.CHAIN_SEED_GRAVITY)
        }
    }
}
