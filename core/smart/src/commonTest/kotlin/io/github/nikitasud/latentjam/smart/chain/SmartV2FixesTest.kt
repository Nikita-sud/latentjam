/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart.chain

import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.math.sqrt
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue

internal class SmartV2FixesTest {

    private fun unit(dim: Int, vararg parts: Pair<Int, Float>) = FloatArray(dim).also { v ->
        for ((axis, value) in parts) v[axis] += value
        val norm = sqrt(v.sumOf { (it * it).toDouble() }).toFloat()
        for (i in v.indices) v[i] /= norm
    }

    @Test
    fun `text channel retrieves candidates for descriptorless seed when predictor runtime is null`() {
        // Seed 0 has NO artist descriptor; tracks 1..150 are closer in audio, tracks 151..160 are far in audio
        // but identical to seed 0 in MiniLM text space. When the seed has no descriptor, libraryChannels populates
        // the text channel even when runtime == null, so 151..160 enter the 128-track pool.
        val tracks = buildList {
            add(
                SmartTrack(
                    id = TrackId("0"),
                    audio = unit(SmartSnapshot.AUDIO_DIM, 0 to 1f),
                    text = unit(SmartSnapshot.TEXT_DIM, 0 to 1f),
                    descriptor = null,
                    meta = TrackMeta("Seed", "Unknown Artist", null, "Indie Rock", 2005),
                ),
            )
            for (i in 1..150) {
                add(
                    SmartTrack(
                        id = TrackId("$i"),
                        audio = unit(SmartSnapshot.AUDIO_DIM, 0 to 0.9f, (10 + i) to 0.4f),
                        text = unit(SmartSnapshot.TEXT_DIM, 1 to 1f, (10 + i) to 0.2f),
                        descriptor = null,
                        meta = TrackMeta("AudioNear $i", "A$i", null, "Metal", 1980),
                    ),
                )
            }
            for (j in 151..160) {
                add(
                    SmartTrack(
                        id = TrackId("$j"),
                        audio = unit(SmartSnapshot.AUDIO_DIM, 0 to -0.5f, (200 + j) to 1f),
                        text = unit(SmartSnapshot.TEXT_DIM, 0 to 1f, (j - 140) to 0.05f),
                        descriptor = null,
                        meta = TrackMeta("TextNear $j", "T$j", null, "Indie Rock", 2005),
                    ),
                )
            }
        }
        val snapshot = requireNotNull(SmartSnapshot.build(tracks))
        val res = SmartChain(
            snapshot = snapshot,
            runtime = null,
            tuning = ChainTuning(continueAfterExhaustion = true),
        ).build(TrackId("0"), 12, FloatArray(5))
        val poolIds = res.pool.map { snapshot.tracks[it].id.value.toInt() }.toSet()
        assertTrue((151..160).any { it in poolIds }, "text-nearest tracks must enter pool for descriptorless seed when runtime == null: $poolIds")
    }

    @Test
    fun `ThemePool withoutEnergyGap zeroes only energy weight`() {
        val weights = FloatArray(ThemePool.FEATURES) { (it + 1).toFloat() }
        val base = ThemePool(weights, slots = 25, bonus = 1.5f)
        val stripped = base.withoutEnergyGap()
        assertEquals(0f, stripped.weights[ThemePool.ENERGY_GAP])
        for (i in 0 until ThemePool.ENERGY_GAP) {
            assertEquals(base.weights[i], stripped.weights[i])
        }
    }

    @Test
    fun `engineB uses semanticText and keeps candidate pool identical to baseline`() {
        val tracks = buildList {
            add(
                SmartTrack(
                    id = TrackId("seed"),
                    audio = unit(SmartSnapshot.AUDIO_DIM, 0 to 1f),
                    text = unit(SmartSnapshot.TEXT_DIM, 0 to 1f),
                    semText = unit(SmartSnapshot.TEXT_DIM, 1 to 1f),
                    meta = TrackMeta("Alex on the Spot", "Hans Zimmer", "Madagascar: Escape 2 Africa", "Soundtrack", 2008),
                ),
            )
            add(
                SmartTrack(
                    id = TrackId("ost1"),
                    audio = unit(SmartSnapshot.AUDIO_DIM, 0 to 0.745f, 1 to 0.667f),
                    meta = TrackMeta("The Traveling Song", "will.i.am", "Madagascar: Escape 2 Africa", "Soundtrack", 2008),
                ),
            )
            for (i in 1..135) {
                val p0 = 0.750f + ((i + 3) % 5) * 0.001f
                val p1 = sqrt((1f - p0 * p0).toDouble()).toFloat()
                add(
                    SmartTrack(
                        id = TrackId("other$i"),
                        audio = unit(SmartSnapshot.AUDIO_DIM, 0 to p0, (10 + i) to p1),
                        text = unit(SmartSnapshot.TEXT_DIM, 2 to 1f),
                        semText = unit(SmartSnapshot.TEXT_DIM, (if (i == 1) 1 else 2) to 1f),
                        meta = TrackMeta("Other $i", "A$i", "Album $i", if (i % 10 == 0) "Jazz" else "Soundtrack", 2008),
                    ),
                )
            }
            for (i in 1..40) {
                add(
                    SmartTrack(
                        id = TrackId("bg$i"),
                        audio = unit(SmartSnapshot.AUDIO_DIM, (200 + i) to 1f),
                        meta = TrackMeta("Bg $i", "B$i", "BgAlb $i", "Jazz", 2008),
                    ),
                )
            }
        }
        val snapshot = requireNotNull(SmartSnapshot.build(tracks))
        val plainHop0 = SmartChain(
            snapshot = snapshot,
            runtime = null,
            tuning = ChainTuning(continueAfterExhaustion = true, engineB = false),
        ).build(TrackId("seed"), 1, FloatArray(1))
        val engineBResult = SmartChain(
            snapshot = snapshot,
            runtime = null,
            tuning = ChainTuning(continueAfterExhaustion = true, engineB = true),
        ).build(TrackId("seed"), 1, FloatArray(1))
        val plainIds = plainHop0.pool.map { snapshot.tracks[it].id.value }
        val engineBIds = engineBResult.pool.map { snapshot.tracks[it].id.value }
        assertEquals(plainIds, engineBIds, "strict Engine B keeps candidate pool selection unchanged")
        assertTrue("ost1" !in engineBIds, "strict Engine B does not inject compilation/album tracks into pool")
        assertEquals("other1", engineBResult.rows.firstOrNull()?.let { snapshot.tracks[it].id.value })
    }
}
