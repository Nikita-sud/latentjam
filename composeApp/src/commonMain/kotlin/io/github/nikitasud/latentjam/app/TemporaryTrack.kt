/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.playback.NowPlaying
import io.github.nikitasud.latentjam.playback.isTemporary
import io.github.nikitasud.latentjam.playback.isTemporaryTrackId
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update

/*
 * A temporary track is a file another app opened in LatentJam that matches no library track
 * ([io.github.nikitasud.latentjam.playback.TEMPORARY_TRACK_ID_PREFIX]). It plays from the app's own copy of the file,
 * which holds only the last one opened, and it leaves no trace: the gates below keep it out of the listening history
 * and the saved queue's retention, and give it back to a restart only while that copy still exists.
 */

/** Whether [track] is a temporary track (a file opened from another app that is not in the library). */
internal fun isTemporaryTrack(track: TrackDescriptor?): Boolean = track?.id?.isTemporary == true

/**
 * The player's state as the listening history sees it: a temporary track is no track at all. The current one reads as
 * nothing playing, which ends the listen of the library track before it the way a stop does (and so keeps that
 * listen, which switching the history off would drop), and temporary rows leave the queue. A state with none is
 * handed back as it is.
 */
internal fun withoutTemporaryTracks(now: NowPlaying): NowPlaying {
    val current = isTemporaryTrack(now.track)
    if (!current && now.queue.none { it.id.isTemporary }) return now
    val queue = now.queue.filterNot { it.id.isTemporary }
    if (current) {
        return now.copy(
            track = null,
            isPlaying = false,
            showPauseButton = false,
            positionMs = 0L,
            durationMs = 0L,
            queue = queue,
            queueIndex = -1,
            sourceQueue = now.sourceQueue.filterNot { it.id.isTemporary },
            playbackStart = null,
        )
    }
    // The current row keeps its place among the rows that are left.
    val removedBefore = now.queue.take(now.queueIndex.coerceAtLeast(0)).count { it.id.isTemporary }
    return now.copy(
        queue = queue,
        queueIndex = if (now.queueIndex < 0) now.queueIndex else now.queueIndex - removedBefore,
        sourceQueue = now.sourceQueue.filterNot { it.id.isTemporary },
    )
}

/**
 * [library] with the temporary track the saved session [saved] names, rebuilt by [rebuild] from the app's copy of its
 * file, so a restart resumes it like any other track. [rebuild] answers null once the copy is gone (the system clears
 * an app's cache when it needs room): the library is then handed back as it is and the saved id stays unknown, which
 * every restore already treats as a track that was deleted.
 */
internal suspend fun withSavedTemporaryTrack(
    library: List<TrackDescriptor>,
    saved: ResumePlayback,
    rebuild: suspend (String) -> TrackDescriptor?,
): List<TrackDescriptor> {
    val wanted = (sequenceOf(saved.trackId) + saved.queueTrackIds + saved.sourceQueueTrackIds)
        .filter(::isTemporaryTrackId)
        .distinct()
        .toList()
    if (wanted.isEmpty()) return library
    val known = library.mapTo(HashSet()) { it.id.value }
    val rebuilt = wanted.filter { it !in known }.mapNotNull { id -> rebuild(id)?.takeIf { it.id.value == id } }
    return if (rebuilt.isEmpty()) library else library + rebuilt
}

/**
 * The temporary track of the saved session as the app's copy of its file describes it; null when the copy is gone or
 * names another file (only the last file opened is kept). Always null where no app can open files in LatentJam.
 */
internal expect suspend fun savedTemporaryTrack(id: String): TrackDescriptor?

/**
 * Copies the file of the temporary track [track] into the music library and asks for a library scan. False when it
 * could not be copied; nothing is left behind then.
 */
internal expect suspend fun addTemporaryTrackToLibrary(track: TrackDescriptor): Boolean

/** Temporary tracks added to the library during this run, whose "Add to library" is not offered again. */
internal object TemporaryTracksAdded {
    private val added = MutableStateFlow<Set<TrackId>>(emptySet())
    val ids: StateFlow<Set<TrackId>> = added

    fun add(id: TrackId) = added.update { it + id }
}
