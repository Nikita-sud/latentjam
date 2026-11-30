/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.library.FolderTree
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import java.io.File
import java.net.URI
import java.net.URLDecoder

internal data class ExternalAudioTarget(
    val uri: String,
    val scheme: String,
    val media: ExternalMediaIdentity? = null,
    val file: ExternalFileIdentity? = null,
    val absolutePath: String? = null,
)

internal data class ExternalMediaIdentity(val volume: String, val id: Long)
internal data class ExternalFileIdentity(val volume: String, val relativePath: String)

/**
 * Only known system providers give IDs meaning. An arbitrary provider's final number is no ID.
 *
 * A sender may qualify the provider with the Android user it belongs to ("0@media", what the platform writes when a
 * URI crosses users, and what some file managers send always). Qualified with [userId], the user this app runs as,
 * it is the plain provider; with any other user it names rows this app cannot read and stays unknown.
 */
internal fun externalAudioTarget(raw: String, userId: Int = 0): ExternalAudioTarget? {
    val uri = try { URI(raw) } catch (_: Exception) { return null }
    val scheme = uri.scheme ?: return null
    if (scheme != "content" && scheme != "file") return null
    if (scheme == "file") {
        if (!uri.authority.isNullOrEmpty() || uri.query != null || uri.fragment != null) return null
        val path = canonicalAudioPath(uri.path) ?: return null
        return ExternalAudioTarget(raw, scheme, absolutePath = path)
    }
    val authority = uri.authority?.removePrefix("$userId@") ?: return null
    val segments = uri.rawPath.orEmpty().split('/').filter(String::isNotEmpty).map {
        // Unlike form encoding, a literal '+' in a URI path means '+', never a space.
        URLDecoder.decode(it.replace("+", "%2B"), "UTF-8")
    }
    val media = if (authority == "media") mediaIdentity(segments) else null
    val documentId = when {
        segments.size == 2 && segments[0] == "document" -> segments[1]
        segments.size == 4 && segments[0] == "tree" && segments[2] == "document" -> segments[3]
        else -> null
    }
    val documentMedia = if (authority == "com.android.providers.media.documents" &&
        documentId?.startsWith("audio:") == true
    ) documentId.substringAfter(':').toLongOrNull()?.takeIf { it >= 0 }?.let {
        ExternalMediaIdentity("external", it)
    } else null
    val file = if (authority == "com.android.externalstorage.documents") {
        documentId?.let(::documentAudioIdentity)
    } else null
    val absolutePath = if (authority == "com.android.providers.downloads.documents" &&
        documentId?.startsWith("raw:") == true
    ) canonicalAudioPath(documentId.removePrefix("raw:")) else null
    return ExternalAudioTarget(raw, scheme, media ?: documentMedia, file, absolutePath)
}

/** Ambiguous matches never pick the first row, even when the visible library is malformed. */
internal fun matchExternalAudio(
    target: ExternalAudioTarget,
    tracks: List<TrackDescriptor>,
    paths: Map<TrackId, String> = emptyMap(),
): TrackDescriptor? = tracks.filter { track ->
    track.audioUri == target.uri ||
        target.media?.let { wanted ->
            val known = track.audioUri?.let(::externalAudioTarget)?.media
            known != null && known.id == wanted.id && sameMediaVolume(
                wanted.volume, known.volume, track.storageVolume,
            )
        } == true ||
        target.file?.let { wanted ->
            val place = FolderTree.locate(track.storageVolume, track.folderPath)
            val fileName = track.fileName
            !fileName.isNullOrBlank() && place.volume?.lowercase() == wanted.volume &&
                (place.path.trimEnd('/') + "/" + fileName).trimStart('/') == wanted.relativePath
        } == true ||
        target.absolutePath?.let { wanted -> paths[track.id]?.let(::canonicalAudioPath) == wanted } == true
}.singleOrNull()

private fun sameMediaVolume(requested: String, known: String, storageVolume: String?): Boolean {
    val actual = storageVolume?.lowercase() ?: known
    if (requested == "external") return known != "internal" && actual != "internal"
    return requested == actual
}

private fun mediaIdentity(parts: List<String>): ExternalMediaIdentity? {
    val id = when {
        parts.size == 4 && parts[1] == "audio" && parts[2] == "media" -> parts[3]
        parts.size == 3 && parts[1] == "file" -> parts[2]
        else -> return null
    }.toLongOrNull()?.takeIf { it >= 0 } ?: return null
    return ExternalMediaIdentity(parts[0].lowercase(), id)
}

private fun documentAudioIdentity(id: String): ExternalFileIdentity? {
    if (':' !in id) return null
    val volume = id.substringBefore(':').lowercase().let {
        if (it == "primary") FolderTree.PRIMARY_VOLUME else it
    }
    if (volume != FolderTree.PRIMARY_VOLUME && !Regex("[0-9a-f]{4}-[0-9a-f]{4}").matches(volume)) return null
    val path = id.substringAfter(':')
    if (path.isBlank() || path.startsWith('/') || path.split('/').any { it == "." || it == ".." }) return null
    return ExternalFileIdentity(volume, path)
}

private fun canonicalAudioPath(path: String?): String? {
    if (path.isNullOrBlank() || !path.startsWith('/')) return null
    return try { File(path).canonicalPath } catch (_: Exception) { null }
}

/**
 * What a provider this app does not know (a file manager or archiver: ZArchiver, Solid Explorer, …) reports about
 * the file it shares: its name and byte size as the provider answers them, and the storage path some of them spell
 * into the URI. None of it is trusted alone; [matchForeignAudio] needs the name and the size to agree with a file
 * the library already shows.
 */
internal data class ForeignAudioFacts(val displayName: String?, val size: Long?, val pathHint: String?)

/**
 * The absolute storage path a file manager spells into its URI path, as in
 * `content://ru.zdevs.zarchiver.external/storage/emulated/0/Music/song.mp3` or `…/root/storage/…`: from the first
 * `storage`, `sdcard` or `mnt` segment on. A hint only, never a reason to play by itself.
 */
internal fun foreignPathHint(raw: String): String? {
    val uri = try { URI(raw) } catch (_: Exception) { return null }
    if (uri.scheme != "content") return null
    val segments = uri.rawPath.orEmpty().split('/').filter(String::isNotEmpty).map {
        try { URLDecoder.decode(it.replace("+", "%2B"), "UTF-8") } catch (_: Exception) { return null }
    }
    val start = segments.indexOfFirst { it == "storage" || it == "sdcard" || it == "mnt" }
    if (start < 0 || start == segments.lastIndex) return null
    val tail = segments.drop(start)
    if (tail.any { it == "." || it == ".." }) return null
    return canonicalAudioPath("/" + tail.joinToString("/"))
}

/**
 * A library track for a file shared by an unknown provider: same file name and the same byte size as the bytes the
 * sender actually serves. Where several copies agree, the sender's [ForeignAudioFacts.pathHint] must single one
 * out; otherwise nothing is played, as with every ambiguous match.
 */
internal suspend fun matchForeignAudio(
    facts: ForeignAudioFacts,
    tracks: List<TrackDescriptor>,
    paths: suspend (List<TrackId>) -> Map<TrackId, String>,
    sizeOf: suspend (TrackDescriptor) -> Long?,
): TrackDescriptor? {
    val size = facts.size?.takeIf { it > 0 } ?: return null
    val name = facts.displayName?.takeIf(String::isNotBlank)
        ?: facts.pathHint?.substringAfterLast('/')?.takeIf(String::isNotBlank)
        ?: return null
    val named = tracks.filter { it.fileName == name }
    if (named.isEmpty()) return null
    val sized = named.filter { sizeOf(it) == size }
    sized.singleOrNull()?.let { return it }
    val hint = facts.pathHint ?: return null
    if (sized.isEmpty()) return null
    val known = paths(sized.map { it.id })
    return sized.filter { track -> known[track.id]?.let(::canonicalAudioPath) == hint }.singleOrNull()
}
