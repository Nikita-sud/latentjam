/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.history.LibraryListeningStats
import io.github.nikitasud.latentjam.history.TrackStats
import io.github.nikitasud.latentjam.smart.TrackId
import io.github.nikitasud.latentjam.smart.cluster.LibraryLayout
import io.github.nikitasud.latentjam.smart.cluster.LibraryLayoutRefresh
import io.github.nikitasud.latentjam.smart.cluster.StoredLibraryLayout
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlin.time.Duration
import kotlin.time.TimeMark
import kotlin.time.TimeSource

/** One library layout and one presentation, bounded by LibraryLayout.MAX_TRACKS. No bitmap cache:
 * lenses, song colors and zoom continue to draw sharply without storing full-screen images.
 * The disk layout survives launches; this layer avoids disk/stat reads on a warm tab return.
 */
internal class MapPageCache(private val timeSource: TimeSource = TimeSource.Monotonic) {
    private val mutex = Mutex()
    private var stored: StoredLibraryLayout? = null
    /** When [stored] was last computed here, and from which vectors; null when it came from disk. */
    private var computedAt: TimeMark? = null
    private var computedSource: Any? = null
    /** The [MapRebuild.revision] [stored] belongs to; a newer one means disk holds a newer layout. */
    private var storedRevision: Long = 0L
    private var geometryKey: GeometryKey? = null
    private var pageKey: PageKey? = null
    private var cachedPage: MapPage? = null

    suspend fun layout(
        trackIds: List<TrackId>,
        fingerprint: Long,
        load: suspend () -> StoredLibraryLayout,
        compute: suspend (StoredLibraryLayout) -> StoredLibraryLayout?,
        /**
         * A layout this cache computed less than this long ago for the same tracks is shown again
         * although the vectors moved since. While an analysis runs, every listen re-asks for the
         * page and every analysed track moves the fingerprint, so without this the Map would redo
         * its whole projection after each track.
         */
        reuseRecentFor: Duration = Duration.ZERO,
        /** The vectors the layout is drawn from; a layout from another source is never reused. */
        source: Any? = null,
        /** [MapRebuild.revision]: a background rebuild wrote the disk layout, so memory is not reused. */
        revision: Long = 0L,
    ): StoredLibraryLayout? = mutex.withLock {
        fun StoredLibraryLayout.matches() = this.fingerprint == fingerprint &&
            LibraryLayout.covers(positions, trackIds)
        val current = storedRevision == revision
        stored?.takeIf { current && it.matches() }?.let { return@withLock it }
        val recent = current && computedAt?.let { it.elapsedNow() < reuseRecentFor } == true && computedSource == source
        stored?.takeIf { recent && it.positions.size == trackIds.size && LibraryLayout.covers(it.positions, trackIds) }
            ?.let { return@withLock it }
        val disk = load()
        currentCoroutineContext().ensureActive()
        if (disk.matches()) {
            stored = disk
            storedRevision = revision
            computedAt = null
            return@withLock disk
        }
        // Prefer the last valid in-memory coordinates as the warm start if a previous disk save
        // failed. After a background rebuild memory is the older of the two, and the refresh state on
        // disk belongs to the rebuilt layout: started from memory, a refresh put the old picture back
        // and left songs the rebuild had placed at the centre. Only a library that can be refreshed
        // has such a state. Never cache a partially computed or mismatched layout.
        val rebuilt = disk.takeIf {
            !current && it.positions.isNotEmpty() && LibraryLayoutRefresh.refreshable(trackIds.size)
        }
        val built = compute(rebuilt ?: stored ?: disk) ?: return@withLock null
        currentCoroutineContext().ensureActive()
        if (!built.matches()) return@withLock null
        stored = built
        storedRevision = revision
        computedAt = timeSource.markNow()
        computedSource = source
        built
    }

    suspend fun page(
        layout: StoredLibraryLayout,
        regionOf: Map<TrackId, Int>,
        regionNames: List<String>,
        historyRevision: Long,
        regions: List<io.github.nikitasud.latentjam.smart.cluster.LibraryWorld> = emptyList(),
        readStats: suspend () -> Map<TrackId, TrackStats>,
    ): MapPage = mutex.withLock {
        val nextGeometryKey = GeometryKey(layout, regionOf, regionNames, regions)
        val key = PageKey(nextGeometryKey, historyRevision)
        cachedPage?.takeIf { pageKey == key }?.let { return@withLock it }
        val reusableGeometryPage = cachedPage?.takeIf { geometryKey == nextGeometryKey }
        val stats = readStats()
        currentCoroutineContext().ensureActive()
        // Geometry and the dot index share the same order. Reuse the actual displayed positions
        // when only history changes, without applying another separation pass to them.
        val dots = if (reusableGeometryPage != null) {
            reusableGeometryPage.dots.map { dot ->
                val entry = stats[dot.trackId]
                dot.copy(
                    plays = entry?.plays ?: 0,
                    skipRate = if (entry == null || entry.plays == 0) 0f else entry.skips.toFloat() / entry.plays,
                    listens = entry?.listens ?: 0,
                )
            }
        } else {
            spacedMapDots(layout.positions.map { (id, position) ->
                val entry = stats[id]
                MapDot(
                    trackId = id,
                    x = position[0], y = position[1],
                    region = regionOf[id] ?: MapDot.NO_REGION,
                    plays = entry?.plays ?: 0,
                    skipRate = if (entry == null || entry.plays == 0) 0f else entry.skips.toFloat() / entry.plays,
                    listens = entry?.listens ?: 0,
                )
            })
        }
        val page = MapPage(
            dots = dots,
            regionNames = regionNames,
            // Keep regions without drawable dots in the same index space as labels/actions.
            listening = LibraryListeningStats.summarize(regionOf, stats),
            regions = regions,
        ).warmGeometry(reusableGeometryPage)
        geometryKey = nextGeometryKey
        pageKey = key
        cachedPage = page
        page
    }

    private data class GeometryKey(
        val layout: StoredLibraryLayout,
        val regionOf: Map<TrackId, Int>,
        val regionNames: List<String>,
        val regions: List<io.github.nikitasud.latentjam.smart.cluster.LibraryWorld>,
    )

    private data class PageKey(
        val geometry: GeometryKey,
        val historyRevision: Long,
    )
}
