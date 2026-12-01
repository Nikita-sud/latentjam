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
 * then starts is the failure counted on the device as float's, and a float track that starts clears the count: after
 * two such failures in a row (in two processes, no float start between them), 16-bit stays until the app is updated.
 * One passing failure (an output re-enumerating) does not cost float for good.
 */
internal object AndroidFloatOutput {
    private const val KEY_FAILURES = "float_output_failures"
    private const val KEY_VERSION = "float_output_failures_version"
    private const val FAILURES_FOR_GOOD = 2
    private const val PASS_NANOS = 2_000_000_000L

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
    /** Whether this process has already cleared the count after a float track started. */
    @Volatile private var floatStartSeen = false
    @Volatile private var lastRestartNanos = 0L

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

    /**
     * Sink thread, after a buffer was accepted (so a track is playing): a 16-bit track after a fallback counts float's
     * failure; a float track clears the count, so only failures in a row add up.
     */
    fun onTrackWorking() {
        if (floatInUse) {
            if (floatStartSeen) return
            floatStartSeen = true
            preferences?.let { if (it.getInt(KEY_FAILURES, 0) != 0) it.edit().putInt(KEY_FAILURES, 0).apply() }
            return
        }
        if (!confirmPending) return
        confirmPending = false
        preferences?.let { it.edit().putInt(KEY_FAILURES, it.getInt(KEY_FAILURES, 0) + 1).apply() }
    }

    /** Service, on the player's error: true once per fallback, when it should prepare the same track again. */
    fun takeRestart(): Boolean {
        if (!restartPending) return false
        restartPending = false
        lastRestartNanos = System.nanoTime()
        restartsIssued.incrementAndGet()
        return true
    }

    /**
     * App recovery, on the same error: true when the service restarted in place moments ago, so nothing is skipped.
     * The app's controller often never sees that error at all (the restart clears it before the session reports it),
     * so a pass is only good for [PASS_NANOS] after the restart; a later failure is the app's to handle.
     */
    fun passRecovery(nowNanos: Long = System.nanoTime()): Boolean {
        val recent = lastRestartNanos != 0L && nowNanos - lastRestartNanos <= PASS_NANOS
        while (true) {
            val passed = errorsPassed.get()
            val issued = restartsIssued.get()
            if (passed >= issued) return false
            if (!recent) { errorsPassed.compareAndSet(passed, issued); return false }
            if (errorsPassed.compareAndSet(passed, passed + 1)) return true
        }
    }

    internal fun resetForTest(allow: Boolean = true) {
        allowed = allow
        preferences = null
        restartPending = false
        confirmPending = false
        floatStartSeen = false
        lastRestartNanos = 0L
        floatInUse = false
        restartsIssued.set(0)
        errorsPassed.set(0)
    }
}
