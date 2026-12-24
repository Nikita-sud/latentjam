/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart.text

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNotEquals
import kotlin.test.assertTrue

/** Guards the lexical fold: a folded ASCII query must reach the folded candidate name. */
internal class SearchFoldTest {
    private fun matches(query: String, candidate: String): Boolean {
        val fq = SearchFold.fold(query)
        return fq.isNotEmpty() && SearchFold.fold(candidate).contains(fq)
    }

    @Test
    fun latinDiacritics_fold() {
        // Romanian: NFD strips the accents so an ASCII query matches.
        assertEquals("guta", SearchFold.fold("Guță"))
        assertTrue(matches("guta", "Guță"))
        assertTrue(matches("zdob si zdub", "Zdob și Zdub"))
    }

    @Test
    fun cyrillic_transliterates() {
        assertEquals("kino", SearchFold.fold("Кино"))
        assertEquals("gurtskaya", SearchFold.fold("Гурцкая"))
        assertTrue(matches("kino", "Кино"))
        assertTrue(matches("gurtskaya", "Диана Гурцкая"))
        // Digraph ц→ts; NFD decomposes й to и + combining breve, so the breve is stripped and й
        // folds to i (matching the experiment's `tsoi` finding), not y.
        assertEquals("tsoi", SearchFold.fold("Цой"))
    }

    @Test
    fun plainEnglish_noRegression() {
        assertEquals("hello world", SearchFold.fold("Hello, World!"))
        assertTrue(matches("eminem", "Eminem"))
        assertTrue(matches("michael", "Michael Jackson"))
        // Substring, not fuzzy: a typo still must not match.
        assertFalse(matches("eminm", "Eminem"))
    }

    @Test
    fun japanese_passesThroughUnromanized() {
        // Kana/kanji have no romanization here, so the name is unchanged and a romaji query misses.
        assertEquals("初音ミク", SearchFold.fold("初音ミク"))
        assertFalse(matches("hatsune", "初音ミク"))
    }

    @Test
    fun marksThatAreLettersOfTheirScriptAreKept() {
        // A kana voicing mark and an Indic vowel sign are not accents: without them it is another word.
        assertNotEquals(SearchFold.fold("カラス"), SearchFold.fold("ガラス"))
        assertNotEquals(SearchFold.fold("はな"), SearchFold.fold("ばな"))
        assertNotEquals(SearchFold.fold("कुल"), SearchFold.fold("कल"))
        // The composed and the decomposed spelling of one word still fold alike.
        assertEquals(SearchFold.fold("ガラス"), SearchFold.fold("カ\u3099ラス"))
        // Accents on Latin, Cyrillic, Arabic and Hebrew letters go as before.
        assertEquals("cafe", SearchFold.fold("Café"))
        assertEquals(SearchFold.fold("محمد"), SearchFold.fold("مُحَمَّد"))
        assertEquals(SearchFold.fold("שלום"), SearchFold.fold("שָׁלוֹם"))
    }

    @Test
    fun lettersWithNoDecompositionFoldToTheirPlainForm() {
        // Turkish dotless ı has no accent to strip: "Işık" read "isık" and its own lower case "ısık", so the word
        // typed in lower case did not find the title. The same goes for ø, ł, đ, æ, œ and ß.
        assertEquals(SearchFold.fold("Işık"), SearchFold.fold("ışık"))
        assertEquals("isik", SearchFold.fold("IŞIK"))
        assertEquals("mo", SearchFold.fold("MØ"))
        assertEquals("lodz", SearchFold.fold("Łódź"))
        assertEquals("strasse", SearchFold.fold("Straße"))
        assertEquals("aerosmith", SearchFold.fold("Ærosmith"))
        assertEquals("oeuvre", SearchFold.fold("Œuvre"))
        assertTrue(matches("bjork", "Björk"))
        assertTrue(matches("sigur ros", "Sigur Rós"))
    }

    @Test
    fun idempotentOnFoldedInput() {
        val once = SearchFold.fold("Гурцкая")
        assertEquals(once, SearchFold.fold(once))
    }

    @Test
    fun aGreekWordTypedInCapitalsUpToASigmaIsFound() {
        assertTrue(matches("ΜΟΥΣ", "Μουσική"))
        assertTrue(matches("μους", "Μουσική"))
        assertTrue(matches("ΟΔΟΣ", "Οδός Ονείρων"))
        assertEquals(SearchFold.fold("ΟΔΟΣ"), SearchFold.fold("οδοσ"))
    }
}
