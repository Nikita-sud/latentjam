/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.library.Playlist
import io.github.nikitasud.latentjam.library.PlaylistTrackChange
import io.github.nikitasud.latentjam.library.Playlists
import io.github.nikitasud.latentjam.smart.TrackId

/*
 * An Undo writes track ids taken down before its edit, and its bar stays until it is answered. A duplicate merge made
 * meanwhile rewrites only the lists that exist then, not the one an Undo is about to bring back: written as taken
 * down, that list named the copy that went, which no page shows, and the song was missing from it for good.
 */

/** Undo of [change] in playlist [playlistId]: the change as it was put back, or null when the list changed since. */
internal suspend fun Playlists.undoTrackChange(
    playlistId: String,
    change: PlaylistTrackChange,
    merges: DuplicateMergeMap,
): PlaylistTrackChange? {
    val undone = change.copy(
        before = change.before.withMergedCopies { merges.survivorOf(it) },
        addedBefore = change.addedBefore.withMergedCopies { merges.survivorOf(it) },
    )
    return if (restoreTracksIfUnchanged(playlistId, undone)) undone else null
}

/** A deleted playlist as its Undo puts it back: every copy merged away since stands as the track it went into. */
internal fun Playlist.withMergedCopies(merges: DuplicateMergeMap): Playlist = copy(
    trackIds = trackIds.map(::TrackId).withMergedCopies { merges.survivorOf(it) }.map { it.value },
    addedTrackIds = addedTrackIds.map(::TrackId).withMergedCopies { merges.survivorOf(it) }.map { it.value },
)
