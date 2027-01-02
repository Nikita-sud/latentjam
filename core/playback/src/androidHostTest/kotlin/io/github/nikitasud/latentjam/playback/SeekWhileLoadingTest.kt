/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import androidx.media3.common.Player
import java.lang.reflect.Proxy
import kotlin.test.Test
import kotlin.test.assertFalse
import kotlin.test.assertTrue

class SeekWhileLoadingTest {
    private fun player(state: Int, seekable: Boolean) = Proxy.newProxyInstance(
        Player::class.java.classLoader, arrayOf(Player::class.java),
    ) { _, method, args ->
        when (method.name) {
            "getPlaybackState" -> state
            "isCommandAvailable" -> if (args[0] == Player.COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM) seekable else true
            else -> error(method.name)
        }
    } as Player

    @Test
    fun aSeekOfATrackStillLoadingGoesToTheService() {
        assertTrue(droppedWhileLoading(player(Player.STATE_BUFFERING, seekable = false)))
        assertFalse(droppedWhileLoading(player(Player.STATE_BUFFERING, seekable = true)))
        // A loaded file that cannot be sought keeps its place.
        assertFalse(droppedWhileLoading(player(Player.STATE_READY, seekable = false)))
    }
}
