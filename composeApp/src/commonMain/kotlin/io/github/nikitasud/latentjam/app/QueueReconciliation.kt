/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.playback.isTemporary
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId

/**
 * Null preserves the queue; an empty set proves no remaining known track may stay in it. [queued] is the queue as the
 * player holds it: its temporary tracks (files opened from another app) are in no scan, and stay.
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
