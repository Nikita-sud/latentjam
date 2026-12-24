/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.library

import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals

internal class SongSortingTest {

    private fun track(
        id: String,
        title: String? = null,
        artist: String? = null,
        addedAtMs: Long? = null,
    ) = TrackDescriptor(
        id = TrackId(id),
        title = title,
        artist = artist,
        addedAtMs = addedAtMs,
    )

    @Test
    fun titleSortIgnoresLeadingPunctuation() {
        val sorted = SongSorting.sort(
            listOf(
                track("1", title = "Zebra"),
                track("2", title = "(I Just) Died in Your Arms"),
                track("3", title = "Africa"),
            ),
            SongSort.TITLE,
        )
        assertContentEquals(
            listOf("Africa", "(I Just) Died in Your Arms", "Zebra"),
            sorted.map { it.title },
        )
    }

    @Test
    fun titleSortShelvesLeadingArticlesUnderTheNextWord() {
        val sorted = SongSorting.sort(
            listOf(
                track("1", title = "The Battle of Los Angeles"),
                track("2", title = "Angel"),
                track("3", title = "A Day in the Life"),
                track("4", title = "Cocoon"),
                track("5", title = "An Ending"),
            ),
            SongSort.TITLE,
        )
        assertContentEquals(
            listOf("Angel", "The Battle of Los Angeles", "Cocoon", "A Day in the Life", "An Ending"),
            sorted.map { it.title },
        )
    }

    @Test
    fun articleIsStrippedOnlyAsAWholeWordBeforeMoreName() {
        assertEquals("T", SongSorting.bucket("The The"))
        assertEquals("A", SongSorting.bucket("A-ha"))
        assertEquals("A", SongSorting.bucket("A"))
        assertEquals("T", SongSorting.bucket("Theatre of Tragedy"))
        assertEquals("A", SongSorting.bucket("Another Brick"))
        assertEquals("B", SongSorting.bucket("the beatles"))
        assertEquals("P", SongSorting.bucket("A Perfect Circle"))
        assertEquals("#", SongSorting.bucket("The 1975"))
        assertEquals("the", SongSorting.sortKey("The"))
    }

    @Test
    fun aNameThatBeginsWithTheMicroSignIsFiledUnderM() {
        // "µ-Ziq" is said "mu-ziq" and written with U+00B5. It was listed after the Z's, under a header that looks
        // like M and is the Greek capital mu.
        assertEquals("M", SongSorting.bucket("\u00B5-Ziq"))
        val keys = listOf("Nirvana", "\u00B5-Ziq", "Lorde", "ZZ Top").sortedBy { SongSorting.sortKey(it) }
        assertEquals(listOf("Lorde", "\u00B5-Ziq", "Nirvana", "ZZ Top"), keys)
    }

    @Test
    fun artistSortShelvesTheBandUnderItsName() {
        val sorted = SongSorting.sort(
            listOf(
                track("1", title = "Help", artist = "The Beatles"),
                track("2", title = "Dancing Queen", artist = "ABBA"),
                track("3", title = "Heroes", artist = "David Bowie"),
            ),
            SongSort.ARTIST,
        )
        assertContentEquals(listOf("2", "1", "3"), sorted.map { it.id.value })
        assertEquals(
            listOf("A", "B", "D"),
            SongSorting.sections(sorted, SongSort.ARTIST).map { it.bucket },
        )
    }

    @Test
    fun artistSortIsCaseInsensitiveThenByTitle() {
        val sorted = SongSorting.sort(
            listOf(
                track("1", title = "Beta side", artist = "queen"),
                track("2", title = "Alpha side", artist = "Queen"),
                track("3", title = "Only", artist = "ABBA"),
            ),
            SongSort.ARTIST,
        )
        assertContentEquals(listOf("3", "2", "1"), sorted.map { it.id.value })
    }

    @Test
    fun recentSortIsNewestFirstWithUnknownsLast() {
        val sorted = SongSorting.sort(
            listOf(
                track("old", addedAtMs = 1_000),
                track("unknown"),
                track("new", addedAtMs = 9_000),
            ),
            SongSort.RECENT,
        )
        assertContentEquals(listOf("new", "old", "unknown"), sorted.map { it.id.value })
    }

    @Test
    fun titleSortCanRunDescendingWithoutPromotingMissingTitles() {
        val sorted = SongSorting.sort(
            listOf(
                track("alpha", title = "Alpha"),
                track("unknown"),
                track("zebra", title = "Zebra"),
                track("middle", title = "Middle"),
            ),
            SongSort.TITLE,
            SongSortDirection.DESCENDING,
        )

        assertContentEquals(
            listOf("zebra", "middle", "alpha", "unknown"),
            sorted.map { it.id.value },
        )
    }

    @Test
    fun artistSortCanRunDescendingWithDescendingTitleTieBreaks() {
        val sorted = SongSorting.sort(
            listOf(
                track("queen-a", title = "Alpha side", artist = "Queen"),
                track("unknown", title = "Tagged title"),
                track("abba", title = "Only", artist = "ABBA"),
                track("queen-b", title = "Beta side", artist = "queen"),
            ),
            SongSort.ARTIST,
            SongSortDirection.DESCENDING,
        )

        assertContentEquals(
            listOf("queen-b", "queen-a", "abba", "unknown"),
            sorted.map { it.id.value },
        )
    }

    @Test
    fun recentSortCanRunOldestFirstWithoutPromotingUnknownDates() {
        val sorted = SongSorting.sort(
            listOf(
                track("new", addedAtMs = 9_000),
                track("unknown"),
                track("old", addedAtMs = 1_000),
            ),
            SongSort.RECENT,
            SongSortDirection.ASCENDING,
        )

        assertContentEquals(listOf("old", "new", "unknown"), sorted.map { it.id.value })
    }

    @Test
    fun eachSortHasAListenerFriendlyDefaultDirection() {
        assertEquals(SongSortDirection.ASCENDING, SongSort.TITLE.defaultDirection)
        assertEquals(SongSortDirection.ASCENDING, SongSort.ARTIST.defaultDirection)
        assertEquals(SongSortDirection.DESCENDING, SongSort.RECENT.defaultDirection)
        assertEquals(SongSortDirection.DESCENDING, SongSortDirection.ASCENDING.toggled())
        assertEquals(SongSortDirection.ASCENDING, SongSortDirection.DESCENDING.toggled())
    }

    @Test
    fun sectionsBucketByInitialIncludingNonLatin() {
        val sections = SongSorting.sections(
            listOf(
                track("1", title = "Africa"),
                track("2", title = "Кафель"),
                track("3", title = "90"),
                track("4", title = "Anthem"),
            ),
            SongSort.TITLE,
        )
        assertEquals(listOf("#", "A", "К"), sections.map { it.bucket })
        assertEquals(2, sections.first { it.bucket == "A" }.tracks.size)
    }

    @Test
    fun unknownTitlesStayAtTheEndInTheirOwnBucket() {
        val sections = SongSorting.sections(
            listOf(
                track("unknown"),
                track("number", title = "7 rings"),
                track("alpha", title = "Alpha"),
                track("punctuation", title = "!!!"),
            ),
            SongSort.TITLE,
        )

        assertEquals(listOf("#", "A", "?"), sections.map { it.bucket })
        assertEquals(
            listOf("number", "alpha", "unknown", "punctuation"),
            sections.flatMap { section -> section.tracks.map { it.id.value } },
        )
    }

    @Test
    fun artistSectionsBucketByArtistInitial() {
        val sections = SongSorting.sections(
            listOf(track("1", title = "Zebra", artist = "ABBA")),
            SongSort.ARTIST,
        )
        assertEquals(listOf("A"), sections.map { it.bucket })
    }

    @Test
    fun descendingSectionsAndAlphabetRailBucketsShareTheSameOrder() {
        val sections = SongSorting.sections(
            listOf(
                track("a", title = "Alpha"),
                track("z", title = "Zebra"),
                track("m", title = "Middle"),
            ),
            SongSort.TITLE,
            SongSortDirection.DESCENDING,
        )

        assertEquals(listOf("Z", "M", "A"), sections.map { it.bucket })
    }

    @Test
    fun recentSectionsAreASingleUnlabeledRun() {
        val sections = SongSorting.sections(
            listOf(track("1", addedAtMs = 5), track("2", addedAtMs = 9)),
            SongSort.RECENT,
        )
        assertEquals(1, sections.size)
        assertEquals("", sections.single().bucket)
        assertEquals(2, sections.single().tracks.size)
        assertEquals(emptyList(), SongSorting.sections(emptyList(), SongSort.RECENT))
    }

    @Test
    fun lettersWithMarksFileWithTheirPlainLettersAndNotAfterZ() {
        // Sorted by code unit, "Élan" and "Ștefan" came after "Zebra", and "Ёлка" after "Яблоко", each under a
        // letter of its own at the bottom of the rail.
        val titles = listOf(
            "Zebra", "Élan", "Яблоко", "Eagle", "Ștefan", "Emerald", "Ёлка", "Sun", "Енот", "Österreich", "Ель",
            "Æon", "Ørsted", "Łódź", "İstanbul", "Isla",
        )
        val tracks = titles.mapIndexed { index, title -> track(index.toString(), title = title) }
        assertContentEquals(
            listOf(
                "Æon", "Eagle", "Élan", "Emerald", "Isla", "İstanbul", "Łódź", "Ørsted", "Österreich", "Ștefan", "Sun",
                "Zebra", "Ёлка", "Ель", "Енот", "Яблоко",
            ),
            SongSorting.sort(tracks, SongSort.TITLE).map { it.title },
        )
        assertEquals(
            listOf("A", "E", "I", "L", "O", "S", "Z", "Е", "Я"),
            SongSorting.sections(tracks, SongSort.TITLE).map { it.bucket },
        )
    }

    @Test
    fun aNameAndItsAccentedTwinKeepOneOrderWhicheverComesFirst() {
        val plain = track("1", title = "Elan")
        val accented = track("2", title = "Élan")
        val later = track("3", title = "Elan B")
        for (input in listOf(listOf(plain, accented, later), listOf(later, accented, plain))) {
            assertContentEquals(listOf("Elan", "Élan", "Elan B"), SongSorting.sort(input, SongSort.TITLE).map { it.title })
        }
        // Written as a letter and a separate mark, it is the same name.
        assertEquals("E", SongSorting.bucket("E\u0301lan"))
        // A letter whose capital has no plain form of its own files where its small form does.
        assertEquals("S", SongSorting.bucket("\u1e9eeta"))
        assertEquals("I", SongSorting.bucket("\u0130stanbul"))
        assertEquals(SongSorting.sortKey("\u00c9lan").substringBefore('\u0000'), SongSorting.sortKey("E\u0301lan").substringBefore('\u0000'))
    }

    @Test
    fun lettersThatAreLettersOfTheirOwnStayWhereTheirAlphabetPutsThem() {
        // The Russian "й" follows "и" as its own letter; folding it into "и" would misfile it.
        val tracks = listOf("Кино", "Йога", "Игра", "Июль").mapIndexed { index, title -> track(index.toString(), title = title) }
        assertContentEquals(listOf("Игра", "Июль", "Йога", "Кино"), SongSorting.sort(tracks, SongSort.TITLE).map { it.title })
        assertEquals(listOf("И", "Й", "К"), SongSorting.sections(tracks, SongSort.TITLE).map { it.bucket })
        // Plain names are keyed exactly as before.
        assertEquals("wall", SongSorting.sortKey("The Wall"))
        assertEquals("кафель", SongSorting.sortKey("Кафель"))
    }

    @Test
    fun aNameWithItsMarksApartIsFiledAsTheSameNameInOnePiece() {
        // File names from a Mac or an iPhone: "Йога" and "가방" in separate characters.
        val yoga = "\u0418\u0306ога"
        val bag = "\u1100\u1161\u1107\u1161\u11BC"
        val titles = listOf(yoga, "Иа", "나라", "Игра", bag, "Йод", "カラス", "Коло", "가나", "Яма")
        val tracks = titles.mapIndexed { index, title -> track(index.toString(), title = title) }
        assertContentEquals(
            listOf("Иа", "Игра", yoga, "Йод", "Коло", "Яма", "カラス", "가나", bag, "나라"),
            SongSorting.sort(tracks, SongSort.TITLE).map { it.title },
        )
        assertEquals(
            listOf("И", "Й", "К", "Я", "カ", "가", "나"),
            SongSorting.sections(tracks, SongSort.TITLE).map { it.bucket },
        )
        val spellings = listOf(
            "\u0418\u0306ога" to "\u0419ога",
            "\u0415\u0308лка" to "\u0401лка",
            "\u30AB\u3099\u30E9\u30B9" to "\u30AC\u30E9\u30B9",
            "\u1100\u1161\u1102\u1161" to "\uAC00\uB098",
            "\u0627\u0654\u0646\u0627" to "\u0623\u0646\u0627",
            "Bjo\u0308rk" to "Bj\u00F6rk",
            "\u00C6\u0301on" to "\u01FCon",
        )
        for ((apart, composed) in spellings) {
            assertEquals(SongSorting.sortKey(composed), SongSorting.sortKey(apart), composed)
            assertEquals(SongSorting.bucket(composed), SongSorting.bucket(apart), composed)
        }
        assertEquals("A", SongSorting.bucket("\u01FCon"))
    }
}
