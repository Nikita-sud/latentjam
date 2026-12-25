/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

/**
 * The mode the queue of the app's controller is in, as against the mode asked for, which [AndroidShuffleModeRegistry]
 * holds: whoever asks for a mode, the controller changes its queue to it when the registry's flow brings it, once.
 *
 * A car or another controller sets shuffle on the player itself. [PlaybackService] hears of it there and tells the
 * registry; the controller usually hears of the player's flag first, since Media3 posts it before the service's listener
 * runs. It must not take that flag for its mode: the change that follows would then find nothing left to do, and the
 * rows SMART left, or a shuffled order that does not begin at the playing song, stayed.
 */
internal class FollowedShuffleMode {
    var mode: ShuffleMode = ShuffleMode.OFF

    /**
     * Whether the player's flag, now [enabled], is that of [mode]. If not, someone outside switched it, and the queue
     * is still to be changed. SMART plans the queue itself, with the player's own shuffle off.
     */
    fun onPlayerShuffle(enabled: Boolean): Boolean = enabled == (mode == ShuffleMode.ON)

    /** Whether the queue is in [requested] already, with [playerShuffles] the player's own flag; null without a player. */
    fun isIn(requested: ShuffleMode, playerShuffles: Boolean?): Boolean =
        mode == requested && (
            playerShuffles == null || requested == ShuffleMode.SMART ||
                playerShuffles == (requested == ShuffleMode.ON)
            )
}
