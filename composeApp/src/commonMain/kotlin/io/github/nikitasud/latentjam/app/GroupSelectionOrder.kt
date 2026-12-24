/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.library.AlbumSort
import io.github.nikitasud.latentjam.library.ArtistGroup
import io.github.nikitasud.latentjam.library.GenreGroup
import io.github.nikitasud.latentjam.library.SongSort
import io.github.nikitasud.latentjam.library.SongSortDirection
import io.github.nikitasud.latentjam.library.SongSorting
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId

/**
 * The order in which a selection made on the Artists or the Genres tab plays: group by group as the tab lists them,
 * and within a group as its own page does. Each track comes once.
 *
 * A track can be listed under several groups, and only one of them places it. That is a group selected whole before
 * one selected in part: the selected artist's own page decides, not the page of a guest who stands higher on the tab.
 * Of the groups selected whole, one whose every track is in another of them is passed over for the same reason: a
 * guest known from one duet is "selected" together with the artist.
 *
 * Only groups that place a track are sorted, and each once until the lists change: a tap in a selection of thousands
 * sorts the one group it added. Used from the main thread only.
 */
internal class GroupSelectionOrder {
    private var sortedGroups: List<*>? = null
    private var sortedBy: SortChoice<AlbumSort>? = null
    private val pages = HashMap<Int, List<TrackDescriptor>>()

    /** The [selected] tracks of the Artists tab showing [groups], whose pages list albums in [albumOrder]. */
    fun artists(
        groups: List<ArtistGroup>,
        albumOrder: SortChoice<AlbumSort>,
        selected: Set<TrackId>,
    ): List<TrackDescriptor> {
        keepPagesOf(groups, albumOrder)
        return inOrder(groups, selected, { it.tracks }) { artist ->
            // The chapters' titles are not shown here, so the unknown album needs no name.
            artistAlbumSections(artist.tracks, albumOrder, unknownAlbum = "", albumKeys = artist.albumKeysById())
                .flatMap { it.tracks }
        }
    }

    /** The [selected] tracks of the Genres tab showing [groups]. */
    fun genres(groups: List<GenreGroup>, selected: Set<TrackId>): List<TrackDescriptor> {
        keepPagesOf(groups, null)
        return inOrder(groups, selected, { it.tracks }) { genre ->
            SongSorting.sort(genre.tracks, SongSort.TITLE, SongSortDirection.ASCENDING)
        }
    }

    /** The selection ended: nothing of the library is held for it. */
    fun forget() = keepPagesOf(null, null)

    private fun keepPagesOf(groups: List<*>?, albumOrder: SortChoice<AlbumSort>?) {
        if (sortedGroups === groups && sortedBy == albumOrder) return
        sortedGroups = groups
        sortedBy = albumOrder
        pages.clear()
    }

    private fun <G> inOrder(
        groups: List<G>,
        selected: Set<TrackId>,
        tracksOf: (G) -> List<TrackDescriptor>,
        pageOf: (G) -> List<TrackDescriptor>,
    ): List<TrackDescriptor> {
        if (selected.isEmpty()) return emptyList()
        val placedBy = HashMap<TrackId, Int>(selected.size * 2)
        val whole = groups.indices.filter { selected.selectsAllOf(tracksOf(groups[it])) }
        val wholeGroupsOf = HashMap<TrackId, MutableList<Int>>()
        for (index in whole) {
            for (track in tracksOf(groups[index])) wholeGroupsOf.getOrPut(track.id) { ArrayList(1) }.add(index)
        }
        for (index in whole) {
            val tracks = tracksOf(groups[index])
            val withinAnother = wholeGroupsOf.getValue(tracks.first().id).any { other ->
                val size = tracksOf(groups[other]).size
                // Of two groups with the same tracks the first on the tab stays.
                (size > tracks.size || (size == tracks.size && other < index)) &&
                    tracks.all { other in wholeGroupsOf.getValue(it.id) }
            }
            if (withinAnother) continue
            for (track in tracks) if (track.id !in placedBy) placedBy[track.id] = index
        }
        // Tracks of groups that are selected in part: what is left once an artist who shares a track is deselected.
        if (placedBy.size < selected.size) {
            for (index in groups.indices) {
                for (track in tracksOf(groups[index])) {
                    if (track.id in selected && track.id !in placedBy) placedBy[track.id] = index
                }
            }
        }
        val ordered = ArrayList<TrackDescriptor>(placedBy.size)
        for (index in placedBy.values.toSet().sorted()) {
            pages.getOrPut(index) { pageOf(groups[index]) }.filterTo(ordered) { placedBy[it.id] == index }
        }
        return ordered
    }
}
