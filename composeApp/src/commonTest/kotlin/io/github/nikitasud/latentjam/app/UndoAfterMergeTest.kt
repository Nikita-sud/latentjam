/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.history.DefaultFavorites
import io.github.nikitasud.latentjam.history.DefaultListeningHistory
import io.github.nikitasud.latentjam.history.FavoritesStore
import io.github.nikitasud.latentjam.history.HistoryStore
import io.github.nikitasud.latentjam.library.DefaultPlaylists
import io.github.nikitasud.latentjam.library.PlaylistStore
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlinx.coroutines.test.runTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

/** An Undo bar still open while the duplicate finder merged a song of its edit into another copy. */
internal class UndoAfterMergeTest {
    private class PlaylistMemory : PlaylistStore {
        var lines = emptyList<String>()
        override suspend fun read() = lines
        override suspend fun write(lines: List<String>) { this.lines = lines }
    }

    private class FavoritesMemory : FavoritesStore {
        var ids = emptyList<String>()
        override suspend fun read() = ids
        override suspend fun write(ids: List<String>) { this.ids = ids }
    }

    private class HistoryMemory : HistoryStore {
        private val lines = mutableListOf<String>()
        override suspend fun append(line: String) { lines += line }
        override suspend fun readAll(): List<String> = lines.toList()
        override suspend fun clear() { lines.clear() }
    }

    private val playlists = DefaultPlaylists(PlaylistMemory())
    private val favorites = DefaultFavorites(FavoritesMemory())
    private var mergesPayload: String? = null
    private val merges get() = DuplicateMerges.decode(mergesPayload)

    private fun ids(vararg names: String) = names.map(::TrackId)

    /** The duplicate finder's merge with its default, the copy hidden. */
    private suspend fun merge(copy: String, into: String) {
        val kept = TrackDescriptor(id = TrackId(into), audioUri = "content://media/external/audio/media/$into")
        val going = TrackDescriptor(id = TrackId(copy), audioUri = "content://media/external/audio/media/$copy")
        val group = describeDuplicateGroup(listOf(kept, going), emptyMap(), emptySet(), emptyMap())
        performDuplicateMerge(
            listOf(group to group.copy(kept.id)!!), false, playlists, favorites, DefaultListeningHistory(HistoryMemory()),
            onHideTracks = {},
            onDeleteTracks = { error("must not delete") },
            onDataChanged = {},
            onCopiesMerged = { merged -> mergesPayload = DuplicateMerges.remember(mergesPayload, merged) },
        )
    }

    @Test
    fun aDeletedPlaylistComesBackWithTheKeptCopyInTheOldOnesPlace() = runTest {
        playlists.create("Mix", ids("a", "x", "b"))
        val stored = playlists.all().single().copy(addedTrackIds = listOf("x", "b", "a"))
        playlists.delete(stored.id)
        merge("x", into = "y")

        assertTrue(playlists.restore(stored.withMergedCopies(merges), 0))

        val back = playlists.all().single()
        assertEquals(listOf("a", "y", "b"), back.trackIds)
        assertEquals(listOf("y", "b", "a"), back.addedTrackIds)
    }

    @Test
    fun aDeletedPlaylistThatHeldBothCopiesHoldsTheKeptOneOnce() = runTest {
        playlists.create("Mix", ids("x", "a", "y"))
        val stored = playlists.all().single()
        playlists.delete(stored.id)
        merge("x", into = "y")

        assertTrue(playlists.restore(stored.withMergedCopies(merges), 0))

        val back = playlists.all().single()
        assertEquals(listOf("a", "y"), back.trackIds)
        assertEquals(listOf("a", "y"), back.addedTrackIds)
    }

    @Test
    fun aSongTakenOutOfAPlaylistComesBackAsTheKeptCopy() = runTest {
        playlists.create("Mix", ids("a", "x", "b"))
        val id = playlists.all().single().id
        val change = assertNotNull(playlists.removeTracks(id, ids("x")))
        merge("x", into = "y")

        val restored = assertNotNull(playlists.undoTrackChange(id, change, merges))

        assertEquals(ids("a", "y", "b"), restored.before)
        assertEquals(listOf("a", "y", "b"), playlists.all().single().trackIds)
    }

    @Test
    fun withTheKeptCopyInThePlaylistTheUndoAddsNoSecondRow() = runTest {
        playlists.create("Mix", ids("a", "x", "y"))
        val id = playlists.all().single().id
        val change = assertNotNull(playlists.removeTracks(id, ids("x")))
        merge("x", into = "y")

        assertNotNull(playlists.undoTrackChange(id, change, merges))

        assertEquals(listOf("a", "y"), playlists.all().single().trackIds)
    }

    @Test
    fun aPlaylistChangedSinceIsStillLeftAlone() = runTest {
        playlists.create("Mix", ids("a", "x"))
        val id = playlists.all().single().id
        val change = assertNotNull(playlists.removeTracks(id, ids("x")))
        merge("x", into = "y")
        playlists.addTracks(id, ids("c"))

        assertNull(playlists.undoTrackChange(id, change, merges))

        assertEquals(listOf("a", "c"), playlists.all().single().trackIds)
    }

    @Test
    fun aHeartTakenAwayComesBackOnTheKeptCopy() = runTest {
        favorites.replace(ids("a", "x", "b"))
        val change = favorites.applyBulk(SelectionFavoriteAction.REMOVE, ids("x"))
        merge("x", into = "y")

        assertTrue(favorites.undoBulk(change, change.before.withMergedCopies { merges.survivorOf(it) }))

        assertEquals(ids("a", "y", "b"), favorites.all())
    }

    @Test
    fun aHeartTheKeptCopyAlreadyHasIsNoFailedUndo() = runTest {
        favorites.replace(ids("a", "x", "y"))
        val change = favorites.applyBulk(SelectionFavoriteAction.REMOVE, ids("x"))
        merge("x", into = "y")

        assertTrue(favorites.undoBulk(change, change.before.withMergedCopies { merges.survivorOf(it) }))

        assertEquals(ids("a", "y"), favorites.all())
    }
}
