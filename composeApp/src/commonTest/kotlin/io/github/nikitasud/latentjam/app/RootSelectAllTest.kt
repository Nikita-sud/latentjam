/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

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
    fun nothingToSelectIsNeverAllSelected() {
        assertFalse(allSelected(emptySet(), emptyList()))
        assertFalse(allSelected(ids("a1"), emptyList()))
        assertEquals(emptySet(), toggledAll(emptySet(), emptyList()))
    }
}
