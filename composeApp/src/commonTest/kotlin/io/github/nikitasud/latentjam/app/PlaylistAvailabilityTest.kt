/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.library.DefaultPlaylists
import io.github.nikitasud.latentjam.library.PlaylistStore
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlinx.coroutines.test.runTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertTrue

class PlaylistAvailabilityTest {

    @Test
    fun anUndeletedPlaylistGoesBackBetweenItsNeighbours() {
        // [B, A, C]: A deleted, then B. Undo A while B is still gone, then undo B.
        assertEquals(0, restoredPlaylistPlace(listOf("C"), place = 1, before = "B", after = "C"))
        assertEquals(0, restoredPlaylistPlace(listOf("A", "C"), place = 0, before = null, after = "A"))
        // The neighbour above decides while it is there, wherever it has moved to.
        assertEquals(3, restoredPlaylistPlace(listOf("X", "C", "B"), place = 1, before = "B", after = "C"))
        // Neither neighbour left: the old row, or the end of a list that got shorter.
        assertEquals(1, restoredPlaylistPlace(listOf("X", "Y"), place = 1, before = "B", after = "C"))
        assertEquals(1, restoredPlaylistPlace(listOf("X"), place = 4, before = "B", after = "C"))
        assertEquals(0, restoredPlaylistPlace(emptyList(), place = -1, before = null, after = null))
    }

    private class PlaylistMemory : PlaylistStore {
        var lines = emptyList<String>()
        override suspend fun read() = lines
        override suspend fun write(lines: List<String>) { this.lines = lines }
    }

    /** A device holding [onDevice]; it records every set of ids it is asked about. */
    private class Device(vararg onDevice: String) {
        val present = onDevice.mapTo(HashSet(), ::TrackId)
        val asked = mutableListOf<Set<TrackId>>()
        suspend fun missing(ids: Collection<TrackId>): Set<TrackId> {
            asked += ids.toSet()
            return ids.filterTo(LinkedHashSet()) { it !in present }
        }
    }

    private fun ids(vararg values: String) = values.map(::TrackId)

    private fun library(vararg visible: String, authoritative: Boolean = true) = AutomaticIndexingRequest(
        tracks = visible.map { TrackDescriptor(id = TrackId(it)) },
        librarySnapshotAuthoritative = authoritative,
    )

    @Test
    fun onlyEntriesTheDeviceProvesGoneAreUnavailable() = runTest {
        // "hidden" is on the device but not in the visible library: hidden, or in a disabled source.
        val device = Device("1", "2", "hidden")

        val unavailable = unavailablePlaylistEntries(
            members = listOf("1", "gone-a", "2", "hidden", "gone-b"),
            library = library("1", "2"),
            missing = device::missing,
        )

        assertEquals(ids("gone-a", "gone-b"), unavailable.toList())
    }

    @Test
    fun onlyEntriesTheVisibleLibraryLacksAreAskedAbout() = runTest {
        val device = Device("1", "2")

        unavailablePlaylistEntries(listOf("1", "gone", "2"), library("1", "2"), device::missing)
        unavailablePlaylistEntries(listOf("1", "2"), library("1", "2"), device::missing)

        assertEquals(listOf(setOf(TrackId("gone"))), device.asked)
    }

    @Test
    fun aLibraryThatCannotVouchForItselfOffersNothing() = runTest {
        val device = Device("1")

        val partial = unavailablePlaylistEntries(
            listOf("1", "gone"), library("1", authoritative = false), device::missing,
        )
        // A complete scan that found nothing: a provider glitch looks exactly like this.
        val empty = unavailablePlaylistEntries(listOf("1", "gone"), library(), device::missing)

        assertTrue(partial.isEmpty())
        assertTrue(empty.isEmpty())
        assertTrue(device.asked.isEmpty())
    }

    @Test
    fun whatTheDeviceReportsBeyondThePlaylistIsIgnored() = runTest {
        val unavailable = unavailablePlaylistEntries(listOf("1", "gone"), library("1")) {
            setOf(TrackId("gone"), TrackId("unrelated"))
        }

        assertEquals(setOf(TrackId("gone")), unavailable)
    }

    @Test
    fun removalForgetsWhatIsStillGoneAndUndoRestoresTheExactOrder() = runTest {
        val playlists = DefaultPlaylists(PlaylistMemory())
        val playlist = playlists.create("Anime", ids("1", "gone-a", "2", "back", "3"))
        // The notice named two entries; one of them came back before the tap.
        val device = Device("1", "2", "3", "back")

        val change = removeUnavailablePlaylistEntries(
            playlists, playlist.id, shown = setOf(TrackId("gone-a"), TrackId("back")),
            library = library("1", "2", "3"), missing = device::missing,
        )

        assertEquals(ids("1", "gone-a", "2", "back", "3"), change?.before)
        assertEquals(ids("1", "2", "back", "3"), change?.after)
        assertEquals(listOf("1", "2", "back", "3"), playlists.all().single().trackIds)

        val applied = checkNotNull(change)
        assertTrue(playlists.restoreTracksIfUnchanged(playlist.id, applied))
        assertEquals(listOf("1", "gone-a", "2", "back", "3"), playlists.all().single().trackIds)
    }

    @Test
    fun removalLeavesEntriesTheListenerWasNotToldAbout() = runTest {
        val playlists = DefaultPlaylists(PlaylistMemory())
        val playlist = playlists.create("Gym", ids("1", "gone-a", "gone-b"))

        val change = removeUnavailablePlaylistEntries(
            playlists, playlist.id, shown = setOf(TrackId("gone-a")),
            library = library("1"), missing = Device("1")::missing,
        )

        assertEquals(ids("1", "gone-b"), change?.after)
    }

    @Test
    fun removalChangesNothingWhenEveryEntryCameBack() = runTest {
        val playlists = DefaultPlaylists(PlaylistMemory())
        val playlist = playlists.create("Dance", ids("1", "card"))

        val change = removeUnavailablePlaylistEntries(
            playlists, playlist.id, shown = setOf(TrackId("card")),
            library = library("1"), missing = Device("1", "card")::missing,
        )

        assertNull(change)
        assertEquals(listOf("1", "card"), playlists.all().single().trackIds)
    }

    @Test
    fun removalChangesNothingWhileTheLibraryCannotVouchForItself() = runTest {
        val playlists = DefaultPlaylists(PlaylistMemory())
        val playlist = playlists.create("Think", ids("1", "gone"))
        val device = Device("1")

        val partial = removeUnavailablePlaylistEntries(
            playlists, playlist.id, setOf(TrackId("gone")), library("1", authoritative = false), device::missing,
        )
        val empty = removeUnavailablePlaylistEntries(
            playlists, playlist.id, setOf(TrackId("gone")), library(), device::missing,
        )

        assertNull(partial)
        assertNull(empty)
        assertEquals(listOf("1", "gone"), playlists.all().single().trackIds)
    }

    @Test
    fun undoAfterANewerEditOfThePlaylistIsRefused() = runTest {
        val playlists = DefaultPlaylists(PlaylistMemory())
        val playlist = playlists.create("JoJo", ids("1", "gone"))
        val change = checkNotNull(
            removeUnavailablePlaylistEntries(
                playlists, playlist.id, setOf(TrackId("gone")), library("1", "2"), Device("1", "2")::missing,
            ),
        )

        playlists.addTracks(playlist.id, ids("2"))

        assertFalse(playlists.restoreTracksIfUnchanged(playlist.id, change))
        assertEquals(listOf("1", "2"), playlists.all().single().trackIds)
    }

    @Test
    fun removalFromAPlaylistThatIsGoneChangesNothing() = runTest {
        val playlists = DefaultPlaylists(PlaylistMemory())

        val change = removeUnavailablePlaylistEntries(
            playlists, "deleted", setOf(TrackId("gone")), library("1"), Device("1")::missing,
        )

        assertNull(change)
    }

    /** The library lists the import; the playlist was given the Music song it is a copy of. */
    private val import = TrackDescriptor(TrackId("Song.mp3"), title = "Song")
    private val music = TrackDescriptor(TrackId("ios-media:1"), title = "Song")
    private val shadowing = AutomaticIndexingRequest(listOf(import), true, setOf(music.id), listOf(music))

    @Test
    fun aPlaylistResolvesTheSongAListedCopyStandsInForUnderItsOwnId() {
        val rows = mapOf(import.id to import).withShadowed(shadowing.shadowed)
        assertEquals(listOf(music), listOf("ios-media:1", "gone").mapNotNull { rows[TrackId(it)] })
        assertEquals(import, rows[import.id])
        // The import removed: the song is listed itself, and the same id finds it.
        assertEquals(music, mapOf(music.id to music).withShadowed(emptyList())[music.id])
    }

    @Test
    fun anOpenPageFollowsASongWhoseFileWasMoved() {
        val before = TrackDescriptor(TrackId("1"), title = "Song", audioUri = "content://10", artworkUri = "content://10")
        val after = before.copy(audioUri = "content://20", artworkUri = "content://20")
        val other = TrackDescriptor(TrackId("2"), title = "Other")
        val page = CollectionSelection(
            title = "Album", subtitle = "", artworkUri = "content://10", tracks = listOf(before, other),
            sections = listOf(CollectionSection("Disc 1", listOf(before)), CollectionSection("Disc 2", listOf(other))), routeId = "album:x",
        )
        val shown = page.stillShownIn(AutomaticIndexingRequest(listOf(after, other), true))
        assertEquals(listOf(after, other), shown?.tracks)
        assertEquals(listOf(after), shown?.sections?.first()?.tracks)
        assertEquals("content://20", shown?.artworkUri)
        // Nothing changed: the page is the same, and is not shown anew.
        assertEquals(page, page.stillShownIn(AutomaticIndexingRequest(listOf(before, other), true)))
    }

    @Test
    fun aLibraryRefreshKeepsTheShadowedSongOnAnOpenPlaylistAndFavoritesOnly() {
        val page = CollectionSelection(title = "Mix", subtitle = "", artworkUri = null, tracks = listOf(music))
        assertEquals(listOf(music), page.copy(playlistId = "p").stillShownIn(shadowing)?.tracks)
        assertEquals(listOf(music), page.copy(routeId = FAVORITES_ROUTE_ID).stillShownIn(shadowing)?.tracks)
        assertNull(page.copy(routeId = "album:x").stillShownIn(shadowing))
    }
}
