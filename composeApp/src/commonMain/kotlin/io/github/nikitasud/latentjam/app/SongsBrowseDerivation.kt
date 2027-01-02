/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.library.LibraryCatalog
import io.github.nikitasud.latentjam.library.SongSort
import io.github.nikitasud.latentjam.library.SongSorting
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import io.github.nikitasud.latentjam.smart.associateById
import io.github.nikitasud.latentjam.smart.idList
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

/** Prepared once with the catalog. Changing the sort or playing track doesn't rebuild either lookup. */
internal class CatalogIndex(private val source: LibraryCatalog, private val order: GroupSortOrders) {
    val ids = source.songs.idList()
    val byId = source.songs.associateById()
    private val prepared = GroupBrowse(source.inGroupOrder(order))

    /** The worker already handled the initial sort. A later direction change affects only its rail. */
    fun groups(requested: GroupSortOrders): GroupBrowse =
        if (requested == order) prepared else GroupBrowse(source.inGroupOrder(requested), prepared)
}

/** Retain the names and bucket boundaries together, even while the pager drops the list. */
internal class GroupRail(val names: List<String?>) {
    val index = railIndexOf(names)
}

internal class GroupBrowse(val catalog: LibraryCatalog, previous: GroupBrowse? = null) {
    val artists: GroupRail = previous?.artists?.takeIf { previous.catalog.artists === catalog.artists }
        ?: GroupRail(catalog.artists.map { it.name })
    val genres: GroupRail = previous?.genres?.takeIf { previous.catalog.genres === catalog.genres }
        ?: GroupRail(catalog.genres.map { it.name })
    val folders: GroupRail = previous?.folders?.takeIf { previous.catalog.folders === catalog.folders }
        ?: GroupRail(catalog.folders.map { it.name })
}

/** Progress reports for an indexing pass share its immutable IDs. Compare only on a new snapshot. */
internal class LibraryIdMatch(private val expected: List<TrackId>) {
    private var previous: List<TrackId>? = null
    private var matches = false

    fun accepts(ids: List<TrackId>): Boolean {
        if (previous !== ids) {
            matches = ids == expected
            previous = ids
        }
        return matches
    }
}

/** One publication owns the rows, queue and rail; a pending sort never mixes their orders. */
internal class SongsBrowseDerivation private constructor(
    val source: List<TrackDescriptor>,
    val choice: SortChoice<SongSort>,
    val indexed: List<IndexedSection>,
    val displayOrder: List<TrackDescriptor>,
    val indexEnabled: Boolean,
    val emittedTracks: List<TrackDescriptor?>,
) {
    val sectionStarts: List<Int> = indexed.map { it.emitStartIndex }
    val sectionBuckets: List<String> = indexed.map { it.bucket }

    companion object {
        /** Call off Main. Catalog hydration uses this in its existing background transaction. */
        fun of(songs: List<TrackDescriptor>, choice: SortChoice<SongSort>): SongsBrowseDerivation {
            val sections = SongSorting.sections(songs, choice.sort, choice.direction)
            val headers = (choice.sort == SongSort.TITLE || choice.sort == SongSort.ARTIST) && sections.size > 1
            val indexed = ArrayList<IndexedSection>(sections.size)
            val order = ArrayList<TrackDescriptor>(songs.size)
            val emitted = ArrayList<TrackDescriptor?>(songs.size + if (headers) sections.size else 0)
            for (section in sections) {
                indexed += IndexedSection(section.bucket, section.tracks, emitted.size, order.size)
                if (headers) emitted += null
                emitted.addAll(section.tracks)
                order.addAll(section.tracks)
            }
            return SongsBrowseDerivation(songs, choice, indexed, order, headers, emitted)
        }
    }
}

/**
 * [songs] in the order the Tracks tab shows them; as they are while the tab has no order for this list yet (it is
 * still being sorted, or belongs to the library before a rescan).
 */
internal fun SongsBrowseDerivation?.shownOrderOf(songs: List<TrackDescriptor>): List<TrackDescriptor> =
    this?.takeIf { it.source === songs }?.displayOrder ?: songs

// Sorting itself is synchronous. A rapid series of choices must not run several abandoned
// whole-library sorts at once on Dispatchers.Default; cancelled waiters never enter the work.
private val songsBrowsePreparation = Mutex()

/** withContext's return is cancellable: superseded choices cannot publish a stale result. */
internal suspend fun prepareSongsBrowse(
    songs: List<TrackDescriptor>,
    choice: SortChoice<SongSort>,
    dispatcher: CoroutineDispatcher = Dispatchers.Default,
): SongsBrowseDerivation = withContext(dispatcher) {
    songsBrowsePreparation.withLock {
        currentCoroutineContext().ensureActive()
        SongsBrowseDerivation.of(songs, choice)
    }
}

internal data class IndexedSection(
    val bucket: String,
    val tracks: List<TrackDescriptor>,
    /** Header position if shown, otherwise the first row's position. */
    val emitStartIndex: Int,
    val firstTrackGlobalIndex: Int,
)
