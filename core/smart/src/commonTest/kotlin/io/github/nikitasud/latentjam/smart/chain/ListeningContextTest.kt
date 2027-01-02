/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart.chain

import io.github.nikitasud.latentjam.smart.SmartHistoryEvent
import io.github.nikitasud.latentjam.smart.TrackId
import io.github.nikitasud.latentjam.smart.personal.PersonalInputs
import io.github.nikitasud.latentjam.smart.personal.PersonalModel
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

internal class ListeningContextTest {
    private val now = 1_800_000_000_000L
    private val day = 86_400_000L
    private fun unit(dim: Int, i: Int) = FloatArray(dim).also { it[i] = 1f }
    private val tracks = List(48) { i ->
        SmartTrack(
            id = TrackId("song$i"),
            audio = unit(SmartSnapshot.AUDIO_DIM, if (i < 6) 0 else i),
            text = if (i == 5) null else unit(SmartSnapshot.TEXT_DIM, if (i < 6) 0 else i),
            semText = unit(SmartSnapshot.TEXT_DIM, if (i < 6) 0 else i),
            meta = TrackMeta("Track $i", "Artist $i", null, "Jazz", 2010),
        )
    }
    private val snapshot = assertNotNull(SmartSnapshot.build(tracks))
    private fun event(row: Int, age: Long, skip: Boolean = false) =
        SmartHistoryEvent(TrackId("song$row"), now - age, if (skip) 0f else 1f, !skip, skip)
    @Test
    fun openingThemeKeepsTheOriginalScaleAndAllOtherEvidence() {
        val width = ThemePool.FEATURES
        val features = FloatArray(width * 2).also {
            it[0] = -1f
            it[width] = 1f
            it[1] = 1f
            it[width + 1] = 3f
        }
        val t = ThemePool(FloatArray(width).also { it[0] = 3f; it[1] = 1f })
        val full = t.zScores(2, features)
        assertEquals(-1f, full[0])
        assertEquals(1f, full[1])
        val open = t.openingScores(2, features)
        assertEquals(-0.25f, open[0])
        assertEquals(0.25f, open[1])
        assertTrue(full.contentEquals(t.zScores(2, features)))
        assertTrue(t.openingScores(2, FloatArray(2 * width)).all { it == 0f })
        assertTrue(t.openingScores(1, FloatArray(width)).all { it == 0f })
        assertEquals(0, t.openingScores(0, FloatArray(0)).size)
    }

    @Test
    fun openingIntentRetainsTheFloorAndTheTextVotes() {
        val a = IntentAffinity(0, FloatArray(snapshot.size) { 0.25f + it * 0.01f }.also { it[0] = 0.1f },
            assertNotNull(snapshot.centeredText))
        val pool = IntArray(snapshot.size) { it }
        val s = FloatArray(pool.size) { 0.3f }
        val t = FloatArray(pool.size) { 0.4f }
        val open = assertNotNull(a.adjustment(pool, s, t, true))
        val full = assertNotNull(a.adjustment(pool, s, t))
        assertEquals(0f, open[0])
        assertTrue(full.contentEquals(assertNotNull(a.adjustment(pool, s, t, false))))
        assertTrue(full.indices.any { full[it] != open[it] })
        val credits = assertNotNull(snapshot.centeredText)
        val names = assertNotNull(SemanticZ.standardize(FloatArray(pool.size) {
            if (credits.present(it)) credits.dot(0, it) else Float.NaN
        }))
        assertTrue(!credits.present(5))
        assertEquals(0f, open[5])
        for (i in 1 until snapshot.size) {
            assertEquals(IntentAffinity.adjustment(0.25f + i * 0.01f, 0f, s[i], t[i], names[i]), open[i])
        }
    }

    @Test
    fun agreementRequiresThreePresentChoicesAndStopsAfterTheFirstVeto() {
        val rows = listOf(null, 0, 5, 27)
        for (x in rows) for (y in rows) for (z in rows) {
            val candidates = listOf(x, y, z)
            var count = 0
            val selected = openingEvidence {
                assertEquals(count++, it.ordinal)
                candidates[it.ordinal]
            }
            val joint = x != null && x == y && x == z
            assertEquals(if (joint) OpeningEvidence.BOTH else OpeningEvidence.BASE, selected)
            assertEquals(if (x == null) 1 else if (x != y) 2 else 3, count)
        }
    }

    private val seed = event(0, 0)
    private fun context(vararg history: SmartHistoryEvent) =
        ListeningContext.build(snapshot, 0, history.toList() + seed, true)

    @Test
    fun noEvidenceFromAnEmptyLogOrAnUnfinishedPair() {
        assertNull(context())
        assertNull(context(event(1, day)))
        assertNull(ListeningContext.build(snapshot, 0, listOf(seed, event(1, 0)), true))
        assertNull(context(event(0, day), event(1, day - 1_800_001)))
        assertNull(context(event(0, day), event(99, day - 1), event(1, day - 2)))
    }

    @Test
    fun adjacentPlaysCountOnceEitherWayAndSkipsTakePriority() {
        val first = event(0, 3 * day)
        val next = event(1, 3 * day - 60_000)
        val score = assertNotNull(context(first, next)).adjustment(1)
        assertTrue(score > 0f)
        assertEquals(score, assertNotNull(context(first, next, event(0, day), event(1, day - 1))).adjustment(1))
        assertEquals(score, assertNotNull(context(event(1, day), event(0, day - 1))).adjustment(1))
        assertTrue(assertNotNull(context(first, next, event(1, day, skip = true))).adjustment(1) < 0f)
        assertEquals(score, assertNotNull(context(event(1, 4 * day, skip = true), first, next)).adjustment(1))
        assertEquals(score, assertNotNull(context(event(1, 8 * day, skip = true), first, next)).adjustment(1))
    }

    @Test
    fun lastSkipResetsPositiveEvidenceAndKeepsTheBrake() {
        val a = event(0, 3 * day)
        val b = event(1, 3 * day - 60_000)
        for (gap in listOf(10_000L, 1_800_000L)) {
            val state = assertNotNull(context(a, b, event(4, gap, skip = true)))
            assertEquals(0f, state.adjustment(1))
            assertEquals(-2f, state.adjustment(4))
        }
        assertTrue(assertNotNull(context(a, b, event(4, 1_800_001, skip = true))).adjustment(1) > 0f)
    }

    @Test
    fun boundedPenaltyHasAnExpiryAndAGenuineRecovery() {
        val old = event(1, 7 * day, true)
        val cut = event(1, 2 * day, true)
        val recent = event(1, day, true)
        val live = event(3, 60_000)
        for (first in listOf(true, false)) {
            fun score(vararg events: SmartHistoryEvent) =
                assertNotNull(context(*events, live)).adjustment(1, first)
            assertTrue(score() > 0f)
            assertEquals(-2f, score(old))
            assertEquals(-8f, score(old, cut, recent))
            assertEquals(-2f, score(old, event(1, day).copy(completed = false)))
            assertEquals(score(), score(old, event(1, day)))
            assertEquals(score(), score(event(1, 7 * day + 1, true)))
            val second = event(1, 14 * day, true)
            assertEquals(-8f, score(event(1, 28 * day, true), second))
            assertEquals(score(), score(event(1, 28 * day + 1, true), second))
            assertEquals(score(), score(event(1, 28 * day, true), event(1, 15 * day), second))
            assertEquals(score(), score(event(1, 28 * day, true), second, event(1, day)))
        }
        assertNull(context(event(1, 0, true)))
        assertNull(context(event(1, day, true), event(2, 2 * day, true)))
        assertNull(context(event(99, day, true)))
    }

    @Test
    fun unrelatedOrMissingEvidenceDoesNotMoveATrack() {
        val live = assertNotNull(context(event(3, 60_000)))
        assertTrue(live.adjustment(1) > 0f)
        assertEquals(0f, live.adjustment(5)) // no credit text
        assertEquals(0f, live.adjustment(25)) // unrelated audio
        assertEquals(0f, assertNotNull(context(event(25, 60_000))).adjustment(1))
        assertEquals(live.adjustment(1), assertNotNull(context(event(3, 90_000), event(3, 60_000))).adjustment(1))
        assertNull(context(event(3, 1_800_001)))
    }

    @Test
    fun subsequentScoresCannotPoisonTheFirstPickOrBypassARejection() {
        val evidence = assertNotNull(context(event(0, 2 * day), event(1, 2 * day - 30_000)))
        val first = evidence.adjustment(1)
        val rest = evidence.adjustment(1, first = false)
        assertTrue(rest > first)
        assertEquals(first, evidence.adjustment(1))
        assertEquals(rest, evidence.adjustment(1, first = false))
        val skipped = assertNotNull(context(event(0, 2 * day), event(1, 2 * day - 30_000), event(1, day, true)))
        assertTrue(skipped.adjustment(1, first = false) < 0f)
    }

    @Test
    fun actualChainRestrictsContextToNewStartsWithLearningEnabled() {
        val history = listOf(event(0, 15 * day), event(2, 15 * day - 60_000), seed)
        val personal = PersonalTerm(snapshot, PersonalInputs(PersonalModel.EMPTY, hearts = setOf(tracks.last().id)))
        fun pick(learn: Boolean, opening: Boolean, marked: Boolean = false, events: List<SmartHistoryEvent> = history) =
            SmartChain(
                snapshot, runtime = null,
                companionGroups = if (marked) listOf(setOf(tracks[0].id, tracks[1].id)) else emptyList(),
                tuning = ChainTuning(
                    engineB = true, openingAffinity = opening, continueAfterExhaustion = true,
                    neighbourhoodBonus = 0f, theme = ThemePool(FloatArray(ThemePool.FEATURES)),
                    companionPoints = Rerank.COMPANION_POINTS, personal = personal.takeIf { learn },
                ),
            ).build(seed.trackId, 1, FloatArray(1), historyEvents = events)
        val on = pick(true, true)
        assertEquals(listOf(2), on.rows)
        assertTrue(2 in on.personalChanged)
        assertEquals(pick(false, true).pool, on.pool)
        assertEquals(pick(false, true).rows, pick(true, false).rows)
        assertTrue(pick(false, true).rows != on.rows)
        assertEquals(pick(false, true, true).rows, pick(true, true, true).rows)
        assertEquals(pick(false, true, events = listOf(seed)).rows, pick(true, true, events = listOf(seed)).rows)
    }

    @Test
    fun independentCompletionsHelpOnlyOnceAndTheNextSkipWins() {
        val live = event(3, 60_000)
        fun score(vararg past: SmartHistoryEvent) = assertNotNull(context(*past, live)).adjustment(1)
        val a = event(1, 5 * day)
        val b = event(1, 3 * day)
        val c = event(1, day)
        val skip = event(1, 2 * day, true)
        assertTrue(score(a, b) > score())
        assertEquals(score(a, b), score(a, b, c))
        assertEquals(score(), score(a, event(1, 5 * day - 1_800_000)))
        assertEquals(score(), score(a, b.copy(completed = false)))
        assertTrue(score(a, b, skip) < 0f)
        assertEquals(score(), score(a, b, skip, c))
        assertEquals(score(), score(event(1, 29 * day), c))
        val reset = assertNotNull(context(a, b, event(4, 50_000, true)))
        assertEquals(2f, reset.adjustment(1))
        assertEquals(0f, reset.adjustment(1, first = false))
        val strong = assertNotNull(context(a, b, live))
        val plain = assertNotNull(context(live))
        assertEquals(plain.adjustment(1, first = false), strong.adjustment(1, first = false))
    }

    @Test
    fun recentAndConsecutiveSkipsOnlyProtectTheIntendedPrefix() {
        fun count(vararg events: SmartHistoryEvent) = ListeningContext.protectedCount(events.toList() + seed)
        val last = event(3, 5_000, true)
        assertEquals(1, count())
        assertEquals(1, count(event(2, 1_800_001)))
        assertEquals(2, count(event(2, 1_800_000)))
        assertEquals(5, count(last))
        assertEquals(5, count(event(2, 60_000), last))
        assertEquals(5, count(event(2, 1_800_001, true), last))
        assertEquals(2, count(event(2, 1_800_000, true), last))
        assertEquals(2, count(event(2, 60_000, true), event(3, 5_000)))
    }
}
