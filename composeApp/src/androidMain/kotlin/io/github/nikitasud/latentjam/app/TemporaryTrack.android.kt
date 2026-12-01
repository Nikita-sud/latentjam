/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import android.content.Context
import android.media.MediaMetadataRetriever
import android.net.Uri
import android.os.Build
import android.provider.OpenableColumns
import android.webkit.MimeTypeMap
import io.github.nikitasud.latentjam.library.tags.TagCodecs
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.withContext
import java.io.File
import java.io.RandomAccessFile

/** Where the copy of the last file opened from another app lives: the cache, which the system may clear. */
private fun temporaryTrackCache(context: Context) = TemporaryTrackCache(File(context.cacheDir, TEMPORARY_TRACK_FOLDER))

/**
 * Makes the file another app opened ([source], a `content://` URI whose grant still holds) a temporary track: copies
 * it into the cache, reads its tags, title, cover and length from the copy, and keeps it as the one temporary track.
 * Null when it cannot be read, is too large ([TemporaryTrackCache.MAX_BYTES]), or is no audio the platform or the tag
 * readers recognise; nothing of it is left behind then, and the copy kept before stays. Cancellable while it copies.
 */
internal suspend fun openTemporaryTrack(context: Context, source: String): TrackDescriptor? = withContext(Dispatchers.IO) {
    val uri = Uri.parse(source)
    // Only a provider's file: a bare path is readable only with storage access, and no sender may hand one over now.
    if (uri.scheme != "content") return@withContext null
    val resolver = context.contentResolver
    var displayName: String? = null
    var declaredSize: Long? = null
    try {
        resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE), null, null, null)?.use { cursor ->
            if (cursor.moveToFirst()) {
                val nameIndex = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                val sizeIndex = cursor.getColumnIndex(OpenableColumns.SIZE)
                if (nameIndex >= 0 && !cursor.isNull(nameIndex)) displayName = cursor.getString(nameIndex)
                if (sizeIndex >= 0 && !cursor.isNull(sizeIndex)) declaredSize = cursor.getLong(sizeIndex).takeIf { it > 0 }
            }
        }
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (_: Exception) {
        // Some providers answer no query: the copy itself still tells the size, the tags the title.
    }
    val statedType = try { resolver.getType(uri) } catch (_: Exception) { null }
    val cache = temporaryTrackCache(context)
    val copying = currentCoroutineContext()
    val staged = try {
        resolver.openInputStream(uri)?.use { input ->
            cache.stage(
                input = input,
                declaredSize = declaredSize,
                freeBytes = { cacheFreeBytes(context.cacheDir) },
                checkActive = { copying.ensureActive() },
            )
        } ?: return@withContext null
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (failure: Exception) {
        println("Open: the file could not be copied: ${failure.message ?: failure::class.simpleName}")
        return@withContext null
    }
    try {
        val read = readTemporaryAudio(staged.file)
        if (read == null) {
            cache.drop(staged)
            return@withContext null
        }
        currentCoroutineContext().ensureActive()
        val extensionType = displayName?.substringAfterLast('.', "")?.lowercase()?.takeIf { it.isNotEmpty() }
            ?.let { MimeTypeMap.getSingleton().getMimeTypeFromExtension(it) }
        val info = read.info.copy(
            title = temporaryTrackTitle(read.info.title, displayName),
            displayName = displayName,
            mimeType = temporaryTrackMimeType(read.info.mimeType, statedType, extensionType),
        )
        cache.keep(staged, info, read.cover).descriptor()
    } catch (cancelled: CancellationException) {
        cache.drop(staged)
        throw cancelled
    } catch (failure: Exception) {
        cache.drop(staged)
        println("Open: the copied file could not be kept: ${failure.message ?: failure::class.simpleName}")
        null
    }
}

/** The room left on the storage the cache is on; the whole of it where the platform cannot tell. */
private fun cacheFreeBytes(cacheRoot: File): Long = try {
    cacheRoot.usableSpace.takeIf { it > 0 } ?: Long.MAX_VALUE
} catch (_: Exception) {
    Long.MAX_VALUE
}

private class TemporaryAudioRead(val info: TemporaryTrackInfo, val cover: ByteArray?)

/**
 * What the copied [file] says of itself, or null when it is no audio: neither the platform's reader finds a sound
 * track in it nor does one of the app's tag readers recognise its container. The app's own tag readers decide the
 * words where they read the file (they handle every text encoding the formats allow); the platform's reader gives the
 * length, the type found in the bytes, and the words and cover of the formats the app's readers do not know.
 */
private fun readTemporaryAudio(file: File): TemporaryAudioRead? {
    val tags = try {
        RandomAccessFile(file, "r").use { access ->
            val source = FileChannelSource(access.channel)
            TagCodecs.read(source)?.let { snapshot -> snapshot to TagCodecs.readCover(source)?.bytes }
        }
    } catch (_: Exception) {
        null
    }
    val retriever = MediaMetadataRetriever()
    try {
        val platform = try {
            retriever.setDataSource(file.path)
            true
        } catch (_: Exception) {
            false
        }
        fun meta(key: Int): String? = if (!platform) null else try {
            retriever.extractMetadata(key)?.trim()?.takeIf { it.isNotEmpty() }
        } catch (_: Exception) {
            null
        }
        val hasAudio = meta(MediaMetadataRetriever.METADATA_KEY_HAS_AUDIO) == "yes"
        if (!hasAudio && tags == null) return null
        val snapshot = tags?.first
        val info = TemporaryTrackInfo(
            title = snapshot?.title.clean() ?: meta(MediaMetadataRetriever.METADATA_KEY_TITLE),
            artist = snapshot?.artist.clean() ?: meta(MediaMetadataRetriever.METADATA_KEY_ARTIST),
            album = snapshot?.album.clean() ?: meta(MediaMetadataRetriever.METADATA_KEY_ALBUM),
            albumArtist = snapshot?.albumArtist.clean() ?: meta(MediaMetadataRetriever.METADATA_KEY_ALBUMARTIST),
            genre = snapshot?.genre.clean() ?: meta(MediaMetadataRetriever.METADATA_KEY_GENRE),
            year = yearOf(snapshot?.year) ?: yearOf(meta(MediaMetadataRetriever.METADATA_KEY_YEAR)),
            trackNumber = snapshot?.trackNumber ?: leadingNumber(meta(MediaMetadataRetriever.METADATA_KEY_CD_TRACK_NUMBER)),
            discNumber = snapshot?.discNumber ?: leadingNumber(meta(MediaMetadataRetriever.METADATA_KEY_DISC_NUMBER)),
            durationMs = meta(MediaMetadataRetriever.METADATA_KEY_DURATION)?.toLongOrNull()?.takeIf { it > 0 },
            mimeType = meta(MediaMetadataRetriever.METADATA_KEY_MIMETYPE),
        )
        val cover = tags?.second ?: if (!platform) null else try {
            retriever.embeddedPicture?.takeIf { it.size <= TagCodecs.MAX_COVER_BYTES }
        } catch (_: Exception) {
            null
        }
        return TemporaryAudioRead(info, cover)
    } finally {
        try {
            retriever.release()
        } catch (_: Exception) {
            // Nothing read above depends on how the reader is let go.
        }
    }
}

private fun String?.clean(): String? = this?.trim()?.takeIf { it.isNotEmpty() }

private fun yearOf(text: String?): Int? = text?.trim()?.take(4)?.toIntOrNull()?.takeIf { it in 1..9999 }

/** "3/12" and "3" are track 3. */
private fun leadingNumber(text: String?): Int? = text?.substringBefore('/')?.trim()?.toIntOrNull()?.takeIf { it > 0 }

internal actual suspend fun savedTemporaryTrack(id: String): TrackDescriptor? = withContext(Dispatchers.IO) {
    try {
        temporaryTrackCache(AndroidAppContext.value).entry(id)?.descriptor()
    } catch (_: Exception) {
        null
    }
}

/**
 * A plain copy of the temporary track's file into the library's folder (`Music/LatentJam` through MediaStore from
 * Android 10, the app's own media folder before), filed under its own type, then a scan of the library. The track
 * that is playing goes on playing from the cache as the temporary track it is; the library row the scan finds is a
 * track of its own, and opening the same file again later finds it there.
 */
internal actual suspend fun addTemporaryTrackToLibrary(track: TrackDescriptor): Boolean = withContext(Dispatchers.IO) {
    val context = AndroidAppContext.value
    val entry = temporaryTrackCache(context).entry(track.id.value) ?: return@withContext false
    val mimeType = entry.info.mimeType ?: return@withContext false
    val place = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
        MediaStoreAudioPlace(context.contentResolver, mimeType)
    } else {
        AppMediaFolderPlace(appMediaFolder(context)) { file -> awaitIndexed(context, file, mimeType) }
    }
    val extension = MimeTypeMap.getSingleton().getExtensionFromMimeType(mimeType)
    val pending = try {
        place.begin(libraryFileName(entry.info.displayName, entry.info.title, extension))
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (failure: Exception) {
        println("Add to library: no place for the file: ${failure.message ?: failure::class.simpleName}")
        return@withContext false
    }
    try {
        pending.output().use { output -> entry.audio.inputStream().use { input -> input.copyTo(output) } }
        pending.publish()
    } catch (cancelled: CancellationException) {
        pending.discard()
        throw cancelled
    } catch (failure: Exception) {
        pending.discard()
        println("Add to library: the file could not be copied: ${failure.message ?: failure::class.simpleName}")
        return@withContext false
    }
    AndroidTagWrites.requestLibraryRescan()
    TemporaryTracksAdded.add(track.id)
    true
}

private const val TEMPORARY_TRACK_FOLDER = "external-track"
