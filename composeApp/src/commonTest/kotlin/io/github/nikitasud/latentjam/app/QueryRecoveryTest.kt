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

class QueryRecoveryTest {
    private fun song(id: String, title: String, artist: String? = null, genre: String? = null, year: Int? = null) =
        TrackDescriptor(id = TrackId(id), title = title, artist = artist, genre = genre, year = year)

    private fun search(query: String, vararg songs: TrackDescriptor) =
        hybridSearch(songs.toList(), query, emptyList()).map { it.id.value }

    @Test
    fun layoutWorksInBothDirectionsIncludingPunctuation() {
        val kino = song("k", "Группа крови", "Кино")
        val frozen = song("f", "Frozen", "Madonna")
        assertEquals(listOf("k"), search("Uheggf Rhjdb", frozen, kino))
        assertEquals(listOf("k"), search("rbyj", frozen, kino))
        assertEquals(listOf("f"), search("Акщяут", frozen, kino))
        assertEquals(listOf("k"), search("kino", frozen, kino))
        assertEquals(listOf("b"), search(",th`pf", song("b", "Берёза")))
    }

    @Test
    fun literalReadingAndPrefixBlockAnAlternateLayoutOrCommand() {
        val artist = song("k", "Пачка сигарет", "Кино")
        val real = song("r", "Rbyj")
        val prefix = song("p", "Rbyj Junior")
        assertEquals(listOf("r"), search("rbyj", artist, real))
        assertEquals(listOf("p"), search("rbyj", artist, prefix))
        assertEquals(listOf("s"), search("Песни Кино", artist, song("s", "Песни Кино")))
    }

    @Test
    fun onlyEligibleLiteralMatchesBlockRecoveryEvenWhenTheirTitleRankHidesTheArtist() {
        val kino = song("k", "Группа крови", "Кино", year = 1985)
        val recent = song("r", "Rbyj", year = 2011)
        val hidden = song("a", "Arbyj", "Rbyj")
        assertEquals(listOf("k"), search("rbyj 1985", recent, kino))
        assertEquals(listOf("a"), search("rbyj", kino, hidden))
    }

    @Test
    fun artistPhrasesHaveTheSameMeaningInSingularAndPlural() {
        val back = song("b", "Back in Black", "AC/DC", year = 1980)
        val hells = song("h", "Hells Bells", "AC/DC", year = 1980)
        val title = song("t", "AC/DC", "Someone Else", year = 1980)
        val literal = song("l", "Song by AC/DC", "Elsewhere")
        for (phrase in listOf("song by", "songs by", "track by", "tracks by", "песня от", "песни от", "трек от", "треки от")) {
            assertEquals(listOf("b", "h"), search("$phrase ac/dc", title, back, hells), phrase)
        }
        assertEquals(listOf("l"), search("song by ac/dc", back, literal))
        assertEquals(listOf("b"), search("song by ac/dc 1980", title, back, literal))
        assertEquals(listOf("b"), search("songs by ac/dc 1980", title, back, literal))
        assertEquals(listOf("b"), search("песни от ac/dc 1980", title, back, literal))
        assertEquals(listOf("t"), search("ac/dc", title))
    }

    @Test
    fun commandsRequireAWholeFieldAndRespectArtistScope() {
        val queen = song("q", "Breakthru", "Queen", "Rock")
        val other = song("t", "Queen", "Someone", "House")
        val kino = song("k", "Кукушка", "Кино", "Rock")
        assertEquals(listOf("q"), search("Songs by Queen", queen, other))
        assertEquals(listOf("q"), search("tracks by Queen", queen, other))
        assertEquals(listOf("k"), search("Песни Кино", queen, kino))
        assertEquals(listOf("k"), search("музыка от kino", queen, kino))
        assertEquals(listOf("q", "k"), search("play some rock music", queen, kino, other))
        assertEquals(listOf("k"), search("включи Кукушка", queen, kino))
        assertEquals(emptyList(), search("songs by Que", queen, other))
        assertEquals(emptyList(), search("songs by Queen", other))
    }

    @Test
    fun verbatimCommandTargetsBeatPunctuationVariantsAndOtherFields() {
        val spaced = song("space", "One", "Test", "Hip Hop")
        val dash = song("dash", "Two", "Te-st", "Hip-Hop")
        val title = song("title", "Hip Hop", genre = "Pop")
        assertEquals(listOf("space"), search("play some hip hop music", title, dash, spaced))
        assertEquals(listOf("space"), search("songs by test", dash, spaced))
        assertEquals(listOf("dash"), search("songs by te-st", spaced, dash))
    }

    @Test
    fun missingExtraOrSwappedLettersAreCheckedBeforeTransliteration() {
        val frozen = song("f", "Frozen")
        for (query in listOf("rozen", "xfrozen", "rfozen", "grozen")) {
            assertEquals(listOf("f"), search(query, frozen), query)
        }
        // The first letter expands to multiple Latin characters after transliteration.
        assertEquals(listOf("b"), search("Будеса", song("b", "Чудеса")))
        assertEquals(listOf("z"), search("Уравли", song("z", "Журавли")))
    }

    @Test
    fun twoIndependentSlipsRequireNearbyKeysAndALongerName() {
        assertEquals(listOf("a"), search("Qbsplute", song("a", "Absolute")))
        assertEquals(emptyList(), search("Xbsylute", song("a", "Absolute")))
        assertEquals(emptyList(), search("Qbtpe", song("a", "Astoe")))
    }

    @Test
    fun twoSpellingsAtEqualDistanceStayAmbiguousEvenAcrossFields() {
        val frozen = song("f", "Frozen")
        val other = song("b", "Somewhere", "Brozen")
        assertEquals(emptyList(), search("grozen", frozen, other))
        assertEquals(emptyList(), search("grozen", other, frozen))
        val same = song("c", "Elsewhere", "FROZEN")
        assertEquals(listOf("f", "c"), search("grozen", frozen, same))
    }

    @Test
    fun titleWinsBeforeTheCorrectionLimitEvenWithAMatchingDiscography() {
        val album = List(5) { song("artist$it", "Elsewhere $it", "Frozen") }
        val title = song("title", "Frozen", "Another artist")
        assertEquals("title", search("xfrozen", *(album + title).toTypedArray()).first())
    }

    @Test
    fun lyricAndAliasLeadAndYearFiltersBeforeSuggestions() {
        val frozen = song("old", "Frozen", year = 1985)
        val recent = song("new", "Frozen", year = 2011)
        val alias = song("alias", "Different", artist = "Mapped")
        val lyric = song("lyric", "Elsewhere")
        assertEquals(listOf("old"), search("grozen 1985", recent, frozen))
        val result = hybridSearch(
            listOf(frozen, alias, lyric), "grozen", emptyList(),
            aliasMatches = { _, artist -> artist == "Mapped" },
            lyricMatches = setOf(lyric.id),
        )
        assertEquals(listOf(alias.id, lyric.id, frozen.id), result.map { it.id })
    }

    @Test
    fun shortNumericMixedScriptAndUnicodeQueriesKeepTheirLiteralMeaning() {
        for (q in listOf("А", "MØ", "Sia", "1994", "Frozеn", "東京東京", "किरण", "ガラスの", "a".repeat(121))) {
            assertNull(QueryRecovery.parse(q), q)
        }
        assertEquals(emptyList(), search("Bia", song("s", "Sia")))
        assertEquals(emptyList(), search("roza", song("s", "Soza")))
    }
}
