/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.library.AutoPlaylist
import io.github.nikitasud.latentjam.library.AutoPlaylistKind
import io.github.nikitasud.latentjam.library.Playlist
import io.github.nikitasud.latentjam.library.PlaylistSort
import io.github.nikitasud.latentjam.library.PlaylistSorting
import io.github.nikitasud.latentjam.library.SongSortDirection
import io.github.nikitasud.latentjam.library.defaultDirection
import io.github.nikitasud.latentjam.library.hasDirection
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId

/** Manual order and addition chronology are stored independently. */
internal val PLAYLIST_TRACK_SORTS: List<PlaylistSort> = PlaylistSort.entries

/** Favorites have no order of their own beyond when each heart was given, so no Custom order. */
internal val FAVORITES_TRACK_SORTS: List<PlaylistSort> = PlaylistSort.entries.filter { it != PlaylistSort.CUSTOM }

internal val DEFAULT_PLAYLIST_TRACK_SORT: SortChoice<PlaylistSort> =
    SortChoice(PlaylistSort.CUSTOM, PlaylistSort.CUSTOM.defaultDirection)

/** What Favorites have always shown: the newest heart on top. */
internal val DEFAULT_FAVORITES_TRACK_SORT: SortChoice<PlaylistSort> =
    SortChoice(PlaylistSort.RECENT, SongSortDirection.DESCENDING)

/** The route Favorites open under, from the Playlists tab and from "Playing from" alike. */
internal val FAVORITES_ROUTE_ID: String = "auto:${AutoPlaylistKind.FAVORITES.name}"

/**
 * How each user playlist's page and Favorites order their tracks. A view of the stored order only:
 * a playlist keeps its own order whatever its page shows, so Custom order always brings it back.
 *
 * A local backup carries them among its settings as one more key of the look record, as the desktop does.
 */
data class PlaylistSortOrders(
    val favorites: SortChoice<PlaylistSort> = DEFAULT_FAVORITES_TRACK_SORT,
    /** Playlist id to its order. A playlist in Custom order has no entry. */
    val playlists: Map<String, SortChoice<PlaylistSort>> = emptyMap(),
) {
    fun forPlaylist(id: String): SortChoice<PlaylistSort> =
        playlists[id]?.normalizedForPlaylist() ?: DEFAULT_PLAYLIST_TRACK_SORT

    fun withPlaylist(id: String, choice: SortChoice<PlaylistSort>): PlaylistSortOrders {
        val normalized = choice.normalizedForPlaylist()
        return copy(
            playlists = if (normalized == DEFAULT_PLAYLIST_TRACK_SORT) {
                playlists - id
            } else {
                playlists + (id to normalized)
            },
        )
    }

    /** Ignores Custom order, which Favorites do not offer. */
    fun withFavorites(choice: SortChoice<PlaylistSort>): PlaylistSortOrders =
        if (choice.sort in FAVORITES_TRACK_SORTS) copy(favorites = choice.normalized()) else this

    /** Forgets the orders of playlists that no longer exist, so a deleted playlist leaves nothing behind. */
    fun retainingPlaylists(ids: Collection<String>): PlaylistSortOrders {
        if (playlists.isEmpty()) return this
        val live = ids.toHashSet()
        val retained = playlists.filterKeys(live::contains)
        return if (retained.size == playlists.size) this else copy(playlists = retained)
    }
}

private fun SortChoice<PlaylistSort>.normalizedForPlaylist(): SortChoice<PlaylistSort> = normalized()

internal fun PlaylistSortOrders.normalized(): PlaylistSortOrders = copy(
    playlists = playlists.mapValues { (_, choice) -> choice.normalizedForPlaylist() }
        .filterValues { it != DEFAULT_PLAYLIST_TRACK_SORT },
)

/**
 * These with the orders [file] has for the playlists, and Favorites, that are in their default order here: what a
 * restore leaves when it merges.
 */
internal fun PlaylistSortOrders.mergedWith(file: PlaylistSortOrders): PlaylistSortOrders = PlaylistSortOrders(
    favorites = if (favorites == DEFAULT_FAVORITES_TRACK_SORT) file.favorites else favorites,
    playlists = file.playlists + playlists,
)

/** Custom order runs one way; storing a direction for it would only make equal choices unequal. */
private fun SortChoice<PlaylistSort>.normalized(): SortChoice<PlaylistSort> =
    if (sort.hasDirection) this else SortChoice(sort, sort.defaultDirection)

/**
 * `LJPS1|<favorites>|` then `<length>:<id>=<field>:<direction>;` per playlist. Ids are opaque, so each
 * is length-prefixed rather than escaped. With [maxBytes], as many playlists as fit in that much UTF-8.
 */
internal fun encodePlaylistSortOrders(value: PlaylistSortOrders, maxBytes: Int = Int.MAX_VALUE): String = buildString {
    append(PLAYLIST_SORT_ORDERS_PREFIX)
    append(encodeSortChoice(value.favorites))
    append('|')
    // ASCII up to here: as many bytes as characters.
    var bytes = length
    for ((id, choice) in value.normalized().playlists.entries.sortedBy { it.key }) {
        val entry = "${id.length}:$id=${encodeSortChoice(choice)};"
        bytes += entry.encodeToByteArray().size
        if (bytes > maxBytes) break
        append(entry)
    }
}

/**
 * A damaged value reads as the defaults: an order is never worth failing a launch over. A field a
 * later build added (or one Favorites do not offer) drops just that page back to its default.
 */
internal fun playlistSortOrdersFromPersisted(value: String?): PlaylistSortOrders =
    value?.let(::readPlaylistSortOrders) ?: PlaylistSortOrders()

/** [playlistSortOrdersFromPersisted], with a damaged value told apart: null. */
internal fun readPlaylistSortOrders(value: String): PlaylistSortOrders? {
    if (value.length > MAX_PLAYLIST_SORT_ORDERS_CHARS) return null
    if (!value.startsWith(PLAYLIST_SORT_ORDERS_PREFIX)) return null
    var offset = PLAYLIST_SORT_ORDERS_PREFIX.length
    val favoritesEnd = value.indexOf('|', offset).takeIf { it >= 0 } ?: return null
    val favorites = decodeSortChoice(
        value.substring(offset, favoritesEnd),
        FAVORITES_TRACK_SORTS,
        DEFAULT_FAVORITES_TRACK_SORT,
    ) { it.defaultDirection }
    offset = favoritesEnd + 1
    val playlists = LinkedHashMap<String, SortChoice<PlaylistSort>>()
    while (offset < value.length) {
        val colon = value.indexOf(':', offset).takeIf { it >= 0 } ?: return null
        val length = value.substring(offset, colon).toIntOrNull()?.takeIf { it >= 0 }
            ?: return null
        val idStart = colon + 1
        if (length > value.length - idStart) return null
        val id = value.substring(idStart, idStart + length)
        if (value.getOrNull(idStart + length) != '=') return null
        val end = value.indexOf(';', idStart + length).takeIf { it >= 0 } ?: return null
        val encoded = value.substring(idStart + length + 1, end)
        offset = end + 1
        if (playlists.size >= MAX_PLAYLIST_SORT_ENTRIES) return null
        val choice = decodeSortChoice(encoded, PLAYLIST_TRACK_SORTS, DEFAULT_PLAYLIST_TRACK_SORT) { it.defaultDirection }
        if (id.isNotEmpty() && choice != DEFAULT_PLAYLIST_TRACK_SORT) playlists[id] = choice.normalized()
    }
    return PlaylistSortOrders(favorites, playlists)
}

private const val PLAYLIST_SORT_ORDERS_PREFIX = "LJPS1|"
private const val MAX_PLAYLIST_SORT_ENTRIES = 10_000
private const val MAX_PLAYLIST_SORT_ORDERS_CHARS = 1_000_000

/** The order this page's tracks are chosen in; null for a page with no order to choose. */
internal fun CollectionSelection.trackSortChoice(orders: PlaylistSortOrders): SortChoice<PlaylistSort>? = when {
    playlistId != null -> orders.forPlaylist(playlistId)
    routeId == FAVORITES_ROUTE_ID -> orders.favorites
    else -> null
}

/** The orders this page offers; meaningful only where [trackSortChoice] is not null. */
internal fun CollectionSelection.trackSortOptions(): List<PlaylistSort> =
    if (playlistId != null) PLAYLIST_TRACK_SORTS else FAVORITES_TRACK_SORTS

/**
 * The durable base for the chosen view: manual order, addition chronology (oldest first), or
 * Favorites newest first. Null for any other page, and while the store's order is not known.
 */
internal fun CollectionSelection.storedTrackOrder(
    playlists: List<Playlist>,
    autoPlaylists: List<AutoPlaylist>,
    orders: PlaylistSortOrders = PlaylistSortOrders(),
): List<TrackId>? = when {
    playlistId != null -> playlists.firstOrNull { it.id == playlistId }?.let { playlist ->
        playlist.baseTrackOrder(orders.forPlaylist(playlist.id).sort).map(::TrackId)
    }
    routeId == FAVORITES_ROUTE_ID ->
        autoPlaylists.firstOrNull { it.kind == AutoPlaylistKind.FAVORITES }?.tracks?.map(TrackDescriptor::id)
    else -> null
}

/**
 * This page in its chosen order. Every way a playlist or Favorites page is opened or refreshed goes
 * through here, and play, shuffle, SMART, the selection's play order and the queue's source all read
 * [CollectionSelection.tracks]: what is played is always what is shown.
 *
 * [storedOrder] is the store's order (see [storedTrackOrder]), from which Custom order and Recently
 * added are read: a page shown A–Z no longer knows it. Tracks it does not name keep their place
 * after the rest. The same instance comes back when nothing changes.
 */
internal fun CollectionSelection.inChosenOrder(
    orders: PlaylistSortOrders,
    playlists: List<Playlist>,
    autoPlaylists: List<AutoPlaylist>,
    /** Each track's listens, for the Plays order. */
    plays: Map<TrackId, Int> = emptyMap(),
): CollectionSelection = inChosenOrder(orders, storedTrackOrder(playlists, autoPlaylists, orders), plays)

internal fun CollectionSelection.inChosenOrder(
    orders: PlaylistSortOrders,
    storedOrder: List<TrackId>?,
    plays: Map<TrackId, Int> = emptyMap(),
): CollectionSelection {
    val choice = trackSortChoice(orders) ?: return this
    // A playlist or Favorites page is one flat list; sections would need re-sorting each of them.
    if (sections != null) return this
    val stored = inStoredOrder(tracks, storedOrder)
    val sorted = PlaylistSorting.sort(
        stored = stored,
        sort = choice.sort,
        direction = choice.direction,
        storedNewestFirst = playlistId == null,
        plays = { plays[it] ?: 0 },
    )
    val unchanged = sorted.size == tracks.size && sorted.indices.all { sorted[it] === tracks[it] }
    // Only an A–Z title order gets the letter rail, the rule every other track list follows.
    val rail = if (choice.sort == PlaylistSort.TITLE) trackRailModeFor(sorted) else CollectionRailMode.NONE
    if (unchanged && rail == railMode && choice == trackSort) return this
    return copy(tracks = if (unchanged) tracks else sorted, railMode = rail, trackSort = choice)
}

/** [tracks] rearranged into [storedOrder]; a stable sort, so tracks it does not name keep their order, last. */
private fun inStoredOrder(tracks: List<TrackDescriptor>, storedOrder: List<TrackId>?): List<TrackDescriptor> {
    if (storedOrder == null) return tracks
    // Consume occurrences, not just ids: A, B, A must never turn into A, A, B.
    val positions = tracks.withIndex().groupBy({ it.value.id }, { it.index })
        .mapValues { (_, indices) -> ArrayDeque(indices) }
    val used = BooleanArray(tracks.size)
    return buildList(tracks.size) {
        storedOrder.forEach { id ->
            positions[id]?.removeFirstOrNull()?.let { index ->
                add(tracks[index])
                used[index] = true
            }
        }
        tracks.forEachIndexed { index, track -> if (!used[index]) add(track) }
    }
}

/** These orders with [choice] for the page [selection] shows; null for a page with no order to choose. */
internal fun PlaylistSortOrders.choosing(
    selection: CollectionSelection,
    choice: SortChoice<PlaylistSort>,
): PlaylistSortOrders? = when {
    selection.playlistId != null -> withPlaylist(selection.playlistId, choice)
    selection.routeId == FAVORITES_ROUTE_ID -> withFavorites(choice)
    else -> null
}

/** Remembers [choice] for the page [selection] shows; false for a page with no order to choose. */
internal fun AppSettings.chooseTrackSort(selection: CollectionSelection, choice: SortChoice<PlaylistSort>): Boolean {
    val current = playlistSortOrders.value
    val updated = current.choosing(selection, choice) ?: return false
    if (updated != current) setPlaylistSortOrders(updated)
    return true
}

/**
 * These orders without those of playlists missing from [complete], the store's whole list. Null, a
 * list not known to be whole (a read failed), keeps every order: the same instance comes back.
 */
internal fun PlaylistSortOrders.forgettingDeletedPlaylists(complete: List<Playlist>?): PlaylistSortOrders =
    if (complete == null) this else retainingPlaylists(complete.map(Playlist::id))

/** Drops the orders of deleted playlists; see [forgettingDeletedPlaylists]. */
internal fun AppSettings.forgetDeletedPlaylistOrders(complete: List<Playlist>?) {
    val current = playlistSortOrders.value
    val retained = current.forgettingDeletedPlaylists(complete)
    if (retained !== current) setPlaylistSortOrders(retained)
}

/** Whether the Favorites page is sorted by plays, an order a listen changes. */
internal val PlaylistSortOrders.favoritesByPlays: Boolean
    get() = favorites.sort == PlaylistSort.PLAYS

/** A playlist's tracks in the order its page shows them, for queues built away from that page. */
internal fun Playlist.tracksInChosenOrder(
    resolved: List<TrackDescriptor>,
    orders: PlaylistSortOrders,
    plays: Map<TrackId, Int> = emptyMap(),
): List<TrackDescriptor> {
    val choice = orders.forPlaylist(id)
    val stored = inStoredOrder(resolved, baseTrackOrder(choice.sort).map(::TrackId))
    return PlaylistSorting.sort(stored, choice.sort, choice.direction, storedNewestFirst = false) { plays[it] ?: 0 }
}

private fun Playlist.baseTrackOrder(sort: PlaylistSort): List<String> =
    if (sort == PlaylistSort.RECENT) addedTrackIds else trackIds
