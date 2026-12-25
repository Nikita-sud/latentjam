/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.library.LibraryScan
import io.github.nikitasud.latentjam.playback.NowPlaying
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asFlow
import kotlinx.coroutines.flow.onEach
import kotlinx.coroutines.flow.toList
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertSame
import kotlin.test.assertTrue

@OptIn(ExperimentalCoroutinesApi::class)
class ResumePlaybackPersistenceTest {
    private val session = ResumePlayback("track", "ON", 19_537)

    @Test
    fun `startup leaves the durable session untouched until restoration`() = runTest {
        assertEquals(emptyList(), listOf<ResumePlayback?>(null, null).asFlow().resumePlaybackWrites().toList())
        assertEquals(listOf(session), listOf(null, null, session).asFlow().resumePlaybackWrites().toList())
    }

    @Test
    fun `empty queue clears saved session once and a new queue can be saved`() = runTest {
        val next = session.copy(trackId = "another")
        assertEquals(
            listOf(session, null, next),
            listOf(null, session, session, null, null, next).asFlow().resumePlaybackWrites().toList(),
        )
    }

    @Test
    fun `playback ticks are bucketed but pause and paused seek keep exact positions`() = runTest {
        val playing = (10_000L..19_500L step 500).map {
            session.copy(positionMs = resumePositionMs(it, isPlaying = true))
        }
        val paused = session.copy(positionMs = resumePositionMs(19_537, isPlaying = false))
        val sought = session.copy(positionMs = resumePositionMs(24_813, isPlaying = false))
        assertEquals(
            listOf(session.copy(positionMs = 10_000), paused, sought),
            (playing + paused + paused + sought).asFlow().resumePlaybackWrites().toList(),
        )
    }

    @Test
    fun `a search query leaves the saved session when searches are no longer remembered while paused`() = runTest {
        val rows = listOf("a", "b").map { TrackDescriptor(TrackId(it)) }
        val player = MutableStateFlow(NowPlaying(track = rows[0], positionMs = 19_537, queue = rows, queueIndex = 0, sourceQueue = rows))
        val source = MutableStateFlow<QueueSource?>(QueueSource(QueueSourceKind.SEARCH, "late night jazz"))
        val rememberSearches = MutableStateFlow(true)
        val made = mutableListOf<ResumePlayback?>()
        val written = mutableListOf<ResumePlayback?>()
        backgroundScope.launch(UnconfinedTestDispatcher(testScheduler)) {
            resumeSessions(player, source, rememberSearches).onEach { made += it }
                .resumePlaybackWrites(claim = SavedQueueClaim()).collect { written += it }
        }
        runCurrent()
        assertEquals(listOf<String?>("late night jazz"), written.map { it?.sourceName })

        rememberSearches.value = false
        runCurrent()
        assertEquals(listOf("late night jazz", null), written.map { it?.sourceName })
        assertEquals(written[0]?.copy(sourceName = null), written[1])
        // The rows did not change, so their ids are not listed again.
        assertSame(made[0]?.queueTrackIds, made.last()?.queueTrackIds)
        assertSame(made[0]?.sourceQueueTrackIds, made.last()?.sourceQueueTrackIds)
    }

    @Test
    fun `the setting for searches writes nothing for a queue from elsewhere`() = runTest {
        val rows = listOf(TrackDescriptor(TrackId("a")))
        val player = MutableStateFlow(NowPlaying(track = rows[0], queue = rows, queueIndex = 0, sourceQueue = rows))
        val source = MutableStateFlow<QueueSource?>(QueueSource(QueueSourceKind.COLLECTION, "Road", "pl-1"))
        val rememberSearches = MutableStateFlow(true)
        val written = mutableListOf<ResumePlayback?>()
        backgroundScope.launch(UnconfinedTestDispatcher(testScheduler)) {
            resumeSessions(player, source, rememberSearches).resumePlaybackWrites(claim = SavedQueueClaim()).collect { written += it }
        }
        runCurrent()
        rememberSearches.value = false
        runCurrent()
        assertEquals(listOf<String?>("Road"), written.map { it?.sourceName })
    }

    private val stored = ResumePlayback(
        trackId = "a",
        shuffleMode = "SMART",
        positionMs = 5_000,
        sourceKind = "COLLECTION",
        sourceName = "Road",
        sourceReference = "pl-1",
        queueTrackIds = listOf("a", "card-1", "b", "card-2", "c"),
        queueIndex = 0,
        sourceQueueTrackIds = listOf("a", "card-1", "b"),
        sourceQueuePersisted = true,
        smartContinuationIds = setOf("card-2", "c"),
        smartPlanPositions = mapOf("card-2" to 1, "c" to 2),
    )

    /** What the writer sees once the player holds only the rows at [indices] of [stored]. */
    private fun live(ids: List<String>, index: Int, positionMs: Long = 0) = ResumePlayback(
        trackId = ids[index],
        shuffleMode = "SMART",
        positionMs = positionMs,
        sourceKind = "COLLECTION",
        sourceName = "Road",
        sourceReference = "pl-1",
        queueTrackIds = ids,
        queueIndex = index,
        sourceQueueTrackIds = listOf("a", "b"),
        sourceQueuePersisted = true,
        smartContinuationIds = setOf("c"),
        smartPlanPositions = mapOf("c" to 2),
    )

    private fun onInternalStorageOnly() = heldResumeQueue(
        saved = stored,
        restoredIndices = listOf(0, 2, 4),
        known = { !it.startsWith("card") },
        authoritative = false,
    )

    @Test
    fun `a queue restored while a card is out is not written over the stored one`() = runTest {
        val hold = MutableStateFlow(onInternalStorageOnly())
        val restored = listOf("a", "b", "c")
        val written = listOf(
            null,
            live(restored, 0, positionMs = 5_000),
            live(restored, 1, positionMs = 10_000),
            live(restored, 2, positionMs = 20_000),
        ).asFlow().resumePlaybackWrites(hold).toList()

        // Every write keeps the stored rows, the card's among them; the track and position follow the player.
        assertEquals(
            listOf(
                stored,
                stored.copy(trackId = "b", queueIndex = 2, positionMs = 10_000),
                stored.copy(trackId = "c", queueIndex = 4, positionMs = 20_000),
            ),
            written,
        )
        assertEquals(true, hold.value != null)
    }

    @Test
    fun `rows SMART adds after a held queue are stored after the stored rows`() = runTest {
        val hold = MutableStateFlow(onInternalStorageOnly())
        val toppedUp = live(listOf("a", "b", "c", "x", "y"), 3).copy(
            smartContinuationIds = setOf("c", "x", "y"),
            smartPlanPositions = mapOf("c" to 2, "x" to 3, "y" to 4),
        )
        val written = listOf(null, toppedUp).asFlow().resumePlaybackWrites(hold).toList().single()

        assertEquals(listOf("a", "card-1", "b", "card-2", "c", "x", "y"), written?.queueTrackIds)
        assertEquals(5, written?.queueIndex)
        assertEquals("x", written?.trackId)
        assertEquals(setOf("card-2", "c", "x", "y"), written?.smartContinuationIds)
        assertEquals(mapOf("card-2" to 1, "c" to 2, "x" to 3, "y" to 4), written?.smartPlanPositions)
        assertEquals(stored.sourceQueueTrackIds, written?.sourceQueueTrackIds)
    }

    @Test
    fun `a new queue or an emptied one ends the hold and is stored as it is`() = runTest {
        // Two of the same rows, but started by the listener.
        val another = live(listOf("b", "a"), 0).copy(queueId = 1)
        val newQueue = MutableStateFlow(onInternalStorageOnly())
        assertEquals(
            listOf(stored, another.copy(queueId = 0), another.copy(queueId = 0, queueTrackIds = listOf("a", "b", "c"), trackId = "a")),
            // The last one is the restored rows again, but by the listener's hand: no hold is left to widen it.
            listOf(null, live(listOf("a", "b", "c"), 0, 5_000), another, another.copy(queueTrackIds = listOf("a", "b", "c"), trackId = "a"))
                .asFlow().resumePlaybackWrites(newQueue).toList(),
        )
        assertEquals(null, newQueue.value)

        val emptied = MutableStateFlow(onInternalStorageOnly())
        assertEquals(
            listOf(stored, null),
            listOf(live(listOf("a", "b", "c"), 0, 5_000), null).asFlow().resumePlaybackWrites(emptied).toList(),
        )
        assertEquals(null, emptied.value)
    }

    /** What is stored for the last of [queues], shown one after another with the hold in force. */
    private suspend fun storedAfter(hold: MutableStateFlow<HeldResumeQueue?>, vararg queues: ResumePlayback) =
        queues.toList().asFlow().resumePlaybackWrites(hold).toList().last()

    @Test
    fun `an edit in a held queue leaves the waiting rows where they stood`() = runTest {
        val restored = live(listOf("a", "b", "c"), 0)
        for ((edited, expected) in listOf(
            // Play next, once and twice; also of a track that is in the queue already.
            listOf("a", "x", "b", "c") to listOf("a", "x", "card-1", "b", "card-2", "c"),
            listOf("a", "y", "x", "b", "c") to listOf("a", "y", "x", "card-1", "b", "card-2", "c"),
            listOf("a", "c", "b", "c") to listOf("a", "c", "card-1", "b", "card-2", "c"),
            // Removed, moved, and all of the restored rows gone.
            listOf("a", "c") to listOf("a", "card-1", "card-2", "c"),
            listOf("b", "c") to listOf("card-1", "b", "card-2", "c"),
            listOf("c", "a", "b") to listOf("c", "a", "card-1", "b", "card-2"),
            listOf("x") to listOf("card-1", "card-2", "x"),
            // A row of the card that is visible by now and queued by hand waits no longer.
            listOf("a", "card-2", "b", "c") to listOf("a", "card-2", "card-1", "b", "c"),
        )) {
            val hold = MutableStateFlow(onInternalStorageOnly())
            for (index in edited.indices) {
                val written = storedAfter(hold, restored, live(edited, index))
                assertEquals(expected, written?.queueTrackIds)
                assertEquals(edited[index], written?.trackId)
                assertEquals(edited[index], written?.queueTrackIds?.get(written.queueIndex))
            }
            assertEquals(true, hold.value != null)
        }
    }

    @Test
    fun `a row queued before the restore does not end the hold`() = runTest {
        val hold = MutableStateFlow(onInternalStorageOnly())
        val written = storedAfter(hold, live(listOf("a", "x", "b", "c"), 0))
        assertEquals(listOf("a", "x", "card-1", "b", "card-2", "c"), written?.queueTrackIds)
        // Another queue that only happens to have the rows is not the restored one.
        val other = live(listOf("z", "a", "b", "c"), 0)
        assertEquals(other, storedAfter(MutableStateFlow(onInternalStorageOnly()), other))
    }

    @Test
    fun `the same rows started anew are a new queue`() = runTest {
        val hold = MutableStateFlow(onInternalStorageOnly())
        val restored = live(listOf("a", "b", "c"), 0)
        assertEquals(restored, storedAfter(hold, restored, restored.copy(queueId = 1)))
        assertEquals(null, hold.value)
    }

    @Test
    fun `a queued row joins the source and loses a stored SMART mark`() = runTest {
        val edited = live(listOf("a", "c", "b"), 0).copy(
            sourceQueueTrackIds = listOf("a", "x", "b"), smartContinuationIds = emptySet(), smartPlanPositions = emptyMap(),
        )
        val written = storedAfter(MutableStateFlow(onInternalStorageOnly()), live(listOf("a", "b", "c"), 0), edited)
        assertEquals(listOf("a", "x", "card-1", "b"), written?.sourceQueueTrackIds)
        assertEquals(setOf("card-2"), written?.smartContinuationIds)
        assertEquals(mapOf("card-2" to 1), written?.smartPlanPositions)
    }

    @Test
    fun `an edit of the source keeps only the rows of it that wait`() = runTest {
        val restored = live(listOf("a", "b", "c"), 0)
        for ((edited, expected) in listOf(
            // Removed, moved, all of it gone, and a row of the card that was queued by hand.
            listOf("a") to listOf("a", "card-1"),
            listOf("b") to listOf("card-1", "b"),
            listOf("b", "a") to listOf("b", "a", "card-1"),
            emptyList<String>() to listOf("card-1"),
            listOf("a", "b", "card-1") to listOf("a", "b", "card-1"),
        )) {
            val hold = MutableStateFlow(onInternalStorageOnly())
            val written = storedAfter(hold, restored, live(listOf("a", "c"), 0).copy(sourceQueueTrackIds = edited))
            assertEquals(expected, written?.sourceQueueTrackIds)
            assertEquals(true, hold.value != null)
        }
    }

    @Test
    fun `a row removed from a held queue is not one a full scan brings back`() = runTest {
        val restored = live(listOf("a", "b", "c"), 0)
        val removed = live(listOf("a", "c"), 0).copy(sourceQueueTrackIds = listOf("a"))
        val written = storedAfter(MutableStateFlow(onInternalStorageOnly()), restored, removed)!!
        val shown = setOf("a", "b", "c")
        assertEquals(false, regainsRows(written, shown, removed.queueTrackIds, removed.sourceQueueTrackIds))
        assertEquals(true, regainsRows(written, shown + "card-1", removed.queueTrackIds, removed.sourceQueueTrackIds))
    }

    @Test
    fun `a song that is twice in the source of a held queue keeps both places`() = runTest {
        val saved = stored.copy(sourceQueueTrackIds = listOf("a", "card-1", "b", "a", "card-2"))
        suspend fun sourceAfter(source: List<String>): List<String>? {
            val hold = MutableStateFlow(heldResumeQueue(saved, listOf(0, 2, 4), { !it.startsWith("card") }, authoritative = false))
            return storedAfter(hold, live(listOf("a", "b", "c"), 0).copy(sourceQueueTrackIds = source))?.sourceQueueTrackIds
        }
        assertEquals(saved.sourceQueueTrackIds, sourceAfter(listOf("a", "b", "a")))
        assertEquals(listOf("a", "card-1", "b", "card-2"), sourceAfter(listOf("a", "b")))
    }

    @Test
    fun `a source that is not saved is no source without rows`() = runTest {
        val restored = live(listOf("a", "b", "c"), 0)
        // Too long by now to be saved: the stored one is the best there is.
        val tooLong = restored.copy(sourceQueueTrackIds = emptyList(), sourceQueuePersisted = false)
        assertEquals(stored.sourceQueueTrackIds, storedAfter(MutableStateFlow(onInternalStorageOnly()), tooLong)?.sourceQueueTrackIds)
        // None was stored: it is still built from the playlist's name.
        val unsaved = stored.copy(sourceQueueTrackIds = emptyList(), sourceQueuePersisted = false)
        val hold = MutableStateFlow(heldResumeQueue(unsaved, listOf(0, 2, 4), { !it.startsWith("card") }, authoritative = false))
        val written = storedAfter(hold, restored)
        assertEquals(emptyList(), written?.sourceQueueTrackIds)
        assertEquals(false, written?.sourceQueuePersisted)
    }

    @Test
    fun `no hold is made when the scan vouches for itself or shows every row`() {
        assertEquals(null, heldResumeQueue(stored, listOf(0, 2, 4), { !it.startsWith("card") }, authoritative = true))
        assertEquals(null, heldResumeQueue(stored, listOf(0, 1, 2, 3, 4), { true }, authoritative = false))
        assertEquals(null, heldResumeQueue(stored, emptyList(), { false }, authoritative = false))
        // Every queue row is there, but a row of the source it came from is not.
        val sourceOnly = stored.copy(queueTrackIds = listOf("a", "b"), smartContinuationIds = emptySet(), smartPlanPositions = emptyMap())
        val held = heldResumeQueue(sourceOnly, listOf(0, 1), { !it.startsWith("card") }, authoritative = false)
        assertEquals(listOf("a", "b"), held?.restoredIds)
        // Not yet seen in the player: only the queue as the restore leaves it is taken for it.
        assertEquals(false, held?.holds(live(listOf("a"), 0)))
        assertEquals(false, held?.holds(live(listOf("b", "a"), 0)))
        assertEquals(true, held?.holds(live(listOf("a", "b", "x"), 0)))
    }

    @Test
    fun `rows of a card the system no longer lists are kept though the scan vouches for itself`() = runTest {
        val away = setOf(TrackId("card-1"), TrackId("card-2"))
        // "gone" was deleted meanwhile, "hidden" hidden: neither is waited for.
        val saved = stored.copy(
            queueTrackIds = listOf("a", "card-1", "gone", "b", "hidden", "card-2", "c"),
            sourceQueueTrackIds = listOf("a", "card-1", "gone", "b"),
        )
        fun held(outOfReach: Set<TrackId>) = heldResumeQueue(
            saved, listOf(0, 3, 6), { it in setOf("a", "b", "c") }, authoritative = true, outOfReach = outOfReach,
        )
        val hold = MutableStateFlow(held(away))
        val written = listOf(live(listOf("a", "b", "c"), 0, 5_000), live(listOf("a", "b", "c"), 1, 10_000))
            .asFlow().resumePlaybackWrites(hold).toList()
        assertEquals(listOf(stored, stored.copy(trackId = "b", queueIndex = 2, positionMs = 10_000)), written)
        assertEquals(true, hold.value != null)
        // Another queue ends it, as any hold.
        val another = live(listOf("z"), 0).copy(queueId = 1)
        assertEquals(another.copy(queueId = 0), storedAfter(hold, another))
        assertEquals(null, hold.value)
        // Nothing of the queue is on a card.
        assertEquals(null, held(emptySet()))
        assertEquals(null, held(setOf(TrackId("elsewhere"))))
    }

    @Test
    fun `a held queue is not settled while a row it lacks is on a card that is out`() {
        val away = setOf(TrackId("card-1"), TrackId("card-2"))
        assertEquals(true, waitsForStorage(stored, away, liveIds = listOf("a", "b", "c"), liveSourceIds = listOf("a", "b")))
        // Only the source lacks one.
        assertEquals(true, waitsForStorage(stored, away, liveIds = stored.queueTrackIds, liveSourceIds = listOf("a", "b")))
        assertEquals(false, waitsForStorage(stored, away, liveIds = stored.queueTrackIds, liveSourceIds = stored.sourceQueueTrackIds))
        // The card is back, or another one is out.
        assertEquals(false, waitsForStorage(stored, emptySet(), listOf("a", "b", "c"), listOf("a", "b")))
        assertEquals(false, waitsForStorage(stored, setOf(TrackId("elsewhere")), listOf("a", "b", "c"), listOf("a", "b")))
    }

    @Test
    fun `the stored queue coming back whole is not taken for the restored one grown`() = runTest {
        // The card's rows were the last ones: the full queue starts with the restored rows.
        val saved = stored.copy(queueTrackIds = listOf("a", "b", "card-1"), smartContinuationIds = emptySet(), smartPlanPositions = emptyMap())
        val hold = MutableStateFlow(heldResumeQueue(saved, listOf(0, 1), { it != "card-1" }, authoritative = false))
        val whole = live(listOf("a", "b", "card-1"), 0).copy(smartContinuationIds = emptySet(), smartPlanPositions = emptyMap())

        assertEquals(listOf(whole), listOf(whole).asFlow().resumePlaybackWrites(hold).toList())
        assertEquals(null, hold.value)
    }

    @Test
    fun `a full scan puts a held queue back only when it shows rows the player lacks`() {
        val everything = stored.queueTrackIds.toSet()
        assertEquals(true, regainsRows(stored, everything, liveIds = listOf("a", "b", "c"), liveSourceIds = listOf("a", "b")))
        // The rows are gone for good: nothing to put back.
        assertEquals(false, regainsRows(stored, setOf("a", "b", "c"), liveIds = listOf("a", "b", "c"), liveSourceIds = listOf("a", "b")))
        // Only a row of the source the queue came from is back.
        val sourceOnly = stored.copy(queueTrackIds = listOf("a", "b"))
        assertEquals(true, regainsRows(sourceOnly, everything, liveIds = listOf("a", "b"), liveSourceIds = listOf("a", "b")))
    }

    @Test
    fun `negative native position cannot persist an invalid resume offset`() {
        assertEquals(0L, resumePositionMs(-1, isPlaying = true))
        assertEquals(0L, resumePositionMs(-1, isPlaying = false))
    }

    private fun song(id: String, durationMs: Long? = 200_000) = io.github.nikitasud.latentjam.smart.TrackDescriptor(
        id = io.github.nikitasud.latentjam.smart.TrackId(id), title = id, durationMs = durationMs,
    )

    @Test
    fun `a queue that played out is restored at the start of its last track`() {
        // Saved at the very end of the last row: restored there, Play sounded nothing.
        assertEquals(0L, restoredPositionMs(200_000, song("last"), lastRow = true))
        assertEquals(0L, restoredPositionMs(199_000, song("last"), lastRow = true))
        // A place the listener paused at stays, also near the end.
        assertEquals(150_000L, restoredPositionMs(150_000, song("last"), lastRow = true))
        // A row with more after it keeps its end: Play there moves on to the next track.
        assertEquals(200_000L, restoredPositionMs(200_000, song("middle"), lastRow = false))
        // No length known, nothing to judge by; a negative place is none.
        assertEquals(5_000L, restoredPositionMs(5_000, song("unknown", durationMs = null), lastRow = true))
        assertEquals(0L, restoredPositionMs(-7, song("last"), lastRow = true))
        // A track shorter than the margin is not always "at its end".
        assertEquals(300L, restoredPositionMs(300, song("jingle", durationMs = 1_000), lastRow = true))
    }

    private val queued = ResumePlayback("b", "OFF", 42_000, queueTrackIds = listOf("a", "b", "c", "d"), queueIndex = 1)

    @Test
    fun `a restored queue starts on its saved row at its saved place`() {
        val rows = listOf(0 to song("a"), 1 to song("b"), 2 to song("c"), 3 to song("d"))
        val start = resumeStart(queued, rows, authoritative = true, trackKnown = true)!!
        assertEquals(1 to 42_000L, start.index to start.positionMs)
    }

    @Test
    fun `a queue whose saved track is gone for good starts on the row that followed it`() {
        // "b" was deleted: the scan can vouch for that.
        val rows = listOf(0 to song("a"), 2 to song("c"), 3 to song("d"))
        val start = resumeStart(queued, rows, authoritative = true, trackKnown = false)!!
        assertEquals(1 to 0L, start.index to start.positionMs)
        assertEquals("c", rows[start.index].second.id.value)

        // It was the last row: the one before it, from its beginning.
        val last = queued.copy(trackId = "d", queueIndex = 3)
        val left = listOf(0 to song("a"), 1 to song("b"), 2 to song("c"))
        assertEquals(2, resumeStart(last, left, authoritative = true, trackKnown = false)!!.index)
    }

    @Test
    fun `a saved track the device is certain is gone does not take its queue with it`() = runTest {
        // An iPhone without Music access: no scan can vouch for itself, and "b" was deleted.
        val rows = listOf(0 to song("a"), 2 to song("c"), 3 to song("d"))
        suspend fun startWhen(authoritative: Boolean, trackKnown: Boolean, missing: Set<String>): ResumeStart? {
            val gone = savedTrackIsGone(queued.trackId, authoritative, trackKnown) { ids -> ids.filterTo(HashSet()) { it.value in missing } }
            return resumeStart(queued, rows, authoritative = gone, trackKnown = trackKnown)
        }
        assertEquals(1, startWhen(authoritative = false, trackKnown = false, missing = setOf("b"))!!.index)
        // Not certain (a card that is out, a query without an answer), or only out of sight: the queue waits.
        assertEquals(null, startWhen(authoritative = false, trackKnown = false, missing = emptySet()))
        assertEquals(null, startWhen(authoritative = false, trackKnown = true, missing = setOf("b")))
        assertEquals(1, startWhen(authoritative = true, trackKnown = false, missing = emptySet())!!.index)
    }

    @Test
    fun `a saved track of a folder switched off is known and keeps its queue`() {
        val rows = listOf(0 to song("a"), 2 to song("c"), 3 to song("d"))
        val scan = LibraryScan(tracks = rows.map { it.second }, complete = true, notShown = setOf(TrackId("b")))
        assertTrue(scan.knows(TrackId("b")))
        assertTrue(scan.knows(TrackId("a")))
        assertFalse(scan.knows(TrackId("deleted")))
        assertEquals(null, resumeStart(queued, rows, authoritative = scan.complete, trackKnown = scan.knows(TrackId(queued.trackId))))
    }

    @Test
    fun `a saved track that may only be out of sight is not replaced by another row`() {
        // A card that is out: the stored queue is kept for when it is back.
        val rows = listOf(0 to song("a"), 2 to song("c"), 3 to song("d"))
        assertEquals(null, resumeStart(queued, rows, authoritative = false, trackKnown = false))
        // The track is in the library but not among the queue's rows: the whole-library fallback is for that.
        assertEquals(null, resumeStart(queued, rows, authoritative = true, trackKnown = true))
        assertEquals(null, resumeStart(queued, emptyList(), authoritative = true, trackKnown = false))
    }

    private fun into(vararg merges: Pair<String, String>): (TrackId) -> TrackId =
        { id -> merges.toMap()[id.value]?.let(::TrackId) ?: id }

    @Test
    fun `a queue that stood on a merged copy starts on the track it went into`() {
        // "b" was merged into "kept" and hidden: the library knows it and never shows it again.
        val saved = queued.withMergedCopies(into("b" to "kept"))
        assertEquals(listOf("a", "kept", "c", "d"), saved.queueTrackIds)
        val rows = saved.queueTrackIds.mapIndexed { index, id -> index to song(id) }
        val start = resumeStart(saved, rows, authoritative = true, trackKnown = true)!!
        assertEquals(1 to 42_000L, start.index to start.positionMs)
    }

    @Test
    fun `a merged copy does not put its track into the saved queue twice`() {
        // The session stands on the copy: its row stays, so the same songs follow.
        val onCopy = queued.withMergedCopies(into("b" to "d"))
        assertEquals(listOf("a", "d", "c"), onCopy.queueTrackIds)
        assertEquals("d" to 1, onCopy.trackId to onCopy.queueIndex)
        // It stands elsewhere: the track keeps its own row, and the index follows the rows that went.
        val elsewhere = queued.copy(trackId = "c", queueIndex = 2).withMergedCopies(into("a" to "d"))
        assertEquals(listOf("b", "c", "d"), elsewhere.queueTrackIds)
        assertEquals("c" to 1, elsewhere.trackId to elsewhere.queueIndex)
        // The track was in the queue twice before: both rows stay, and the session stands on its own.
        val twice = ResumePlayback("a", "OFF", 0, queueTrackIds = listOf("a", "x", "y", "a", "b"), queueIndex = 3)
            .withMergedCopies(into("b" to "a"))
        assertEquals(listOf("a", "x", "y", "a") to 3, twice.queueTrackIds to twice.queueIndex)
        // Two copies of one track.
        assertEquals(listOf("kept", "c", "d"), queued.withMergedCopies(into("a" to "kept", "b" to "kept")).queueTrackIds)
        assertEquals(0, queued.withMergedCopies(into("a" to "kept", "b" to "kept")).queueIndex)
    }

    @Test
    fun `the marks and the source of a saved queue follow a merged copy`() {
        val saved = queued.copy(
            sourceQueueTrackIds = listOf("b", "a"),
            smartContinuationIds = setOf("b", "c"),
            smartPlanPositions = mapOf("b" to 0, "c" to 1),
        ).withMergedCopies(into("b" to "kept"))
        assertEquals(listOf("kept", "a"), saved.sourceQueueTrackIds)
        assertEquals(setOf("kept", "c"), saved.smartContinuationIds)
        assertEquals(mapOf("kept" to 0, "c" to 1), saved.smartPlanPositions)
        // Nothing merged: the very same session, repeats included.
        val repeats = queued.copy(queueTrackIds = listOf("a", "b", "a"))
        assertTrue(repeats.withMergedCopies(into("x" to "y")) === repeats)
    }
}
