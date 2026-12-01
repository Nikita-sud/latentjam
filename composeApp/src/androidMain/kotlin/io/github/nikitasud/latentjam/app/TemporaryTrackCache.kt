/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.playback.TEMPORARY_TRACK_ID_PREFIX
import io.github.nikitasud.latentjam.playback.temporaryTrackId
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import java.io.File
import java.io.IOException
import java.io.InputStream
import java.security.MessageDigest
import java.util.Properties

/**
 * What the app knows of a temporary track's file, read once when it was opened and kept beside the copy, so a restart
 * rebuilds the track without reading the file again. [displayName] is the name the sending app gave the file.
 */
internal data class TemporaryTrackInfo(
    val title: String?,
    val artist: String?,
    val album: String?,
    val albumArtist: String? = null,
    val genre: String? = null,
    val year: Int? = null,
    val trackNumber: Int? = null,
    val discNumber: Int? = null,
    val durationMs: Long? = null,
    val displayName: String? = null,
    val mimeType: String? = null,
)

/** A copied file waiting to be kept ([TemporaryTrackCache.keep]) or dropped ([TemporaryTrackCache.drop]). */
internal class StagedTemporaryCopy(val file: File, val contentHash: String, val sizeBytes: Long)

/** The kept copy of a temporary track: its audio, its cover when the file has one, and what was read of it. */
internal class TemporaryTrackEntry(
    val id: String,
    val audio: File,
    val cover: File?,
    val info: TemporaryTrackInfo,
) {
    fun descriptor(): TrackDescriptor = TrackDescriptor(
        id = TrackId(id),
        title = info.title,
        artist = info.artist,
        album = info.album,
        genre = info.genre,
        durationMs = info.durationMs,
        audioUri = fileUri(audio),
        artworkUri = cover?.let(::fileUri),
        year = info.year,
        sizeBytes = audio.length(),
        fileName = info.displayName,
        trackNumber = info.trackNumber,
        discNumber = info.discNumber,
        albumArtist = info.albumArtist,
    )
}

/** The file was refused before or while it was copied; [reason] says why, for the log. */
internal class TemporaryCopyRefused(reason: String) : IOException(reason)

/**
 * The app's copy of the last file another app opened in LatentJam that matched no library track, under [root] (a
 * folder of the app's cache). One copy at a time: keeping a new one removes the one before. Plain files, so the system
 * may clear them when it needs room; a restart then finds no copy and the saved session falls back as it does for a
 * deleted track.
 *
 * Copying is the only safe way to keep such a file: the sender's permission to read it lasts as long as the screen it
 * opened, a file inside an archive exists only while the file manager serves it, and both are gone after a restart.
 */
internal class TemporaryTrackCache(private val root: File) {

    /**
     * Copies [input] into the cache under a staging name, hashing the bytes as they pass. [declaredSize] is the size
     * the sender reports, when it does; [freeBytes] the room left where the cache lives. Refused when the file is
     * larger than [MAX_BYTES] or would leave less than [HEADROOM_BYTES] free, before copying where the size is known
     * and as soon as the copy passes either bound where it is not. [checkActive] is asked between chunks and throws
     * to cancel; whatever was written is removed on every failure.
     */
    fun stage(
        input: InputStream,
        declaredSize: Long?,
        freeBytes: () -> Long,
        checkActive: () -> Unit,
    ): StagedTemporaryCopy {
        if (declaredSize != null && declaredSize > MAX_BYTES) throw TemporaryCopyRefused("the file is larger than a track can be")
        if (declaredSize != null && declaredSize + HEADROOM_BYTES > freeBytes()) throw TemporaryCopyRefused("not enough free space")
        if (!root.isDirectory && !root.mkdirs() && !root.isDirectory) throw IOException("the cache folder could not be made")
        // A staging file still here is of an open the process did not survive.
        root.listFiles { file -> file.name.endsWith(STAGING_SUFFIX) }?.forEach { it.delete() }
        val staging = File(root, "${java.util.UUID.randomUUID()}$STAGING_SUFFIX")
        val digest = MessageDigest.getInstance("SHA-256")
        var written = 0L
        try {
            staging.outputStream().use { output ->
                val buffer = ByteArray(COPY_CHUNK_BYTES)
                var chunks = 0
                while (true) {
                    checkActive()
                    val read = input.read(buffer)
                    if (read < 0) break
                    if (read == 0) continue
                    written += read
                    if (written > MAX_BYTES) throw TemporaryCopyRefused("the file is larger than a track can be")
                    // Asked every few megabytes: the room left changes slowly, and asking costs a system call.
                    if (++chunks % FREE_SPACE_CHECK_CHUNKS == 0 && freeBytes() < HEADROOM_BYTES) {
                        throw TemporaryCopyRefused("not enough free space")
                    }
                    digest.update(buffer, 0, read)
                    output.write(buffer, 0, read)
                }
            }
            if (written == 0L) throw TemporaryCopyRefused("the file is empty")
        } catch (failure: Throwable) {
            staging.delete()
            throw failure
        }
        val hash = digest.digest().take(HASH_BYTES).joinToString("") { byte -> (byte.toInt() and 0xff).toString(16).padStart(2, '0') }
        return StagedTemporaryCopy(staging, hash, written)
    }

    /** Removes a staged copy that will not be kept. Never throws. */
    fun drop(staged: StagedTemporaryCopy) {
        staged.file.delete()
    }

    /**
     * Keeps [staged] as the one temporary track, with what was read of it ([info]) and its cover bytes, and removes
     * every copy kept before. The same file opened again keeps its id and is simply kept afresh.
     */
    fun keep(staged: StagedTemporaryCopy, info: TemporaryTrackInfo, cover: ByteArray?): TemporaryTrackEntry {
        val folder = File(root, staged.contentHash)
        try {
            if (folder.exists()) folder.deleteRecursively()
            if (!folder.mkdirs()) throw IOException("the folder for the copy could not be made")
            val audio = File(folder, AUDIO_FILE)
            if (!staged.file.renameTo(audio)) throw IOException("the copy could not be moved into place")
            val coverFile = cover?.takeIf { it.isNotEmpty() }?.let { bytes -> File(folder, COVER_FILE).also { it.writeBytes(bytes) } }
            // Written last: a folder without it is no copy [entry] hands out.
            File(folder, INFO_FILE).outputStream().use { output -> info.toProperties().store(output, null) }
            root.listFiles()?.forEach { other -> if (other != folder) other.deleteRecursively() }
            return TemporaryTrackEntry(temporaryTrackId(staged.contentHash).value, audio, coverFile, info)
        } catch (failure: Throwable) {
            staged.file.delete()
            folder.deleteRecursively()
            throw failure
        }
    }

    /** The kept copy of the temporary track [id]; null when it is gone, was never kept, or [id] names none. */
    fun entry(id: String): TemporaryTrackEntry? {
        if (!id.startsWith(TEMPORARY_TRACK_ID_PREFIX)) return null
        val hash = id.removePrefix(TEMPORARY_TRACK_ID_PREFIX)
        // Only a name [stage] makes: an id from anywhere else never reaches outside the cache folder.
        if (!HASH_PATTERN.matches(hash)) return null
        val folder = File(root, hash)
        val audio = File(folder, AUDIO_FILE).takeIf { it.isFile } ?: return null
        val info = try {
            File(folder, INFO_FILE).inputStream().use { input -> Properties().apply { load(input) } }.toTemporaryTrackInfo()
        } catch (_: Exception) {
            return null
        }
        return TemporaryTrackEntry(id, audio, File(folder, COVER_FILE).takeIf { it.isFile }, info)
    }

    internal companion object {
        /**
         * The largest file kept: 4 GiB less a byte, the most a FAT32 card or stick (where such files often come from)
         * can hold in one file, and far beyond any song or album-length recording a phone is asked to play.
         */
        const val MAX_BYTES: Long = (4L shl 30) - 1

        /** Left free on the device after the copy, so a large file never fills the storage the system itself needs. */
        const val HEADROOM_BYTES: Long = 256L shl 20

        private const val COPY_CHUNK_BYTES = 256 * 1024
        private const val FREE_SPACE_CHECK_CHUNKS = 16
        private const val HASH_BYTES = 16
        private val HASH_PATTERN = Regex("[0-9a-f]{${HASH_BYTES * 2}}")
        private const val STAGING_SUFFIX = ".partial"
        private const val AUDIO_FILE = "audio"
        private const val COVER_FILE = "cover"
        private const val INFO_FILE = "info.properties"
    }
}

/** A `file://` URI of [file]; the cache paths it is used for hold no character that needs escaping. */
private fun fileUri(file: File): String = "file://${file.absolutePath}"

private fun TemporaryTrackInfo.toProperties(): Properties = Properties().apply {
    fun put(key: String, value: Any?) {
        if (value != null) setProperty(key, value.toString())
    }
    put("title", title)
    put("artist", artist)
    put("album", album)
    put("albumArtist", albumArtist)
    put("genre", genre)
    put("year", year)
    put("trackNumber", trackNumber)
    put("discNumber", discNumber)
    put("durationMs", durationMs)
    put("displayName", displayName)
    put("mimeType", mimeType)
}

private fun Properties.toTemporaryTrackInfo(): TemporaryTrackInfo = TemporaryTrackInfo(
    title = getProperty("title"),
    artist = getProperty("artist"),
    album = getProperty("album"),
    albumArtist = getProperty("albumArtist"),
    genre = getProperty("genre"),
    year = getProperty("year")?.toIntOrNull(),
    trackNumber = getProperty("trackNumber")?.toIntOrNull(),
    discNumber = getProperty("discNumber")?.toIntOrNull(),
    durationMs = getProperty("durationMs")?.toLongOrNull(),
    displayName = getProperty("displayName"),
    mimeType = getProperty("mimeType"),
)

/**
 * The title of a temporary track: its own title tag, or else the name the sending app gave the file without its
 * extension (what a file manager shows for it); null when neither says anything.
 */
internal fun temporaryTrackTitle(tagTitle: String?, displayName: String?): String? {
    tagTitle?.trim()?.takeIf { it.isNotEmpty() }?.let { return it }
    val name = displayName?.trim()?.substringAfterLast('/')?.takeIf { it.isNotEmpty() } ?: return null
    val dot = name.lastIndexOf('.')
    return (if (dot > 0) name.substring(0, dot) else name).trim().takeIf { it.isNotEmpty() }
}

/**
 * The MIME type the library copy of a temporary track is filed under: the type the platform's reader found in the
 * bytes, else the one the sender stated, else the one the name's extension suggests ([byExtension]). Only audio types
 * count, with the two non-`audio/` names Ogg and FLAC still go by mapped to their audio ones; null when none is known.
 */
internal fun temporaryTrackMimeType(probed: String?, stated: String?, byExtension: String?): String? =
    sequenceOf(probed, stated, byExtension)
        .mapNotNull { it?.substringBefore(';')?.trim()?.lowercase()?.takeIf(String::isNotEmpty) }
        .map { type ->
            when (type) {
                "application/ogg" -> "audio/ogg"
                "application/x-flac" -> "audio/flac"
                else -> type
            }
        }
        .firstOrNull { it.startsWith("audio/") && it != "audio/*" }

/**
 * The name the library copy of a temporary track is given: the name the sending app gave the file, else its title,
 * else "Track"; with [extension] (the one its type has) added where the name has none, so the media scanner knows
 * the file for what it is. Characters no file name may hold become "_".
 */
internal fun libraryFileName(displayName: String?, title: String?, extension: String?): String {
    val given = displayName?.substringAfterLast('/')?.trim()?.takeIf { it.isNotEmpty() && it != "." && it != ".." }
    val base = (given ?: title?.trim()?.takeIf { it.isNotEmpty() }?.take(MAX_TITLE_NAME_CHARS) ?: "Track")
        .replace(FORBIDDEN_NAME_CHARACTERS, "_")
    val hasExtension = base.lastIndexOf('.') > 0
    val suffix = extension?.trim()?.lowercase()?.takeIf { it.isNotEmpty() && !hasExtension }
    return if (suffix == null) base else "$base.$suffix"
}

/** A title made into a name keeps this much: room to spare in the 255 bytes a file name may take. */
private const val MAX_TITLE_NAME_CHARS = 120

private val FORBIDDEN_NAME_CHARACTERS = Regex("[\\\\/:*?\"<>|\\u0000-\\u001f]")
