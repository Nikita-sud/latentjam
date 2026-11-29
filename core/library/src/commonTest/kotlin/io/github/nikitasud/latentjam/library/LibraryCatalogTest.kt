/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.library

import io.github.nikitasud.latentjam.library.tags.TextRepair
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertNull
import kotlin.test.assertTrue

internal class LibraryCatalogTest {

    private fun track(
        id: String,
        title: String? = null,
        artist: String? = null,
        album: String? = null,
        genre: String? = null,
        artworkUri: String? = null,
        folderPath: String? = null,
        artists: List<String> = emptyList(),
        albumArtist: String? = null,
    ) = TrackDescriptor(
        id = TrackId(id),
        title = title,
        artist = artist,
        album = album,
        artists = artists,
        genre = genre,
        artworkUri = artworkUri,
        folderPath = folderPath,
        albumArtist = albumArtist,
    )

    @Test
    fun albumKeysNameTheAlbumEachTrackIsListedUnder() {
        val tracks = listOf(
            track("1", artist = "A", album = "One", albumArtist = "A"),
            track("2", artist = "A feat. B", album = "One", albumArtist = "A"),
            track("3", artist = "C", album = "Other"),
            track("4", artist = "C"),
        )
        val keys = LibraryCatalog.albumKeys(tracks)
        val listed = LibraryCatalog.build(tracks).albums
        assertEquals(keys[TrackId("1")], keys[TrackId("2")], "one album, whatever each track's credit")
        assertTrue(keys[TrackId("3")] != keys[TrackId("1")])
        assertNull(keys[TrackId("4")], "no album title, no album")
        for (album in listed) for (member in album.tracks) {
            if (member.album != null) assertEquals(album.key, keys[member.id])
        }
    }

    @Test
    fun aCompilationTaggedWithAnAlbumArtistIsOneAlbum() {
        val catalog = LibraryCatalog.build(
            listOf(
                track("1", title = "a", artist = "Queen", album = "Hits 1985", artworkUri = "art://1", albumArtist = "Various Artists"),
                track("2", title = "b", artist = "ABBA", album = "Hits 1985", artworkUri = "art://2", albumArtist = "Various Artists"),
                track("3", title = "c", artist = "Sade", album = "Hits 1985", albumArtist = "Various Artists"),
            ),
        )
        val album = catalog.albums.single()
        assertEquals("Various Artists", album.artist)
        assertEquals(3, album.tracks.size)
    }

    @Test
    fun theAlbumArtistIsTheAlbumsSubtitleOverAFeaturedCredit() {
        val catalog = LibraryCatalog.build(
            listOf(
                track("1", title = "a", artist = "Singer feat. Guest", album = "Record", albumArtist = "Singer"),
                track("2", title = "b", artist = "Singer", album = "Record", albumArtist = "Singer"),
            ),
        )
        assertEquals("Singer", catalog.albums.single().artist)
    }

    @Test
    fun withoutAlbumArtistsGroupingAndKeysAreUnchanged() {
        val tracks = listOf(
            track("1", title = "b", artist = "Queen", album = "Greatest Hits", artworkUri = "art://1"),
            track("2", title = "c", artist = "ABBA", album = "Greatest Hits", artworkUri = "art://2"),
            track("3", title = "d", artist = "X", album = "Demo"),
        )
        val plain = LibraryCatalog.build(tracks)
        // An album artist equal to the artist is the same identity: tagging it changes nothing.
        val tagged = LibraryCatalog.build(tracks.map { it.copy(albumArtist = it.artist) })
        assertEquals(plain.albums.map { it.key }, tagged.albums.map { it.key })
        assertEquals(3, plain.albums.size)
    }

    /** A song whose cover LatentJam saved on Android: its own cover, and its album's kept beside it. */
    private fun TrackDescriptor.withOwnCover(uri: String?) = copy(artworkUri = uri, albumArtworkUri = artworkUri)

    @Test
    fun oneSongsOwnCoverDoesNotSplitItsAlbumInAnyGrouping() {
        val shapes = mapOf(
            "one artist" to listOf(
                track("1", title = "a", artist = "Queen", album = "Hits", artworkUri = "art://1"),
                track("2", title = "b", artist = "Queen", album = "Hits", artworkUri = "art://1"),
                track("3", title = "c", artist = "Queen", album = "Hits", artworkUri = "art://1"),
            ),
            // No album artist: the shared album art is what holds these artists together.
            "same title, several artists" to listOf(
                track("1", title = "a", artist = "Queen", album = "Hits 1985", artworkUri = "art://9"),
                track("2", title = "b", artist = "ABBA", album = "Hits 1985", artworkUri = "art://9"),
                track("3", title = "c", artist = "Sade", album = "Hits 1985", artworkUri = "art://9"),
            ),
        )
        for ((shape, tracks) in shapes) {
            val before = LibraryCatalog.build(tracks)
            assertEquals(1, before.albums.size, shape)
            // A new cover, and a removed one.
            for (cover in listOf("file:///data/files/track-covers/0a1b2c3d.jpg", null)) {
                val after = LibraryCatalog.build(tracks.mapIndexed { i, t -> if (i == 1) t.withOwnCover(cover) else t })
                assertEquals(before.albums.map { it.key }, after.albums.map { it.key }, "$shape, cover $cover")
                assertEquals(
                    before.albums.map { album -> album.tracks.map { it.id } },
                    after.albums.map { album -> album.tracks.map { it.id } },
                    "$shape, cover $cover",
                )
            }
        }
    }

    @Test
    fun songsCarryingCoversOfTheirOwnGroupExactlyAsTheirAlbumsCoverDid() {
        // Android's scan: every song's own MediaStore cover, its album's beside it (issue #12).
        val albumShapes = listOf(
            listOf("Queen" to "Hits", "Queen" to "Hits", "ABBA" to "Hits"),
            listOf("Queen" to "Hits 1985", "ABBA" to "Hits 1985", "Sade" to "Hits 1985"),
            listOf("Queen" to null, "ABBA" to null, "Sade" to null),
        )
        for (shape in albumShapes) {
            val byAlbumCover = shape.mapIndexed { i, (artist, album) ->
                track("${i + 1}", title = "t$i", artist = artist, album = album, artworkUri = "art://album-$album")
            }
            val byOwnCover = byAlbumCover.map { it.copy(artworkUri = "art://song-${it.id.value}", albumArtworkUri = it.artworkUri) }
            val before = LibraryCatalog.build(byAlbumCover)
            val after = LibraryCatalog.build(byOwnCover)
            assertEquals(before.albums.map { it.key }, after.albums.map { it.key }, "$shape")
            assertEquals(
                before.albums.map { album -> album.tracks.map { it.id } },
                after.albums.map { album -> album.tracks.map { it.id } },
                "$shape",
            )
        }
    }

    @Test
    fun anAlbumOfSongsWithOwnCoversShowsItsFirstTracksCover() {
        val catalog = LibraryCatalog.build(
            listOf(
                track("1", title = "a", artist = "Queen", album = "Hits", artworkUri = "art://song-1")
                    .copy(trackNumber = 2, albumArtworkUri = "art://album"),
                track("2", title = "b", artist = "Queen", album = "Hits", artworkUri = "art://song-2")
                    .copy(trackNumber = 1, albumArtworkUri = "art://album"),
            ),
        )
        assertEquals("art://song-2", catalog.albums.single().artworkUri)
    }

    @Test
    fun anAlbumWhoseFirstSongHasItsOwnCoverShowsThatCover() {
        val catalog = LibraryCatalog.build(
            listOf(
                track("1", title = "a", artist = "Queen", album = "Hits", artworkUri = "art://1")
                    .withOwnCover("file:///data/files/track-covers/0a1b2c3d.jpg"),
                track("2", title = "b", artist = "Queen", album = "Hits", artworkUri = "art://1"),
            ),
        )
        assertEquals("file:///data/files/track-covers/0a1b2c3d.jpg", catalog.albums.single().artworkUri)
    }

    @Test
    fun groupsAlbumsByArtworkUriKeepingSameNamedAlbumsApart() {
        // Two "Greatest Hits" by different artists, distinct artwork ids.
        val catalog = LibraryCatalog.build(
            listOf(
                track("1", title = "b", artist = "Queen", album = "Greatest Hits", artworkUri = "art://1"),
                track("2", title = "a", artist = "Queen", album = "Greatest Hits", artworkUri = "art://1"),
                track("3", title = "c", artist = "ABBA", album = "Greatest Hits", artworkUri = "art://2"),
            ),
        )
        assertEquals(2, catalog.albums.size)
        val queen = catalog.albums.first { it.artist == "Queen" }
        assertContentEquals(listOf("a", "b"), queen.tracks.map { it.title }, "album tracks title-sorted")
    }

    @Test
    fun aCoverlessAlbumIsNotJoinedToAnotherArtistsAlbumOfTheSameTitle() {
        // One "Greatest Hits" has a cover and the other none: the single cover among them is not shared artwork.
        val catalog = LibraryCatalog.build(
            listOf(
                track("1", title = "a", artist = "Queen", album = "Greatest Hits", artworkUri = "art://q", folderPath = "Music/Queen"),
                track("2", title = "b", artist = "Queen", album = "Greatest Hits", artworkUri = "art://q", folderPath = "Music/Queen"),
                track("3", title = "c", artist = "ABBA", album = "Greatest Hits", folderPath = "Music/ABBA"),
                track("4", title = "d", artist = "ABBA", album = "Greatest Hits", folderPath = "Music/ABBA"),
            ),
        )
        assertEquals(2, catalog.albums.size)
        assertEquals(setOf("Queen", "ABBA"), catalog.albums.mapNotNull { it.artist }.toSet())
        assertContentEquals(listOf("c", "d"), catalog.albums.first { it.artist == "ABBA" }.tracks.map { it.title })
    }

    @Test
    fun aCompilationKeepsItsOneCoverlessTrack() {
        // Several artists, no album artist, one folder, one cover; one file has lost its cover. It is still that album.
        val catalog = LibraryCatalog.build(
            listOf(
                track("1", title = "a", artist = "One", album = "Summer Mix", artworkUri = "art://mix", folderPath = "Music/Summer Mix"),
                track("2", title = "b", artist = "Two", album = "Summer Mix", artworkUri = "art://mix", folderPath = "Music/Summer Mix"),
                track("3", title = "c", artist = "Three", album = "Summer Mix", folderPath = "Music/Summer Mix"),
            ),
        )
        assertEquals(1, catalog.albums.size)
        assertEquals(3, catalog.albums.single().tracks.size)
        // Its second disc lies in another folder and has no cover at all: still that album.
        val twoDiscs = LibraryCatalog.build(
            listOf(
                track("1", title = "a", artist = "One", album = "Summer Mix", artworkUri = "art://mix", folderPath = "Music/Summer Mix/CD1"),
                track("2", title = "b", artist = "Two", album = "Summer Mix", artworkUri = "art://mix", folderPath = "Music/Summer Mix/CD1"),
                track("3", title = "c", artist = "Three", album = "Summer Mix", folderPath = "Music/Summer Mix/CD2"),
                track("4", title = "d", artist = "Four", album = "Summer Mix", folderPath = "Music/Summer Mix/CD2"),
            ),
        )
        assertEquals(1, twoDiscs.albums.size)
    }

    @Test
    fun aGuestsCoverlessTrackInTheAlbumsFolderStaysInTheAlbum() {
        // No album artist; twelve tracks by the band carry the cover, the one with a guest has none.
        val catalog = LibraryCatalog.build(
            listOf(
                track("1", title = "a", artist = "Queen", album = "Jazz", artworkUri = "art://j", folderPath = "Music/Jazz"),
                track("2", title = "b", artist = "Queen", album = "Jazz", artworkUri = "art://j", folderPath = "Music/Jazz"),
                track("3", title = "c", artist = "Queen & David Bowie", album = "Jazz", folderPath = "Music/Jazz"),
                track("4", title = "d", album = "Jazz", folderPath = "Music/Elsewhere"),
            ),
        )
        // The track that names no artist cannot be said to be someone else's.
        assertEquals(1, catalog.albums.size)
    }

    @Test
    fun aCompilationWhoseOneCoveredTrackIsByOneArtistStaysWhole() {
        val catalog = LibraryCatalog.build(
            listOf(
                track("1", title = "a", artist = "One", album = "Summer Mix", artworkUri = "art://mix", folderPath = "Music/Summer Mix"),
                track("2", title = "b", artist = "Two", album = "Summer Mix", folderPath = "Music/Summer Mix"),
                track("3", title = "c", artist = "Three", album = "Summer Mix", folderPath = "Music/Summer Mix"),
            ),
        )
        assertEquals(1, catalog.albums.size)
    }

    @Test
    fun tracksThatNameNoAlbumAreNoAlbumButStayEverywhereElse() {
        // Issue #39: "the real album or nothing". Whatever covers they carry, they make no tile on the Albums tab.
        val loose = listOf(
            track("1", title = "One", artist = "X", genre = "Rock", folderPath = "Music", artworkUri = "cover-1"),
            track("2", title = "Two", artist = "X", genre = "Rock", folderPath = "Music", artworkUri = "cover-2"),
            track("3", title = "Three", artist = "Y", folderPath = "Music"),
        )
        val catalog = LibraryCatalog.build(loose + track("4", title = "Four", artist = "X", album = "Real", folderPath = "Music"))

        assertEquals(listOf("Real"), catalog.albums.map { it.title })
        assertEquals(mapOf(TrackId("4") to catalog.albums.single().key), LibraryCatalog.albumKeys(catalog.songs))
        // Still on the Tracks, Artists, Genres and Folders tabs, and so in Search, which reads the songs.
        assertEquals(setOf("1", "2", "3", "4"), catalog.songs.map { it.id.value }.toSet())
        val x = catalog.artists.first { it.name == "X" }
        assertEquals(setOf("1", "2", "4"), x.tracks.map { it.id.value }.toSet())
        assertEquals(1, x.albumCount)
        assertEquals(0, catalog.artists.first { it.name == "Y" }.albumCount)
        assertEquals(setOf("1", "2"), catalog.genres.first { it.name == "Rock" }.tracks.map { it.id.value }.toSet())
        assertEquals(setOf("1", "2", "3", "4"), catalog.folders.single().tracks.map { it.id.value }.toSet())
    }

    @Test
    fun artworklessTracksFallBackToAlbumArtistKey() {
        val catalog = LibraryCatalog.build(
            listOf(
                track("1", album = "Demo", artist = "X"),
                track("2", album = "Demo", artist = "X"),
                track("3", album = "Demo", artist = "Y"),
            ),
        )
        assertEquals(2, catalog.albums.size)
    }

    @Test
    fun mojibakeRepairedArtistNamesDoNotSplitAnAlbumInTwo() {
        // MediaStore delivers these verbatim: one row's artist tag was UTF-8
        // read correctly, the other's identical UTF-8 bytes were decoded as
        // Latin-1. Unrepaired, that is two different artist strings and the
        // album splits in two (issue #7); repaired through the same helper
        // the Android path uses, both read "Grüße" and the album is one.
        val catalog = LibraryCatalog.build(
            listOf(
                track("1", title = "A", artist = TextRepair.repair("Grüße"), album = "Live"),
                track("2", title = "B", artist = TextRepair.repair("GrÃ¼ÃŸe"), album = "Live"),
            ),
        )

        assertEquals(1, catalog.albums.size)
        assertContentEquals(listOf("A", "B"), catalog.albums.single().tracks.map { it.title })
    }

    @Test
    fun perTrackArtworkCacheUrisDoNotDuplicateOneArtistsAlbum() {
        val catalog = LibraryCatalog.build(
            listOf(
                track("1", title = "A", artist = "GSPD", album = "Leningrad Electroclub", artworkUri = "file://art-1"),
                track("2", title = "B", artist = "GSPD", album = "Leningrad Electroclub", artworkUri = "file://art-2"),
            ),
        )

        assertEquals(1, catalog.albums.size)
        assertContentEquals(listOf("A", "B"), catalog.albums.single().tracks.map { it.title })
    }

    @Test
    fun invisibleFormattingAndWhitespaceDoNotDuplicateAnAlbum() {
        val catalog = LibraryCatalog.build(
            listOf(
                track("1", artist = "Artist", album = "My  Album"),
                track("2", artist = "Artist", album = " My\u200B Album "),
            ),
        )

        assertEquals(1, catalog.albums.size)
    }

    @Test
    fun albumMetadataContainingTheOldDelimiterCannotCollide() {
        val catalog = LibraryCatalog.build(
            listOf(
                track("left", artist = "c", album = "a::b"),
                track("right", artist = "b::c", album = "a"),
            ),
        )

        assertEquals(2, catalog.albums.size)
        assertEquals(
            setOf(setOf("left"), setOf("right")),
            catalog.albums.map { album -> album.tracks.map { it.id.value }.toSet() }.toSet(),
        )
    }

    @Test
    fun artistsCarryTrackAndAlbumCounts() {
        val catalog = LibraryCatalog.build(
            listOf(
                track("1", artist = "Queen", album = "A", artworkUri = "art://1"),
                track("2", artist = "Queen", album = "B", artworkUri = "art://2"),
                track("3", artist = "abba", album = "C", artworkUri = "art://3"),
            ),
        )
        assertEquals(listOf("abba", "Queen"), catalog.artists.map { it.name }, "case-insensitive sort")
        assertEquals(2, catalog.artists.first { it.name == "Queen" }.albumCount)
    }

    @Test
    fun genresBucketNullsLast() {
        val catalog = LibraryCatalog.build(
            listOf(
                track("1", genre = "Rock"),
                track("2", genre = "Ambient"),
                track("3", genre = null),
            ),
        )
        assertEquals(listOf("Ambient", "Rock", null), catalog.genres.map { it.name })
        assertNull(catalog.genres.last().name)
        assertEquals(1, catalog.genres.last().tracks.size)
    }

    @Test
    fun foldersUseTheFullPathAsIdentityAndTheLastSegmentAsLabel() {
        val catalog = LibraryCatalog.build(
            listOf(
                track("1", title = "B", folderPath = "Music/Telegram"),
                track("2", title = "A", folderPath = "Downloads/Telegram"),
                track("3", title = "C", folderPath = null),
            ),
        )

        assertEquals(listOf("Music", "Telegram", "Telegram"), catalog.folders.map { it.name })
        assertEquals(
            listOf("Music", "Downloads/Telegram", "Music/Telegram"),
            catalog.folders.map { it.path },
        )
        assertContentEquals(
            listOf("A"),
            catalog.folders.first { it.path == "Downloads/Telegram" }.tracks.map { it.title },
        )
    }

    @Test
    fun aCollaborationBelongsToEveryCreditedArtist() {
        val catalog = LibraryCatalog.build(
            listOf(
                track(
                    "1",
                    title = "Dirty Harry",
                    artist = "Gorillaz feat. Bootie Brown",
                    artists = listOf("Gorillaz", "Bootie Brown"),
                ),
                track("2", title = "Feel Good Inc", artist = "Gorillaz", artists = listOf("Gorillaz")),
            ),
        )
        val names = catalog.artists.map { it.name }
        assertTrue("Gorillaz" in names, "$names")
        assertTrue("Bootie Brown" in names, "$names")
        assertEquals(
            2,
            catalog.artists.first { it.name == "Gorillaz" }.tracks.size,
            "the collaboration must count for the primary credit too",
        )
    }

    @Test
    fun aSemicolonJoinedDisplayStringIsAListByConvention() {
        val catalog = LibraryCatalog.build(
            listOf(track("1", title = "Dreaming", artist = "William Davies; Edward Nutbrown")),
        )
        val names = catalog.artists.map { it.name }
        assertTrue("William Davies" in names && "Edward Nutbrown" in names, "$names")
    }

    @Test
    fun aCollaborationCreditIsListedUnderEveryArtistItNames() {
        val catalog = LibraryCatalog.build(
            listOf(
                track("1", title = "The Pink Phantom", artist = "Gorillaz, Elton John"),
                track("2", title = "Feel Good Inc", artist = "Gorillaz"),
            ),
            isKnownArtist = { false },
        )
        assertEquals(listOf("Elton John", "Gorillaz"), catalog.artists.map { it.name })
        assertEquals(2, catalog.artists.first { it.name == "Gorillaz" }.tracks.size)
    }

    @Test
    fun aBandTheArtistListKnowsKeepsItsComma() {
        val catalog = LibraryCatalog.build(
            listOf(track("1", title = "Song", artist = "Crosby, Stills & Nash")),
            isKnownArtist = { it == "Crosby, Stills & Nash" },
        )
        assertEquals(listOf("Crosby, Stills & Nash"), catalog.artists.map { it.name })
    }

    @Test
    fun aLoneDisplayStringStaysWholeWithoutTagFacts() {
        val catalog = LibraryCatalog.build(
            listOf(track("1", title = "Song", artist = "Crosby, Stills & Nash")),
        )
        assertEquals(listOf("Crosby, Stills & Nash"), catalog.artists.map { it.name })
    }

    @Test
    fun coverlessAlbumsInRootFoldersOrOnAnotherVolumeStaySeparateFromACoveredNamesake() {
        val rootCatalog = LibraryCatalog.build(
            listOf(
                track("1", title = "a", artist = "Queen", album = "Greatest Hits", artworkUri = "art://q", folderPath = null),
                track("2", title = "b", artist = "ABBA", album = "Greatest Hits", folderPath = null),
            ),
        )
        assertEquals(2, rootCatalog.albums.size, "null root folderPath must not merge unrelated artists' albums")

        val crossVolumeCatalog = LibraryCatalog.build(
            listOf(
                track("1", title = "a", artist = "Queen", album = "Greatest Hits", artworkUri = "art://q", folderPath = "Music/Hits").copy(storageVolume = "external_primary"),
                track("2", title = "b", artist = "ABBA", album = "Greatest Hits", folderPath = "Music/Hits").copy(storageVolume = "abcd-1234"),
            ),
        )
        assertEquals(2, crossVolumeCatalog.albums.size, "same relative folderPath on different storage volumes must stay separate")
    }
}
