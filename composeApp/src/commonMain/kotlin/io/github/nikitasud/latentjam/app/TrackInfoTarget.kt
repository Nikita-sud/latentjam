/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId

/**
 * The song the information sheet or tag editor opened for [id] is about: the library's own row ([tracksById]), so that
 * a rescan's tags are the ones shown. A song still in the queue may be on the device and not listed (hidden, its
 * folder switched off, a scan that cannot vouch for itself): then the song the action was raised on ([raisedOn]), or
 * after a recreation, which forgets that one, its row in the [queue]. Null when the library knows of no such song.
 */
internal fun trackInfoTarget(
    id: String?,
    tracksById: Map<TrackId, TrackDescriptor>,
    raisedOn: TrackDescriptor?,
    request: AutomaticIndexingRequest?,
    queue: () -> List<TrackDescriptor>,
): TrackDescriptor? {
    val wanted = TrackId(id ?: return null)
    tracksById[wanted]?.let { return it }
    if (request == null || !request.unlistedSongsToKeep()(wanted)) return null
    return raisedOn?.takeIf { it.id == wanted } ?: queue().firstOrNull { it.id == wanted }
}

/**
 * Whether [id] is to be given up: nothing was found for it ([target]) and the library, read in full, does not list
 * it. Kept, the sheet would open by itself on the day a scan lists the song again.
 */
internal fun trackInfoTargetGone(id: String?, target: TrackDescriptor?, request: AutomaticIndexingRequest?): Boolean =
    id != null && target == null && request?.librarySnapshotAuthoritative == true &&
        request.tracks.none { it.id.value == id }

/** Calls [clear] once the target the sheet was opened for is gone ([trackInfoTargetGone]). */
@Composable
internal fun ForgetGoneTrackInfo(
    id: String?,
    target: TrackDescriptor?,
    request: AutomaticIndexingRequest?,
    clear: () -> Unit,
) {
    LaunchedEffect(id, target == null, request) {
        if (trackInfoTargetGone(id, target, request)) clear()
    }
}
