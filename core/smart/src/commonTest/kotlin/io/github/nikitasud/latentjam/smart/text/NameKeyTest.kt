/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart.text

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNotEquals
import kotlin.test.assertNull
import kotlin.test.assertTrue

internal class NameKeyTest {
    @Test
    fun oneNameInEitherUnicodeFormHasOneKey() {
        for (name in listOf("Beyoncé", "ЙОРШ", "Ёлка", "ガールズ", "방탄소년단", "Nguyễn", "Μουσική")) {
            val composed = normalizeUnicode(name, UnicodeForm.NFC)
            val decomposed = normalizeUnicode(name, UnicodeForm.NFD)
            assertNotEquals(composed, decomposed, name)
            assertEquals(nameKey(composed), nameKey(decomposed), name)
            assertTrue(isSameName(composed, decomposed.uppercase()), name)
        }
        // A capital with no composed character of its own, whose small letter has one.
        assertEquals(nameKey("\u01F0u"), nameKey("J\u030CU"))
    }

    @Test
    fun caseSpacingAndInvisibleFormattingAreSetAside() {
        for (name in listOf("Daft Punk", " daft punk", "DAFT  PUNK ", "Daft\u00A0Punk", "\uFEFFDaft Punk\u200B", "Daft\tPunk")) {
            assertEquals("daft punk", nameKey(name))
        }
        assertNotEquals(nameKey("Daft Punk"), nameKey("DaftPunk"))
        assertNotEquals(nameKey("Beyonce"), nameKey("Beyoncé"))
        for (nothing in listOf(null, "", " ", "\u200B", "\u00A0")) assertNull(nameKey(nothing))
    }

    @Test
    fun aKeyReadAgainIsItself() {
        for (name in listOf("J\u030Cu", "İstanbul", "I\u0307stanbul", "ΟΔΟΣ", "Straße", "\u212Bngström", "a\u2000b", "Beyonce\u0301 ")) {
            assertEquals(nameKey(name), nameKey(nameKey(name)), name)
        }
    }

    @Test
    fun namesTheOldCaseFoldJoinedStayJoined() {
        assertTrue(isSameName("IŞIK", "ışık"))
        assertFalse(isSameName("Queen", "Queens"))
    }

    /** The pass that allocates nothing may only let through what the full rule would leave as it is. */
    @Test
    fun theCharactersTakenForComposedAre() {
        for (code in 0..0xFFFF) {
            val c = code.toChar()
            if (c.isSurrogate() || !isComposedLetter(c)) continue
            assertFalse(c.isWhitespace(), code.toString(16))
            for (before in listOf("", "a", "e", "и", "か", "\u1100")) {
                assertEquals(before + c, normalizeUnicode(before + c, UnicodeForm.NFC), code.toString(16))
            }
            val lower = c.toString().lowercase()
            assertEquals(lower, normalizeUnicode(lower, UnicodeForm.NFC), code.toString(16))
        }
    }
}
