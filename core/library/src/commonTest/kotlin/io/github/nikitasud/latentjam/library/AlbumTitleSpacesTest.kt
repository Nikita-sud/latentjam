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

/** Album titles that differ only in which space they use are one album, on every platform. */
internal class AlbumTitleSpacesTest {

    private fun track(id: String, album: String, artist: String = "The Beatles", number: Int? = null) =
        TrackDescriptor(TrackId(id), title = id, artist = artist, album = album, trackNumber = number)

    @Test
    fun aTitleWithANoBreakSpaceIsTheSameAlbumAsWithAPlainSpace() {
        val catalog = LibraryCatalog.build(
            listOf(
                track("1", "Abbey Road", number = 1),
                track("2", "Abbey\u00A0Road", number = 2),
                track("3", "Abbey\u202FRoad", number = 3),
                track("4", "Abbey\u2007Road", number = 4),
                track("5", "Abbey \u00A0 Road", number = 5),
            ),
        )
        assertEquals(1, catalog.albums.size)
        assertEquals(listOf("1", "2", "3", "4", "5"), catalog.albums.single().tracks.map { it.id.value })
        assertEquals(
            LibraryCatalog.albumTitleKey(track("a", "Abbey Road")),
            LibraryCatalog.albumTitleKey(track("b", "Abbey\u00A0Road")),
        )
    }

    @Test
    fun titlesThatDifferInRealCharactersStaySeparate() {
        val catalog = LibraryCatalog.build(
            listOf(track("1", "Abbey Road"), track("2", "Abbey\u00A0Roads"), track("3", "AbbeyRoad")),
        )
        assertEquals(3, catalog.albums.size)
    }

    @Test
    fun aKeySavedBeforeTheChangeStillFindsItsAlbum() {
        val catalog = LibraryCatalog.build(listOf(track("1", "Abbey\u00A0Road"), track("2", "Let It Be")))
        val abbey = catalog.albums.first { it.title == "Abbey\u00A0Road" }
        val letItBe = catalog.albums.first { it.title == "Let It Be" }
        // As 0.9.8 wrote them on the JVM and iOS, whose `\s` left the no-break space as it was.
        assertEquals(abbey, catalog.albumByKey("album:v2:10:abbey\u00A0road:artist:11:the beatles"))
        assertEquals(abbey, catalog.albumByKey(abbey.key))
        // A plain key is found as it is.
        assertEquals(letItBe, catalog.albumByKey("album:v2:9:let it be:artist:11:the beatles"))
        assertEquals(letItBe, catalog.albumByKey(letItBe.key))
        assertNull(catalog.albumByKey("album:v2:10:abbey roam:artist:11:the beatles"))
        assertNull(catalog.albumByKey("not a key"))
    }

    @Test
    fun aSavedKeyWhoseSpacesCollapseDifferentlyStillFindsItsAlbum() {
        val catalog = LibraryCatalog.build(listOf(track("1", "Abbey \u00A0Road", artist = "The\u00A0Beatles")))
        val album = catalog.albums.single()
        // 0.9.8 on the JVM and iOS: the plain space alone was a run, the no-break space stayed.
        assertEquals(album, catalog.albumByKey("album:v2:11:abbey \u00A0road:artist:11:the\u00A0beatles"))
        // The same album split by release (two of one place) and by artwork keeps its parts.
        assertEquals("album:v2:10:abbey road:artist:11:the beatles", album.key)
        assertEquals(
            "album:v2:10:abbey road:artist:11:the beatles:release:7:year:12",
            LibraryCatalog.currentAlbumKey("album:v2:11:abbey \u00A0road:artist:11:the\u00A0beatles:release:7:year:12"),
        )
        assertEquals(
            "album:v2:10:abbey road:artwork:9:x://a b:c",
            LibraryCatalog.currentAlbumKey("album:v2:11:abbey \u00A0road:artwork:9:x://a b:c"),
        )
        assertEquals("album:v2:null:artist:null", LibraryCatalog.currentAlbumKey("album:v2:null:artist:null"))
    }
}
