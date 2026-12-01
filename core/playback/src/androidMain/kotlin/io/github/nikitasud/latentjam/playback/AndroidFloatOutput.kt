/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import android.content.Context
import android.content.SharedPreferences
import java.util.concurrent.atomic.AtomicInteger

/**
 * Whether the equalizer stage writes 32-bit float to the AudioTrack. Float keeps the output level and the
 * equalizer free of a requantization of their own, but a device whose audio stack refuses a float track would play
 * nothing. A float AudioTrack that fails to start switches float off for the rest of the process (16-bit with
 * dither, as before the output level existed) and the service restarts that track where it was. Only when 16-bit
 * then starts is the failure counted on the device as float's: from the second process that met one, 16-bit stays
 * until the app is updated, so one passing failure (an output re-enumerating) does not cost float for good, and a
 * failure 16-bit shares (the output gone) never counts.
 */
internal object AndroidFloatOutput {
    private const val KEY_FAILURES = "float_output_failures"
    private const val KEY_VERSION = "float_output_failures_version"
    private const val FAILURES_FOR_GOOD = 2

    @Volatile var allowed: Boolean = true
        private set
    @Volatile private var preferences: SharedPreferences? = null

    /** Restarts the service issued after a fallback, and the matching errors the app's recovery has let pass. */
    private val restartsIssued = AtomicInteger(0)
    private val errorsPassed = AtomicInteger(0)
    @Volatile private var restartPending = false
    /** Set by the equalizer stage at each flush: whether the main player's output is float now. */
    @Volatile var floatInUse = false
    /** A fallback whose 16-bit start has not been seen yet. */
    @Volatile private var confirmPending = false

    fun load(context: Context) {
        if (preferences != null) return
        val stored = context.applicationContext.getSharedPreferences("equalizer", Context.MODE_PRIVATE)
        val version = runCatching {
            context.packageManager.getPackageInfo(context.packageName, 0).let {
                @Suppress("DEPRECATION") it.versionCode.toLong()
            }
        }.getOrDefault(0L)
        if (stored.getLong(KEY_VERSION, -1L) != version) {
            stored.edit().putLong(KEY_VERSION, version).putInt(KEY_FAILURES, 0).apply()
        }
        preferences = stored
        allowed = stored.getInt(KEY_FAILURES, 0) < FAILURES_FOR_GOOD
    }

    /** Sink thread: a float AudioTrack failed to start. True when this switched float off (so a restart may succeed). */
    fun onTrackFailed(): Boolean {
        if (!allowed) return false
        allowed = false
        restartPending = true
        confirmPending = true
        return true
    }

    /** Sink thread, after audio was accepted: a 16-bit track that started after a fallback counts float's failure. */
    fun onTrackWorking() {
        if (!confirmPending || floatInUse) return
        confirmPending = false
        preferences?.let { it.edit().putInt(KEY_FAILURES, it.getInt(KEY_FAILURES, 0) + 1).apply() }
    }

    /** Service, on the player's error: true once per fallback, when it should prepare the same track again. */
    fun takeRestart(): Boolean {
        if (!restartPending) return false
        restartPending = false
        restartsIssued.incrementAndGet()
        return true
    }

    /** App recovery, on the same error: true when the service already restarts in place, so nothing is skipped. */
    fun passRecovery(): Boolean {
        while (true) {
            val passed = errorsPassed.get()
            if (passed >= restartsIssued.get()) return false
            if (errorsPassed.compareAndSet(passed, passed + 1)) return true
        }
    }

    internal fun resetForTest(allow: Boolean = true) {
        allowed = allow
        preferences = null
        restartPending = false
        confirmPending = false
        floatInUse = false
        restartsIssued.set(0)
        errorsPassed.set(0)
    }
}
