/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import androidx.media3.common.C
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
