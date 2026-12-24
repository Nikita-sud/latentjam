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
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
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

/**
 * The temporary track [track] has started playing: the copies kept of the files opened before it are let go. Called
 * only then, so a file whose open was dropped on the way (the listener chose other music, the app went away) never
 * costs the track still playing its file.
 */
internal expect suspend fun temporaryTrackStarted(track: TrackDescriptor)

/**
 * The file [exceptUri] is the one being opened now, or with null none is: a copy still being made of any other file
 * serves nobody and is ended.
 */
internal expect fun temporaryOpenSuperseded(exceptUri: String?)

/** The temporary track [track] was made ready but will not be played (the listener chose other music): its copy goes. */
internal expect suspend fun temporaryTrackNotPlayed(track: TrackDescriptor)

/**
 * Once per launch, when the saved session is known: the copies kept of files opened in an earlier run that neither
 * that session nor the player names ([named], temporary track ids) are let go.
 */
internal expect suspend fun temporaryCopiesAtLaunch(named: Set<String>)

/** The ids of the temporary tracks the saved session [saved] and the player's state [now] name. */
internal fun namedTemporaryTracks(saved: ResumePlayback?, now: NowPlaying): Set<String> = buildSet {
    if (saved != null) {
        (sequenceOf(saved.trackId) + saved.queueTrackIds + saved.sourceQueueTrackIds).filterTo(this, ::isTemporaryTrackId)
    }
    (sequenceOf(now.track?.id?.value) + now.queue.map { it.id.value } + now.sourceQueue.map { it.id.value })
        .filterNotNull()
        .filterTo(this, ::isTemporaryTrackId)
}

/**
 * No temporary track is left in the player's queue: the copies kept of such files are let go, so a large file does
 * not stay in the app's cache after the music has moved on.
 */
internal expect suspend fun temporaryTracksLeftTheQueue()

/** Whether the player still holds a temporary track anywhere: playing, queued, or in the queue SMART was started on. */
internal fun holdsTemporaryTrack(now: NowPlaying): Boolean =
    isTemporaryTrack(now.track) || now.queue.any { it.id.isTemporary } || now.sourceQueue.any { it.id.isTemporary }

/**
 * Calls [release] when the last temporary track has left the player ([states] going from holding one to holding
 * none) and stayed away for [settleMs], and once more [againAfterMs] later: the first call spares a copy kept a
 * moment ago, which may be of a file about to play, and the second takes it when it was not. A temporary track that
 * is back before either call cancels it, so a player that reports an empty queue for a moment (while it rebuilds
 * one, or reconnects) costs the track nothing. A player that never held one calls nothing: at launch the queue is
 * empty until the saved session is put back, and the copy that session needs must still be there then.
 */
internal suspend fun releaseTemporaryCopiesWhenUnused(
    states: Flow<NowPlaying>,
    settleMs: Long = TEMPORARY_COPY_SETTLE_MS,
    againAfterMs: Long = TEMPORARY_COPY_SECOND_RELEASE_MS,
    release: suspend () -> Unit,
) {
    var held = false
    states.map(::holdsTemporaryTrack).distinctUntilChanged().collectLatest { holds ->
        val left = held && !holds
        held = holds
        if (left) {
            delay(settleMs)
            release()
            delay(againAfterMs)
            release()
        }
    }
}

internal const val TEMPORARY_COPY_SETTLE_MS: Long = 10_000

/** A copy kept this recently may be of a file that is about to play: a release spares it. */
internal const val TEMPORARY_COPY_FRESH_MS: Long = 60_000

/** Longer than a copy counts as just kept, so the second release takes what the first spared. */
internal const val TEMPORARY_COPY_SECOND_RELEASE_MS: Long = TEMPORARY_COPY_FRESH_MS + 30_000

/**
 * Temporary tracks whose "Add to library" is not offered: those already added (the mark is kept beside the app's copy
 * of the file, so it holds across restarts, and until the library's copy is found deleted at the next opening), those being added right now, and those whose audio type is unknown, which
 * the library could not take.
 */
internal object TemporaryTracksAdded {
    private val added = MutableStateFlow<Set<TrackId>>(emptySet())
    val ids: StateFlow<Set<TrackId>> = added

    fun add(id: TrackId) = added.update { it + id }

    /** The copy failed: the action is offered again. */
    fun remove(id: TrackId) = added.update { it - id }
}

/** Only a provider's file (`content:`) can be read through the sender's grant, and so become a temporary track. */
internal fun isProviderFile(uri: String): Boolean = uri.startsWith("content:")

/** Why a file opened from another app did not play, for the words the listener is told. */
internal enum class ExternalOpenFailure {
    /** A bare file path that matches no library track: only music access and a library refresh can help. */
    NOT_IN_LIBRARY,

    /** A provider's file that matched no library track and could not be copied or read as audio either. */
    NOT_OPENED,
}

internal fun externalOpenFailure(uri: String): ExternalOpenFailure =
    if (isProviderFile(uri)) ExternalOpenFailure.NOT_OPENED else ExternalOpenFailure.NOT_IN_LIBRARY
