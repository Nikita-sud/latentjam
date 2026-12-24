/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.library

import platform.Foundation.NSCalendar
import platform.Foundation.NSCalendarIdentifierBuddhist
import platform.Foundation.NSCalendarIdentifierGregorian
import platform.Foundation.NSCalendarIdentifierIslamicUmmAlQura
import platform.Foundation.NSCalendarIdentifierJapanese
import platform.Foundation.NSCalendarIdentifierPersian
import platform.Foundation.NSDate
import platform.Foundation.NSTimeZone
import platform.Foundation.dateWithTimeIntervalSince1970
import platform.Foundation.timeZoneForSecondsFromGMT
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull

class ReleaseYearTest {

    @Test
    fun aReleaseDateGivesTheYearMusicFilesTheSongUnder() {
        // A fixed moment in June 2024, in every time zone: built from the phone's own calendar, the date would shift
        // with whatever calendar reads it.
        assertEquals(2024, releaseYear(NSDate.dateWithTimeIntervalSince1970(1_718_452_800.0)))
    }

    @Test
    fun theYearIsGregorianWhateverCalendarThePhoneUses() {
        val june2024 = NSDate.dateWithTimeIntervalSince1970(1_718_452_800.0)
        for (identifier in listOf(
            NSCalendarIdentifierBuddhist, NSCalendarIdentifierJapanese, NSCalendarIdentifierPersian,
            NSCalendarIdentifierIslamicUmmAlQura, NSCalendarIdentifierGregorian,
        )) {
            assertEquals(2024, releaseYear(june2024, NSCalendar(calendarIdentifier = identifier!!)), identifier)
        }
    }

    @Test
    fun theYearTurnsAtThePhonesOwnMidnight() {
        // 31 December 2023, 20:00 UTC.
        val newYearsEve = NSDate.dateWithTimeIntervalSince1970(1_704_052_800.0)
        fun phoneAt(hours: Int) = NSCalendar(calendarIdentifier = NSCalendarIdentifierGregorian!!).apply {
            timeZone = NSTimeZone.timeZoneForSecondsFromGMT(hours * 3600L)
        }
        assertEquals(2023, releaseYear(newYearsEve, phoneAt(0)))
        assertEquals(2024, releaseYear(newYearsEve, phoneAt(9)))
    }

    @Test
    fun aMissingOrPlaceholderDateHasNoYear() {
        assertNull(releaseYear(null))
        // Year one of the calendar: what an unset date turns into.
        assertNull(releaseYear(NSDate.dateWithTimeIntervalSince1970(-62_135_596_800.0)))
    }
}
