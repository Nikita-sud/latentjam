/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.history.DefaultFavorites
import io.github.nikitasud.latentjam.history.Favorites
import io.github.nikitasud.latentjam.history.FavoritesStore
import io.github.nikitasud.latentjam.history.DefaultListeningHistory
import io.github.nikitasud.latentjam.history.HistoryStore
import io.github.nikitasud.latentjam.history.ListenEvent
import io.github.nikitasud.latentjam.library.DefaultPlaylists
import io.github.nikitasud.latentjam.library.PlaylistStore
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.cancel
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.launch
import kotlinx.coroutines.yield
import kotlinx.coroutines.test.runTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertSame
import kotlin.test.assertTrue

internal class DuplicateMergeActionTest {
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

    private fun track(id: String, uri: String? = "content://media/external/audio/media/$id") =
        TrackDescriptor(id = TrackId(id), audioUri = uri)

    private open class MemoryHistoryStore : HistoryStore {
        val lines = mutableListOf<String>()
        override suspend fun append(line: String) { lines += line }
        override suspend fun readAll(): List<String> = lines.toList()
        override suspend fun clear() { lines.clear() }
    }

    private fun listen(id: String, startedAt: Long, completed: Boolean = true) = ListenEvent(
        trackId = TrackId(id),
        startedAtMs = startedAt,
        playedMs = if (completed) 200_000 else 10_000,
        trackDurationMs = 200_000,
        completed = completed,
        skipped = !completed,
    )

    private suspend fun historyOf(vararg events: ListenEvent): DefaultListeningHistory =
        DefaultListeningHistory(MemoryHistoryStore()).also { history -> events.forEach { history.record(it) } }

    private fun selection(keep: TrackDescriptor, other: TrackDescriptor): Pair<DuplicateGroup, DuplicateCopy> {
        val group = describeDuplicateGroup(listOf(keep, other), emptyMap(), emptySet(), emptyMap())
        return group to group.copy(keep.id)!!
    }

    @Test
    fun deletionAvailabilityFollowsTheDiscardedCopiesSource() {
        val imported = track("Imported/song.mp3", "file:///Documents/Imported/song.mp3")
        val music = track("ios-media:123", "ipod-library://item/item.m4a?id=123")
        assertTrue(canDeleteDuplicateFiles(listOf(selection(music, imported))))
        assertFalse(canDeleteDuplicateFiles(listOf(selection(imported, music))))
        assertFalse(canDeleteDuplicateFiles(emptyList()))
        assertFalse(canDeleteDuplicateFiles(listOf(selection(imported, track("missing", null)))))
        assertFalse(canDeleteTrack(track("blank", " ")))
    }

    @Test
    fun unavailableDeleteCannotRewritePlaylistsOrFavorites() = runTest {
        val keep = track("Imported/keep.mp3", "file:///Documents/Imported/keep.mp3")
        val other = track("ios-media:9", "ipod-library://item/item.m4a?id=9")
        val playlists = DefaultPlaylists(PlaylistMemory())
        playlists.create("Mix", listOf(other.id))
        val favorites = DefaultFavorites(FavoritesMemory()).apply { replace(listOf(other.id)) }
        assertFailsWith<IllegalArgumentException> {
            performDuplicateMerge(
                listOf(selection(keep, other)), true, playlists, favorites, historyOf(),
                onHideTracks = { error("must not hide") },
                onDeleteTracks = { error("must not delete") },
                onDataChanged = { error("must not mutate") },
                mayKeepOnly = { _, _ -> true },
            )
        }
        assertEquals(listOf(other.id.value), playlists.all().single().trackIds)
        assertEquals(listOf(other.id), favorites.all())
    }

    @Test
    fun whatACopyGotWhileItWasMergedGoesToTheKeptTrackToo() = runTest {
        val keep = track("1")
        val other = track("2")
        val playlists = DefaultPlaylists(PlaylistMemory())
        val mix = playlists.create("Mix", emptyList())
        val favorites = DefaultFavorites(FavoritesMemory())
        val history = historyOf(listen("2", 1_000))
        performDuplicateMerge(
            listOf(selection(keep, other)), false, playlists, favorites, history,
            // The copy plays on: its play ends, and the player's heart and "Add to playlist" are pressed.
            onHideTracks = {
                history.record(listen("2", 2_000))
                favorites.replace(listOf(other.id))
                playlists.replaceTracksIfUnchanged(mix.id, emptyList(), listOf(other.id))
            },
            onDeleteTracks = { error("must not delete") },
            onDataChanged = {},
            mayKeepOnly = { _, _ -> true },
        )
        assertEquals(listOf(listen("1", 1_000), listen("1", 2_000)), history.allEvents())
        assertEquals(listOf(keep.id), favorites.all())
        assertEquals(listOf(keep.id.value), playlists.all().single().trackIds)
    }

    @Test
    fun nativeRequestFailureIsReportedAfterPublishingSafeReferences() = runTest {
        val keep = track("1")
        val other = track("2")
        val playlists = DefaultPlaylists(PlaylistMemory())
        playlists.create("Mix", listOf(other.id))
        val favorites = DefaultFavorites(FavoritesMemory()).apply { replace(listOf(other.id)) }
        var published = false
        val rejected = IllegalArgumentException("Native delete request rejected")
        val failure = assertFailsWith<IllegalArgumentException> {
            performDuplicateMerge(
                listOf(selection(keep, other)), true, playlists, favorites, historyOf(),
                onHideTracks = { error("deletion must not hide files") },
                onDeleteTracks = {
                    assertTrue(published)
                    assertEquals(listOf(other), it)
                    throw rejected
                },
                onDataChanged = { published = true },
                mayKeepOnly = { _, _ -> true },
            )
        }
        assertSame(rejected, failure)
        assertEquals(listOf(keep.id.value), playlists.all().single().trackIds)
        assertEquals(listOf(keep.id), favorites.all())
    }

    @Test
    fun aGroupThatStaysListedShowsWhereItsHeartAndListensWent() = runTest {
        // The listener refused the system's question: the copy stays, and what it had is the kept one's.
        val keep = track("1")
        val other = track("2")
        val untouched = describeDuplicateGroup(listOf(track("3"), track("4")), emptyMap(), emptySet(), emptyMap())
        val playlists = DefaultPlaylists(PlaylistMemory())
        playlists.create("Mix", listOf(other.id))
        val favorites = DefaultFavorites(FavoritesMemory()).apply { replace(listOf(other.id)) }
        val history = historyOf(listen("2", 1_000))
        val listed = readCopyFacts(history, favorites, playlists).describe(listOf(keep, other))
        assertEquals(other, listed.recommended.track)

        performDuplicateMerge(
            listOf(listed to listed.copy(keep.id)!!), true, playlists, favorites, history,
            onHideTracks = { error("deletion must not hide files") },
            onDeleteTracks = {},
            onDataChanged = {},
            mayKeepOnly = { _, _ -> true },
        )

        val facts = readCopyFacts(history, favorites, playlists)
        val shown = listOf(listed, untouched).describedAnew(setOf(listed.key), facts)
        assertEquals(listOf(Triple(1, true, 1), Triple(0, false, 0)), shown[0].copies.map { Triple(it.plays, it.favorite, it.playlists) })
        assertEquals(keep, shown[0].recommended.track)
        assertSame(untouched, shown[1])
    }

    @Test
    fun bulkHideRunsOnceAfterEveryGroupsReferencesAreSafe() = runTest {
        val first = selection(track("1"), track("2"))
        val second = selection(track("3"), track("4"))
        val playlists = DefaultPlaylists(PlaylistMemory())
        playlists.create("Mix", listOf(TrackId("2"), TrackId("4")))
        val favorites = DefaultFavorites(FavoritesMemory()).apply { replace(listOf(TrackId("4"))) }
        val events = mutableListOf<String>()
        performDuplicateMerge(
            listOf(first, second), false, playlists, favorites, historyOf(),
            onHideTracks = { copies ->
                assertEquals(listOf(TrackId("2"), TrackId("4")), copies.map { it.id })
                assertEquals(listOf("1", "3"), playlists.all().single().trackIds)
                assertEquals(listOf(TrackId("3")), favorites.all())
                events += "hide"
            },
            onDeleteTracks = { error("must not delete") },
            onDataChanged = { events += "publish" },
            mayKeepOnly = { _, _ -> true },
        )
        assertEquals(listOf("hide", "publish"), events)
    }

    @Test
    fun partiallyRewrittenMembershipsArePublishedAfterFavoritesConflict() = runTest {
        val keep = track("1")
        val other = track("2")
        val playlists = DefaultPlaylists(PlaylistMemory())
        playlists.create("Mix", listOf(other.id))
        val backing = DefaultFavorites(FavoritesMemory()).apply { replace(listOf(other.id)) }
        val favorites = object : Favorites by backing {
            override suspend fun replaceIfUnchanged(expected: List<TrackId>, replacement: List<TrackId>) = false
        }
        var published = false
        assertFailsWith<IllegalStateException> {
            performDuplicateMerge(
                listOf(selection(keep, other)), false, playlists, favorites, historyOf(),
                onHideTracks = { error("must keep files on conflict") },
                onDeleteTracks = { error("must not delete") },
                onDataChanged = {
                    assertEquals(listOf(keep.id.value), playlists.all().single().trackIds)
                    published = true
                },
                mayKeepOnly = { _, _ -> true },
            )
        }
        assertTrue(published)
        assertEquals(listOf(other.id), favorites.all())
    }

    @Test
    fun cancellationIsPreservedAfterPublishingDurableChanges() = runTest {
        val cancelled = CancellationException("leaving settings")
        var published = false
        val failure = assertFailsWith<CancellationException> {
            performDuplicateMerge(
                listOf(selection(track("1"), track("2"))), false,
                DefaultPlaylists(PlaylistMemory()), DefaultFavorites(FavoritesMemory()), historyOf(),
                onHideTracks = { throw cancelled },
                onDeleteTracks = { error("must not delete") },
                onDataChanged = { published = true },
                mayKeepOnly = { _, _ -> true },
            )
        }
        assertSame(cancelled, failure)
        assertTrue(published)
    }

    @Test
    fun leavingDuringFinalRefreshCannotOpenANativeDeletePrompt() = runTest {
        var published = false
        var deleteRequested = false
        val operation = launch {
            val operationContext = currentCoroutineContext()
            performDuplicateMerge(
                listOf(selection(track("1"), track("2"))), true,
                DefaultPlaylists(PlaylistMemory()), DefaultFavorites(FavoritesMemory()), historyOf(),
                onHideTracks = { error("must not hide") },
                onDeleteTracks = { deleteRequested = true },
                onDataChanged = {
                    operationContext.cancel()
                    published = true
                },
                mayKeepOnly = { _, _ -> true },
            )
        }
        operation.join()
        assertTrue(operation.isCancelled)
        assertTrue(published)
        assertFalse(deleteRequested)
    }

    @Test
    fun aMergeThePageWasLeftUnderMovesEverythingAndAsksToDeleteNothing() = runTest {
        // The page's own call: the references move to the end whatever happens to the page, and the system's
        // prompt to delete files is not opened over whatever screen the listener went to.
        val playlists = DefaultPlaylists(PlaylistMemory())
        playlists.create("Mix", listOf(TrackId("2")))
        var published = false
        var deleteRequested = false
        val stayed = mutableListOf<Set<TrackId>>()
        val operation = launch {
            val operationContext = currentCoroutineContext()
            mergeDuplicatesToTheEnd(
                listOf(selection(track("1"), track("2"))), true,
                playlists, DefaultFavorites(FavoritesMemory()), historyOf(),
                onHideTracks = { error("must not hide") },
                onDeleteTracks = { deleteRequested = true },
                onDataChanged = { published = true },
                onCopiesMerged = { operationContext.cancel() },
                mayKeepOnly = { _, _ -> true },
                onCopiesStay = { stayed += it },
            )
        }
        operation.join()
        assertTrue(operation.isCancelled)
        assertTrue(published, "the merge went on to its end")
        assertEquals(listOf("1"), playlists.all().single().trackIds)
        assertFalse(deleteRequested)
        assertEquals(listOf(setOf(TrackId("2"))), stayed, "the copy is a track of its own again")

        // On a page that is still there the prompt opens as before.
        mergeDuplicatesToTheEnd(
            listOf(selection(track("1"), track("2"))), true,
            DefaultPlaylists(PlaylistMemory()), DefaultFavorites(FavoritesMemory()), historyOf(),
            onHideTracks = { error("must not hide") },
            onDeleteTracks = { deleteRequested = true },
            onDataChanged = {},
            mayKeepOnly = { _, _ -> true },
            onCopiesStay = { stayed += it },
        )
        assertTrue(deleteRequested)
        assertEquals(1, stayed.size, "the listener is asked about these")
    }

    @Test
    fun aGroupWhoseKeptFileIsNotThereLosesNoCopyAndNoReference() = runTest {
        val playlists = DefaultPlaylists(PlaylistMemory())
        playlists.create("Mix", listOf(TrackId("2"), TrackId("4")))
        val favorites = DefaultFavorites(FavoritesMemory()).apply { replace(listOf(TrackId("2"), TrackId("4"))) }
        val history = historyOf(listen("2", 200), listen("4", 300))
        val gone = selection(track("1"), track("2"))
        val deleted = mutableListOf<TrackDescriptor>()
        val merged = mutableListOf<Pair<TrackId, TrackId>>()
        val leftAlone = mergeDuplicatesToTheEnd(
            listOf(gone, selection(track("3"), track("4"))), true, playlists, favorites, history,
            onHideTracks = { error("deletion must not hide files") },
            onDeleteTracks = { deleted += it },
            onDataChanged = {},
            onCopiesMerged = { merged += it },
            mayKeepOnly = { kept, going ->
                assertFalse(kept.id in going.map { it.id })
                kept.id != TrackId("1")
            },
        )
        assertEquals(listOf(TrackId("4")), deleted.map { it.id })
        assertEquals(listOf(gone.first), leftAlone)
        assertEquals(listOf("2", "3"), playlists.all().single().trackIds)
        assertEquals(listOf(TrackId("2"), TrackId("3")), favorites.all())
        assertEquals(listOf("2", "3"), history.allEvents().map { it.trackId.value })
        assertEquals(listOf(TrackId("4") to TrackId("3")), merged)
    }

    @Test
    fun withNoKeptFileToRelyOnNothingAtAllHappens() = runTest {
        val leftAlone = performDuplicateMerge(
            listOf(selection(track("1"), track("2"))), true,
            DefaultPlaylists(PlaylistMemory()), DefaultFavorites(FavoritesMemory()), historyOf(listen("2", 200)),
            onHideTracks = { error("must not hide") },
            onDeleteTracks = { error("must not delete") },
            onDataChanged = { error("nothing changed") },
            onListensMoved = { error("no listen moved") },
            mayKeepOnly = { _, _ -> false },
        )
        assertEquals(1, leftAlone.size)
    }

    @Test
    fun hidingCopiesAsksOnlyWhetherTheKeptOneCanBeRead() = runTest {
        var hidden = false
        performDuplicateMerge(
            listOf(selection(track("1"), track("2"))), false,
            DefaultPlaylists(PlaylistMemory()), DefaultFavorites(FavoritesMemory()), historyOf(),
            onHideTracks = { hidden = true },
            onDeleteTracks = { error("must not delete") },
            onDataChanged = {},
            mayKeepOnly = { kept, going ->
                assertEquals(TrackId("1"), kept.id)
                going.isEmpty()
            },
        )
        assertTrue(hidden)
    }

    @Test
    fun aGoodCopyIsNotHiddenForOneThatCannotBeRead() = runTest {
        val favorites = DefaultFavorites(FavoritesMemory()).apply { replace(listOf(TrackId("2"))) }
        val history = historyOf(listen("2", 200))
        val dead = selection(track("1"), track("2"))
        val leftAlone = performDuplicateMerge(
            listOf(dead), false, DefaultPlaylists(PlaylistMemory()), favorites, history,
            onHideTracks = { error("must not hide") },
            onDeleteTracks = { error("must not delete") },
            onDataChanged = { error("nothing changed") },
            mayKeepOnly = { _, _ -> false },
        )
        assertEquals(listOf(dead.first), leftAlone)
        assertEquals(listOf(TrackId("2")), favorites.all())
        assertEquals(listOf("2"), history.allEvents().map { it.trackId.value })
    }

    @Test
    fun committedHidePublishesLibraryEvenWhenSettingsCloses() = runTest {
        val events = mutableListOf<String>()
        val operation = launch {
            val operationContext = currentCoroutineContext()
            hideTracksAndRefresh(
                hide = {
                    events += "persist hidden ids"
                    operationContext.cancel()
                },
                refresh = {
                    yield()
                    events += "publish library"
                },
            )
        }
        operation.join()
        assertTrue(operation.isCancelled)
        assertEquals(listOf("persist hidden ids", "publish library"), events)
    }

    @Test
    fun alreadyCancelledActionDoesNotStartHiding() = runTest {
        var hidden = false
        val operation = launch {
            currentCoroutineContext().cancel()
            hideTracksAndRefresh(
                hide = { hidden = true },
                refresh = { error("must not refresh") },
            )
        }
        operation.join()
        assertTrue(operation.isCancelled)
        assertFalse(hidden)
    }

    // Issue #40: the listens of the copies that go become the kept copy's.

    @Test
    fun listensFollowTheKeptCopiesBeforeAnyCopyIsHidden() = runTest {
        val first = selection(track("1"), track("2"))
        val second = selection(track("3"), track("4"))
        val history = historyOf(listen("1", 100), listen("2", 200), listen("4", 300), listen("4", 400, completed = false))
        val events = mutableListOf<String>()
        performDuplicateMerge(
            listOf(first, second), false, DefaultPlaylists(PlaylistMemory()), DefaultFavorites(FavoritesMemory()), history,
            onHideTracks = {
                assertEquals(setOf(TrackId("1"), TrackId("3")), history.stats().keys)
                events += "hide"
            },
            onDeleteTracks = { error("must not delete") },
            onDataChanged = { events += "publish" },
            onListensMoved = { events += "history" },
            mayKeepOnly = { _, _ -> true },
        )
        assertEquals(listOf("hide", "history", "publish"), events)
        assertEquals(2, history.stats().getValue(TrackId("1")).plays)
        val third = history.stats().getValue(TrackId("3"))
        assertEquals(2, third.plays)
        assertEquals(1, third.skips)
        assertEquals(listOf(100L, 200L, 300L, 400L), history.allEvents().map { it.startedAtMs })
    }

    @Test
    fun theLogIsRewrittenOnceForAllGroups() = runTest {
        val rewrites = mutableListOf<List<String>>()
        val store = object : MemoryHistoryStore() {
            override suspend fun replaceAll(lines: List<String>) {
                val whole = lines.toList()
                rewrites += whole
                this.lines.clear()
                this.lines += whole
            }
        }
        val history = DefaultListeningHistory(store)
        listOf(listen("2", 100), listen("9", 200), listen("4", 300), listen("6", 400), listen("5", 500)).forEach { history.record(it) }
        val playlists = DefaultPlaylists(PlaylistMemory())
        playlists.create("Mix", listOf("2", "4", "6").map(::TrackId))
        var announced = 0
        performDuplicateMerge(
            listOf(selection(track("1"), track("2")), selection(track("3"), track("4")), selection(track("5"), track("6"))),
            false, playlists, DefaultFavorites(FavoritesMemory()), history,
            onHideTracks = { copies ->
                assertEquals(1, rewrites.size, "the copies go out of sight only when their listens are safe")
                assertEquals(listOf("2", "4", "6"), copies.map { it.id.value })
            },
            onDeleteTracks = { error("must not delete") },
            onDataChanged = {},
            onListensMoved = { announced++ },
            mayKeepOnly = { _, _ -> true },
        )
        assertEquals(1, rewrites.size)
        assertEquals(1, announced)
        assertEquals(listOf("1", "9", "3", "5", "5"), history.allEvents().map { it.trackId.value })
        assertEquals(listOf(100L, 200L, 300L, 400L, 500L), history.allEvents().map { it.startedAtMs })
        assertEquals(listOf("1", "3", "5"), playlists.all().single().trackIds)
    }

    @Test
    fun aMergeWhoseListensCouldNotMoveHidesNothingAndCanBeRepeated() = runTest {
        var full = true
        val store = object : MemoryHistoryStore() {
            override suspend fun replaceAll(lines: List<String>) {
                check(!full) { "disk full" }
                super.replaceAll(lines.toList())
            }
        }
        val history = DefaultListeningHistory(store)
        history.record(listen("2", 100))
        history.record(listen("4", 200))
        val merges = listOf(selection(track("1"), track("2")), selection(track("3"), track("4")))
        val hidden = mutableListOf<String>()
        val remembered = mutableListOf<Pair<TrackId, TrackId>>()
        suspend fun merge() = performDuplicateMerge(
            merges, false, DefaultPlaylists(PlaylistMemory()), DefaultFavorites(FavoritesMemory()), history,
            onHideTracks = { copies -> hidden += copies.map { it.id.value } },
            onDeleteTracks = { error("must not delete") },
            onDataChanged = {},
            onCopiesMerged = { remembered += it },
            mayKeepOnly = { _, _ -> true },
        )
        assertFailsWith<IllegalStateException> { merge() }
        assertEquals(emptyList(), hidden)
        assertEquals(emptyList(), remembered)
        assertEquals(listOf("2", "4"), history.allEvents().map { it.trackId.value })

        full = false
        merge()
        assertEquals(listOf("2", "4"), hidden)
        assertEquals(listOf("1", "3"), history.allEvents().map { it.trackId.value })
    }

    @Test
    fun listensFollowTheKeptCopyBeforeAFileIsDeleted() = runTest {
        val keep = track("1")
        val other = track("2")
        val history = historyOf(listen("2", 200))
        val events = mutableListOf<String>()
        performDuplicateMerge(
            listOf(selection(keep, other)), true, DefaultPlaylists(PlaylistMemory()), DefaultFavorites(FavoritesMemory()), history,
            onHideTracks = { error("deletion must not hide files") },
            onDeleteTracks = { events += "delete" },
            onDataChanged = { events += "publish" },
            onListensMoved = { events += "history" },
            mayKeepOnly = { _, _ -> true },
        )
        // The delete request is the last step, made after the listens were moved and announced.
        assertEquals(listOf("history", "publish", "delete"), events)
        assertEquals(listOf(keep.id), history.allEvents().map { it.trackId })
    }

    @Test
    fun copiesThatWereNeverPlayedChangeNoHistory() = runTest {
        val history = historyOf(listen("1", 100), listen("9", 200))
        val before = history.allEvents()
        performDuplicateMerge(
            listOf(selection(track("1"), track("2"))), false,
            DefaultPlaylists(PlaylistMemory()), DefaultFavorites(FavoritesMemory()), history,
            onHideTracks = {},
            onDeleteTracks = { error("must not delete") },
            onDataChanged = {},
            onListensMoved = { error("no listen moved") },
            mayKeepOnly = { _, _ -> true },
        )
        assertEquals(before, history.allEvents())
    }

    @Test
    fun listensMovedBeforeALaterGroupFailedAreStillAnnounced() = runTest {
        val playlists = DefaultPlaylists(PlaylistMemory())
        val backing = DefaultFavorites(FavoritesMemory()).apply { replace(listOf(TrackId("4"))) }
        val favorites = object : Favorites by backing {
            override suspend fun replaceIfUnchanged(expected: List<TrackId>, replacement: List<TrackId>) = false
        }
        val history = historyOf(listen("2", 200), listen("4", 300))
        var announced = 0
        assertFailsWith<IllegalStateException> {
            performDuplicateMerge(
                listOf(selection(track("1"), track("2")), selection(track("3"), track("4"))), false, playlists, favorites, history,
                onHideTracks = { error("must keep files on conflict") },
                onDeleteTracks = { error("must not delete") },
                onDataChanged = {},
                onListensMoved = { announced++ },
                mayKeepOnly = { _, _ -> true },
            )
        }
        // The first group's listens moved; the second group's merge was refused and its copy keeps its own.
        assertEquals(1, announced)
        assertEquals(listOf("1", "4"), history.allEvents().map { it.trackId.value })
    }

    @Test
    fun everyCopyWhoseReferencesMovedIsRememberedWithItsSurvivor() = runTest {
        val first = selection(track("1"), track("2"))
        val second = selection(track("3"), track("4"))
        val events = mutableListOf<String>()
        val remembered = mutableListOf<Pair<TrackId, TrackId>>()
        performDuplicateMerge(
            listOf(first, second), false, DefaultPlaylists(PlaylistMemory()), DefaultFavorites(FavoritesMemory()), historyOf(),
            onHideTracks = { events += "hide" },
            onDeleteTracks = { error("must not delete") },
            onDataChanged = { events += "publish" },
            onCopiesMerged = {
                remembered += it
                events += "remember"
            },
            mayKeepOnly = { _, _ -> true },
        )
        assertEquals(listOf(TrackId("2") to TrackId("1"), TrackId("4") to TrackId("3")), remembered)
        // After the copies are hidden: a library read before that still shows them, and a shown copy is itself.
        assertEquals(listOf("hide", "remember", "publish"), events)
    }

    @Test
    fun copiesMergedBeforeALaterGroupFailedAreStillRemembered() = runTest {
        val backing = DefaultFavorites(FavoritesMemory()).apply { replace(listOf(TrackId("4"))) }
        val favorites = object : Favorites by backing {
            override suspend fun replaceIfUnchanged(expected: List<TrackId>, replacement: List<TrackId>) = false
        }
        val remembered = mutableListOf<Pair<TrackId, TrackId>>()
        val stayed = mutableSetOf<TrackId>()
        assertFailsWith<IllegalStateException> {
            performDuplicateMerge(
                listOf(selection(track("1"), track("2")), selection(track("3"), track("4"))), false,
                DefaultPlaylists(PlaylistMemory()), favorites, historyOf(listen("2", 200)),
                onHideTracks = { error("must keep files on conflict") },
                onDeleteTracks = { error("must not delete") },
                onDataChanged = {},
                onCopiesMerged = { remembered += it },
                mayKeepOnly = { _, _ -> true },
                onCopiesStay = { stayed += it },
            )
        }
        // The first group's references moved; the second group's merge was refused, and its copy is no merged one.
        assertEquals(listOf(TrackId("2") to TrackId("1")), remembered)
        // It was neither hidden nor deleted: it stands for itself again.
        assertEquals(setOf(TrackId("2")), stayed)
    }

    @Test
    fun aDeletedCopyIsRememberedBeforeItsFileGoes() = runTest {
        val events = mutableListOf<String>()
        performDuplicateMerge(
            listOf(selection(track("1"), track("2"))), true,
            DefaultPlaylists(PlaylistMemory()), DefaultFavorites(FavoritesMemory()), historyOf(),
            onHideTracks = { error("deletion must not hide files") },
            onDeleteTracks = { events += "delete" },
            onDataChanged = { events += "publish" },
            onCopiesMerged = { events += "remember ${it.single().first.value} as ${it.single().second.value}" },
            mayKeepOnly = { _, _ -> true },
        )
        assertEquals(listOf("remember 2 as 1", "publish", "delete"), events)
    }

    @Test
    fun listensMovedByAMergeCancelledDuringTheWriteAreStillAnnounced() = runTest {
        // The listener leaves the page while the log is rewritten: the write finishes, then the cancellation is
        // reported, and the count of what moved never comes back.
        val writing = CompletableDeferred<Unit>()
        val finishWrite = CompletableDeferred<Unit>()
        val store = object : HistoryStore {
            val lines = mutableListOf<String>()
            override suspend fun append(line: String) { lines += line }
            override suspend fun readAll(): List<String> = lines.toList()
            override suspend fun replaceAll(lines: List<String>) {
                writing.complete(Unit)
                finishWrite.await()
                this.lines.clear()
                this.lines += lines
            }
            override suspend fun clear() { lines.clear() }
        }
        val history = DefaultListeningHistory(store).apply { record(listen("2", 200)) }
        var announced = 0
        val merge = launch {
            performDuplicateMerge(
                listOf(selection(track("1"), track("2"))), false,
                DefaultPlaylists(PlaylistMemory()), DefaultFavorites(FavoritesMemory()), history,
                onHideTracks = { error("a cancelled merge hides nothing") },
                onDeleteTracks = { error("must not delete") },
                onDataChanged = {},
                onListensMoved = { announced++ },
                mayKeepOnly = { _, _ -> true },
            )
        }
        writing.await()
        merge.cancel()
        finishWrite.complete(Unit)
        merge.join()
        assertEquals(listOf("1"), history.allEvents().map { it.trackId.value })
        assertEquals(1, announced)
    }

    @Test
    fun notInSmartSetOnACopyThatWentFollowsTheSongToTheTrackThatWasKept() = kotlinx.coroutines.test.runTest {
        val store = object : io.github.nikitasud.latentjam.history.SmartExclusionStore {
            var lines = emptyList<String>()
            override suspend fun read(): List<String> = lines
            override suspend fun write(lines: List<String>) { this.lines = lines }
        }
        val exclusions = io.github.nikitasud.latentjam.history.SmartExclusions(store)
        exclusions.excludeTrack(TrackId("mp3"))
        exclusions.excludeTrack(TrackId("other"))

        carrySmartExclusions(
            exclusions,
            merged = listOf(TrackId("mp3") to TrackId("flac"), TrackId("live") to TrackId("studio")),
        )

        // The listener excluded the song, not that file. A pair with no mark adds none; the copy keeps its own, for
        // a copy that is shown again.
        assertEquals(setOf(TrackId("mp3"), TrackId("other"), TrackId("flac")), exclusions.state.value.trackIds)
    }
}
