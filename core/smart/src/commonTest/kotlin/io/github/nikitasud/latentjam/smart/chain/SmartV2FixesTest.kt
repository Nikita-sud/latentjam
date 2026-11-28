/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart.chain

import io.github.nikitasud.latentjam.smart.SmartHistoryEvent
import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.math.abs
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
    fun `text channel retrieves candidates even when predictor runtime is null`() {
        // Seed 0 has NO artist descriptor; tracks 1..150 are closer in audio, tracks 151..160 are far in audio
        // but identical to seed 0 in MiniLM text space. Without the libraryChannels fix, text channel was empty
        // whenever runtime == null, so 151..160 never entered the 128-track pool.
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
        assertTrue((151..160).any { it in poolIds }, "text-nearest tracks must enter pool when runtime == null: $poolIds")
    }

    @Test
    fun `textPoolChannel retrieves text neighbours alongside artist descriptors`() {
        val tracks = buildList {
            add(
                SmartTrack(
                    id = TrackId("0"),
                    audio = unit(SmartSnapshot.AUDIO_DIM, 0 to 1f),
                    text = unit(SmartSnapshot.TEXT_DIM, 0 to 1f),
                    descriptor = unit(384, 0 to 1f),
                    meta = TrackMeta("Seed", "Artist 0", null, "Pop", 2010),
                ),
            )
            for (i in 1..140) {
                add(
                    SmartTrack(
                        id = TrackId("$i"),
                        audio = unit(SmartSnapshot.AUDIO_DIM, 0 to 0.9f, (10 + i) to 0.4f),
                        text = unit(SmartSnapshot.TEXT_DIM, 1 to 1f, (10 + i) to 0.2f),
                        descriptor = unit(384, 0 to 0.9f, (10 + i) to 0.4f),
                        meta = TrackMeta("DescAudio $i", "B$i", null, "Metal", 1980),
                    ),
                )
            }
            for (j in 141..150) {
                add(
                    SmartTrack(
                        id = TrackId("$j"),
                        audio = unit(SmartSnapshot.AUDIO_DIM, 0 to -0.5f, (200 + j) to 1f),
                        text = unit(SmartSnapshot.TEXT_DIM, 0 to 1f, (j - 130) to 0.05f),
                        descriptor = unit(384, 2 to 1f),
                        meta = TrackMeta("TextOnly $j", "C$j", null, "Pop", 2010),
                    ),
                )
            }
        }
        val snapshot = requireNotNull(SmartSnapshot.build(tracks))
        val off = SmartChain(snapshot, null, tuning = ChainTuning(continueAfterExhaustion = true, textPoolChannel = false))
            .build(TrackId("0"), 12, FloatArray(5)).pool.map { snapshot.tracks[it].id.value.toInt() }.toSet()
        val on = SmartChain(snapshot, null, tuning = ChainTuning(continueAfterExhaustion = true, textPoolChannel = true))
            .build(TrackId("0"), 12, FloatArray(5)).pool.map { snapshot.tracks[it].id.value.toInt() }.toSet()
        assertTrue((141..150).none { it in off }, "legacy flag keeps descriptor-only behaviour")
        assertTrue((141..150).any { it in on }, "textPoolChannel pulls text neighbours alongside descriptors")
    }

    @Test
    fun `ThemePool respects artist pack languages and excludes reference from z-score stats`() {
        val tracks = listOf(
            SmartTrack(TrackId("0"), unit(SmartSnapshot.AUDIO_DIM, 0 to 1f), meta = TrackMeta("Song A", "French Artist", null, "Pop", 2010, artistLanguages = setOf("fr"))),
            SmartTrack(TrackId("1"), unit(SmartSnapshot.AUDIO_DIM, 0 to 0.8f, 1 to 0.6f), meta = TrackMeta("Song B", "English Artist", null, "Pop", 2010, artistLanguages = setOf("en"))),
            SmartTrack(TrackId("2"), unit(SmartSnapshot.AUDIO_DIM, 0 to 0.6f, 2 to 0.8f), meta = TrackMeta("Song C", "French Artist 2", null, "Pop", 2010, artistLanguages = setOf("fr"))),
            SmartTrack(TrackId("3"), unit(SmartSnapshot.AUDIO_DIM, 0 to 0.2f, 3 to 0.9f), meta = TrackMeta("Song D", "German Artist", null, "Pop", 2010, artistLanguages = setOf("de"))),
        )
        val snapshot = requireNotNull(SmartSnapshot.build(tracks))
        val f = ThemePool.features(snapshot, 0)
        val k = ThemePool.FEATURES
        assertEquals(0f, f[1 * k + 4], "French vs English (both Latin script) must not count as same language")
        assertEquals(1f, f[2 * k + 4], "French vs French counts as same language")
        assertEquals(0f, f[3 * k + 4], "French vs German must not count as same language")
        // Audio z-scores of non-reference rows (1, 2, 3) should have mean ~ 0 when reference (row 0) is excluded.
        val meanOther = (f[1 * k] + f[2 * k] + f[3 * k]) / 3f
        assertTrue(abs(meanOther) < 1e-4f, "reference row must be excluded from z-score mean: got $meanOther")
    }

    @Test
    fun `era multiplier never goes negative for multi-century gaps`() {
        val bach = TrackMeta("Fugue", "Bach", null, "Classical", 1720)
        val modern = TrackMeta("Modern", "Artist", null, "Classical", 2024)
        val mult = MetadataRerank.adjustMultiplier(bach, modern)
        assertTrue(mult > 0f, "multiplier must stay strictly positive: got $mult")
        assertTrue(mult >= MetadataRerank.ERA_MULTIPLIER_FLOOR * MetadataRerank.CROSS_LANGUAGE_PENALTY)
    }

    @Test
    fun `indie overlaps with indie rock and rock`() {
        val indie = GenreSets.families("Indie")
        val indieRock = GenreSets.families("Indie Rock")
        assertTrue(GenreSets.overlap(indie, indieRock) > 0f, "Indie ($indie) and Indie Rock ($indieRock) must overlap")
    }

    @Test
    fun `in-session skip steering pushes next pick away from skipped cluster`() {
        // Seed 0 sits halfway between cluster A (axis 1: tracks 1..5) and cluster B (axis 2: tracks 6..10).
        // Track 1 (cluster A) has slightly higher cosine to seed than cluster B; skipping track 1 in the current
        // sitting should steer the very next pick into cluster B when sessionSteering > 0.
        val tracks = buildList {
            add(SmartTrack(TrackId("0"), unit(SmartSnapshot.AUDIO_DIM, 0 to 1f), meta = TrackMeta("Seed", "S", null, "Pop", 2010)))
            for (i in 1..5) {
                add(SmartTrack(TrackId("A$i"), unit(SmartSnapshot.AUDIO_DIM, 0 to 0.72f, 1 to 0.69f, (20 + i) to 0.05f), meta = TrackMeta("A$i", "ArtA$i", null, "Pop", 2010)))
            }
            for (j in 1..5) {
                add(SmartTrack(TrackId("B$j"), unit(SmartSnapshot.AUDIO_DIM, 0 to 0.70f, 2 to 0.71f, (40 + j) to 0.05f), meta = TrackMeta("B$j", "ArtB$j", null, "Pop", 2010)))
            }
            for (k in 1..20) {
                add(SmartTrack(TrackId("F$k"), unit(SmartSnapshot.AUDIO_DIM, (60 + k) to 1f), meta = TrackMeta("F$k", "ArtF$k", null, "Jazz", 1970)))
            }
        }
        val snapshot = requireNotNull(SmartSnapshot.build(tracks))
        val events = listOf(
            SmartHistoryEvent(TrackId("0"), startedAtMs = 1_000_000L, playedFraction = 1f, completed = true, skipped = false),
            SmartHistoryEvent(TrackId("A1"), startedAtMs = 1_180_000L, playedFraction = 0.05f, completed = false, skipped = true),
            SmartHistoryEvent(TrackId("A2"), startedAtMs = 1_195_000L, playedFraction = 0.05f, completed = false, skipped = true),
        )
        val plain = SmartChain(snapshot, null, tuning = ChainTuning(continueAfterExhaustion = true, sessionSteering = 0f))
            .build(TrackId("0"), 5, FloatArray(5), historyEvents = events).rows.map { snapshot.tracks[it].id.value }
        val steered = SmartChain(snapshot, null, tuning = ChainTuning(continueAfterExhaustion = true, sessionSteering = 2.0f))
            .build(TrackId("0"), 5, FloatArray(5), historyEvents = events).rows.map { snapshot.tracks[it].id.value }
        assertTrue(plain.first().startsWith("A"), "without steering, slightly closer cluster A wins: $plain")
        assertTrue(steered.first().startsWith("B"), "with skip steering, cluster B wins after skipping A1 & A2: $steered")
    }

    @Test
    fun `energy-aware JourneySequencer eliminates harsh energy oscillation`() {
        // Tracks share identical audio cosines to all others except small jitter, while energies alternate 0.1 / 0.9.
        val energies = floatArrayOf(0.10f, 0.90f, 0.15f, 0.85f, 0.20f, 0.80f, 0.95f)
        val tracks = energies.mapIndexed { idx, e ->
            SmartTrack(
                id = TrackId("E$idx"),
                audio = unit(SmartSnapshot.AUDIO_DIM, 0 to 1f, (idx + 1) to 0.05f),
                energy = e,
                meta = TrackMeta("T$idx", "Art$idx", null, "Pop", 2010),
            )
        }
        val snapshot = requireNotNull(SmartSnapshot.build(tracks))
        val input = tracks.indices.toList()
        val ordered = JourneySequencer.order(snapshot, input, energyWeight = 1.0f)
        fun energyJumps(seq: List<Int>) = seq.zipWithNext().sumOf { (a, b) -> abs(energies[a] - energies[b]).toDouble() }
        assertEquals(input.first(), ordered.first())
        assertEquals(input.last(), ordered.last())
        assertTrue(energyJumps(ordered) < energyJumps(input) * 0.5, "energy jumps should drop sharply: ${energyJumps(ordered)} vs ${energyJumps(input)}")
    }

    @Test
    fun `Apache-2 mood clash head decodes and produces asymmetric clash hinge`() {
        val tracks = buildList {
            // Seed + tracks with distinct audio vectors so library z-scores span > 0.5 SD.
            add(SmartTrack(TrackId("seed"), unit(SmartSnapshot.AUDIO_DIM, 0 to 1f), meta = TrackMeta("S", "A", null, "Pop", 2010)))
            for (i in 1..20) {
                add(
                    SmartTrack(
                        id = TrackId("T$i"),
                        audio = unit(SmartSnapshot.AUDIO_DIM, 0 to (1f - i * 0.08f), (i * 17 % 900 + 1) to (i * 0.1f)),
                        meta = TrackMeta("T$i", "A$i", null, "Pop", 2010),
                    ),
                )
            }
        }
        val snapshot = requireNotNull(SmartSnapshot.build(tracks))
        val profiles = MoodClashHead.computeLibraryProfiles(snapshot.rawAudio)
        assertEquals(tracks.size * MoodClashHead.AXES, profiles.size)
        val hinge = MoodClashHead.clashHinge(profiles, snapshot.size, 0)
        assertEquals(0f, hinge[0], "reference row must have 0 penalty")
        assertTrue(hinge.all { it <= 0f }, "clash hinge must never be positive (no bonus, penalty only)")
        assertTrue(hinge.any { it == 0f } && hinge.any { it < -0.1f }, "hinge must stay 0 for close tracks and penalize clashes: ${hinge.toList()}")
    }
}
