/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId

/** One browsable collection (a user playlist) offered to external browsers. */
public class MediaBrowseCollection(
    public val id: String,
    public val title: String,
    public val tracks: List<TrackDescriptor>,
)

/**
 * The catalog offered to external media browsers (Android Auto).
 *
 * Section titles arrive already localized: the app shell owns the words, this module only
 * arranges them into the browse tree.
 */
public class MediaBrowseCatalog(
    public val collectionsTitle: String,
    public val tracksTitle: String,
    public val collections: List<MediaBrowseCollection>,
    public val tracks: List<TrackDescriptor>,
)

/** Saved player state that Media3 can restore when a transport control starts a cold process. */
public class MediaPlaybackResume(
    public val tracks: List<TrackDescriptor>,
    public val startIndex: Int,
    public val positionMs: Long,
    public val shuffleMode: ShuffleMode,
    /** Canonical natural order used when leaving SMART; null means the live queue is the source. */
    public val sourceTracks: List<TrackDescriptor>?,
    public val smartContinuationIds: Set<TrackId> = emptySet(),
    /** SMART's plan position for rows of [tracks] it recommended; see [NowPlaying.smartPlanPositions]. */
    public val smartPlanPositions: Map<TrackId, Int> = emptyMap(),
    /** Tracks the listener queued by hand while this queue was being read; they are among [tracks]. */
    public val handQueuedIds: Set<TrackId> = emptySet(),
)

/**
 * Announced rather than injected: the service is built by the
 * system and cannot see the app's scoped Koin graph. The provider runs per browse request, so
 * Auto always sees the current library without any push-refresh plumbing.
 */
public object MediaBrowseRegistry {
    @Volatile
    public var catalog: (suspend () -> MediaBrowseCatalog?)? = null

    /**
     * Supplies the last durable queue to Media3's playback-resumption callback. Without this,
     * Play from a widget, Quick Settings, Bluetooth, or System UI is a no-op after process death.
     * Its argument says whether the queue is about to be installed and played by the platform: only then is it
     * announced ([announceActiveResumption]), since an announced resumption makes the app's own launch restore yield.
     * System UI's boot-time "recent media" card only reads it, and the widget restores it itself.
     */
    @Volatile
    public var resumption: (suspend (forPlayback: Boolean) -> MediaPlaybackResume?)? = null

    /**
     * Whether [resumption] can restore a saved queue — one is saved and the music it names can be
     * read — answered at once on the main thread. The Quick Settings tile asks before it starts
     * playback: otherwise it opens the app, which asks for music access when that is what is missing.
     */
    @Volatile
    public var canRestoreSavedQueue: (() -> Boolean)? = null

    /**
     * Told on the main thread when a controller outside the app (Android Auto, a voice request,
     * another app) installed a queue. Whatever the app said that queue came from no longer holds.
     */
    @Volatile
    public var onExternalQueue: (() -> Unit)? = null

    /** Queue currently being installed by Media3, consumed by the in-app controller on connect. */
    @Volatile
    private var activeResumption: ActiveResumption? = null

    /** Publishes a queue that the in-app MediaController should adopt after Media3 installs it. */
    @Synchronized
    public fun announceActiveResumption(resume: MediaPlaybackResume): Unit {
        // The durable settings cap saved queues at 10k. Apply the same bound here so a malformed
        // provider cannot pin an unbounded URI/metadata graph in this process-global handoff.
        val referencedTracks = sequenceOf(resume.tracks, resume.sourceTracks.orEmpty())
            .flatten()
            .map { it.id }
            .distinct()
            .take(MAX_ACTIVE_RESUMPTION_TRACKS + 1)
            .count()
        activeResumption = if (referencedTracks <= MAX_ACTIVE_RESUMPTION_TRACKS) {
            ActiveResumption(
                resume = resume,
                expiresAtNanos = System.nanoTime() + ACTIVE_RESUMPTION_TTL_NANOS,
            )
        } else {
            null
        }
    }

    @Synchronized
    internal fun currentActiveResumption(): MediaPlaybackResume? {
        val active = activeResumption ?: return null
        if (System.nanoTime() >= active.expiresAtNanos) {
            activeResumption = null
            return null
        }
        return active.resume
    }

    @Synchronized
    internal fun clearActiveResumption(expected: MediaPlaybackResume? = null): Unit {
        if (expected == null || activeResumption?.resume === expected) activeResumption = null
    }

    private class ActiveResumption(
        val resume: MediaPlaybackResume,
        val expiresAtNanos: Long,
    )

    private const val MAX_ACTIVE_RESUMPTION_TRACKS = 10_000
    private const val ACTIVE_RESUMPTION_TTL_NANOS = 60L * 1_000_000_000L
}
