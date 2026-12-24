/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.library

import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull

/** One name in composed and decomposed Unicode, or with stray spaces, is one artist, genre and album. */
internal class NameSpellingTest {
    private val composed = "Beyonc\u00E9"
    private val decomposed = "Beyonce\u0301"

    private fun track(id: String, artist: String?, album: String? = null, genre: String? = null, art: String? = null) =
        TrackDescriptor(TrackId(id), title = id, artist = artist, album = album, genre = genre, artworkUri = art)

    @Test
    fun bothUnicodeFormsAreOneArtistGenreAndAlbum() {
        val catalog = LibraryCatalog.build(
            listOf(
                track("1", composed, "D\u00E9j\u00E0 Vu", "\u00C9lectro"),
                track("2", decomposed, "De\u0301ja\u0300 Vu", "E\u0301lectro"),
            ),
        )
        for (tracks in listOf(
            catalog.artists.single().tracks, catalog.genres.single().tracks, catalog.albums.single().tracks,
        )) assertEquals(listOf("1", "2"), tracks.map { it.id.value })
        // Shown as the first file has it.
        assertEquals(composed, catalog.artists.single().name)
        assertEquals("\u00C9lectro", catalog.genres.single().name)
        assertEquals(1, catalog.artists.single().albumCount)
    }

    @Test
    fun straySpacesDoNotMakeASecondArtist() {
        val catalog = LibraryCatalog.build(listOf(track("1", "Daft Punk"), track("2", "Daft Punk "), track("3", "Daft  Punk")))
        assertEquals("Daft Punk", catalog.artists.single().name)
        assertEquals(3, catalog.artists.single().tracks.size)
    }

    @Test
    fun aTrackThatNamesOneGenreInBothFormsIsListedOnce() {
        val catalog = LibraryCatalog.build(listOf(track("1", "A", genre = "\u00C9lectro; E\u0301lectro")))
        assertEquals(1, catalog.genres.single().tracks.size)
    }

    @Test
    fun anArtistOrAGenreIsFoundByEitherSpelling() {
        val catalog = LibraryCatalog.build(listOf(track("1", composed, genre = "\u00C9lectro"), track("2", null)))
        assertEquals(composed, catalog.artistByName(decomposed)?.name)
        assertEquals("\u00C9lectro", catalog.genreByName("E\u0301lectro")?.name)
        assertEquals("2", catalog.artistByName("")?.tracks?.single()?.id?.value)
        assertNull(catalog.artistByName("Beyonce"))
    }

    @Test
    fun anAlbumSavedAsOneOfTheTwoHalvesOpensTheWhole() {
        val art = "content://art/1"
        val catalog = LibraryCatalog.build(
            listOf(track("1", composed, "Lemonade", art = art), track("2", decomposed, "Lemonade", art = "content://art/2")),
        )
        val album = catalog.albums.single()
        // As 0.9.9 wrote them: by title and artist, each in the file's own form, and by cover while the two forms were two artists.
        assertEquals(album, catalog.albumByKey("album:v2:8:lemonade:artist:7:beyonc\u00E9"))
        assertEquals(album, catalog.albumByKey("album:v2:8:lemonade:artist:8:beyonce\u0301"))
        assertEquals(album, catalog.albumByKey("album:v2:8:lemonade:artwork:${art.length}:$art"))
        assertNull(catalog.albumByKey("album:v2:8:lemonade:artwork:15:content://art/9"))
        assertNull(catalog.albumByKey("album:v2:8:lemonade:artist:5:queen"))
    }
}
