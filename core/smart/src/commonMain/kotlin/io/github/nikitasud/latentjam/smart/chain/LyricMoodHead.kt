/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart.chain

import io.github.nikitasud.latentjam.smart.text.TextEncoder
import kotlin.math.abs
import kotlin.math.exp
import kotlin.math.ln
import kotlin.math.max
import kotlin.math.min
import kotlin.math.sqrt

/**
 * Compact 3-axis lyric mood head (`[valence, sad, party]`, 12 bytes/track) combining the shipped
 * chunked [TextEncoder] embedding (`384-d`) with 7 bilingual EN+RU emotion stem-density features
 * (`391-d` total).
 *
 * Weights are fitted strictly to DeepSeek-V4.1-Flash track mood descriptions (Apache-2.0 compatible
 * per LICENSE-MODEL.txt) and ship inline without any extra ONNX/vocab files or memorized lyric n-grams.
 *
 * At queue time [clashHinge] applies `sadGate3d`: only penalizes a pair when at least one track's
 * lyrics are genuinely earnest/sad or low-valence (`z_sad > 0.30` or `z_val < -0.50`), so upbeat
 * dance/disco tracks with unrelated lyrics are left unpenalized, and tracks missing lyrics fall back
 * cleanly with zero penalty.
 */
internal object LyricMoodHead {
    const val TEXT_DIM: Int = TextEncoder.TEXT_DIM
    const val LEX_GROUPS_COUNT: Int = 7
    const val FEATURE_DIM: Int = TEXT_DIM + LEX_GROUPS_COUNT
    const val AXES: Int = 3
    const val MIN_LYRIC_CHARS: Int = 80
    const val MAX_CHUNKS: Int = 6

    private const val LEX_SCALE: Float = 0.25f
    private const val GATE_SAD_Z: Float = 0.30f
    private const val GATE_VAL_Z: Float = -0.50f
    private const val AXIS_DEADBAND: Float = 0.85f
    private const val MAX_RAW_CLASH: Float = -6.0f

    private const val B_VAL: Float = 3.7215261f
    private const val B_SAD: Float = -1.6251255f
    private const val B_PTY: Float = -0.7114509f

    private const val W_VAL_B64 =
        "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"
    private const val W_SAD_B64 =
        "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"
    private const val W_PTY_B64 =
        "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"

    private val LEX_STEMS: Array<Array<String>> = arrayOf(
        arrayOf(
            "cry", "crying", "cried", "tear", "tears", "lonely", "alone", "broken", "heartbreak",
            "pain", "hurt", "sorry", "goodbye", "die", "dying", "dead", "death", "grave",
            "sorrow", "grief", "miss you", "missed", "sad", "empty", "cold", "fade", "lost",
            "regret", "teardrop", "weep",
        ),
        arrayOf(
            "party", "dance", "dancing", "club", "dj", "floor", "drink", "drinks", "bottle",
            "champagne", "celebrate", "hands up", "turn up", "tonight", "move it", "groove",
            "boogie", "bounce", "shake", "jump", "wild", "fun", "summer", "sunshine", "happy",
            "smile", "joy", "weekend", "disco",
        ),
        arrayOf(
            "kill", "hate", "fuck", "bitch", "shit", "motherfuck", "blood", "gun", "shoot",
            "fight", "war", "rage", "angry", "burn", "hell", "devil", "demon", "murder",
            "attack", "destroy", "punch", "blade",
        ),
        arrayOf(
            "love", "kiss", "hold me", "touch", "baby", "darling", "sweet", "forever",
            "heart", "dream", "angel", "beautiful",
        ),
        arrayOf(
            "груст", "тоск", "боль", "больно", "слёз", "слез", "плач", "один", "одинок",
            "прощай", "умер", "смерт", "холод", "пусто", "жаль", "потеря", "разбит", "страда",
        ),
        arrayOf(
            "танц", "вечерин", "клуб", "праздник", "весел", "радост", "улыб", "кайф", "лето",
            "солнц", "смех", "гуля", "ночь", "диджей",
        ),
        arrayOf(
            "ненавиж", "злой", "злост", "гнев", "кров", "убь", "бой", "войн", "враг",
            "огон", "ад", "черт", "сук", "бля",
        ),
    )

    private val TIMESTAMP_REGEX = Regex("\\[\\d+:\\d+(?:\\.\\d+)?\\]")
    private val WHITESPACE_REGEX = Regex("\\s+")

    private val wVal: FloatArray by lazy { MoodClashHead.decodeFloats(W_VAL_B64, FEATURE_DIM) }
    private val wSad: FloatArray by lazy { MoodClashHead.decodeFloats(W_SAD_B64, FEATURE_DIM) }
    private val wPty: FloatArray by lazy { MoodClashHead.decodeFloats(W_PTY_B64, FEATURE_DIM) }

    /** Strips LRC timestamps and collapses whitespace cleanly; returns empty if shorter than [MIN_LYRIC_CHARS]. */
    fun cleanLyrics(raw: String): String {
        val cleaned = WHITESPACE_REGEX.replace(TIMESTAMP_REGEX.replace(raw, " "), " ").trim()
        return if (cleaned.length > MIN_LYRIC_CHARS) cleaned else ""
    }

    /**
     * Scores one track's lyrics into a 3-float mood tuple (`[valence, sadProb, partyProb]`),
     * returning null if cleaned lyrics are shorter than [MIN_LYRIC_CHARS] or [encoder] fails.
     */
    fun scoreTrack(rawLyrics: String, encoder: TextEncoder): FloatArray? {
        val clean = cleanLyrics(rawLyrics)
        if (clean.isEmpty()) return null
        val emb = encoder.encodeDocument(clean, maxChunks = MAX_CHUNKS)
            ?.takeIf { it.size == TEXT_DIM && it.all(Float::isFinite) }
            ?: return null
        return scoreFeatures(clean, emb)
    }

    internal fun scoreFeatures(cleanedLyrics: String, documentVec: FloatArray): FloatArray {
        val lower = cleanedLyrics.lowercase()
        val tokenCount = max(1, countWhitespaceTokens(lower)).toDouble()
        val lex = FloatArray(LEX_GROUPS_COUNT) { g ->
            var hits = 0
            for (stem in LEX_STEMS[g]) hits += countSubstring(lower, stem)
            (ln(1.0 + hits * 100.0 / tokenCount) * LEX_SCALE).toFloat()
        }
        val zVal = dot(documentVec, lex, wVal, B_VAL)
        val sadLogit = dot(documentVec, lex, wSad, B_SAD)
        val ptyLogit = dot(documentVec, lex, wPty, B_PTY)
        return floatArrayOf(zVal, sigmoid(sadLogit), sigmoid(ptyLogit))
    }

    private fun dot(emb: FloatArray, lex: FloatArray, weights: FloatArray, bias: Float): Float {
        var acc = bias.toDouble()
        for (i in 0 until TEXT_DIM) acc += emb[i] * weights[i]
        for (i in 0 until LEX_GROUPS_COUNT) acc += lex[i] * weights[TEXT_DIM + i]
        return acc.toFloat()
    }

    private fun sigmoid(x: Float): Float {
        val cx = x.coerceIn(-40f, 40f).toDouble()
        return (1.0 / (1.0 + exp(-cx))).toFloat()
    }

    private fun countWhitespaceTokens(s: String): Int {
        var count = 0
        var inWord = false
        for (ch in s) {
            if (ch.isWhitespace()) {
                inWord = false
            } else if (!inWord) {
                inWord = true
                count++
            }
        }
        return count
    }

    private fun countSubstring(text: String, sub: String): Int {
        if (sub.isEmpty()) return 0
        var count = 0
        var idx = 0
        while (true) {
            val found = text.indexOf(sub, idx)
            if (found < 0) break
            count++
            idx = found + sub.length
        }
        return count
    }

    /**
     * Standardizes each axis across tracks in [rawProfiles] that carry valid 3-float lyric moods.
     * Returns an `N * 3` array (`Float.NaN` for missing rows), or `null` when fewer than 3 tracks have lyrics.
     */
    fun computeLibraryZProfiles(rawProfiles: List<FloatArray?>): FloatArray? {
        val n = rawProfiles.size
        var validCount = 0
        val sums = DoubleArray(AXES)
        for (p in rawProfiles) {
            if (p != null && p.size == AXES && p.all(Float::isFinite)) {
                validCount++
                for (k in 0 until AXES) sums[k] += p[k]
            }
        }
        if (validCount < 3) return null
        val means = DoubleArray(AXES) { k -> sums[k] / validCount }
        val sq = DoubleArray(AXES)
        for (p in rawProfiles) {
            if (p != null && p.size == AXES && p.all(Float::isFinite)) {
                for (k in 0 until AXES) {
                    val d = p[k] - means[k]
                    sq[k] += d * d
                }
            }
        }
        val invSds = FloatArray(AXES) { k -> 1f / sqrt((sq[k] / validCount).toFloat()).coerceAtLeast(1e-6f) }
        val out = FloatArray(n * AXES) { Float.NaN }
        for (i in 0 until n) {
            val p = rawProfiles[i] ?: continue
            if (p.size != AXES || !p.all(Float::isFinite)) continue
            val base = i * AXES
            for (k in 0 until AXES) out[base + k] = (p[k] - means[k].toFloat()) * invSds[k]
        }
        return out
    }

    /**
     * Returns `sadGate3d` lyric mood clash penalties (`<= 0f`) relative to [referenceRow], or `null`
     * when [zProfiles] is absent or [referenceRow] lacks lyric mood scores.
     *
     * Candidates lacking lyrics always receive `0f` (exact audio/metadata fallback).
     */
    fun clashHinge(zProfiles: FloatArray?, n: Int, referenceRow: Int): FloatArray? {
        if (zProfiles == null || n < 3 || referenceRow < 0 || referenceRow >= n) return null
        val refBase = referenceRow * AXES
        val refVal = zProfiles[refBase]
        val refSad = zProfiles[refBase + 1]
        val refPty = zProfiles[refBase + 2]
        if (!refVal.isFinite() || !refSad.isFinite() || !refPty.isFinite()) return null

        val out = FloatArray(n)
        for (i in 0 until n) {
            if (i == referenceRow) continue
            val b = i * AXES
            val cVal = zProfiles[b]
            val cSad = zProfiles[b + 1]
            val cPty = zProfiles[b + 2]
            if (!cVal.isFinite() || !cSad.isFinite() || !cPty.isFinite()) continue

            val active = max(refSad, cSad) > GATE_SAD_Z || min(refVal, cVal) < GATE_VAL_Z
            if (!active) continue

            var total = 0f
            val dv = abs(cVal - refVal) - AXIS_DEADBAND
            if (dv > 0f) total -= dv
            val ds = abs(cSad - refSad) - AXIS_DEADBAND
            if (ds > 0f) total -= ds
            val dp = abs(cPty - refPty) - AXIS_DEADBAND
            if (dp > 0f) total -= dp
            if (total < 0f) out[i] = max(total, MAX_RAW_CLASH)
        }
        return out
    }
}
