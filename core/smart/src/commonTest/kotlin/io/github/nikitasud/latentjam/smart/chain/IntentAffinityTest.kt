/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart.chain

import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

class IntentAffinityTest {
    @Test
    fun `credit context breaks a sound tie only on eligible starts and keeps the same pool`() {
        fun unit(dim: Int, index: Int) = FloatArray(dim).also { it[index] = 1f }
        val tracks = (0 until 40).map { i ->
            SmartTrack(
                id = TrackId("t$i"),
                audio = unit(SmartSnapshot.AUDIO_DIM, if (i < 3) 0 else i),
                text = unit(SmartSnapshot.TEXT_DIM, if (i == 2) 0 else i),
                // Common tags avoid saturating the bonus on both sound twins.
                semText = unit(SmartSnapshot.TEXT_DIM, if (i < 20) 0 else i),
                meta = TrackMeta("Song $i", "Artist $i", null, "Jazz", 2010),
            )
        }
        val snapshot = assertNotNull(SmartSnapshot.build(tracks))
        fun first(enable: Boolean, marked: Boolean = false) = SmartChain(
            snapshot, runtime = null,
            companionGroups = if (marked) listOf(setOf(tracks[0].id, tracks[1].id)) else emptyList(),
            tuning = ChainTuning(
                engineB = true, openingAffinity = enable, continueAfterExhaustion = true,
                neighbourhoodBonus = 0f, theme = ThemePool(FloatArray(ThemePool.FEATURES)),
                companionPoints = Rerank.COMPANION_POINTS,
            ),
        ).build(tracks.first().id, 1, FloatArray(1))
        val plain = first(false)
        val enhanced = first(true)
        assertEquals(plain.pool, enhanced.pool)
        assertEquals(listOf(1), plain.rows)
        assertEquals(listOf(2), enhanced.rows)
        assertEquals(first(false, marked = true).rows, first(true, marked = true).rows)
    }

    @Test
    fun `tags cannot support an acoustically distant or unmeasured track`() {
        for (cos in listOf(-1f, 0f, Rerank.SOUND_FLOOR - 0.001f, Float.NaN)) {
            assertEquals(0f, IntentAffinity.adjustment(cos, 2f, 1f, 3f, 2f))
        }
        assertEquals(0f, IntentAffinity.adjustment(0.9f, 2f, 1f, Float.NaN, 2f))
        assertEquals(0f, IntentAffinity.adjustment(0.9f, 2f, 1f, 3f, Float.NaN))
    }

    @Test
    fun `the two text views share one context vote and cannot remove the audio floor`() {
        assertEquals(2f, IntentAffinity.adjustment(0.4f, 1f, 1f, 1f, 1f))
        assertEquals(4f, IntentAffinity.adjustment(0.4f, 3f, 3f, 3f, 3f))
        assertEquals(0f, IntentAffinity.adjustment(0.4f, -2f, 1f, 1f, 1f))
        // A descriptor that oversells the song loses half of its share of seed gravity.
        assertEquals(-1.5f, IntentAffinity.adjustment(0.4f, -2f, 1f, 0f, 1f))
    }

    @Test
    fun `sparse or absent credits keep the original chain`() {
        val has = BooleanArray(15) { it < SemanticZ.MIN_VALID }
        val rows = MatrixCentredRows(FloatArray(15) { 0.5f }, 1, has)
        val pool = IntArray(12) { it + 1 }
        val zeros = FloatArray(pool.size)
        for (ref in listOf(0, 14)) {
            assertNull(IntentAffinity(ref, FloatArray(15), rows).adjustment(pool, zeros, zeros))
        }
        assertNull(SemanticZ.standardize(FloatArray(10) { if (it == 0) Float.POSITIVE_INFINITY else 0f }))
    }

    @Test
    fun `refills and hash collisions preserve per-row cosines while changing pool statistics`() {
        val n = 530
        val audio = FloatArray(n) { (it % 19) / 25f + 0.2f }
        val has = BooleanArray(n) { it != 4 }
        val rows = MatrixCentredRows(FloatArray(n) { (it % 7 + 1) / 8f }, 1, has)
        val cached = IntentAffinity(0, audio, rows)
        for (offset in listOf(0, 256, 512, 0)) {
            val pool = IntArray(12) { it + 1 + offset }
            val tags = FloatArray(pool.size)
            val first = assertNotNull(cached.adjustment(pool, tags, tags))
            val independent = IntentAffinity(0, audio, rows)
            assertContentEquals(independent.adjustment(pool, tags, tags), first)
            assertTrue(first.any { it > 0f })
            if (offset == 0) assertEquals(0f, first[3])
        }
    }
}
