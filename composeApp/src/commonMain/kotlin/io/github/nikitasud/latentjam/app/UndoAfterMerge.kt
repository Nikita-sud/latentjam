/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.history.SmartExclusions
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

/**
 * "Not in SMART" set on or taken off one song, with its Undo. A merge made while the Undo bar was open handed the mark
 * of the copy that went to the track that was kept ([carrySmartExclusions]): undone on the copy alone, the song stayed
 * out of SMART under the kept track's id.
 */
internal class TrackExclusionEdit(
    private val exclusions: SmartExclusions,
    private val id: TrackId,
    private val merges: () -> DuplicateMergeMap,
) {
    private var markedBefore: Set<TrackId> = emptySet()
    private var takersBefore: Set<TrackId> = emptySet()

    suspend fun exclude() {
        markedBefore = exclusions.load().trackIds
        exclusions.excludeTrack(id)
    }

    suspend fun undoExclude() {
        marksToLift(id, markedBefore, exclusions.load().trackIds, merges()).forEach { exclusions.includeTrack(it) }
    }

    suspend fun include() {
        takersBefore = merges().takersOf(id).toSet()
        exclusions.includeTrack(id)
    }

    /** The copy carried no mark into a merge made since; put back, it stands on the kept track too, as it would have. */
    suspend fun undoInclude() {
        exclusions.excludeTrack(id)
        merges().takersOf(id).filterNot(takersBefore::contains).forEach { exclusions.excludeTrack(it) }
    }
}

/**
 * The marks an Undo of the exclusion of [id] takes away: its own, and those merges made since passed on from it. A
 * track that had a mark [before] the exclusion keeps it, and so does one that another copy still marked [now] went
 * into: that mark is not this edit's, and neither are the ones handed on from there.
 */
internal fun marksToLift(
    id: TrackId,
    before: Set<TrackId>,
    now: Set<TrackId>,
    merges: DuplicateMergeMap,
): Set<TrackId> {
    val lifted = linkedSetOf(id)
    for (taker in merges.takersOf(id)) {
        if (taker in before) break
        if (now.any { other -> other !in lifted && taker in merges.takersOf(other) }) break
        lifted += taker
    }
    return lifted
}
