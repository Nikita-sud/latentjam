/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.app.generated.resources.Res
import io.github.nikitasud.latentjam.app.generated.resources.settings_library_manage_failed
import io.github.nikitasud.latentjam.app.generated.resources.snack_library_refreshed
import io.github.nikitasud.latentjam.library.LibraryScan
import io.github.nikitasud.latentjam.library.LibrarySource
import io.github.nikitasud.latentjam.library.MusicLibrary
import io.github.nikitasud.latentjam.library.tags.EmbeddedTagFacts
import io.github.nikitasud.latentjam.playback.NowPlaying
import io.github.nikitasud.latentjam.playback.PlaybackController
import io.github.nikitasud.latentjam.playback.RepeatMode
import io.github.nikitasud.latentjam.playback.ShuffleMode
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.cancel
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.jetbrains.compose.resources.StringResource
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertSame
import kotlin.test.assertTrue

/** The library pipeline App ran inside its content lambda, pinned as it was moved out of it. */
@OptIn(ExperimentalCoroutinesApi::class)
internal class LibraryLoaderTest {
    private fun track(id: String, audioUri: String? = "content://audio/$id", artworkUri: String? = null) = TrackDescriptor(
        id = TrackId(id),
        title = id,
        genre = "Rock",
        audioUri = audioUri,
        artworkUri = artworkUri,
        sourceRevision = "revision-1",
    )

    private val a = track("a")
    private val b = track("b")

    private class Fixture(
        var scans: MutableList<suspend () -> LibraryScan>,
        relocates: Boolean = false,
        settings: AppSettings = GenreEnrichmentTest.MemorySettings(),
        facts: suspend (TrackDescriptor) -> EmbeddedTagFacts? = { null },
    ) {
        val library = FakeLibrary(relocates) { scans.removeAt(0)() }
        val playback = FakePlayback()
        var repairing = emptySet<String>()
        var permission = AppPermissionStatus.GRANTED

        /** What a refresh finds the permission to be; null leaves it as it is. */
        var permissionAfterRefresh: AppPermissionStatus? = null
        var permissionRefreshes = 0
        val failures = ArrayList<Throwable>()
        val loader = LibraryLoader(
            library = library,
            playback = playback,
            enrichment = GenreEnrichment(settings, readFacts = facts),
            repairingKeys = { repairing },
            keyOf = { it.audioUri },
            refreshPermissions = {
                permissionRefreshes++
                permissionAfterRefresh?.let { permission = it }
            },
            permissionStatus = { permission },
            onScanFailed = { failures += it },
        )
    }

    /**
     * Settings that call [onRead] each time the remembered tag facts are read: once when a pass over the files saves
     * what it learned, once for every apply.
     */
    private class WatchedSettings(
        private val inner: GenreEnrichmentTest.MemorySettings = GenreEnrichmentTest.MemorySettings(),
    ) : AppSettings by inner {
        var onRead: () -> Unit = {}
        var reads = 0
        override fun <T> readTrackGenreLines(read: (Sequence<String>) -> T): T? {
            reads++
            onRead()
            return inner.readTrackGenreLines(read)
        }
        override fun writeTrackGenreLines(write: ((String) -> Unit) -> Unit) {
            // The default rewrites through its own read; routed here so that read is seen too.
            val payload = StringBuilder()
            var first = true
            write { line ->
                if (!first) payload.append('\n')
                first = false
                payload.append(line)
            }
            inner.writeTrackGenresPayload(payload.toString())
        }
    }

    private fun fixture(vararg scans: LibraryScan, relocates: Boolean = false) =
        Fixture(scans.mapTo(ArrayList()) { scan -> suspend { scan } }, relocates)

    @Test
    fun nothingIsShownBeforeTheFirstScan() {
        val loader = fixture().loader
        assertNull(loader.tracks)
        assertNull(loader.indexingRequest)
        assertEquals(0L, loader.enrichedRevision)
    }

    @Test
    fun aScanPublishesTheLibraryAndWhatMayBeConcludedFromIt() = runTest {
        val fixture = fixture(LibraryScan(listOf(a, b), complete = true, notShown = setOf(TrackId("hidden"))))
        val loader = fixture.loader

        assertEquals(listOf(a, b), loader.scan())
        assertEquals(listOf(a, b), loader.tracks)
        assertEquals(listOf(a, b), loader.scanState.scannedTracks)
        assertEquals(AutomaticIndexingRequest(listOf(a, b), true, setOf(TrackId("hidden"))), loader.indexingRequest)
        assertEquals(1, fixture.permissionRefreshes)
        assertTrue(fixture.failures.isEmpty())
        assertTrue(fixture.playback.refreshed.isEmpty())
    }

    @Test
    fun thePermissionIsAskedAboutAgainBeforeAnythingIsConcludedFromAScan() = runTest {
        // iOS may resolve its Music-library prompt inside the scan itself: what the scan may conclude is judged by
        // the permission as it is after the scan, not as it was before.
        val granted = fixture(LibraryScan(listOf(a), complete = true))
        granted.permission = AppPermissionStatus.NOT_DETERMINED
        granted.permissionAfterRefresh = AppPermissionStatus.GRANTED
        granted.loader.scan()
        assertTrue(granted.loader.indexingRequest!!.librarySnapshotAuthoritative)

        val revoked = fixture(LibraryScan(listOf(a), complete = true))
        revoked.permissionAfterRefresh = AppPermissionStatus.DENIED
        revoked.loader.scan()
        assertFalse(revoked.loader.indexingRequest!!.librarySnapshotAuthoritative)
    }

    @Test
    fun aScanThatMayHaveMissedSongsIsNotAuthoritative() = runTest {
        // An incomplete source query, or a permission that is not granted: an empty list is then no deletion.
        val incomplete = fixture(LibraryScan(listOf(a), complete = false))
        incomplete.loader.scan()
        assertFalse(incomplete.loader.indexingRequest!!.librarySnapshotAuthoritative)

        val denied = fixture(LibraryScan(listOf(a), complete = true))
        denied.permission = AppPermissionStatus.DENIED
        denied.loader.scan()
        assertFalse(denied.loader.indexingRequest!!.librarySnapshotAuthoritative)
        assertEquals(listOf(a), denied.loader.tracks)
    }

    @Test
    fun aLibraryReadWithACardOutIsEnoughForAPlaylistFileButNotToDropAnythingBy() = runTest {
        // With a card out no scan is complete, for as long as it is out: an M3U opened from another app waited for one.
        val fixture = fixture(LibraryScan(listOf(a, b), complete = false))
        val loader = fixture.loader
        loader.scan()
        assertTrue(loader.indexingRequest!!.readWithAccess)
        assertFalse(loader.indexingRequest!!.librarySnapshotAuthoritative)

        // The same library, shown again without a track the listener hid.
        loader.publishWithout(setOf(b.id))
        assertTrue(loader.indexingRequest!!.readWithAccess)
        assertFalse(loader.indexingRequest!!.librarySnapshotAuthoritative)
    }

    @Test
    fun tagsLearnedFromTheFilesKeepWhatTheScanSaidOfItsAccess() = runTest {
        val scan = LibraryScan(listOf(a), complete = false)
        val fixture = Fixture(arrayListOf(suspend { scan })) { EmbeddedTagFacts(genres = listOf("Rock", "Pop")) }
        val loader = fixture.loader
        loader.scan()
        loader.enrich(loader.indexingRequest!!)
        assertEquals(1L, loader.enrichedRevision)
        assertTrue(loader.indexingRequest!!.readWithAccess)
        assertFalse(loader.indexingRequest!!.librarySnapshotAuthoritative)
    }

    @Test
    fun aLibraryReadWithoutAccessOrNotAnsweredIsNotReadWithAccess() = runTest {
        // Asked before the grant and finished after it: the rows are the app's own files alone.
        val before = fixture(LibraryScan(listOf(a), complete = false, audioAccess = false))
        before.loader.scan()
        assertFalse(before.loader.indexingRequest!!.readWithAccess)

        val denied = fixture(LibraryScan(listOf(a), complete = false))
        denied.permission = AppPermissionStatus.DENIED
        denied.loader.scan()
        assertFalse(denied.loader.indexingRequest!!.readWithAccess)

        val unanswered = fixture(LibraryScan(emptyList(), complete = false, answered = false))
        unanswered.loader.scan()
        assertFalse(unanswered.loader.indexingRequest!!.readWithAccess)
    }

    @Test
    fun theSongsOfACardThatIsOutStayNamedWhenATrackIsHidden() = runTest {
        val card = setOf(TrackId("card"))
        val loader = fixture(LibraryScan(listOf(a, b), complete = true, notShown = card, outOfReach = card)).loader
        loader.scan()
        assertEquals(card, loader.indexingRequest!!.outOfReach)
        loader.publishWithout(setOf(a.id))
        assertEquals(card, loader.indexingRequest!!.outOfReach)
    }

    @Test
    fun hidingATrackTakesItOutOfTheLibraryAndOutOfTheSongsAPlaylistMayStillName() = runTest {
        val shadowed = track("ios-media:1")
        val scan = LibraryScan(listOf(a, b), complete = true, notShown = setOf(shadowed.id), shadowed = listOf(shadowed))
        val loader = fixture(scan).loader
        loader.scan()
        assertEquals(listOf(shadowed), loader.indexingRequest!!.shadowed)

        loader.publishWithout(setOf(a.id))
        assertEquals(listOf(b), loader.tracks)
        assertEquals(AutomaticIndexingRequest(listOf(b), true, setOf(a.id, shadowed.id), listOf(shadowed)), loader.indexingRequest)

        loader.publishWithout(setOf(shadowed.id))
        assertEquals(AutomaticIndexingRequest(listOf(b), true, setOf(a.id, shadowed.id)), loader.indexingRequest)
    }

    @Test
    fun aFileUnderRepairIsScannedButNotOffered() = runTest {
        val fixture = fixture(LibraryScan(listOf(a, b), complete = true))
        fixture.repairing = setOf(b.audioUri!!)
        val loader = fixture.loader

        assertEquals(listOf(a), loader.scan())
        assertEquals(listOf(a), loader.tracks)
        // Settings names the file from the scan, and the repair watch compares the keys it was filtered with.
        assertEquals(listOf(a, b), loader.scanState.scannedTracks)
        assertEquals(setOf(b.audioUri!!), loader.scanState.shownRepairingKeys)
        // A saved queue waits for it as for a song on a card that is out, and is not stored without it.
        assertEquals(setOf(b.id), loader.indexingRequest?.outOfReach)
        // Nor does its row leave the queue that is in the player, as a deleted song's does.
        assertEquals(setOf(a.id, b.id), queueRetentionIds(loader.indexingRequest!!, hiddenTracks = emptyList()))
        fixture.repairing = emptySet()
        fixture.scans += { LibraryScan(listOf(a, b), complete = true) }
        loader.scan()
        assertEquals(emptySet(), loader.indexingRequest?.outOfReach)
    }

    @Test
    fun theFilesUnderRepairAreTheOnesKnownWhenTheScanPublishes() = runTest {
        // The journal of interrupted saves is read in the background and can land while a scan runs.
        val gate = CompletableDeferred<Unit>()
        val fixture = Fixture(arrayListOf(suspend { gate.await(); LibraryScan(listOf(a, b), complete = true) }))
        val scan = async { fixture.loader.scan() }
        runCurrent()
        fixture.repairing = setOf(a.audioUri!!)
        gate.complete(Unit)

        assertEquals(listOf(b), scan.await())
        assertEquals(setOf(a.audioUri!!), fixture.loader.scanState.shownRepairingKeys)
    }

    @Test
    fun aFileUnderRepairStaysInTheScanWhenTheLibraryIsReadRicher() = runTest {
        // The published list is the scan's without the file under repair, so it is not the scan's list: reading
        // the tags republishes the offered songs and leaves the scan, which Settings names that file from, alone.
        val fixture = Fixture(arrayListOf(suspend { LibraryScan(listOf(a, b), complete = true) })) {
            EmbeddedTagFacts(genres = listOf("Rock", "Pop"))
        }
        fixture.repairing = setOf(b.audioUri!!)
        val loader = fixture.loader
        loader.scan()

        loader.enrich(loader.indexingRequest!!)
        assertEquals(listOf(a.copy(genre = "Rock; Pop")), loader.tracks)
        assertEquals(listOf(a, b), loader.scanState.scannedTracks)
        assertEquals(1L, loader.enrichedRevision)
    }

    @Test
    fun aScanThatFailsKeepsTheLibraryOnScreenAndSaysSo() = runTest {
        val fixture = Fixture(
            arrayListOf(
                suspend { LibraryScan(listOf(a), complete = true) },
                suspend { error("provider died") },
            ),
        )
        val loader = fixture.loader
        loader.scan()
        val shown = loader.indexingRequest

        assertEquals(listOf(a), loader.scan())
        assertEquals(listOf(a), loader.tracks)
        assertSame(shown, loader.indexingRequest)
        assertEquals(listOf("provider died"), fixture.failures.map { it.message })
        // A scan that failed asked nothing of the platform after it.
        assertEquals(1, fixture.permissionRefreshes)
        // Before anything was shown there is nothing to keep.
        val first = Fixture(arrayListOf(suspend { error("provider died") }))
        assertEquals(emptyList(), first.loader.scan())
        assertNull(first.loader.tracks)
    }

    @Test
    fun aRefreshSaysTheLibraryIsRefreshedOnlyWhenItIs() = runTest {
        // "Library refreshed" came after every pass, also right after "Could not update the library".
        suspend fun toldAfter(vararg second: suspend () -> LibraryScan): List<StringResource> {
            val fixture = Fixture(arrayListOf(suspend { LibraryScan(listOf(a), complete = true) }, *second))
            fixture.loader.scan()
            val told = ArrayList<StringResource>()
            // Waited for: a pass leaves the test's dispatcher to read the remembered tags.
            coroutineScope {
                repeat(second.size) {
                    fixture.loader.scanState.requestRefresh(
                        scope = this,
                        library = fixture.library,
                        tell = { told += it },
                        indexNewFiles = false,
                        scan = fixture.loader::read,
                    )
                }
            }
            return told
        }
        val good = suspend { LibraryScan(listOf(a, b), complete = true) }
        val failing: suspend () -> LibraryScan = { error("provider died") }
        val unanswered = suspend { LibraryScan(emptyList(), complete = false, answered = false) }

        assertEquals(listOf(Res.string.snack_library_refreshed), toldAfter(good))
        // The scan tells of its failure itself (onScanFailed).
        assertEquals(emptyList(), toldAfter(failing))
        assertEquals(listOf(Res.string.settings_library_manage_failed), toldAfter(unanswered))
        // A second pass follows the first in one refresh: the last one is what the listener has.
        assertEquals(listOf(Res.string.snack_library_refreshed), toldAfter(failing, good))
        assertEquals(emptyList(), toldAfter(good, failing))
    }

    @Test
    fun aReadingANewerOneOvertookIsNoFailure() = runTest {
        val gate = CompletableDeferred<Unit>()
        val fixture = Fixture(
            arrayListOf(
                suspend {
                    gate.await()
                    LibraryScan(listOf(a), complete = true)
                },
                suspend { LibraryScan(listOf(a, b), complete = true) },
            ),
        )
        val older = async { fixture.loader.read() }
        runCurrent()
        assertEquals(LibraryRead.SHOWN, fixture.loader.read())
        gate.complete(Unit)
        assertEquals(LibraryRead.SHOWN, older.await())
        assertEquals(listOf(a, b), fixture.loader.tracks)
    }

    @Test
    fun songsAreOnTheirWayOnlyWhileTheLibraryIsNotReadOrNotYetPrepared() = runTest {
        val gate = CompletableDeferred<Unit>()
        val slow = Fixture(arrayListOf(suspend { gate.await(); LibraryScan(listOf(a), complete = true) })).loader
        // Before the first scan has begun, and while it runs.
        assertTrue(slow.songsOnTheirWay(null))
        val reading = async { slow.read() }
        runCurrent()
        assertTrue(slow.songsOnTheirWay(null))
        gate.complete(Unit)
        reading.await()
        // Read; the pages' own list is made a little later, from null or from the empty list of an earlier scan.
        assertTrue(slow.songsOnTheirWay(null))
        assertTrue(slow.songsOnTheirWay(emptyList()))
        assertFalse(slow.songsOnTheirWay(listOf(a)))

        val empty = fixture(LibraryScan(emptyList(), complete = true)).loader
        empty.read()
        assertFalse(empty.songsOnTheirWay(null))
        assertFalse(empty.songsOnTheirWay(emptyList()))
    }

    @Test
    fun aFirstScanThatFailedLeavesNoSongsOnTheirWayUntilTheNextOne() = runTest {
        val gate = CompletableDeferred<Unit>()
        val failing: suspend () -> LibraryScan = { error("provider died") }
        val loader = Fixture(
            arrayListOf(
                failing,
                suspend { gate.await(); LibraryScan(listOf(a), complete = true) },
                failing,
            ),
        ).loader
        assertEquals(LibraryRead.FAILED, loader.read())
        assertFalse(loader.songsOnTheirWay(null))
        assertEquals(LibraryReading.FAILED, loader.reading)

        // Another one runs, and one that fails beside it does not end the wait.
        val second = async { loader.read() }
        runCurrent()
        assertTrue(loader.songsOnTheirWay(null))
        assertEquals(LibraryRead.FAILED, loader.read())
        assertTrue(loader.songsOnTheirWay(null))
        gate.complete(Unit)
        assertEquals(LibraryReading.UNDER_WAY, loader.reading)
        assertEquals(LibraryRead.SHOWN, second.await())
        assertFalse(loader.songsOnTheirWay(listOf(a)))
        assertEquals(LibraryReading.DONE, loader.reading)
    }

    @Test
    fun aCancelledScanIsNotAFailedOne() = runTest {
        val fixture = Fixture(arrayListOf(suspend { throw CancellationException("left the screen") }))
        assertFailsWith<CancellationException> { fixture.loader.scan() }
        assertTrue(fixture.failures.isEmpty())
    }

    @Test
    fun aSourceThatGaveNoAnswerKeepsTheLibraryOnScreen() = runTest {
        val fixture = fixture(
            LibraryScan(listOf(a), complete = true),
            LibraryScan(emptyList(), complete = false, answered = false),
            LibraryScan(emptyList(), complete = false),
        )
        val loader = fixture.loader
        loader.scan()
        val shown = loader.indexingRequest

        assertEquals(listOf(a), loader.scan())
        assertSame(shown, loader.indexingRequest)
        // The permission is still asked about: no answer is often a permission just taken away.
        assertEquals(2, fixture.permissionRefreshes)
        // A scan that WAS answered is published, empty or not.
        assertEquals(emptyList(), loader.scan())
        assertEquals(emptyList(), loader.tracks)
    }

    @Test
    fun aScanOvertakenByANewerOneDoesNotPutItsOlderLibraryBack() = runTest {
        val gate = CompletableDeferred<Unit>()
        val fixture = Fixture(
            arrayListOf(
                suspend { gate.await(); LibraryScan(listOf(a), complete = true) },
                suspend { LibraryScan(listOf(a, b), complete = true) },
            ),
        )
        val loader = fixture.loader
        val older = async { loader.scan() }
        runCurrent()
        assertEquals(listOf(a, b), loader.scan())
        gate.complete(Unit)

        // The older scan answers with what is shown, and publishes nothing.
        assertEquals(listOf(a, b), older.await())
        assertEquals(listOf(a, b), loader.tracks)
    }

    @Test
    fun aLibraryChangedUnderAScanIsReadAgain() = runTest {
        // A track was hidden while the scan ran: its result is from before the change.
        val gate = CompletableDeferred<Unit>()
        val fixture = Fixture(
            arrayListOf(
                suspend { gate.await(); LibraryScan(listOf(a, b), complete = true) },
                suspend { LibraryScan(listOf(a), complete = true) },
            ),
        )
        val loader = fixture.loader
        val scan = async { loader.scan() }
        runCurrent()
        loader.scanState.order.changedLocally()
        gate.complete(Unit)

        assertEquals(listOf(a), scan.await())
        assertEquals(listOf(a), loader.tracks)
        assertTrue(fixture.scans.isEmpty())
    }

    @Test
    fun aQueuedTrackThatMovedIsRefreshedInThePlayer() = runTest {
        // A recovered app id may point at another row: only queued tracks whose locator changed are replaced.
        val moved = a.copy(audioUri = "content://audio/a-moved")
        val fixture = fixture(LibraryScan(listOf(moved, b), complete = true), relocates = true)
        fixture.playback.show(NowPlaying(queue = listOf(a, b), queueIndex = 0, sourceQueue = listOf(a, b)))
        fixture.loader.scan()
        assertEquals(listOf(listOf(moved)), fixture.playback.refreshed)

        // A track that waits only in the queue's source (SMART plays from another order) counts as queued, and a
        // row whose new locator is blank has nothing to be replaced with.
        val gone = b.copy(audioUri = "")
        val source = fixture(LibraryScan(listOf(moved, gone), complete = true), relocates = true)
        source.playback.show(NowPlaying(queue = listOf(b), queueIndex = 0, sourceQueue = listOf(a, b)))
        source.loader.scan()
        assertEquals(listOf(listOf(moved)), source.playback.refreshed)

        // A library whose ids are its locators has nothing to relocate.
        val plain = fixture(LibraryScan(listOf(moved, b), complete = true), relocates = false)
        plain.playback.show(NowPlaying(queue = listOf(a, b), queueIndex = 0))
        plain.loader.scan()
        assertTrue(plain.playback.refreshed.isEmpty())
    }

    @Test
    fun whatTheFilesSayIsPublishedOnceTheyWereRead() = runTest {
        val fixture = Fixture(arrayListOf(suspend { LibraryScan(listOf(a, b), complete = true, notShown = setOf(TrackId("hidden"))) })) {
            EmbeddedTagFacts(genres = listOf("Rock", "Pop"))
        }
        val loader = fixture.loader
        loader.scan()
        val request = loader.indexingRequest!!

        loader.enrich(request)
        val richer = listOf(a.copy(genre = "Rock; Pop"), b.copy(genre = "Rock; Pop"))
        assertEquals(richer, loader.tracks)
        assertEquals(AutomaticIndexingRequest(richer, true, setOf(TrackId("hidden"))), loader.indexingRequest)
        // The scan's list was the published one: both are replaced, the older library is not kept alive beside it.
        assertSame(loader.tracks, loader.scanState.scannedTracks)
        assertEquals(1L, loader.enrichedRevision)

        // Nothing new to learn: nothing is published again.
        val published = loader.indexingRequest!!
        loader.enrich(published)
        assertSame(published, loader.indexingRequest)
        assertEquals(1L, loader.enrichedRevision)
    }

    @Test
    fun aPassCutShortByAHiddenSongStillShowsWhatItLearned() = runTest {
        // The song is hidden while the pass saves what it read last: the list without it holds no tag facts yet, and
        // the pass over that list finds every file read already.
        val settings = WatchedSettings()
        val fixture = Fixture(arrayListOf(suspend { LibraryScan(listOf(a, b), complete = true) }), settings = settings) {
            EmbeddedTagFacts(genres = listOf("Rock", "Pop"))
        }
        val loader = fixture.loader
        loader.scan()
        settings.reads = 0
        val cut = launch {
            settings.onRead = {
                // The look at what is remembered, then the save.
                if (settings.reads == 2) {
                    loader.publish(listOf(a), authoritative = true, notShown = setOf(b.id))
                    coroutineContext.cancel()
                }
            }
            loader.enrich(loader.indexingRequest!!)
        }
        cut.join()
        settings.onRead = {}
        assertEquals(listOf(a), loader.tracks)

        loader.enrich(loader.indexingRequest!!)
        val richer = listOf(a.copy(genre = "Rock; Pop"))
        assertEquals(richer, loader.tracks)
        assertEquals(AutomaticIndexingRequest(richer, true, setOf(b.id)), loader.indexingRequest)

        // Once: the pass over the richer list has nothing left to show.
        val published = loader.indexingRequest!!
        loader.enrich(published)
        assertSame(published, loader.indexingRequest)
    }

    @Test
    fun aPassCutShortWithNothingToShowPublishesNothing() = runTest {
        val settings = WatchedSettings()
        val fixture = Fixture(arrayListOf(suspend { LibraryScan(listOf(a, b), complete = true) }), settings = settings)
        val loader = fixture.loader
        loader.scan()
        val request = loader.indexingRequest!!
        settings.reads = 0
        val cut = launch {
            settings.onRead = { coroutineContext.cancel() }
            loader.enrich(request)
        }
        cut.join()
        settings.onRead = {}
        assertEquals(1, settings.reads)

        loader.enrich(request)
        assertSame(request, loader.indexingRequest)
        assertEquals(0L, loader.enrichedRevision)
    }

    @Test
    fun aLibraryPublishedWhileTheFilesWereReadIsNotReplacedAndNotEvenBuilt() = runTest {
        // A scan or a hide published a newer library during the pass over the files: the older one is not applied
        // again, let alone published.
        val settings = WatchedSettings()
        lateinit var loader: LibraryLoader
        var newer: AutomaticIndexingRequest? = null
        val fixture = Fixture(arrayListOf(suspend { LibraryScan(listOf(a, b), complete = true) }), settings = settings) { track ->
            if (track.id == b.id) {
                loader.publish(listOf(a), authoritative = true, notShown = emptySet())
                newer = loader.indexingRequest
            }
            EmbeddedTagFacts(genres = listOf("Rock", "Pop"))
        }
        loader = fixture.loader
        loader.scan()
        val older = loader.indexingRequest!!
        settings.reads = 0

        loader.enrich(older)
        assertSame(newer, loader.indexingRequest)
        assertEquals(listOf(a), loader.tracks)
        assertEquals(0L, loader.enrichedRevision)
        assertTrue(fixture.playback.refreshed.isEmpty())
        // The pass looked at what was remembered and saved what it learned; the richer list was never built.
        assertEquals(2, settings.reads)
    }

    @Test
    fun aLibraryPublishedWhileTheRicherOneWasBuiltIsNotReplaced() = runTest {
        // Building the richer list reads the remembered facts off the main thread: the gap the second check guards.
        val settings = WatchedSettings()
        val fixture = Fixture(arrayListOf(suspend { LibraryScan(listOf(a, b), complete = true) }), settings = settings) {
            EmbeddedTagFacts(genres = listOf("Rock", "Pop"))
        }
        val loader = fixture.loader
        loader.scan()
        val older = loader.indexingRequest!!
        var newer: AutomaticIndexingRequest? = null
        settings.reads = 0
        settings.onRead = {
            // The third read of a pass is the build of the richer list (after the look and the save).
            if (settings.reads == 3) {
                loader.publish(listOf(a), authoritative = true, notShown = emptySet())
                newer = loader.indexingRequest
            }
        }

        loader.enrich(older)
        assertEquals(3, settings.reads)
        assertSame(newer, loader.indexingRequest)
        assertEquals(listOf(a), loader.tracks)
        assertEquals(listOf(a, b), loader.scanState.scannedTracks)
        assertEquals(0L, loader.enrichedRevision)
        assertTrue(fixture.playback.refreshed.isEmpty())
    }

    @Test
    fun onlyTheRowsAboutToPlayTakeANewCoverAtOnce() = runTest {
        // A song that turned out to name no album loses a borrowed cover: the playing and soon-playing rows follow
        // at once, a later row as it starts to play. Each refresh is a player command.
        val songs = (0 until 40).map { track("song-$it", artworkUri = "cover-$it+album") }
        val fixture = Fixture(arrayListOf(suspend { LibraryScan(songs, complete = true) }))
        val loader = LibraryLoader(
            library = fixture.library,
            playback = fixture.playback,
            enrichment = GenreEnrichment(
                GenreEnrichmentTest.MemorySettings(),
                ownCover = { uri, _ -> uri.removeSuffix("+album") },
                folderAlbums = false,
            ) { EmbeddedTagFacts() },
            repairingKeys = { emptySet() },
            keyOf = { it.audioUri },
            refreshPermissions = {},
            permissionStatus = { AppPermissionStatus.GRANTED },
            onScanFailed = {},
        )
        loader.scan()
        fixture.playback.show(NowPlaying(queue = songs, queueIndex = 3))

        loader.enrich(loader.indexingRequest!!)
        val refreshed = fixture.playback.refreshed.single()
        assertEquals((3 until 3 + LibraryLoader.SOON_QUEUED_ROWS).map { "song-$it" }, refreshed.map { it.id.value })
        assertTrue(refreshed.all { it.artworkUri?.endsWith("+album") == false })
    }

    private class FakeLibrary(
        override val preservesRelocatedTrackIds: Boolean,
        private val next: suspend () -> LibraryScan,
    ) : MusicLibrary {
        override suspend fun scan(): LibraryScan = next()
        override suspend fun tracks(): List<TrackDescriptor> = scan().tracks
        override suspend fun hide(trackId: TrackId) = Unit
        override suspend fun unhide(trackId: TrackId) = Unit
        override suspend fun hiddenTracks(): List<TrackDescriptor> = emptyList()
        override suspend fun hasHiddenTracks(): Boolean = false
        override suspend fun unhideAll() = Unit
        override suspend fun sources(): List<LibrarySource> = emptyList()
        override suspend fun setSourceEnabled(sourceId: String, enabled: Boolean) = Unit
    }

    private class FakePlayback : PlaybackController {
        private val mutableState = MutableStateFlow(NowPlaying())
        override val state: StateFlow<NowPlaying> = mutableState
        val refreshed = ArrayList<List<TrackDescriptor>>()

        fun show(now: NowPlaying) { mutableState.value = now }

        override suspend fun refreshTracks(tracks: List<TrackDescriptor>) { refreshed += tracks }
        override suspend fun play(tracks: List<TrackDescriptor>, startIndex: Int, smartPlanPositions: Map<TrackId, Int>) = Unit
        override suspend fun appendSmartPlan(tracks: List<TrackDescriptor>, smartPlanPositions: Map<TrackId, Int>) = Unit
        override suspend fun setSmartLibrary(tracks: List<TrackDescriptor>) = Unit
        override suspend fun setSmartQueueLength(length: Int) = Unit
        override suspend fun invalidateSmartFuture() = Unit
        override suspend fun togglePlayPause() = Unit
        override suspend fun pause() = Unit
        override suspend fun next() = Unit
        override suspend fun previous() = Unit
        override suspend fun seekTo(positionMs: Long) = Unit
        override suspend fun playAt(queueIndex: Int) = Unit
        override suspend fun cycleShuffleMode() = ShuffleMode.OFF
        override suspend fun setShuffleMode(mode: ShuffleMode) = Unit
        override suspend fun restoreQueue(
            tracks: List<TrackDescriptor>,
            startIndex: Int,
            positionMs: Long,
            sourceTracks: List<TrackDescriptor>?,
            smartContinuationIds: Set<TrackId>,
            smartPlanPositions: Map<TrackId, Int>,
        ) = Unit
        override suspend fun cycleRepeatMode() = RepeatMode.OFF
        override suspend fun retainQueue(trackIds: Set<TrackId>) = Unit
        override suspend fun playNext(track: TrackDescriptor) = Unit
        override suspend fun addToQueue(track: TrackDescriptor) = Unit
        override suspend fun moveQueueItem(from: Int, to: Int) = Unit
        override suspend fun removeQueueItem(index: Int) = Unit
    }
}
