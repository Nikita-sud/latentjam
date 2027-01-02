/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import android.content.Context
import android.net.Uri
import android.os.Build
import android.os.CancellationSignal
import android.os.Process
import android.provider.MediaStore
import android.provider.OpenableColumns
import androidx.lifecycle.SavedStateHandle
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import io.github.nikitasud.latentjam.library.MusicLibrary
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.IOException
import java.util.UUID

/** Small saved metadata survives a permission prompt or process recreation; consumed intents do not. */
internal class AndroidExternalAudioOpener(
    private val handle: SavedStateHandle,
    private val userChoiceRevision: () -> Long = { 0L },
    private val readPlaylist: suspend (String) -> ImportedLocalDocument = {
        error("This opener reads no playlists")
    },
    private val lookup: suspend (String, List<TrackDescriptor>, MusicLibrary) -> TrackDescriptor?,
) : ViewModel(), ExternalAudioOpener, ExternalPlaylistOpener {
    private val pendingRequest = MutableStateFlow(
        handle.get<ArrayList<String>>(PENDING_KEY)?.takeIf { it.size == 2 }?.let {
            // The process owns the counter of the listener's choices. A new process starts from its
            // current counter; Activity recreation keeps this ViewModel and its original baseline.
            ExternalAudioRequest(it[0], it[1], userChoiceRevision())
        },
    )
    override val pending: StateFlow<ExternalAudioRequest?> = pendingRequest
    private val foreground = MutableStateFlow(false)
    override val active: StateFlow<Boolean> = foreground

    fun setActive(active: Boolean) { foreground.value = active }

    // Held in memory only: the text may be large, and a read result needs no second read after a
    // recreation, while the sender's grant may be gone by the time a new process could retry it.
    private val playlistResult = MutableStateFlow<LocalBackupFileResult<ImportedLocalDocuments>?>(null)
    override val pendingPlaylist: StateFlow<LocalBackupFileResult<ImportedLocalDocuments>?> = playlistResult
    private var playlistRead: Job? = null

    override fun consumePlaylist(result: LocalBackupFileResult<ImportedLocalDocuments>): Boolean =
        playlistResult.compareAndSet(result, null)

    fun submit(action: String?, uri: String?, mimeType: String? = null) {
        if (action != "android.intent.action.VIEW" || uri.isNullOrBlank()) return
        if (isPlaylistRequest(mimeType, uri)) {
            // Read now, while the activity that received the grant is alive: a playlist is never
            // played, so it neither replaces a pending track request nor waits for the library.
            playlistRead?.cancel()
            playlistRead = viewModelScope.launch {
                playlistResult.value = try {
                    LocalBackupFileResult.Success(ImportedLocalDocuments(listOf(readPlaylist(uri))))
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (failure: Exception) {
                    LocalBackupFileResult.Failure(failure.message ?: "Could not read the playlist")
                } catch (_: OutOfMemoryError) {
                    LocalBackupFileResult.Failure("Playlist exceeds available memory")
                }
            }
            return
        }
        val request = ExternalAudioRequest(UUID.randomUUID().toString(), uri, userChoiceRevision())
        handle[PENDING_KEY] = arrayListOf(request.id, request.uri)
        pendingRequest.value = request
    }

    override suspend fun resolve(
        request: ExternalAudioRequest,
        visibleTracks: List<TrackDescriptor>,
        library: MusicLibrary,
    ): TrackDescriptor? = lookup(request.uri, visibleTracks, library)

    /** The screen that asked is gone for good, with a file still on its way: nobody is left to play it. */
    override fun onCleared() {
        if (pendingRequest.value != null) temporaryOpenSuperseded(exceptUri = null)
    }

    override fun consume(request: ExternalAudioRequest): Boolean {
        if (pendingRequest.value != request) return false
        handle.remove<ArrayList<String>>(PENDING_KEY)
        pendingRequest.value = null
        return true
    }

    private companion object { const val PENDING_KEY = "external-audio-request" }
}

/**
 * The track a file opened from another app plays as. Its library track first, found by every way the library can
 * name it ([libraryTrackOfExternalAudio]); only when there is none, a temporary track made from a copy of the file
 * itself ([openTemporaryTrack]), while the sender's grant still holds. Null when neither works: the file could not be
 * read, or it is no audio.
 */
internal suspend fun resolveExternalAudio(
    context: Context,
    source: String,
    visibleTracks: List<TrackDescriptor>,
    library: MusicLibrary,
): TrackDescriptor? = libraryTrackOfExternalAudio(context, source, visibleTracks, library)
    ?: openTemporaryTrack(context, source)

/**
 * The visible library track the file is, or null. A hidden track, one in a folder that is switched off and a file the
 * library has not indexed are not found here; the caller then plays the file as a temporary track.
 */
private suspend fun libraryTrackOfExternalAudio(
    context: Context,
    source: String,
    visibleTracks: List<TrackDescriptor>,
    library: MusicLibrary,
): TrackDescriptor? = withContext(Dispatchers.IO) {
    // Uids are handed out in ranges of 100,000 per Android user.
    val target = externalAudioTarget(source, userId = Process.myUid() / 100_000) ?: return@withContext null
    var track = matchExternalAudio(target, visibleTracks)
    if (track == null && Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q && target.scheme == "content") {
        // The platform can translate document aliases to a MediaStore row; a provider failure
        // must not prevent the exact volume/path fallback supported by older Android versions.
        val mediaUri = try {
            answerOf { MediaStore.getMediaUri(context, Uri.parse(source))?.toString() }
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            null
        }
        track = mediaUri?.let(::externalAudioTarget)?.let { matchExternalAudio(it, visibleTracks) }
    }
    if (track == null && target.absolutePath != null) {
        val paths = library.filePaths(visibleTracks.map { it.id })
        track = matchExternalAudio(target, visibleTracks, paths)
    }
    if (track == null && target.scheme == "content") {
        // A file manager's own provider (ZArchiver and the like, issue #45): its URI names no library row, so the
        // file is found by what its bytes are, the name and the size the sender serves, among the visible tracks.
        track = matchForeignAudio(
            facts = foreignAudioFacts(context, source),
            tracks = visibleTracks,
            paths = { ids -> library.filePaths(ids) },
            sizeOf = { candidate -> candidate.audioUri?.let { contentLength(context, it) } },
        )
    }
    val matched = track ?: return@withContext null
    currentCoroutineContext().ensureActive()
    val playable = matched.audioUri ?: return@withContext null
    // A row may still exist after an SD card disappears. Probe the URI playback will actually
    // use, not the sender's temporary grant, before replacing the listener's current queue.
    val readable = try {
        context.contentResolver.openAssetFileDescriptor(Uri.parse(playable), "r")?.use { true } ?: false
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (_: Exception) {
        false
    }
    if (readable) matched else null
}

/** The name and size the sender reports for [source], the size read from its descriptor where no column gives one. */
private suspend fun foreignAudioFacts(context: Context, source: String): ForeignAudioFacts = try {
    answerOf { asked -> foreignAudioFacts(context, source, asked) }
} catch (_: IOException) {
    // The file is not recognised then, and the copy that follows, which has a limit of its own, reports it.
    ForeignAudioFacts(null, null, foreignPathHint(source))
}

/** What a sender answers; an [IOException] when it does not: one on slow or absent storage may never do so. */
private suspend fun <T> answerOf(ask: (CancellationSignal) -> T): T {
    fun now() = System.nanoTime() / 1_000_000
    val asked = CancellationSignal()
    val since = now()
    return withStallWatch(FACTS_LIMIT_MS, FACTS_CHECK_MS, ::now, { since }, asked::cancel) { ask(asked) }
}

private const val FACTS_LIMIT_MS = 15_000L
private const val FACTS_CHECK_MS = 500L

private fun foreignAudioFacts(context: Context, source: String, asked: CancellationSignal): ForeignAudioFacts {
    val uri = Uri.parse(source)
    var name: String? = null
    var size: Long? = null
    try {
        context.contentResolver.query(
            uri, arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE), null, null, null, asked,
        )?.use { cursor ->
            if (cursor.moveToFirst()) {
                val nameIndex = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                val sizeIndex = cursor.getColumnIndex(OpenableColumns.SIZE)
                if (nameIndex >= 0 && !cursor.isNull(nameIndex)) name = cursor.getString(nameIndex)
                if (sizeIndex >= 0 && !cursor.isNull(sizeIndex)) size = cursor.getLong(sizeIndex).takeIf { it > 0 }
            }
        }
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (_: Exception) {
        // Some providers answer no query at all; the descriptor below still tells the size.
    }
    return ForeignAudioFacts(name, size ?: contentLength(context, source, asked), foreignPathHint(source))
}

/** The byte length of [uri] as its provider serves it; null when unknown or unreadable. */
private fun contentLength(context: Context, uri: String, asked: CancellationSignal? = null): Long? = try {
    context.contentResolver.openAssetFileDescriptor(Uri.parse(uri), "r", asked)?.use { descriptor ->
        descriptor.length.takeIf { it > 0 } ?: descriptor.parcelFileDescriptor.statSize.takeIf { it > 0 }
    }
} catch (cancelled: CancellationException) {
    throw cancelled
} catch (_: Exception) {
    null
}
