/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.history

import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import java.time.LocalDate
import java.time.LocalTime
import java.time.ZoneId
import java.util.TimeZone
import kotlin.test.Test
import kotlin.test.assertEquals

/**
 * Daily streaks through the real [localTimePoint] in zones whose clocks change at midnight: a local day of 23 hours
 * without a 00:00, and one of 25 hours whose last hour comes twice.
 */
internal class MidnightDstStreakTest {

    @Test
    fun aStreakRunsThroughDaysWhoseMidnightIsSkippedOrRepeated() {
        val cases = listOf(
            // 2018-11-04 00:00 -> 01:00; 2019-02-17 00:00 -> 2019-02-16 23:00.
            "America/Sao_Paulo" to LocalDate.of(2018, 11, 4),
            "America/Sao_Paulo" to LocalDate.of(2019, 2, 16),
            // 2019-03-31 00:00 -> 01:00; 2019-10-27 00:00 -> 2019-10-26 23:00.
            "Asia/Beirut" to LocalDate.of(2019, 3, 31),
            "Asia/Beirut" to LocalDate.of(2019, 10, 26),
            // 2019-03-10 00:00 -> 01:00.
            "America/Havana" to LocalDate.of(2019, 3, 10),
        )
        val original = TimeZone.getDefault()
        try {
            for ((zoneName, odd) in cases) {
                val zone = ZoneId.of(zoneName)
                TimeZone.setDefault(TimeZone.getTimeZone(zone))
                // localTimePoint re-reads the default zone at most once a second.
                Thread.sleep(1_100)
                val days = (-2L..2L).map { odd.plusDays(it) }
                val starts = days.flatMap { date ->
                    val first = date.atStartOfDay(zone)
                    val last = date.atTime(LocalTime.of(23, 59)).atZone(zone).withLaterOffsetAtOverlap()
                    listOf(first.toInstant().toEpochMilli(), last.toInstant().toEpochMilli())
                }
                // Every listen lands on its own local date, one day after the last.
                val epochDays = starts.map { localTimePoint(it).epochDay }
                val expected = days.flatMap { listOf(it.toEpochDay(), it.toEpochDay()) }
                assertEquals(expected, epochDays, "$zoneName around $odd")

                val events = starts.mapIndexed { i, at ->
                    ListenEvent(TrackId("t$i"), at, 180_000, 200_000, completed = true, skipped = false, listenedMs = 180_000)
                }
                val now = days.last().atTime(23, 59, 30).atZone(zone).withLaterOffsetAtOverlap().toInstant().toEpochMilli()
                val habits = ListeningInsights.habits(
                    history = ListeningNormalization.normalize(events, now),
                    catalog = { id -> TrackDescriptor(id, title = id.value, artist = "A") },
                    librarySize = 100,
                    nowMs = now,
                )
                assertEquals(5, habits.currentStreakDays, "$zoneName around $odd")
                assertEquals(5, habits.longestStreakDays, "$zoneName around $odd")
            }
        } finally {
            TimeZone.setDefault(original)
        }
    }
}
