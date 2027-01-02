/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.library.LibraryCatalog
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertNull

internal class CollectionRailTest {

    private fun track(id: String, title: String, artwork: String? = "cover:$id") =
        TrackDescriptor(id = TrackId(id), title = title, artworkUri = artwork)

    @Test
    fun titleRailOffsetsAnchorsPastTheActionsRow() {
        val selection = CollectionSelection(
            title = "Album",
            subtitle = null,
            artworkUri = null,
            tracks = listOf(
                track("a", "Alpha"),
                track("b1", "Beta"),
                track("b2", "Bravo"),
            ),
            railMode = CollectionRailMode.TRACK_TITLES,
            routeId = "album:test",
        )

        val presentation = collectionRailPresentation(selection)

        assertContentEquals(listOf("A", "B"), presentation.rail.buckets)
        assertContentEquals(listOf(1, 2), presentation.rail.startIndexes)
        assertEquals(4, presentation.artworkKeys.size)
        assertEquals(null, presentation.artworkKeys.first())
        assertEquals(ArtworkLoadKey("album:test:2:b2", "cover:b2"), presentation.artworkKeys.last())
    }

    @Test
    fun sectionRailTargetsHeadersWithActionsAndPriorTracksAccountedFor() {
        val alpha = CollectionSection("Alpha", listOf(track("a1", "One"), track("a2", "Two")))
        val beta = CollectionSection("Beta", listOf(track("b", "Three")))
        val selection = CollectionSelection(
            title = "Artist",
            subtitle = null,
            artworkUri = null,
            tracks = alpha.tracks + beta.tracks,
            sections = listOf(alpha, beta),
            railMode = CollectionRailMode.SECTION_TITLES,
            routeId = "artist:test",
        )

        val presentation = collectionRailPresentation(selection)

        assertContentEquals(listOf("A", "B"), presentation.rail.buckets)
        // actions@0, A header@1, A tracks@2..3, B header@4
        assertContentEquals(listOf(1, 4), presentation.rail.startIndexes)
        assertEquals(6, presentation.artworkKeys.size)
        assertNull(presentation.artworkKeys[1])
        assertEquals(ArtworkLoadKey("artist:test:1:a2", "cover:a2"), presentation.artworkKeys[3])
        assertNull(presentation.artworkKeys[4])
        assertEquals(ArtworkLoadKey("artist:test:2:b", "cover:b"), presentation.artworkKeys[5])
    }

    @Test
    fun aSectionRailReadsOnlyTheRequestedCoversEvenWhenTwoHeadersShareALetter() {
        val reads = mutableListOf<Int>()
        val tracks = object : AbstractList<TrackDescriptor>() {
            override val size = 10_000
            override fun get(index: Int): TrackDescriptor {
                reads += index
                return track("$index", "Song", if (index == 5000) null else "cover:$index")
            }
        }
        val selection = CollectionSelection(
            title = "Artist", subtitle = null, artworkUri = null, tracks = tracks,
            sections = listOf(
                CollectionSection("Alpha", tracks.subList(0, 100)),
                CollectionSection("Amber", tracks.subList(100, 5000)),
                CollectionSection("Bravo", tracks.subList(5000, 10_000)),
            ),
            railMode = CollectionRailMode.SECTION_TITLES,
            routeId = "artist:many",
        )
        val presentation = collectionRailPresentation(selection)
        assertEquals(listOf(1, 5003), presentation.rail.startIndexes)
        assertEquals(10_004, presentation.artworkKeys.size)
        assertNull(presentation.artworkKeys[102])
        assertEquals(emptyList(), reads)
        assertNull(presentation.artworkKeys[5004])
        assertEquals(ArtworkLoadKey("artist:many:9999:9999", "cover:9999"), presentation.artworkKeys.last())
        assertEquals(listOf(5000, 9999), reads)
    }

    @Test
    fun aReleaseOrderStopsCheckingAfterTheFirstUnsortedPair() {
        val tracks = object : AbstractList<TrackDescriptor>() {
            override val size = 10_000
            override fun get(index: Int): TrackDescriptor = when (index) {
                0 -> track("z", "Zulu")
                1 -> track("a", "Alpha")
                else -> error("The rest of the folder cannot restore title order")
            }
        }
        assertEquals(CollectionRailMode.NONE, trackRailModeFor(tracks))
    }

    @Test
    fun unknownSectionKeepsQuestionMarkRailBucketAfterLocalization() {
        val known = CollectionSection("Zulu", listOf(track("z", "One")))
        val unknown = CollectionSection(
            title = "Unknown album",
            tracks = listOf(track("u", "Two")),
            railTitle = null,
        )
        val selection = CollectionSelection(
            title = "Artist",
            subtitle = null,
            artworkUri = null,
            tracks = known.tracks + unknown.tracks,
            sections = listOf(known, unknown),
            railMode = CollectionRailMode.SECTION_TITLES,
            routeId = "artist:unknown",
        )

        val presentation = collectionRailPresentation(selection)

        assertContentEquals(listOf("Z", "?"), presentation.rail.buckets)
        assertContentEquals(listOf(1, 3), presentation.rail.startIndexes)
    }

    @Test
    fun reconciliationKeepsFlatQueueAndSectionsInLockstep() {
        val alpha = CollectionSection("Alpha", listOf(track("a1", "One"), track("a2", "Two")))
        val beta = CollectionSection("Beta", listOf(track("b", "Three")))
        val selection = CollectionSelection(
            title = "Artist",
            subtitle = null,
            artworkUri = null,
            tracks = alpha.tracks + beta.tracks,
            sections = listOf(alpha, beta),
            railMode = CollectionRailMode.SECTION_TITLES,
            routeId = "artist:reconcile",
        )

        val twoSections = selection.filterTracksForCollection { it.id.value != "a2" }!!
        assertContentEquals(listOf("a1", "b"), twoSections.tracks.map { it.id.value })
        assertContentEquals(
            twoSections.tracks,
            twoSections.sections.orEmpty().flatMap { it.tracks },
        )
        assertEquals(CollectionRailMode.SECTION_TITLES, twoSections.railMode)

        val collapsed = selection.filterTracksForCollection { it.id.value == "b" }!!
        assertNull(collapsed.sections)
        assertContentEquals(listOf("b"), collapsed.tracks.map { it.id.value })
        assertEquals(CollectionRailMode.TRACK_TITLES, collapsed.railMode)
        assertNull(selection.filterTracksForCollection { false })
    }

    @Test
    fun anEmptyPlaylistPageSurvivesALibraryRefresh() {
        // A new playlist (or one pinned to the home screen before any track was added) opens empty;
        // the library refresh that follows a cold start must not close it.
        val empty = CollectionSelection(
            title = "Road trip",
            subtitle = null,
            artworkUri = null,
            tracks = emptyList(),
            playlistId = "pl-1",
        )
        assertEquals(empty, empty.filterTracksForCollection { false })
    }

    @Test
    fun aPlaylistPageThatLosesItsLastTrackStaysOpenAndEmpty() {
        // Its card pulled out, or its only track hidden: the playlist is still there, and its empty page is the one
        // that says how many of its tracks are not on this device. An album with nothing left has no page.
        val playlist = CollectionSelection(
            title = "Road trip",
            subtitle = null,
            artworkUri = null,
            tracks = listOf(track("a", "Alpha")),
            playlistId = "pl-1",
        )
        val emptied = playlist.filterTracksForCollection { false }
        assertEquals(playlist.copy(tracks = emptyList()), emptied)
    }

    @Test
    fun aFolderTreePageKeepsItsPathWhenItsTracksAreCountedAgain() {
        // "Music/Rock • 12 tracks" became "11 tracks" when one of its tracks was hidden: the path line was lost.
        assertEquals("Music/Rock • 11 tracks", recountedFolderSubtitle("Music/Rock • 12 tracks", "11 tracks"))
        // The card's root has no path, and a path may hold the separator itself.
        assertEquals("11 tracks", recountedFolderSubtitle("12 tracks", "11 tracks"))
        assertEquals("A • B • 1 track", recountedFolderSubtitle("A • B • 2 tracks", "1 track"))
        assertEquals("1 track", recountedFolderSubtitle(null, "1 track"))
    }

    @Test
    fun aFolderPageListsItsTracksInFolderOrder() {
        fun numbered(id: String, title: String, number: Int) =
            TrackDescriptor(id = TrackId(id), title = title, trackNumber = number)
        val album = listOf(numbered("1", "Come Together", 1), numbered("2", "Something", 2), numbered("3", "Because", 3))
        // The folder as the catalog hands it over is in folder order already; the page sorted it A to Z again.
        val page = folderPageTracks(album.reversed(), byDate = false, order = LibraryCatalog.FOLDER_TRACK_ORDER)
        assertContentEquals(listOf("1", "2", "3"), page.first.map { it.id.value })
        assertEquals(CollectionRailMode.NONE, page.second)
        // Loose files with no numbers come out by file name, as the tree lists them. The letter rail is kept
        // where the titles are in order that way, and dropped where the file names lead elsewhere.
        fun file(id: String, title: String, name: String) = TrackDescriptor(id = TrackId(id), title = title, fileName = name)
        val named = listOf(file("b", "Beta", "02 beta.mp3"), file("a", "Alpha", "01 alpha.mp3"))
        val namedPage = folderPageTracks(named, byDate = false, order = LibraryCatalog.FOLDER_TRACK_ORDER)
        assertContentEquals(listOf("a", "b"), namedPage.first.map { it.id.value })
        assertEquals(CollectionRailMode.TRACK_TITLES, namedPage.second)
        val downloads = listOf(file("z", "Alpha", "Zed - Alpha.mp3"), file("y", "Beta", "Abba - Beta.mp3"))
        val downloadsPage = folderPageTracks(downloads, byDate = false, order = LibraryCatalog.FOLDER_TRACK_ORDER)
        assertContentEquals(listOf("y", "z"), downloadsPage.first.map { it.id.value })
        assertEquals(CollectionRailMode.NONE, downloadsPage.second)
    }

    @Test
    fun titlesInNaturalOrderKeepTheLetterRail() {
        // An album nobody numbered is in natural order since its titles count their numbers ("Chapter 2" before
        // "Chapter 10"); the rail's test knew plain key order only and took the rail away from such a page.
        assertEquals(
            CollectionRailMode.TRACK_TITLES,
            trackRailModeFor(listOf(track("a", "7 Rings"), track("b", "99 Luftballons"), track("c", "1979"))),
        )
        assertEquals(
            CollectionRailMode.TRACK_TITLES,
            trackRailModeFor(listOf(track("a", "Chapter 2"), track("b", "Chapter 10"), track("c", "Dawn"))),
        )
        // Plain key order, which a playlist sorted by title uses, is still an order.
        assertEquals(
            CollectionRailMode.TRACK_TITLES,
            trackRailModeFor(listOf(track("a", "Chapter 10"), track("b", "Chapter 2"), track("c", "Dawn"))),
        )
        assertEquals(CollectionRailMode.NONE, trackRailModeFor(listOf(track("a", "Zebra"), track("b", "Apple"))))
    }

    @Test
    fun anArtistPageLeftWithOneNumberedAlbumGetsNoTitleRail() {
        fun numbered(id: String, title: String, number: Int) =
            TrackDescriptor(id = TrackId(id), title = title, artworkUri = "cover:$id", trackNumber = number)
        // Release order, as the artist page lays an album out: P, B, V is no alphabet.
        val album = CollectionSection(
            "Evil Empire",
            listOf(numbered("p", "People of the Sun", 1), numbered("b", "Bulls on Parade", 2), numbered("v", "Vietnow", 3)),
        )
        val single = CollectionSection("Singles", listOf(track("s", "Sleep Now in the Fire")))
        val selection = CollectionSelection(
            title = "Rage Against the Machine",
            subtitle = null,
            artworkUri = null,
            tracks = album.tracks + single.tracks,
            sections = listOf(album, single),
            railMode = CollectionRailMode.SECTION_TITLES,
            routeId = "artist:ratm",
        )

        val collapsed = selection.filterTracksForCollection { it.id.value != "s" }!!

        assertEquals(CollectionRailMode.NONE, collapsed.railMode)
    }

    @Test
    fun anArtistPageLeftWithAnUnnumberedTwoDiscAlbumGetsNoTitleRail() {
        fun onDisc(id: String, title: String, disc: Int) =
            TrackDescriptor(id = TrackId(id), title = title, artworkUri = "cover:$id", discNumber = disc)
        // Disc by disc, each alphabetical: Y, Z, then A again.
        val album = CollectionSection(
            "Double",
            listOf(onDisc("y", "Yellow", 1), onDisc("z", "Zero", 1), onDisc("a", "Amber", 2)),
        )
        val single = CollectionSection("Singles", listOf(track("s", "Solo")))
        val selection = CollectionSelection(
            title = "Artist",
            subtitle = null,
            artworkUri = null,
            tracks = album.tracks + single.tracks,
            sections = listOf(album, single),
            railMode = CollectionRailMode.SECTION_TITLES,
            routeId = "artist:double",
        )

        val collapsed = selection.filterTracksForCollection { it.id.value != "s" }!!

        assertEquals(CollectionRailMode.NONE, collapsed.railMode)
    }

    @Test
    fun manualCollectionOrderNeverGetsAnImplicitAlphabetRail() {
        val presentation = collectionRailPresentation(
            CollectionSelection(
                title = "Playlist",
                subtitle = null,
                artworkUri = null,
                tracks = listOf(track("z", "Zulu"), track("a", "Alpha")),
            ),
        )

        assertEquals(emptyList(), presentation.rail.buckets)
        assertEquals(emptyList(), presentation.artworkKeys)
    }
}
