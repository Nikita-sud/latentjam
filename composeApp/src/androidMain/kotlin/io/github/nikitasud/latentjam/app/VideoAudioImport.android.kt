/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import android.content.ContentResolver
import android.content.ContentValues
import android.content.Context
import android.media.MediaCodec
import android.media.MediaExtractor
import android.media.MediaFormat
import android.media.MediaMetadataRetriever
import android.media.MediaMuxer
import android.media.MediaScannerConnection
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.provider.MediaStore
import android.provider.OpenableColumns
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.annotation.RequiresApi
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.platform.LocalContext
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.withContext
import java.io.Closeable
import java.io.File
import java.io.IOException
import java.io.OutputStream
import java.nio.ByteBuffer
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

internal actual val videoAudioImportAvailable: Boolean = true

/** The one import of the process: it goes on while Settings is closed, so no screen can own it. */
private val videoAudioImportRun by lazy { VideoAudioImportRun(AppGraph.appScope, Dispatchers.IO) }

/**
 * The picker is the system's own, opened for one document: what the listener picks there is readable by the app for
 * as long as the activity lives, with no storage permission, and nothing else on the device becomes visible to it.
 */
@Composable
internal actual fun rememberVideoAudioImporter(): VideoAudioImporter {
    val context = LocalContext.current.applicationContext
    val run = videoAudioImportRun
    val busy by run.busy.collectAsState()
    val picker = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        if (uri != null) {
            run.start {
                var published: String? = null
                importPickedVideo(context, uri) { published = it }.also { outcome ->
                    // A cancel that comes now is too late: the track is in the library, and is reported.
                    published?.let { withContext(NonCancellable) { AppGraph.library.showAdded(it) } }
                    // Read the library at once, wherever the listener is: the report below waits for Settings, and
                    // the track was missing until Settings opened again.
                    if (outcome == VideoAudioImportOutcome.IMPORTED) AndroidTagWrites.requestLibraryRescan()
                }
            }
        }
    }
    return remember(picker, run, busy) {
        VideoAudioImporter(
            busy = busy,
            pick = {
                try {
                    picker.launch(arrayOf(VIDEO_MIME_TYPES))
                } catch (_: Exception) {
                    // No app on the device answers the system's "open a document" request: an import that failed.
                    run.start { VideoAudioImportOutcome.FAILED }
                }
            },
            cancel = run::cancel,
        )
    }
}

@Composable
internal actual fun VideoAudioImportOutcomes(onOutcome: (VideoAudioImportOutcome) -> Unit) {
    val run = videoAudioImportRun
    val currentOnOutcome by rememberUpdatedState(onOutcome)
    val finished by run.finished.collectAsState()
    LaunchedEffect(finished) {
        val outcome = finished ?: return@LaunchedEffect
        // Taken before it is told, so that a recomposition cannot tell it twice.
        run.acknowledge()
        currentOnOutcome(outcome)
    }
}

/** Blocks its thread for as long as the copy takes: the run that starts it puts it on one meant for that. */
private suspend fun importPickedVideo(
    context: Context,
    uri: Uri,
    onPublished: (String) -> Unit,
): VideoAudioImportOutcome {
    val place = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
        MediaStoreAudioPlace(context.contentResolver, M4A_MIME_TYPE)
    } else {
        AppMediaFolderPlace(appMediaFolder(context)) { file -> awaitIndexed(context, file, M4A_MIME_TYPE) }
    }
    return ContentPickedVideo(context, uri).use { video ->
        importAudioOfVideo(video, place, context.cacheDir, onPublished)
    }
}

/** A document of another app's provider, read through the platform's own demuxer. */
private class ContentPickedVideo(private val context: Context, private val uri: Uri) : PickedVideo, Closeable {
    private var extractor: MediaExtractor? = null

    private fun opened(): MediaExtractor = extractor ?: MediaExtractor().also { created ->
        try {
            created.setDataSource(context, uri, null)
        } catch (failure: Exception) {
            created.release()
            throw failure
        }
        extractor = created
    }

    override val fileName: String?
        get() = try {
            context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { cursor ->
                if (cursor.moveToFirst() && !cursor.isNull(0)) cursor.getString(0) else null
            }
        } catch (_: Exception) {
            null
        } ?: uri.lastPathSegment

    override fun tracks(): List<ContainerTrack> {
        val source = opened()
        return List(source.trackCount) { index ->
            val format = source.getTrackFormat(index)
            ContainerTrack(
                mime = format.getString(MediaFormat.KEY_MIME),
                bareFrames = framesAreBare(
                    adts = format.integerOrNull(MediaFormat.KEY_IS_ADTS),
                    cryptoMode = format.integerOrNull(FORMAT_CRYPTO_MODE),
                    namesKey = format.containsKey(FORMAT_CRYPTO_KEY),
                ),
            )
        }
    }

    override fun tags(): VideoTags {
        val retriever = MediaMetadataRetriever()
        try {
            retriever.setDataSource(context, uri)
            return VideoTags(
                title = retriever.extractMetadata(MediaMetadataRetriever.METADATA_KEY_TITLE),
                artist = retriever.extractMetadata(MediaMetadataRetriever.METADATA_KEY_ARTIST),
                album = retriever.extractMetadata(MediaMetadataRetriever.METADATA_KEY_ALBUM),
            )
        } finally {
            try {
                retriever.release()
            } catch (_: Exception) {
                // Nothing of the import depends on how the reader of the tags was let go.
            }
        }
    }

    override fun copyTrack(index: Int, target: File, checkActive: () -> Unit) {
        val source = opened()
        val format = source.getTrackFormat(index)
        source.selectTrack(index)
        val muxer = MediaMuxer(target.path, MediaMuxer.OutputFormat.MUXER_OUTPUT_MPEG_4)
        try {
            val track = muxer.addTrack(format)
            muxer.start()
            val largestSample = format.integerOrNull(MediaFormat.KEY_MAX_INPUT_SIZE) ?: 0
            if (largestSample > MAX_SAMPLE_BUFFER_BYTES) {
                throw IOException("declared sample size ($largestSample) exceeds limit")
            }
            val buffer = ByteBuffer.allocateDirect(maxOf(largestSample, SAMPLE_BUFFER_BYTES))
            val info = MediaCodec.BufferInfo()
            // A container may date its first sample before zero (an edit list); the muxer takes no negative time.
            var shift = 0L
            var first = true
            var earliest = 0L
            var last = 0L
            while (true) {
                checkActive()
                val size = source.readSampleData(buffer, 0)
                if (size < 0) break
                // Protected sound is known by its track's format where the reader says so there; a reader that
                // marks the samples instead is believed as well.
                if (source.sampleFlags and MediaExtractor.SAMPLE_FLAG_ENCRYPTED != 0) {
                    throw UnsupportedAudioException("the samples are encrypted")
                }
                val time = source.sampleTime
                if (first) {
                    shift = if (time < 0) -time else 0L
                    earliest = time
                    first = false
                }
                val flags = if (source.sampleFlags and MediaExtractor.SAMPLE_FLAG_SYNC != 0) {
                    MediaCodec.BUFFER_FLAG_KEY_FRAME
                } else {
                    0
                }
                info.set(0, size, time + shift, flags)
                muxer.writeSampleData(track, buffer, info)
                last = time
                source.advance()
            }
            if (first) throw IOException("the audio track has no samples")
            val declared = if (format.containsKey(MediaFormat.KEY_DURATION)) format.getLong(MediaFormat.KEY_DURATION) else null
            val reader = readerName(source)
            val lengthIsTheTracks = declaredLengthIsTheTracks(reader, if (reader == null) firstBytes() else ByteArray(0))
            if (lengthIsTheTracks && copyEndedEarly(earliest, last, declared)) {
                throw IOException("the track ended before its declared length")
            }
            muxer.stop()
        } finally {
            try {
                muxer.release()
            } catch (_: Exception) {
                // A muxer that never started, or that already failed: the staged file is removed by the caller.
            }
        }
    }

    /** The platform's name for its reader of this file; null where it gives none (before Android 8). */
    private fun readerName(source: MediaExtractor): String? = try {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            source.metrics?.getString(MediaExtractor.MetricsConstants.FORMAT)
        } else {
            null
        }
    } catch (_: Exception) {
        null
    }

    /** The first bytes of the file, enough to tell its container; empty when they cannot be read. */
    private fun firstBytes(): ByteArray = try {
        context.contentResolver.openInputStream(uri)?.use { input ->
            val head = ByteArray(CONTAINER_HEAD_BYTES)
            var filled = 0
            while (filled < head.size) {
                val read = input.read(head, filled, head.size - filled)
                if (read < 0) break
                filled += read
            }
            head.copyOf(filled)
        } ?: ByteArray(0)
    } catch (_: Exception) {
        ByteArray(0)
    }

    override fun close() {
        extractor?.release()
        extractor = null
    }
}

private fun MediaFormat.integerOrNull(key: String): Int? = try {
    if (containsKey(key)) getInteger(key) else null
} catch (_: Exception) {
    // A key of another type than the platform documents: nothing is known from it.
    null
}

/**
 * `Music/LatentJam` on the device's own storage, through MediaStore: from Android 10 an app adds its own files to
 * the shared collections without any permission. The row is pending while the file is written, so neither this app
 * nor any other lists a track that is still being copied, and deleting the row removes the file with it. Every file
 * is filed as [mimeType] (an `.m4a` made from a video's sound, or the type of a file added as it is).
 */
@RequiresApi(Build.VERSION_CODES.Q)
internal class MediaStoreAudioPlace(
    private val resolver: ContentResolver,
    private val mimeType: String,
) : ImportedAudioPlace {
    override fun begin(fileName: String): PendingAudio {
        val values = ContentValues().apply {
            put(MediaStore.Audio.Media.DISPLAY_NAME, fileName)
            put(MediaStore.Audio.Media.MIME_TYPE, mimeType)
            put(MediaStore.Audio.Media.RELATIVE_PATH, IMPORTED_RELATIVE_PATH)
            put(MediaStore.Audio.Media.IS_PENDING, 1)
        }
        val collection = MediaStore.Audio.Media.getContentUri(MediaStore.VOLUME_EXTERNAL_PRIMARY)
        val row = resolver.insert(collection, values) ?: throw IOException("MediaStore made no row for the track")
        return object : PendingAudio {
            override fun output(): OutputStream =
                resolver.openOutputStream(row, "w") ?: throw IOException("the new track could not be opened")

            override fun publish() {
                val published = ContentValues().apply { put(MediaStore.Audio.Media.IS_PENDING, 0) }
                if (resolver.update(row, published, null, null) < 1) throw IOException("the track's row is gone")
            }

            override val publishedAt: String = row.toString()

            override fun discard() {
                try {
                    resolver.delete(row, null, null)
                } catch (_: Exception) {
                    // The system removes a pending file nobody finished after a while.
                }
            }
        }
    }
}

/**
 * The app's own media directory on shared storage (`Android/media/<package>/LatentJam`), for Android 7 to 9: an app
 * reads and writes there without a permission, and the media scanner indexes it like `Music`. The system removes
 * the directory when the app is uninstalled.
 */
@Suppress("DEPRECATION")
internal fun appMediaFolder(context: Context): File? = try {
    context.externalMediaDirs.firstOrNull { directory ->
        directory != null && Environment.getExternalStorageState(directory) == Environment.MEDIA_MOUNTED
    }?.let { File(it, IMPORTED_FOLDER) }
} catch (_: Exception) {
    null
}

/** Hands [file], of [mimeType], to the media scanner and waits, within reason, for it to be in MediaStore. */
internal fun awaitIndexed(context: Context, file: File, mimeType: String) {
    try {
        val done = CountDownLatch(1)
        MediaScannerConnection.scanFile(context, arrayOf(file.path), arrayOf(mimeType)) { _, _ -> done.countDown() }
        done.await(INDEX_WAIT_SECONDS, TimeUnit.SECONDS)
    } catch (_: Exception) {
        // The file is in place; the next Refresh of the library finds it.
    }
}

private const val VIDEO_MIME_TYPES = "video/*"

/** What the platform's reader puts into the format of a protected track; the platform names neither in its API. */
private const val FORMAT_CRYPTO_MODE = "crypto-mode"
private const val FORMAT_CRYPTO_KEY = "crypto-key"
private const val M4A_MIME_TYPE = "audio/mp4"
private const val IMPORTED_FOLDER = "LatentJam"
private const val IMPORTED_RELATIVE_PATH = "Music/$IMPORTED_FOLDER/"

/** An AAC frame is a few kilobytes at most; this is room to spare when the container declares no size. */
private const val SAMPLE_BUFFER_BYTES = 256 * 1024
private const val MAX_SAMPLE_BUFFER_BYTES = 16 * 1024 * 1024
private const val INDEX_WAIT_SECONDS = 30L
private const val CONTAINER_HEAD_BYTES = 12
