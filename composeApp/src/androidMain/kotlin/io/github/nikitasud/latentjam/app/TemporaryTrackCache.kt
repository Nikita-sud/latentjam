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
    /**
     * A copy of this file was put into the library ([TemporaryTrackCache.markAdded]): it is not offered again while
     * that copy is there.
     */
    val addedToLibrary: Boolean = false,
    /** Where that copy is ([PendingAudio.publishedAt]); null for one added by an app that did not note it (0.9.9). */
    val libraryCopy: String? = null,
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
 * folder of the app's cache). One copy at a time, once it plays: the copies before it go when the new track has
 * started ([retainOnly]), never earlier, so an open that is dropped on the way leaves the track still playing its
 * file. Plain files, so the system may clear them when it needs room; a restart then finds no copy and the saved
 * session falls back as it does for a deleted track.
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
        // Before anything is touched: a copy cancelled while its sender was still answering the open stops here.
        checkActive()
        if (!root.isDirectory && !root.mkdirs() && !root.isDirectory) throw IOException("the cache folder could not be made")
        // A staging file not written to for this long is of an open the process did not survive; a newer one may be
        // of an open that is only now being cancelled, and removes its own.
        val stale = System.currentTimeMillis() - STALE_STAGING_MS
        root.listFiles { file -> file.name.endsWith(STAGING_SUFFIX) && file.lastModified() < stale }?.forEach { it.delete() }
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
     * Keeps [staged] as a temporary track, with what was read of it ([info]) and its cover bytes. The copies kept
     * before stay until [retainOnly]: one of them may be playing, and this one may never be played. The same file
     * opened again keeps its id, its audio where it is (it may be the very file that is playing) and its mark of
     * having been added to the library; only what was read of it is written afresh.
     */
    fun keep(staged: StagedTemporaryCopy, info: TemporaryTrackInfo, cover: ByteArray?): TemporaryTrackEntry = synchronized(LOCK) {
        val folder = File(root, staged.contentHash)
        val id = temporaryTrackId(staged.contentHash).value
        val before = entry(id)
        if (before != null && before.audio.length() == staged.sizeBytes) {
            // The same bytes are kept already. A failure here must leave that copy as it was.
            staged.file.delete()
            return@synchronized try {
                val kept = info.copy(addedToLibrary = before.info.addedToLibrary, libraryCopy = before.info.libraryCopy)
                val coverFile = File(folder, COVER_FILE)
                val bytes = cover?.takeIf { it.isNotEmpty() }
                if (bytes == null) coverFile.delete() else coverFile.writeBytes(bytes)
                writeInfo(folder, kept)
                TemporaryTrackEntry(id, before.audio, coverFile.takeIf { it.isFile }, kept)
            } catch (_: Exception) {
                before
            }
        }
        try {
            if (folder.exists()) folder.deleteRecursively()
            if (!folder.mkdirs()) throw IOException("the folder for the copy could not be made")
            val audio = File(folder, AUDIO_FILE)
            if (!staged.file.renameTo(audio)) throw IOException("the copy could not be moved into place")
            val coverFile = cover?.takeIf { it.isNotEmpty() }?.let { bytes -> File(folder, COVER_FILE).also { it.writeBytes(bytes) } }
            // Written last: a folder without it is no copy [entry] hands out.
            writeInfo(folder, info)
            TemporaryTrackEntry(id, audio, coverFile, info)
        } catch (failure: Throwable) {
            staged.file.delete()
            folder.deleteRecursively()
            throw failure
        }
    }

    /** Through a second file and a rename: a write cut short must not leave a copy [entry] no longer reads. */
    private fun writeInfo(folder: File, info: TemporaryTrackInfo) {
        val next = File(folder, "$INFO_FILE$STAGING_SUFFIX")
        try {
            next.outputStream().use { output -> info.toProperties().store(output, null) }
            if (!next.renameTo(File(folder, INFO_FILE))) throw IOException("what was read of the copy could not be saved")
        } catch (failure: Throwable) {
            next.delete()
            throw failure
        }
    }

    /**
     * Removes the kept copies no queue names any more: all but those of the ids in [keep]. A copy kept after
     * [keptBefore] (a time of [File.lastModified]) stays: it may be of a file that is about to play. Staging files
     * are left alone for the same reason, unless [stagedBefore] is given: one not written to since then is of a copy
     * the process did not survive. Never throws.
     */
    fun releaseUnused(keptBefore: Long, keep: Set<String> = emptySet(), stagedBefore: Long? = null): Unit = synchronized(LOCK) {
        try {
            val spared = keep.mapNotNullTo(HashSet()) { id -> entry(id)?.audio?.parentFile }
            root.listFiles()?.forEach { file ->
                if (file.isDirectory) {
                    val keptAt = File(file, AUDIO_FILE).lastModified().coerceAtLeast(File(file, INFO_FILE).lastModified())
                    if (file !in spared && keptAt < keptBefore) file.deleteRecursively()
                } else if (stagedBefore != null && file.name.endsWith(STAGING_SUFFIX) && file.lastModified() < stagedBefore) {
                    file.delete()
                }
            }
        } catch (_: Exception) {
            // What could not be removed now goes with the next file opened, or when the system clears the cache.
        }
    }

    /**
     * Removes every kept copy but the one of the temporary track [id], which has just started playing. Staging files
     * are left alone: one may belong to an open still under way. Does nothing when [id] names no kept copy, so a
     * wrong id never empties the cache. Never throws.
     */
    fun retainOnly(id: String): Unit = synchronized(LOCK) {
        val kept = entry(id)?.audio?.parentFile ?: return@synchronized
        try {
            root.listFiles { file -> file.isDirectory && file != kept }?.forEach { it.deleteRecursively() }
        } catch (_: Exception) {
            // What could not be removed now goes with the next file opened, or when the system clears the cache.
        }
    }

    /** Removes the kept copy of [id], which will not be played after all. Never throws. */
    fun remove(id: String): Unit = synchronized(LOCK) {
        try {
            entry(id)?.audio?.parentFile?.deleteRecursively()
        } catch (_: Exception) {
            // It goes with the next release instead.
        }
    }

    /**
     * Marks the kept copy of [id] as added to the library, where it is at [libraryCopy], so the mark outlives the
     * process. False when there is no such copy or the mark could not be written; never throws.
     */
    fun markAdded(id: String, libraryCopy: String? = null): Boolean = synchronized(LOCK) {
        val entry = entry(id) ?: return@synchronized false
        if (entry.info.addedToLibrary && entry.info.libraryCopy == libraryCopy) return@synchronized true
        val folder = entry.audio.parentFile ?: return@synchronized false
        try {
            writeInfo(folder, entry.info.copy(addedToLibrary = true, libraryCopy = libraryCopy))
            true
        } catch (_: Exception) {
            false
        }
    }

    /** When the copy of [id] was last kept ([File.lastModified] of what was read of it); null when there is none. */
    fun keptAt(id: String): Long? = entry(id)?.audio?.parentFile?.let { File(it, INFO_FILE).lastModified() }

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
        /** Every change to the kept copies, from whichever thread and whichever instance: they share one folder. */
        private val LOCK = Any()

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
        private const val STALE_STAGING_MS = 120_000L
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
    if (addedToLibrary) put("addedToLibrary", true)
    put("libraryCopy", libraryCopy)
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
    addedToLibrary = getProperty("addedToLibrary") == "true",
    libraryCopy = getProperty("libraryCopy"),
)

/**
 * What [read] finds in a file another app sent, or null when it cannot: also when a tag or a cover in it is larger
 * than the memory left, which reaches here as an Error and would otherwise end the process. The library's scan guards
 * its own reads the same way; a file from outside deserves no more trust.
 */
internal inline fun <T> readOrNull(read: () -> T?): T? = try {
    read()
} catch (_: Exception) {
    null
} catch (_: OutOfMemoryError) {
    null
}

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
