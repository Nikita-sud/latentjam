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
 * nothing. A float AudioTrack that fails to start switches float off for the rest of the process (the stage then
 * writes 16-bit with TPDF dither), and the service restarts that track where it was, once.
 *
 * Only when a 16-bit track then plays is the failure counted on the device as float's (if 16-bit fails too, the
 * output was the problem, and nothing counts); a float track that plays clears the count. After two such failures
 * in a row (two processes, no float start between them) 16-bit stays until the app is updated, so one passing
 * failure (an output re-enumerating) does not cost float for good.
 */
internal object AndroidFloatOutput {
    private const val KEY_FAILURES = "float_output_failures"
    private const val KEY_ROUTE_FAILURES = "float_output_route_failures"
    private const val KEY_VERSION = "float_output_failures_version"
    private const val FAILURES_FOR_GOOD = 2
    private const val NO_ERROR = Long.MIN_VALUE

    @Volatile var allowed: Boolean = true
        private set
    @Volatile private var preferences: SharedPreferences? = null
    @Volatile private var routeFailures: Map<String, Int> = emptyMap()
    private val failedRoutesThisProcess = java.util.Collections.synchronizedSet(HashSet<String>())

    /** Set by the equalizer stage at each configure/flush: whether the main player's output is float now. */
    @Volatile var floatInUse = false

    @Volatile private var restartPending = false
    /** The player error (by its timestamp) the service restarted in place: that one, and only that one, is handled. */
    @Volatile private var restartedError = NO_ERROR
    /** A fallback whose 16-bit start has not been seen yet, and the route key it failed on (if known). */
    @Volatile private var confirmPending = false
    @Volatile private var confirmRouteKey: String? = null
    /** Whether this process has already cleared the global count after a float track played. */
    @Volatile private var floatStartSeen = false
    private val clearedRoutesThisProcess = java.util.Collections.synchronizedSet(HashSet<String>())

    fun isAllowed(routeKey: String? = null): Boolean {
        if (!allowed) return false
        if (routeKey.isNullOrEmpty()) return true
        if (routeKey in failedRoutesThisProcess) return false
        return (routeFailures[routeKey] ?: 0) < FAILURES_FOR_GOOD
    }

    fun load(context: Context) {
        if (preferences != null) return
        val version = runCatching {
            context.packageManager.getPackageInfo(context.packageName, 0).let {
                @Suppress("DEPRECATION") it.versionCode.toLong()
            }
        }.getOrDefault(0L)
        loadFrom(context.applicationContext.getSharedPreferences("equalizer", Context.MODE_PRIVATE), version)
    }

    internal fun loadFrom(stored: SharedPreferences, versionCode: Long) {
        if (stored.getLong(KEY_VERSION, -1L) != versionCode) {
            stored.edit().putLong(KEY_VERSION, versionCode).putInt(KEY_FAILURES, 0).remove(KEY_ROUTE_FAILURES).apply()
        }
        preferences = stored
        routeFailures = EqualizerPreampRoutes.decode(stored.getString(KEY_ROUTE_FAILURES, null))
            .mapValues { (_, v) -> -v }
        allowed = stored.getInt(KEY_FAILURES, 0) < FAILURES_FOR_GOOD
    }

    /**
     * Sink thread, during [androidx.media3.exoplayer.audio.AudioSink.configure]: float output configuration was
     * refused before any AudioTrack started. Switches float off so the caller can immediately retry [configure] in
     * 16-bit without raising a player error.
     */
    fun onConfigureFailed(routeKey: String? = null): Boolean {
        if (!isAllowed(routeKey)) return false
        if (routeKey.isNullOrEmpty()) allowed = false else failedRoutesThisProcess += routeKey
        if (routeKey == null) allowed = false
        confirmPending = true
        confirmRouteKey = routeKey
        return true
    }

    /** Sink thread: a float AudioTrack failed to start. True when this switched float off (so a restart may succeed). */
    fun onTrackFailed(routeKey: String? = null): Boolean {
        if (!isAllowed(routeKey)) return false
        if (routeKey.isNullOrEmpty()) allowed = false else failedRoutesThisProcess += routeKey
        if (routeKey == null) allowed = false
        restartPending = true
        confirmPending = true
        confirmRouteKey = routeKey
        return true
    }

    /** Sink thread: a 16-bit AudioTrack failed to start too: the output, not float, was the problem. */
    fun onSixteenBitFailed() {
        confirmPending = false
        confirmRouteKey = null
    }

    /**
     * Sink thread, after a buffer was accepted (so a track plays): a 16-bit track after a fallback counts float's
     * failure; a float track clears the count for that route (and the global count), so a working speaker never
     * erases a secondary route's repeated float refusal.
     */
    fun onTrackWorking(routeKey: String? = null) {
        if (floatInUse) {
            if (!floatStartSeen) {
                floatStartSeen = true
                preferences?.let { if (it.getInt(KEY_FAILURES, 0) != 0) it.edit().putInt(KEY_FAILURES, 0).apply() }
            }
            if (!routeKey.isNullOrEmpty() && clearedRoutesThisProcess.add(routeKey) && (routeFailures[routeKey] ?: 0) != 0) {
                val next = LinkedHashMap(routeFailures).apply { remove(routeKey) }
                routeFailures = next
                saveRouteFailures(next)
            }
            return
        }
        if (!confirmPending) return
        val failedRoute = confirmRouteKey
        confirmPending = false
        confirmRouteKey = null
        if (!failedRoute.isNullOrEmpty()) {
            val count = (routeFailures[failedRoute] ?: 0) + 1
            val next = LinkedHashMap(routeFailures).apply { remove(failedRoute); put(failedRoute, count) }
            routeFailures = next
            saveRouteFailures(next)
        } else {
            preferences?.let { it.edit().putInt(KEY_FAILURES, it.getInt(KEY_FAILURES, 0) + 1).apply() }
        }
    }

    private fun saveRouteFailures(counts: Map<String, Int>) {
        // EqualizerPreampRoutes encodes non-positive millibels (-3000..0); store counts negated (-1, -2, ...).
        val encoded = EqualizerPreampRoutes.encode(counts.mapValues { (_, count) -> -count.coerceIn(0, 100) })
        preferences?.edit()?.putString(KEY_ROUTE_FAILURES, encoded)?.apply()
    }

    /** Service, on the player's error: true once per fallback, when it should prepare the same track again. */
    fun takeRestart(errorTimestampMs: Long): Boolean {
        if (!restartPending) return false
        restartPending = false
        restartedError = errorTimestampMs
        return true
    }

    /** App recovery, on a player error: true when it is the very error the service already restarted in place. */
    fun isRestarted(errorTimestampMs: Long): Boolean = restartedError != NO_ERROR && errorTimestampMs == restartedError

    internal fun resetForTest(allow: Boolean = true) {
        allowed = allow
        preferences = null
        routeFailures = emptyMap()
        failedRoutesThisProcess.clear()
        clearedRoutesThisProcess.clear()
        floatInUse = false
        restartPending = false
        restartedError = NO_ERROR
        confirmPending = false
        confirmRouteKey = null
        floatStartSeen = false
    }
}
