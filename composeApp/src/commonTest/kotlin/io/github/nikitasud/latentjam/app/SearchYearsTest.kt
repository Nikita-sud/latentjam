/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull

class SearchYearsTest {

    private fun years(first: Int, last: Int = first, subject: String = "") = SearchYears(first, last, subject)

    private fun track(id: String, title: String, year: Int) = TrackDescriptor(
        id = TrackId(id),
        title = title,
        year = year,
    )

    @Test
    fun `a year reads the same in any of the ways people type it`() {
        assertEquals(years(1985), SearchYears.parse("1985"))
        assertEquals(years(1985), SearchYears.parse("songs from 1985"))
        assertEquals(years(1985), SearchYears.parse("песни 1985 года"))
        assertEquals(years(1985), SearchYears.parse("1985г."))
        assertEquals(years(1985), SearchYears.parse("'85"))
        assertEquals(years(2005), SearchYears.parse("’05"))
        assertEquals(years(1989, subject = "Taylor Swift"), SearchYears.parse("Taylor Swift 1989"))
    }

    @Test
    fun `a decade reads in English Russian and the other app languages`() {
        val eighties = years(1980, 1989)
        listOf(
            "80s", "80's", "1980s", "80’s hits", "music of the 80s", "песни 80-х", "80-е годы", "80х", "80-ые",
            "80er Jahre", "anni '80", "música de los años 80", "années 80", "lata 80.", "80'ler", "80-talet", "80年代",
            "80년대",
        ).forEach { assertEquals(eighties, SearchYears.parse(it), it) }
        assertEquals(years(2000, 2009), SearchYears.parse("00s"))
        assertEquals(years(2020, 2029), SearchYears.parse("20s"))
        assertEquals(years(1950, 1959), SearchYears.parse("50s"))
    }

    @Test
    fun `the rest of the query is what to look for in those years`() {
        assertEquals(years(1990, 1999, "rock"), SearchYears.parse("1990s rock"))
        assertEquals(years(1980, 1989, "кино"), SearchYears.parse("кино 80-х"))
        assertEquals(years(1980, 1989, "Modern Talking"), SearchYears.parse("Modern Talking 80s"))
        // Filler words go: they would only keep a title or artist from matching token by token.
        assertEquals(years(1980, 1989, "Weeknd"), SearchYears.parse("The Weeknd 80s"))
    }

    @Test
    fun `the words between a named artist and the year go too`() {
        for ((query, subject) in listOf(
            "songs by Queen from the 80s" to "songs by Queen",
            "songs by Queen of the 80s" to "songs by Queen",
            "songs by Queen in the 1980s" to "songs by Queen",
            "песни от Кино 80-х годов" to "песни от Кино",
            "песни от Кино из 80-х" to "песни от Кино",
            "80s songs by Queen" to "songs by Queen",
            "songs by Queen from the early 80s" to "songs by Queen",
            "songs by Queen in the late 80s" to "songs by Queen",
            "песни от Кино начала 80-х" to "песни от Кино",
            "песни от Кино в конце 80-х" to "песни от Кино",
            // "The" is a part of these names.
            "songs by The Cure 80s" to "songs by The Cure",
            "songs by The The 80s" to "songs by The The",
        )) assertEquals(years(1980, 1989, subject), SearchYears.parse(query), query)
        assertEquals(years(1985, subject = "songs by Queen"), SearchYears.parse("songs by Queen from 1985"))
        assertEquals(years(1985, subject = "songs by Queen"), SearchYears.parse("songs by Queen in the year 1985"))
        assertEquals(years(1985, subject = "песни от Кино"), SearchYears.parse("песни от Кино 1985 года"))
        assertEquals(years(1985, subject = "песни от Кино"), SearchYears.parse("песни от Кино за 1985 год"))
    }

    @Test
    fun `a part of a decade is not looked for`() {
        assertEquals(years(1990, 1999, "rock"), SearchYears.parse("rock from the early 90s"))
        assertEquals(years(1980, 1989, "Queen"), SearchYears.parse("Queen late 80s"))
        assertEquals(years(1980, 1989), SearchYears.parse("music from the early 80s"))
        assertEquals(years(1980, 1989), SearchYears.parse("песни начала 80-х"))
        assertEquals(years(1980, 1989), SearchYears.parse("песни в конце 80-х годов"))
        assertEquals(years(1985), SearchYears.parse("songs from late 1985"))
        assertEquals(years(1980, 1989, "songs by Queen"), SearchYears.parse("early 80s songs by Queen"))
        assertEquals(years(1980, 1989, "песни от Кино"), SearchYears.parse("песни от Кино из начала 80-х"))
        assertEquals(years(1980, 1989, "песни от Кино"), SearchYears.parse("песни от Кино начала 80-х"))
        // Elsewhere the word belongs to a name.
        assertEquals(years(2005, subject = "Late Night Alumni"), SearchYears.parse("Late Night Alumni 2005"))
        assertEquals(years(1985, subject = "Too Late"), SearchYears.parse("Too Late 1985"))
        assertEquals(years(1980, 1989, "songs by The The"), SearchYears.parse("songs by The The 80s"))
    }

    @Test
    fun `a decade is read in the forms people write it`() {
        val eighties = years(1980, 1989)
        listOf(
            "music of the '80s", "’80s", "mid-80s", "music from the early-80s", "конец 80-х", "песни 80-тих", "пісні 80-тих",
            "hity lat 80.", "lagu 80-an", "lagu tahun 80-an", "década de 1980", "músicas da década de 80", "80'li yıllar",
            "80年代音乐", "80年代的歌", "80년대노래",
            "hity lat 80-tych", "lata 80-te", "пісні початку 80-х", "кінець 80-х", "пісні середини 80-х років",
        ).forEach { assertEquals(eighties, SearchYears.parse(it), it) }
        assertEquals(years(1980, 1989, "rock"), SearchYears.parse("’80s rock"))
        assertEquals(years(1980, 1989, "rock"), SearchYears.parse("mid-80s rock"))
        assertEquals(years(1990, 1999, "рок"), SearchYears.parse("рок начало 90-х"))
        assertEquals(years(1985), SearchYears.parse("1985年"))
        assertEquals(years(1985), SearchYears.parse("1985年的歌曲"))
        assertEquals(years(1985), SearchYears.parse("1985년 노래"))
        assertEquals(years(1985), SearchYears.parse("1985년"))
        assertEquals(years(1985), SearchYears.parse("пісні 1985 року"))
        assertEquals(years(2005, subject = "До конца"), SearchYears.parse("До конца 2005"))
        assertEquals(years(1985, subject = "песни от Кино"), SearchYears.parse("песни от Кино с начала 1985 года"))
    }

    @Test
    fun `a part of a decade is left out in other languages`() {
        val eighties = years(1980, 1989)
        listOf(
            "пісні на початку 80-х", "наприкінці 80-х", "z początku lat 80-tych", "piosenki z końca lat 80.",
            "canciones de principios de los años 80", "música de finales de los 80s", "chansons du début des années 80",
            "à la fin des années 80", "musik anfang der 80er", "ende der 80er jahre", "canzoni inizio anni 80",
            "músicas do início dos anos 80", "muziek begin jaren 80", "piese de la începutul anii 80",
        ).forEach { assertEquals(eighties, SearchYears.parse(it), it) }
        assertEquals(years(1980, 1989, "rock"), SearchYears.parse("rock de finales de los años 80"))
        // Without a decade behind them the words are names.
        assertEquals(years(1985, subject = "Love Fine"), SearchYears.parse("Love Fine 1985"))
    }

    @Test
    fun `numbers that are names are not years`() {
        listOf("50 Cent", "Adele 21", "blink-182", "10cc", "20th Century Fox", "99 Luftballons", "1985s", "3000", "80")
            .forEach { assertNull(SearchYears.parse(it), it) }
    }

    @Test
    fun `lyrics answer the cleaned phrase rather than the year`() {
        assertEquals("silver", lyricSearchPhrase("silver 1985"))
        assertEquals("silver", lyricSearchPhrase("silver 80s"))
        assertEquals("кино", lyricSearchPhrase("кино 80-х"))
        assertEquals("Modern Talking", lyricSearchPhrase("Modern Talking 80s"))
        // A time-only query has no words to look for: the year branch enumerates the library.
        assertEquals("1985", lyricSearchPhrase("1985"))
        assertEquals("песни 80-х", lyricSearchPhrase("песни 80-х"))
        // Without a year the query itself is the phrase.
        assertEquals("silver moon", lyricSearchPhrase("silver moon"))
    }

    /**
     * The lyric tier is asked for the phrase of the level that is running: the year branch recurses
     * on the cleaned subject, so its hits are found by "silver" and then kept to those years by the
     * same filter every other candidate passes. Searching the texts for the whole "silver 1985"
     * phrase finds nothing at all.
     */
    @Test
    fun `a year query finds lyric hits by the subject and keeps them in that year`() {
        val eighties = track("eighties", "Eighties", 1985)
        val modern = track("modern", "Modern", 2015)
        val documents = mapOf(
            eighties.id to LyricSearchDocument.build("a distant silver moon")!!,
            modern.id to LyricSearchDocument.build("a distant silver moon")!!,
        )
        val lyrics = LyricHits { phrase -> searchLyrics(documents, phrase).keys }

        for (query in listOf("silver 1985", "silver 80s", "silver 80-х")) {
            assertEquals(
                listOf(eighties.id),
                hybridSearch(listOf(modern, eighties), query, emptyList(), lyrics = lyrics).map { it.id },
                query,
            )
        }
    }

    @Test
    fun `a lyric hit from another year does not answer a year query`() {
        val modern = track("modern", "Modern", 2015)
        val documents = mapOf(modern.id to LyricSearchDocument.build("a distant silver moon")!!)
        val lyrics = LyricHits { phrase -> searchLyrics(documents, phrase).keys }

        // Nothing is from 1985, so the year branch returns nothing and the search falls back to
        // reading the number as a name ("Taylor Swift 1989"): the phrase is then the whole
        // "silver 1985", which no text holds — a 2015 song must not answer just for saying "silver".
        assertEquals(
            emptyList(),
            hybridSearch(listOf(modern), "silver 1985", emptyList(), lyrics = lyrics).map { it.id },
        )
    }
}
