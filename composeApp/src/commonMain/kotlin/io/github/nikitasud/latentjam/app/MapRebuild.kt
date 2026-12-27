/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.library.LibraryScan
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import io.github.nikitasud.latentjam.smart.cluster.LibraryLayout
import io.github.nikitasud.latentjam.smart.cluster.LibraryLayoutRefresh
import io.github.nikitasud.latentjam.smart.cluster.MapMemoryBudget
import kotlin.time.Duration.Companion.seconds
import kotlin.time.TimeSource
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext

/** Asks the platform to run [MapRebuild] later: on external power and, on Android, while idle. */
internal expect fun scheduleMapRebuild()

/** Whether the device is on external power now, for the in-app fallback. */
internal expect fun onExternalPower(): Boolean

/**
 * The deferred full rebuild of the Map: regions rediscovered with identity, then a full layout build that rewrites the refresh
 * state, all from persisted inputs and without UI. Runs from the platform's background scheduler, or
 * in-app on a Map visit while charging when no scheduled run has happened for [FALLBACK_AFTER_MS].
 */
internal object MapRebuild {
    /** AGAIN: the run finished, but a request arrived meanwhile that it may not have seen; run once more. */
    enum class Outcome { DONE, NOT_NEEDED, NOT_READY, CANCELLED, FAILED, AGAIN }

    const val FALLBACK_AFTER_MS: Long = 24L * 60 * 60 * 1000

    private val POWER_CHECK_EVERY = 5.seconds

    private val revisionState = MutableStateFlow(0L)

    /** Bumped after each completed rebuild; the Map's caches compare it and reload from disk. */
    val revision: StateFlow<Long> = revisionState

    private val staleState = MutableStateFlow(false)

    /** The Map shows a refreshed layout that should be rebuilt (the debug marker reads it). */
    val stale: StateFlow<Boolean> = staleState

    /**
     * When a rebuild was first asked for and has not run since, in epoch ms; 0 when none is waiting. Persisted
     * ([AppSettings.readMapRebuildRequestedAtMs]): resumePending runs at every process start, and an in-memory time
     * restarted the fallback's day each time, so it almost never became due.
     */
    private var requestedAtMs: Long = 0L

    /** Bumped by every [requested]: a run clears what is waiting only when nothing new arrived while it ran. */
    @kotlin.concurrent.Volatile
    private var requests: Int = 0

    /** Fallback runs this process has made (logged with each). */
    var fallbackRuns: Int = 0
        private set

    /**
     * Called after a refresh that leaves work for the rebuild. [newWork] false: a re-read of what is already stored
     * ([resumePending]), which a running rebuild reads too and so must not make it run again.
     */
    fun requested(
        stale: Boolean,
        nowMs: Long,
        schedule: () -> Unit = ::scheduleMapRebuild,
        persisted: () -> Long = ::persistedRequestAt,
        persist: (Long) -> Unit = ::persistRequestAt,
        newWork: Boolean = true,
    ) {
        if (newWork) requests++
        if (stale) staleState.value = true
        if (requestedAtMs == 0L) {
            // A time in the future is a changed clock, not a request: start the day again.
            val earlier = persisted().takeIf { it in 1..nowMs }
            requestedAtMs = earlier ?: nowMs
            if (earlier == null) persist(nowMs)
        }
        schedule()
    }

    private fun persistedRequestAt(): Long = runCatching { AppGraph.settings.readMapRebuildRequestedAtMs() }.getOrDefault(0L)

    private fun persistRequestAt(epochMs: Long) {
        runCatching { AppGraph.settings.writeMapRebuildRequestedAtMs(epochMs) }
    }

    private fun nothingWaiting() {
        staleState.value = false
        requestedAtMs = 0L
        persistRequestAt(0L)
    }

    /** Whether the stored state still asks for a rebuild: changes since the last full build, a stale map, or pending regions. */
    fun pendingWork(layoutChangedSinceFull: Int?, layoutStale: Boolean?, identityPending: Int): Boolean =
        (layoutChangedSinceFull ?: 0) > 0 || layoutStale == true || identityPending > 0

    /**
     * Once per process start: a rebuild the stored state still asks for is enqueued again. Queued work does
     * not survive a reboot (the app drops RECEIVE_BOOT_COMPLETED), so this is what brings it back; a stale
     * map also gets its debug marker back. Returns whether it asked.
     */
    /** The master SMART switch; on where the settings are not up yet (a bare unit test). */
    private fun smartSwitchedOn(): Boolean = runCatching { AppGraph.settings.smartEnabled.value }.getOrDefault(true)

    suspend fun resumePending(
        nowMs: Long,
        // Nor while SMART is switched off: nothing is analysed or laid out then, and nothing is scheduled for it.
        enabled: Boolean = MapRefreshFlag.enabled && smartSwitchedOn(),
        readLayout: suspend () -> Pair<Int, Boolean>? = {
            AppGraph.mapRefreshStateStore.load()?.let { state -> try { state.changedSinceFull to state.stale } finally { state.close() } }
        },
        readIdentityPending: suspend () -> Int = { if (RegionIdentityFlag.enabled) RegionIdentityKeeper.pendingCount() else 0 },
        schedule: () -> Unit = ::scheduleMapRebuild,
    ): Boolean {
        if (!enabled) return false
        val layout = runCatching { readLayout() }.getOrNull()
        val identity = runCatching { readIdentityPending() }.getOrDefault(0)
        if (!pendingWork(layout?.first, layout?.second, identity)) return false
        requested(stale = layout?.second == true, nowMs = nowMs, schedule = schedule, newWork = false)
        return true
    }

    /**
     * Called after a full build in the page itself: the layout owes nothing any more. Regions still waiting for
     * their identity are only rediscovered by the rebuild, so their request (and the fallback's day) stays.
     */
    suspend fun builtInPage(
        identityPending: suspend () -> Int = { if (RegionIdentityFlag.enabled) RegionIdentityKeeper.pendingCount() else 0 },
    ) {
        if (runCatching { identityPending() }.getOrDefault(0) > 0) staleState.value = false else nothingWaiting()
    }

    /** The in-app fallback's condition: a request older than [FALLBACK_AFTER_MS], on external power. */
    fun fallbackDue(nowMs: Long): Boolean =
        requestedAtMs != 0L && nowMs - requestedAtMs >= FALLBACK_AFTER_MS && onExternalPower()

    private var fallbackJob: Job? = null

    /**
     * Starts the fallback in [scope] unless one is still running. Not in the Map page's own effect: the rebuild
     * changes that effect's keys (its worlds, then the revision), which cancelled it part-way and started it again.
     */
    fun launchFallback(scope: CoroutineScope) {
        if (fallbackJob?.isActive == true) return
        fallbackRuns++
        val trigger = "fallback#$fallbackRuns"
        fallbackJob = scope.launch {
            // It ran on external power and stops when that ends, as the scheduled run's constraints would. Polled on
            // Main (UIDevice is main-thread only) and read by isActive from the rebuild's own threads.
            val powered = MutableStateFlow(true)
            val poll = launch(Dispatchers.Main) {
                while (true) {
                    delay(POWER_CHECK_EVERY)
                    powered.value = onExternalPower()
                }
            }
            try {
                run(isActive = { isActive && powered.value }, trigger = trigger)
            } finally {
                poll.cancel()
            }
        }
    }

    /**
     * Rebuilds when the stored state says a refresh or a join left work. Never while an analysis runs
     * or before every scanned track has its audio vector; those reschedule (NOT_READY).
     */
    suspend fun run(isActive: () -> Boolean, trigger: String): Outcome {
        val started = TimeSource.Monotonic.markNow()
        val requestsAtStart = requests
        var outcome = try {
            rebuild(isActive)
        } catch (cancelled: CancellationException) {
            Outcome.CANCELLED
        } catch (failure: Throwable) {
            println("Map rebuild ($trigger) failed: $failure")
            Outcome.FAILED
        }
        if (outcome == Outcome.DONE || outcome == Outcome.NOT_NEEDED) {
            // A refresh or a join that asked meanwhile left work this run may not have seen: keep it waiting and have
            // the caller run again (on Android a request made while the job ran was dropped as a duplicate of it).
            if (requests == requestsAtStart) nothingWaiting() else outcome = Outcome.AGAIN
        }
        println("Map rebuild ($trigger): $outcome in ${started.elapsedNow().inWholeMilliseconds} ms")
        return outcome
    }

    /** The tracks whose audio vector the rebuild waits for: all of [loaded] but those the retry ledger [holds] back. */
    internal fun awaitedByRebuild(loaded: List<TrackDescriptor>, holds: (TrackDescriptor) -> Boolean): List<TrackDescriptor> =
        loaded.filterNot(holds)

    /** The songs the screens leave out because a save of their file stopped half-way ([LibraryLoader]). */
    @kotlin.concurrent.Volatile
    var underRepair: Set<TrackId> = emptySet()

    /** The songs of [scan] a rebuild goes by, those the screens show, and with them all it leaves out. */
    internal fun inputsOf(scan: LibraryScan, underRepair: Set<TrackId>): Pair<List<TrackDescriptor>, Set<TrackId>> =
        if (underRepair.isEmpty()) scan.tracks to scan.notShown
        else scan.tracks.filterNot { it.id in underRepair } to scan.notShown + underRepair

    private suspend fun rebuild(isActive: () -> Boolean): Outcome {
        if (!MapRefreshFlag.enabled) return Outcome.NOT_NEEDED
        // SMART switched off: nothing is analysed or laid out. The request stays waiting for the day it is on again.
        if (!smartSwitchedOn()) return Outcome.NOT_READY
        if (AppGraph.automaticIndexing.value.running) return Outcome.NOT_READY
        val engine = AppGraph.engine
        engine.initialize().getOrElse { return Outcome.NOT_READY }

        val layoutState = runCatching { AppGraph.mapRefreshStateStore.load() }.getOrNull()
        val layout = layoutState?.let { it.changedSinceFull to it.stale }
        layoutState?.close()
        val identityPending = if (RegionIdentityFlag.enabled) RegionIdentityKeeper.pendingCount() else 0
        if (!pendingWork(layout?.first, layout?.second, identityPending)) return Outcome.NOT_NEEDED

        // The Map's own inputs, read as App reads them: the scanned library with cached genre facts.
        val scan = AppGraph.library.scan()
        // This process may plan a queue before any screen synchronizes the library (a headset press while the
        // rebuild runs): the engine restored the rows of hidden tracks with its index and must know they are out of sight.
        val (shown, notShown) = inputsOf(scan, underRepair)
        engine.setNotShown(notShown, scan.complete)
        val loaded = GenreEnrichment(AppGraph.settings).apply(shown)
        val ids = loaded.map(TrackDescriptor::id)
        if (!isActive()) throw CancellationException("Map rebuild cancelled")
        // "Analysis complete" from the index itself: a rebuild never runs on partial audio coverage.
        // An empty scan is not a library to rebuild (permission pending or revoked, storage not mounted): nothing to do
        // now, and the next refresh asks again. Retrying it would keep the job alive on every idle charge.
        if (ids.isEmpty()) return Outcome.NOT_NEEDED
        // Judged on the descriptors: this process may never have synchronized the library into the engine, and a
        // remembered decode failure must not read as missing audio (it would hold the rebuild back forever).
        // Nor a track that waits out its retry backoff: no pass analyses it now, and with one such track the rebuild
        // answered "not ready" at every try while charging and idle.
        if (engine.missingFromIndexOf(awaitedByRebuild(loaded, AppGraph.analysisHolds())) > 0) return Outcome.NOT_READY
        val coverage = engine.libraryMixCoverage(ids) ?: return Outcome.NOT_READY
        if (coverage.size > LibraryLayout.MAX_TRACKS) return Outcome.NOT_NEEDED

        val playlists = AppGraph.playlists.all()
        LibraryRegionsService.refresh(
            engine = engine,
            loaded = loaded,
            playlistGroups = { playlists.map { p -> p.name to p.trackIds.map(::TrackId) } },
            playlistPresentationIdentity = playlists.presentationIdentity(),
            includeNoveltyMixes = AppGraph.settings.includeNoveltyMixes.value,
            metadataReady = true,
            audioReady = true,
            rebuild = true,
        )
        if (!isActive()) throw CancellationException("Map rebuild cancelled")

        val layoutStore = AppGraph.layoutStore
        val built = withContext(AppGraph.mapLayoutDispatcher) {
            mapWorkGate.withLock {
                val streamedBytes = MapMemoryBudget.projectionStreamedBytes(coverage.size, coverage.dim, LibraryLayout.experimentalBackend)
                val workBudget = mapWorkBytes(streamedBytes)
                if (workBudget < streamedBytes) return@withLock null
                val rows = engine.libraryLayoutRows(ids) ?: return@withLock null
                if (rows.trackIds != coverage.trackIds || rows.source != coverage.source) return@withLock null
                val previous = layoutStore.loadMapLayoutOrEmpty().positions
                val result = LibraryLayoutRefresh.build(
                    rows, previous, MapRefreshFlag.layoutInputVersion(rows.source, rows.dim), isActive, workBudget,
                ) ?: return@withLock null
                if (!isActive()) throw CancellationException("Map rebuild cancelled")
                // The old map stays until both files are written: layout first, then the state it describes.
                layoutStore.saveMapLayoutBestEffort(result.points, coverage.fingerprint)
                runCatching {
                    val store = AppGraph.mapRefreshStateStore
                    result.snapshot?.let { store.save(it) } ?: store.clear()
                }
                result
            }
        } ?: return Outcome.NOT_READY
        if (built.points.isEmpty()) return Outcome.NOT_READY
        revisionState.value++
        return Outcome.DONE
    }
}
