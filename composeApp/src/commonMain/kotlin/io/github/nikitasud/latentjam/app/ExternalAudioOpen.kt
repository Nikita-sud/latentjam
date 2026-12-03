/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.rememberUpdatedState
import io.github.nikitasud.latentjam.app.generated.resources.Res
import io.github.nikitasud.latentjam.app.generated.resources.snack_audio_open_failed
import io.github.nikitasud.latentjam.app.generated.resources.snack_audio_open_unavailable
import io.github.nikitasud.latentjam.library.MusicLibrary
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.async
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.jetbrains.compose.resources.StringResource

/** One explicit request from a platform file browser, retained until the library can resolve it. */
data class ExternalAudioRequest(
    val id: String,
    val uri: String,
    /**
     * The listener's choices of music so far ([io.github.nikitasud.latentjam.playback.PlaybackController.userChoiceRevision])
     * when the file was sent. Bound by the request owner, so rebuilding the UI cannot make a superseded request current.
     */
    val userChoiceRevisionAtRequest: Long = 0L,
)

/**
 * The platform owns delivery and URI resolution. Playback uses the library's track identity where the file is in the
 * library, and a temporary track ([isTemporaryTrack]) where it is not.
 */
interface ExternalAudioOpener {
    val pending: StateFlow<ExternalAudioRequest?>
    val active: StateFlow<Boolean>

    suspend fun resolve(
        request: ExternalAudioRequest,
        visibleTracks: List<TrackDescriptor>,
        library: MusicLibrary,
    ): TrackDescriptor?

    /** Claims only the current request, once. A newer request makes an older result obsolete. */
    fun consume(request: ExternalAudioRequest): Boolean
}

/**
 * Playlist files opened from outside, already read while their sender's grant still held. They go
 * to the same import offer as files picked in the app, never to playback. Implemented by the
 * platform openers that can receive files.
 */
internal interface ExternalPlaylistOpener {
    /** The read result of the latest playlist opened from outside; null when none waits. */
    val pendingPlaylist: StateFlow<LocalBackupFileResult<ImportedLocalDocuments>?>

    /** Claims [result] once, so a recomposition or a new UI does not offer the same file twice. */
    fun consumePlaylist(result: LocalBackupFileResult<ImportedLocalDocuments>): Boolean
}

private val PLAYLIST_MIME_TYPES = setOf(
    "audio/x-mpegurl",
    "audio/mpegurl",
    "application/x-mpegurl",
    "application/vnd.apple.mpegurl",
)

/** The non-`audio/` track types the VIEW filter accepts. */
private val TRACK_TYPES = setOf("application/ogg", "application/x-flac", "vnd.android.cursor.item/audio")

/**
 * Whether a file opened from outside is an M3U playlist rather than a track. The audio filter that
 * lets file managers offer LatentJam for music matches `audio/x-mpegurl` too, and a playlist played
 * as a track can only fail. A stated playlist type decides; any other stated audio type means a
 * track; with no useful type the name decides.
 */
internal fun isPlaylistRequest(mimeType: String?, uri: String): Boolean {
    val type = mimeType?.substringBefore(';')?.trim()?.lowercase()?.takeIf { it.isNotEmpty() }
    if (type in PLAYLIST_MIME_TYPES) return true
    if (type != null && type != "audio/*" && (type.startsWith("audio/") || type in TRACK_TYPES)) return false
    val path = uri.substringBefore('#').substringBefore('?').lowercase()
    return path.endsWith(".m3u") || path.endsWith(".m3u8")
}

@Composable
internal fun ExternalAudioOpenEffect(
    opener: ExternalAudioOpener?,
    library: MusicLibrary,
    tracks: List<TrackDescriptor>?,
    playbackReady: Boolean,
    userChoiceRevision: () -> Long,
    onBegin: () -> Unit,
    /** Shows that a file is being opened, for as long as it is left running; cancelled when the open ends. */
    onOpening: suspend () -> Unit,
    onPlay: suspend (TrackDescriptor) -> Unit,
    onUnavailable: (ExternalOpenFailure) -> Unit,
    /** A track was made ready for the file but the listener chose other music first. */
    onNotPlayed: suspend (TrackDescriptor) -> Unit,
) {
    if (opener == null) return
    val request by opener.pending.collectAsState()
    val active by opener.active.collectAsState()
    // The platform owner retains the original selection revision across UI recreation too.
    // Music chosen in the app later wins over this request even if its lookup or its copy finishes last. Pausing,
    // seeking or skipping what still plays meanwhile is no such choice: the file the listener asked for still opens.
    val currentRevision by rememberUpdatedState(userChoiceRevision)
    val currentBegin by rememberUpdatedState(onBegin)
    val currentOpening by rememberUpdatedState(onOpening)
    val currentPlay by rememberUpdatedState(onPlay)
    val currentUnavailable by rememberUpdatedState(onUnavailable)
    val currentNotPlayed by rememberUpdatedState(onNotPlayed)
    LaunchedEffect(opener, request, active, tracks, playbackReady) {
        val selected = request ?: return@LaunchedEffect
        val loaded = tracks ?: return@LaunchedEffect
        if (!active || !playbackReady) return@LaunchedEffect
        // A copy still being made of the file opened before this one serves nobody now.
        temporaryOpenSuperseded(exceptUri = selected.uri)
        currentBegin()
        val stillCurrent = { currentRevision() == selected.userChoiceRevisionAtRequest }
        withOpeningNotice(notice = { currentOpening() }) {
            unlessSuperseded(
                stillCurrent = stillCurrent,
                // The listener chose other music while the file was on its way: the request is spent, its copy is
                // ended, and the notice goes with it. A request that has played already has nothing left to end.
                onSuperseded = { opener.consume(selected).also { spent -> if (spent) temporaryOpenSuperseded(exceptUri = null) } },
            ) {
                openExternalAudio(
                    opener, selected, loaded, library,
                    stillCurrent = stillCurrent,
                    onPlay = { currentPlay(it) },
                    onUnavailable = { currentUnavailable(externalOpenFailure(selected.uri)) },
                    onNotPlayed = { currentNotPlayed(it) },
                )
            }
        }
    }
}

/**
 * Runs [work] for as long as [stillCurrent] holds, asked every [pollMs]. Once it does not, [onSuperseded] says whether
 * the work is to be ended (true) or has gone too far to end (false); either way nothing more is asked. Null when the
 * work was ended.
 */
internal suspend fun <T> unlessSuperseded(
    stillCurrent: () -> Boolean,
    pollMs: Long = SUPERSEDED_POLL_MS,
    onSuperseded: () -> Boolean,
    work: suspend () -> T,
): T? = coroutineScope {
    val running = async { work() }
    val watch = launch {
        while (stillCurrent()) delay(pollMs)
        if (onSuperseded()) running.cancel()
    }
    try {
        running.await()
    } catch (cancelled: CancellationException) {
        // The caller's own cancellation goes on up; the watch's is just the end of the work.
        ensureActive()
        null
    } finally {
        watch.cancel()
    }
}

internal const val SUPERSEDED_POLL_MS: Long = 250

/**
 * Runs [work] and, once it has taken longer than [OPENING_NOTICE_DELAY_MS], [notice] beside it, which is cancelled
 * the moment [work] ends, however it ends. A file found in the library resolves at once and shows nothing; a file
 * that has to be copied first can take as long as its size and its sender make it, with the music before it still
 * playing, and the listener is owed a word that something is happening.
 */
internal suspend fun <T> withOpeningNotice(notice: suspend () -> Unit, work: suspend () -> T): T = coroutineScope {
    val shown = launch {
        delay(OPENING_NOTICE_DELAY_MS)
        notice()
    }
    try {
        work()
    } finally {
        shown.cancel()
    }
}

/**
 * What the listener is told when a file from another app did not play. The advice to check music access and refresh
 * the library is true only where the library was the file's one way in.
 */
internal fun externalOpenFailureText(failure: ExternalOpenFailure): StringResource = when (failure) {
    ExternalOpenFailure.NOT_IN_LIBRARY -> Res.string.snack_audio_open_unavailable
    ExternalOpenFailure.NOT_OPENED -> Res.string.snack_audio_open_failed
}

/** Long enough that a file found in the library never flashes a notice; short enough to answer a tap. */
internal const val OPENING_NOTICE_DELAY_MS: Long = 400

/** Resolving is cancellable; once claimed, dispatch survives the pending-flow update or rotation. */
internal suspend fun openExternalAudio(
    opener: ExternalAudioOpener,
    request: ExternalAudioRequest,
    tracks: List<TrackDescriptor>,
    library: MusicLibrary,
    stillCurrent: () -> Boolean = { true },
    onPlay: suspend (TrackDescriptor) -> Unit,
    onUnavailable: () -> Unit,
    onNotPlayed: suspend (TrackDescriptor) -> Unit = {},
) {
    val track = try {
        opener.resolve(request, tracks, library)
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (_: Exception) {
        null
    }
    currentCoroutineContext().ensureActive()
    if (!opener.active.value) return
    val superseded = !stillCurrent()
    if (!opener.consume(request)) return
    if (superseded) {
        if (track != null) withContext(NonCancellable) { onNotPlayed(track) }
        return
    }
    if (track == null) {
        onUnavailable()
        return
    }
    withContext(NonCancellable) {
        try {
            onPlay(track)
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            onUnavailable()
        }
    }
}
