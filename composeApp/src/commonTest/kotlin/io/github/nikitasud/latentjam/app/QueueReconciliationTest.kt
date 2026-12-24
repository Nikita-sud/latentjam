/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.library.LibrarySource
import io.github.nikitasud.latentjam.library.MusicLibrary
import io.github.nikitasud.latentjam.playback.NowPlaying
import io.github.nikitasud.latentjam.playback.PlaybackController
import io.github.nikitasud.latentjam.playback.RepeatMode
import io.github.nikitasud.latentjam.playback.ShuffleMode
import io.github.nikitasud.latentjam.playback.TEMPORARY_TRACK_ID_PREFIX
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.test.runTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull

class QueueReconciliationTest {

    @Test
    fun partialNonemptyScanPreservesMusicRowsWhosePermissionIsUnavailable() {
        val partial = AutomaticIndexingRequest(
            tracks = listOf(track("imported-file")),
            librarySnapshotAuthoritative = false,
        )

        assertNull(queueRetentionIds(partial, hiddenTracks = listOf(track("hidden-file"))))
    }

    @Test
    fun sameEmptyRowsOnlyClearTheQueueAfterTheScanBecomesAuthoritative() {
        val partial = AutomaticIndexingRequest(emptyList(), librarySnapshotAuthoritative = false)
        val complete = partial.copy(librarySnapshotAuthoritative = true)

        assertNull(queueRetentionIds(partial, hiddenTracks = emptyList()))
        assertEquals(emptySet(), queueRetentionIds(complete, hiddenTracks = emptyList()))
    }

    @Test
    fun aFileOpenedFromAnotherAppStaysInTheQueueThroughAnAuthoritativeScan() {
        val visible = track("visible")
        val opened = track("${TEMPORARY_TRACK_ID_PREFIX}0123abcd")
        val deleted = track("deleted")
        val complete = AutomaticIndexingRequest(listOf(visible), librarySnapshotAuthoritative = true)

        val retained = queueRetentionIds(
            complete, hiddenTracks = emptyList(), queued = listOf(opened.id, deleted.id),
        ).orEmpty()

        assertEquals(listOf(visible, opened), listOf(visible, opened, deleted).filter { it.id in retained })
    }

    @Test
    fun aSourceSwitchedOffKeepsItsTracksInThePlayingQueue() {
        // Its songs are in no list: not the visible library, and not the hidden one either.
        val visible = track("visible")
        val playing = track("in-the-folder-switched-off")
        val deleted = track("deleted")
        val complete = AutomaticIndexingRequest(
            listOf(visible), librarySnapshotAuthoritative = true, notShown = setOf(playing.id),
        )

        val retained = queueRetentionIds(complete, hiddenTracks = emptyList()).orEmpty()

        assertEquals(listOf(visible, playing), listOf(visible, playing, deleted).filter { it.id in retained })
    }

    @Test
    fun authoritativeScanRetainsVisibleAndHiddenTracksButExcludesDeletedRows() {
        val visible = track("visible")
        val hidden = track("hidden")
        val deleted = track("deleted")
        val complete = AutomaticIndexingRequest(listOf(visible), librarySnapshotAuthoritative = true)
        val retained = queueRetentionIds(complete, hiddenTracks = listOf(hidden, visible)).orEmpty()
        val existingQueue = listOf(visible, hidden, deleted, hidden)

        assertEquals(setOf(visible.id, hidden.id), retained)
        assertEquals(listOf(visible, hidden, hidden), existingQueue.filter { it.id in retained })
    }

    @Test
    fun aSongTheAppDeletedLeavesTheQueueThoughNoScanCanVouchForIt() = runTest {
        // An iPhone without Music access: no scan is ever authoritative, and the deleted song went on playing.
        val a = track("a")
        val b = track("b")
        val opened = track("${TEMPORARY_TRACK_ID_PREFIX}0123abcd")
        val playback = QueuePlayback(listOf(a, opened, b))
        dropFromQueue(playback, setOf(a.id), AutomaticIndexingRequest(listOf(b), librarySnapshotAuthoritative = false))
        assertEquals(listOf(opened, b), playback.state.value.queue)

        // Nothing queued was deleted: the player is not asked to change anything.
        dropFromQueue(playback, setOf(TrackId("elsewhere")), request = null)
        assertEquals(1, playback.retained.size)
    }

    @Test
    fun aScanThatCannotVouchDropsOnlyWhatIsCertainlyMissing() = runTest {
        val shown = track("shown")
        val gone = track("gone")
        val out = track("on-the-card-that-is-out")
        val hidden = track("hidden")
        val opened = track("${TEMPORARY_TRACK_ID_PREFIX}0123abcd")
        val playback = QueuePlayback(listOf(shown, gone, out, hidden, opened))
        val partial = AutomaticIndexingRequest(
            listOf(shown), librarySnapshotAuthoritative = false, notShown = setOf(hidden.id),
        )
        val library = AskedLibrary { setOf(gone.id) }

        reconcileQueue(playback, library, partial, hiddenTracks = emptyList())

        assertEquals(listOf(shown, out, hidden, opened), playback.state.value.queue)
        // Only what the scan does not account for is asked about.
        assertEquals(listOf(setOf(gone.id, out.id)), library.asked)
    }

    @Test
    fun aCardThatIsOutOrAQueryWithoutAnAnswerKeepsTheWholeQueue() = runTest {
        val playback = QueuePlayback(listOf(track("phone"), track("card")))
        val before = playback.state.value.queue
        val unanswered = AutomaticIndexingRequest(emptyList(), librarySnapshotAuthoritative = false)

        reconcileQueue(playback, AskedLibrary { emptySet() }, unanswered, hiddenTracks = emptyList())
        reconcileQueue(playback, AskedLibrary { error("provider died") }, unanswered, hiddenTracks = emptyList())
        assertEquals(before, playback.state.value.queue)

        // One of the phone's songs is deleted meanwhile: that one goes, the card's stays.
        dropFromQueue(playback, setOf(TrackId("phone")), unanswered)
        assertEquals(listOf(track("card")), playback.state.value.queue)
    }

    @Test
    fun aDeletedSongThatOnlyTheSourceStillHoldsLeavesIt() = runTest {
        // SMART plays one song of the album and its own picks; the album waits to come back when SMART is switched off.
        val a = track("a")
        val b = track("b")
        val c = track("c")
        val pick = track("pick")
        val deleted = QueuePlayback(listOf(a, pick), source = listOf(a, b, c))
        dropFromQueue(deleted, setOf(b.id), AutomaticIndexingRequest(listOf(a, c, pick), librarySnapshotAuthoritative = false))
        assertEquals(listOf(a, pick), deleted.state.value.queue)
        assertEquals(listOf(a, c), deleted.state.value.sourceQueue)

        // The same through the scan that follows; a file opened from another app is in no scan, and stays.
        val opened = track("${TEMPORARY_TRACK_ID_PREFIX}0123abcd")
        val scanned = QueuePlayback(listOf(a, pick), source = listOf(a, b, opened, c))
        val complete = AutomaticIndexingRequest(listOf(a, c, pick), librarySnapshotAuthoritative = true)
        reconcileQueue(scanned, AskedLibrary { error("not asked") }, complete, hiddenTracks = emptyList())
        assertEquals(listOf(a, pick), scanned.state.value.queue)
        assertEquals(listOf(a, opened, c), scanned.state.value.sourceQueue)
    }

    private fun track(id: String) = TrackDescriptor(id = TrackId(id))

    private class AskedLibrary(private val missing: () -> Set<TrackId>) : MusicLibrary {
        val asked = ArrayList<Set<TrackId>>()
        override suspend fun missingTrackIds(ids: Collection<TrackId>): Set<TrackId> {
            asked += ids.toSet()
            return missing()
        }
        override suspend fun tracks(): List<TrackDescriptor> = emptyList()
        override suspend fun hide(trackId: TrackId) = Unit
        override suspend fun unhide(trackId: TrackId) = Unit
        override suspend fun hiddenTracks(): List<TrackDescriptor> = emptyList()
        override suspend fun hasHiddenTracks(): Boolean = false
        override suspend fun unhideAll() = Unit
        override suspend fun sources(): List<LibrarySource> = emptyList()
        override suspend fun setSourceEnabled(sourceId: String, enabled: Boolean) = Unit
    }
}

/** A player that only keeps its queue, and the source that queue was started from. */
internal class QueuePlayback(
    queue: List<TrackDescriptor>,
    source: List<TrackDescriptor> = emptyList(),
) : PlaybackController {
    private val mutableState = MutableStateFlow(NowPlaying(queue = queue, sourceQueue = source))
    override val state: StateFlow<NowPlaying> = mutableState
    val retained = ArrayList<Set<TrackId>>()

    /** What SMART was told, in order. */
    val smart = ArrayList<Any>()

    override suspend fun retainQueue(trackIds: Set<TrackId>) {
        retained += trackIds
        val now = mutableState.value
        mutableState.value = NowPlaying(
            queue = now.queue.filter { it.id in trackIds },
            sourceQueue = now.sourceQueue.filter { it.id in trackIds },
        )
    }
    override suspend fun refreshTracks(tracks: List<TrackDescriptor>) = Unit
    override suspend fun play(tracks: List<TrackDescriptor>, startIndex: Int, smartPlanPositions: Map<TrackId, Int>) = Unit
    override suspend fun appendSmartPlan(tracks: List<TrackDescriptor>, smartPlanPositions: Map<TrackId, Int>) = Unit
    override suspend fun setSmartLibrary(tracks: List<TrackDescriptor>) { smart.add(tracks) }
    override suspend fun setSmartQueueLength(length: Int) { smart.add(length) }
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
    override suspend fun playNext(track: TrackDescriptor) = Unit
    override suspend fun addToQueue(track: TrackDescriptor) = Unit
    override suspend fun moveQueueItem(from: Int, to: Int) = Unit
    override suspend fun removeQueueItem(index: Int) = Unit
}
