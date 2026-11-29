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
 * Weights are fitted cleanly by `tools/research/train_lyric_mood_head.py` strictly on public
 * permissively licensed emotion passages (`google-research-datasets/go_emotions` Apache-2.0 and
 * `seara/ru_go_emotions` MIT), with zero third-party song lyrics or proprietary LLM API labels, and
 * ship inline without extra ONNX/vocab files or memorized lyric n-grams.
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

    private const val B_VAL: Float = 3.0248783f
    private const val B_SAD: Float = -4.822761f
    private const val B_PTY: Float = -6.6840906f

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
