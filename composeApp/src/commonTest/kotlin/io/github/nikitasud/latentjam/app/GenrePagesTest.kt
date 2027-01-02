/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.library.LibraryCatalog
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertIs
import kotlin.test.assertNotEquals
import kotlin.test.assertNull
import kotlin.test.assertTrue

internal class GenrePagesTest {

    private fun track(
        id: String,
        artist: String?,
        album: String?,
        genre: String?,
        number: Int? = null,
        artists: List<String> = emptyList(),
    ) = TrackDescriptor(
        id = TrackId(id), title = id, artist = artist, album = album, genre = genre, trackNumber = number, artists = artists,
    )

    /** "Mixed" is half Rock and half Jazz; "duet" is credited to both artists. */
    private val library = listOf(
        track("one", "Ann", "First", "Rock", 1),
        track("two", "Ann", "First", "Rock", 2),
        track("rocky", "Ann", "Mixed", "Rock", 1),
        track("jazzy", "Ann", "Mixed", "Jazz", 2),
        track("loose", "Ann", null, "Rock"),
        track("duet", "Ann & Bob", "Bobs", "Rock; Pop", 1, artists = listOf("Ann", "Bob")),
        track("nobody", null, null, "Rock"),
    )
    private val catalog = LibraryCatalog.build(library)
    private fun ids(tracks: List<TrackDescriptor>) = tracks.map { it.id.value }

    private fun genrePage(genre: String): CollectionSelection {
        val group = catalog.genreByName(genre)!!
        return CollectionSelection(
            title = genre, subtitle = null, artworkUri = null, tracks = group.tracks,
            routeId = "genre:$genre", place = GenrePlace(genre),
            artists = catalog.artistsOf(group.tracks.mapTo(HashSet()) { it.id }),
        )
    }

    private fun artistPage(genre: String, artist: String): CollectionSelection {
        val place = GenrePlace(genre, artist)
        val group = genrePage(genre).artists!!.single { it.name.orEmpty() == artist }
        val sections = artistAlbumSections(group.tracks, DEFAULT_ARTIST_ALBUM_SORT, "Unknown album", group.albumKeysById())
        return CollectionSelection(
            title = artist, subtitle = null, artworkUri = null, tracks = sections.flatMap { it.tracks },
            sections = sections.takeIf { it.size > 1 }, routeId = place.route, place = place, albumKeys = group.albumKeysById(),
        )
    }

    @Test
    fun aRouteNamesItsPlaceWhateverIsInTheNames() {
        val names = listOf("", "Rock", "R&B: 5:x", "1:2:3", "Поп 🎵")
        for (genre in names) for (artist in names + null) for (album in if (artist == null) listOf(null) else names + null) {
            val place = GenrePlace(genre, artist, album)
            assertEquals(place, GenrePlace.of(place.route))
        }
        assertNotEquals(GenrePlace("ab", "c").route, GenrePlace("a", "bc").route)
        assertEquals("genre:Rock", GenrePlace("Rock").route)
        for (damaged in listOf(
            "album:x", "genreartist:", "genreartist:9:ab", "genreartist:-1:ab", "genreartist:x:ab",
            "genrealbum:1:ab", "genrealbum:1:9:ab", "genrealbum:2147483647:2147483647:ab",
        )) assertNull(GenrePlace.of(damaged), damaged)
    }

    @Test
    fun backClimbsOneStepAtATime() {
        val album = GenrePlace("Rock", "Ann", "key")
        assertEquals(GenrePlace("Rock", "Ann"), album.parent)
        assertEquals(GenrePlace("Rock"), album.parent?.parent)
        assertNull(GenrePlace("Rock").parent)
        // The unknown artist and the songs without an album are steps like the others.
        assertEquals(GenrePlace("", ""), GenrePlace("", "", "").parent)
    }

    @Test
    fun aGenreListsItsArtistsWithOnlyItsSongs() {
        val rows = genrePage("Rock").genreGroups()!!
        assertEquals(listOf("Ann", "Bob", null), rows.map { it.name })
        assertEquals(setOf("one", "two", "rocky", "loose", "duet"), ids(rows[0].tracks).toSet())
        assertEquals(listOf("duet"), ids(rows[1].tracks))
        assertEquals(listOf("nobody"), ids(rows[2].tracks))
        assertEquals(listOf(3, 1, 0), rows.map { it.albumCount })
        assertEquals(GenrePlace("Rock", ""), rows[2].place)
        assertEquals(listOf("jazzy"), ids(genrePage("Jazz").genreGroups()!!.single().tracks))
    }

    @Test
    fun anArtistWithinAGenreListsTheAlbumsWithOnlyTheSongsOfIt() {
        val page = artistPage("Rock", "Ann")
        val rows = page.genreGroups()!!
        assertEquals(setOf("First", "Mixed", "Bobs", null), rows.map { it.name }.toSet())
        assertNull(rows.last().name, "Songs without an album close the list")
        assertEquals("", rows.last().place.album)
        assertEquals(listOf("rocky"), ids(rows.single { it.name == "Mixed" }.tracks))
        assertEquals(page.tracks, rows.flatMap { it.tracks }, "The rows are what the page plays, in its order")
        for (row in rows.dropLast(1)) assertEquals(row.name, catalog.albumByKey(row.place.album!!)?.title)
    }

    @Test
    fun anArtistWithOneAlbumOffersNoListOfOne() {
        assertNull(artistPage("Rock", "Bob").genreGroups())
        assertNull(CollectionSelection("x", null, null, library).genreGroups())
    }

    @Test
    fun aHiddenSongLeavesTheRowsToo() {
        val page = genrePage("Rock").filterTracksForCollection { it.id.value !in setOf("duet", "rocky") }!!
        val rows = page.genreGroups()!!
        assertEquals(listOf("Ann", null), rows.map { it.name })
        assertEquals(1, rows[0].albumCount)
        assertEquals(setOf("one", "two", "loose"), ids(rows[0].tracks).toSet())
    }

    @Test
    fun aFreshCoverReachesTheRows() {
        val fresh = library.associate { it.id to it.copy(artworkUri = "cover:${it.id.value}") }
        val page = genrePage("Rock").withFreshTracks(fresh)
        val rows = page.genreGroups()!!
        assertTrue(rows.all { row -> row.tracks.all { it.artworkUri == "cover:${it.id.value}" } })
        val keys = page.genreGroupsRail(rows).artworkKeys
        assertNull(keys.first())
        rows.forEachIndexed { index, row ->
            assertEquals(ArtworkLoadKey(row.place.route, "cover:${row.tracks.first().id.value}"), keys[index + 1])
        }
    }

    @Test
    fun theLettersPointAtTheRowsUnderTheHeader() {
        val page = genrePage("Rock")
        val rail = page.genreGroupsRail(page.genreGroups()!!)
        assertEquals(listOf(1, 2, 3), rail.rail.startIndexes)
        assertEquals(4, rail.artworkKeys.size)
        val artist = artistPage("Rock", "Ann")
        assertTrue(artist.genreGroupsRail(artist.genreGroups()!!).rail.buckets.isEmpty(), "Albums by year have no letters")
    }

    @Test
    fun backSlidesBackAndEverythingElseSlidesForward() {
        val genre = genrePage("Rock")
        val artist = artistPage("Rock", "Ann")
        assertTrue(genre.isBelow(null))
        assertTrue(artist.isBelow(genre))
        assertFalse(genre.isBelow(artist))
        assertFalse((null as CollectionSelection?).isBelow(genre))
        assertTrue(CollectionSelection("x", null, null, library).isBelow(artist))
        assertTrue(genrePage("Jazz").isBelow(artist))
    }

    @Test
    fun backReturnsToTheRowThatWasLeft() {
        val album = artistPage("Rock", "Ann").copy(
            place = GenrePlace("Rock", "Ann", "key"), leftAt = listOf(ListPlace(40, 7), ListPlace(3, 0)),
        )
        val artist = artistPage("Rock", "Ann").returnedToFrom(album)
        assertEquals(ListPlace(3, 0), artist.openAt)
        assertEquals(ListPlace(40, 7), genrePage("Rock").returnedToFrom(artist).openAt)
        assertEquals(emptyList(), genrePage("Rock").returnedToFrom(artist).leftAt)
        // Opened from the player there is nothing to return to but the top.
        assertNull(genrePage("Rock").returnedToFrom(artistPage("Rock", "Ann")).openAt)
    }

    @Test
    fun backPastAStepThatIsGoneStillFindsTheRow() {
        val place = GenrePlace("Rock", "Ann", "key")
        val album = CollectionSelection(
            "x", null, null, library, routeId = place.route, place = place, leftAt = listOf(ListPlace(40, 7), ListPlace(3, 0)),
        )
        val genre = genrePage("Rock").returnedToFrom(album)
        assertEquals(ListPlace(40, 7), genre.openAt)
        assertEquals(emptyList(), genre.leftAt)
        // An album opened from the player has only the row it was itself left at.
        assertNull(genrePage("Rock").returnedToFrom(album.copy(leftAt = listOf(ListPlace(3, 0)))).openAt)
    }

    @Test
    fun aRowOpensBelowItsPageOrLeavesThePageAsItIs() {
        val genre = genrePage("Rock")
        val left = ListPlace(5, 9)
        assertEquals(listOf(left), artistPage("Rock", "Ann").openedBelow(genre, left).leftAt)
        assertEquals(emptyList(), genrePage("Rock").openedBelow(genre, left).leftAt)
        val artist = artistPage("Rock", "Ann").copy(leftAt = listOf(left))
        assertEquals(listOf(left), artistPage("Rock", "Ann").openedBelow(artist, ListPlace(1, 1)).leftAt)
    }

    @Test
    fun aRebuiltPageKeepsItsWayBackAndFollowsARenamedGenre() {
        val open = artistPage("Rock", "Ann").copy(leftAt = listOf(ListPlace(5, 9)))
        val rebuilt = artistPage("Rock", "Ann").asPageOf(open)
        assertEquals(open.leftAt, rebuilt.leftAt)
        assertEquals(GenrePlace("Rap"), genrePage("Rock").copy(place = GenrePlace("Rap")).asPageOf(genrePage("Rock")).place)
        assertEquals(open.place, CollectionSelection("x", null, null, library).asPageOf(open).place)
        assertEquals("Rock", catalog.genreHoldingMostOf(setOf(TrackId("one"), TrackId("jazzy"), TrackId("two")))?.name)
        assertNull(catalog.genreHoldingMostOf(setOf(TrackId("gone"))))
    }

    @Test
    fun theViewsAreKeptApartAndReadBack() {
        val views = GenreViews().with(GenrePlace("Rock", "Ann"), GenreView.SONGS)
        assertEquals(GenreView.GROUPS, views.at(GenrePlace("Rock")))
        assertEquals(GenreView.SONGS, views.at(GenrePlace("Jazz", "Bob")))
        assertEquals(views, GenreViews.fromPersisted(views.persisted()))
        for (damaged in listOf(null, "", "x", ",", "x,y,z")) assertEquals(GenreViews(), GenreViews.fromPersisted(damaged))
    }

    @Test
    fun aQueueStartedWithinAGenreIsToldApartAndFindsItsPageAgain() {
        val source = artistPage("Rock", "Ann").queueSource()
        assertEquals(QueueSourceKind.LIBRARY_GROUP, source.kind)
        assertEquals(GenrePlace("Rock", "Ann").route, source.parentCollectionId())
        assertEquals(GenrePlace("Rock", "Ann"), assertIs<QueueSourceGroup.WithinGenre>(source.resolveGroup(catalog)).place)
        assertNull(source.copy(reference = GenrePlace("Gone", "Ann").route).resolveGroup(catalog))
        assertIs<QueueSourceGroup.Genre>(genrePage("Rock").queueSource().resolveGroup(catalog))
    }
}
