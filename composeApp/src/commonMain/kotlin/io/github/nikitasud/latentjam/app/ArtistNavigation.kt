/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.library.AlbumGroup
import io.github.nikitasud.latentjam.library.ArtistGroup
import io.github.nikitasud.latentjam.library.LibraryCatalog
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId

/**
 * The row of the library that leads to [id]'s album, artists and place on the Map: its own, or that of the listed
 * copy for a song an import stands in for. Null when the library shows neither (hidden, its folder switched off, a
 * file opened from another app): nothing leads anywhere, and the actions are not offered. [tracksById] are the songs
 * the screens can resolve, [request] is the scan they come from.
 */
internal fun libraryRow(
    id: TrackId,
    tracksById: Map<TrackId, TrackDescriptor>,
    request: AutomaticIndexingRequest?,
): TrackId? {
    val listed = if (request != null && id in request.notShown) request.listedCopies[id] else id
    return listed?.takeIf { it in tracksById && it !in request?.notShown.orEmpty() }
}

/** The album that holds the row [id] of the library ([libraryRow]). */
internal fun albumDestination(id: TrackId?, catalog: LibraryCatalog?): AlbumGroup? =
    catalog?.albums?.firstOrNull { group -> group.tracks.any { it.id == id } }

/**
 * The catalogue already resolves individual credits, semicolons and casing. Follow its track
 * memberships instead of interpreting the display credit ("A feat. B") as one artist's name.
 * Track identity also works when a queued snapshot predates the catalogue's tag enrichment. [id] is a row of the
 * library ([libraryRow]).
 */
internal fun artistDestinations(
    id: TrackId?,
    catalog: LibraryCatalog?,
): List<ArtistGroup> = catalog?.artists.orEmpty().filter { group ->
    group.tracks.any { it.id == id }
}
