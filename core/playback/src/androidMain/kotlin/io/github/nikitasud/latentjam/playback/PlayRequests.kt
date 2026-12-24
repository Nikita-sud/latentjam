/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

/**
 * Whose queue the player gets when several are being prepared: the latest request's, except that restoring the saved
 * queue never overtakes a queue the listener asked for. A long list takes a while to prepare, so at launch the restore
 * could begin in the middle of a tap; it then took the tap's place, and the song tapped never played.
 */
internal class PlayRequests {
    private var latest = 0L
    private var startsPreparing = 0

    /** The listener asked for a queue; [startEnded] must follow, whatever comes of it. */
    @Synchronized
    fun start(): Long {
        startsPreparing++
        return ++latest
    }

    @Synchronized
    fun startEnded() {
        startsPreparing--
    }

    /** A restore of the saved queue, or null when a queue the listener asked for is on its way. */
    @Synchronized
    fun restore(): Long? = if (startsPreparing > 0) null else ++latest

    @Synchronized
    fun isLatest(request: Long): Boolean = request == latest
}
