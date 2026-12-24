/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.library.MusicLibrary
import io.github.nikitasud.latentjam.playback.PlaybackController
import io.github.nikitasud.latentjam.playback.isTemporary
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlinx.coroutines.CancellationException

/**
 * Null preserves the queue; an empty set proves no remaining known track may stay in it. [queued] is the queue as the
 * player holds it, with its source: their temporary tracks (files opened from another app) are in no scan, and stay.
 */
internal fun queueRetentionIds(
    snapshot: AutomaticIndexingRequest,
    hiddenTracks: List<TrackDescriptor>,
    queued: List<TrackId> = emptyList(),
): Set<TrackId>? {
    if (!snapshot.librarySnapshotAuthoritative) return null
    return snapshot.tracks.mapTo(HashSet()) { it.id }.also { known ->
        // Hiding a track changes browsing/recommendations, not an existing listening session.
        hiddenTracks.mapTo(known) { it.id }
        // Nor does switching a source off: its tracks are in neither list, and they are still on the device.
        known += snapshot.notShown
        // A temporary track plays from the app's own copy of its file, which no scan of the library can prove gone.
        queued.filterTo(known) { it.isTemporary }
    }
}

/**
 * Takes out of the queue what [request]'s scan shows to be gone from the device ([queueRetentionIds]). A scan that
 * cannot vouch for what it does not show (an iPhone without Music access or without Music songs, a card that is
 * out) drops nothing by itself: the rows it does not show are asked for one by one, and only those certainly
 * missing go ([MusicLibrary.missingTrackIds]). A card that is out, or a query without an answer, names none.
 */
internal suspend fun reconcileQueue(
    playback: PlaybackController,
    library: MusicLibrary,
    request: AutomaticIndexingRequest,
    hiddenTracks: List<TrackDescriptor>,
) {
    val now = playback.state.value
    val known = queueRetentionIds(request, hiddenTracks, (now.queue + now.sourceQueue).map { it.id })
    if (known != null) {
        playback.retainQueue(known)
        return
    }
    val unseen = (now.queue + now.sourceQueue).mapTo(LinkedHashSet()) { it.id }
    unseen.removeAll(request.notShown)
    unseen.removeAll(request.tracks.mapTo(HashSet()) { it.id })
    unseen.removeAll { it.isTemporary }
    if (unseen.isEmpty()) return
    val gone = try {
        library.missingTrackIds(unseen)
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (failure: Throwable) {
        // Nothing can be proven deleted: the queue is left as it is.
        println("Library: could not ask for the queue's missing tracks: $failure")
        return
    }
    dropFromQueue(playback, gone, request)
}

/**
 * Takes [gone], songs whose files are certainly deleted, out of the queue and its source and leaves every other row: also after the
 * app deleted them itself, where no scan has to vouch for it. [request] is the library as last scanned: a queue
 * started from it while this waits for the player keeps its rows too.
 */
internal suspend fun dropFromQueue(
    playback: PlaybackController,
    gone: Set<TrackId>,
    request: AutomaticIndexingRequest?,
) {
    val now = playback.state.value
    // The source too: in SMART the queue does not show it, and it is what comes back when SMART is switched off.
    if ((now.queue + now.sourceQueue).none { it.id in gone && !it.id.isTemporary }) return
    val kept = HashSet<TrackId>()
    now.queue.mapTo(kept) { it.id }
    now.sourceQueue.mapTo(kept) { it.id }
    if (request != null) {
        request.tracks.mapTo(kept) { it.id }
        kept += request.notShown
    }
    kept.removeAll { it in gone && !it.isTemporary }
    playback.retainQueue(kept)
}
