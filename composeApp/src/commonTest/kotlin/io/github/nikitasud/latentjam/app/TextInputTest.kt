/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue

internal class TextInputTest {
    private fun String.hasLoneSurrogate(): Boolean = indices.any { i ->
        (this[i].isHighSurrogate() && (i + 1 >= length || !this[i + 1].isLowSurrogate())) ||
            (this[i].isLowSurrogate() && (i == 0 || !this[i - 1].isHighSurrogate()))
    }

    @Test
    fun aNumberTypedInAnotherScriptIsTheNumber() {
        // A number pad set to Arabic or Hindi, and full-width digits pasted: the field stayed empty.
        assertEquals("12", numberInput("\u0661\u0662"))
        assertEquals("3", numberInput("\u0969"))
        assertEquals("12", numberInput("\uFF11\uFF12"))
        assertEquals("123", numberInput("12345"))
        assertEquals("7", numberInput("a7b"))
        assertEquals("2001", yearInput("\uFF12\uFF10\uFF10\uFF11"))
        assertEquals("2001-05-03", yearInput("2001-05-03T10:00"))
        assertEquals("", numberInput("twelve"))
    }

    @Test
    fun aFieldOfOneLineHoldsOneLine() {
        assertEquals("Road trip", "Road\ntrip".onOneLine())
        // Character for character: the text stays as long as it was, and the cursor where it was.
        assertEquals("Road  trip", "Road\r\ntrip".onOneLine())
        assertEquals("A B C", "A\tB\u2028C".onOneLine())
        val plain = "Nothing to change"
        assertTrue(plain.onOneLine() === plain)
    }

    @Test
    fun aBookPastedAsANameIsCutAndANameIsNotTouched() {
        // Both name dialogs keep their text in the saved state, which a pasted book overflowed.
        val name = "Road trip"
        assertTrue(name.withinNameLimit() === name)
        val longest = "a".repeat(MAX_NAME_INPUT)
        assertTrue(longest.withinNameLimit() === longest)
        assertEquals(longest, "a".repeat(300_000).withinNameLimit())
        // An emoji across the limit goes whole; one that ends on it stays whole.
        val across = ("a".repeat(MAX_NAME_INPUT - 1) + "\uD83C\uDFB5".repeat(9)).withinNameLimit()
        assertEquals("a".repeat(MAX_NAME_INPUT - 1), across)
        val within = ("a".repeat(MAX_NAME_INPUT - 2) + "\uD83C\uDFB5".repeat(9)).withinNameLimit()
        assertEquals(MAX_NAME_INPUT, within.length)
        assertFalse(within.hasLoneSurrogate())
    }

    @Test
    fun aNameOfNothingVisibleIsNoName() {
        assertFalse(hasVisibleText(""))
        assertFalse(hasVisibleText("  \n"))
        assertFalse(hasVisibleText("\u200B\u200B"))
        assertFalse(hasVisibleText(" \uFEFF\u200D "))
        assertFalse(hasVisibleText("\u200E\u200F"))
        assertFalse(hasVisibleText("\u3164"))
        assertFalse(hasVisibleText("\u2800\u2066\u2069"))
        assertTrue(hasVisibleText("\u200Ba"))
        assertTrue(hasVisibleText("!!!"))
    }

    @Test
    fun aLongPlaylistNameStillEndsInItsExtension() {
        // Cut to 120 with the extension already on it, a name of 117 to 119 characters ended ".m3", ".m" or ".".
        for (length in listOf(1, 99, 100, 117, 118, 119, 120, 400)) {
            val name = normalizedBackupFileName("a".repeat(length) + ".m3u8")
            assertTrue(name.endsWith(".m3u8"), "length $length: $name")
            assertTrue(name.length <= 110, "length $length")
        }
        // Never half a character, and never more bytes than a file name may have.
        val emoji = normalizedBackupFileName("a".repeat(99) + "\uD83D\uDE00" + ".m3u8")
        assertFalse(emoji.hasLoneSurrogate(), emoji)
        val hindi = normalizedBackupFileName("\u0915".repeat(120) + ".m3u8")
        assertTrue(hindi.encodeToByteArray().size <= 200, "bytes: ${hindi.encodeToByteArray().size}")
        assertTrue(hindi.endsWith(".m3u8"))
        // What the backup flow passes, and a name that has a dot but no extension.
        assertEquals("latentjam-backup-17.ljbackup", normalizedBackupFileName("latentjam-backup-17"))
        assertEquals("Dr. Dre mix.ljbackup", normalizedBackupFileName("Dr. Dre mix"))
        assertEquals("latentjam-backup.ljbackup", normalizedBackupFileName("  "))
        assertEquals("a-b-c.m3u8", normalizedBackupFileName("a/b\\c.m3u8"))
        assertEquals("Road trip.m3u8", normalizedBackupFileName("Road\ntrip.m3u8"))
    }

    @Test
    fun anExcerptIsCutBetweenCharacters() {
        val emoji = "\uD83D\uDE00 " + "a".repeat(33) + " needle"
        // An offset in the middle of the pair moves past it.
        assertFalse(excerptBetweenCharacters(emoji, 1, emoji.length).hasLoneSurrogate())
        assertFalse(excerptBetweenCharacters(emoji, 0, 1).hasLoneSurrogate())
        // "\u0915\u093F": a consonant and its vowel sign. A cut does not begin with the sign, nor leave it behind.
        val hindi = "\u0915\u093F\u0924\u093E\u092C"
        assertEquals("\u0924\u093E\u092C", excerptBetweenCharacters(hindi, 1, hindi.length))
        assertEquals("\u0915\u093F", excerptBetweenCharacters(hindi, 0, 1))
        assertEquals("abc", excerptBetweenCharacters("abc", -5, 99))
    }
}
