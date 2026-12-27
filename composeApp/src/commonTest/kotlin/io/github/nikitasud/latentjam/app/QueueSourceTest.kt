/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.library.AlbumGroup
import io.github.nikitasud.latentjam.library.ArtistGroup
import io.github.nikitasud.latentjam.library.AutoPlaylistKind
import io.github.nikitasud.latentjam.library.Playlist
import io.github.nikitasud.latentjam.library.FolderGroup
import io.github.nikitasud.latentjam.library.GenreGroup
import io.github.nikitasud.latentjam.library.LibraryCatalog
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull

internal class QueueSourceTest {
    private val firstAlbum = AlbumGroup("first", "Shared", "One", null, emptyList())
    private val secondAlbum = AlbumGroup("second", "Shared", "Two", null, emptyList())
    private val artist = ArtistGroup("Shared", emptyList(), 1)
    private val genre = GenreGroup("Shared", emptyList())
    private val firstFolder = FolderGroup("/first/Shared", "Shared", emptyList())
    private val secondFolder = FolderGroup("/second/Shared", "Shared", emptyList())
    private val catalog = LibraryCatalog(
        emptyList(), listOf(firstAlbum, secondAlbum), listOf(artist), listOf(genre),
        listOf(firstFolder, secondFolder),
    )

    private fun source(route: String, title: String = "Shared") = CollectionSelection(
        title, null, null, emptyList(), routeId = route,
    ).queueSource()

    @Test
    fun aSearchQueryIsSavedWithTheSessionOnlyWhileSearchesAreRemembered() {
        val search = QueueSource(QueueSourceKind.SEARCH, "late night jazz")
        assertEquals("late night jazz", search.savedName(rememberSearches = true))
        assertNull(search.savedName(rememberSearches = false))
        // A title from the library is no search: it is kept either way.
        val playlist = QueueSource(QueueSourceKind.COLLECTION, "Road trip", "pl-1")
        assertEquals("Road trip", playlist.savedName(rememberSearches = false))
        assertNull(QueueSource(QueueSourceKind.TRACKS).savedName(rememberSearches = true))
    }

    @Test
    fun sameNamedAlbumsAndFoldersOpenTheOriginalIdentity() {
        assertEquals(QueueSourceGroup.Album(secondAlbum), source("album:second").resolveGroup(catalog))
        assertEquals(
            QueueSourceGroup.Folder(secondFolder),
            source("folder:/second/Shared").resolveGroup(catalog),
        )
    }

    @Test
    fun aSavedAlbumSourceFromBeforeTheSpacesChangeStillOpensItsAlbum() {
        val tracks = listOf(
            TrackDescriptor(TrackId("1"), title = "Come Together", artist = "The Beatles", album = "Abbey\u00A0Road"),
            TrackDescriptor(TrackId("2"), title = "Something", artist = "The Beatles", album = "Abbey Road"),
        )
        val built = LibraryCatalog.build(tracks)
        val album = built.albums.single()
        // The session as 0.9.8 saved it on iOS, whose `\s` left the no-break space in the key.
        val saved = QueueSource(QueueSourceKind.LIBRARY_GROUP, "Abbey Road", "album:album:v2:10:abbey\u00A0road:artist:11:the beatles")
        assertEquals(QueueSourceGroup.Album(album), saved.resolveGroup(built))
        assertEquals(QueueSourceGroup.Album(album), source("album:${album.key}").resolveGroup(built))
    }

    @Test
    fun matchingNamesAcrossDifferentKindsDoNotRedirectToAnAlbum() {
        assertEquals(QueueSourceGroup.Artist(artist), source("artist:Shared").resolveGroup(catalog))
        assertEquals(QueueSourceGroup.Genre(genre), source("genre:Shared").resolveGroup(catalog))
    }

    @Test
    fun sourceStillResolvesWhenItsDisplayLabelChanges() {
        assertEquals(
            QueueSourceGroup.Album(secondAlbum),
            source("album:second", "Translated label").resolveGroup(catalog),
        )
    }

    @Test
    fun unknownMetadataGroupsUseTheirStableRouteInsteadOfLocalizedTitles() {
        val unknown = ArtistGroup(null, emptyList(), 1)
        assertEquals(
            QueueSourceGroup.Artist(unknown),
            source("artist:", "Unknown artist").resolveGroup(catalog.copy(artists = listOf(unknown))),
        )
    }

    @Test
    fun deletedAndLegacySourcesFallBackToTheQueue() {
        assertNull(source("album:deleted").resolveGroup(catalog))
        assertNull(QueueSource(QueueSourceKind.COLLECTION, "Shared").resolveGroup(catalog))
        assertNull(QueueSource(QueueSourceKind.COLLECTION, "Shared", "deleted-playlist").resolveGroup(catalog))
        assertNull(source("album:second").resolveGroup(null))
        assertNull(QueueSource(QueueSourceKind.LIBRARY_GROUP, "Shared").resolveGroup(catalog))
    }

    @Test
    fun autoPlaylistsNeverResolveThroughTheirDisplayName() {
        assertNull(source("auto:MOST_PLAYED").resolveGroup(catalog))
    }

    @Test
    fun autoPlaylistsKeepTheirKindAsTheStableIdentity() {
        val source = source("auto:MOST_PLAYED", "Most played")
        assertEquals(QueueSourceKind.LIBRARY_GROUP, source.kind)
        assertEquals(AutoPlaylistKind.MOST_PLAYED, source.autoPlaylistKind())
        assertNull(source("auto:UNKNOWN").autoPlaylistKind())
        // A queue saved by 0.9.2 from a list the Playlists page no longer has restores without a kind.
        assertNull(source("auto:NEVER_PLAYED").autoPlaylistKind())
        assertNull(source("auto:REDISCOVER").autoPlaylistKind())
        assertNull(source("album:second").autoPlaylistKind())
        assertNull(QueueSource(QueueSourceKind.COLLECTION, "Shared").autoPlaylistKind())
    }

    @Test
    fun playlistReferencesRetainTheirExistingPersistenceFormat() {
        val selection = CollectionSelection("Shared", null, null, emptyList(), playlistId = "saved-id")
        assertEquals(QueueSource(QueueSourceKind.COLLECTION, "Shared", "saved-id"), selection.queueSource())
    }

    @Test
    fun theListeningLogNamesAParentByKindAndIdentityNeverByTitle() {
        val playlist = CollectionSelection("Road trip", null, null, emptyList(), playlistId = "saved-id")
        assertEquals("playlist:saved-id", playlist.queueSource().parentCollectionId())
        assertEquals("album:second", source("album:second", "Translated label").parentCollectionId())
        assertEquals("folder:/second/Shared", source("folder:/second/Shared").parentCollectionId())
        assertEquals("auto:MOST_PLAYED", source("auto:MOST_PLAYED", "Most played").parentCollectionId())
    }

    @Test
    fun sourcesWithoutAStableIdentityHaveNoParent() {
        // A journey or map region collection is named, but nothing durable identifies it.
        assertNull(source("world:track-7", "Around this song").parentCollectionId())
        assertNull(QueueSource(QueueSourceKind.MAP, "Evening").parentCollectionId())
        assertNull(QueueSource(QueueSourceKind.SEARCH, "query").parentCollectionId())
        assertNull(QueueSource(QueueSourceKind.TRACKS).parentCollectionId())
        // For You has no reference yet one identity: SMART's personal evidence tells its suggestions by it.
        assertEquals("foryou", QueueSource(QueueSourceKind.FOR_YOU).parentCollectionId())
        assertEquals("foryou", QueueSource(QueueSourceKind.FOR_YOU, "For You", "ignored").parentCollectionId())
        assertNull(QueueSource(QueueSourceKind.COLLECTION, "Shared", reference = "").parentCollectionId())
    }

    @Test
    fun aResumedSessionSaysWhatItsQueueWasStartedFrom() {
        fun saved(kind: String?) = ResumePlayback(
            trackId = "7", shuffleMode = "OFF", positionMs = 0,
            sourceKind = kind, sourceName = "Road trip", sourceReference = "pl-1",
        )

        assertEquals(QueueSource(QueueSourceKind.COLLECTION, "Road trip", "pl-1"), saved("COLLECTION").savedQueueSource(rememberSearches = true))
        // A kind from another build, or none saved at all, is simply unknown.
        assertNull(saved("RADIO").savedQueueSource(rememberSearches = true))
        assertNull(saved(null).savedQueueSource(rememberSearches = true))
    }

    @Test
    fun aStoredSearchQueryIsNotBroughtBackWhileSearchesAreNotRemembered() {
        fun saved(kind: QueueSourceKind) = ResumePlayback(
            trackId = "7", shuffleMode = "OFF", positionMs = 0, sourceKind = kind.name, sourceName = "late night jazz",
        )

        // The queue still counts as one from Search; only the words are gone.
        assertEquals(QueueSource(QueueSourceKind.SEARCH), saved(QueueSourceKind.SEARCH).savedQueueSource(rememberSearches = false))
        assertEquals(
            QueueSource(QueueSourceKind.SEARCH, "late night jazz"),
            saved(QueueSourceKind.SEARCH).savedQueueSource(rememberSearches = true),
        )
        assertEquals(
            QueueSource(QueueSourceKind.COLLECTION, "late night jazz"),
            saved(QueueSourceKind.COLLECTION).savedQueueSource(rememberSearches = false),
        )
    }

    @Test
    fun aPlaylistPageIsNotOpenedBeforeTheCatalogIsBuiltFromTheCurrentLibrary() {
        val library = listOf(io.github.nikitasud.latentjam.smart.TrackDescriptor(id = io.github.nikitasud.latentjam.smart.TrackId("1")))
        val olderLibrary = library.toList()
        // The playlists are read before the library, and the library is published before its catalog.
        kotlin.test.assertFalse(playlistPageResolvable(tracks = null, catalog = null, catalogSource = null))
        kotlin.test.assertFalse(playlistPageResolvable(tracks = library, catalog = null, catalogSource = null))
        // After a rescan the catalog is still the older library's for a moment.
        kotlin.test.assertFalse(playlistPageResolvable(tracks = library, catalog = catalog, catalogSource = olderLibrary))
        kotlin.test.assertTrue(playlistPageResolvable(tracks = library, catalog = catalog, catalogSource = library))
    }

    @Test
    fun aQueueStartedFromAPlaylistFollowsItsNewName() {
        val fromGym = QueueSource(QueueSourceKind.COLLECTION, "Gym", "playlist-1")
        assertEquals(QueueSource(QueueSourceKind.COLLECTION, "Run", "playlist-1"), fromGym.afterPlaylistRename("playlist-1", "Run"))
        // Another playlist's rename, or a source that is no playlist, changes nothing, even with the same name.
        assertEquals(fromGym, fromGym.afterPlaylistRename("playlist-2", "Run"))
        val album = QueueSource(QueueSourceKind.LIBRARY_GROUP, "Gym", "album:gym")
        assertEquals(album, album.afterPlaylistRename("album:gym", "Run"))
        val search = QueueSource(QueueSourceKind.SEARCH, "Gym")
        assertEquals(search, search.afterPlaylistRename("playlist-1", "Run"))
    }

    @Test
    fun aQueueFollowsTheNameItsPlaylistGotOnAnotherDevice() {
        val fromGym = QueueSource(QueueSourceKind.COLLECTION, "Gym", "p1")
        val lists = listOf(Playlist("p2", "Gym", emptyList(), 0L), Playlist("p1", "Legs", emptyList(), 0L))
        assertEquals("Legs", fromGym.following(lists).name)
        assertEquals(fromGym, fromGym.following(lists.take(1)))
        val album = QueueSource(QueueSourceKind.LIBRARY_GROUP, "Gym", "p1")
        assertEquals(album, album.following(lists))
    }

    @Test
    fun aSavedArtistOrGenreOpensInWhicheverSpellingTheLibraryShowsIt() {
        val built = LibraryCatalog.build(
            listOf(
                TrackDescriptor(TrackId("1"), title = "Halo", artist = "Beyonc\u00E9", genre = "\u00C9lectro"),
                TrackDescriptor(TrackId("2"), title = "Irreplaceable", artist = "Beyonce\u0301", genre = "E\u0301lectro"),
            ),
        )
        assertEquals(QueueSourceGroup.Artist(built.artists.single()), source("artist:Beyonce\u0301").resolveGroup(built))
        assertEquals(QueueSourceGroup.Genre(built.genres.single()), source("genre:E\u0301lectro").resolveGroup(built))
        assertNull(source("artist:Beyonce").resolveGroup(built))
        assertEquals(built.artists.single(), refreshedArtist(built, setOf(TrackId("2")), "Beyonce\u0301"))
    }
}
