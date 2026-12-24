/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

/**
 * Whether the iOS player starts again when an interruption (a call, Siri, an alarm) ends: it does what the listener
 * last asked for, before the interruption or during it. Main-thread only. Pure, so the host tests hold the order of
 * events; IosPlaybackController only reports them.
 *
 * iOS does not always say that an interruption ended, so a start that got the audio session ends it too ([over]).
 */
internal class InterruptionResume {
    private var interrupted = false

    /** The music is to come back when the interruption ends. */
    var pending: Boolean = false
        private set

    /** The interruption ended and the start is still to be made: nothing decided otherwise since. */
    val due: Boolean get() = pending && !interrupted

    /**
     * The system took the audio session. [playing] is what the app meant at that moment; [pauseFading]: a pause was
     * still fading out, which is a pause. A second interruption that finds the music already silenced changes nothing.
     */
    fun began(playing: Boolean, pauseFading: Boolean) {
        interrupted = true
        if (playing || pauseFading) pending = playing
    }

    /** A pause by the listener or the sleep timer, or a queue with nothing left to go on with: no start afterwards. */
    fun callOff() {
        pending = false
    }

    /** A start was asked for and the system refused the audio session: during an interruption, it is owed at its end. */
    fun playRefused() {
        if (interrupted) pending = true
    }

    /** A start got the audio session, or the media services were reset: no interruption is going on any more. */
    fun over() {
        interrupted = false
        pending = false
    }

    /** The system says the interruption ended; whether playback starts again now. */
    fun ended(shouldResume: Boolean): Boolean {
        interrupted = false
        if (!shouldResume) pending = false
        return pending
    }
}
