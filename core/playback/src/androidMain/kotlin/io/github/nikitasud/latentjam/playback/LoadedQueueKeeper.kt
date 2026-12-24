/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import androidx.media3.common.C
import androidx.media3.common.ForwardingPlayer
import androidx.media3.common.MediaItem
import androidx.media3.common.Player
import androidx.media3.session.MediaSession
import io.github.nikitasud.latentjam.smart.TrackId

/**
 * The answer to a set request that should play the queue already loaded, as it stands; see
 * [LoadedQueueKeeper]. It has no audio, so it must never reach ExoPlayer.
 */
internal val KeepLoadedQueue: MediaItem =
    MediaItem.Builder().setMediaId("latentjam:keep-loaded-queue").build()

/** The answer to a request that the queue already loaded be played as it stands. */
internal fun loadedQueueAsItStands(): MediaSession.MediaItemsWithStartPosition =
    MediaSession.MediaItemsWithStartPosition(listOf(KeepLoadedQueue), C.INDEX_UNSET, C.TIME_UNSET)

/**
 * One for the process: the app's controller records the rows, and the service asks for them when a headset or a car
 * starts the saved queue ([resumptionToInstall]). Main thread only.
 */
internal val AndroidRowsAwaitingRestore: RowsAwaitingRestore = RowsAwaitingRestore()

/**
 * What a play press on an empty player installs once the saved queue was read: [saved], unless the player holds
 * [loadedRows] by then; null leaves it as it is. Media3 installs the answer whatever happened meanwhile, so a song
 * tapped while the saved queue was being read was replaced by it. Rows that were only queued by hand ([waiting], all
 * that was put there) are no such choice: kept as they were, they replaced the saved queue for good. They join it.
 */
internal fun resumptionToInstall(saved: MediaPlaybackResume, loadedRows: Int, waiting: List<HandQueuedRow>): MediaPlaybackResume? =
    when {
        loadedRows == 0 -> saved
        waiting.isEmpty() -> null
        else -> saved.withHandQueued(waiting)
    }

private fun MediaPlaybackResume.withHandQueued(queued: List<HandQueuedRow>): MediaPlaybackResume {
    val ids = queued.mapTo(HashSet()) { it.track.id }
    return MediaPlaybackResume(
        tracks = tracks.withHandQueued(startIndex, queued) { it },
        startIndex = startIndex,
        positionMs = positionMs,
        shuffleMode = shuffleMode,
        sourceTracks = sourceTracks?.let { sourceWithHandQueued(it, tracks.getOrNull(startIndex)?.id, queued) },
        // The listener's own rows now, whatever SMART had made of the same tracks.
        smartContinuationIds = smartContinuationIds - ids,
        smartPlanPositions = smartPlanPositions - ids,
        handQueuedIds = ids,
    )
}

/**
 * Whether a controller that shows [shownIds], which are not this queue's rows, still shows the queue this one
 * replaces, so that this one is on its way to it. That queue began with a row the listener queued by hand into the
 * empty player; SMART may have added its own rows behind it at once, so the first row tells.
 *
 * The wait has an end: once any other queue is in the service's player, also one that begins with the same song, the
 * service withdraws this one ([PlaybackService]).
 */
internal fun MediaPlaybackResume.isStillOnItsWay(shownIds: List<String>): Boolean =
    shownIds.isNotEmpty() && TrackId(shownIds.first()) in handQueuedIds

/**
 * The session's player, which takes a set of [KeepLoadedQueue] as a request to leave its queue
 * alone.
 *
 * Media3 installs whatever the session callback resolves a set request to, and only then prepares
 * the player if it must, restarts a track that ended and plays when the controller asked it to.
 * Installed again, the loaded queue would restart the playing track from an empty buffer and draw a
 * new shuffle order, so a request for it resolves to the stand-in, which stops here whichever
 * setter Media3 uses. Media3's prepare and play then act on the queue as it was.
 */
internal open class LoadedQueueKeeper(player: Player) : ForwardingPlayer(player) {

    override fun setMediaItem(mediaItem: MediaItem) {
        if (mediaItem !== KeepLoadedQueue) {
            onReplaceQueue()
            super.setMediaItem(mediaItem)
        }
    }

    override fun setMediaItem(mediaItem: MediaItem, resetPosition: Boolean) {
        if (mediaItem !== KeepLoadedQueue) {
            onReplaceQueue()
            super.setMediaItem(mediaItem, resetPosition)
        }
    }

    override fun setMediaItem(mediaItem: MediaItem, startPositionMs: Long) {
        if (mediaItem !== KeepLoadedQueue) {
            onReplaceQueue()
            super.setMediaItem(mediaItem, startPositionMs)
        }
    }

    override fun setMediaItems(mediaItems: List<MediaItem>) {
        if (!mediaItems.keepsLoadedQueue()) {
            onReplaceQueue()
            super.setMediaItems(mediaItems)
        }
    }

    override fun setMediaItems(mediaItems: List<MediaItem>, resetPosition: Boolean) {
        if (!mediaItems.keepsLoadedQueue()) {
            onReplaceQueue()
            super.setMediaItems(mediaItems, resetPosition)
        }
    }

    override fun setMediaItems(
        mediaItems: List<MediaItem>,
        startIndex: Int,
        startPositionMs: Long,
    ) {
        if (!mediaItems.keepsLoadedQueue()) {
            onReplaceQueue()
            super.setMediaItems(mediaItems, startIndex, startPositionMs)
        }
    }

    /** A real queue is about to replace the loaded one; never called for [KeepLoadedQueue]. */
    protected open fun onReplaceQueue() {}

    private fun List<MediaItem>.keepsLoadedQueue(): Boolean = singleOrNull() === KeepLoadedQueue
}
