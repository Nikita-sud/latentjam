/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import android.net.Uri
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import androidx.media3.common.Player
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId

/**
 * Tag-only updates retain the local configuration, so Media3 need not prepare again. A relocated
 * file retains the app's media ID but must replace the obsolete URI. Generated artwork survives
 * until a real cover replaces it, including when an unreadable album-art URI is unchanged.
 */
internal fun MediaItem.withRefreshedTrack(fresh: TrackDescriptor, coverChanged: Boolean): MediaItem {
    require(mediaId == fresh.id.value)
    val metadata = mediaMetadata.buildUpon()
        .setTitle(fresh.title)
        .setArtist(fresh.artist)
        .setAlbumTitle(fresh.album)
    if (coverChanged) {
        metadata.setArtworkUri(fresh.artworkUri?.let(Uri::parse))
        if (fresh.artworkUri != null) metadata.setArtworkData(null, null)
    }
    val builder = buildUpon().setMediaMetadata(metadata.build())
    fresh.audioUri?.takeIf { it.isNotBlank() && it != localConfiguration?.uri?.toString() }
        ?.let { builder.setUri(it) }
    return builder.build()
}

/**
 * A different URI forces Media3 to replace its source (remove/add), which resets the current
 * item's position even when its media ID is unchanged. Keep the playhead for this one case.
 * [previousAudioUri] comes from the app's queue: a controller may omit local configurations in
 * the session's timeline. Tag-only refreshes and replacements elsewhere must never seek.
 */
internal fun Player.refreshTrackAt(
    index: Int,
    fresh: TrackDescriptor,
    coverChanged: Boolean,
    previousAudioUri: String?,
) {
    val original = getMediaItemAt(index)
    val previousUri = original.localConfiguration?.uri?.toString() ?: previousAudioUri
    val relocated = !fresh.audioUri.isNullOrBlank() && previousUri != null && fresh.audioUri != previousUri
    val resumePosition = if (relocated && index == currentMediaItemIndex) currentPosition.coerceAtLeast(0L) else null
    replaceMediaItem(index, original.withRefreshedTrack(fresh, coverChanged))
    // Replacing the source keeps playWhenReady; restoring it here would overwrite a pause request.
    if (resumePosition != null) seekTo(index, resumePosition)
}

/** Tracks with new tags, covers or addresses ([updates]), and the same tracks as the app held them before. */
internal class QueueRefresh(
    val updates: Map<TrackId, TrackDescriptor>,
    val previous: Map<TrackId, TrackDescriptor?>,
)

/**
 * Refreshes this player's rows of the tracks in [refresh]. The rows are found here, by id: this has to be the service's
 * own player, whose queue is the real one ([AndroidQueueChanges]).
 */
internal fun Player.refreshQueue(
    refresh: QueueRefresh,
    sourceOf: (MediaItem) -> String? = { it.localConfiguration?.uri?.toString() },
) {
    val ids = List(mediaItemCount) { getMediaItemAt(it).mediaId }
    val previousArtworkUris = refresh.previous.mapValues { it.value?.artworkUri }
    val rows = refreshedItems(ids, previousArtworkUris, refresh.updates, refresh.previous).map { (index, coverChanged) ->
        val id = TrackId(ids[index])
        QueueRowRefresh(index, refresh.updates.getValue(id), coverChanged, refresh.previous[id]?.audioUri)
    }
    if (rows.isNotEmpty()) refreshTracksAt(rows, sourceOf)
}

/**
 * Whether this item was queued with another cover than [artworkUri], the one its track has by now. A generated cover
 * is no such one: it stands for a track without a cover, or for the very address that could not be read.
 */
internal fun MediaItem.hasOutdatedCover(
    artworkUri: String?,
    coverOf: (MediaItem) -> String? = { it.mediaMetadata.artworkUri?.toString() },
): Boolean = mediaMetadata.artworkData == null && coverOf(this) != artworkUri

internal fun MediaItem.withCover(artworkUri: String?): MediaItem =
    buildUpon().setMediaMetadata(mediaMetadata.buildUpon().setArtworkUri(artworkUri?.let(Uri::parse)).build()).build()

/**
 * Gives the playing row the cover its track has by now, if it is still track [id] and its cover is outdated
 * ([hasOutdatedCover]). For the service's own player, as [refreshQueue] is.
 */
internal fun Player.renewCurrentRowCover(
    id: String,
    artworkUri: String?,
    coverOf: (MediaItem) -> String? = { it.mediaMetadata.artworkUri?.toString() },
) {
    val index = currentMediaItemIndex
    if (index !in 0 until mediaItemCount) return
    val item = getMediaItemAt(index)
    if (item.mediaId == id && item.hasOutdatedCover(artworkUri, coverOf)) replaceMediaItem(index, item.withCover(artworkUri))
}

/**
 * Gives the playing row the generated cover [artwork], if it is still track [id] and carries no other cover than the
 * unreadable [checkedArtworkUri]: one a tag edit has put there meanwhile is left alone. For the service's own player,
 * as [refreshQueue] is.
 */
internal fun Player.giveCurrentRowCover(id: String, artwork: ByteArray, checkedArtworkUri: String?) {
    val index = currentMediaItemIndex
    if (index !in 0 until mediaItemCount) return
    val item = getMediaItemAt(index)
    if (item.mediaId != id) return
    val itemArtworkUri = item.mediaMetadata.artworkUri?.toString()
    if (itemArtworkUri != null && itemArtworkUri != checkedArtworkUri) return
    val metadata = item.mediaMetadata.buildUpon()
        .setArtworkUri(null)
        .setArtworkData(artwork, MediaMetadata.PICTURE_TYPE_FRONT_COVER)
        .build()
    replaceMediaItem(index, item.buildUpon().setMediaMetadata(metadata).build())
}

/** One queue row to refresh; see [refreshTrackAt] for what each part is for. */
internal class QueueRowRefresh(
    val index: Int,
    val fresh: TrackDescriptor,
    val coverChanged: Boolean,
    val previousAudioUri: String?,
)

/**
 * Refreshes [rows] of the queue in few player commands: each one rebuilds the whole timeline, so one per row held the
 * main thread for seconds when many rows of a long queue were retagged at once.
 *
 * Near rows go in one range together with the unchanged rows between them (see [refreshRanges]), under Media3's rules:
 *  - A range whose every row keeps its address is updated in place: no source, loaded period or shuffle position
 *    changes, in the rows sent unchanged neither. So retagged rows go first, with any relocated row among them still
 *    as it was, and a row whose address the player does not tell ([sourceOf]) is never sent unchanged.
 *  - One relocated row gives every row of its range a new source, at a random place in a shuffled order. Under
 *    shuffle such a range therefore holds relocated rows only; otherwise it leaves out the row loaded ahead.
 *  - The playing row always goes alone, and last: no other row may cost it its source, and one whose own file moved
 *    needs its position back.
 */
internal fun Player.refreshTracksAt(
    rows: List<QueueRowRefresh>,
    sourceOf: (MediaItem) -> String? = { it.localConfiguration?.uri?.toString() },
) {
    val current = currentMediaItemIndex
    val (playing, others) = rows.partition { it.index == current }
    if (others.isNotEmpty()) {
        val items = MutableList(mediaItemCount) { getMediaItemAt(it) }
        val sources = items.map(sourceOf)
        val next = nextMediaItemIndex
        val shuffled = shuffleModeEnabled
        val (retagged, relocated) = others.partition { row ->
            sources[row.index] != null && (row.fresh.audioUri.isNullOrBlank() || row.fresh.audioUri == sources[row.index])
        }
        fun replace(changed: List<QueueRowRefresh>, sentUnchanged: (Int) -> Boolean) {
            for (row in changed) items[row.index] = items[row.index].withRefreshedTrack(row.fresh, row.coverChanged)
            for (range in refreshRanges(changed.map { it.index }, sentUnchanged)) {
                replaceMediaItems(range.first, range.last + 1, items.slice(range))
            }
        }
        replace(retagged) { it != current && sources[it] != null }
        replace(relocated) { !shuffled && it != current && it != next && sources[it] != null }
    }
    for (row in playing) refreshTrackAt(row.index, row.fresh, row.coverChanged, row.previousAudioUri)
}

/** How many ranges [refreshRanges] aims at: past it, sending unchanged rows costs less than one more command. */
private const val REFRESH_RANGES = 16

/**
 * The [changed] rows (ascending) as ranges that cover them all. Neighbours share one; while there are more than
 * [REFRESH_RANGES], the ranges nearest to each other are joined over the rows between them, but only where each of
 * those may be sent unchanged ([sentUnchanged]).
 */
private fun refreshRanges(changed: List<Int>, sentUnchanged: (Int) -> Boolean): List<IntRange> {
    val gaps = changed.zipWithNext { before, after -> after - before - 1 }.filter { it > 0 }.sortedDescending()
    val joined = gaps.getOrElse(REFRESH_RANGES - 1) { 0 }
    val ranges = ArrayList<IntRange>()
    for (index in changed) {
        val last = ranges.lastOrNull()
        if (last != null && index - last.last - 1 <= joined && (last.last + 1 until index).all(sentUnchanged)) {
            ranges[ranges.lastIndex] = last.first..index
        } else {
            ranges += index..index
        }
    }
    return ranges
}

/**
 * Makes Media3 read again the files it has open. A tag save that cannot fit the tag in place writes the whole file
 * anew under the same address, so its audio starts at another byte, while the open source still holds the old
 * layout (an MP4's sample table, an MP3's seek points) and reads on from offsets that are no longer the audio's.
 *
 * Stopping releases what was loaded and keeps everything else: the queue, the shuffle order, the position and
 * whether it plays; preparing loads it anew from the files as they are now. Replacing the item instead would move
 * it to a random place in a shuffled order and pass through position 0 on the way. Nothing is loaded while the
 * player is idle, and one that reached the end of its queue is left there. False when nothing was done.
 */
internal fun Player.readLoadedFilesAgain(): Boolean {
    if (playbackState != Player.STATE_READY && playbackState != Player.STATE_BUFFERING) return false
    stop()
    prepare()
    return true
}

