/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart.personal

import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.test.Test
import kotlin.test.assertEquals

internal class RecentSmartSkipTest {
    private val now = 1_700_000_000_000L
    private val day = 86_400_000L
    private val candidate = TrackId("candidate")
    private val alternate = TrackId("alternate")
    private val other = TrackId("other")
    private val library = listOf(
        PersonalTrack(candidate, "song", listOf("artist")),
        PersonalTrack(alternate, "song", listOf("artist")),
        PersonalTrack(other, "other", listOf("artist")),
    )

    private fun listen(
        at: Long = now,
        start: PersonalStart = PersonalStart.AUTO,
        smart: Boolean = start == PersonalStart.AUTO,
        skipped: Boolean = true,
        heard: Long? = if (skipped) 5_000L else 150_000L,
        forYou: Boolean = false,
        track: TrackId = candidate,
    ) = PersonalListen(
        trackId = track,
        startedAtMs = at,
        listenedMs = heard,
        playedMs = 5_000L,
        completed = !skipped,
        skipped = skipped,
        start = start,
        smartSourced = smart,
        forYou = forYou,
    )

    private fun penalty(vararg events: PersonalListen): Float {
        val model = PersonalModel.build(events.toList(), library, nowMs = now)
        return model.skipPenalty(model.songOf(candidate))
    }

    @Test
    fun onlySmartAutoSkipsGetTheAdditionalPenalty() {
        assertEquals(0.35f, penalty(listen()), 0.00001f)
        assertEquals(0.10f, penalty(listen(smart = false)))
        assertEquals(0.10f, penalty(listen(forYou = true)))
        assertEquals(0.10f, penalty(listen(start = PersonalStart.PICK, smart = true)))
        assertEquals(0.10f, penalty(listen(start = PersonalStart.UNKNOWN, smart = true)))
        assertEquals(0f, penalty(listen(start = PersonalStart.IMPORTED, heard = null)))
        assertEquals(0f, PersonalModel.EMPTY.skipPenalty(-1))
    }

    @Test
    fun accidentalSkipsAreIgnoredAndLegacyEventsUseThePlayhead() {
        assertEquals(0f, penalty(listen(heard = 1_999L)))
        assertEquals(0.35f, penalty(listen(heard = 2_000L)), 0.00001f)
        assertEquals(0.35f, penalty(listen(heard = null)), 0.00001f)
        assertEquals(0.35f, penalty(listen(now - 10_000), listen(heard = 300L)), 0.00001f)
    }

    @Test
    fun aLaterPositiveChoiceOrSmartPlayClearsOnlyTheAdditionalPenalty() {
        val rejected = listen(now - 10_000)
        for (start in listOf(PersonalStart.PICK, PersonalStart.QUEUED, PersonalStart.AUTO)) {
            assertEquals(0.10f, penalty(rejected, listen(start = start, skipped = false)), 0.00001f)
        }
        // The listener pressed Next on the song before, or came back to it, and heard the suggestion.
        for (start in listOf(PersonalStart.SKIP_NEXT, PersonalStart.SKIP_PREVIOUS, PersonalStart.REPEAT)) {
            assertEquals(0.10f, penalty(rejected, listen(start = start, smart = true, skipped = false)), 0.00001f)
            assertEquals(0.35f, penalty(rejected, listen(start = start, smart = true, forYou = true, skipped = false)), 0.00001f)
            assertEquals(0.35f, penalty(rejected, listen(start = start, smart = false, skipped = false)), 0.00001f)
        }
        assertEquals(0.35f, penalty(rejected, listen(smart = false, skipped = false)), 0.00001f)
        assertEquals(0.35f, penalty(rejected, listen(forYou = true, skipped = false)), 0.00001f)
        assertEquals(0.35f, penalty(rejected, listen(start = PersonalStart.IMPORTED, skipped = false)), 0.00001f)
        assertEquals(0.45f, penalty(rejected, listen(start = PersonalStart.QUEUED)), 0.00001f)
    }

    @Test
    fun theWindowIsInclusiveAndTheUnderlyingSkipSurvivesExpiry() {
        assertEquals(0.35f, penalty(listen(now - 30 * day)), 0.00001f)
        assertEquals(0.10f, penalty(listen(now - 30 * day - 1)))
        assertEquals(0.10f, penalty(listen(now + 1)))
    }

    @Test
    fun repeatedDismissalsShareOneFlagAndTheExistingCap() {
        val newest = listen()
        val previous = listen(now - 10_000)
        assertEquals(0.45f, penalty(previous, newest), 0.00001f)
        assertEquals(0.50f, penalty(listen(now - 20_000), previous, newest))
    }

    @Test
    fun versionsShareHistoryButOtherSongsDoNotAndNoExtraArrayIsRetained() {
        val model = PersonalModel.build(listOf(listen()), library, nowMs = now)
        assertEquals(0.35f, model.skipPenalty(model.songOf(alternate)), 0.00001f)
        assertEquals(0f, model.skipPenalty(model.songOf(other)))
        assertEquals(PersonalModel.build(emptyList(), library).retainedBytes(), model.retainedBytes())
        assertEquals(0.10f, penalty(listen(now - 10_000), listen(track = alternate, skipped = false)), 0.00001f)
    }
}
