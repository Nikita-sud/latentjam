/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.Player
import java.lang.reflect.Proxy
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull

/** Where playback goes on when SMART is left while a song that played out still waits for SMART's next row. */
internal class RowAfterEndTest {

    @Test
    fun aSongThatPlayedOutGoesOnToTheRowThatFollowsItNow() {
        assertEquals(3, rowAfterEnd(player()))
        // Under shuffle the row that follows may stand anywhere.
        assertEquals(0, rowAfterEnd(player(next = 0)))
    }

    @Test
    fun aPausedOrPlayingOrReloadedSongOrTheLastRowStaysWhereItIs() {
        assertNull(rowAfterEnd(player(playWhenReady = false)))
        assertNull(rowAfterEnd(player(state = Player.STATE_READY)))
        assertNull(rowAfterEnd(player(state = Player.STATE_BUFFERING)))
        assertNull(rowAfterEnd(player(next = C.INDEX_UNSET)))
    }

    /** A SMART queue at rest at the end of its last row. */
    private class EndedQueue(vararg ids: String) {
        val ids = ids.toMutableList()
        var current = ids.lastIndex
        var state = Player.STATE_ENDED
        var playWhenReady = true
        val player: Player = Proxy.newProxyInstance(
            Player::class.java.classLoader, arrayOf(Player::class.java),
        ) { _, method, args ->
            when (method.name) {
                "getPlaybackState" -> state
                "getPlayWhenReady" -> playWhenReady
                "getNextMediaItemIndex" -> if (current + 1 < this.ids.size) current + 1 else C.INDEX_UNSET
                "getMediaItemCount" -> this.ids.size
                "getMediaItemAt" -> item(args[0] as Int)
                "getCurrentMediaItem" -> if (this.ids.isEmpty()) null else item(current)
                else -> error("unexpected ${method.name}")
            }
        } as Player

        private fun item(index: Int) = MediaItem.Builder().setMediaId(ids[index]).build()
    }

    @Test
    fun anEndedQueueGoesOnToTheFirstRowSmartAdds() {
        val queue = EndedQueue("a", "b", "C")
        val ended = EndedRow.of(queue.player)!!
        assertNull(ended.next(queue.player), "SMART had nothing")
        queue.ids += listOf("N1", "N2")
        assertEquals(3, ended.next(queue.player))
    }

    @Test
    fun anEndedQueueGoesOnAlsoWhenAnEarlierRowLeftItWhileSmartPlanned() {
        val queue = EndedQueue("a", "b", "C")
        val ended = EndedRow.of(queue.player)!!
        queue.ids.removeAt(0)
        queue.current = 1
        queue.ids += listOf("N1", "N2")
        assertEquals(2, ended.next(queue.player))
    }

    @Test
    fun anEndedQueueGoesOnAlsoWhenARowWasMovedWhileSmartPlanned() {
        val rowBelow = EndedQueue("a", "b", "C")
        val below = EndedRow.of(rowBelow.player)!!
        rowBelow.ids.apply { clear(); addAll(listOf("b", "C", "a", "N1")) }
        rowBelow.current = 1
        assertEquals(2, below.next(rowBelow.player))

        val endedUp = EndedQueue("a", "b", "C")
        val up = EndedRow.of(endedUp.player)!!
        endedUp.ids.apply { clear(); addAll(listOf("C", "a", "b", "N1")) }
        endedUp.current = 0
        assertEquals(1, up.next(endedUp.player))
    }

    @Test
    fun aSongThatEndedAsItsFirstPlannedRowsCameGoesOnToTheFirstOfThem() {
        // The controller hears of the end only once its own additions are acknowledged.
        val queue = EndedQueue("a", "C", "N1", "N2")
        queue.current = 1
        val ended = EndedRow.of(queue.player)!!
        assertEquals(2, ended.next(queue.player), "nothing more was needed")
        queue.ids += "N3"
        assertEquals(2, ended.next(queue.player), "SMART's first picks are not skipped")
    }

    @Test
    fun anEndedSongPausedStartedAgainOrLeftForAnotherIsNotMovedOn() {
        val queue = EndedQueue("a", "b", "C")
        val ended = EndedRow.of(queue.player)!!
        queue.ids += "N1"
        queue.playWhenReady = false
        assertNull(ended.next(queue.player))
        queue.playWhenReady = true
        queue.state = Player.STATE_BUFFERING
        assertNull(ended.next(queue.player))
        // Another song picked, which has ended too.
        queue.state = Player.STATE_ENDED
        queue.current = 0
        assertNull(ended.next(queue.player))
        assertNull(EndedRow.of(EndedQueue().player))
    }

    private fun player(
        state: Int = Player.STATE_ENDED,
        playWhenReady: Boolean = true,
        next: Int = 3,
    ): Player = Proxy.newProxyInstance(
        Player::class.java.classLoader, arrayOf(Player::class.java),
    ) { _, method, _ ->
        when (method.name) {
            "getPlaybackState" -> state
            "getPlayWhenReady" -> playWhenReady
            "getNextMediaItemIndex" -> next
            "getMediaItemCount" -> 5
            else -> error("unexpected ${method.name}")
        }
    } as Player
}
