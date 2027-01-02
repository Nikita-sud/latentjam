/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.history.DefaultFavorites
import io.github.nikitasud.latentjam.history.DefaultListeningHistory
import io.github.nikitasud.latentjam.history.Favorites
import io.github.nikitasud.latentjam.history.FavoritesStore
import io.github.nikitasud.latentjam.history.DefaultRecentSearches
import io.github.nikitasud.latentjam.history.HistoryStore
import io.github.nikitasud.latentjam.history.ListenEvent
import io.github.nikitasud.latentjam.history.ListeningHistory
import io.github.nikitasud.latentjam.history.ListenOrigin
import io.github.nikitasud.latentjam.history.PickSurface
import io.github.nikitasud.latentjam.history.ListenStart
import io.github.nikitasud.latentjam.history.moveListens
import io.github.nikitasud.latentjam.history.RecentSearchStore
import io.github.nikitasud.latentjam.history.SmartExclusionStore
import io.github.nikitasud.latentjam.history.SmartExclusions
import io.github.nikitasud.latentjam.library.AlbumSort
import io.github.nikitasud.latentjam.library.DefaultPlaylists
import io.github.nikitasud.latentjam.library.LibrarySource
import io.github.nikitasud.latentjam.library.MusicLibrary
import io.github.nikitasud.latentjam.library.Playlist
import io.github.nikitasud.latentjam.library.PlaylistSort
import io.github.nikitasud.latentjam.library.PlaylistStore
import io.github.nikitasud.latentjam.library.SongSort
import io.github.nikitasud.latentjam.library.SongSortDirection
import io.github.nikitasud.latentjam.library.SupersededTrack
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.coroutines.test.runTest
import kotlin.test.Test
import kotlin.test.assertContains
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertTrue

/** What Settings does for an export and for a restore, with the file as one text. */
internal suspend fun LocalBackupService.exportEncoded(): String = LocalBackupCodec.encode(capture())

internal suspend fun LocalBackupService.importEncoded(
    encoded: String,
    mode: LocalBackupRestoreMode,
    sections: LocalBackupSections = LocalBackupSections(),
): LocalBackupRestoreReport = restore(LocalBackupCodec.decode(encoded), mode, sections)

internal class LocalBackupTest {

    @Test
    fun aBackupPreservesBothOrdersAndOneWithoutPagePreferencesKeepsTheDevices() = runTest {
        val a = TrackDescriptor(id = TrackId("a"), title = "A")
        val b = TrackDescriptor(id = TrackId("b"), title = "B")
        val source = fixture(listOf(a, b))
        source.playlists.replaceAll(listOf(io.github.nikitasud.latentjam.library.Playlist("p", "Mix",
            listOf("a", "b", "a"), addedTrackIds = listOf("a", "a", "b"))))
        val destination = fixture(listOf(a, b))
        destination.settings.setPlaylistSortOrders(PlaylistSortOrders(playlists = mapOf(
            "p" to SortChoice(io.github.nikitasud.latentjam.library.PlaylistSort.RECENT, SongSortDirection.DESCENDING),
        )))
        destination.service.importEncoded(countless(source.service.exportEncoded()), LocalBackupRestoreMode.REPLACE)
        assertEquals(listOf("a", "b", "a"), destination.playlists.all().single().trackIds)
        assertEquals(listOf("a", "a", "b"), destination.playlists.all().single().addedTrackIds)
        assertEquals(io.github.nikitasud.latentjam.library.PlaylistSort.RECENT,
            destination.settings.playlistSortOrders.value.forPlaylist("p").sort)
        destination.service.importEncoded(source.service.exportEncoded(), LocalBackupRestoreMode.MERGE)
        assertEquals(listOf("a", "b", "a"), destination.playlists.all().single().trackIds)
    }


    /** The finder's hide-merge of [copy] into [kept]: its rows, heart and listens move, it is hidden, and that is remembered. */
    private suspend fun Fixture.mergeCopies(copy: TrackDescriptor, kept: TrackDescriptor) {
        mergeDuplicateGroup(listOf(kept, copy), kept, playlists, favorites, history) { library.hide(it.id) }
        DuplicateMerges.rememberIn(settings, listOf(copy.id to kept.id))
    }

    @Test
    fun aBackupFromBeforeAMergeBringsTheCopysListenBackOnceUnderTheSurvivor() = runTest {
        val copy = track("copy", "Song", "Band", "Album", 200_000)
        val kept = track("kept", "Song", "Band", "Album Remastered", 200_000)
        val device = fixture(listOf(copy, kept))
        device.history.record(event(copy.id, 1_000))
        val before = device.service.exportEncoded()
        device.history.moveListens(setOf(copy.id), kept.id)
        device.library.hide(copy.id)
        DuplicateMerges.rememberIn(device.settings, listOf(copy.id to kept.id))
        assertEquals(listOf(event(kept.id, 1_000)), device.history.allEvents())

        // Restored into what is there, twice: the file names the listen under the copy, which the library still knows.
        repeat(2) {
            device.service.importEncoded(before, LocalBackupRestoreMode.MERGE)
            assertEquals(listOf(event(kept.id, 1_000)), device.history.allEvents())
        }
        assertEquals(1, device.history.stats().getValue(kept.id).plays)
        assertNull(device.history.stats()[copy.id])
    }

    @Test
    fun aHeardListenIsNotJoinedByItsImportedFormFromABackup() = runTest {
        val song = track("song", "Song", "Band", "Album", 200_000)
        val device = fixture(listOf(song))
        val imported = ListenEvent(song.id, 1_600_000_030_000, 200_000, 200_000, completed = true, skipped = false)
        val other = imported.copy(startedAtMs = 1_600_090_000_000)
        device.history.replace(listOf(imported, other))
        val backup = device.service.exportEncoded()
        // A sync since then found that the listen was heard in the app on another device.
        val heard = ListenEvent(song.id, 1_600_000_000_321, 150_000, 200_000, completed = false, skipped = false, listenedMs = 149_000)
        device.history.replace(listOf(heard, other))
        repeat(2) {
            device.service.importEncoded(backup, LocalBackupRestoreMode.MERGE)
            assertEquals(listOf(heard, other), device.history.allEvents())
        }
    }

    @Test
    fun aBackupMadeWhileCopiesAreMergedHoldsTheStateOfOneMoment() = runTest {
        val copy = track("copy", "Song", "Band", "Album", 200_000)
        val kept = track("kept", "Song", "Band", "Album Remastered", 200_000)
        val device = fixture(listOf(copy, kept))
        device.playlists.replaceAll(listOf(Playlist("p", "Mix", listOf("copy"))))
        val group = describeDuplicateGroup(listOf(kept, copy), emptyMap(), emptySet(), emptyMap())
        var merge: kotlinx.coroutines.Job? = null
        // The merge is started when the backup has read the playlists, and gets all the time it needs, if it may run.
        val playlists = object : io.github.nikitasud.latentjam.library.Playlists by device.playlists {
            override suspend fun all(): List<Playlist> = device.playlists.all().also {
                merge = launch {
                    mergeDuplicatesToTheEnd(
                        listOf(group to group.copy(kept.id)!!), false, device.playlists, device.favorites, device.history,
                        onHideTracks = { copies -> copies.forEach { device.library.hide(it.id) } },
                        onDeleteTracks = {}, onDataChanged = {}, mayKeepOnly = { _, _ -> true },
                    )
                }
                withContext(Dispatchers.Default) { withTimeoutOrNull(500) { merge?.join() } }
            }
        }
        val made = LocalBackupService(
            device.settings, playlists, device.history, device.searches, device.library, device.exclusions, device.favorites,
        ).capture()
        merge?.join()
        assertEquals(setOf(copy.id), device.library.hiddenTrackIds())
        val rows = made.playlists.single().trackReferenceIds
        assertTrue(rows.none { it in made.hiddenTrackReferenceIds }, "$rows are hidden: ${made.hiddenTrackReferenceIds}")
    }

    @Test
    fun aMergeOfCopiesDuringARestoreLeavesEveryListenOnceUnderTheSurvivor() = runTest {
        val copy = track("copy", "Song", "Band", "Album", 200_000)
        val kept = track("kept", "Song", "Band", "Album Remastered", 200_000)
        for (mode in LocalBackupRestoreMode.entries) for (rewritten in listOf(false, true)) {
            val device = fixture(listOf(copy, kept))
            device.history.record(event(copy.id, 1_000))
            val backup = device.service.exportEncoded()
            val move = mapOf(copy.id to kept.id)
            // As the restore goes to write the listens: the move is only noted, or has been made.
            val history = object : ListeningHistory by device.history {
                private suspend fun moved() {
                    if (rewritten) device.history.moveListens(move) else ListenMoves.note(move)
                }
                override suspend fun replace(events: List<ListenEvent>) { moved(); device.history.replace(events) }
                override suspend fun merge(
                    imported: List<ListenEvent>,
                    maxEvents: Int,
                    combine: (existing: List<ListenEvent>, imported: List<ListenEvent>) -> List<ListenEvent>,
                ): Int {
                    moved()
                    return device.history.merge(imported, maxEvents, combine)
                }
            }
            LocalBackupService(
                device.settings, device.playlists, history, device.searches, device.library, device.exclusions, device.favorites,
            ).importEncoded(backup, mode)
            if (!rewritten) device.history.moveListens(move)
            assertEquals(listOf(event(kept.id, 1_000)), device.history.allEvents(), "$mode, rewritten $rewritten")
        }
    }

    @Test
    fun aBackupFromBeforeAMergeLeavesNoListenWithAHiddenCopyThatHasAnotherIdNow() = runTest {
        val copy = track("copy", "Song", "Band", "Album", 200_000)
        val kept = track("kept", "Song", "Band", "Album Remastered", 200_000)
        val before = fixture(listOf(copy, kept))
        before.history.record(event(copy.id, 1_000))
        val backup = before.service.exportEncoded()

        // The copy was merged into the other and hidden, and a rebuilt media database gave its file another number.
        val again = copy.copy(id = TrackId("again"))
        val device = fixture(listOf(again, kept))
        device.history.record(event(kept.id, 1_000))
        device.library.hide(again.id)
        DuplicateMerges.rememberIn(device.settings, listOf(copy.id to kept.id))
        DuplicateMerges.supersededIn(device.settings, listOf(copy.id to again.id), device.library::hiddenTrackIds)
        device.service.importEncoded(backup, LocalBackupRestoreMode.MERGE)
        assertEquals(listOf(event(kept.id, 1_000)), device.history.allEvents())
    }

    @Test
    fun aBackupFromBeforeAMergeBringsTheCopysHeartAndRowsToTheSurvivor() = runTest {
        val copy = track("copy", "Song", "Band", "Album", 200_000)
        val kept = track("kept", "Song", "Band", "Album Remastered", 200_000)
        val other = track("other", "Else", "Band", "Album", 100_000)
        val device = fixture(listOf(copy, kept, other))
        device.favorites.replace(listOf(copy.id, other.id))
        device.playlists.replaceAll(listOf(
            io.github.nikitasud.latentjam.library.Playlist("both", "Both", listOf("copy", "other", "kept"),
                addedTrackIds = listOf("kept", "copy", "other")),
            io.github.nikitasud.latentjam.library.Playlist("one", "One", listOf("other", "copy"),
                addedTrackIds = listOf("other", "copy")),
        ))
        val before = device.service.exportEncoded()
        device.mergeCopies(copy, kept)
        val merged = device.playlists.all().associate { it.id to (it.trackIds to it.addedTrackIds) }
        assertEquals(listOf("kept", "other"), merged.getValue("both").first)
        assertEquals(listOf("other", "kept"), merged.getValue("one").first)

        for (mode in listOf(LocalBackupRestoreMode.MERGE, LocalBackupRestoreMode.MERGE, LocalBackupRestoreMode.REPLACE)) {
            // The hidden list stays as the merge left it: the copy is still no track of its own.
            device.service.importEncoded(before, mode, LocalBackupSections(hiddenTracks = false))
            assertEquals(setOf(kept.id, other.id), device.favorites.all().toSet(), "$mode")
            val restored = device.playlists.all().associate { it.id to (it.trackIds to it.addedTrackIds) }
            assertEquals(setOf("kept", "other"), restored.getValue("both").first.toSet(), "$mode")
            assertEquals(2, restored.getValue("both").first.size, "$mode")
            assertEquals(2, restored.getValue("both").second.size, "$mode")
            assertEquals(listOf("other", "kept"), restored.getValue("one").first, "$mode")
            assertEquals(listOf("other", "kept"), restored.getValue("one").second, "$mode")
        }
    }

    @Test
    fun aRestoreDoesNotHideTheKeptCopyInPlaceOfAHiddenOneThatIsGone() = runTest {
        val kept = track("kept", "Song", "Band", "Album", 200_000)
        val copy = track("copy", "Song", "Band", "Album", 200_900)
        val other = track("other", "Else", "Band", "Album", 100_000)
        val source = fixture(listOf(kept, copy, other))
        source.favorites.replace(listOf(copy.id))
        source.mergeCopies(copy, kept)
        source.library.hide(other.id)
        val backup = source.service.exportEncoded()

        for (mode in LocalBackupRestoreMode.entries) {
            // The same phone after the copy's file was deleted, and another phone that got the kept file alone.
            for (id in listOf("kept", "901")) {
                val device = fixture(listOf(kept.copy(id = TrackId(id)), other))
                device.service.importEncoded(backup, mode)
                assertEquals(setOf(other.id), device.library.hiddenTrackIds(), "$mode $id")
                assertEquals(listOf(TrackId(id)), device.favorites.all(), "$mode $id")
            }
            // Both files there, under other ids: the hidden one is hidden, and only it.
            val both = fixture(listOf(kept.copy(id = TrackId("901")), copy.copy(id = TrackId("902")), other))
            both.service.importEncoded(backup, mode)
            assertEquals(setOf(TrackId("902"), other.id), both.library.hiddenTrackIds(), "$mode")
        }
    }

    @Test
    fun aMergedPairNothingElseNamesIsNotHiddenByARestoreEither() = runTest {
        val kept = track("kept", "Song", "Band", "Album", 200_000)
        val copy = track("copy", "Song", "Band", "Album", 200_900)
        val other = track("other", "Else", "Band", "Album", 100_000)
        val source = fixture(listOf(kept, copy, other))
        source.favorites.replace(listOf(other.id))
        source.mergeCopies(copy, kept)
        val backup = source.service.exportEncoded()
        // A backup written before the kept track was named beside its hidden copy.
        val older = LocalBackupCodec.decode(backup).let { it.copy(tracks = it.tracks.filter { ref -> ref.originalId != "kept" }) }

        for (mode in LocalBackupRestoreMode.entries) {
            val anotherPhone = fixture(listOf(kept.copy(id = TrackId("901")), other))
            anotherPhone.service.importEncoded(backup, mode)
            assertEquals(emptySet(), anotherPhone.library.hiddenTrackIds(), "$mode")

            val samePhone = fixture(listOf(kept, other))
            DuplicateMerges.rememberIn(samePhone.settings, listOf(copy.id to kept.id))
            samePhone.service.restore(older, mode)
            assertEquals(emptySet(), samePhone.library.hiddenTrackIds(), "$mode")
        }
    }

    @Test
    fun aSongWhoseFileHasAnotherIdNowIsHiddenAndOutOfSmartAgainAfterARestore() = runTest {
        val hidden = track("5", "Hidden", "Band", "Album", 200_000)
        val excluded = track("6", "Excluded", "Band", "Album", 150_000)
        val other = track("7", "Else", "Band", "Album", 100_000)
        val before = fixture(listOf(hidden, excluded, other))
        before.library.hide(hidden.id)
        before.exclusions.excludeTrack(excluded.id)
        before.favorites.replace(listOf(other.id))
        val backup = before.service.exportEncoded()

        for (mode in LocalBackupRestoreMode.entries) {
            val device = fixture(listOf(hidden.copy(id = TrackId("105")), excluded.copy(id = TrackId("106")), other))
            device.library.hide(TrackId("105"))
            device.exclusions.excludeTrack(TrackId("106"))
            DuplicateMerges.supersededIn(
                device.settings, listOf(hidden.id to TrackId("105"), excluded.id to TrackId("106")),
                device.library::hiddenTrackIds,
            )
            device.service.importEncoded(backup, mode)
            assertEquals(setOf(TrackId("105")), device.library.hiddenTrackIds(), "$mode")
            assertEquals(setOf(TrackId("106")), device.exclusions.load().trackIds, "$mode")
        }
    }

    @Test
    fun aSongAnEarlierReleaseFollowedToAnotherIdIsOutOfSmartAgainAfterAReplace() = runTest {
        val excluded = track("6", "Excluded", "Band", "Album", 150_000)
        val other = track("7", "Else", "Band", "Album", 100_000)
        val before = fixture(listOf(excluded, other))
        before.exclusions.excludeTrack(excluded.id)
        before.favorites.replace(listOf(other.id))
        val backup = before.service.exportEncoded()

        for (known in listOf(true, false)) {
            val device = fixture(listOf(excluded.copy(id = TrackId("106")), other))
            device.exclusions.excludeTrack(TrackId("106"))
            // As releases 0.9.7 to 0.9.9 wrote it: "6" and "106" in hex.
            device.settings.writeDuplicateMergesPayload("m1|36|313036")
            if (known) device.library.followed = listOf(SupersededTrack(excluded.id, TrackId("106")))
            device.service.importEncoded(backup, LocalBackupRestoreMode.REPLACE)
            assertEquals(if (known) setOf(TrackId("106")) else emptySet(), device.exclusions.load().trackIds, "$known")
        }
    }

    @Test
    fun aRestoreDoesNotExcludeTheKeptCopyFromSmartInPlaceOfAnExcludedOneThatIsGone() = runTest {
        val kept = track("kept", "Song", "Band", "Album", 200_000)
        val copy = track("copy", "Song", "Band", "Album", 200_900)
        val other = track("other", "Else", "Band", "Album", 100_000)
        val source = fixture(listOf(kept, copy, other))
        source.favorites.replace(listOf(kept.id))
        source.exclusions.excludeTrack(copy.id)
        source.exclusions.excludeTrack(other.id)
        val backup = source.service.exportEncoded()

        for (mode in LocalBackupRestoreMode.entries) {
            val device = fixture(listOf(kept, other))
            device.service.importEncoded(backup, mode)
            assertEquals(setOf(other.id), device.exclusions.load().trackIds, "$mode")
            // Both files there, under other ids: the excluded one stays excluded.
            val both = fixture(listOf(kept.copy(id = TrackId("901")), copy.copy(id = TrackId("902")), other))
            both.service.importEncoded(backup, mode)
            assertEquals(setOf(TrackId("902"), other.id), both.exclusions.load().trackIds, "$mode")
        }
    }

    @Test
    fun aKeptCopyThatIsItselfOutOfSmartStaysOutBesideItsHiddenOne() = runTest {
        val kept = track("kept", "Song", "Band", "Album", 200_000)
        val copy = track("copy", "Song", "Band", "Album", 200_900)
        val other = track("other", "Else", "Band", "Album", 100_000)
        val source = fixture(listOf(kept, copy, other))
        source.mergeCopies(copy, kept)
        source.exclusions.excludeTrack(kept.id)
        val backup = source.service.exportEncoded()

        for (mode in LocalBackupRestoreMode.entries) {
            val device = fixture(listOf(kept.copy(id = TrackId("901")), other))
            device.service.importEncoded(backup, mode)
            assertEquals(setOf(TrackId("901")), device.exclusions.load().trackIds, "$mode")
            assertEquals(emptySet(), device.library.hiddenTrackIds(), "$mode")
        }
    }

    @Test
    fun aSongWhoseMergedCopyWasDeletedStandsInARestoredPlaylistOnce() = runTest {
        val copy = track("copy", "Song", "Band", "Album", 200_900)
        val kept = track("kept", "Song", "Band", "Album", 200_000)
        val other = track("other", "Else", "Band", "Album", 100_000)
        fun list(id: String, rows: List<String>, added: List<String> = rows) = Playlist(id, id, rows, addedTrackIds = added)
        val before = fixture(listOf(copy, kept, other))
        before.playlists.replaceAll(listOf(
            list("both", listOf("copy", "other", "kept"), added = listOf("kept", "copy", "other")),
            // The listener's own repeats stay, whichever copy stands first.
            list("twice", listOf("copy", "kept", "other", "kept")),
            list("again", listOf("copy", "other", "copy")),
        ))
        val backup = before.service.exportEncoded()

        for (mode in LocalBackupRestoreMode.entries) {
            val device = fixture(listOf(kept, other))
            // What the merge with deletion left of the first playlist.
            device.playlists.replaceAll(listOf(list("both", listOf("kept", "other"))))
            repeat(2) { device.service.importEncoded(backup, mode) }
            val restored = device.playlists.all().associateBy { it.id }
            assertEquals(listOf("kept", "other"), restored.getValue("both").trackIds, "$mode")
            assertEquals(listOf("kept", "other"), restored.getValue("both").addedTrackIds, "$mode")
            assertEquals(listOf("kept", "other", "kept"), restored.getValue("twice").trackIds, "$mode")
            assertEquals(listOf("kept", "other", "kept"), restored.getValue("again").trackIds, "$mode")

            // Both files there: every row is its own.
            val both = fixture(listOf(copy, kept, other))
            both.service.importEncoded(backup, mode)
            assertEquals(listOf("copy", "kept", "other", "kept"), both.playlists.all().single { it.id == "twice" }.trackIds)
        }
    }

    @Test
    fun aReplaceRestoreMapsAMergedCopyThatStaysHiddenAndLeavesOneItShowsAgain() = runTest {
        val copy = track("copy", "Song", "Band", "Album", 200_000)
        val kept = track("kept", "Song", "Band", "Album Remastered", 200_000)
        val device = fixture(listOf(copy, kept))
        device.history.record(event(copy.id, 1_000))
        device.history.record(event(kept.id, 5_000))
        val before = device.service.exportEncoded()
        device.mergeCopies(copy, kept)

        // The log alone replaced by the older file: the copy stays hidden, so its listen is the survivor's.
        device.service.importEncoded(before, LocalBackupRestoreMode.REPLACE, noSections().copy(listeningHistory = true))
        assertEquals(listOf(event(kept.id, 1_000), event(kept.id, 5_000)), device.history.allEvents())

        // Everything replaced: the file's hidden list is from before the merge, so the copy is shown again, a
        // track of its own with the listen the file gives it.
        device.service.importEncoded(before, LocalBackupRestoreMode.REPLACE)
        assertEquals(emptySet(), device.library.hiddenTrackIds())
        assertEquals(listOf(event(copy.id, 1_000), event(kept.id, 5_000)), device.history.allEvents())
    }

    @Test
    fun aMergeIsForgottenWhenItsCopyIsShownAgain() = runTest {
        val copy = track("copy", "Song", "Band", "Album", 200_000)
        val kept = track("kept", "Song", "Band", "Album Remastered", 200_000)
        val gone = track("gone", "Else", "Band", "Album", 100_000)
        val device = fixture(listOf(copy, kept, gone), visibleTrackIds = setOf(copy.id, kept.id), provenGone = setOf(gone.id))
        device.library.hide(copy.id)
        DuplicateMerges.rememberIn(device.settings, listOf(copy.id to kept.id, gone.id to kept.id))
        suspend fun shown(tracks: List<TrackDescriptor>) = DuplicateMerges.forgetShownIn(
            device.settings, tracks, device.library::hiddenTrackIds, device.library::missingTrackIds,
        )
        suspend fun survivorOf(track: TrackDescriptor) = DuplicateMerges.read(device.settings).survivorOf(track.id)

        // A library read before the merge still lists both: the copy is hidden now, the other one's file is gone.
        shown(listOf(copy, kept, gone))
        assertEquals(kept.id, survivorOf(copy))
        assertEquals(kept.id, survivorOf(gone))
        // The library as it is: neither is shown.
        shown(device.library.tracks())
        assertEquals(kept.id, survivorOf(copy))

        // The listener un-hides the copy: it is a track of its own again.
        device.library.unhide(copy.id)
        shown(device.library.tracks())
        assertEquals(copy.id, survivorOf(copy))
        assertEquals(kept.id, survivorOf(gone))
    }

    @Test
    fun backupRejectsMismatchedChronologyAndReadsLegacyPlaylistOrder() {
        val a = TrackDescriptor(TrackId("a"), title = "A")
        val b = TrackDescriptor(TrackId("b"), title = "B")
        val snapshot = emptySnapshot().copy(tracks = listOf(a.toReference(), b.toReference()),
            playlists = listOf(LocalBackupPlaylist("p", "Mix", 1, listOf("b", "a"),
                addedTrackReferenceIds = listOf("a", "b"))))
        assertEquals(snapshot, LocalBackupCodec.decode(LocalBackupCodec.encode(snapshot)))
        assertFailsWith<LocalBackupFormatException> { LocalBackupCodec.encode(snapshot.copy(formatVersion = 9)) }
        val encoded = LocalBackupCodec.encode(snapshot)
        for (broken in listOf(
            encoded.replace("P\ts70\ts4d6978\t1\t0\t2", "P\ts70\ts4d6978\t1\t0\t3"),
            encoded.replace("\ts62\ts61\ts61\ts62", "\ts62\ts61\ts61\ts61"),
        )) assertFailsWith<LocalBackupFormatException> { LocalBackupCodec.decode(broken) }
        val legacy = snapshot.copy(formatVersion = 9,
            playlists = listOf(LocalBackupPlaylist("p", "Mix", 1, listOf("b", "a"))))
        assertEquals(listOf("b", "a"), LocalBackupCodec.decode(LocalBackupCodec.encode(legacy))
            .playlists.single().addedTrackReferenceIds)
    }

    @Test
    fun backupMergeAppendsNewAdditionsWithoutRewritingEitherExistingOrder() = runTest {
        val tracks = listOf("a", "b", "c").map { TrackDescriptor(TrackId(it), title = it) }
        val source = fixture(tracks)
        val target = fixture(tracks)
        source.playlists.replaceAll(listOf(io.github.nikitasud.latentjam.library.Playlist("source", "Mix",
            listOf("c", "b", "a"), addedTrackIds = listOf("a", "b", "c"))))
        target.playlists.replaceAll(listOf(io.github.nikitasud.latentjam.library.Playlist("target", "Mix",
            listOf("b", "a"), addedTrackIds = listOf("a", "b"))))
        repeat(2) { target.service.importEncoded(source.service.exportEncoded(), LocalBackupRestoreMode.MERGE) }
        val merged = target.playlists.all().single()
        assertEquals(listOf("b", "a", "c"), merged.trackIds)
        assertEquals(listOf("a", "b", "c"), merged.addedTrackIds)
    }

    @Test
    fun codecRoundTripsUnicodeDelimitersAndEverySection() {
        val snapshot = LocalBackupSnapshot(
            createdAtMs = 1_234,
            settings = LocalBackupSettings(
                themeMode = ThemeMode.DARK,
                startPage = StartPage.FOR_YOU,
                trackColorMode = TrackColorMode.SMART,
                smartQueueLength = 40,
                saveListeningHistory = false,
                rememberSearches = true,
                includeNoveltyMixes = true,
                normalizeVolume = true,
                crossfadeSeconds = 7,
                pageLayout = PageLayout()
                    .withPageEnabled(StartPage.MAP, true)
                    .withPageEnabled(StartPage.GENRES, false)
                    .movePage(StartPage.ALBUMS, -4),
                artistVariety = 4,
                songSort = SortChoice(SongSort.RECENT, SongSortDirection.ASCENDING),
                albumSort = SortChoice(AlbumSort.ARTIST, SongSortDirection.DESCENDING),
                artistAlbumSort = SortChoice(AlbumSort.TITLE, SongSortDirection.DESCENDING),
                groupSortOrders = GroupSortOrders(genres = SongSortDirection.DESCENDING),
            ),
            tracks = listOf(
                LocalBackupTrackReference(
                    originalId = "file:\nКИНО\t1",
                    title = "Группа\nкрови",
                    artist = "КИНО | Kino",
                    album = null,
                    durationMs = 286_000,
                ),
            ),
            playlists = listOf(
                LocalBackupPlaylist(
                    id = "mix\t1",
                    name = "Для дороги\n🚗",
                    createdAtMs = 1_000,
                    trackReferenceIds = listOf("file:\nКИНО\t1"),
                    includeInSmart = true,
                ),
            ),
            listeningHistory = listOf(
                LocalBackupListenEvent(
                    trackReferenceId = "file:\nКИНО\t1",
                    startedAtMs = 1_100,
                    playedMs = 280_000,
                    trackDurationMs = 286_000,
                    completed = true,
                    skipped = false,
                    shuffleMode = "SMART\tlocal",
                    listenedMs = 275_000,
                ),
            ),
            recentSearches = listOf("русский рок\n80-е"),
            hiddenTrackReferenceIds = setOf("file:\nКИНО\t1"),
            smartExcludedTrackReferenceIds = setOf("file:\nКИНО\t1"),
            smartExcludedArtists = setOf("Не предлагать\tсейчас"),
        )

        val encoded = LocalBackupCodec.encode(snapshot)

        assertEquals(snapshot, LocalBackupCodec.decode(encoded))
        assertTrue(encoded.startsWith("LATENTJAM-LOCAL-BACKUP\t12\n"))
        assertFalse(encoded.contains("Группа крови"), "User strings must be safely encoded")
    }

    @Test
    fun groupOrderSurvivesBackupRestoreAndVersionSevenDefaultsToAscending() = runTest {
        val source = fixture(emptyList())
        val orders = GroupSortOrders(SongSortDirection.DESCENDING, SongSortDirection.DESCENDING)
        source.settings.setGroupSortOrders(orders)
        val destination = fixture(emptyList())
        destination.service.importEncoded(source.service.exportEncoded(), LocalBackupRestoreMode.REPLACE)
        assertEquals(orders, destination.settings.groupSortOrders.value)

        val legacy = emptySnapshot().copy(formatVersion = 7)
        val encoded = LocalBackupCodec.encode(legacy)
        assertFalse(encoded.lineSequence().any { it.startsWith("G\t") })
        destination.service.importEncoded(encoded, LocalBackupRestoreMode.REPLACE)
        assertEquals(GroupSortOrders(), destination.settings.groupSortOrders.value)
        assertFailsWith<LocalBackupFormatException> {
            LocalBackupCodec.encode(legacy.copy(settings = legacy.settings.copy(groupSortOrders = orders)))
        }
    }

    @Test
    fun appearanceSurvivesBackupRestoreAndOlderVersionsLeaveTheLookAlone() = runTest {
        val look = Appearance(
            customAccent = CUSTOM_ACCENT_PALETTE[6],
            pureBlack = true,
            cloud = CloudStrength.VIVID,
            cloudMotion = false,
            playerBackground = PlayerBackground.BLURRED_COVER,
            shape = ShapeStyle.SHARP,
            miniPlayer = MiniPlayerStyle.BAR,
            leftHanded = true,
            albumColumns = 3,
        )
        val source = fixture(emptyList())
        source.settings.setAppearance(look)
        source.settings.setPageHeaderStyle(PageHeaderStyle.PILLS)
        source.settings.setTrackColorMode(TrackColorMode.CUSTOM)
        val destination = fixture(emptyList())
        val encoded = source.service.exportEncoded()
        assertTrue(encoded.lineSequence().any { it.startsWith("K\t") && it.endsWith("\tpills") })
        destination.service.importEncoded(encoded, LocalBackupRestoreMode.REPLACE)
        assertEquals(look, destination.settings.appearance.value)
        assertEquals(PageHeaderStyle.PILLS, destination.settings.pageHeaderStyle.value)
        assertEquals(TrackColorMode.CUSTOM, destination.settings.trackColorMode.value)

        // A v10 file has no look record: it knows nothing of the look, so restoring it keeps the
        // one chosen since, as an older file leaves favourites alone.
        val legacy = emptySnapshot().copy(formatVersion = 10)
        val legacyEncoded = LocalBackupCodec.encode(legacy)
        assertFalse(legacyEncoded.lineSequence().any { it.startsWith("K\t") })
        destination.service.importEncoded(legacyEncoded, LocalBackupRestoreMode.REPLACE)
        assertEquals(look, destination.settings.appearance.value)
        assertEquals(PageHeaderStyle.PILLS, destination.settings.pageHeaderStyle.value)
        assertEquals(TrackColorMode.DYNAMIC, destination.settings.trackColorMode.value)
        // An older build would refuse "custom" or simply lose the look, so v10 cannot carry them.
        for (settings in listOf(
            legacy.settings.copy(appearance = look),
            legacy.settings.copy(pageHeaderStyle = PageHeaderStyle.MENU),
            legacy.settings.copy(trackColorMode = TrackColorMode.CUSTOM),
        )) {
            assertFailsWith<LocalBackupFormatException> { LocalBackupCodec.encode(legacy.copy(settings = settings)) }
        }
    }

    @Test
    fun theSmartSwitchAndLearnFromHabitsSurviveBackupRestore() = runTest {
        val source = fixture(emptyList())
        source.settings.setSmartEnabled(false)
        source.settings.setLearnFromHabits(false)
        val encoded = source.service.exportEncoded()

        val destination = fixture(emptyList())
        destination.service.importEncoded(encoded, LocalBackupRestoreMode.REPLACE)
        assertFalse(destination.settings.smartEnabled.value)
        assertFalse(destination.settings.learnFromHabits.value)

        // They travel as two more keys of the look record, which 0.9.5 reads key by key: its reader
        // (decodeAppearance, unchanged) gives the same look and the record keeps its three fields.
        val record = encoded.lineSequence().single { it.startsWith("K\t") }.split('\t')
        assertEquals(3, record.size)
        val look = record[1].drop(1).chunked(2).map { it.toInt(16).toByte() }.toByteArray().decodeToString()
        assertContains(look, ";smart=false")
        assertContains(look, ";habits=false")
        assertEquals(source.settings.appearance.value, decodeAppearance(look))

        // A file that says nothing of them (0.9.5 and older) leaves both as they are.
        val older = encoded.lineSequence().joinToString("\n") { line ->
            if (line.startsWith("K\t")) "K\ts${encodeAppearance(Appearance()).hex()}\tdots" else line
        }
        destination.settings.setSmartEnabled(true)
        destination.service.importEncoded(older, LocalBackupRestoreMode.REPLACE)
        assertTrue(destination.settings.smartEnabled.value)
        assertFalse(destination.settings.learnFromHabits.value)
    }

    @Test
    fun theSmartCrossfadeSwitchSurvivesBackupRestoreWithoutANewFormatVersion() = runTest {
        val source = fixture(emptyList())
        source.settings.setAdaptiveCrossfade(true)
        val encoded = source.service.exportEncoded()

        val destination = fixture(emptyList())
        destination.service.importEncoded(encoded, LocalBackupRestoreMode.REPLACE)
        assertTrue(destination.settings.adaptiveCrossfade.value)

        // One more key of the look record, as the SMART switch is: the file keeps the version 0.9.5 reads.
        assertTrue(encoded.startsWith("LATENTJAM-LOCAL-BACKUP\t12\n"))
        val record = encoded.lineSequence().single { it.startsWith("K\t") }.split('\t')
        assertEquals(3, record.size)
        val look = record[1].drop(1).chunked(2).map { it.toInt(16).toByte() }.toByteArray().decodeToString()
        assertContains(look, ";adaptive_crossfade=true")
        assertEquals(source.settings.appearance.value, decodeAppearance(look))

        // A file that says nothing of it (0.9.5 and older) leaves the switch as it is.
        val older = encoded.lineSequence().joinToString("\n") { line ->
            if (line.startsWith("K\t")) "K\ts${encodeAppearance(Appearance()).hex()}\tdots" else line
        }
        destination.service.importEncoded(older, LocalBackupRestoreMode.REPLACE)
        assertTrue(destination.settings.adaptiveCrossfade.value)
        destination.settings.setAdaptiveCrossfade(false)
        destination.service.importEncoded(older, LocalBackupRestoreMode.REPLACE)
        assertFalse(destination.settings.adaptiveCrossfade.value)
    }

    @Test
    fun theFoldersMarkedAsAlbumsSurviveBackupRestoreWithoutANewFormatVersion() = runTest {
        val live = "external_primary:Music/Live; 1994 = \"Unplugged\""
        val card = "1a2b-3c4d:Музыка/Концерт"
        val source = fixture(emptyList())
        source.settings.setAlbumFolders(setOf(live, card))
        val encoded = source.service.exportEncoded()

        val destination = fixture(emptyList())
        destination.settings.setAlbumFolders(setOf("external_primary:Old"))
        destination.service.importEncoded(encoded, LocalBackupRestoreMode.REPLACE)
        assertEquals(setOf(live, card), destination.settings.albumFolders.value)

        // One more key of the look record, as the switches are: the file keeps the version 0.9.5 and 0.9.6 read,
        // and their reader (decodeAppearance, unchanged) gives the same look whatever a folder is called.
        assertTrue(encoded.startsWith("LATENTJAM-LOCAL-BACKUP\t12\n"))
        val record = encoded.lineSequence().single { it.startsWith("K\t") }.split('\t')
        assertEquals(3, record.size)
        val look = record[1].drop(1).chunked(2).map { it.toInt(16).toByte() }.toByteArray().decodeToString()
        assertContains(look, ";album_folders=" + AlbumFolders.encode(setOf(live, card)))
        assertEquals(source.settings.appearance.value, decodeAppearance(look))
        // The switches beside it are read as before.
        assertEquals(source.settings.smartEnabled.value, LocalBackupCodec.decode(encoded).settings.smartEnabled)

        // Merged into what the device holds, the marks of both stay.
        val merged = fixture(emptyList())
        merged.settings.setAlbumFolders(setOf("external_primary:Old"))
        merged.service.importEncoded(encoded, LocalBackupRestoreMode.MERGE)
        assertEquals(setOf("external_primary:Old", live, card), merged.settings.albumFolders.value)

        // A file that says nothing of them (0.9.6 and older) leaves the marks as they are.
        val older = encoded.lineSequence().joinToString("\n") { line ->
            if (line.startsWith("K\t")) "K\ts${encodeAppearance(Appearance()).hex()}\tdots" else line
        }
        destination.service.importEncoded(older, LocalBackupRestoreMode.REPLACE)
        assertEquals(setOf(live, card), destination.settings.albumFolders.value)

        // A backup made with none marked says so, and a restore that replaces takes the marks away.
        val none = fixture(emptyList()).service.exportEncoded()
        destination.service.importEncoded(none, LocalBackupRestoreMode.REPLACE)
        assertEquals(emptySet(), destination.settings.albumFolders.value)
    }

    @Test
    fun savedEqualizerPresetsSurviveBackupRestoreWithoutANewFormatVersion() = runTest {
        val iem = CustomEqualizerPreset("IEM; \"Moondrop\" = 1", listOf(-300, -200, 0, 0, 100, 200, 300, 0, -100, -1500), 250)
        val buds = CustomEqualizerPreset("Наушники", List(10) { 100 * it }, 0)
        val source = fixture(emptyList())
        source.settings.setCustomEqualizerPresets(listOf(iem, buds))
        val encoded = source.service.exportEncoded()
        assertTrue(encoded.startsWith("LATENTJAM-LOCAL-BACKUP\t12\n"))
        val record = encoded.lineSequence().single { it.startsWith("K\t") }.split('\t')
        val look = record[1].drop(1).chunked(2).map { it.toInt(16).toByte() }.toByteArray().decodeToString()
        assertContains(look, ";eq_presets=" + CustomEqualizerPresets.encode(listOf(iem, buds)))
        assertEquals(source.settings.appearance.value, decodeAppearance(look))

        val destination = fixture(emptyList())
        val old = CustomEqualizerPreset("Old", List(10) { 0 }, 0)
        destination.settings.setCustomEqualizerPresets(listOf(old))
        destination.service.importEncoded(encoded, LocalBackupRestoreMode.REPLACE)
        assertEquals(listOf(iem, buds), destination.settings.customEqualizerPresets.value)

        // A merge keeps the device's presets, its own curve under a shared name included, and adds the others.
        val merged = fixture(emptyList())
        val ownBuds = CustomEqualizerPreset("НАУШНИКИ", List(10) { -100 }, 0)
        merged.settings.setCustomEqualizerPresets(listOf(old, ownBuds))
        merged.service.importEncoded(encoded, LocalBackupRestoreMode.MERGE)
        assertEquals(listOf(old, ownBuds, iem), merged.settings.customEqualizerPresets.value)

        // A file that says nothing of them (0.9.7 and older) leaves them as they are.
        val older = encoded.lineSequence().joinToString("\n") { line ->
            if (line.startsWith("K\t")) "K\ts${encodeAppearance(Appearance()).hex()}\tdots" else line
        }
        destination.service.importEncoded(older, LocalBackupRestoreMode.REPLACE)
        assertEquals(listOf(iem, buds), destination.settings.customEqualizerPresets.value)

        // A backup made with none saved says so, and a restore that replaces takes them away.
        destination.service.importEncoded(fixture(emptyList()).service.exportEncoded(), LocalBackupRestoreMode.REPLACE)
        assertEquals(emptyList(), destination.settings.customEqualizerPresets.value)
    }

    @Test
    fun savedEqualizerPresetsRoundTripInTheCodecAndAForeignValueIsIgnored() {
        val base = emptySnapshot()
        val presets = listOf(CustomEqualizerPreset("A", List(10) { 0 }, 1000))
        for (value in listOf(null, emptyList(), presets)) {
            val snapshot = base.copy(settings = base.settings.copy(customEqualizerPresets = value))
            assertEquals(snapshot, LocalBackupCodec.decode(LocalBackupCodec.encode(snapshot)))
        }
        val encoded = LocalBackupCodec.encode(base.copy(settings = base.settings.copy(customEqualizerPresets = presets)))
        val foreign = encoded.lineSequence().joinToString("\n") { line ->
            if (!line.startsWith("K\t")) line else {
                val fields = line.split('\t')
                val look = fields[1].drop(1).chunked(2).map { it.toInt(16).toByte() }.toByteArray().decodeToString()
                listOf("K", "s" + look.replace(";eq_presets=", ";eq_presets=ZZ;x=").hex(), fields[2]).joinToString("\t")
            }
        }
        assertNull(LocalBackupCodec.decode(foreign).settings.customEqualizerPresets)
    }

    @Test
    fun theMarkedFoldersRoundTripInTheCodec() {
        val base = emptySnapshot()
        for (folders in listOf(null, emptySet(), setOf("external_primary:Music/Live", ":Imported/Live"))) {
            val snapshot = base.copy(settings = base.settings.copy(albumFolders = folders))
            assertEquals(snapshot, LocalBackupCodec.decode(LocalBackupCodec.encode(snapshot)))
        }
        // Before the look record existed there is nowhere to carry them.
        val legacy = base.copy(formatVersion = 10, settings = base.settings.copy(albumFolders = setOf("external_primary:Music")))
        assertNull(LocalBackupCodec.decode(LocalBackupCodec.encode(legacy)).settings.albumFolders)
    }

    @Test
    fun theOutputLevelsTravelInABackupWithoutANewFormatVersion() = runTest {
        // Two outputs as the player writes them: hex of the output's key, a colon, the level in millibels.
        val levels = "7573623a63783331393933:-1800,737065616b6572:0"
        fun serviceOf(fixture: Fixture, capture: () -> String?, restored: MutableList<String>) = LocalBackupService(
            fixture.settings, fixture.playlists, fixture.history, fixture.searches, fixture.library, fixture.exclusions,
            fixture.favorites,
            captureOutputLevels = capture,
            restoreOutputLevels = { restored += it },
        )
        val source = fixture(emptyList())
        val encoded = serviceOf(source, { levels }, mutableListOf()).exportEncoded()

        // One more key of the look record: the file keeps the version older builds read, and their reader of the
        // look (decodeAppearance, unchanged) gives the same look with the key in the list.
        assertTrue(encoded.startsWith("LATENTJAM-LOCAL-BACKUP\t12\n"))
        val record = encoded.lineSequence().single { it.startsWith("K\t") }.split('\t')
        assertEquals(3, record.size)
        val look = record[1].drop(1).chunked(2).map { it.toInt(16).toByte() }.toByteArray().decodeToString()
        assertContains(look, ";output_levels=$levels")
        assertEquals(source.settings.appearance.value, decodeAppearance(look))
        assertEquals(source.settings.smartEnabled.value, LocalBackupCodec.decode(encoded).settings.smartEnabled)
        assertEquals(source.settings.albumFolders.value, LocalBackupCodec.decode(encoded).settings.albumFolders)

        // Replacing or merging, the levels are handed to the player, which keeps the lower one per output.
        for (mode in LocalBackupRestoreMode.entries) {
            val restored = mutableListOf<String>()
            serviceOf(fixture(emptyList()), { null }, restored).importEncoded(encoded, mode)
            assertEquals(listOf(levels), restored, "$mode")
        }

        // A file that says nothing of them (0.9.7 and older, or made with none set) restores as before and
        // leaves the levels alone.
        val older = encoded.lineSequence().joinToString("\n") { line ->
            if (line.startsWith("K\t")) "K\ts${encodeAppearance(Appearance()).hex()}\tdots" else line
        }
        val none = serviceOf(fixture(emptyList()), { null }, mutableListOf()).exportEncoded()
        assertFalse(none.lineSequence().single { it.startsWith("K\t") }.contains(";output_levels=".hex()))
        for (file in listOf(older, none)) {
            val restored = mutableListOf<String>()
            val destination = fixture(emptyList())
            destination.settings.setAlbumFolders(setOf("external_primary:Old"))
            serviceOf(destination, { null }, restored).importEncoded(file, LocalBackupRestoreMode.MERGE)
            assertEquals(emptyList(), restored)
            assertEquals(setOf("external_primary:Old"), destination.settings.albumFolders.value)
        }
    }

    @Test
    fun onlyAWellFormedLineOfOutputLevelsEntersOrLeavesABackup() {
        val base = emptySnapshot()
        for (levels in listOf(null, "7573623a63783331393933:-1800", "757362:-600,7769726564:-2400")) {
            val snapshot = base.copy(settings = base.settings.copy(outputLevels = levels))
            assertEquals(snapshot, LocalBackupCodec.decode(LocalBackupCodec.encode(snapshot)))
        }
        // A line that could end its pair, the key list or the field never gets into the file, and the rest of
        // the look record reads as it would without it.
        for (hostile in listOf("", "757362:-600;smart=false", "757362:-600\tx", "usb:-600", "7".repeat(64 * 1024 + 1))) {
            val snapshot = base.copy(settings = base.settings.copy(outputLevels = hostile, smartEnabled = true))
            val decoded = LocalBackupCodec.decode(LocalBackupCodec.encode(snapshot)).settings
            assertNull(decoded.outputLevels, hostile.take(40))
            assertEquals(true, decoded.smartEnabled)
        }
        // Nor is one read from a file written by something else.
        val written = LocalBackupCodec.encode(base.copy(settings = base.settings.copy(outputLevels = "757362:-600")))
        val tampered = written.lineSequence().joinToString("\n") { line ->
            if (!line.startsWith("K\t")) line else {
                val fields = line.split('\t')
                val look = fields[1].drop(1).chunked(2).map { it.toInt(16).toByte() }.toByteArray().decodeToString()
                "K\ts${look.replace("output_levels=757362:-600", "output_levels=USB:+600").hex()}\t${fields[2]}"
            }
        }
        assertNull(LocalBackupCodec.decode(tampered).settings.outputLevels)
        // Before the look record existed there is nowhere to carry them.
        val legacy = base.copy(formatVersion = 10, settings = base.settings.copy(outputLevels = "757362:-600"))
        assertNull(LocalBackupCodec.decode(LocalBackupCodec.encode(legacy)).settings.outputLevels)
    }

    @Test
    fun appearanceRoundTripsInTheCodecAndRejectsInvalidDuplicateAndPrematureRecords() {
        val snapshot = emptySnapshot().copy(
            settings = emptySnapshot().settings.copy(
                trackColorMode = TrackColorMode.CUSTOM,
                appearance = Appearance(customAccent = CUSTOM_ACCENT_PALETTE.last(), shape = ShapeStyle.SOFT),
                pageHeaderStyle = PageHeaderStyle.NEIGHBOURS,
            ),
        )
        val encoded = LocalBackupCodec.encode(snapshot)
        assertEquals(snapshot, LocalBackupCodec.decode(encoded))

        val record = encoded.lineSequence().single { it.startsWith("K\t") }
        val fields = record.split('\t')
        for (bad in listOf(
            "K\t${fields[1]}",
            "K\ts${"not an appearance".hex()}\tdots",
            "K\tsnot-hex\tdots",
            "$record\n$record",
        )) {
            assertFailsWith<LocalBackupFormatException>(bad) { LocalBackupCodec.decode(encoded.replace(record, bad)) }
        }
        assertFailsWith<LocalBackupFormatException> {
            LocalBackupCodec.decode(encoded.replaceFirst("LOCAL-BACKUP\t12", "LOCAL-BACKUP\t10"))
        }
        assertFailsWith<LocalBackupFormatException> {
            LocalBackupCodec.encode(snapshot.copy(settings = snapshot.settings.copy(appearance = Appearance(albumColumns = 7))))
        }
    }

    @Test
    fun appearanceFromAnotherBuildRestoresFieldByField() {
        val encoded = LocalBackupCodec.encode(emptySnapshot())
        val record = encoded.lineSequence().single { it.startsWith("K\t") }
        // A key a later build added, one an earlier build wrote and this one dropped, and a colour
        // this build does not offer: the known fields restore, the rest take their defaults.
        val foreign = "LJAP1|black=true;font=serif;previous=false;accent=ff123456;shape=sharp"
        val decoded = LocalBackupCodec.decode(encoded.replace(record, "K\ts${foreign.hex()}\ttabs"))
        assertEquals(Appearance(pureBlack = true, shape = ShapeStyle.SHARP), decoded.settings.appearance)
        assertEquals(PageHeaderStyle.TABS, decoded.settings.pageHeaderStyle)
        // A header style from a later build falls back to the default, not a refused restore.
        val laterStyle = LocalBackupCodec.decode(encoded.replace(record, "K\ts${foreign.hex()}\tcarousel3d"))
        assertEquals(PageHeaderStyle.DOTS, laterStyle.settings.pageHeaderStyle)
    }

    @Test
    fun groupOrderRejectsInvalidDuplicateAndPrematureRecords() {
        val encoded = LocalBackupCodec.encode(emptySnapshot())
        val record = "G\tASCENDING,ASCENDING,ASCENDING"
        for (bad in listOf("G\tASCENDING", "G\tDESCENDING,unknown,ASCENDING", "$record\n$record")) {
            assertFailsWith<LocalBackupFormatException> {
                LocalBackupCodec.decode(encoded.replace(record, bad))
            }
        }
        assertFailsWith<LocalBackupFormatException> {
            LocalBackupCodec.decode(encoded.replaceFirst("LOCAL-BACKUP\t12", "LOCAL-BACKUP\t7"))
        }
    }

    @Test
    fun codecImportsV1PlaylistsAsNotOptedIn() {
        val legacy = emptySnapshot().copy(
            formatVersion = 1,
            playlists = listOf(
                LocalBackupPlaylist(
                    id = "legacy",
                    name = "Legacy mix",
                    createdAtMs = 2,
                    trackReferenceIds = emptyList(),
                ),
            ),
        )

        val decoded = LocalBackupCodec.decode(LocalBackupCodec.encode(legacy))

        assertEquals(1, decoded.formatVersion)
        assertFalse(decoded.playlists.single().includeInSmart)
    }

    @Test
    fun codecReadsAFrozenHistoricalV1PlaylistFixture() {
        // A literal fixture catches accidental agreement between today's v1 encoder and decoder.
        val fixture =
            "LATENTJAM-LOCAL-BACKUP\t1\n" +
                "C\t1\n" +
                "S\tSYSTEM\ttracks\tdynamic\t20\t1\t1\n" +
                "P\ts6c6567616379\ts4c6567616379206d6978\t2\n"

        val decoded = LocalBackupCodec.decode(fixture)

        assertEquals(1, decoded.formatVersion)
        assertEquals("legacy", decoded.playlists.single().id)
        assertEquals("Legacy mix", decoded.playlists.single().name)
        assertFalse(decoded.playlists.single().includeInSmart)
        assertFalse(decoded.settings.includeNoveltyMixes)
        assertFalse(decoded.settings.normalizeVolume)
        assertEquals(0, decoded.settings.crossfadeSeconds)
        assertNull(decoded.listeningHistory.firstOrNull()?.listenedMs)
    }

    @Test
    fun artistVarietyIsAV6RecordThatOlderBackupsCannotCarry() {
        val v5 =
            "LATENTJAM-LOCAL-BACKUP\t5\n" +
                "C\t1\n" +
                "S\tSYSTEM\ttracks\tdynamic\t20\t1\t1\t0\t0\t0\n"
        assertEquals(DEFAULT_ARTIST_VARIETY, LocalBackupCodec.decode(v5).settings.artistVariety)
        assertFailsWith<LocalBackupFormatException> { LocalBackupCodec.decode(v5 + "V\t3\n") }
        val v6 = v5.replaceFirst("\t5\n", "\t6\n")
        assertEquals(3, LocalBackupCodec.decode(v6 + "V\t3\n").settings.artistVariety)
        assertFailsWith<LocalBackupFormatException> { LocalBackupCodec.decode(v6 + "V\t9\n") }
        assertFailsWith<LocalBackupFormatException> { LocalBackupCodec.decode(v6 + "V\t3\nV\t3\n") }
    }

    @Test
    fun sortOrdersArrivedWithTheV7BumpWhileAnInterimV6FileStillReads() {
        val v5 =
            "LATENTJAM-LOCAL-BACKUP\t5\n" +
                "C\t1\n" +
                "S\tSYSTEM\ttracks\tdynamic\t20\t1\t1\t0\t0\t0\n"
        val sorts = "O\ttitle:ascending\trecent:descending\tyear:ascending\n"

        // The record belongs to v7: a v5 file cannot carry it, and neither can a v5 snapshot.
        assertFailsWith<LocalBackupFormatException> { LocalBackupCodec.decode(v5 + sorts) }
        val base = emptySnapshot()
        assertFailsWith<LocalBackupFormatException> {
            LocalBackupCodec.validate(
                base.copy(
                    formatVersion = 5,
                    settings = base.settings.copy(
                        songSort = SortChoice(SongSort.RECENT, SongSortDirection.ASCENDING),
                    ),
                ),
            )
        }

        // A v6 file without the record — the shape every build before the sort fix wrote — restores
        // the defaults, and one an interim branch build already wrote the record into keeps its
        // orders: the bump changes what new exports declare, not what those v6 files mean.
        val v6 = v5.replaceFirst("\t5\n", "\t6\n")
        assertEquals(DEFAULT_SONG_SORT, LocalBackupCodec.decode(v6).settings.songSort)
        val interim = LocalBackupCodec.decode(v6 + sorts)
        assertEquals(SortChoice(SongSort.TITLE, SongSortDirection.ASCENDING), interim.settings.songSort)
        assertEquals(SortChoice(AlbumSort.RECENT, SongSortDirection.DESCENDING), interim.settings.albumSort)
        assertEquals(SortChoice(AlbumSort.YEAR, SongSortDirection.ASCENDING), interim.settings.artistAlbumSort)

        // A v7 file reads the same record, while a value the app decoder would have "repaired" is
        // refused: a repaired order is not one this format wrote. The artist page sorts by year or
        // title only, so its ARTIST field is repaired away and refused as well.
        val v7 = v5.replaceFirst("\t5\n", "\t7\n")
        assertEquals(interim.settings, LocalBackupCodec.decode(v7 + sorts).settings)
        for (malformed in listOf(
            "O\ttitle\trecent:descending\tyear:ascending\n",
            "O\tbpm:descending\trecent:descending\tyear:ascending\n",
            "O\ttitle:sideways\trecent:descending\tyear:ascending\n",
            "O\ttitle:ascending\trecent:descending\tartist:descending\n",
            "O\ttitle:ascending\trecent:descending\tyear:ascending\n" +
                "O\ttitle:ascending\trecent:descending\tyear:ascending\n",
        )) {
            assertFailsWith<LocalBackupFormatException>(malformed) {
                LocalBackupCodec.decode(v7 + malformed)
            }
        }
    }

    @Test
    fun codecReadsAFrozenHistoricalV6FixtureWithAndWithoutTheSortRecord() {
        // A literal v6 file with its frozen header: artist variety without list orders. Both shapes
        // of that version must keep reading — the one above, and the interim one carrying "O".
        val fixture =
            "LATENTJAM-LOCAL-BACKUP\t6\n" +
                "C\t17\n" +
                "S\tDARK\tmap\tsmart\t40\t1\t1\t1\t0\t5\n" +
                "L\tLJPL1|map,tracks,albums,artists,genres,folders,playlists,for_you|genres\n" +
                "V\t3\n"

        val withoutSortRecord = LocalBackupCodec.decode(fixture)

        assertEquals(6, withoutSortRecord.formatVersion)
        assertEquals(17L, withoutSortRecord.createdAtMs)
        assertEquals(3, withoutSortRecord.settings.artistVariety)
        assertEquals(DEFAULT_SONG_SORT, withoutSortRecord.settings.songSort)
        assertEquals(DEFAULT_ALBUM_SORT, withoutSortRecord.settings.albumSort)
        assertEquals(DEFAULT_ARTIST_ALBUM_SORT, withoutSortRecord.settings.artistAlbumSort)

        val interim = LocalBackupCodec.decode(
            fixture + "O\ttitle:ascending\trecent:descending\tyear:ascending\n",
        )

        assertEquals(SortChoice(SongSort.TITLE, SongSortDirection.ASCENDING), interim.settings.songSort)
        assertEquals(SortChoice(AlbumSort.RECENT, SongSortDirection.DESCENDING), interim.settings.albumSort)
        assertEquals(SortChoice(AlbumSort.YEAR, SongSortDirection.ASCENDING), interim.settings.artistAlbumSort)
    }

    @Test
    fun aVersionSixSnapshotKeepsItsSortOrdersOnARoundTrip() {
        // decode() reads the record in v6 and validate() accepts it there, so a pinned-version write
        // must keep it instead of dropping the choice; every export the app makes is v7, which older
        // builds refuse with "Unsupported backup version".
        val pinned = emptySnapshot().copy(
            formatVersion = 6,
            settings = emptySnapshot().settings.copy(
                songSort = SortChoice(SongSort.RECENT, SongSortDirection.ASCENDING),
            ),
        )

        val encoded = LocalBackupCodec.encode(pinned)

        assertTrue(encoded.startsWith("LATENTJAM-LOCAL-BACKUP\t6\n"))
        assertContains(encoded, "O\trecent:ascending\ttitle:ascending\tyear:descending\n")
        // A file of that version has no counts to show it whole.
        assertEquals(pinned.copy(complete = false, lastRecord = "O"), LocalBackupCodec.decode(encoded))
    }

    @Test
    fun codecReadsAFrozenHistoricalV2FixtureWithNewSettingsDisabled() {
        val fixture =
                "LATENTJAM-LOCAL-BACKUP\t2\n" +
                "C\t1\n" +
                "S\tSYSTEM\ttracks\tdynamic\t20\t1\t1\n" +
                "T\ts747261636b\tn\tn\tn\tn\n" +
                "P\ts6964\ts6d6978\t2\t1\n" +
                "H\ts747261636b\t10\t20\tn\t0\t0\tn\n"

        val decoded = LocalBackupCodec.decode(fixture)

        assertEquals(2, decoded.formatVersion)
        assertTrue(decoded.playlists.single().includeInSmart)
        assertFalse(decoded.settings.includeNoveltyMixes)
        assertFalse(decoded.settings.normalizeVolume)
        assertEquals(0, decoded.settings.crossfadeSeconds)
        assertNull(decoded.listeningHistory.single().listenedMs)
    }

    @Test
    fun codecRoundTripsListeningOriginsAndKeepsLegacyEventsUnknown() {
        val track = LocalBackupTrackReference("t", "Title", "Artist", null, 200_000)
        fun listen(startedAtMs: Long, origin: ListenOrigin?) = LocalBackupListenEvent(
            trackReferenceId = "t",
            startedAtMs = startedAtMs,
            playedMs = 1,
            trackDurationMs = 200_000,
            completed = false,
            skipped = true,
            shuffleMode = "SMART",
            listenedMs = 1,
            origin = origin,
        )
        val snapshot = emptySnapshot().copy(
            tracks = listOf(track),
            listeningHistory = listOf(
                listen(1, ListenOrigin(ListenStart.AUTO_ADVANCE, 3, "folder:/Music/Кино\tLive")),
                listen(2, ListenOrigin()),
                listen(3, origin = null),
                listen(4, ListenOrigin(ListenStart.USER_PICK, pickSurface = PickSurface.SEARCH, personalChanged = false)),
                listen(5, ListenOrigin(ListenStart.AUTO_ADVANCE, 2, personalChanged = true)),
            ),
        )

        val encoded = LocalBackupCodec.encode(snapshot)

        assertEquals(snapshot, LocalBackupCodec.decode(encoded))
        assertTrue(encoded.startsWith("LATENTJAM-LOCAL-BACKUP\t12\n"))
    }

    @Test
    fun codecReadsFrozenHistoryRecordsWithAndWithoutAnOrigin() {
        val header = "C\t1\nS\tSYSTEM\ttracks\tdynamic\t20\t1\t1\t0\t0\t0\nT\ts74\tn\tn\tn\tn\n"
        val v4 = LocalBackupCodec.decode(
            "LATENTJAM-LOCAL-BACKUP\t4\n" + header + "H\ts74\t10\t20\tn\t0\t0\tn\t15\n",
        )
        assertNull(v4.listeningHistory.single().origin)

        // hex("SKIP_NEXT") = 534b49505f4e455854, hex("album:k") = 616c62756d3a6b.
        val v5 = LocalBackupCodec.decode(
            "LATENTJAM-LOCAL-BACKUP\t5\n" + header +
                "H\ts74\t10\t20\tn\t0\t0\tn\t15\t1\ts534b49505f4e455854\t2\ts616c62756d3a6b\n" +
                "H\ts74\t30\t20\tn\t0\t0\tn\t15\t0\tn\tn\tn\n" +
                // A start named by a newer build reads as unknown instead of failing the restore.
                "H\ts74\t50\t20\tn\t0\t0\tn\t15\t1\ts4c41544552\tn\tn\n",
        )
        assertEquals(
            listOf(ListenOrigin(ListenStart.SKIP_NEXT, 2, "album:k"), null, ListenOrigin()),
            v5.listeningHistory.map { it.origin },
        )
    }

    @Test
    fun codecRejectsMalformedListeningOrigins() {
        val prefix = "LATENTJAM-LOCAL-BACKUP\t5\nC\t1\n" +
            "S\tSYSTEM\ttracks\tdynamic\t20\t1\t1\t0\t0\t0\nT\ts74\tn\tn\tn\tn\n" +
            "H\ts74\t10\t20\tn\t0\t0\tn\t15\t"
        for (origin in listOf("0\tn\t2\tn", "1\tn\t0\tn", "1\tn\tx\tn", "1\tn\tn\ts", "2\tn\tn\tn", "1\tn\tn")) {
            assertFailsWith<LocalBackupFormatException>(origin) {
                LocalBackupCodec.decode(prefix + origin + "\n")
            }
        }
        assertFailsWith<LocalBackupFormatException> {
            LocalBackupCodec.validate(
                emptySnapshot().copy(
                    formatVersion = 4,
                    tracks = listOf(LocalBackupTrackReference("t", null, null, null, null)),
                    listeningHistory = listOf(
                        LocalBackupListenEvent("t", 1, 1, null, false, false, null, origin = ListenOrigin()),
                    ),
                ),
            )
        }
    }

    @Test
    fun codecRejectsFutureVersionsCorruptionAndDanglingReferences() {
        val valid = LocalBackupCodec.encode(emptySnapshot())
        // One version past the current format: a file from a newer build is refused whole, before
        // any record of it is read.
        assertFailsWith<LocalBackupFormatException> {
            LocalBackupCodec.decode(valid.replaceFirst("LOCAL-BACKUP\t12", "LOCAL-BACKUP\t13"))
        }
        assertFailsWith<LocalBackupFormatException> {
            LocalBackupCodec.decode(valid + "Q\tnot-hex\n")
        }
        assertFailsWith<LocalBackupFormatException> {
            LocalBackupCodec.decode(
                "LATENTJAM-LOCAL-BACKUP\t2\n" +
                    "C\t1\n" +
                    "S\tSYSTEM\ttracks\tdynamic\t20\t1\t1\n" +
                    "P\ts6964\ts6e616d65\t2\tmaybe\n",
            )
        }
        assertFailsWith<LocalBackupFormatException> {
            LocalBackupCodec.validate(
                emptySnapshot().copy(hiddenTrackReferenceIds = setOf("missing")),
            )
        }
        assertFailsWith<LocalBackupFormatException> {
            val base = emptySnapshot()
            LocalBackupCodec.validate(
                base.copy(
                    formatVersion = 2,
                    settings = base.settings.copy(includeNoveltyMixes = true),
                ),
            )
        }
    }

    @Test
    fun codecScansCrLfAndRejectsCardinalityBeforeDecodingOverflowRecord() {
        val valid = LocalBackupCodec.encode(emptySnapshot())
        assertEquals(emptySnapshot(), LocalBackupCodec.decode(valid.replace("\n", "\r\n")))

        val overloaded = buildString {
            append(valid)
            repeat(100) { append("Q\ts61\n") }
            // Deliberately corrupt: the count limit must reject this before attempting hex decode.
            append("Q\tnot-hex\n")
        }
        val failure = assertFailsWith<LocalBackupFormatException> {
            LocalBackupCodec.decode(overloaded)
        }
        assertContains(failure.message.orEmpty(), "Too many recent searches")
    }

    @Test
    fun legacyBackupsRestoreDefaultPagesAndRepairAHiddenMapStart() = runTest {
        val legacy = LocalBackupCodec.decode(
            "LATENTJAM-LOCAL-BACKUP\t3\n" +
                "C\t1\n" +
                "S\tSYSTEM\tmap\tdynamic\t20\t1\t1\t0\t0\t0\n",
        )
        assertEquals(PageLayout(), legacy.settings.pageLayout)
        val destination = fixture(emptyList())
        destination.settings.setPageLayout(PageLayout(hiddenPages = emptySet()))
        destination.settings.setStartPage(StartPage.MAP)

        destination.service.restore(legacy, LocalBackupRestoreMode.REPLACE)

        assertEquals(PageLayout(), destination.settings.pageLayout.value)
        assertEquals(StartPage.FOR_YOU, destination.settings.startPage.value)
    }

    @Test
    fun backupRestoresLayoutBeforeSelectingAnEnabledMapStart() = runTest {
        val source = fixture(emptyList())
        val layout = PageLayout()
            .withPageEnabled(StartPage.MAP, true)
            .withPageEnabled(StartPage.FOLDERS, false)
            .movePage(StartPage.MAP, -1)
        source.settings.setPageLayout(layout)
        source.settings.setStartPage(StartPage.MAP)
        val destination = fixture(emptyList())

        destination.service.importEncoded(source.service.exportEncoded(), LocalBackupRestoreMode.REPLACE)

        assertEquals(layout, destination.settings.pageLayout.value)
        assertEquals(StartPage.MAP, destination.settings.startPage.value)
    }

    @Test
    fun backupRestoresOptionalStatisticsOrderVisibilityAndStartPage() = runTest {
        val source = fixture(emptyList())
        val layout = PageLayout()
            .withPageEnabled(StartPage.STATISTICS, true)
            .withPageEnabled(StartPage.FOLDERS, false)
            .movePage(StartPage.STATISTICS, Int.MIN_VALUE)
        source.settings.setPageLayout(layout)
        source.settings.setStartPage(StartPage.STATISTICS)
        val destination = fixture(emptyList())

        val encoded = source.service.exportEncoded()
        destination.service.importEncoded(encoded, LocalBackupRestoreMode.REPLACE)

        assertTrue(encoded.startsWith("LATENTJAM-LOCAL-BACKUP\t12\n"))
        assertEquals(layout, destination.settings.pageLayout.value)
        assertEquals(StartPage.STATISTICS, destination.settings.startPage.value)
    }

    @Test
    fun olderVersionFourBackupsKeepStatisticsHiddenAndCustomPagesUnchanged() = runTest {
        val legacy = LocalBackupCodec.decode(
            "LATENTJAM-LOCAL-BACKUP\t4\nC\t0\n" +
                "S\tSYSTEM\tmap\tdynamic\t20\t1\t1\t0\t0\t0\n" +
                "L\tLJPL1|map,tracks,albums,artists,genres,folders,playlists,for_you|genres\n",
        )
        val destination = fixture(emptyList())

        destination.service.restore(legacy, LocalBackupRestoreMode.REPLACE)

        val layout = destination.settings.pageLayout.value
        assertEquals(StartPage.MAP, layout.visiblePages.first())
        assertEquals(StartPage.STATISTICS, layout.order.last())
        assertEquals(setOf(StartPage.GENRES, StartPage.STATISTICS), layout.hiddenPages)
        assertEquals(StartPage.MAP, destination.settings.startPage.value)
    }

    @Test
    fun restoringWithoutSettingsPreservesTheCurrentPageLayout() = runTest {
        val destination = fixture(emptyList())
        val layout = PageLayout().movePage(StartPage.ALBUMS, -4)
        destination.settings.setPageLayout(layout)
        destination.settings.setStartPage(StartPage.ALBUMS)

        destination.service.restore(emptySnapshot(), LocalBackupRestoreMode.REPLACE, noSections())

        assertEquals(layout, destination.settings.pageLayout.value)
        assertEquals(StartPage.ALBUMS, destination.settings.startPage.value)
    }

    @Test
    fun pageLayoutRecordIsOptionalButDuplicateAndMalformedRecordsAreRejected() {
        val encoded = LocalBackupCodec.encode(emptySnapshot())
        val withoutLayout = encoded.lineSequence().filterNot { it.startsWith("L\t") }.joinToString("\n")
        assertEquals(PageLayout(), LocalBackupCodec.decode(withoutLayout).settings.pageLayout)
        assertFailsWith<LocalBackupFormatException> {
            LocalBackupCodec.decode(encoded + "L\tLJPL1|tracks|map\n")
        }
        assertFailsWith<LocalBackupFormatException> {
            LocalBackupCodec.decode(withoutLayout + "\nL\tbroken\n")
        }
    }

    @Test
    fun aDateModifiedTracksOrderIsBackedUpAsDateAddedSo093CanRestoreIt() = runTest {
        val song = track(id = "a", title = "A", artist = "B", album = "C", durationMs = 1_000)
        val source = fixture(listOf(song))
        source.settings.setSongSort(SortChoice(SongSort.MODIFIED, SongSortDirection.ASCENDING))
        val encoded = source.service.exportEncoded()
        // 0.9.3 rejects a backup holding a Tracks order it does not know; "recent" it knows.
        val orders = encoded.lines().single { it.startsWith("O\t") }
        assertEquals("recent:ascending", orders.split('\t')[1])
        val destination = fixture(listOf(song))
        destination.service.importEncoded(encoded = encoded, mode = LocalBackupRestoreMode.REPLACE)
        assertEquals(SortChoice(SongSort.RECENT, SongSortDirection.ASCENDING), destination.settings.songSort.value)
        // Every other order goes through unchanged.
        assertEquals(SortChoice(SongSort.ARTIST, SongSortDirection.DESCENDING), SortChoice(SongSort.ARTIST, SongSortDirection.DESCENDING).inBackupForm())
    }

    @Test
    fun serviceRestoresPortableMatchesAndReportsUnsafeUnresolvedTracks() = runTest {
        val sourceTrack = track(
            id = "old-kino-id",
            title = "Группа крови",
            artist = "КИНО",
            album = "Группа крови",
            durationMs = 286_000,
        )
        val source = fixture(listOf(sourceTrack))
        val playlist = source.playlists.create("Русский рок")
        source.playlists.addTracks(playlist.id, listOf(sourceTrack.id, TrackId("missing-old-id")))
        assertTrue(source.playlists.toggleIncludeInSmart(playlist.id))
        source.history.record(event(sourceTrack.id, 100))
        source.history.record(event(TrackId("missing-old-id"), 200))
        source.searches.record("Виктор Цой")
        source.library.hide(sourceTrack.id)
        source.exclusions.excludeTrack(sourceTrack.id)
        source.exclusions.excludeArtist("Various Artists")
        source.settings.setThemeMode(ThemeMode.DARK)
        source.settings.setStartPage(StartPage.FOR_YOU)
        source.settings.setTrackColorMode(TrackColorMode.SMART)
        source.settings.setSmartQueueLength(40)
        source.settings.setIncludeNoveltyMixes(true)
        source.settings.setNormalizeVolume(true)
        source.settings.setCrossfadeSeconds(9)
        source.settings.setArtistVariety(0)
        source.settings.setSongSort(SortChoice(SongSort.RECENT, SongSortDirection.DESCENDING))
        source.settings.setAlbumSort(SortChoice(AlbumSort.ARTIST, SongSortDirection.ASCENDING))
        source.settings.setArtistAlbumSort(SortChoice(AlbumSort.YEAR, SongSortDirection.ASCENDING))
        source.settings.setSaveListeningHistory(false).getOrThrow()

        val encoded = source.service.exportEncoded()

        // Media ids changed. The old id is also reused by an unrelated track, which must never win.
        val destinationTrack = sourceTrack.copy(id = TrackId("new-kino-id"))
        val unrelatedCollision = track(
            id = "old-kino-id",
            title = "Completely different",
            artist = "Someone else",
            album = "Other",
            durationMs = 100_000,
        )
        val unsafeIdOnlyCollision = unrelatedCollision.copy(id = TrackId("missing-old-id"))
        val destination = fixture(listOf(destinationTrack, unrelatedCollision, unsafeIdOnlyCollision))

        val report = destination.service.importEncoded(
            encoded = encoded,
            mode = LocalBackupRestoreMode.REPLACE,
        )

        assertEquals(1, report.resolvedTrackReferences)
        assertEquals(1, report.unresolvedTrackReferences)
        assertEquals(LocalBackupSection.entries.toSet(), report.completedSections)
        assertContentEquals(
            listOf("new-kino-id"),
            destination.playlists.all().single().trackIds,
        )
        assertTrue(destination.playlists.all().single().includeInSmart)
        assertContentEquals(
            listOf("new-kino-id"),
            destination.history.recentEvents(Int.MAX_VALUE).map { it.trackId.value },
        )
        assertContentEquals(listOf("Виктор Цой"), destination.searches.recent(Int.MAX_VALUE))
        assertEquals(setOf(TrackId("new-kino-id")), destination.library.hiddenTrackIds())
        assertEquals(setOf(TrackId("new-kino-id")), destination.exclusions.load().trackIds)
        assertContains(destination.exclusions.state.value.artists, "Various Artists")
        assertEquals(ThemeMode.DARK, destination.settings.themeMode.value)
        assertEquals(StartPage.FOR_YOU, destination.settings.startPage.value)
        assertEquals(TrackColorMode.SMART, destination.settings.trackColorMode.value)
        assertEquals(40, destination.settings.smartQueueLength.value)
        assertTrue(destination.settings.includeNoveltyMixes.value)
        assertTrue(destination.settings.normalizeVolume.value)
        assertEquals(9, destination.settings.crossfadeSeconds.value)
        assertEquals(0, destination.settings.artistVariety.value)
        assertEquals(
            SortChoice(SongSort.RECENT, SongSortDirection.DESCENDING),
            destination.settings.songSort.value,
        )
        assertEquals(
            SortChoice(AlbumSort.ARTIST, SongSortDirection.ASCENDING),
            destination.settings.albumSort.value,
        )
        assertEquals(
            SortChoice(AlbumSort.YEAR, SongSortDirection.ASCENDING),
            destination.settings.artistAlbumSort.value,
        )
        assertFalse(destination.settings.saveListeningHistory.value)
    }

    @Test
    fun aSongRetaggedSinceTheBackupKeepsItsPlaceInAReplaceRestore() = runTest {
        val kept = track("a", "Song A", "Artist", "Album", 200_000)
        val before = track("b", "song b (live", "artist", "Album", 240_000)
        val source = fixture(listOf(kept, before))
        val playlist = source.playlists.create("Mix")
        source.playlists.addTracks(playlist.id, listOf(kept.id, before.id))
        source.history.record(event(before.id, 100))
        val encoded = source.service.exportEncoded()

        // The same device later: the second song's tags were corrected, its id and length are the same.
        val after = before.copy(title = "Song B (Live)", artist = "Artist")
        val device = fixture(listOf(kept, after))
        val report = device.service.importEncoded(encoded = encoded, mode = LocalBackupRestoreMode.REPLACE)

        assertEquals(0, report.unresolvedTrackReferences)
        assertContentEquals(listOf("a", "b"), device.playlists.all().single().trackIds)
        assertContentEquals(listOf("b"), device.history.recentEvents(Int.MAX_VALUE).map { it.trackId.value })
    }

    @Test
    fun anIdThatNowNamesAnotherSongIsNotTakenForARetag() = runTest {
        val kept = track("a", "Song A", "Artist", "Album", 200_000)
        val before = track("b", "Song B", "Artist", "Album", 240_000)
        val source = fixture(listOf(kept, before))
        val playlist = source.playlists.create("Mix")
        source.playlists.addTracks(playlist.id, listOf(kept.id, before.id))
        val encoded = source.service.exportEncoded()

        // Same id, another length: not the song the backup described. The device's own lists hold that id,
        // as the lists being replaced always do, and that is no reason to take the other song for it.
        val other = track("b", "Unrelated", "Someone", "Other", 100_000)
        val sameDevice = fixture(listOf(kept, other))
        sameDevice.history.record(event(TrackId("b"), 50))
        val own = sameDevice.playlists.create("Own")
        sameDevice.playlists.addTracks(own.id, listOf(TrackId("b")))
        sameDevice.service.importEncoded(encoded = encoded, mode = LocalBackupRestoreMode.REPLACE)
        assertContentEquals(listOf("a"), sameDevice.playlists.all().single().trackIds)
        assertEquals(emptyList(), sameDevice.history.recentEvents(Int.MAX_VALUE))

        // Another device: both ids exist by chance, one even with the right length, and neither song fits.
        val foreign = fixture(
            listOf(
                track("a", "X", "Y", "Z", 200_000),
                track("b", "Q", "R", "S", 240_000),
                track("c", "Song A", "Artist", "Album", 200_000),
            ),
        )
        foreign.service.importEncoded(encoded = encoded, mode = LocalBackupRestoreMode.REPLACE)
        assertContentEquals(listOf("c"), foreign.playlists.all().single().trackIds)
    }

    @Test
    fun aReplaceRestoreKeepsSongsWhoseStorageIsOutButNotSongsProvenGone() = runTest {
        val internal = track("a", "Song A", "Artist", "Album", 200_000)
        val onCard = track("b", "Song B", "Artist", "Album", 240_000)
        val deleted = track("c", "Song C", "Artist", "Album", 180_000)
        val source = fixture(listOf(internal, onCard, deleted))
        val playlist = source.playlists.create("Mix")
        source.playlists.addTracks(playlist.id, listOf(internal.id, onCard.id, deleted.id))
        source.history.record(event(onCard.id, 100))
        source.favorites.toggle(onCard.id)
        val encoded = source.service.exportEncoded()

        // The same device with the card out and one file deleted: its lists still hold both ids.
        val device = fixture(listOf(internal), provenGone = setOf(deleted.id))
        val current = device.playlists.create("Mix")
        device.playlists.addTracks(current.id, listOf(internal.id, onCard.id, deleted.id))
        val report = device.service.importEncoded(encoded = encoded, mode = LocalBackupRestoreMode.REPLACE)

        assertContentEquals(listOf("a", "b"), device.playlists.all().single().trackIds)
        assertContentEquals(listOf("b"), device.history.recentEvents(Int.MAX_VALUE).map { it.trackId.value })
        assertEquals(listOf(onCard.id), device.favorites.all())
        assertEquals(1, report.unresolvedTrackReferences)
    }

    @Test
    fun aReplaceRestoreWithTheCardOutKeepsTheMarksOfACopyOnIt() = runTest {
        val internal = track("kept", "Song", "Band", "Album", 200_000)
        val onCard = track("copy", "Song", "Band", "Album", 200_900)
        val other = track("other", "Else", "Band", "Album", 100_000)
        val source = fixture(listOf(internal, onCard, other))
        source.mergeCopies(onCard, internal)
        source.exclusions.excludeTrack(onCard.id)
        val backup = source.service.exportEncoded()

        for (cardIsOut in listOf(true, false)) {
            val device = fixture(listOf(internal, other), provenGone = if (cardIsOut) emptySet() else setOf(onCard.id))
            device.library.hide(onCard.id)
            device.exclusions.excludeTrack(onCard.id)
            device.service.importEncoded(backup, LocalBackupRestoreMode.REPLACE)
            val expected = if (cardIsOut) setOf(onCard.id) else emptySet()
            assertEquals(expected, device.library.hiddenTrackIds(), "card out: $cardIsOut")
            assertEquals(expected, device.exclusions.load().trackIds, "card out: $cardIsOut")
        }
    }

    @Test
    fun aReplaceRestoreOnAnotherDeviceKeepsNoIdItCannotConfirm() = runTest {
        val first = track("a", "Song A", "Artist", "Album", 200_000)
        val second = track("b", "Song B", "Artist", "Album", 240_000)
        val source = fixture(listOf(first, second))
        val playlist = source.playlists.create("Mix")
        source.playlists.addTracks(playlist.id, listOf(first.id, second.id))
        val encoded = source.service.exportEncoded()

        // Another device has Song A under its own id, and happens to keep an id "b" in a playlist of its own.
        val device = fixture(listOf(track("z", "Song A", "Artist", "Album", 200_000)))
        val own = device.playlists.create("Own")
        device.playlists.addTracks(own.id, listOf(TrackId("b")))
        device.service.importEncoded(encoded = encoded, mode = LocalBackupRestoreMode.REPLACE)
        assertContentEquals(listOf("z"), device.playlists.all().single().trackIds)
    }

    @Test
    fun mergeIsIdempotentForHistoryAndMergesSameNamedPlaylist() = runTest {
        val current = track("current", "Current", "Artist", "Album", 120_000)
        val imported = track("imported", "Imported", "Artist", "Album", 121_000)
        val fixture = fixture(listOf(current, imported))
        val existingPlaylist = fixture.playlists.create("Mix")
        fixture.playlists.addTracks(existingPlaylist.id, listOf(current.id))
        fixture.playlists.setArtwork(existingPlaylist.id, "local-cover.jpg")
        val existingEvent = event(current.id, 100)
        fixture.history.record(existingEvent)

        val snapshot = emptySnapshot().copy(
            tracks = listOf(imported.toReference()),
            playlists = listOf(
                LocalBackupPlaylist(
                    id = "foreign",
                    name = "mix",
                    createdAtMs = 5,
                    trackReferenceIds = listOf(imported.id.value),
                    includeInSmart = true,
                ),
            ),
            listeningHistory = listOf(event(imported.id, 200).toBackup()),
        )

        fixture.service.restore(snapshot, LocalBackupRestoreMode.MERGE)
        fixture.service.restore(snapshot, LocalBackupRestoreMode.MERGE)

        val mergedPlaylist = fixture.playlists.all().single()
        assertContentEquals(listOf("current", "imported"), mergedPlaylist.trackIds)
        assertTrue(mergedPlaylist.includeInSmart)
        assertEquals("local-cover.jpg", mergedPlaylist.customArtworkRef)
        assertContentEquals(
            listOf(existingEvent, event(imported.id, 200)),
            fixture.history.recentEvents(Int.MAX_VALUE).asReversed(),
        )
    }

    @Test
    fun aListenTheLogHasForAnotherCopyIsNotAddedAgain() = runTest {
        val copy = track("copy", "Song", "Artist", "Single", 120_000)
        val other = track("other", "Song", "Artist", "Album", 120_000)
        val fixture = fixture(listOf(copy, other))
        fixture.history.record(event(copy.id, 100))
        val snapshot = emptySnapshot().copy(
            tracks = listOf(other.toReference()),
            listeningHistory = listOf(event(other.id, 100).toBackup(), event(other.id, 200).toBackup()),
        )

        fixture.service.restore(snapshot, LocalBackupRestoreMode.MERGE)

        assertContentEquals(
            listOf(event(copy.id, 100), event(other.id, 200)),
            fixture.history.recentEvents(Int.MAX_VALUE).asReversed(),
        )
    }

    @Test
    fun mergingItsOwnBackupLeavesTwoPlaylistsOfOneNameAsTheyWere() = runTest {
        val a = track("a", "A", "Artist", "Album", 120_000)
        val b = track("b", "B", "Artist", "Album", 130_000)
        val c = track("c", "C", "Artist", "Album", 140_000)
        val fixture = fixture(listOf(a, b, c))
        val first = fixture.playlists.create("Workout", listOf(a.id))
        // Created second, so it leads the list: the one a match by name alone takes for both.
        val second = fixture.playlists.create("workout", listOf(b.id, c.id))

        val encoded = fixture.service.exportEncoded()
        fixture.service.importEncoded(encoded, LocalBackupRestoreMode.MERGE)
        fixture.service.importEncoded(encoded, LocalBackupRestoreMode.MERGE)

        val merged = fixture.playlists.all().associateBy { it.id }
        assertEquals(2, merged.size)
        assertContentEquals(listOf("a"), merged.getValue(first.id).trackIds)
        assertContentEquals(listOf("b", "c"), merged.getValue(second.id).trackIds)
    }

    @Test
    fun mergingIntoAnEmptyDeviceKeepsTwoPlaylistsOfOneNameApart() = runTest {
        val a = track("a", "A", "Artist", "Album", 120_000)
        val b = track("b", "B", "Artist", "Album", 130_000)
        val source = fixture(listOf(a, b))
        source.playlists.create("Workout", listOf(a.id))
        source.playlists.create("Workout", listOf(b.id))
        val encoded = source.service.exportEncoded()

        val target = fixture(listOf(a, b))
        target.service.importEncoded(encoded, LocalBackupRestoreMode.MERGE)
        target.service.importEncoded(encoded, LocalBackupRestoreMode.MERGE)

        assertEquals(
            listOf(listOf("a"), listOf("b")),
            target.playlists.all().map { it.trackIds }.sortedBy { it.first() },
        )
    }

    @Test
    fun aPlaylistRenamedSinceTheBackupIsMergedByItsIdNotAddedAgain() = runTest {
        val a = track("a", "A", "Artist", "Album", 120_000)
        val b = track("b", "B", "Artist", "Album", 130_000)
        val fixture = fixture(listOf(a, b))
        val playlist = fixture.playlists.create("Old name", listOf(a.id))
        val encoded = fixture.service.exportEncoded()
        fixture.playlists.rename(playlist.id, "New name")
        fixture.playlists.addTracks(playlist.id, listOf(b.id))

        fixture.service.importEncoded(encoded, LocalBackupRestoreMode.MERGE)

        val merged = fixture.playlists.all().single()
        assertEquals("New name", merged.name)
        assertContentEquals(listOf("a", "b"), merged.trackIds)
    }

    @Test
    fun mergingABackupBackInKeepsOneCopyOfEachListenWithItsOrigin() = runTest {
        val song = track("song", "Song", "Artist", "Album", 120_000)
        val fixture = fixture(listOf(song))
        val listen = event(song.id, 100).copy(
            origin = ListenOrigin(ListenStart.USER_PICK, parentId = "playlist:p"),
        )
        fixture.history.record(listen)

        fixture.service.importEncoded(fixture.service.exportEncoded(), LocalBackupRestoreMode.MERGE)

        assertContentEquals(listOf(listen), fixture.history.recentEvents(Int.MAX_VALUE))
    }

    @Test
    fun mergingABackupLeavesThePlaceTheListenerWentBackTo() = runTest {
        val song = track("song", "Song", "Artist", "Album", 120_000)
        val fixture = fixture(listOf(song))
        val plain = event(song.id, 100).copy(origin = ListenOrigin(ListenStart.USER_PICK))
        val listen = plain.copy(leftAtMs = plain.playedMs - 1)
        fixture.history.record(listen)

        // The backup does not carry the place; it is the same listen all the same.
        fixture.service.importEncoded(fixture.service.exportEncoded(), LocalBackupRestoreMode.MERGE)

        assertContentEquals(listOf(listen), fixture.history.recentEvents(Int.MAX_VALUE))
    }

    @Test
    fun mergingAV11BackupOfTheSameListensAddsNothing() = runTest {
        val song = track("song", "Song", "Artist", "Album", 120_000)
        val fixture = fixture(listOf(song))
        val listen = event(song.id, 100).copy(
            origin = ListenOrigin(ListenStart.USER_PICK, parentId = "playlist:p", pickSurface = PickSurface.COLLECTION),
        )
        fixture.history.record(listen)
        // v11 had no pick surface field: the same listen comes back without it.
        val v11 = LocalBackupCodec.encode(
            fixture.service.capture().let { snapshot ->
                snapshot.copy(
                    formatVersion = 11,
                    listeningHistory = snapshot.listeningHistory.map { it.copy(origin = it.origin?.copy(pickSurface = null)) },
                )
            },
        )

        fixture.service.importEncoded(v11, LocalBackupRestoreMode.MERGE)

        assertContentEquals(listOf(listen), fixture.history.recentEvents(Int.MAX_VALUE))
    }

    @Test
    fun metadataBackupRestoresAutomaticArtworkWithoutExportingLocalCoverReferences() = runTest {
        val member = track("one", "One", "Artist", "Album", 120_000)
        val fixture = fixture(listOf(member))
        val playlist = fixture.playlists.create("Custom cover", listOf(member.id))
        val coverReference = "b174a44e-3e93-42f5-a26a-0f4ad2577591.jpg"
        fixture.playlists.setArtwork(playlist.id, coverReference)

        val encoded = fixture.service.exportEncoded()
        val captured = LocalBackupCodec.decode(encoded).playlists.single()
        assertEquals(
            LocalBackupPlaylist(playlist.id, playlist.name, playlist.createdAtMs, playlist.trackIds),
            captured,
        )
        assertFalse(encoded.contains(coverReference))
        assertFalse(encoded.contains(coverReference.encodeToByteArray().joinToString("") {
            (it.toInt() and 0xff).toString(16).padStart(2, '0')
        }))

        // Another device has no such playlist: its restored copy shows automatic artwork.
        val other = fixture(listOf(member))
        other.service.importEncoded(encoded, LocalBackupRestoreMode.REPLACE)
        assertNull(other.playlists.all().single().customArtworkRef)

        fixture.service.importEncoded(encoded, LocalBackupRestoreMode.REPLACE)

        val restored = fixture.playlists.all().single()
        assertEquals(playlist.id, restored.id)
        assertEquals(playlist.name, restored.name)
        assertEquals(playlist.trackIds, restored.trackIds)
        // The backup carries no cover, so a replace on the device that made it keeps the playlist's own.
        assertEquals(coverReference, restored.customArtworkRef)
    }

    @Test
    fun disabledSourceTracksKeepPortableMetadataAndRestoreTheirReferences() = runTest {
        val visible = track("visible", "Visible", "Artist", "Album", 120_000)
        val disabled = track("disabled", "Deep Cut", "Artist", "Album", 180_000)
        val source = fixture(
            tracks = listOf(visible, disabled),
            visibleTrackIds = setOf(visible.id),
        )
        val playlist = source.playlists.create("All sources")
        source.playlists.addTracks(playlist.id, listOf(disabled.id))
        source.history.record(event(disabled.id, 100))

        val encoded = source.service.exportEncoded()
        val captured = LocalBackupCodec.decode(encoded)
        assertEquals("Deep Cut", captured.tracks.single { it.originalId == "disabled" }.title)

        val destination = fixture(
            tracks = listOf(visible, disabled),
            visibleTrackIds = setOf(visible.id),
        )
        val report = destination.service.importEncoded(encoded, LocalBackupRestoreMode.REPLACE)

        assertEquals(1, report.resolvedTrackReferences)
        assertEquals(0, report.unresolvedTrackReferences)
        assertContentEquals(
            listOf("disabled"),
            destination.playlists.all().single().trackIds,
        )
        assertContentEquals(
            listOf("disabled"),
            destination.history.recentEvents(Int.MAX_VALUE).map { it.trackId.value },
        )
    }

    @Test
    fun indexedResolverPreservesDurationUniquenessAndAmbiguity() = runTest {
        val destination = fixture(
            listOf(
                track("new-a", "Shared", "Artist", "Album", 100_000),
                track("new-b", "Shared", "Artist", "Album", 101_000),
                track("new-c", "Shared", "Artist", "Album", 110_000),
            ),
        )
        val snapshot = emptySnapshot().copy(
            tracks = listOf(
                LocalBackupTrackReference("old-ambiguous", " shared ", "ARTIST", "Album", 100_500),
                LocalBackupTrackReference("old-unique", "Shared", "Artist", "Album", 110_000),
            ),
        )

        val report = destination.service.restoreNamedByAPlaylist(snapshot)

        assertEquals(1, report.resolvedTrackReferences)
        assertEquals(1, report.unresolvedTrackReferences)
    }

    /** Restores [snapshot] with one playlist that names all its references: only what a restore uses is counted. */
    private suspend fun LocalBackupService.restoreNamedByAPlaylist(snapshot: LocalBackupSnapshot): LocalBackupRestoreReport =
        restore(
            snapshot.copy(playlists = listOf(LocalBackupPlaylist("all", "All", 1, snapshot.tracks.map { it.originalId }))),
            LocalBackupRestoreMode.MERGE,
            noSections().copy(playlists = true),
        )

    @Test
    fun onlyReferencesTheChosenSectionsUseAreReportedUnmatched() = runTest {
        // A new phone without the old music: restoring the settings alone said that 3 tracks could not be matched.
        val heart = track("heart", "Heart", "Artist", "Album", 100_000)
        val heard = track("heard", "Heard", "Artist", "Album", 110_000)
        val listed = track("listed", "Listed", "Artist", "Album", 120_000)
        val source = fixture(listOf(heart, heard, listed))
        source.favorites.replace(listOf(heart.id))
        source.history.record(event(heard.id, 100))
        source.playlists.create("Mix", listOf(listed.id, heart.id))
        val encoded = source.service.exportEncoded()
        suspend fun unmatched(sections: LocalBackupSections): Int =
            fixture(listOf(track("else", "Something else", "Other", "Other", 90_000))).service
                .importEncoded(encoded, LocalBackupRestoreMode.MERGE, sections).unresolvedTrackReferences

        assertEquals(0, unmatched(noSections().copy(settings = true)))
        assertEquals(0, unmatched(noSections().copy(recentSearches = true)))
        assertEquals(0, unmatched(noSections().copy(hiddenTracks = true, smartExclusions = true, duplicateDecisions = true)))
        assertEquals(1, unmatched(noSections().copy(favorites = true)))
        assertEquals(1, unmatched(noSections().copy(listeningHistory = true)))
        assertEquals(2, unmatched(noSections().copy(playlists = true)))
        assertEquals(2, unmatched(noSections().copy(playlists = true, favorites = true)))
        assertEquals(3, unmatched(LocalBackupSections()))
    }

    @Test
    fun aSongHeldTwiceIsRestoredOnAnotherPhoneToTheCopyOfItsExactLength() = runTest {
        // The same song as FLAC and as MP3: one tag set, lengths a fraction of a second apart.
        val source = fixture(
            listOf(track("11", "Song", "Artist", "Album", 215_000), track("12", "Song", "Artist", "Album", 215_040)),
        )
        source.favorites.toggle(TrackId("11"))
        source.history.record(event(TrackId("12"), 100))
        val encoded = source.service.exportEncoded()

        // Another phone: the same two files under other numbers.
        val flac = track("801", "Song", "Artist", "Album", 215_000)
        val mp3 = track("802", "Song", "Artist", "Album", 215_040)
        val device = fixture(listOf(flac, mp3))
        val report = device.service.importEncoded(encoded = encoded, mode = LocalBackupRestoreMode.REPLACE)

        assertEquals(0, report.unresolvedTrackReferences)
        assertEquals(listOf(flac.id), device.favorites.all())
        assertContentEquals(listOf(mp3.id), device.history.recentEvents(Int.MAX_VALUE).map { it.trackId })
    }

    /** A song in [folder] whose file names no album: Android's scanner gives it the folder's name. */
    private fun untagged(id: String, folder: String, artist: String? = "Artist", durationMs: Long? = 200_000) = TrackDescriptor(
        TrackId(id), "Song", artist, folder.substringAfterLast('/'), durationMs = durationMs, folderPath = folder,
    )

    /** Restores the heart of [saved] onto a phone that holds [tracks]: where it landed, and how many found nothing. */
    private suspend fun heartOf(saved: TrackDescriptor, vararg tracks: TrackDescriptor): Pair<List<String>, Int> {
        val source = fixture(listOf(saved))
        source.favorites.toggle(saved.id)
        val device = fixture(tracks.toList())
        val report = device.service.importEncoded(source.service.exportEncoded(), LocalBackupRestoreMode.MERGE)
        return device.favorites.all().map { it.value } to report.unresolvedTrackReferences
    }

    @Test
    fun aSongWithoutAnAlbumIsFoundInAnotherFolderOfAnotherPhone() = runTest {
        val saved = untagged("1", "Download")
        assertEquals(listOf("9") to 0, heartOf(saved, untagged("9", "Music")))
        // No artist either.
        assertEquals(listOf("9") to 0, heartOf(untagged("1", "Download", artist = null), untagged("9", "Music", artist = null)))
        // An iPhone gives such a song no album at all, and may time it a little differently.
        assertEquals(listOf("9") to 0, heartOf(saved, untagged("9", "Music", durationMs = 200_030).copy(album = null)))
    }

    @Test
    fun aSongNamedByItsFileIsFoundInEitherSpellingOfItsLetters() = runTest {
        // An iPhone's file system gives a name back with its marks apart, and an untagged song is titled by its file.
        val names = listOf(
            "\u041C\u043E\u0438\u0306 \u0440\u0430\u0438\u0306" to "\u041C\u043E\u0439 \u0440\u0430\u0439",
            "Cafe\u0301" to "Caf\u00E9",
            "\u30AB\u3099\u30E9\u30B9" to "\u30AC\u30E9\u30B9",
            "\u1100\u1161\u1102\u1161" to "\uAC00\uB098",
        )
        for ((apart, composed) in names) {
            val iPhone = TrackDescriptor(TrackId("1"), apart, durationMs = 200_000)
            val android = TrackDescriptor(
                TrackId("9"), composed, album = "Download", durationMs = 200_000, folderPath = "Download",
            )
            assertEquals(listOf("9") to 0, heartOf(iPhone, android), composed)
            assertEquals(listOf("1") to 0, heartOf(android, iPhone), composed)
        }
    }

    @Test
    fun twoSongsOneInEachSpellingAreTwoCopiesOfOneName() = runTest {
        val saved = track("1", "Caf\u00E9", "Artist", "Album", 200_000)
        val composed = track("8", "Caf\u00E9", "Artist", "Album", 200_000)
        val apart = track("9", "Cafe\u0301", "Artist", "Album", 200_000)
        assertEquals(emptyList<String>() to 1, heartOf(saved, composed, apart))
        // The copy of exactly the saved length is the one, as for two copies spelled alike.
        assertEquals(listOf("9") to 0, heartOf(saved, composed.copy(durationMs = 200_400), apart))
    }

    @Test
    fun aRealAlbumOnBothSidesIsNeverPassedOver() = runTest {
        val miss = emptyList<String>() to 1
        val saved = track("1", "Song", "Artist", "First Album", 200_000)
        assertEquals(miss, heartOf(saved, track("9", "Song", "Artist", "Second Album", 200_000)))
        // An album kept in a folder of its own name looks like none: only the very same length counts there.
        assertEquals(miss, heartOf(saved, untagged("9", "Music/Artist/Second Album", durationMs = 200_300)))
        // A second song of that name and length, on a real album: nothing says which it was.
        assertEquals(miss, heartOf(untagged("1", "Download"), untagged("9", "Music"), track("8", "Song", "Artist", "Album", 200_000)))
        // Another artist, or one side without.
        assertEquals(miss, heartOf(untagged("1", "Download"), untagged("9", "Music", artist = "Else")))
        assertEquals(miss, heartOf(untagged("1", "Download", artist = null), untagged("9", "Music")))
        // No length to go by.
        assertEquals(miss, heartOf(untagged("1", "Download", durationMs = null), untagged("9", "Music")))
    }

    @Test
    fun aSongFoundWithoutItsAlbumIsNotAlsoAnotherSongOfThatName() = runTest {
        val studio = track("1", "Song", "Artist", "Studio", 200_000)
        val live = track("2", "Song", "Artist", "Live", 201_000)
        val source = fixture(listOf(studio, live))
        source.history.record(event(studio.id, 100))
        source.history.record(event(live.id, 200))
        val backup = source.service.exportEncoded()

        // The file is as long as the first: the second was another one.
        val exact = fixture(listOf(track("9", "Song", "Artist", "", 200_000)))
        assertEquals(1, exact.service.importEncoded(backup, LocalBackupRestoreMode.MERGE).unresolvedTrackReferences)
        assertEquals(listOf(event(TrackId("9"), 100)), exact.history.allEvents())
        // As long as neither: it may be either.
        val between = fixture(listOf(track("9", "Song", "Artist", "", 200_500)))
        assertEquals(2, between.service.importEncoded(backup, LocalBackupRestoreMode.MERGE).unresolvedTrackReferences)
        assertEquals(emptyList(), between.history.allEvents())
    }

    @Test
    fun twoCopiesOfOneLengthStayUnresolvedOnAnotherPhone() = runTest {
        val source = fixture(listOf(track("11", "Song", "Artist", "Album", 215_000)))
        source.favorites.toggle(TrackId("11"))
        val encoded = source.service.exportEncoded()

        val device = fixture(
            listOf(track("801", "Song", "Artist", "Album", 215_000), track("802", "Song", "Artist", "Album", 215_000)),
        )
        val report = device.service.importEncoded(encoded = encoded, mode = LocalBackupRestoreMode.MERGE)

        // Nothing says which of the two it was.
        assertEquals(1, report.unresolvedTrackReferences)
        assertEquals(emptyList(), device.favorites.all())
    }

    @Test
    fun indexedResolverHandlesLargeMetadataFallbackWithoutLibraryWideScanPerReference() = runTest {
        val count = 5_000
        val destinationTracks = List(count) { index ->
            track("new-$index", "Shared", "Artist", "Album", index * 5_000L)
        }
        val snapshot = emptySnapshot().copy(
            tracks = List(count) { index ->
                LocalBackupTrackReference(
                    originalId = "old-$index",
                    title = "Shared",
                    artist = "Artist",
                    album = "Album",
                    durationMs = index * 5_000L,
                )
            },
        )

        val report = fixture(destinationTracks).service.restoreNamedByAPlaylist(snapshot)

        assertEquals(count, report.resolvedTrackReferences)
        assertEquals(0, report.unresolvedTrackReferences)
    }

    @Test
    fun idOnlyReferencesRestoreWhileTheDeviceStillConfirmsTheIds() = runTest {
        // An export taken while the library was unavailable stores bare ids, and a track whose tags
        // MediaStore could not read keeps its duration alone. Both must come back on the same device.
        val snapshot = emptySnapshot().copy(
            tracks = listOf(
                LocalBackupTrackReference("bare", null, null, null, null),
                LocalBackupTrackReference("untagged", null, null, null, 180_000),
            ),
            playlists = listOf(
                LocalBackupPlaylist("mix", "Mix", 1, listOf("bare", "untagged")),
            ),
        )
        val destination = fixture(
            listOf(
                track("bare", "Title", "Artist", "Album", 120_000),
                TrackDescriptor(TrackId("untagged"), durationMs = 180_000),
            ),
        )

        val report = destination.service.restore(
            snapshot,
            LocalBackupRestoreMode.REPLACE,
            noSections().copy(playlists = true),
        )

        assertEquals(2, report.resolvedTrackReferences)
        assertEquals(0, report.unresolvedTrackReferences)
        assertContentEquals(listOf("bare", "untagged"), destination.playlists.all().single().trackIds)
    }

    @Test
    fun anIdOnlyReferenceStaysUnresolvedWhenTheDeviceIdsWereReassigned() = runTest {
        // A described reference no longer fits the track that holds its id, so the ids in this
        // backup were reused; the bare id of a track the export could not describe must not claim one.
        val snapshot = emptySnapshot().copy(
            tracks = listOf(
                LocalBackupTrackReference("moved", "Old title", "Artist", "Album", 100_000),
                LocalBackupTrackReference("bare", null, null, null, null),
            ),
        )
        val destination = fixture(
            listOf(
                track("moved", "New title", "Artist", "Album", 100_000),
                track("bare", "Something else", "Other", "Other", 100_000),
            ),
        )

        val report = destination.service.restoreNamedByAPlaylist(snapshot)

        assertEquals(0, report.resolvedTrackReferences)
        assertEquals(2, report.unresolvedTrackReferences)
    }

    @Test
    fun anIdOnlyReferenceStaysUnresolvedWhenADescribedReferenceLostItsTrack() = runTest {
        // A described reference has no track under its id at all, so this snapshot's ids are not
        // confirmed: the bare id must not claim whatever unrelated track the device keeps under it.
        val snapshot = emptySnapshot().copy(
            tracks = listOf(
                LocalBackupTrackReference("gone", "Old title", "Artist", "Album", 100_000),
                LocalBackupTrackReference("bare", null, null, null, null),
            ),
        )
        val destination = fixture(listOf(track("bare", "Something else", "Other", "Other", 100_000)))

        val report = destination.service.restoreNamedByAPlaylist(snapshot)

        assertEquals(0, report.resolvedTrackReferences)
        assertEquals(2, report.unresolvedTrackReferences)
    }

    @Test
    fun idOnlySnapshotWithoutAnyDescribedReferenceRestoresOnTheSameDevice() = runTest {
        // An export taken while the library was unavailable describes no reference at all, so there
        // is no evidence against its ids and the same device must still bring the bare ids back.
        val snapshot = emptySnapshot().copy(
            tracks = listOf(LocalBackupTrackReference("bare", null, null, null, null)),
            playlists = listOf(LocalBackupPlaylist("mix", "Mix", 1, listOf("bare"))),
        )
        val destination = fixture(listOf(track("bare", "Title", "Artist", "Album", 120_000)))

        val report = destination.service.restore(
            snapshot,
            LocalBackupRestoreMode.REPLACE,
            noSections().copy(playlists = true),
        )

        assertEquals(1, report.resolvedTrackReferences)
        assertEquals(0, report.unresolvedTrackReferences)
        assertContentEquals(listOf("bare"), destination.playlists.all().single().trackIds)
    }

    @Test
    fun replaceRestoreIsRefusedWhileTheDeviceLibraryReportsNoTracks() = runTest {
        val song = track("song", "Song", "Artist", "Album", 120_000)
        val source = fixture(listOf(song))
        source.playlists.create("Mix", listOf(song.id))
        source.history.record(event(song.id, 100))
        source.library.hide(song.id)
        source.exclusions.excludeTrack(song.id)
        val encoded = source.service.exportEncoded()

        // A scan without the media permission returns nothing, which is not proof of deletion.
        val destination = fixture(emptyList())
        destination.playlists.create("Kept")
        destination.history.record(event(TrackId("kept"), 50))
        destination.library.hide(TrackId("kept"))
        destination.exclusions.excludeTrack(TrackId("kept"))

        val failure = assertFailsWith<LocalBackupRestoreException> {
            destination.service.importEncoded(encoded, LocalBackupRestoreMode.REPLACE)
        }

        assertTrue(failure.completedSections.isEmpty())
        assertTrue(failure.cause is LocalBackupLibraryUnavailableException)
        assertEquals(listOf("Kept"), destination.playlists.all().map { it.name })
        assertContentEquals(
            listOf("kept"),
            destination.history.recentEvents(Int.MAX_VALUE).map { it.trackId.value },
        )
        assertEquals(setOf(TrackId("kept")), destination.library.hiddenTrackIds())
        assertEquals(setOf(TrackId("kept")), destination.exclusions.load().trackIds)
    }

    @Test
    fun replaceRestoreIsRefusedWhenNothingMatchesANonEmptyLibrary() = runTest {
        val song = track("song", "Song", "Artist", "Album", 120_000)
        val source = fixture(listOf(song))
        source.playlists.create("Mix", listOf(song.id))
        source.history.record(event(song.id, 100))
        source.library.hide(song.id)
        source.exclusions.excludeTrack(song.id)
        val encoded = source.service.exportEncoded()

        // The library is not empty, but the media database was rebuilt under unrelated ids, so no
        // reference can be confirmed: replacing the stored sets would still drop them.
        val destination = fixture(
            listOf(track("other", "Other", "Other artist", "Other album", 90_000)),
        )
        destination.playlists.create("Kept", listOf(TrackId("kept")))
        destination.history.record(event(TrackId("kept"), 50))
        destination.library.hide(TrackId("kept"))
        destination.exclusions.excludeTrack(TrackId("kept"))

        val failure = assertFailsWith<LocalBackupRestoreException> {
            destination.service.importEncoded(encoded, LocalBackupRestoreMode.REPLACE)
        }

        assertTrue(failure.completedSections.isEmpty())
        assertTrue(failure.cause is LocalBackupLibraryUnavailableException)
        assertEquals(listOf("Kept"), destination.playlists.all().map { it.name })
        assertContentEquals(
            listOf("kept"),
            destination.history.recentEvents(Int.MAX_VALUE).map { it.trackId.value },
        )
        assertEquals(setOf(TrackId("kept")), destination.library.hiddenTrackIds())
        assertEquals(setOf(TrackId("kept")), destination.exclusions.load().trackIds)
    }

    @Test
    fun mergeRestoreIntoAnEmptyDeviceLibraryIsRefusedAndChangesNothing() = runTest {
        val song = track("song", "Song", "Artist", "Album", 120_000)
        val source = fixture(listOf(song))
        source.playlists.create("Mix", listOf(song.id))
        source.history.record(event(song.id, 100))
        val encoded = source.service.exportEncoded()

        val destination = fixture(emptyList())
        // An id of its own: two stores that create a playlist in the same millisecond give both the same id, and a
        // merge takes two playlists with one id for one playlist.
        destination.playlists.replaceAll(
            listOf(io.github.nikitasud.latentjam.library.Playlist("kept-id", "Kept", listOf("kept"))),
        )
        destination.history.record(event(TrackId("kept"), 50))

        // Just installed again, without access to the music yet: an empty "Mix" and "Backup restored" would be wrong.
        val result = runCatching { destination.service.importEncoded(encoded, LocalBackupRestoreMode.MERGE) }

        assertEquals(
            LocalBackupRestoreOutcome(reloadApp = false, message = LocalBackupRestoreMessage.NO_MUSIC),
            localBackupRestoreOutcome(result),
        )
        assertEquals(listOf("Kept"), destination.playlists.all().map { it.name })
        assertContentEquals(
            listOf("kept"),
            destination.history.recentEvents(Int.MAX_VALUE).map { it.trackId.value },
        )
    }

    @Test
    fun replaceRestoreOfSectionsWithoutTrackReferencesWorksWithoutALibrary() = runTest {
        val source = fixture(listOf(track("song", "Song", "Artist", "Album", 120_000)))
        source.settings.setThemeMode(ThemeMode.DARK)
        source.searches.record("Виктор Цой")
        val encoded = source.service.exportEncoded()

        val destination = fixture(emptyList())
        val report = destination.service.importEncoded(
            encoded,
            LocalBackupRestoreMode.REPLACE,
            noSections().copy(settings = true, recentSearches = true),
        )

        assertEquals(
            setOf(LocalBackupSection.SETTINGS, LocalBackupSection.RECENT_SEARCHES),
            report.completedSections,
        )
        assertEquals(ThemeMode.DARK, destination.settings.themeMode.value)
        assertContentEquals(listOf("Виктор Цой"), destination.searches.recent(Int.MAX_VALUE))
    }

    // ------------------------------------------------- v9: favourites and duplicate decisions

    @Test
    fun codecRoundTripsFavoritesNewestFirstAndDuplicateDecisionsInV9() {
        // The codec writes track references in id order, so the snapshot lists them that way.
        val references = listOf("b", "c", "d", "file:\nКИНО\t1").map {
            LocalBackupTrackReference(it, "Title $it", "Artist", null, 200_000)
        }
        val snapshot = emptySnapshot().copy(
            tracks = references,
            favoriteTrackReferenceIds = listOf("c", "file:\nКИНО\t1", "b"),
            duplicateVerdicts = listOf(listOf("b", "c"), listOf("file:\nКИНО\t1", "c", "d")),
        )

        val encoded = LocalBackupCodec.encode(snapshot)

        assertEquals(snapshot, LocalBackupCodec.decode(encoded))
        assertTrue(encoded.startsWith("LATENTJAM-LOCAL-BACKUP\t12\n"))
        // One record per heart, newest first; one per verdict, every track of it on the line.
        assertEquals(
            listOf("F\ts63", "F\ts${"file:\nКИНО\t1".hex()}", "F\ts62"),
            encoded.lines().filter { it.startsWith("F\t") },
        )
        assertEquals(
            listOf("N\ts62\ts63", "N\ts${"file:\nКИНО\t1".hex()}\ts63\ts64"),
            encoded.lines().filter { it.startsWith("N\t") },
        )
        assertTrue(LocalBackupCodec.decode(encoded).carriesFavoritesAndDuplicateDecisions)
    }

    @Test
    fun aFrozenV9FileReadsItsFavoritesAndDecisions() {
        // A literal fixture: hex("a") = 61, hex("b") = 62.
        val fixture =
            "LATENTJAM-LOCAL-BACKUP\t9\n" +
                "C\t5\n" +
                "S\tSYSTEM\ttracks\tdynamic\t20\t1\t1\t0\t0\t0\n" +
                "T\ts61\ts41\tn\tn\t1000\n" +
                "T\ts62\ts42\tn\tn\t2000\n" +
                "F\ts62\n" +
                "F\ts61\n" +
                "N\ts61\ts62\n"

        val decoded = LocalBackupCodec.decode(fixture)

        assertEquals(listOf("b", "a"), decoded.favoriteTrackReferenceIds)
        assertEquals(listOf(listOf("a", "b")), decoded.duplicateVerdicts)
    }

    @Test
    fun favoritesAndDecisionsAreV9RecordsThatEveryMalformedShapeFailsWhole() {
        val v9 =
            "LATENTJAM-LOCAL-BACKUP\t9\nC\t1\n" +
                "S\tSYSTEM\ttracks\tdynamic\t20\t1\t1\t0\t0\t0\n" +
                "T\ts61\tn\tn\tn\tn\nT\ts62\tn\tn\tn\tn\n"
        val v8 = v9.replaceFirst("\t9\n", "\t8\n")
        assertEquals(1, LocalBackupCodec.decode(v9 + "F\ts61\n").favoriteTrackReferenceIds.size)
        for (malformed in listOf(
            v8 + "F\ts61\n", // a v8 file cannot carry favourites,
            v8 + "N\ts61\ts62\n", // nor duplicate decisions
            v9 + "F\ts61\nF\ts61\n", // a heart repeated loses which copy is newer
            v9 + "F\ts7a\n", // a heart without its track reference
            v9 + "F\ts61\ts62\n", // one heart per record
            v9 + "F\tnot-hex\n",
            v9 + "N\ts61\n", // a verdict needs two recordings
            v9 + "N\ts61\ts61\n",
            v9 + "N\ts61\ts7a\n",
        )) {
            assertFailsWith<LocalBackupFormatException>(malformed.lines().dropLast(1).last()) {
                LocalBackupCodec.decode(malformed)
            }
        }
        val base = emptySnapshot().copy(
            tracks = listOf("a", "b").map { LocalBackupTrackReference(it, null, null, null, null) },
        )
        assertFailsWith<LocalBackupFormatException> {
            LocalBackupCodec.encode(base.copy(formatVersion = 8, favoriteTrackReferenceIds = listOf("a")))
        }
        assertFailsWith<LocalBackupFormatException> {
            LocalBackupCodec.validate(base.copy(duplicateVerdicts = List(2_001) { listOf("a", "b") }))
        }
    }

    @Test
    fun everyOlderVersionStillReadsAndCarriesNoFavoritesOrDecisions() {
        // The frozen shapes above, one per version, plus v7 and v8 as the last builds wrote them.
        val settings3 = "S\tSYSTEM\ttracks\tdynamic\t20\t1\t1\t0\t0\t0\n"
        val fixtures = mapOf(
            1 to "C\t1\nS\tSYSTEM\ttracks\tdynamic\t20\t1\t1\nP\ts6c6567616379\ts4c6567616379206d6978\t2\n",
            2 to "C\t1\nS\tSYSTEM\ttracks\tdynamic\t20\t1\t1\nT\ts747261636b\tn\tn\tn\tn\n" +
                "P\ts6964\ts6d6978\t2\t1\ts747261636b\nH\ts747261636b\t10\t20\tn\t0\t0\tn\n",
            3 to "C\t1\n$settings3",
            4 to "C\t0\n$settings3" + "L\tLJPL1|map,tracks,albums,artists,genres,folders,playlists,for_you|genres\n" +
                "T\ts74\tn\tn\tn\tn\nH\ts74\t10\t20\tn\t0\t0\tn\t15\n",
            5 to "C\t1\n$settings3" + "T\ts74\tn\tn\tn\tn\n" +
                "H\ts74\t10\t20\tn\t0\t0\tn\t15\t1\ts534b49505f4e455854\t2\ts616c62756d3a6b\n",
            6 to "C\t17\nS\tDARK\tmap\tsmart\t40\t1\t1\t1\t0\t5\n" +
                "L\tLJPL1|map,tracks,albums,artists,genres,folders,playlists,for_you|genres\nV\t3\n",
            7 to "C\t1\n$settings3" + "V\t3\nO\ttitle:ascending\trecent:descending\tyear:ascending\n" +
                "T\ts74\ts54\tn\tn\t1000\nD\ts74\nX\ts74\nA\ts56\n",
            8 to "C\t1\n$settings3" + "G\tDESCENDING,ASCENDING,ASCENDING\nV\t3\n" +
                "O\ttitle:ascending\trecent:descending\tyear:ascending\n" +
                "T\ts74\ts54\tn\tn\t1000\nP\ts6964\ts6d6978\t2\t0\ts74\nQ\ts71\nD\ts74\n",
        )
        assertEquals((1..8).toSet(), fixtures.keys)
        for ((version, body) in fixtures) {
            val decoded = LocalBackupCodec.decode("LATENTJAM-LOCAL-BACKUP\t$version\n$body")
            assertEquals(version, decoded.formatVersion)
            assertFalse(decoded.carriesFavoritesAndDuplicateDecisions, "v$version")
            assertTrue(decoded.favoriteTrackReferenceIds.isEmpty(), "v$version")
            assertTrue(decoded.duplicateVerdicts.isEmpty(), "v$version")
        }
        val v8 = LocalBackupCodec.decode("LATENTJAM-LOCAL-BACKUP\t8\n" + fixtures.getValue(8))
        assertEquals(GroupSortOrders(artists = SongSortDirection.DESCENDING), v8.settings.groupSortOrders)
        assertEquals(listOf("t"), v8.playlists.single().trackReferenceIds)
    }

    @Test
    fun restoringAnOlderFileLeavesFavoritesAndDecisionsExactlyAsTheyWere() = runTest {
        val song = track("t", "T", "Artist", "Album", 1_000)
        val other = track("u", "U", "Artist", "Album", 2_000)
        val fixture = fixture(listOf(song, other))
        fixture.favorites.replace(listOf(other.id, song.id))
        DuplicateDismissals.rememberIn(fixture.settings, listOf(song.id, other.id))
        val verdictsBefore = fixture.settings.readDuplicateDismissalsPayload()
        // A v8 file that names the same track in a playlist, hidden and SMART exclusion: a REPLACE
        // restore of it must leave the hearts and the verdicts alone, as every restore did before.
        val v8 = "LATENTJAM-LOCAL-BACKUP\t8\nC\t1\nS\tSYSTEM\ttracks\tdynamic\t20\t1\t1\t0\t0\t0\n" +
            "T\ts74\ts54\tn\tn\t1000\nP\ts6964\ts6d6978\t2\t0\ts74\nD\ts74\n"

        for (mode in LocalBackupRestoreMode.entries) {
            val report = fixture.service.importEncoded(v8, mode)

            assertEquals(listOf(other.id, song.id), fixture.favorites.all(), "$mode")
            assertEquals(verdictsBefore, fixture.settings.readDuplicateDismissalsPayload(), "$mode")
            assertFalse(LocalBackupSection.FAVORITES in report.completedSections)
            assertFalse(LocalBackupSection.DUPLICATE_DECISIONS in report.completedSections)
            assertTrue(LocalBackupSection.PLAYLISTS in report.completedSections)
            assertEquals(0, report.favoritesApplied)
        }
        assertContentEquals(listOf("t"), fixture.playlists.all().single().trackIds)
    }

    @Test
    fun favoritesAndDecisionsTravelToAnotherDeviceInTheirOrder() = runTest {
        val tracks = listOf("a", "b", "c", "d").map { track("old-$it", "Song $it", "Artist", "Album", 100_000) }
        val (a, b, c, d) = tracks
        val source = fixture(tracks)
        listOf(a, b, c).forEach { source.favorites.toggle(it.id) } // newest first: c, b, a
        DuplicateDismissals.rememberIn(source.settings, listOf(a.id, b.id))
        DuplicateDismissals.rememberIn(source.settings, listOf(c.id, d.id, b.id))

        val encoded = source.service.exportEncoded()
        // Another device: the same songs under other ids, so every reference matches by its tags.
        val destination = fixture(tracks.map { it.copy(id = TrackId(it.id.value.replace("old", "new"))) })
        val report = destination.service.importEncoded(encoded, LocalBackupRestoreMode.MERGE)

        assertEquals(listOf("new-c", "new-b", "new-a"), destination.favorites.all().map { it.value })
        assertEquals(
            listOf(listOf("new-a", "new-b"), listOf("new-b", "new-c", "new-d")),
            DuplicateDismissals.verdicts(destination.settings.readDuplicateDismissalsPayload())
                .map { verdict -> verdict.map { it.value } },
        )
        assertEquals(3, report.favoritesApplied)
        assertEquals(2, report.duplicateDecisionsApplied)
        assertEquals(0, report.unresolvedTrackReferences)
        assertTrue(LocalBackupSection.FAVORITES in report.completedSections)
        assertTrue(LocalBackupSection.DUPLICATE_DECISIONS in report.completedSections)
    }

    @Test
    fun aMergeKeepsEveryCurrentHeartInPlaceAndAddsTheRestoredOnesAfterInTheirOrder() = runTest {
        val tracks = listOf("a", "b", "c", "x").map { track(it, "Song $it", "Artist", "Album", 100_000) }
        val (a, b, c, x) = tracks
        val fixture = fixture(tracks)
        fixture.favorites.replace(listOf(c.id, b.id, a.id))
        val encoded = fixture.service.exportEncoded()
        // Since that backup: a un-hearted, x hearted, so the device now reads x, c, b.
        fixture.favorites.replace(listOf(x.id, c.id, b.id))

        fixture.service.importEncoded(encoded, LocalBackupRestoreMode.MERGE)
        assertEquals(listOf(x.id, c.id, b.id, a.id), fixture.favorites.all())

        // The same file again changes nothing: every heart in it is already here.
        fixture.service.importEncoded(encoded, LocalBackupRestoreMode.MERGE)
        assertEquals(listOf(x.id, c.id, b.id, a.id), fixture.favorites.all())

        assertEquals(listOf(b.id, c.id, x.id), mergedFavorites(listOf(b.id), listOf(c.id, b.id, x.id)))
        assertEquals(listOf(c.id), mergedFavorites(emptyList(), listOf(c.id)))
    }

    @Test
    fun aReplaceRestoreBringsBackTheBackupsHeartsExactly() = runTest {
        val tracks = listOf("a", "b", "x").map { track(it, "Song $it", "Artist", "Album", 100_000) }
        val (a, b, x) = tracks
        val fixture = fixture(tracks)
        fixture.favorites.replace(listOf(b.id, a.id))
        DuplicateDismissals.rememberIn(fixture.settings, listOf(a.id, b.id))
        val encoded = fixture.service.exportEncoded()
        fixture.favorites.replace(listOf(x.id))
        DuplicateDismissals.rememberIn(fixture.settings, listOf(a.id, x.id))

        fixture.service.importEncoded(encoded, LocalBackupRestoreMode.REPLACE)

        assertEquals(listOf(b.id, a.id), fixture.favorites.all())
        assertEquals(
            listOf(listOf(a.id, b.id)),
            DuplicateDismissals.verdicts(fixture.settings.readDuplicateDismissalsPayload()),
        )
    }

    @Test
    fun heartsAndVerdictMembersThatMatchNothingAreSkippedAndCounted() = runTest {
        val a = track("a", "Song a", "Artist", "Album", 100_000)
        val b = track("b", "Song b", "Artist", "Album", 110_000)
        val gone = track("gone", "Lost song", "Artist", "Album", 120_000)
        val source = fixture(listOf(a, b, gone))
        source.favorites.replace(listOf(gone.id, a.id))
        DuplicateDismissals.rememberIn(source.settings, listOf(a.id, gone.id))
        DuplicateDismissals.rememberIn(source.settings, listOf(a.id, b.id, gone.id))
        val encoded = source.service.exportEncoded()

        val destination = fixture(listOf(a, b))
        val report = destination.service.importEncoded(encoded, LocalBackupRestoreMode.MERGE)

        // One reference (the lost song) is unmatched, however many records name it.
        assertEquals(1, report.unresolvedTrackReferences)
        assertEquals(listOf(a.id), destination.favorites.all())
        assertEquals(1, report.favoritesApplied)
        // {a, gone} keeps nothing apart here; {a, b, gone} still keeps a and b apart.
        assertEquals(
            listOf(listOf(a.id, b.id)),
            DuplicateDismissals.verdicts(destination.settings.readDuplicateDismissalsPayload()),
        )
        assertEquals(1, report.duplicateDecisionsApplied)
    }

    @Test
    fun aRestoreNeverEmptiesFavoritesOrDecisionsWhileTheLibraryIsNotLoaded() = runTest {
        val song = track("song", "Song", "Artist", "Album", 120_000)
        val other = track("other", "Other", "Artist", "Album", 130_000)
        val source = fixture(listOf(song, other))
        source.favorites.replace(listOf(song.id))
        DuplicateDismissals.rememberIn(source.settings, listOf(song.id, other.id))
        val encoded = source.service.exportEncoded()

        // A scan without the media permission returns nothing, which is not proof of deletion.
        val destination = fixture(emptyList())
        destination.favorites.replace(listOf(TrackId("kept")))
        DuplicateDismissals.rememberIn(destination.settings, listOf(TrackId("k1"), TrackId("k2")))
        val verdictsBefore = destination.settings.readDuplicateDismissalsPayload()
        val onlyTheNewSections = noSections().copy(favorites = true, duplicateDecisions = true)

        val failure = assertFailsWith<LocalBackupRestoreException> {
            destination.service.importEncoded(encoded, LocalBackupRestoreMode.REPLACE, onlyTheNewSections)
        }
        assertTrue(failure.completedSections.isEmpty())
        assertTrue(failure.cause is LocalBackupLibraryUnavailableException)
        assertEquals(listOf(TrackId("kept")), destination.favorites.all())
        assertEquals(verdictsBefore, destination.settings.readDuplicateDismissalsPayload())

        // A merge could add nothing either.
        assertFailsWith<LocalBackupRestoreException> {
            destination.service.importEncoded(encoded, LocalBackupRestoreMode.MERGE, onlyTheNewSections)
        }
        assertEquals(listOf(TrackId("kept")), destination.favorites.all())
        assertEquals(verdictsBefore, destination.settings.readDuplicateDismissalsPayload())
    }

    @Test
    fun aHeartChangedWhileTheMergeRunsIsKeptNotOverwritten() = runTest {
        val tracks = listOf("a", "b", "x").map { track(it, "Song $it", "Artist", "Album", 100_000) }
        val (a, b, x) = tracks
        val source = fixture(tracks)
        source.favorites.replace(listOf(b.id, a.id))
        val encoded = source.service.exportEncoded()

        val stored = DefaultFavorites(InMemoryFavoritesStore())
        // The listener hearts x between the merge's read and its write.
        val racing = object : Favorites by stored {
            var raced = false
            override suspend fun replaceIfUnchanged(expected: List<TrackId>, replacement: List<TrackId>): Boolean {
                if (!raced) {
                    raced = true
                    stored.toggle(x.id)
                }
                return stored.replaceIfUnchanged(expected, replacement)
            }
        }
        val destination = fixture(tracks)
        val service = LocalBackupService(
            destination.settings,
            destination.playlists,
            destination.history,
            destination.searches,
            destination.library,
            destination.exclusions,
            racing,
        )

        service.importEncoded(encoded, LocalBackupRestoreMode.MERGE)

        assertEquals(listOf(x.id, b.id, a.id), stored.all())
    }

    @Test
    fun theFindersVerdictAndARestoreWriteThroughTheSameStore() = runTest {
        val settings = FakeSettings()
        DuplicateDismissals.rememberIn(settings, listOf(TrackId("b"), TrackId("a")))
        DuplicateDismissals.restore(settings, listOf(listOf(TrackId("c"), TrackId("d"))), replace = false)
        assertEquals(
            listOf(listOf(TrackId("c"), TrackId("d")), listOf(TrackId("a"), TrackId("b"))),
            DuplicateDismissals.verdicts(settings.readDuplicateDismissalsPayload()),
        )

        DuplicateDismissals.restore(settings, listOf(listOf(TrackId("f"), TrackId("e"))), replace = true)
        assertEquals(listOf(listOf(TrackId("e"), TrackId("f"))), DuplicateDismissals.verdicts(settings.readDuplicateDismissalsPayload()))
    }

    @Test
    fun aDecisionThatOutgrowsTheStoreUnderThisDevicesIdsIsReportedNotClaimed() = runTest {
        // One verdict on 1,000 tracks, written where their ids are short (Android's numeric ones)...
        val tracks = (1..1_000).map { track("$it", "Song $it", "Artist", "Album", 100_000L + it) }
        val source = fixture(tracks)
        DuplicateDismissals.rememberIn(source.settings, tracks.map { it.id })
        val encoded = source.service.exportEncoded()
        // ...restored where the same songs have ids of about 150 characters (iOS keeps an imported
        // file's relative path as its id): the record, twice that in hex, no longer fits the store.
        val folder = "Imported/A rather long artist name/An album title (Remastered Deluxe Edition)/"
        val longIds = tracks.map { it.copy(id = TrackId(folder.padEnd(140, '_') + it.id.value + ".flac")) }

        for (mode in LocalBackupRestoreMode.entries) {
            val destination = fixture(longIds)
            val report = destination.service.importEncoded(
                encoded,
                mode,
                noSections().copy(duplicateDecisions = true),
            )

            assertEquals(
                emptyList(),
                DuplicateDismissals.verdicts(destination.settings.readDuplicateDismissalsPayload()),
                "$mode",
            )
            assertEquals(0, report.unresolvedTrackReferences, "$mode: every track matched")
            assertEquals(0, report.duplicateDecisionsApplied, "$mode: nothing was stored")
            assertEquals(1, report.duplicateDecisionsNotKept, "$mode")
            // The listener is told, instead of reading that the backup was restored in full.
            assertEquals(
                LocalBackupRestoreOutcome(
                    reloadApp = true,
                    message = LocalBackupRestoreMessage.RESTORED,
                    duplicateDecisionsNotKept = 1,
                ),
                localBackupRestoreOutcome(Result.success(report)),
                "$mode",
            )
        }
    }

    @Test
    fun aMergeIntoAFullStoreCountsTheRestoredDecisionsItLeftOut() = runTest {
        val settings = FakeSettings()
        val mine = (1..DuplicateDismissals.MAX_VERDICTS).map { listOf(TrackId("m$it"), TrackId("n$it")) }
        DuplicateDismissals.restore(settings, mine, replace = true)
        val restored = listOf(
            listOf(TrackId("r1"), TrackId("r2")),
            // Already said by a stored verdict: kept, though nothing new is written for it.
            listOf(TrackId("n7"), TrackId("m7")),
        )

        // The store keeps the newest verdicts, and a restored one counts as older than every verdict
        // made on this device, so a full store leaves the new one out.
        assertEquals(1, DuplicateDismissals.restore(settings, restored, replace = false))
        assertEquals(mine, DuplicateDismissals.verdicts(settings.readDuplicateDismissalsPayload()))
        assertEquals(2, DuplicateDismissals.restore(settings, restored, replace = true))
    }

    @Test
    fun aRestoreThatStopsAfterTheFavouritesStillReloadsTheAppAndSaysItStopped() = runTest {
        val tracks = listOf("a", "b").map { track(it, "Song $it", "Artist", "Album", 100_000) }
        val (a, b) = tracks
        val source = fixture(tracks)
        source.favorites.replace(listOf(b.id, a.id))
        source.history.record(event(a.id, 100))
        val encoded = source.service.exportEncoded()

        val destination = fixture(tracks)
        // Favourites are applied before the listening history, which fails to write here.
        val failingHistory = object : ListeningHistory by destination.history {
            override suspend fun merge(
                imported: List<ListenEvent>,
                maxEvents: Int,
                combine: (existing: List<ListenEvent>, imported: List<ListenEvent>) -> List<ListenEvent>,
            ): Int = error("disk full")
        }
        val service = LocalBackupService(
            destination.settings,
            destination.playlists,
            failingHistory,
            destination.searches,
            destination.library,
            destination.exclusions,
            destination.favorites,
        )

        val failure = assertFailsWith<LocalBackupRestoreException> {
            service.importEncoded(encoded, LocalBackupRestoreMode.MERGE)
        }
        assertTrue(LocalBackupSection.FAVORITES in failure.completedSections)
        assertEquals(listOf(b.id, a.id), destination.favorites.all(), "the hearts are already restored")

        // So the app re-reads them (and every other section that landed), and the listener still
        // learns that the restore stopped.
        assertEquals(
            LocalBackupRestoreOutcome(reloadApp = true, message = LocalBackupRestoreMessage.PARTIAL),
            localBackupRestoreOutcome(Result.failure(failure)),
        )
    }

    @Test
    fun theAppReloadsAfterEveryRestoreThatWroteASectionAndOnlyThen() {
        for (section in LocalBackupSection.entries) {
            assertEquals(
                LocalBackupRestoreOutcome(reloadApp = true, message = LocalBackupRestoreMessage.PARTIAL),
                localBackupRestoreOutcome(
                    Result.failure(LocalBackupRestoreException(setOf(section), IllegalStateException("disk full"))),
                ),
                "$section alone",
            )
        }
        assertEquals(
            LocalBackupRestoreOutcome(reloadApp = true, message = LocalBackupRestoreMessage.PARTIAL),
            localBackupRestoreOutcome(
                Result.failure(LocalBackupRestoreException(LocalBackupSection.entries.toSet(), IllegalStateException())),
            ),
        )
        // Refused before any section was applied: there is nothing new to show.
        assertEquals(
            LocalBackupRestoreOutcome(reloadApp = false, message = LocalBackupRestoreMessage.FAILED),
            localBackupRestoreOutcome(
                Result.failure(
                    LocalBackupRestoreException(emptySet(), LocalBackupLibraryUnavailableException("no tracks")),
                ),
            ),
        )
        assertEquals(
            LocalBackupRestoreOutcome(reloadApp = false, message = LocalBackupRestoreMessage.INVALID),
            localBackupRestoreOutcome(Result.failure(LocalBackupFormatException("Unsupported backup version"))),
        )
        assertEquals(
            LocalBackupRestoreOutcome(reloadApp = false, message = LocalBackupRestoreMessage.FAILED),
            localBackupRestoreOutcome(Result.failure(IllegalStateException("library unavailable"))),
        )
        assertEquals(
            LocalBackupRestoreOutcome(reloadApp = true, message = LocalBackupRestoreMessage.RESTORED),
            localBackupRestoreOutcome(Result.success(restoreReport(unresolvedTrackReferences = 0))),
        )
        assertEquals(
            LocalBackupRestoreOutcome(
                reloadApp = true,
                message = LocalBackupRestoreMessage.RESTORED_UNMATCHED,
                unmatchedTrackReferences = 3,
            ),
            localBackupRestoreOutcome(Result.success(restoreReport(unresolvedTrackReferences = 3))),
        )
    }

    /**
     * A backup of the desktop app, byte for byte as its own writer made it (desktop/crates/lj-backup, c7c880fcf)
     * from the data [desktopTwin] holds.
     */
    private val desktopBackup: String =
        "LATENTJAM-LOCAL-BACKUP\t12\n" +
            "C\t1001\n" +
            "S\tSYSTEM\ttracks\tdynamic\t20\t1\t1\t0\t0\t0\n" +
            "G\tASCENDING,ASCENDING,ASCENDING\n" +
            "L\tLJPL1|for_you,map,playlists,tracks,albums,artists,genres,folders,statistics|map,statistics\n" +
            "V\t2\n" +
            "O\ttitle:ascending\ttitle:ascending\tyear:descending\n" +
            "K\t" +
            "s4c4a4150317c616363656e743d66666438333433663b626c61636b3d66616c73653b636c6f75643d6e6f726d616c3b6d6f7" +
            "4696f6e3d747275653b706c617965723d636c6f75643b73686170653d726f756e643b6d696e693d636172643b6c6566743d6" +
            "6616c73653b616c62756d733d303b736d6172743d747275653b6861626974733d747275653b61646170746976655f63726f7" +
            "373666164653d66616c73653b616c62756d5f666f6c646572733d3b65715f707265736574733d3b706c61796c6973745f6f7" +
            "2646572733d34633461353035333331376337303663363137393733336136343635373336333635366536343639366536373" +
            "7633336336137303364333133623763336133643734363937343663363533613631373336333635366536343639366536373" +
            "3623b7265636f72645f636f756e74733d313030313a54322c50312c48322c51312c44312c58312c41312c46322c4e313b686" +
            "56172745f74696d65733d" +
            "\tdots\n" +
            "T\ts61\ts536f6e672041\ts417274697374\ts416c62756d\t200000\n" +
            "T\ts62\ts536f6e672042\ts417274697374\ts416c62756d\t240000\n" +
            "P\ts703d313b7c3a\ts4d6978\t0\t0\t2\ts61\ts62\ts62\ts61\n" +
            "H\ts61\t100\t60000\t120000\t0\t0\ts534d415254\tn\t0\tn\tn\tn\tn\tn\n" +
            "H\ts62\t200\t60000\t120000\t0\t0\ts534d415254\tn\t0\tn\tn\tn\tn\tn\n" +
            "Q\tsd092d0b8d0bad182d0bed18020d0a6d0bed0b9\n" +
            "D\ts62\n" +
            "X\ts61\n" +
            "A\ts566172696f75732041727469737473\n" +
            "F\ts62\n" +
            "F\ts61\n" +
            "N\ts61\ts62\n"

    private suspend fun desktopTwin(filled: Boolean = true): Fixture {
        val a = track("a", "Song A", "Artist", "Album", 200_000)
        val b = track("b", "Song B", "Artist", "Album", 240_000)
        val device = fixture(listOf(a, b))
        if (!filled) return device
        device.playlists.replaceAll(listOf(Playlist("p=1;|:", "Mix", listOf("a", "b"), createdAtMs = 0, addedTrackIds = listOf("b", "a"))))
        device.history.replace(listOf(event(a.id, 100), event(b.id, 200)))
        device.searches.record("Виктор Цой")
        device.library.hide(b.id)
        device.exclusions.excludeTrack(a.id)
        device.exclusions.excludeArtist("Various Artists")
        device.favorites.replace(listOf(b.id, a.id))
        DuplicateDismissals.rememberIn(device.settings, listOf(a.id, b.id))
        return device
    }

    /** Everything a restore of the lists may touch, to compare before and after. */
    private suspend fun Fixture.held(): List<Any?> = listOf(
        playlists.all(), history.allEvents(), searches.recent(Int.MAX_VALUE), library.hiddenTrackIds(), exclusions.load(),
        favorites.all(), DuplicateDismissals.verdicts(settings.readDuplicateDismissalsPayload()),
    )

    private fun lookOf(text: String): String =
        text.lineSequence().single { it.startsWith("K\t") }.split('\t')[1].drop(1).chunked(2)
            .map { it.toInt(16).toByte() }.toByteArray().decodeToString()

    /** [text] with its look's key list rewritten. */
    private fun withLook(text: String, rewrite: (String) -> String): String = text.lineSequence().joinToString("\n") { line ->
        if (line.startsWith("K\t")) "K\ts${rewrite(lookOf(text)).hex()}\t${line.split('\t')[2]}" else line
    }

    private fun withoutKey(text: String, key: String): String = withLook(text) { look ->
        look.split(';').filterNot { it.startsWith("$key=") }.joinToString(";")
    }

    /** [text] as every phone up to 0.9.9 wrote it. */
    private fun countless(text: String): String = withoutKey(withoutKey(text, "record_counts"), "playlist_orders")

    /** [text] up to the end of its first line of the kind [tag], as a copy cut there. */
    private fun cutAfterFirst(text: String, tag: String): String {
        val start = text.indexOf("\n$tag\t") + 1
        check(start > 0)
        return text.substring(0, text.indexOf('\n', start) + 1)
    }

    @Test
    fun aBackupCutShortAnywhereIsRefusedAndChangesNothing() = runTest {
        val own = desktopTwin().service.exportEncoded()
        for (text in listOf(own, desktopBackup)) {
            val ends = text.indices.filter { text[it] == '\n' }.map { it + 1 }
            assertTrue(ends.size > 12)
            // Every line end but the last, then the last line without its break, and without a byte or two of its id.
            val cuts = ends.dropLast(1) + (text.length - 1) + (text.length - 2) + (text.length - 3)
            val device = desktopTwin()
            val before = device.held()
            for (cut in cuts) for (mode in LocalBackupRestoreMode.entries) {
                val failure = assertFailsWith<LocalBackupFormatException>("cut at $cut, $mode") {
                    device.service.importEncoded(text.substring(0, cut), mode)
                }
                assertEquals(LocalBackupRestoreMessage.INVALID, localBackupRestoreOutcome(Result.failure(failure)).message)
                assertEquals(before, device.held(), "cut at $cut, $mode")
            }
            device.service.importEncoded(text, LocalBackupRestoreMode.REPLACE)
            assertEquals(before, device.held())
        }
    }

    @Test
    fun recordCountsAreCheckedAsTheDesktopChecksThem() {
        assertContains(lookOf(desktopBackup), ";record_counts=1001:T2,P1,H2,Q1,D1,X1,A1,F2,N1")
        fun counted(value: String) = withLook(desktopBackup) { look ->
            look.split(';').joinToString(";") { if (it.startsWith("record_counts=")) "record_counts=$value" else it }
        }
        for (refused in listOf(
            "1001:T2,P1,H2,Q1,D1,X1,A1,F2,N2", // one more than the file holds
            "1001:T2x,P1,H2,Q1,D1,X1,A1,F2,N1",
            "1001:T2,P1,H2,Q1,D1,X1,A1,F2",
            "1001:T2,P1,H2,Q1,D1,X1,A1,F2,N1,Z1",
            "1001:P1,T2,H2,Q1,D1,X1,A1,F2,N1",
            "1001:T+2,P1,H2,Q1,D1,X1,A1,F2,N1",
            ":T2,P1,H2,Q1,D1,X1,A1,F2,N1",
            "",
        )) assertFailsWith<LocalBackupFormatException>(refused) { LocalBackupCodec.decode(counted(refused)) }
        // Counts of another moment are another file's, which an older desktop carried over: they say nothing here.
        assertEquals(2, LocalBackupCodec.decode(counted("5:T9,P9,H9,Q9,D9,X9,A9,F9,N9")).favoriteTrackReferenceIds.size)
        // Every writer of v11 and v12 writes the look before the lists.
        for (version in listOf(11, 12)) assertFailsWith<LocalBackupFormatException> {
            LocalBackupCodec.decode("LATENTJAM-LOCAL-BACKUP\t$version\nC\t1\nS\tSYSTEM\ttracks\tdynamic\t20\t1\t1\t0\t0\t0\n")
        }
    }

    @Test
    fun aReplaceFromACutBackupWithoutCountsKeepsWhatTheFileCannotShowItHeld() = runTest {
        val old = countless(desktopBackup)
        val c = TrackId("c")
        suspend fun device(): Fixture {
            val songs = listOf("a", "b", "c").map { track(it, "Song ${it.uppercase()}", "Artist", "Album", if (it == "a") 200_000 else 240_000) }
            return fixture(songs).also {
                it.playlists.replaceAll(listOf(Playlist("own", "Own", listOf("c"))))
                it.history.record(event(c, 999))
                it.searches.record("typed here")
                it.library.hide(c)
                it.exclusions.excludeArtist("Own artist")
                it.favorites.replace(listOf(c))
                DuplicateDismissals.rememberIn(it.settings, listOf(TrackId("b"), c))
            }
        }
        suspend fun Fixture.starts() = history.allEvents().map { it.startedAtMs }
        suspend fun Fixture.playlistIds() = playlists.all().map { it.id }.toSet()

        // Cut after the tracks: the file shows nothing of any list.
        var target = device()
        var before = target.held()
        val lists = LocalBackupSection.entries.toSet() - LocalBackupSection.SETTINGS
        var report = target.service.importEncoded(cutAfterFirst(old, "T"), LocalBackupRestoreMode.REPLACE)
        assertEquals(before, target.held())
        assertEquals(lists, report.sectionsMergedInstead)
        assertEquals(setOf(LocalBackupSection.SETTINGS), report.completedSections)
        // The listener is told which lists were not replaced.
        assertEquals(lists, localBackupRestoreOutcome(Result.success(report)).sectionsMergedInstead)
        // Only of the sections chosen; and a merge is what it says it is.
        report = target.service.importEncoded(
            cutAfterFirst(old, "T"), LocalBackupRestoreMode.REPLACE, noSections().copy(favorites = true),
        )
        assertEquals(setOf(LocalBackupSection.FAVORITES), report.sectionsMergedInstead)
        report = target.service.importEncoded(cutAfterFirst(old, "T"), LocalBackupRestoreMode.MERGE)
        assertEquals(emptySet(), report.sectionsMergedInstead)

        // Cut inside the listens: the playlists before them are whole, the listens may not be, the rest is missing.
        target = device()
        before = target.held()
        target.service.importEncoded(cutAfterFirst(old, "H"), LocalBackupRestoreMode.REPLACE)
        assertEquals(setOf("p=1;|:"), target.playlistIds())
        assertEquals(listOf(100L, 999L), target.starts())
        assertEquals(before.drop(2), target.held().drop(2))

        // Cut inside the hearts.
        target = device()
        report = target.service.importEncoded(cutAfterFirst(old, "F"), LocalBackupRestoreMode.REPLACE)
        assertEquals(setOf(LocalBackupSection.FAVORITES, LocalBackupSection.DUPLICATE_DECISIONS), report.sectionsMergedInstead)
        assertEquals(listOf(100L, 200L), target.starts())
        assertEquals(listOf("Виктор Цой"), target.searches.recent(Int.MAX_VALUE))
        assertEquals(setOf(TrackId("b")), target.library.hiddenTrackIds())
        assertEquals(setOf("Various Artists"), target.exclusions.load().artists)
        assertEquals(listOf(c, TrackId("b")), target.favorites.all())
        assertEquals(1, DuplicateDismissals.verdicts(target.settings.readDuplicateDismissalsPayload()).size)

        // Between the two kinds of SMART exclusions: one section.
        target = device()
        target.service.importEncoded(cutAfterFirst(old, "X"), LocalBackupRestoreMode.REPLACE)
        assertEquals(setOf("Own artist"), target.exclusions.load().artists)
        assertEquals(setOf(TrackId("a")), target.exclusions.load().trackIds)

        // A device with nothing of its own takes the whole old file as it always did.
        val fresh = desktopTwin(filled = false)
        report = fresh.service.importEncoded(old, LocalBackupRestoreMode.REPLACE)
        assertEquals(emptySet(), report.sectionsMergedInstead)
        assertEquals(desktopTwin().held(), fresh.held())
    }

    @Test
    fun aReplaceFromAWholeBackupStillEmptiesTheListsItHasNothingFor() = runTest {
        val empty = desktopTwin(filled = false).service.exportEncoded()
        val device = desktopTwin()
        val report = device.service.importEncoded(empty, LocalBackupRestoreMode.REPLACE)
        assertEquals(emptySet(), report.sectionsMergedInstead)
        assertEquals(desktopTwin(filled = false).held(), device.held())
        // Without the counts nothing shows that the file is whole.
        val kept = desktopTwin()
        kept.service.importEncoded(countless(empty), LocalBackupRestoreMode.REPLACE)
        assertEquals(desktopTwin().held(), kept.held())
    }

    private val byTitle = SortChoice(PlaylistSort.TITLE, SongSortDirection.ASCENDING)
    private val byPlays = SortChoice(PlaylistSort.PLAYS, SongSortDirection.DESCENDING)

    @Test
    fun aBackupIsTheDesktopsByteForByte() = runTest {
        val device = desktopTwin()
        device.settings.setPlaylistSortOrders(PlaylistSortOrders(favorites = byPlays, playlists = mapOf("p=1;|:" to byTitle)))
        // The heart times are the desktop's own key.
        assertEquals(
            withoutKey(desktopBackup, "heart_times"),
            LocalBackupCodec.encode(device.service.capture().copy(createdAtMs = 1_001)),
        )
        assertContains(lookOf(desktopBackup), ";playlist_orders=" + "LJPS1|plays:descending|6:p=1;|:=title:ascending;".hex() + ";")
    }

    @Test
    fun theOrderOfEachPlaylistPageSurvivesBackupRestoreWithoutANewFormatVersion() = runTest {
        val fresh = desktopTwin(filled = false)
        fresh.settings.setPlaylistSortOrders(PlaylistSortOrders(playlists = mapOf("gone" to byPlays)))
        fresh.service.importEncoded(desktopBackup, LocalBackupRestoreMode.REPLACE)
        val orders = PlaylistSortOrders(favorites = byPlays, playlists = mapOf("p=1;|:" to byTitle))
        assertEquals(orders, fresh.settings.playlistSortOrders.value)
        // From phone to phone as well, and no order at all is said too.
        val again = desktopTwin(filled = false)
        again.service.importEncoded(fresh.service.exportEncoded(), LocalBackupRestoreMode.REPLACE)
        assertEquals(orders, again.settings.playlistSortOrders.value)
        again.service.importEncoded(desktopTwin().service.exportEncoded(), LocalBackupRestoreMode.REPLACE)
        assertEquals(PlaylistSortOrders(), again.settings.playlistSortOrders.value)

        // Merged by name into a playlist with an id of its own: the order goes to that id.
        val merged = desktopTwin(filled = false)
        merged.playlists.replaceAll(listOf(Playlist("mine", "mix", listOf("a"))))
        merged.service.importEncoded(desktopBackup, LocalBackupRestoreMode.MERGE)
        assertEquals(PlaylistSortOrders(favorites = byPlays, playlists = mapOf("mine" to byTitle)), merged.settings.playlistSortOrders.value)

        // What the device chose stays in a merge, and when the playlists themselves are not restored.
        val byArtist = SortChoice(PlaylistSort.ARTIST, SongSortDirection.ASCENDING)
        val own = PlaylistSortOrders(favorites = byArtist, playlists = mapOf("p=1;|:" to byArtist, "other" to byPlays))
        for ((mode, sections) in listOf(
            LocalBackupRestoreMode.MERGE to LocalBackupSections(),
            LocalBackupRestoreMode.REPLACE to LocalBackupSections(playlists = false),
        )) {
            val device = desktopTwin()
            device.settings.setPlaylistSortOrders(own)
            device.service.importEncoded(desktopBackup, mode, sections)
            assertEquals(own, device.settings.playlistSortOrders.value, "$mode")
        }
        // Part of the settings: not restored without them.
        val settingsOff = desktopTwin(filled = false)
        settingsOff.service.importEncoded(desktopBackup, LocalBackupRestoreMode.REPLACE, LocalBackupSections(settings = false))
        assertEquals(PlaylistSortOrders(), settingsOff.settings.playlistSortOrders.value)
    }

    @Test
    fun aBackupThatSaysNothingReadableOfThePlaylistOrdersLeavesTheDevices() = runTest {
        fun ordered(value: String) = withLook(withoutKey(desktopBackup, "playlist_orders")) { "$it;playlist_orders=$value" }
        val own = PlaylistSortOrders(playlists = mapOf("p=1;|:" to byPlays))
        for (file in listOf(
            withoutKey(desktopBackup, "playlist_orders"),
            ordered("zz"),
            ordered("4c4a5"),
            ordered(""),
            ordered("ff"),
            ordered("LJPS2|recent:descending|".hex()),
            ordered("LJPS1|recent:descending|9:a=title:ascending;".hex()),
            ordered("LJPS1|recent:descending|1:a-title:ascending;".hex()),
            ordered("LJPS1|recent:descending|1:a=title:ascending".hex()),
        )) {
            val device = desktopTwin()
            device.settings.setPlaylistSortOrders(own)
            device.service.importEncoded(file, LocalBackupRestoreMode.REPLACE)
            assertEquals(own, device.settings.playlistSortOrders.value, lookOf(file).substringAfter("playlist_orders=", "absent"))
        }
        // An order of a later version drops that page alone; upper-case hex reads the same.
        val device = desktopTwin()
        device.service.importEncoded(
            ordered("LJPS1|custom:ascending|6:p=1;|:=plays:?;1:x=mood:ascending;".hex().uppercase()),
            LocalBackupRestoreMode.REPLACE,
        )
        assertEquals(own, device.settings.playlistSortOrders.value)
    }

    @Test
    fun moreOrdersThanABackupHoldsAreCutNotRefused() {
        val base = emptySnapshot()
        val many = PlaylistSortOrders(playlists = (0 until 9_000).associate { "плейлист-${10_000 + it}" to byTitle })
        val text = LocalBackupCodec.encode(base.copy(settings = base.settings.copy(playlistSortOrders = many)))
        val line = lookOf(text).substringAfter(";playlist_orders=").substringBefore(';')
        assertTrue(line.length / 2 in 128 * 1024 - 60..128 * 1024, "${line.length / 2}")
        val read = checkNotNull(LocalBackupCodec.decode(text).settings.playlistSortOrders)
        assertTrue(read.playlists.size in 2_000..8_999)
        assertTrue(many.playlists.entries.containsAll(read.playlists.entries))
    }

    private fun restoreReport(unresolvedTrackReferences: Int) = LocalBackupRestoreReport(
        completedSections = LocalBackupSection.entries.toSet(),
        resolvedTrackReferences = 10,
        unresolvedTrackReferences = unresolvedTrackReferences,
        playlistsApplied = 1,
        listeningEventsApplied = 1,
        recentSearchesApplied = 0,
        hiddenTracksApplied = 0,
        smartTrackExclusionsApplied = 0,
        smartArtistExclusionsApplied = 0,
    )

    private fun emptySnapshot() = LocalBackupSnapshot(
        createdAtMs = 1,
        settings = LocalBackupSettings(
            ThemeMode.SYSTEM,
            StartPage.TRACKS,
            TrackColorMode.DYNAMIC,
            DEFAULT_SMART_QUEUE_LENGTH,
            saveListeningHistory = true,
            rememberSearches = true,
        ),
        tracks = emptyList(),
        playlists = emptyList(),
        listeningHistory = emptyList(),
        recentSearches = emptyList(),
        hiddenTrackReferenceIds = emptySet(),
        smartExcludedTrackReferenceIds = emptySet(),
        smartExcludedArtists = emptySet(),
    )

    private fun noSections() = LocalBackupSections(
        settings = false,
        playlists = false,
        listeningHistory = false,
        recentSearches = false,
        hiddenTracks = false,
        smartExclusions = false,
        favorites = false,
        duplicateDecisions = false,
    )

    @Test
    fun aMergeRestoreChangesEachStoreInOneStepAndKeepsAnEditMadeMeanwhile() = runTest {
        // The restore outlives its page. It read the playlists, merged, and wrote the result back: a track added
        // to a playlist between the reading and the writing was written over. The same for hidden tracks.
        val a = TrackDescriptor(id = TrackId("a"), title = "A")
        val b = TrackDescriptor(id = TrackId("b"), title = "B")
        val c = TrackDescriptor(id = TrackId("c"), title = "C")
        val source = fixture(listOf(a, b, c))
        source.playlists.replaceAll(listOf(io.github.nikitasud.latentjam.library.Playlist("p", "Mix", listOf("a"))))
        source.library.hide(a.id)
        source.searches.record("from the backup")
        source.exclusions.excludeTrack(a.id)
        val encoded = source.service.exportEncoded()

        val device = fixture(listOf(a, b, c))
        device.playlists.replaceAll(listOf(io.github.nikitasud.latentjam.library.Playlist("p", "Mix", listOf("a"))))
        var blindReplaces = 0
        var armed = true
        // An edit made right after the playlists were read, and a count of writes that take no notice of it.
        val playlists = object : io.github.nikitasud.latentjam.library.Playlists by device.playlists {
            override suspend fun all(): List<io.github.nikitasud.latentjam.library.Playlist> = device.playlists.all().also {
                if (armed) {
                    armed = false
                    device.playlists.addTracks("p", listOf(b.id))
                }
            }
            override suspend fun replaceAll(playlists: List<io.github.nikitasud.latentjam.library.Playlist>) {
                blindReplaces++
                device.playlists.replaceAll(playlists)
            }
        }
        device.library.hide(c.id)
        device.searches.record("typed here")
        device.exclusions.excludeTrack(c.id)
        val service = LocalBackupService(
            device.settings, playlists, device.history, device.searches, device.library, device.exclusions, device.favorites,
        )

        service.importEncoded(encoded, LocalBackupRestoreMode.MERGE)

        // Whether or not the restore read the list first, what it wrote took the edit along.
        if (armed) device.playlists.addTracks("p", listOf(b.id))
        assertEquals(0, blindReplaces)
        assertEquals(listOf("a", "b"), device.playlists.all().single().trackIds)
        assertEquals(setOf(a.id, c.id), device.library.hiddenTrackIds())
        assertEquals(0, device.library.hiddenReplaced, "hidden tracks are added to, not read and replaced")
        assertEquals(listOf("typed here", "from the backup"), device.searches.recent(Int.MAX_VALUE))
        assertEquals(setOf(a.id, c.id), device.exclusions.load().trackIds)
    }

    private fun fixture(
        tracks: List<TrackDescriptor>,
        visibleTrackIds: Set<TrackId> = tracks.mapTo(linkedSetOf()) { it.id },
        provenGone: Set<TrackId> = emptySet(),
    ): Fixture {
        val settings = FakeSettings()
        val playlists = DefaultPlaylists(InMemoryPlaylistStore())
        val history = DefaultListeningHistory(InMemoryHistoryStore())
        val searches = DefaultRecentSearches(InMemorySearchStore())
        val library = FakeLibrary(tracks, visibleTrackIds, provenGone)
        val exclusions = SmartExclusions(InMemoryExclusionStore())
        val favorites = DefaultFavorites(InMemoryFavoritesStore())
        return Fixture(
            settings,
            playlists,
            history,
            searches,
            library,
            exclusions,
            favorites,
            LocalBackupService(settings, playlists, history, searches, library, exclusions, favorites),
        )
    }

    private data class Fixture(
        val settings: FakeSettings,
        val playlists: DefaultPlaylists,
        val history: DefaultListeningHistory,
        val searches: DefaultRecentSearches,
        val library: FakeLibrary,
        val exclusions: SmartExclusions,
        val favorites: DefaultFavorites,
        val service: LocalBackupService,
    )

    private class InMemoryFavoritesStore : FavoritesStore {
        private var ids = emptyList<String>()
        override suspend fun read(): List<String> = ids
        override suspend fun write(ids: List<String>) { this.ids = ids.toList() }
    }

    private class InMemoryPlaylistStore : PlaylistStore {
        private var lines = emptyList<String>()
        override suspend fun read(): List<String> = lines
        override suspend fun write(lines: List<String>) { this.lines = lines.toList() }
    }

    private class InMemoryHistoryStore : HistoryStore {
        private val lines = mutableListOf<String>()
        override suspend fun append(line: String) { lines += line }
        override suspend fun readAll(): List<String> = lines.toList()
        override suspend fun replaceAll(lines: List<String>) {
            this.lines.clear()
            this.lines += lines
        }
        override suspend fun clear() { lines.clear() }
    }

    private class InMemorySearchStore : RecentSearchStore {
        private var queries = emptyList<String>()
        override suspend fun read(): List<String> = queries
        override suspend fun write(queries: List<String>) { this.queries = queries.toList() }
    }

    private class InMemoryExclusionStore : SmartExclusionStore {
        private var lines = emptyList<String>()
        override suspend fun read(): List<String> = lines
        override suspend fun write(lines: List<String>) { this.lines = lines.toList() }
    }

    private class FakeLibrary(
        private val allTracks: List<TrackDescriptor>,
        private val visibleTrackIds: Set<TrackId>,
        private val provenGone: Set<TrackId> = emptySet(),
    ) : MusicLibrary {
        private val hidden = linkedSetOf<TrackId>()
        override suspend fun missingTrackIds(ids: Collection<TrackId>): Set<TrackId> = ids.filterTo(hashSetOf()) { it in provenGone }
        override suspend fun tracks(): List<TrackDescriptor> = allTracks.filter {
            it.id in visibleTrackIds && it.id !in hidden
        }
        override suspend fun allKnownTracks(): List<TrackDescriptor> = allTracks
        var followed = emptyList<SupersededTrack>()
        override suspend fun followedTracks(): List<SupersededTrack>? = followed
        var shadowed = emptyList<TrackDescriptor>()
        override suspend fun shadowedTracks(): List<TrackDescriptor> = shadowed
        override suspend fun hide(trackId: TrackId) { hidden += trackId }
        override suspend fun unhide(trackId: TrackId) { hidden -= trackId }
        override suspend fun hiddenTracks(): List<TrackDescriptor> = allTracks.filter { it.id in hidden }
        override suspend fun hiddenTrackIds(): Set<TrackId> = hidden.toSet()
        override suspend fun hasHiddenTracks(): Boolean = hidden.isNotEmpty()
        override suspend fun unhideAll() { hidden.clear() }
        var hiddenReplaced = 0
        override suspend fun replaceHidden(trackIds: Set<TrackId>) {
            hiddenReplaced++
            hidden.clear()
            hidden += trackIds
        }
        override suspend fun sources(): List<LibrarySource> = emptyList()
        override suspend fun setSourceEnabled(sourceId: String, enabled: Boolean) = Unit
    }

    private class FakeSettings : AppSettings {
        override val themeMode: MutableStateFlow<ThemeMode> = MutableStateFlow(ThemeMode.SYSTEM)
        override fun setThemeMode(mode: ThemeMode) { themeMode.value = mode }
        override val startPage: MutableStateFlow<StartPage> = MutableStateFlow(StartPage.TRACKS)
        override fun setStartPage(page: StartPage) {
            if (page in pageLayout.value.visiblePages) startPage.value = page
        }
        override val pageLayout = MutableStateFlow(PageLayout())
        override fun setPageLayout(layout: PageLayout) {
            pageLayout.value = layout.normalized()
            startPage.value = pageLayout.value.resolveStartPage(startPage.value)
        }
        override val trackColorMode: MutableStateFlow<TrackColorMode> = MutableStateFlow(TrackColorMode.DYNAMIC)
        override fun setTrackColorMode(mode: TrackColorMode) { trackColorMode.value = mode }
        override val pageHeaderStyle: MutableStateFlow<PageHeaderStyle> = MutableStateFlow(PageHeaderStyle.DOTS)
        override fun setPageHeaderStyle(style: PageHeaderStyle) { pageHeaderStyle.value = style }
        override val appearance: MutableStateFlow<Appearance> = MutableStateFlow(Appearance())
        override fun setAppearance(appearance: Appearance) { this.appearance.value = appearance }
        override val smartQueueLength: MutableStateFlow<Int> = MutableStateFlow(DEFAULT_SMART_QUEUE_LENGTH)
        override fun setSmartQueueLength(length: Int) { smartQueueLength.value = sanitizeSmartQueueLength(length) }
        override val artistVariety: MutableStateFlow<Int> = MutableStateFlow(DEFAULT_ARTIST_VARIETY)
        override fun setArtistVariety(level: Int) { artistVariety.value = sanitizeArtistVariety(level) }
        override val includeNoveltyMixes: MutableStateFlow<Boolean> = MutableStateFlow(false)
        override fun setIncludeNoveltyMixes(enabled: Boolean) { includeNoveltyMixes.value = enabled }
        override val smartEnabled: MutableStateFlow<Boolean> = MutableStateFlow(DEFAULT_SMART_ENABLED)
        override fun setSmartEnabled(enabled: Boolean) { smartEnabled.value = enabled }
        override val learnFromHabits: MutableStateFlow<Boolean> = MutableStateFlow(DEFAULT_LEARN_FROM_HABITS)
        override fun setLearnFromHabits(enabled: Boolean) { learnFromHabits.value = enabled }
        override val normalizeVolume: MutableStateFlow<Boolean> = MutableStateFlow(false)
        override fun setNormalizeVolume(enabled: Boolean) { normalizeVolume.value = enabled }
        override val crossfadeSeconds: MutableStateFlow<Int> = MutableStateFlow(0)
        override fun setCrossfadeSeconds(seconds: Int) { crossfadeSeconds.value = seconds }
        override val adaptiveCrossfade: MutableStateFlow<Boolean> = MutableStateFlow(DEFAULT_ADAPTIVE_CROSSFADE)
        override fun setAdaptiveCrossfade(enabled: Boolean) { adaptiveCrossfade.value = enabled }
        override val albumFolders: MutableStateFlow<Set<String>> = MutableStateFlow(emptySet())
        override fun setAlbumFolders(folders: Set<String>) { albumFolders.value = folders }
        override val customEqualizerPresets: MutableStateFlow<List<CustomEqualizerPreset>> = MutableStateFlow(emptyList())
        override fun setCustomEqualizerPresets(presets: List<CustomEqualizerPreset>) {
            customEqualizerPresets.value = CustomEqualizerPresets.decode(CustomEqualizerPresets.encode(presets))
        }
        override val relativePlaylistPaths: MutableStateFlow<Boolean> = MutableStateFlow(false)
        override fun setRelativePlaylistPaths(enabled: Boolean) { relativePlaylistPaths.value = enabled }
        override val songSort: MutableStateFlow<SortChoice<SongSort>> = MutableStateFlow(DEFAULT_SONG_SORT)
        override fun setSongSort(choice: SortChoice<SongSort>) { songSort.value = choice }
        override val albumSort: MutableStateFlow<SortChoice<AlbumSort>> = MutableStateFlow(DEFAULT_ALBUM_SORT)
        override fun setAlbumSort(choice: SortChoice<AlbumSort>) { albumSort.value = choice }
        override val artistAlbumSort: MutableStateFlow<SortChoice<AlbumSort>> =
            MutableStateFlow(DEFAULT_ARTIST_ALBUM_SORT)
        override val groupSortOrders = MutableStateFlow(GroupSortOrders())
        override fun setGroupSortOrders(orders: GroupSortOrders) { groupSortOrders.value = orders }
        override fun setArtistAlbumSort(choice: SortChoice<AlbumSort>) { artistAlbumSort.value = choice }
        override val playlistSortOrders = MutableStateFlow(PlaylistSortOrders())
        override fun setPlaylistSortOrders(orders: PlaylistSortOrders) { playlistSortOrders.value = orders }
        private var trackLoudnessPayload: String? = null
        private var trackGenresPayload: String? = null
        override fun readTrackLoudnessPayload(): String? = trackLoudnessPayload
        override fun writeTrackLoudnessPayload(payload: String) { trackLoudnessPayload = payload }

        override fun readTrackGenresPayload(): String? = trackGenresPayload
        override fun writeTrackGenresPayload(payload: String) {
            trackGenresPayload = payload
        }
        override fun readAudioCarryOversPayload(): String? = null
        override fun writeAudioCarryOversPayload(payload: String) = Unit
        private var duplicateMergesPayload: String? = null
        override fun readDuplicateMergesPayload(): String? = duplicateMergesPayload
        override fun writeDuplicateMergesPayload(payload: String) {
            duplicateMergesPayload = payload
        }
        private var duplicateDismissalsPayload: String? = null
        override fun readDuplicateDismissalsPayload(): String? = duplicateDismissalsPayload
        override fun writeDuplicateDismissalsPayload(payload: String) {
            duplicateDismissalsPayload = payload
        }
        override val saveListeningHistory: MutableStateFlow<Boolean> = MutableStateFlow(true)
        override suspend fun setSaveListeningHistory(enabled: Boolean): Result<Unit> =
            Result.success(Unit).also { saveListeningHistory.value = enabled }
        override val rememberSearches: MutableStateFlow<Boolean> = MutableStateFlow(true)
        override suspend fun setRememberSearches(enabled: Boolean): Result<Unit> =
            Result.success(Unit).also { rememberSearches.value = enabled }
        override val resumePlayback: MutableStateFlow<ResumePlayback?> = MutableStateFlow(null)
        override fun setResumePlayback(state: ResumePlayback?) { resumePlayback.value = state }
    }

    private fun track(
        id: String,
        title: String,
        artist: String,
        album: String,
        durationMs: Long,
    ) = TrackDescriptor(TrackId(id), title, artist, album, durationMs = durationMs)

    private fun event(id: TrackId, startedAtMs: Long) = ListenEvent(
        trackId = id,
        startedAtMs = startedAtMs,
        playedMs = 60_000,
        trackDurationMs = 120_000,
        completed = false,
        skipped = false,
        shuffleMode = "SMART",
    )

    private fun String.hex(): String = encodeToByteArray().joinToString("") {
        (it.toInt() and 0xff).toString(16).padStart(2, '0')
    }

    private fun TrackDescriptor.toReference() = LocalBackupTrackReference(
        originalId = id.value,
        title = title,
        artist = artist,
        album = album,
        durationMs = durationMs,
    )

    private fun ListenEvent.toBackup() = LocalBackupListenEvent(
        trackReferenceId = trackId.value,
        startedAtMs = startedAtMs,
        playedMs = playedMs,
        trackDurationMs = trackDurationMs,
        completed = completed,
        skipped = skipped,
        shuffleMode = shuffleMode,
        listenedMs = listenedMs,
    )

    @Test
    fun aPlaylistSongAnImportStandsInForIsDescribedAndKeepsItsId() = runTest {
        val import = track("Song.mp3", "Song", "Band", "Single", 200_400)
        val music = track("ios-media:1", "Song", "Band", "Album", 200_000)
        val phone = fixture(listOf(import))
        phone.library.shadowed = listOf(music)
        val playlist = phone.playlists.create("Mix")
        phone.playlists.addTracks(playlist.id, listOf(music.id))
        phone.favorites.replace(listOf(music.id))
        val reference = phone.service.capture().tracks.single()
        assertEquals(LocalBackupTrackReference("ios-media:1", "Song", "Band", "Album", 200_000), reference)

        val encoded = phone.service.exportEncoded()
        for (mode in LocalBackupRestoreMode.entries) {
            phone.service.importEncoded(encoded, mode)
            assertEquals(listOf("ios-media:1"), phone.playlists.all().single().trackIds, "$mode")
            assertEquals(listOf(music.id), phone.favorites.all(), "$mode")
        }

        val other = fixture(listOf(track("77", "Song", "Band", "Album", 200_000)))
        other.service.importEncoded(encoded, LocalBackupRestoreMode.REPLACE)
        assertEquals(listOf("77"), other.playlists.all().single().trackIds)
        assertEquals(listOf(TrackId("77")), other.favorites.all())
    }

    @Test
    fun anotherPhonesReferenceStillFindsTheListedCopyOfASongHeldTwice() = runTest {
        // Neither copy has exactly the saved length: with both as candidates the reference would name none.
        val source = fixture(listOf(track("5", "Song", "Band", "Album", 200_200)))
        val playlist = source.playlists.create("Mix")
        source.playlists.addTracks(playlist.id, listOf(TrackId("5")))
        val phone = fixture(listOf(track("Song.mp3", "Song", "Band", "Album", 200_400)))
        phone.library.shadowed = listOf(track("ios-media:1", "Song", "Band", "Album", 200_000))
        phone.service.importEncoded(source.service.exportEncoded(), LocalBackupRestoreMode.REPLACE)
        assertEquals(listOf("Song.mp3"), phone.playlists.all().single().trackIds)
    }

    /** What 0.9.9 on an iPhone wrote for [songs]: a playlist, hearts and a listen of each, the first one hidden and out of SMART. */
    private suspend fun backupOf099(songs: List<TrackDescriptor>): String {
        val source = fixture(songs)
        val playlist = source.playlists.create("Mix")
        source.playlists.addTracks(playlist.id, songs.map { it.id })
        source.favorites.replace(songs.map { it.id })
        songs.forEachIndexed { index, song -> source.history.record(event(song.id, 1_001L + index)) }
        source.library.hide(songs.first().id)
        source.exclusions.excludeTrack(songs.first().id)
        return countless(source.service.exportEncoded())
    }

    /** Every list of the device after a restore of [backupOf099], as ids in the backup's order. */
    private suspend fun Fixture.assertHoldsAll(songs: List<TrackDescriptor>, message: String) {
        val ids = songs.map { it.id }
        assertEquals(ids.map { it.value }, playlists.all().single().trackIds, message)
        assertEquals(ids, favorites.all(), message)
        assertEquals(ids, history.allEvents().map { it.trackId }, message)
        assertEquals(setOf(ids.first()), library.hiddenTrackIds(), message)
        assertEquals(setOf(ids.first()), exclusions.load().trackIds, message)
    }

    @Test
    fun anOggSongWhoseLengthWasGuessedByAnOlderVersionKeepsItsPlacesInARestore() = runTest {
        val opus = track("Imported/a.opus", "Song A", "Artist", "Album", 243_800)
        val ogg = track("Imported/c.OGG", "Song C", "Artist", "Album", 968_500)
        val mp3 = track("Imported/b.mp3", "song b (live", "Artist", "Album", 200_000)
        val songs = listOf(opus, ogg, mp3)
        val old = backupOf099(songs)

        // The same phone later: true lengths, and the MP3's tags corrected, which only trusted ids get over.
        val now = listOf(opus.copy(durationMs = 240_000), ogg.copy(durationMs = 240_000), mp3.copy(title = "Song B (Live)"))
        for (mode in LocalBackupRestoreMode.entries) {
            val phone = fixture(now)
            val report = phone.service.importEncoded(old, mode)
            assertEquals(0, report.unresolvedTrackReferences, "$mode")
            phone.assertHoldsAll(songs, "$mode")
        }
    }

    @Test
    fun anOggSongWithoutTagsKeepsItsPlacesOnlyWhereThePhoneShowsItIsTheSame() = runTest {
        val song = TrackDescriptor(TrackId("Imported/Track 01.ogg"), title = "Track 01", durationMs = 243_800)
        val old = backupOf099(listOf(song))
        val now = listOf(song.copy(durationMs = 240_000))

        // This phone's own log has the listen the backup has.
        val phone = fixture(now)
        phone.history.record(event(song.id, 1_001))
        phone.service.importEncoded(old, LocalBackupRestoreMode.REPLACE)
        phone.assertHoldsAll(listOf(song), "own log")

        // Another song whose length did not change shows that the ids are this phone's.
        val steady = track("Imported/b.mp3", "Song B", "Artist", "Album", 200_000)
        val withNeighbour = fixture(now + steady)
        withNeighbour.service.importEncoded(backupOf099(listOf(song, steady)), LocalBackupRestoreMode.REPLACE)
        withNeighbour.assertHoldsAll(listOf(song, steady), "neighbour")

        // Another phone has another "Track 01.ogg": a file name says nothing.
        val other = fixture(now)
        other.history.record(event(song.id, 5_005))
        other.service.importEncoded(old, LocalBackupRestoreMode.MERGE)
        assertEquals(emptyList(), other.playlists.all().single().trackIds)
        assertEquals(emptyList(), other.favorites.all())
        assertEquals(1, other.history.allEvents().size)
    }

    @Test
    fun onlyAnOlderVersionsOggLengthIsPassedOver() = runTest {
        suspend fun heartsAfter(saved: TrackDescriptor, encode: (String) -> String, vararg here: TrackDescriptor): List<String> {
            val source = fixture(listOf(saved))
            source.favorites.replace(listOf(saved.id))
            val phone = fixture(here.toList())
            phone.service.importEncoded(encode(source.service.exportEncoded()), LocalBackupRestoreMode.MERGE)
            return phone.favorites.all().map { it.value }
        }
        val opus = track("Imported/a.opus", "Song A", "Artist", "Album", 243_800)
        assertEquals(listOf("Imported/a.opus"), heartsAfter(opus, ::countless, opus.copy(durationMs = 240_000)))
        // A newer file has true lengths: another length is another recording.
        assertEquals(emptyList(), heartsAfter(opus, { it }, opus.copy(durationMs = 240_000)))
        // Another song under the id.
        assertEquals(emptyList(), heartsAfter(opus, ::countless, track("Imported/a.opus", "Song Z", "Artist", "Album", 240_000)))
        // Every other format always had its length, and Android's ids are numbers the system gives out again.
        for (id in listOf("Imported/a.mp3", "77")) {
            val saved = opus.copy(id = TrackId(id))
            assertEquals(emptyList(), heartsAfter(saved, ::countless, saved.copy(durationMs = 240_000)), id)
        }
    }

    @Test
    fun twoOggSongsOfTheSameTagsAreStillToldApartByTheirLength() = runTest {
        // Imported in the other order, the two have each other's names on another phone.
        val short = track("Imported/Interlude.ogg", "Interlude", "Artist", "Album", 40_000)
        val long = track("Imported/Interlude (2).ogg", "Interlude", "Artist", "Album", 60_000)
        val old = backupOf099(listOf(short, long))
        val both = fixture(listOf(short.copy(durationMs = 60_000), long.copy(durationMs = 40_000)))
        both.service.importEncoded(old, LocalBackupRestoreMode.REPLACE)
        assertEquals(listOf(long.id.value, short.id.value), both.playlists.all().single().trackIds)

        val one = fixture(listOf(short.copy(durationMs = 60_000)))
        val report = one.service.importEncoded(old, LocalBackupRestoreMode.REPLACE)
        assertEquals(1, report.unresolvedTrackReferences)
        assertEquals(listOf(1_002L), one.history.allEvents().map { it.startedAtMs })
    }

    @Test
    fun aListenFromAnotherServiceImportedAtBothLengthsIsOneListenAfterAMerge() = runTest {
        fun imported(track: TrackDescriptor) = ListenEvent(
            track.id, startedAtMs = 7_000, playedMs = track.durationMs!!, trackDurationMs = track.durationMs,
            completed = true, skipped = false,
        )
        val guessed = track("Imported/a.opus", "Song A", "Artist", "Album", 243_800)
        val source = fixture(listOf(guessed))
        source.history.record(imported(guessed))
        val song = guessed.copy(durationMs = 240_000)
        val phone = fixture(listOf(song))
        phone.history.record(imported(song))
        phone.service.importEncoded(countless(source.service.exportEncoded()), LocalBackupRestoreMode.MERGE)
        assertEquals(listOf(imported(song)), phone.history.allEvents())
    }
}
