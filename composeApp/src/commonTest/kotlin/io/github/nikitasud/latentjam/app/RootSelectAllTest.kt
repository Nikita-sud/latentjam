/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.library.FolderTree
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue

internal class RootSelectAllTest {
    private fun track(id: String) = TrackDescriptor(id = TrackId(id), title = id)
    private fun ids(vararg values: String): Set<TrackId> = values.mapTo(LinkedHashSet(), ::TrackId)

    private val inAlbumA = track("a1")
    private val alsoInAlbumA = track("a2")
    private val inAlbumB = track("b1")
    private val loose = track("no-album")
    private val songs = listOf(loose, inAlbumB, inAlbumA, alsoInAlbumA)
    private val albumTab = listOf(inAlbumA, alsoInAlbumA, inAlbumB)

    @Test
    fun onAlbumsSelectAllTakesTheAlbumsAndNotTheTracksThatHaveNone() {
        val scope = selectAllTracks(StartPage.ALBUMS, songs, albumTab, treeFolder = null)
        assertEquals(ids("a1", "a2", "b1"), toggledAll(emptySet(), scope))
        // Every album selected by hand reads as "all selected", and the next tap clears it.
        assertTrue(allSelected(ids("a1", "a2", "b1"), scope))
        assertEquals(emptySet(), toggledAll(ids("a1", "a2", "b1"), scope))
    }

    @Test
    fun insideAFolderOfTheTreeSelectAllTakesThatFolder() {
        val rock = listOf(inAlbumA, alsoInAlbumA)
        val scope = selectAllTracks(StartPage.FOLDERS, songs, albumTab, treeFolder = rock)
        assertEquals(ids("a1", "a2"), toggledAll(ids("a1"), scope))
        assertFalse(allSelected(ids("a1"), scope))
        // The list view, and the other tabs, show the library.
        assertEquals(songs, selectAllTracks(StartPage.FOLDERS, songs, albumTab, treeFolder = null))
        assertEquals(songs, selectAllTracks(StartPage.TRACKS, songs, albumTab, treeFolder = rock))
        assertEquals(songs, selectAllTracks(StartPage.ARTISTS, songs, albumTab, treeFolder = null))
    }

    @Test
    fun selectAllTakesTheFolderOfItsOwnWindow() {
        fun folder(vararg tracks: TrackDescriptor) = FolderTree.build(tracks.toList(), compareBy { it.id.value }).root
        val rock = folder(inAlbumA, alsoInAlbumA)
        val jazz = folder(inAlbumB)
        val first = Any()
        val second = Any()
        RootSelectAll.show(first, rock)
        RootSelectAll.show(second, jazz)
        assertEquals(rock.allTracks(), RootSelectAll.tracks(first, StartPage.FOLDERS, songs, albumTab))
        RootSelectAll.leave(second, jazz)
        assertEquals(rock.allTracks(), RootSelectAll.tracks(first, StartPage.FOLDERS, songs, albumTab))
        assertEquals(songs, RootSelectAll.tracks(second, StartPage.FOLDERS, songs, albumTab))
        RootSelectAll.leave(first, rock)
    }

    @Test
    fun nothingToSelectIsNeverAllSelected() {
        assertFalse(allSelected(emptySet(), emptyList()))
        assertFalse(allSelected(ids("a1"), emptyList()))
        assertEquals(emptySet(), toggledAll(emptySet(), emptyList()))
    }

    @Test
    fun addingSomethingElseToAPlaylistLeavesTheSelectionAlone() {
        val selected = ids("a1", "a2")
        // The selection itself went to the playlist: it is spent.
        assertEquals(emptySet(), selectionAfterAdding(selected, listOf(TrackId("a2"), TrackId("a1"))))
        // A row of the queue, added from the player over the library: the selection is still there after.
        assertEquals(selected, selectionAfterAdding(selected, listOf(TrackId("b1"))))
        assertEquals(selected, selectionAfterAdding(selected, listOf(TrackId("a1"))))
        assertEquals(emptySet(), selectionAfterAdding(emptySet(), listOf(TrackId("b1"))))
    }

    @Test
    fun aWholeLibraryAddedAtOnceIsAnsweredAtOnce() {
        // A list searched once per selected track froze the tap for a library of tens of thousands.
        val all = (0 until 60_000).map { TrackId("t$it") }
        val started = kotlin.time.TimeSource.Monotonic.markNow()
        assertEquals(emptySet(), selectionAfterAdding(all.toSet(), all.reversed()))
        assertTrue(started.elapsedNow().inWholeMilliseconds < 2_000, "took ${started.elapsedNow()}")
    }
}
