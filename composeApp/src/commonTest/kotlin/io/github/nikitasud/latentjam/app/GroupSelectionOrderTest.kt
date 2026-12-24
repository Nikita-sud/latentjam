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
import kotlin.test.assertEquals

/** A selection of artists or genres plays each as its own page does. */
internal class GroupSelectionOrderTest {
    private fun track(
        id: String,
        artists: List<String>,
        album: String? = null,
        year: Int? = null,
        number: Int? = null,
        genre: String? = null,
        title: String = id,
    ) = TrackDescriptor(
        id = TrackId(id),
        title = title,
        artist = artists.joinToString(" feat. "),
        artists = artists,
        album = album,
        albumArtist = artists.first(),
        year = year,
        trackNumber = number,
        genre = genre,
    )

    private val oldestFirst = SortChoice(AlbumSort.YEAR, SongSortDirection.ASCENDING)
    private val newestFirst = SortChoice(AlbumSort.YEAR, SongSortDirection.DESCENDING)

    /** Two albums whose titles interleave: by title the four read a, b, c, d. */
    private val zed = listOf(
        track("b", listOf("Zed"), "First", 1990, 1),
        track("d", listOf("Zed"), "First", 1990, 2),
        track("a", listOf("Zed"), "Second", 2000, 1),
        track("c", listOf("Zed"), "Second", 2000, 2),
    )

    private fun ids(vararg ids: String) = ids.mapTo(HashSet()) { TrackId(it) }

    private fun artistsOrder(
        library: List<TrackDescriptor>,
        selected: Set<TrackId>,
        albumOrder: SortChoice<AlbumSort> = oldestFirst,
    ) = GroupSelectionOrder().artists(LibraryCatalog.build(library).artists, albumOrder, selected).map { it.id.value }

    @Test
    fun aSelectedArtistPlaysAlbumByAlbumInThePagesOrder() {
        // Taken from the tab's group, the four played by title: a, b, c, d.
        assertEquals(listOf("b", "d", "a", "c"), artistsOrder(zed, ids("a", "b", "c", "d")))
        assertEquals(listOf("a", "c", "b", "d"), artistsOrder(zed, ids("a", "b", "c", "d"), newestFirst))
    }

    @Test
    fun aGuestHigherOnTheTabDoesNotMoveTheSharedTrack() {
        // Abe is known from one duet, so selecting Zed selects all of Abe too; Bea has more songs of her own.
        val library = listOf(
            track("b", listOf("Zed"), "First", 1990, 1),
            track("d", listOf("Zed", "Abe"), "First", 1990, 2),
            track("a", listOf("Zed"), "Second", 2000, 1),
            track("c", listOf("Zed", "Bea"), "Second", 2000, 2),
            track("own", listOf("Bea"), "Hers", 1980, 1),
        )
        assertEquals(listOf("b", "d", "a", "c"), artistsOrder(library, ids("a", "b", "c", "d")))
    }

    @Test
    fun severalArtistsFollowTheTabAndASharedTrackComesOnce() {
        val library = zed + track("m", listOf("Moe"), "Solo", 1970, 1) + track("duet", listOf("Moe", "Zed"), "Solo", 1970, 2)
        val all = ids("a", "b", "c", "d", "m", "duet")
        assertEquals(listOf("m", "duet", "b", "d", "a", "c"), artistsOrder(library, all))
        // The tab reversed: its first artist now places the duet, in the year its page has it.
        val reversed = LibraryCatalog.build(library).inGroupOrder(GroupSortOrders(artists = SongSortDirection.DESCENDING))
        assertEquals(
            listOf("duet", "b", "d", "a", "c", "m"),
            GroupSelectionOrder().artists(reversed.artists, oldestFirst, all).map { it.id.value },
        )
    }

    @Test
    fun whatIsLeftOfAnArtistKeepsThePagesOrder() {
        assertEquals(listOf("d", "a"), artistsOrder(zed, ids("a", "d")))
    }

    @Test
    fun theOrderFollowsANewAlbumOrderAndANewSelection() {
        val order = GroupSelectionOrder()
        val groups = LibraryCatalog.build(zed).artists
        assertEquals(listOf("b", "a"), order.artists(groups, oldestFirst, ids("a", "b")).map { it.id.value })
        assertEquals(listOf("a", "b"), order.artists(groups, newestFirst, ids("a", "b")).map { it.id.value })
        assertEquals(listOf("a", "c", "b"), order.artists(groups, newestFirst, ids("a", "b", "c")).map { it.id.value })
        order.forget()
        assertEquals(emptyList(), order.artists(groups, newestFirst, emptySet()))
    }

    @Test
    fun aSelectedGenrePlaysInThePagesTitleOrder() {
        // The page passes over a leading article; the tab's group is by the plain title.
        val library = listOf(
            track("wall", listOf("X"), genre = "Rock", title = "The Wall"),
            track("money", listOf("X"), genre = "Rock", title = "Money"),
            track("yes", listOf("X"), genre = "Rock; Pop", title = "Yes"),
            track("time", listOf("X"), genre = "Rock", title = "A Time"),
        )
        val genres = LibraryCatalog.build(library).genres
        assertEquals(
            listOf("money", "time", "wall", "yes"),
            GroupSelectionOrder().genres(genres, ids("wall", "money", "yes", "time")).map { it.id.value },
        )
    }
}
