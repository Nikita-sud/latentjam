/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.history.ListenEvent
import io.github.nikitasud.latentjam.history.ListenOrigin
import io.github.nikitasud.latentjam.history.ListenStart
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.test.Test
import kotlin.test.assertFalse
import kotlin.test.assertEquals
import kotlin.test.assertTrue

class ForYouTodayTest {
    private val day = 86_400_000L
    private val now = 100 * day
    private val library = ('a'..'g').associate { name ->
        val id = TrackId(name.toString())
        id to TrackDescriptor(id = id, title = "Title $name")
    }

    private fun event(
        id: String,
        ageDays: Int,
        start: ListenStart? = ListenStart.USER_PICK,
        skipped: Boolean = false,
    ) = ListenEvent(
        trackId = TrackId(id),
        startedAtMs = now - ageDays * day,
        playedMs = if (skipped) 3_000L else 60_000L,
        trackDurationMs = 180_000L,
        completed = false,
        skipped = skipped,
        origin = start?.let { ListenOrigin(start = it) },
    )

    private fun select(
        events: List<ListenEvent>,
        dayIndex: Int = 0,
        excluded: Set<TrackId> = emptySet(),
    ) = ForYouToday.select(library, events, now, dayIndex, excluded).map { it.id.value }

    @Test
    fun recentSlotsUseTheLatestOtherChoicesEvenWhenAFourthFavouriteOutscoresThem() {
        val events = listOf(
            event("a", 1), event("e", 2), event("f", 3), event("a", 4),
            event("b", 4), event("b", 5), event("c", 5), event("c", 6),
            event("d", 6), event("d", 7), event("a", 8), event("g", 9),
        )
        assertEquals(listOf("a", "b", "c", "e", "f"), select(events))
        assertEquals(select(events), select(events.reversed()))
        assertEquals(listOf("a", "c", "b", "e", "f"), select(events, dayIndex = 1))
        assertEquals(select(events), select(events, dayIndex = 2))
    }

    @Test
    fun onePickOutweighsTwoPicksMoreThanAWeekOlder() {
        val events = listOf(event("a", 1), event("b", 9), event("b", 10), event("c", 13))
        assertEquals(listOf("a", "b", "c"), select(events))
    }

    @Test
    fun onlyUnskippedAvailablePicksThroughNowCanClaimEitherSlot() {
        val events = listOf(
            event("a", 1, skipped = true), event("b", 2, ListenStart.AUTO_ADVANCE),
            event("c", -1), event("d", 4), event("removed", 5), event("e", 6),
            event("f", 7, null), event("g", 8, ListenStart.SKIP_NEXT), event("e", 9),
        )
        assertEquals(listOf("e"), select(events, excluded = setOf(TrackId("d"))))
    }

    @Test
    fun todayCanStandAloneAndExcludesTheQueueAndResumeAction() {
        val choices = listOf("a", "b", "c", "d", "e").mapIndexed { i, id -> event(id, i + 1) }
        val page = ForYouBuilder.build(
            library.values.take(5), emptyMap(), choices, now,
            localDayOf = { it / day }, localHourOf = { 12 },
        )
        assertFalse(page.isEmpty)
        assertEquals(5, page.today.size)
        assertEquals(null, page.hero)
        assertTrue(page.sections.isEmpty())

        val unfinished = event("f", 0).copy(
            startedAtMs = now - 100_000, playedMs = 70_000, trackDurationMs = 600_000,
        )
        val richer = ForYouBuilder.build(
            library.values.toList(), emptyMap(), listOf(unfinished, event("g", 1)) + choices,
            now, excluded = setOf(TrackId("g")), localDayOf = { it / day }, localHourOf = { 12 },
        )
        assertEquals(TrackId("f"), richer.hero?.track?.id)
        assertEquals(70_000L, richer.hero?.resumeAtMs)
        assertEquals(page.today, richer.today)
        assertTrue(richer.sections.flatMap { it.cards }.none { it.track in richer.today })
    }

    @Test
    fun skippedSeekDoesNotRestoreAnEarlierInterruption() {
        val older = event("a", 2).copy(playedMs = 90_000, trackDurationMs = 600_000)
        val skipped = older.copy(
            startedAtMs = now - day, playedMs = 310_000, listenedMs = 2_000, skipped = true,
        )
        val page = ForYouBuilder.build(
            library.values.toList(), emptyMap(), listOf(skipped, older), now, localDayOf = { it / day },
        )
        assertEquals(null, page.hero?.resumeAtMs)
        assertTrue(page.sections.none { it.kind == ForYouSectionKind.CONTINUE })
    }

    @Test
    fun aShortReturnToALongRecordingKeepsItsPlace() {
        val left = event("a", 3).copy(playedMs = 1_800_000, trackDurationMs = 7_200_000)
        val back = left.copy(startedAtMs = now - 2 * day, playedMs = 1_820_000, listenedMs = 20_000, skipped = true)
        val again = back.copy(startedAtMs = now - day, playedMs = 1_825_000, listenedMs = 5_000)
        for (events in listOf(listOf(back, left), listOf(again, back, left))) {
            val page = ForYouBuilder.build(library.values.toList(), emptyMap(), events, now, localDayOf = { it / day })
            assertEquals(TrackId("a"), page.hero?.track?.id)
            assertEquals(events.first().playedMs, page.hero?.resumeAtMs)
        }
    }

    @Test
    fun absentOrUnattributedHistoryLeavesTheExistingFallbackInCharge() {
        assertTrue(select(emptyList()).isEmpty())
        assertTrue(select(listOf(event("b", 2, null), event("a", 1, ListenStart.REPEAT))).isEmpty())
    }
}
