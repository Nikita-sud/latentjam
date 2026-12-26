/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.compose.runtime.mutableStateMapOf
import io.github.nikitasud.latentjam.library.FolderNode
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId

/**
 * What "Select all" covers on a root tab: what the tab shows. It took every song of the library whatever the
 * tab: on Albums that added the tracks with no album, which have no tile there, and inside a folder of the
 * Folders tree every other folder too. Play, Add, Hide and Delete then acted on tracks the listener never saw
 * selected.
 */
internal object RootSelectAll {
    /**
     * The folder the Folders tree shows in each window (its lifecycle owner), told by the tree while it is composed;
     * none in the list view. Kept here because the tree's place is the page's own, and the bar that holds "Select
     * all" is the app shell's. By window, as a file opened from elsewhere may bring a second one, and "Select all"
     * in the first took the folder open there, or the whole library once it was closed.
     */
    private val treeFolders = mutableStateMapOf<Any, FolderNode>()

    fun show(window: Any, folder: FolderNode) {
        treeFolders[window] = folder
    }

    fun leave(window: Any, folder: FolderNode) {
        if (treeFolders[window] === folder) treeFolders.remove(window)
    }

    fun tracks(
        window: Any,
        tab: StartPage,
        songs: List<TrackDescriptor>,
        albumTabTracks: List<TrackDescriptor>,
    ): List<TrackDescriptor> =
        selectAllTracks(tab, songs, albumTabTracks, if (tab == StartPage.FOLDERS) treeFolders[window]?.allTracks() else null)
}

/** The tracks "Select all" selects on [tab]: see [RootSelectAll]. */
internal fun selectAllTracks(
    tab: StartPage,
    songs: List<TrackDescriptor>,
    albumTabTracks: List<TrackDescriptor>,
    treeFolder: List<TrackDescriptor>?,
): List<TrackDescriptor> = when (tab) {
    StartPage.ALBUMS -> albumTabTracks
    StartPage.FOLDERS -> treeFolder ?: songs
    else -> songs
}

/** Whether [selected] holds all of [scope], which is what turns "Select all" into "Select none". */
internal fun allSelected(selected: Set<TrackId>, scope: List<TrackDescriptor>): Boolean =
    scope.isNotEmpty() && selected.isNotEmpty() && scope.all { it.id in selected }

/** The selection after a tap on "Select all": nothing when all of [scope] was selected, else all of it. */
internal fun toggledAll(selected: Set<TrackId>, scope: List<TrackDescriptor>): Set<TrackId> =
    if (allSelected(selected, scope)) emptySet() else scope.mapTo(LinkedHashSet()) { it.id }

/**
 * The library selection after [added] went to a playlist. It is spent when it is what was added. A track added
 * from somewhere else (a row of the queue, the whole queue saved from the player, a track's own menu) leaves a
 * selection that waits under the player as it was: it used to be cleared whatever had been added.
 */
internal fun selectionAfterAdding(selected: Set<TrackId>, added: Collection<TrackId>): Set<TrackId> =
    // Against a set: "Select all" then "Add to playlist" asks this of a whole library, in the tap's own handler.
    if (selected.isEmpty() || (added.size >= selected.size && added.toHashSet().containsAll(selected))) emptySet() else selected
