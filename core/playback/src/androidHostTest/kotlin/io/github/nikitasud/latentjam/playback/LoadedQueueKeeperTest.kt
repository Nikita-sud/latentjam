/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import androidx.media3.common.MediaItem
import androidx.media3.common.Player
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import java.lang.reflect.Proxy
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertSame
import kotlin.test.assertTrue

internal class LoadedQueueKeeperTest {

    /** Every call that reaches the wrapped player, with its arguments. */
    private val calls = mutableListOf<List<Any?>>()

    private val keeper = LoadedQueueKeeper(
        Proxy.newProxyInstance(
            Player::class.java.classLoader,
            arrayOf(Player::class.java),
        ) { _, method, args ->
            calls += listOf(method.name) + args.orEmpty()
            null
        } as Player,
    )

    @Test
    fun aSetOfTheLoadedQueueLeavesThePlayerAlone() {
        // Media3 picks the setter; the stand-in has no audio, so reaching ExoPlayer would throw.
        keeper.setMediaItem(KeepLoadedQueue)
        keeper.setMediaItem(KeepLoadedQueue, true)
        keeper.setMediaItem(KeepLoadedQueue, 5_000L)
        keeper.setMediaItems(listOf(KeepLoadedQueue))
        keeper.setMediaItems(listOf(KeepLoadedQueue), true)
        keeper.setMediaItems(listOf(KeepLoadedQueue), 0, 5_000L)

        assertEquals(emptyList(), calls)
    }

    private fun track(id: String) = TrackDescriptor(TrackId(id))

    private val saved = MediaPlaybackResume(
        tracks = listOf("a", "b", "c").map(::track),
        startIndex = 1,
        positionMs = 5_000L,
        shuffleMode = ShuffleMode.SMART,
        sourceTracks = listOf("b", "z").map(::track),
        smartContinuationIds = setOf(TrackId("c"), TrackId("x")),
        smartPlanPositions = mapOf(TrackId("a") to 1),
    )

    @Test
    fun aQueueLoadedWhileTheSavedOneWasReadIsKept() {
        assertSame(saved, resumptionToInstall(saved, loadedRows = 0, waiting = emptyList()))
        assertNull(resumptionToInstall(saved, loadedRows = 3, waiting = emptyList()), "a tapped song is not replaced")
        val kept = loadedQueueAsItStands()
        assertSame(KeepLoadedQueue, kept.mediaItems.single())
        keeper.setMediaItems(kept.mediaItems, true)
        assertEquals(emptyList(), calls)
    }

    @Test
    fun rowsOnlyQueuedWhileTheSavedQueueWasReadJoinIt() {
        val rows = RowsAwaitingRestore()
        rows.queued(track("x"), SourceQueueInsertion.PLAY_NEXT, playerWasEmpty = true)
        rows.queued(track("y"), SourceQueueInsertion.APPEND, playerWasEmpty = false)

        val queue = resumptionToInstall(saved, loadedRows = 2, waiting = rows.waiting(playing = false))

        assertNotNull(queue)
        assertEquals(listOf("a", "b", "x", "c", "y"), queue.tracks.map { it.id.value })
        assertEquals(listOf("b", "x", "z", "y"), queue.sourceTracks?.map { it.id.value })
        assertEquals(1, queue.startIndex)
        assertEquals(5_000L, queue.positionMs)
        assertEquals(setOf(TrackId("c")), queue.smartContinuationIds)
        assertEquals(setOf(TrackId("x"), TrackId("y")), queue.handQueuedIds)
        // Once the listener plays them they are the queue they chose.
        assertNull(resumptionToInstall(saved, loadedRows = 2, waiting = rows.waiting(playing = true)))
    }

    @Test
    fun aResumedQueueIsAwaitedWhileTheQueueItReplacesIsStillShown() {
        val rows = RowsAwaitingRestore()
        rows.queued(track("x"), SourceQueueInsertion.APPEND, playerWasEmpty = true)
        val queue = assertNotNull(resumptionToInstall(saved, loadedRows = 3, waiting = rows.waiting(playing = false)))

        assertTrue(queue.isStillOnItsWay(listOf("x")))
        assertTrue(queue.isStillOnItsWay(listOf("x", "s1", "s2")), "SMART has added to it at once")
        assertFalse(queue.isStillOnItsWay(listOf("t", "s1")), "another queue took the player")
        assertFalse(queue.isStillOnItsWay(listOf("a", "b", "c")), "the saved queue, but changed since")
        // Nothing was queued by hand: whatever is shown instead is no queue on its way out.
        assertFalse(saved.isStillOnItsWay(listOf("x", "s1")))
    }

    @Test
    fun anyOtherQueueReachesThePlayerAsItCame() {
        val queue = listOf(
            MediaItem.Builder().setMediaId("18").build(),
            MediaItem.Builder().setMediaId("22").build(),
        )

        keeper.setMediaItems(queue, 1, 5_000L)
        keeper.setMediaItem(queue[0], true)

        assertEquals<List<List<Any?>>>(
            listOf(
                listOf("setMediaItems", queue, 1, 5_000L),
                listOf("setMediaItem", queue[0], true),
            ),
            calls,
        )
    }
}
