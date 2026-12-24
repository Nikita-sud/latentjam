/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import platform.Foundation.NSUserDefaults

/** iOS reads no device signals before Slice D: analysis runs while the app may run, unless paused. */
internal actual fun analysisDevice(): AnalysisDevice = NoAnalysisDevice

internal actual fun analysisControlStore(): AnalysisControlStore = UserDefaultsAnalysisControlStore

// Named outright: of Darwin's clocks only the MONOTONIC ones go on through sleep; UPTIME (and NSProcessInfo's
// systemUptime) stop, and what Kotlin's own TimeSource.Monotonic does there is not documented.
@OptIn(kotlinx.cinterop.ExperimentalForeignApi::class)
internal actual fun analysisElapsedMs(): Long =
    (platform.posix.clock_gettime_nsec_np(platform.posix.CLOCK_MONOTONIC_RAW.toUInt()) / 1_000_000uL).toLong()

// iOS keeps no in-flight marker (its store leaves AnalysisControlStore.inFlight unset), so neither is asked for.
internal actual fun analysisProcessId(): Int = 0

internal actual fun analysisExitOf(pid: Int): LastExit = LastExit.OTHER

private object UserDefaultsAnalysisControlStore : AnalysisControlStore {
    private val defaults get() = NSUserDefaults.standardUserDefaults

    override var userPaused: Boolean
        get() = defaults.boolForKey(KEY_PAUSED)
        set(value) = defaults.setBool(value, KEY_PAUSED)
    override var stopReason: AnalysisStopReason?
        get() = AnalysisStopReason.fromPersisted(defaults.stringForKey(KEY_STOP_REASON))
        set(value) = defaults.setObject(value?.persisted, KEY_STOP_REASON)
    override var pendingContinue: Boolean
        get() = defaults.boolForKey(KEY_PENDING_CONTINUE)
        set(value) = defaults.setBool(value, KEY_PENDING_CONTINUE)
    override var lastPassComplete: Boolean
        get() = defaults.boolForKey(KEY_LAST_COMPLETE)
        set(value) = defaults.setBool(value, KEY_LAST_COMPLETE)
    override var wakeLockSpans: String?
        get() = defaults.stringForKey(KEY_SPANS)
        set(value) = defaults.setObject(value, KEY_SPANS)

    // iOS holds no wake lock.
    override var wakeLockHeldSince: Long?
        get() = null
        set(value) = Unit
    override var wakeLockRenewedAt: Long?
        get() = null
        set(value) = Unit
    override var retryLedger: String?
        get() = defaults.stringForKey(KEY_RETRY_LEDGER)
        set(value) = defaults.setObject(value, KEY_RETRY_LEDGER)
    override var legacyContainerRoots: String?
        get() = defaults.stringForKey(KEY_CONTAINER_ROOTS)
        set(value) = defaults.setObject(value, KEY_CONTAINER_ROOTS)

    override val keepsContainerRoots: Boolean get() = true

    private const val KEY_PAUSED = "analysis.userPaused"
    private const val KEY_STOP_REASON = "analysis.stopReason"
    private const val KEY_PENDING_CONTINUE = "analysis.pendingContinue"
    private const val KEY_LAST_COMPLETE = "analysis.lastPassComplete"
    private const val KEY_SPANS = "analysis.wakeLockSpans"
    private const val KEY_RETRY_LEDGER = "analysis.retryLedger"
    private const val KEY_CONTAINER_ROOTS = "analysis.legacyContainerRoots"
}
