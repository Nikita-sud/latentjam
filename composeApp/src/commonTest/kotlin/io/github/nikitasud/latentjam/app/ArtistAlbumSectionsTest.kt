/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.library.AlbumSort
import io.github.nikitasud.latentjam.library.LibraryCatalog
import io.github.nikitasud.latentjam.library.SongSortDirection
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals

internal class ArtistAlbumSectionsTest {

    private fun track(
        id: String,
        album: String?,
        year: Int? = null,
        originalYear: Int? = null,
        trackNumber: Int? = null,
        folderPath: String? = null,
    ) = TrackDescriptor(
        id = TrackId(id),
        title = id,
        artist = "Artist",
        album = album,
        year = year,
        originalYear = originalYear,
        trackNumber = trackNumber,
        folderPath = folderPath,
    )

    /** An artist's tracks as the catalog hands them over: by title, not by album. */
    private val discography = listOf(
        track("a-second", album = "Debut", year = 1999, trackNumber = 2),
        track("b-first", album = "Debut", year = 1999, trackNumber = 1),
        track("c-single", album = "Comeback", year = 2021, trackNumber = 1),
        track("d-remaster", album = "The Classic", year = 2011, originalYear = 2003, trackNumber = 1),
        track("e-loose", album = null),
    )

    @Test
    fun anAlbumSpelledTwoWaysIsOneChapterAsItIsOneAlbum() {
        // The Albums tab reads these as one album (case and spacing are not the album's identity); so does the
        // artist's "1 album". Split by spelling, the page showed two chapters, each ordered by itself.
        val tracks = listOf(
            track("two", album = "ABBEY ROAD", year = 1969, trackNumber = 2),
            track("one", album = "Abbey Road", year = 1969, trackNumber = 1),
            track("three", album = "Abbey  Road ", year = 1969, trackNumber = 3),
        )
        val sections = artistAlbumSections(tracks, SortChoice(AlbumSort.YEAR, SongSortDirection.ASCENDING), "Unknown album")
        assertEquals(1, sections.size)
        assertEquals(listOf("one", "two", "three"), sections.single().tracks.map { it.id.value })
        assertEquals(1, LibraryCatalog.build(tracks).albums.size)
    }

    private fun titles(order: SortChoice<AlbumSort>) =
        artistAlbumSections(discography, order, unknownAlbum = "Unknown album").map { it.title }

    @Test
    fun theDefaultIsTheDiscographyNewestFirstWithUndatedLast() {
        assertContentEquals(
            listOf("Comeback", "The Classic", "Debut", "Unknown album"),
            titles(DEFAULT_ARTIST_ALBUM_SORT),
        )
        assertContentEquals(
            listOf("Debut", "The Classic", "Comeback", "Unknown album"),
            titles(SortChoice(AlbumSort.YEAR, SongSortDirection.ASCENDING)),
        )
    }

    @Test
    fun titleOrderShelvesArticlesAndKeepsTheUnknownAlbumLast() {
        assertContentEquals(
            listOf("The Classic", "Comeback", "Debut", "Unknown album"),
            titles(SortChoice(AlbumSort.TITLE, SongSortDirection.ASCENDING)),
        )
        assertContentEquals(
            listOf("Debut", "Comeback", "The Classic", "Unknown album"),
            titles(SortChoice(AlbumSort.TITLE, SongSortDirection.DESCENDING)),
        )
    }

    @Test
    fun tracksInsideAnAlbumKeepDiscAndTrackOrderUnderEverySort() {
        for (sort in listOf(AlbumSort.YEAR, AlbumSort.TITLE)) for (direction in SongSortDirection.entries) {
            val debut = artistAlbumSections(discography, SortChoice(sort, direction), "Unknown album")
                .single { it.title == "Debut" }
            assertContentEquals(listOf("b-first", "a-second"), debut.tracks.map { it.id.value })
        }
    }

    @Test
    fun datedLooseTracksStayLastInEveryOrder() {
        val tracks = listOf(
            track("old-1", album = "Debut", year = 1999, trackNumber = 1),
            track("new-1", album = "Comeback", year = 2021, trackNumber = 1),
            // Dated between the two albums: by year alone this chapter would sit mid-discography.
            track("loose-1", album = null, year = 2010),
            track("loose-2", album = null, year = 2010),
        )
        val orders = listOf(
            SortChoice(AlbumSort.YEAR, SongSortDirection.DESCENDING),
            SortChoice(AlbumSort.YEAR, SongSortDirection.ASCENDING),
            SortChoice(AlbumSort.TITLE, SongSortDirection.ASCENDING),
            SortChoice(AlbumSort.TITLE, SongSortDirection.DESCENDING),
        )
        for (order in orders) {
            val sections = artistAlbumSections(tracks, order, "Unknown album")
            assertEquals("Unknown album", sections.last().title, order.toString())
            assertEquals(null, sections.last().railTitle, order.toString())
        }
        assertContentEquals(
            listOf("Comeback", "Debut", "Unknown album"),
            artistAlbumSections(tracks, DEFAULT_ARTIST_ALBUM_SORT, "Unknown album").map { it.title },
        )
        assertContentEquals(
            listOf("Debut", "Comeback", "Unknown album"),
            artistAlbumSections(tracks, SortChoice(AlbumSort.YEAR, SongSortDirection.ASCENDING), "Unknown album")
                .map { it.title },
        )
    }

    @Test
    fun twoReleasesSharingATitleAreDatedSeparately() {
        val tracks = listOf(
            track("blue-1", album = "Weezer", year = 1994, trackNumber = 1, folderPath = "Weezer/Blue"),
            track("green-1", album = "Weezer", year = 2001, trackNumber = 1, folderPath = "Weezer/Green"),
            track("pinkerton-1", album = "Pinkerton", year = 1996, trackNumber = 1, folderPath = "Weezer/Pinkerton"),
        )
        val sections = artistAlbumSections(tracks, DEFAULT_ARTIST_ALBUM_SORT, "Unknown album")
        assertContentEquals(
            listOf("green-1", "pinkerton-1", "blue-1"),
            sections.map { it.tracks.single().id.value },
        )
        // The rail indexes the raw album title; the unknown album's stays null.
        assertEquals("Weezer", sections.first().railTitle)
    }

    /** A track of [album] by [albumArtist], with [credits] as its artists. */
    private fun albumTrack(
        id: String,
        album: String,
        albumArtist: String,
        trackNumber: Int,
        credits: List<String> = listOf(albumArtist),
        artworkUri: String? = null,
    ) = TrackDescriptor(
        id = TrackId(id),
        title = id,
        artist = credits.joinToString(" feat. "),
        artists = credits,
        album = album,
        albumArtist = albumArtist,
        trackNumber = trackNumber,
        artworkUri = artworkUri,
    )

    /** X's own "Live", and Y's "Live" with X as a guest on its ninth track. */
    private val twoLives = (1..4).map { albumTrack("x$it", "Live", "X", it) } +
        (1..8).map { albumTrack("y$it", "Live", "Y", it) } +
        albumTrack("y9", "Live", "Y", 9, credits = listOf("Y", "X"))

    @Test
    fun aGuestTrackOnAnotherArtistsAlbumOfTheSameTitleIsAChapterOfItsOwn() {
        // The Albums tab lists two "Live" and X's header counts two albums; the page showed all five tracks as one.
        val catalog = LibraryCatalog.build(twoLives)
        val x = catalog.artists.single { it.name == "X" }
        assertEquals(2, catalog.albums.size)
        assertEquals(2, x.albumCount)
        val sections = artistAlbumSections(x.tracks, SortChoice(AlbumSort.TITLE, SongSortDirection.ASCENDING), "Unknown album")
        assertEquals(
            listOf(listOf("x1", "x2", "x3", "x4"), listOf("y9")),
            sections.map { section -> section.tracks.map { it.id.value } }.sortedBy { it.first() },
        )
    }

    @Test
    fun thePageItsCountAndTheAlbumsTabAgreeWhereOnlyTheWholeLibraryTellsTheAlbums() {
        // Two artists have a "Hits", so the covers tell the albums apart: X's own two are two in the Albums tab. By
        // X's tracks alone they would be one artist's one album.
        val library = listOf(
            albumTrack("early", "Hits", "X", 1, artworkUri = "cover://early"),
            albumTrack("late", "Hits", "X", 2, artworkUri = "cover://late"),
            albumTrack("other", "Hits", "Y", 1, artworkUri = "cover://other"),
            albumTrack("debut", "Debut", "X", 1),
        )
        val x = LibraryCatalog.build(library).artists.single { it.name == "X" }
        val keys = x.albumKeysById()
        val order = SortChoice(AlbumSort.TITLE, SongSortDirection.ASCENDING)
        val sections = artistAlbumSections(x.tracks, order, "Unknown album", keys)
        assertEquals(listOf("Debut", "Hits", "Hits"), sections.map { it.title })
        assertEquals(x.albumCount, sections.size)

        val page = CollectionSelection(
            title = "X",
            subtitle = null,
            artworkUri = null,
            tracks = sections.flatMap { it.tracks },
            sections = sections,
            routeId = "artist:X",
            albumKeys = keys,
        )
        assertEquals(3, page.shownAlbumCount())
        // The debut removed: two chapters are left, and two albums are counted.
        val remaining = page.filterTracksForCollection { it.id.value != "debut" }!!
        assertEquals(2, remaining.sections?.size)
        assertEquals(2, remaining.shownAlbumCount())
        assertEquals(2, artistAlbumSections(remaining.tracks, order, "Unknown album", remaining.albumKeys).size)
    }

    /** X's "Hits" as two albums, told apart by their covers because Y has a "Hits" too: the page's rows. */
    private fun rowsOfHits(chapters: List<TrackDescriptor>, order: SortChoice<AlbumSort>): List<String> {
        val library = chapters + albumTrack("other", "Hits", "Y", 1, artworkUri = "cover://other")
        val x = LibraryCatalog.build(library).artists.single { it.name == "X" }
        val sections = artistAlbumSections(x.tracks, order, "Unknown album", x.albumKeysById())
        assertEquals(2, sections.size)
        return sections.map { it.tracks.single().id.value }
    }

    @Test
    fun theDiscsOfOneAlbumStandInDiscOrderWhicheverWayThePageIsSorted() {
        // One title and one year: only the last tie-break tells the two chapters apart. It was the order of their
        // first titles, so disc 2, holding "alpha", stood and played before disc 1.
        val discs = listOf(
            albumTrack("zeta", "Hits", "X", 1, artworkUri = "cover://cd1").copy(discNumber = 1, year = 1981),
            albumTrack("alpha", "Hits", "X", 1, artworkUri = "cover://cd2").copy(discNumber = 2, year = 1981),
        )
        for (sort in listOf(AlbumSort.YEAR, AlbumSort.TITLE)) for (direction in SongSortDirection.entries) {
            val order = SortChoice(sort, direction)
            assertEquals(listOf("zeta", "alpha"), rowsOfHits(discs, order), order.toString())
        }
    }

    @Test
    fun chaptersOfOneTitleWithoutDiscNumbersKeepTheirOrder() {
        val releases = listOf(
            albumTrack("zeta", "Hits", "X", 1, artworkUri = "cover://early"),
            albumTrack("alpha", "Hits", "X", 1, artworkUri = "cover://late"),
        )
        for (sort in listOf(AlbumSort.YEAR, AlbumSort.TITLE)) for (direction in SongSortDirection.entries) {
            val order = SortChoice(sort, direction)
            assertEquals(listOf("alpha", "zeta"), rowsOfHits(releases, order), order.toString())
        }
    }

    @Test
    fun aTrackThatNamesNoAlbumIsInNoAlbumOfThePage() {
        val x = LibraryCatalog.build(twoLives + track("loose", album = " ").copy(artist = "X")).artists.single { it.name == "X" }
        val keys = x.albumKeysById()
        assertEquals(null, keys[TrackId("loose")])
        val sections = artistAlbumSections(x.tracks, DEFAULT_ARTIST_ALBUM_SORT, "Unknown album", keys)
        assertEquals("Unknown album", sections.last().title)
        assertEquals(listOf("loose"), sections.last().tracks.map { it.id.value })
        assertEquals(x.albumCount, sections.count { it.railTitle != null })
    }
}
