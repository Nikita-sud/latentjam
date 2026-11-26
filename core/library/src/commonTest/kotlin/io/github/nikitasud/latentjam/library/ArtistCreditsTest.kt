/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.library

import kotlin.test.Test
import kotlin.test.assertEquals

internal class ArtistCreditsTest {

    /** Stands in for the MusicBrainz artist list: the names it knows, compared case-insensitively. */
    private fun knowing(vararg names: String): (String) -> Boolean {
        val known = names.map { it.lowercase() }.toSet()
        return { it.lowercase() in known }
    }

    private val nobody = knowing()

    @Test
    fun aCommaListNamesEveryArtist() {
        assertEquals(listOf("Gorillaz", "Elton John"), ArtistCredits.split("Gorillaz, Elton John", nobody))
    }

    @Test
    fun featuringAndJoinersNameEveryArtist() {
        assertEquals(
            listOf("Dr. Dre", "Snoop Dogg", "Nate Dogg"),
            ArtistCredits.split("Dr. Dre feat. Snoop Dogg & Nate Dogg", nobody),
        )
        assertEquals(listOf("Marshmello", "Anne-Marie"), ArtistCredits.split("Marshmello x Anne-Marie", nobody))
        assertEquals(listOf("Don Omar", "Tego Calderon"), ArtistCredits.split("Don Omar ft. Tego Calderon", nobody))
        assertEquals(listOf("Кипелов", "Маврин"), ArtistCredits.split("Кипелов и Маврин", nobody))
    }

    @Test
    fun aBandTheListKnowsStaysWhole() {
        val list = knowing("Earth, Wind & Fire", "Король и Шут")
        assertEquals(listOf("Earth, Wind & Fire"), ArtistCredits.split("Earth, Wind & Fire", list))
        assertEquals(listOf("Король и Шут"), ArtistCredits.split("Король и Шут", list))
    }

    @Test
    fun aKnownNameInsideALongerCreditStaysWhole() {
        val list = knowing("Macklemore & Ryan Lewis", "Grover Washington, Jr.")
        assertEquals(
            listOf("Macklemore & Ryan Lewis", "Wanz"),
            ArtistCredits.split("Macklemore & Ryan Lewis feat. Wanz", list),
        )
        assertEquals(
            listOf("Grover Washington, Jr.", "Bill Withers"),
            ArtistCredits.split("Grover Washington, Jr., Bill Withers", list),
        )
    }

    @Test
    fun anAmpersandStillFindsABandTheListSpellsWithAnd() {
        assertEquals(listOf("Simon & Garfunkel"), ArtistCredits.split("Simon & Garfunkel", knowing("Simon and Garfunkel")))
        assertEquals(listOf("Simon and Garfunkel"), ArtistCredits.split("Simon and Garfunkel", knowing("Simon & Garfunkel")))
    }

    @Test
    fun aBackingBandStaysWithItsLeader() {
        assertEquals(
            listOf("Freud and the Suicidal Vampires"),
            ArtistCredits.split("Freud and the Suicidal Vampires", nobody),
        )
        assertEquals(listOf("Van Alexander & His Orchestra"), ArtistCredits.split("Van Alexander & His Orchestra", nobody))
        assertEquals(listOf("Чиж & Co"), ArtistCredits.split("Чиж & Co", nobody))
        // A rapper called I-20 is not the Italian article "i".
        assertEquals(
            listOf("Ludacris", "Mystikal", "I-20"),
            ArtistCredits.split("Ludacris feat. Mystikal and I-20", nobody),
        )
    }

    @Test
    fun separatorsInsideBracketsBelongToTheNote() {
        assertEquals(
            listOf("Andrew Underberg", "Sam Haft (performed by Darren Criss, Shoba Narayan)"),
            ArtistCredits.split("Andrew Underberg & Sam Haft (performed by Darren Criss, Shoba Narayan)", nobody),
        )
    }

    @Test
    fun symbolsInsideANameNeverSplitIt() {
        assertEquals(listOf("AC/DC"), ArtistCredits.split("AC/DC", nobody))
        assertEquals(listOf("Malcolm X"), ArtistCredits.split("Malcolm X", nobody))
        assertEquals(
            listOf("C+C Music Factory", "Freedom Williams"),
            ArtistCredits.split("C+C Music Factory featuring Freedom Williams", nobody),
        )
    }

    @Test
    fun aCreditNamingOneArtistIsReturnedAsWritten() {
        assertEquals(listOf("Gorillaz"), ArtistCredits.split("Gorillaz", nobody))
    }

    @Test
    fun aNameThatEndsInASeparatorWordKeepsItAndTheNextSeparatorSplits() {
        // "X" and "Feat" are words of these names. Read as separators they cut the name, and swallowed the space
        // the real separator after them needs: the Artists tab listed "Lil Nas" and "& Jack Harlow".
        val known = { _: String -> false }
        assertEquals(listOf("Lil Nas X", "Jack Harlow"), ArtistCredits.split("Lil Nas X & Jack Harlow", known))
        assertEquals(listOf("Lil Nas X", "Billy Ray Cyrus"), ArtistCredits.split("Lil Nas X feat. Billy Ray Cyrus", known))
        assertEquals(
            listOf("Jack Harlow", "Lil Nas X", "Billy Ray Cyrus"),
            ArtistCredits.split("Jack Harlow feat. Lil Nas X & Billy Ray Cyrus", known),
        )
        assertEquals(listOf("Little Feat", "Bonnie Raitt"), ArtistCredits.split("Little Feat & Bonnie Raitt", known))
        assertEquals(listOf("Lil Nas X", "Jack Harlow"), ArtistCredits.split("Lil Nas X, Jack Harlow", known))
        // Between two names the same words still separate.
        assertEquals(listOf("Skrillex", "Diplo"), ArtistCredits.split("Skrillex x Diplo", known))
        assertEquals(listOf("Jay", "Kanye"), ArtistCredits.split("Jay feat. Kanye", known))
        assertEquals(listOf("Billy Ray Cyrus", "Lil Nas X"), ArtistCredits.split("Billy Ray Cyrus & Lil Nas X", known))
    }

    @Test
    fun aNameThatStartsWithASeparatorWordKeepsItAndTheSeparatorBeforeItSplits() {
        // Two separator words in a row: one of them is a word of a name, and it is the one that reads like one.
        // "feat." and "with" are never the end of a name; a capital "X" nearly always is part of one.
        val known = { _: String -> false }
        assertEquals(listOf("Eminem", "X Ambassadors"), ArtistCredits.split("Eminem feat. X Ambassadors", known))
        assertEquals(listOf("Diplo", "X Ambassadors"), ArtistCredits.split("Diplo x X Ambassadors", known))
        assertEquals(listOf("hide", "X Japan"), ArtistCredits.split("hide with X Japan", known))
        assertEquals(listOf("A", "And One"), ArtistCredits.split("A feat. And One", known))
        assertEquals(listOf("A", "X", "B"), ArtistCredits.split("A feat. X & B", known))
        assertEquals(listOf("Kygo", "X Ambassadors"), ArtistCredits.split("Kygo & X Ambassadors", known))
        assertEquals(listOf("EMINEM", "X AMBASSADORS"), ArtistCredits.split("EMINEM FEAT. X AMBASSADORS", known))
        // And the name that ends in one, before another separator word.
        assertEquals(listOf("Lil Nas X", "Diplo"), ArtistCredits.split("Lil Nas X x Diplo", known))
        assertEquals(listOf("Lil Nas X", "Jack Harlow"), ArtistCredits.split("Lil Nas X and Jack Harlow", known))
        assertEquals(listOf("Little Feat", "Bonnie Raitt"), ArtistCredits.split("Little Feat with Bonnie Raitt", known))
        assertEquals(listOf("LIL NAS X", "BILLY RAY CYRUS"), ArtistCredits.split("LIL NAS X FEAT. BILLY RAY CYRUS", known))
    }
}
