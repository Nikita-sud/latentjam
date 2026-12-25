/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.history.DefaultFavorites
import io.github.nikitasud.latentjam.history.FavoritesStore
import io.github.nikitasud.latentjam.history.SmartExclusionStore
import io.github.nikitasud.latentjam.history.SmartExclusions
import io.github.nikitasud.latentjam.library.DefaultPlaylists
import io.github.nikitasud.latentjam.library.PlaylistStore
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.test.runTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue

/** What the listener does to a merged-away copy that still plays, or still stands in the queue. */
@OptIn(ExperimentalCoroutinesApi::class)
internal class MergedCopyActionsTest {
    private class MergeSettings : AppSettings by GenreEnrichmentTest.MemorySettings() {
        private var payload: String? = null
        override fun readDuplicateMergesPayload(): String? = payload
        override fun writeDuplicateMergesPayload(payload: String) { this.payload = payload }
    }

    private class FavoritesMemory : FavoritesStore {
        private var ids = emptyList<String>()
        override suspend fun read(): List<String> = ids
        override suspend fun write(ids: List<String>) { this.ids = ids }
    }

    private class PlaylistMemory : PlaylistStore {
        private var lines = emptyList<String>()
        override suspend fun read(): List<String> = lines
        override suspend fun write(lines: List<String>) { this.lines = lines }
    }

    private class ExclusionMemory : SmartExclusionStore {
        private var lines = emptyList<String>()
        override suspend fun read(): List<String> = lines
        override suspend fun write(lines: List<String>) { this.lines = lines }
    }

    private val settings = MergeSettings()
    private val favorites = DefaultFavorites(FavoritesMemory())
    private val playlists = DefaultPlaylists(PlaylistMemory())
    private val exclusions = SmartExclusions(ExclusionMemory())

    private fun id(name: String) = TrackId(name)
    private fun ids(vararg names: String) = names.map(::TrackId)

    private suspend fun merge(copy: String, into: String) =
        DuplicateMerges.rememberIn(settings, listOf(id(copy) to id(into)))

    private suspend fun unhide(name: String) = DuplicateMerges.forgetShownIn(
        settings, listOf(TrackDescriptor(id = id(name))), hidden = { emptySet() }, gone = { emptySet() },
    )

    /** The heart as the app's player and track menu ask for it, and as the notification does. */
    private suspend fun heartShown(name: String): Boolean {
        val merges = DuplicateMerges.read(settings)
        val shown = merges.survivorOf(id(name)) in favorites.all()
        assertEquals(shown, id(name) in merges.showingHeart(favorites.all()), "the notification shows another heart")
        return shown
    }

    private suspend fun tapHeart(name: String) = favorites.toggle(DuplicateMerges.standingFor(settings, id(name)))

    @Test
    fun aCopyThatPlaysOnShowsAndTogglesTheKeptTracksHeart() = runTest {
        favorites.replace(ids("k", "z"))
        merge("a", into = "k")
        assertTrue(heartShown("a"))

        tapHeart("a")
        assertEquals(ids("z"), favorites.all())
        assertFalse(heartShown("a"))

        tapHeart("a")
        assertEquals(ids("k", "z"), favorites.all())
        assertTrue(heartShown("a"))
    }

    @Test
    fun aHeartFollowsAChainOfMergesAndStopsAtACopyShownAgain() = runTest {
        merge("a", into = "b")
        merge("b", into = "c")
        tapHeart("a")
        assertEquals(ids("c"), favorites.all())
        assertTrue(heartShown("a"))
        assertTrue(heartShown("b"))

        unhide("b")
        assertFalse(heartShown("a"))
        assertFalse(heartShown("b"))
        tapHeart("b")
        assertEquals(ids("b", "c"), favorites.all())

        unhide("a")
        assertFalse(heartShown("a"))
        tapHeart("a")
        assertEquals(ids("a", "b", "c"), favorites.all())
    }

    @Test
    fun aHeartLeftUnderTheCopysOwnIdIsNotTheSongs() = runTest {
        // Written by an earlier version on a copy that played on: Favorites does not list it.
        favorites.replace(ids("a"))
        merge("a", into = "k")
        assertFalse(heartShown("a"))
        assertFalse(heartShown("k"))
    }

    @Test
    fun aQueueAddedToAPlaylistNamesTheKeptTrackOnce() = runTest {
        merge("a", into = "k")
        merge("a2", into = "k")
        playlists.create("Mix", DuplicateMerges.standingFor(settings, ids("a", "x")))
        val id = playlists.all().single().id
        assertEquals(listOf("k", "x"), playlists.all().single().trackIds)

        // Both copies and the kept track in one queue are one song, and the playlist holds it already.
        playlists.addTracks(id, DuplicateMerges.standingFor(settings, ids("a", "y", "a2", "k")))
        assertEquals(listOf("k", "x", "y"), playlists.all().single().trackIds)
    }

    @Test
    fun aListWithoutCopiesIsAddedAsItIs() = runTest {
        merge("a", into = "k")
        assertEquals(ids("x", "k", "x"), DuplicateMerges.standingFor(settings, ids("x", "k", "x")))
    }

    @Test
    fun notInSmartSetOnACopyIsTheKeptTracks() = runTest {
        merge("a", into = "k")
        val target = DuplicateMerges.read(settings).survivorOf(id("a"))
        val exclude = TrackExclusionEdit(exclusions, target) { DuplicateMerges.read(settings) }
        exclude.exclude()
        assertEquals(setOf(id("k")), exclusions.load().trackIds)
        exclude.undoExclude()
        assertEquals(emptySet(), exclusions.load().trackIds)

        exclude.exclude()
        val include = TrackExclusionEdit(exclusions, target) { DuplicateMerges.read(settings) }
        include.include()
        assertEquals(emptySet(), exclusions.load().trackIds)
        include.undoInclude()
        assertEquals(setOf(id("k")), exclusions.load().trackIds)
    }

    @Test
    fun whoeverShowsAHeartHearsOfAMergeAndOfACopyShownAgain() = runTest {
        val merged = async { DuplicateMerges.current(settings).first { it.survivorOf(id("a")) == id("k") } }
        testScheduler.runCurrent()
        merge("a", into = "k")
        merged.await()

        val own = async { DuplicateMerges.current(settings).first { it.survivorOf(id("a")) == id("a") } }
        testScheduler.runCurrent()
        unhide("a")
        own.await()
    }
}
