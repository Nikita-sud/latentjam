/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.library

import io.github.nikitasud.latentjam.smart.associateById
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId

/** The kinds of playlist the app derives rather than the user curating. */
public enum class AutoPlaylistKind {
    FAVORITES,
    RECENTLY_ADDED,
    MOST_PLAYED,
    RECENTLY_PLAYED,
}

/**
 * A playlist computed from library and listening data, never stored.
 *
 * Carries a [kind] and no title: the words belong to the UI layer, which turns
 * the kind into a heading in the reader's language.
 */
public data class AutoPlaylist(
    public val kind: AutoPlaylistKind,
    public val tracks: List<TrackDescriptor>,
)

/**
 * Derives the playlists the app offers without being asked.
 *
 * Play data arrives as plain maps so this stays independent of the history
 * module — and trivially testable. Empty ones are dropped: an auto playlist
 * with nothing in it is noise, not a feature.
 */
public object AutoPlaylists {

    private const val PLAYED_LIMIT = 100

    public fun build(
        tracks: List<TrackDescriptor>,
        playCounts: Map<TrackId, Int>,
        lastPlayedAtMs: Map<TrackId, Long>,
        /** Hearted track ids in the order the store keeps them (newest first). */
        favorites: List<TrackId> = emptyList(),
        /** Songs [tracks] lists another copy of ([LibraryScan.shadowed]): a heart given to one keeps it in Favorites. */
        shadowed: List<TrackDescriptor> = emptyList(),
    ): List<AutoPlaylist> {
        val byId = tracks.associateById()

        // The store's order IS the playlist's order; ids whose tracks left the device drop out.
        val shadowedById = shadowed.associateBy { it.id }
        val hearted = favorites.mapNotNull { byId[it] ?: shadowedById[it] }

        val recentlyAdded = tracks
            .filter { it.addedAtMs != null }
            .sortedByDescending { it.addedAtMs ?: 0L }

        val mostPlayed = playCounts.entries
            .filter { it.value > 0 }
            .sortedByDescending { it.value }
            .mapNotNull { byId[it.key] }
            .take(PLAYED_LIMIT)

        val recentlyPlayed = lastPlayedAtMs.entries
            .filter { it.value > 0 }
            .sortedByDescending { it.value }
            .mapNotNull { byId[it.key] }
            .take(PLAYED_LIMIT)

        return listOf(
            AutoPlaylist(AutoPlaylistKind.FAVORITES, hearted),
            AutoPlaylist(AutoPlaylistKind.RECENTLY_ADDED, recentlyAdded),
            AutoPlaylist(AutoPlaylistKind.MOST_PLAYED, mostPlayed),
            AutoPlaylist(AutoPlaylistKind.RECENTLY_PLAYED, recentlyPlayed),
        ).filter { it.tracks.isNotEmpty() }
    }
}
