/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import android.content.Context
import android.content.SharedPreferences

/**
 * Whether the equalizer stage writes 32-bit float to the AudioTrack. Float keeps the output level and the
 * equalizer free of a requantization of their own, but a device whose audio stack refuses a float track would play
 * nothing: the first AudioTrack that fails to start switches float off for good on this device (16-bit output, with
 * dither, as before the output level existed), and the service restarts the track where it was.
 */
internal object AndroidFloatOutput {
    private const val KEY_FAILED = "float_output_failed"
    private const val RECENT_NANOS = 10_000_000_000L

    @Volatile var allowed: Boolean = true
        private set
    @Volatile private var preferences: SharedPreferences? = null
    @Volatile private var fellBackAtNanos = 0L

    fun load(context: Context) {
        if (preferences != null) return
        val stored = context.applicationContext.getSharedPreferences("equalizer", Context.MODE_PRIVATE)
        preferences = stored
        allowed = !stored.getBoolean(KEY_FAILED, false)
    }

    /** Sink thread: an AudioTrack failed to start. True when this switched float off (so a restart may succeed). */
    fun onTrackFailed(nowNanos: Long = System.nanoTime()): Boolean {
        if (!allowed) return false
        allowed = false
        fellBackAtNanos = nowNanos
        preferences?.edit()?.putBoolean(KEY_FAILED, true)?.apply()
        return true
    }

    /** The failure the player just reported is the one that switched float off: restart in place, skip nothing. */
    fun justFellBack(nowNanos: Long = System.nanoTime()): Boolean =
        fellBackAtNanos != 0L && nowNanos - fellBackAtNanos <= RECENT_NANOS

    internal fun resetForTest(allow: Boolean = true) {
        allowed = allow
        fellBackAtNanos = 0L
        preferences = null
    }
}
