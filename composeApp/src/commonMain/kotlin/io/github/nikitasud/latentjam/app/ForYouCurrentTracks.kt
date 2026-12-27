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
 * value and are built again only when what they are chosen from changes, which an edited cover is not, and some time
 * after it. What is on the page and in what order stays; a song that left the library leaves the page at once, as
 * nothing could play it. With no library at all ([byId] is empty) the page is as it was built.
 */
internal fun ForYouPage.withCurrentTracks(byId: Map<TrackId, TrackDescriptor>): ForYouPage = if (byId.isEmpty()) this else copy(
    hero = hero?.let { hero -> byId[hero.track.id]?.let { hero.copy(track = it) } },
    sections = sections.map { section -> section.copy(cards = section.cards.mapNotNull { it.withCurrentTracks(byId) }) }
        .filter { it.cards.isNotEmpty() },
    today = today.mapNotNull { byId[it.id] },
)

/**
 * As [ForYouPage.withCurrentTracks], for one card and the collection or mix it stands for; null when nothing of it is
 * left. A cover song that is gone gives its place to the first one left.
 */
internal fun ForYouCard.withCurrentTracks(byId: Map<TrackId, TrackDescriptor>): ForYouCard? {
    val group = collection ?: return byId[track.id]?.let { copy(track = it) }
    val left = group.tracks.mapNotNull { byId[it.id] }
    return copy(
        track = byId[track.id] ?: left.firstOrNull() ?: return null,
        caption = if (caption is ForYouCaption.TrackCount) ForYouCaption.TrackCount(left.size) else caption,
        collection = group.copy(tracks = left),
    ).takeIf { left.isNotEmpty() }
}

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
