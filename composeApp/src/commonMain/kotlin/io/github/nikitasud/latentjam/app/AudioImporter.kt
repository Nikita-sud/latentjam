/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.compose.runtime.Composable
import io.github.nikitasud.latentjam.library.MusicLibrary
import io.github.nikitasud.latentjam.smart.TrackId
import io.github.nikitasud.latentjam.smart.text.UnicodeForm
import io.github.nikitasud.latentjam.smart.text.normalizeUnicode
import kotlinx.coroutines.CancellationException

/** Outcome of copying user-selected audio into LatentJam's on-device library. */
internal data class AudioImportResult(
    val imported: Int,
    val skipped: Int,
    val failed: Int,
    /** The library's ids of the files this import placed, and of those it found there already. */
    val importedIds: Set<String> = emptySet(),
    val presentIds: Set<String> = emptySet(),
)

/**
 * Shows the songs of [result] that were removed from LatentJam. On an iPhone a song's id is its path, and a hidden id
 * outlives its file: a song imported under the name of a hidden one was reported and never seen, and so was a hidden
 * song chosen again. The listener has just asked for exactly these files; nothing else is shown.
 *
 * Returns the counts as they are then: a song that was there and hidden came back, so it counts as imported, and one
 * that could not be shown as failed.
 */
internal suspend fun MusicLibrary.showImported(result: AudioImportResult): AudioImportResult {
    // The file system may give a name back with its marks written apart, so both sides are composed.
    fun composed(id: String): String = normalizeUnicode(id, UnicodeForm.NFC)
    val imported = result.importedIds.mapTo(HashSet()) { composed(it) }
    val present = result.presentIds.mapTo(HashSet()) { composed(it) }
    if (imported.isEmpty() && present.isEmpty()) return result
    var hidden = emptyList<TrackId>()
    val shown = try {
        hidden = hiddenTrackIds().filter { id -> composed(id.value).let { it in imported || it in present } }
        if (hidden.isNotEmpty()) unhide(hidden)
        true
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (failure: Throwable) {
        println("Import: could not show the imported songs: $failure")
        false
    }
    val names = hidden.mapTo(HashSet()) { composed(it.value) }
    // One file can be picked twice at once: placed the first time, found the second.
    val wereImported = names.count { it in imported }
    val werePresent = names.size - wereImported
    return if (shown) {
        result.copy(imported = result.imported + werePresent, skipped = result.skipped - werePresent)
    } else {
        result.copy(
            imported = result.imported - wereImported,
            skipped = result.skipped - werePresent,
            failed = result.failed + names.size,
        )
    }
}

/**
 * Shows the song the app has just put into the library at [place] (a `content:` row or a path), where it was removed
 * from LatentJam before. On Android a file with the bytes of a song that is gone gets that song's id back, and a hidden
 * id outlives its file: the song was reported as added and never seen. Only the id that very file has now is shown,
 * and nothing else changes, as when a hidden track is shown in Settings. A file with an id of its own needs nothing.
 */
internal suspend fun MusicLibrary.showAdded(place: String) {
    try {
        val hidden = hiddenTrackIds()
        if (hidden.isEmpty()) return
        // Reading the library is what gives the new row its id.
        val present = allKnownTracks().filter { it.id in hidden }
        val added = if (place.startsWith(CONTENT_SCHEME)) {
            // One row has several addresses (by its volume, or by all of them): its number is the same in each.
            val row = mediaRow(place) ?: return
            present.firstOrNull { it.audioUri?.let(::mediaRow) == row }?.id
        } else {
            filePaths(present.map { it.id }).entries.firstOrNull { it.value == place }?.key
        }
        if (added != null) unhide(added)
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (failure: Throwable) {
        // The file is in the library's folder all the same, and Settings lists the track among the hidden ones.
        println("Library: could not show the added song: ${failure::class.simpleName}")
    }
}

private const val CONTENT_SCHEME = "content:"

private fun mediaRow(uri: String): Long? =
    uri.takeIf { it.startsWith(CONTENT_SCHEME) }?.substringAfterLast('/')?.toLongOrNull()

/** Android already discovers shared audio through MediaStore; iOS needs a Files picker. */
internal expect val audioImportAvailable: Boolean

/**
 * Returns a stable launcher for the platform's audio-file picker.
 *
 * Imported files remain on the device. iOS copies them into LatentJam's user-visible Documents
 * folder so playback, tag reading, and waveform embeddings do not depend on a temporary security
 * grant from another Files provider.
 */
@Composable
internal expect fun rememberAudioImporter(
    onResult: (AudioImportResult) -> Unit,
): () -> Unit

/**
 * Whether the absolute [path] names something inside [directory], compared by whole path components: `/tmp-old/a` is
 * not inside `/tmp`, and the directory is not inside itself. The iOS importer asks this before it removes a picked
 * file, which it may only do with the private copy the system's picker left in the app's temporary directory; any
 * doubt (a missing path, the root directory, a `..` on the way) is a no.
 */
internal fun isInsideDirectory(path: String?, directory: String?): Boolean {
    if (path.isNullOrEmpty() || directory.isNullOrEmpty()) return false
    val root = directory.trimEnd('/')
    if (root.isEmpty() || !root.startsWith('/')) return false
    if (path.split('/').any { it == ".." }) return false
    return path.startsWith("$root/") && path.trimEnd('/').length > root.length
}
