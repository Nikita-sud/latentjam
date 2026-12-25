/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.history.DefaultFavorites
import io.github.nikitasud.latentjam.history.DefaultListeningHistory
import io.github.nikitasud.latentjam.history.FavoritesStore
import io.github.nikitasud.latentjam.history.HistoryStore
import io.github.nikitasud.latentjam.history.ListenEvent
import io.github.nikitasud.latentjam.history.ListeningHistory
import io.github.nikitasud.latentjam.library.DefaultPlaylists
import io.github.nikitasud.latentjam.library.LibrarySource
import io.github.nikitasud.latentjam.library.MusicLibrary
import io.github.nikitasud.latentjam.library.PlaylistStore
import io.github.nikitasud.latentjam.library.Playlists
import io.github.nikitasud.latentjam.library.SupersededTrack
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.runTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertTrue

internal class SupersededTracksTest {

    private class MemoryPlaylistStore : PlaylistStore {
        var lines: List<String> = emptyList()
        override suspend fun read(): List<String> = lines
        override suspend fun write(lines: List<String>) { this.lines = lines }
    }

    private class MemoryFavoritesStore : FavoritesStore {
        var ids: List<String> = emptyList()
        override suspend fun read(): List<String> = ids
        override suspend fun write(ids: List<String>) { this.ids = ids }
    }

    private class MemoryHistoryStore : HistoryStore {
        val lines = mutableListOf<String>()
        override suspend fun append(line: String) { lines += line }
        override suspend fun readAll(): List<String> = lines.toList()
        override suspend fun clear() { lines.clear() }
    }

    /** A library that knows of [pairs] and does nothing else; hiding or showing anything fails the test. */
    private class Library(var pairs: List<SupersededTrack>, var hidden: Set<TrackId> = emptySet()) : MusicLibrary {
        var asked = 0
        var forgetFails = false
        val forgotten = mutableListOf<SupersededTrack>()
        override suspend fun supersededTracks(): List<SupersededTrack> {
            asked++
            return pairs
        }
        override suspend fun forgetSuperseded(tracks: Collection<SupersededTrack>) {
            check(!forgetFails) { "the process died before the registry was saved" }
            forgotten += tracks
            pairs = pairs - tracks.toSet()
        }
        override suspend fun tracks(): List<TrackDescriptor> = emptyList()
        override suspend fun hide(trackId: TrackId) = error("nothing is hidden")
        override suspend fun unhide(trackId: TrackId) = error("nothing is shown again")
        override suspend fun hiddenTracks(): List<TrackDescriptor> = emptyList()
        override suspend fun hiddenTrackIds(): Set<TrackId> = hidden
        override suspend fun hasHiddenTracks(): Boolean = hidden.isNotEmpty()
        override suspend fun unhideAll() = error("nothing is shown again")
        override suspend fun sources(): List<LibrarySource> = emptyList()
        override suspend fun setSourceEnabled(sourceId: String, enabled: Boolean) = error("no source is switched")
    }

    private fun id(value: String) = TrackId(value)
    private fun ids(vararg values: String) = values.map(::TrackId)
    private fun pair(gone: String, successor: String) = SupersededTrack(gone = id(gone), successor = id(successor))

    private fun listen(id: String, startedAt: Long) = ListenEvent(
        trackId = TrackId(id), startedAtMs = startedAt, playedMs = 200_000, trackDurationMs = 200_000,
        completed = true, skipped = false,
    )

    /** The stores of a listener who kept the original in two playlists, hearted it and played it three times. */
    private class Kept(
        val playlists: DefaultPlaylists,
        val favorites: DefaultFavorites,
        val history: DefaultListeningHistory,
    ) {
        var announced = 0
        fun mover(library: MusicLibrary, playlists: Playlists = this.playlists) =
            SupersededTracks(library, playlists, favorites, history, onListensMoved = { announced++ })
        suspend fun rows(name: String): List<String> = playlists.all().single { it.name == name }.trackIds
        suspend fun plays(id: String): Int = history.stats()[TrackId(id)]?.plays ?: 0
    }

    private suspend fun kept(): Kept {
        val playlists = DefaultPlaylists(MemoryPlaylistStore())
        playlists.create("Morning", ids("a", "original", "b"))
        playlists.create("Both", ids("copy", "c", "original"))
        playlists.create("Other", ids("a", "b"))
        val favorites = DefaultFavorites(MemoryFavoritesStore()).also { it.replace(ids("a", "original")) }
        val history = DefaultListeningHistory(MemoryHistoryStore())
        listOf(listen("original", 1_000), listen("a", 2_000), listen("original", 3_000), listen("copy", 4_000), listen("original", 5_000))
            .forEach { history.record(it) }
        return Kept(playlists, favorites, history)
    }

    @Test
    fun playlistsFavouritesAndListensOfTheTrackThatWentBecomeItsSuccessorsOnce() = runTest {
        val kept = kept()
        val library = Library(listOf(pair("original", "copy")))
        val mover = kept.mover(library)

        mover.settle(authoritative = true)

        assertEquals(listOf("a", "copy", "b"), kept.rows("Morning"))
        // Where both were, the successor is there once, at the place of the first of the two.
        assertEquals(listOf("copy", "c"), kept.rows("Both"))
        assertEquals(listOf("a", "b"), kept.rows("Other"))
        assertEquals(ids("a", "copy"), kept.favorites.all())
        assertEquals(4, kept.plays("copy"))
        assertEquals(0, kept.plays("original"))
        assertEquals(listOf(1_000L, 2_000L, 3_000L, 4_000L, 5_000L), kept.history.allEvents().map { it.startedAtMs })
        assertEquals(listOf(pair("original", "copy")), library.forgotten)
        assertEquals(1, kept.announced)
        assertEquals(1L, mover.passes.value)

        // The next scan has nothing to say, and nothing moves or is announced again.
        mover.settle(authoritative = true)
        assertEquals(listOf("a", "copy", "b"), kept.rows("Morning"))
        assertEquals(4, kept.plays("copy"))
        assertEquals(1, library.forgotten.size)
        assertEquals(1, kept.announced)
        assertEquals(1L, mover.passes.value)
    }

    @Test
    fun aProcessThatDiedBeforeTheAcknowledgementRepeatsTheMoveAndChangesNothing() = runTest {
        val kept = kept()
        val library = Library(listOf(pair("original", "copy")))
        library.forgetFails = true
        kept.mover(library).settle(authoritative = true)
        assertEquals(listOf("a", "copy", "b"), kept.rows("Morning"))
        assertEquals(4, kept.plays("copy"))
        assertEquals(listOf(pair("original", "copy")), library.pairs, "still waiting")

        // A new process, the same pair: everything is where it should be already.
        library.forgetFails = false
        val playlistsBefore = kept.playlists.all()
        val eventsBefore = kept.history.allEvents()
        kept.mover(library).settle(authoritative = true)
        assertEquals(playlistsBefore, kept.playlists.all())
        assertEquals(ids("a", "copy"), kept.favorites.all())
        assertEquals(eventsBefore, kept.history.allEvents())
        assertEquals(listOf(pair("original", "copy")), library.forgotten)
        assertEquals(1, kept.announced, "no listen moved the second time")
    }

    @Test
    fun aScanThatCannotVouchForWhatItDoesNotShowMovesNothing() = runTest {
        // No media permission, a card that is out: the library on screen is empty or partial.
        val kept = kept()
        val library = Library(listOf(pair("original", "copy")))
        val mover = kept.mover(library)

        mover.settle(authoritative = false)

        assertEquals(0, library.asked)
        assertEquals(listOf("a", "original", "b"), kept.rows("Morning"))
        assertEquals(ids("a", "original"), kept.favorites.all())
        assertEquals(3, kept.plays("original"))
        assertTrue(library.forgotten.isEmpty())
        assertEquals(0L, mover.passes.value)
        // The scan that can vouch does it.
        mover.settle(authoritative = true)
        assertEquals(listOf("a", "copy", "b"), kept.rows("Morning"))
    }

    @Test
    fun aTrackTheListenerHidIsLeftAloneAndNotReportedAgain() = runTest {
        // Hiding is a decision about that file. Its copy does not inherit what was kept for it.
        val kept = kept()
        kept.playlists.create("Second", ids("second", "a"))
        val library = Library(listOf(pair("original", "copy"), pair("second", "third")), hidden = setOf(id("original")))

        kept.mover(library).settle(authoritative = true)

        assertEquals(listOf("a", "original", "b"), kept.rows("Morning"))
        assertEquals(listOf("copy", "c", "original"), kept.rows("Both"))
        assertEquals(ids("a", "original"), kept.favorites.all())
        assertEquals(3, kept.plays("original"))
        assertEquals(1, kept.plays("copy"))
        // The other pair is moved all the same.
        assertEquals(listOf("third", "a"), kept.rows("Second"))
        assertEquals(setOf(pair("original", "copy"), pair("second", "third")), library.forgotten.toSet())
        assertEquals(0, kept.announced)
    }

    @Test
    fun nothingIsMovedOntoASuccessorTheListenerHidAndThePairIsNotReportedAgain() = runTest {
        // A hidden track is in no list: what moved onto it would be out of the listener's sight, playlists
        // shorter by a song and listens counted for a track nothing shows.
        val kept = kept()
        kept.playlists.create("Second", ids("second", "a"))
        val library = Library(listOf(pair("original", "copy"), pair("second", "third")), hidden = setOf(id("copy")))

        kept.mover(library).settle(authoritative = true)

        assertEquals(listOf("a", "original", "b"), kept.rows("Morning"))
        assertEquals(listOf("copy", "c", "original"), kept.rows("Both"))
        assertEquals(ids("a", "original"), kept.favorites.all())
        assertEquals(3, kept.plays("original"))
        assertEquals(1, kept.plays("copy"))
        // The other pair is moved all the same, and neither is asked about again.
        assertEquals(listOf("third", "a"), kept.rows("Second"))
        assertEquals(setOf(pair("original", "copy"), pair("second", "third")), library.forgotten.toSet())
        assertEquals(0, kept.announced)
    }

    @Test
    fun aCopyHiddenByAMergeComesBackWhenTheTrackThatStoodForItIsGone() = runTest {
        val kept = kept()
        val library = object : MusicLibrary by Library(listOf(pair("original", "copy"))) {
            var hidden = setOf(id("copy"))
            override suspend fun hiddenTrackIds() = hidden
            override suspend fun unhide(trackId: TrackId) { hidden = hidden - trackId }
        }
        var rescans = 0
        val merges = DuplicateMerges.decode(DuplicateMerges.remember(null, listOf(id("copy") to id("original"))))
        val mover = SupersededTracks(
            library, kept.playlists, kept.favorites, kept.history, merges = { merges }, onShownAgain = { rescans++ },
        )

        // The scan that found the pair does not list the hidden copy: it is shown again, and the pair waits.
        mover.settle(authoritative = true, shown = { it != id("copy") })
        assertEquals(emptySet(), library.hidden)
        assertEquals(1, rescans)
        assertEquals(listOf(pair("original", "copy")), library.supersededTracks())
        assertEquals(3, kept.plays("original"))

        mover.settle(authoritative = true)
        assertEquals(listOf("a", "copy", "b"), kept.rows("Morning"))
        assertEquals(ids("a", "copy"), kept.favorites.all())
        assertEquals(4, kept.plays("copy"))
        assertEquals(emptyList(), library.supersededTracks())
        assertEquals(1, rescans)
    }

    @Test
    fun aSuccessorInAFolderSwitchedOffWaitsUntilItIsShown() = runTest {
        // The files were moved into a folder the listener switched off as a source: the copy is in no list. Nothing
        // is moved onto it, and the pair is not settled either: switched on again, the folder brings the track
        // back, and what was kept for the original with it.
        val kept = kept()
        kept.playlists.create("Second", ids("second", "a"))
        val library = Library(listOf(pair("original", "copy"), pair("second", "third")))
        val mover = kept.mover(library)

        mover.settle(authoritative = true, shown = { it != id("copy") })

        assertEquals(listOf("a", "original", "b"), kept.rows("Morning"))
        assertEquals(ids("a", "original"), kept.favorites.all())
        assertEquals(3, kept.plays("original"))
        // The other pair is moved all the same.
        assertEquals(listOf("third", "a"), kept.rows("Second"))
        assertEquals(listOf(pair("second", "third")), library.forgotten)

        mover.settle(authoritative = true, shown = { true })
        assertEquals(listOf("a", "copy", "b"), kept.rows("Morning"))
        assertEquals(4, kept.plays("copy"))
        assertEquals(setOf(pair("second", "third"), pair("original", "copy")), library.forgotten.toSet())
    }

    @Test
    fun aPairThatEndedSinceItWasReadIsNotActedOn() = runTest {
        // A scan ran between the reading of the pairs and the move, and found the original's row again: the pair
        // is over, the track is itself, and what is kept for it stays its own.
        val kept = kept()
        val library = object : MusicLibrary by Library(emptyList()) {
            var asked = 0
            val forgotten = mutableListOf<SupersededTrack>()
            override suspend fun supersededTracks(): List<SupersededTrack> =
                if (asked++ == 0) listOf(pair("original", "copy")) else emptyList()
            override suspend fun forgetSuperseded(tracks: Collection<SupersededTrack>) { forgotten += tracks }
        }

        kept.mover(library).settle(authoritative = true)

        assertEquals(listOf("a", "original", "b"), kept.rows("Morning"))
        assertEquals(ids("a", "original"), kept.favorites.all())
        assertEquals(3, kept.plays("original"))
        assertTrue(library.forgotten.isEmpty())
        assertEquals(0, kept.announced)
    }

    @Test
    fun twoPassesDoNotMoveAtOnce() = runTest {
        // The library is published twice in a row; the second pass starts while the first is inside its move.
        val kept = kept()
        val library = Library(listOf(pair("original", "copy")))
        val inside = kotlinx.coroutines.CompletableDeferred<Unit>()
        val release = kotlinx.coroutines.CompletableDeferred<Unit>()
        var running = 0
        var most = 0
        val slow = object : Playlists by kept.playlists {
            override suspend fun all(): List<io.github.nikitasud.latentjam.library.Playlist> {
                running++; most = maxOf(most, running)
                inside.complete(Unit)
                release.await()
                return kept.playlists.all().also { running-- }
            }
        }
        val mover = kept.mover(library, slow)
        val first = launch { mover.settle(authoritative = true) }
        inside.await()
        val second = launch { mover.settle(authoritative = true) }
        kotlinx.coroutines.yield()
        release.complete(Unit)
        first.join(); second.join()
        assertEquals(1, most)
        assertEquals(listOf("a", "copy", "b"), kept.rows("Morning"))
        assertEquals(4, kept.plays("copy"))
        assertEquals(listOf(pair("original", "copy")), library.forgotten)
    }

    @Test
    fun aPlaylistEditedUnderTheMoveLeavesThePairForTheNextScan() = runTest {
        val kept = kept()
        val library = Library(listOf(pair("original", "copy")))
        var refuse = true
        val contended = object : Playlists by kept.playlists {
            override suspend fun replaceTracksIfUnchanged(
                id: String,
                expected: List<TrackId>,
                replacement: List<TrackId>,
                expectedAddedOrder: List<TrackId>?,
                replacementAddedOrder: List<TrackId>?,
            ): Boolean = !refuse &&
                kept.playlists.replaceTracksIfUnchanged(id, expected, replacement, expectedAddedOrder, replacementAddedOrder)
        }
        val mover = kept.mover(library, contended)

        mover.settle(authoritative = true)

        assertTrue(library.forgotten.isEmpty())
        assertEquals(ids("a", "original"), kept.favorites.all())
        assertEquals(3, kept.plays("original"))
        assertEquals(0, kept.announced)
        refuse = false
        mover.settle(authoritative = true)
        assertEquals(listOf("a", "copy", "b"), kept.rows("Morning"))
        assertEquals(ids("a", "copy"), kept.favorites.all())
        assertEquals(4, kept.plays("copy"))
        assertEquals(listOf(pair("original", "copy")), library.forgotten)
    }

    @Test
    fun twoTracksThatWentForOneSuccessorAreMovedTogether() = runTest {
        val kept = kept()
        kept.playlists.create("Three", ids("older", "original", "copy"))
        kept.history.record(listen("older", 6_000))
        val library = Library(listOf(pair("original", "copy"), pair("older", "copy")))

        kept.mover(library).settle(authoritative = true)

        assertEquals(listOf("copy"), kept.rows("Three"))
        assertEquals(5, kept.plays("copy"))
        assertEquals(2, library.forgotten.size)
        assertEquals(1, kept.announced)
    }

    @Test
    fun aTrackNobodyKeptAnythingForIsAcknowledgedAndNothingIsAnnounced() = runTest {
        val kept = kept()
        val library = Library(listOf(pair("unheard", "copy")))
        val mover = kept.mover(library)

        mover.settle(authoritative = true)

        assertEquals(listOf(pair("unheard", "copy")), library.forgotten)
        assertEquals(0, kept.announced)
        assertEquals(listOf("a", "original", "b"), kept.rows("Morning"))
    }

    @Test
    fun aPassCancelledRightAfterTheListensMovedStillAnnouncesThem() = runTest {
        // The library is published again while the pass runs (genres read from the files), and that cancels it.
        val kept = kept()
        val library = Library(listOf(pair("original", "copy")))
        var cancel = true
        val history = object : ListeningHistory by kept.history {
            override suspend fun merge(
                imported: List<ListenEvent>,
                maxEvents: Int,
                combine: (existing: List<ListenEvent>, imported: List<ListenEvent>) -> List<ListenEvent>,
            ): Int {
                val size = kept.history.merge(imported, maxEvents, combine)
                if (cancel) throw CancellationException("the library was published again")
                return size
            }
        }
        var announced = 0
        val mover = SupersededTracks(library, kept.playlists, kept.favorites, history, onListensMoved = { announced++ })

        // The listens move when the pass ends, out of reach of a cancellation; one that the write itself reports
        // leaves the pass not knowing whether they landed.
        mover.settle(authoritative = true)

        assertEquals(4, kept.plays("copy"))
        assertEquals(1, announced, "what reads the history must read it again")
        assertEquals(1L, mover.passes.value)
        assertTrue(library.forgotten.isEmpty())
        // The pass that follows finds everything moved, acknowledges, and announces nothing.
        cancel = false
        mover.settle(authoritative = true)
        assertEquals(listOf(pair("original", "copy")), library.forgotten)
        assertEquals(1, announced)
    }

    @Test
    fun aPassCancelledAmongManyPairsSettlesTheOnesItMoved() = runTest {
        // Hundreds of files reorganised at once, and the library is published again while the pass is at work:
        // what was moved before the cancellation is said to the library, or every pass would start from the first.
        val kept = kept()
        kept.playlists.create("Second", ids("second", "a"))
        kept.history.record(listen("second", 7_000))
        val library = Library(listOf(pair("original", "copy"), pair("second", "third")))
        var groups = 0
        val playlists = object : Playlists by kept.playlists {
            override suspend fun all(): List<io.github.nikitasud.latentjam.library.Playlist> {
                // Read once a group: the second group is where the cancellation arrives.
                if (++groups == 2) throw CancellationException("the library was published again")
                return kept.playlists.all()
            }
        }
        val mover = kept.mover(library, playlists)

        assertFailsWith<CancellationException> { mover.settle(authoritative = true) }

        assertEquals(1, library.forgotten.size, "the pair that was moved is settled: ${library.forgotten}")
        // With its listens: they are not left for a pass that may never come.
        assertEquals(4, kept.plays("copy"))
        assertEquals(1, kept.plays("second"))
        mover.settle(authoritative = true)
        assertEquals(setOf(pair("original", "copy"), pair("second", "third")), library.forgotten.toSet())
        assertEquals(1, kept.plays("third"))
    }

    @Test
    fun theListensOfEveryPairOfAPassMoveInOneRewriteOfTheLog() = runTest {
        val kept = kept()
        kept.history.record(listen("second", 7_000))
        kept.history.record(listen("fourth", 8_000))
        val library = Library(listOf(pair("original", "copy"), pair("second", "third"), pair("fourth", "fifth")))
        var rewrites = 0
        val history = object : ListeningHistory by kept.history {
            override suspend fun merge(
                imported: List<ListenEvent>,
                maxEvents: Int,
                combine: (existing: List<ListenEvent>, imported: List<ListenEvent>) -> List<ListenEvent>,
            ): Int {
                rewrites++
                return kept.history.merge(imported, maxEvents, combine)
            }
        }
        val mover = SupersededTracks(library, kept.playlists, kept.favorites, history)

        mover.settle(authoritative = true)

        // One a pass, not one a pair: each is the whole listening history written again.
        assertEquals(1, rewrites)
        assertEquals(listOf(4, 1, 1), listOf(kept.plays("copy"), kept.plays("third"), kept.plays("fifth")))
        assertEquals(3, library.forgotten.size)
    }

    @Test
    fun whoeverKeepsMoreForATrackIsToldWhichTracksMoved() = runTest {
        val kept = kept()
        kept.history.record(listen("second", 7_000))
        // One pair is moved; the other's original is hidden, and is left alone.
        val library = Library(listOf(pair("original", "copy"), pair("second", "third")), hidden = ids("second").toSet())
        val told = ArrayList<Pair<TrackId, TrackId>>()
        val mover = SupersededTracks(library, kept.playlists, kept.favorites, kept.history, onMoved = { told += it })

        mover.settle(authoritative = true)

        assertEquals(listOf(TrackId("original") to TrackId("copy")), told)
        // Told once: the pass that follows has nothing to move.
        mover.settle(authoritative = true)
        assertEquals(1, told.size)
    }

    @Test
    fun aLibraryThatFailsEndsThePassWithoutAnError() = runTest {
        val kept = kept()
        val failing = object : MusicLibrary by Library(emptyList()) {
            override suspend fun supersededTracks(): List<SupersededTrack> = error("the registry could not be read")
        }
        kept.mover(failing).settle(authoritative = true)
        assertEquals(listOf("a", "original", "b"), kept.rows("Morning"))
    }

    @Test
    fun listensFollowAChainOfMovesToItsEnd() = runTest {
        // One pass can name "original went, copy stands for it" and "copy went, second stands for it". One hop left
        // the first track's listens with the copy, which is gone too.
        val history = DefaultListeningHistory(MemoryHistoryStore())
        listOf(listen("original", 1_000), listen("copy", 2_000), listen("second", 3_000), listen("a", 4_000))
            .forEach { history.record(it) }

        val moved = history.moveListens(
            mapOf(TrackId("original") to TrackId("copy"), TrackId("copy") to TrackId("second")),
        )

        assertEquals(2, moved)
        assertEquals(listOf("second", "second", "second", "a"), history.allEvents().map { it.trackId.value })
        // Two tracks that name each other have no end: their listens stay where they are.
        val loop = mapOf(TrackId("second") to TrackId("a"), TrackId("a") to TrackId("second"))
        assertEquals(0, history.moveListens(loop))
        assertEquals(listOf("second", "second", "second", "a"), history.allEvents().map { it.trackId.value })
        // A track named as its own successor is an end like any other: what leads to it still moves there.
        assertEquals(1, history.moveListens(mapOf(TrackId("a") to TrackId("b"), TrackId("b") to TrackId("b"))))
        assertEquals(listOf("second", "second", "second", "b"), history.allEvents().map { it.trackId.value })
    }

    @Test
    fun movingAHearTrackKeepsItsOriginalFavoriteTimestampInsteadOfResettingToNow() = runTest {
        val kept = kept()
        val timeStore = object : io.github.nikitasud.latentjam.history.FavoriteTimeStore {
            var lines: List<String> = emptyList()
            override suspend fun read() = lines
            override suspend fun write(lines: List<String>) { this.lines = lines }
        }
        val favoriteTimes = io.github.nikitasud.latentjam.history.FavoriteTimes(timeStore)
        favoriteTimes.update(listOf(TrackId("original")), emptyList(), 123_456L)

        val library = Library(listOf(pair("original", "copy")))
        val mover = SupersededTracks(library, kept.playlists, kept.favorites, kept.history, favoriteTimes = favoriteTimes)
        mover.settle(authoritative = true)

        // Simulate launchFavoriteRecorder observing the replacement at a much later clock timestamp.
        favoriteTimes.update(listOf(TrackId("copy")), listOf(TrackId("original")), 999_999L)
        assertEquals(mapOf(TrackId("copy") to 123_456L), favoriteTimes.all())
    }

    @Test
    fun aHiddenSongWhoseFileWasOnlyNumberedAnewTakesEverythingWithIt() = runTest {
        // The library has hidden it under its new id: it is the same file, and what was kept for it is not left behind.
        val kept = kept()
        val library = Library(listOf(pair("original", "copy").copy(sameFile = true)), hidden = setOf(id("copy")))

        // No list shows it, so it is not among the tracks shown either.
        kept.mover(library).settle(authoritative = true, shown = { false })

        assertEquals(listOf("a", "copy", "b"), kept.rows("Morning"))
        assertEquals(ids("a", "copy"), kept.favorites.all())
        assertEquals(4, kept.plays("copy"))
        assertEquals(listOf(pair("original", "copy").copy(sameFile = true)), library.forgotten)
    }

    @Test
    fun aHiddenSongNumberedAnewWaitsUntilItIsHiddenUnderItsNewId() = runTest {
        // Settled before that, nothing would say any more that the file is a hidden one.
        val kept = kept()
        val library = Library(listOf(pair("original", "copy").copy(sameFile = true)), hidden = setOf(id("original")))
        val mover = kept.mover(library)

        mover.settle(authoritative = true)
        assertEquals(listOf("a", "original", "b"), kept.rows("Morning"))
        assertTrue(library.forgotten.isEmpty())

        library.hidden = setOf(id("copy"))
        mover.settle(authoritative = true, shown = { false })
        assertEquals(listOf("a", "copy", "b"), kept.rows("Morning"))
        assertEquals(1, library.forgotten.size)
    }
}
