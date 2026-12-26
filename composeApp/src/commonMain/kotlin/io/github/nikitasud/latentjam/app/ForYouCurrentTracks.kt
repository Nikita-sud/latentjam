/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import io.github.nikitasud.latentjam.smart.cluster.LibraryWorld

/**
 * The page with the library's current descriptor of each track. A page and the worlds behind its mixes hold tracks by
 * value and are built again only when what they are chosen from changes, which an edited cover is not. What is on the
 * page and in what order stays; a track [byId] does not know stays as it was built.
 */
internal fun ForYouPage.withCurrentTracks(byId: Map<TrackId, TrackDescriptor>): ForYouPage = copy(
    hero = hero?.let { it.copy(track = byId[it.track.id] ?: it.track) },
    sections = sections.map { section -> section.copy(cards = section.cards.map { it.withCurrentTracks(byId) }) },
)

/** As [ForYouPage.withCurrentTracks], for one card and the collection or mix it stands for. */
internal fun ForYouCard.withCurrentTracks(byId: Map<TrackId, TrackDescriptor>): ForYouCard = copy(
    track = byId[track.id] ?: track,
    collection = collection?.let { group -> group.copy(tracks = group.tracks.map { byId[it.id] ?: it }) },
)

/**
 * The card without the songs of its collection that left the library since it was built, for a page opened from it: that
 * page lists and counts them. A cover song that is gone gives its place to the first one left, which SMART then starts
 * from. Null when none is left.
 */
internal fun ForYouCard.withoutMissing(byId: Map<TrackId, TrackDescriptor>): ForYouCard? {
    val left = (collection ?: return this).withoutMissing(byId) ?: return null
    return copy(track = byId[track.id] ?: left.tracks.first(), collection = left)
}

/** The collection as the library has its songs now, for what plays or opens it; null when none is left. */
internal fun ForYouCollection.withoutMissing(byId: Map<TrackId, TrackDescriptor>): ForYouCollection? =
    tracks.mapNotNull { byId[it.id] }.takeIf { it.isNotEmpty() }?.let { copy(tracks = it) }

/** The cover of a Map region: its central track's, as the library has it now. */
internal fun LibraryWorld.currentCover(byId: Map<TrackId, TrackDescriptor>): String? =
    (byId[representative.id] ?: representative).artworkUri

/**
 * Keeps the last page resolved, so a recomposition costs two comparisons by reference: comparing the library's map by
 * content, as remember does with a key, walks the whole library whenever a new one was published.
 */
internal class ForYouCurrentTracks {
    private var built: ForYouPage? = null
    private var library: Map<TrackId, TrackDescriptor>? = null
    private var shown = ForYouPage()

    fun of(page: ForYouPage, byId: Map<TrackId, TrackDescriptor>): ForYouPage {
        if (page !== built || byId !== library) {
            shown = page.withCurrentTracks(byId)
            built = page
            library = byId
        }
        return shown
    }
}

/** [page] as it is shown and played; see [withCurrentTracks]. */
@Composable
internal fun rememberCurrentForYou(page: ForYouPage, byId: Map<TrackId, TrackDescriptor>): ForYouPage =
    remember { ForYouCurrentTracks() }.of(page, byId)
