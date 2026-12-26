/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import android.net.Uri
import android.os.ParcelFileDescriptor
import io.github.nikitasud.latentjam.library.isOtherSize
import io.github.nikitasud.latentjam.library.tags.EmbeddedTagFacts
import io.github.nikitasud.latentjam.library.tags.GenreTags
import io.github.nikitasud.latentjam.library.tags.RandomAccessSource
import io.github.nikitasud.latentjam.library.tags.TagFacts
import io.github.nikitasud.latentjam.smart.MediaStoreArtwork
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import java.io.InputStream
import java.nio.ByteBuffer
import java.nio.channels.FileChannel
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

internal actual suspend fun readEmbeddedFacts(track: TrackDescriptor): EmbeddedTagFacts? =
    withContext(Dispatchers.IO) {
        try {
            val uri = track.audioUri?.takeIf { it.isNotBlank() }?.let(Uri::parse)
                ?: return@withContext null
            // Positional reads: an ID3 tag is walked frame by frame and its pictures skipped, where a
            // stream had to load the whole tag (covers included, up to 8 MB) for every song.
            AndroidAppContext.value.contentResolver.openFileDescriptor(uri, "r")?.let { descriptor ->
                ParcelFileDescriptor.AutoCloseInputStream(descriptor).use { input ->
                    embeddedFactsOf(track, input.channel)
                }
            }
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Throwable) {
            null
        }
    }

/**
 * Null where the file is not as large as [track]'s row says: while the media database is rebuilt a row's number can
 * open another song, and below Android 11 nothing would have what was read from it read again.
 */
internal fun embeddedFactsOf(track: TrackDescriptor, channel: FileChannel): EmbeddedTagFacts? {
    val source = FileChannelSource(channel)
    return if (isOtherSize(track, source.length)) null else TagFacts.embedded(source)
}

internal actual fun ownCoverOnly(artworkUri: String, revision: String?): String =
    MediaStoreArtwork.ownCoverOnly(artworkUri, revision)

internal actual fun preferOwnCover(artworkUri: String, revision: String?): String =
    MediaStoreArtwork.preferOwnCover(artworkUri, revision)

/** MediaStore files a song whose file names no album under its folder's name. */
internal actual val scannerNamesAlbumsAfterFolders: Boolean = true

/** Adapts a one-pass stream to the parser's pull interface; no rewinding, no buffering. */
internal class InputStreamByteSource(private val input: InputStream) : GenreTags.ByteSource {

    override fun read(count: Int): ByteArray? {
        val target = ByteArray(count)
        var done = 0
        while (done < count) {
            val read = input.read(target, done, count - done)
            if (read <= 0) return null
            done += read
        }
        return target
    }

    override fun readUpTo(count: Int): ByteArray {
        val target = ByteArray(count)
        var done = 0
        while (done < count) {
            val read = input.read(target, done, count - done)
            if (read <= 0) break
            done += read
        }
        return if (done == count) target else target.copyOf(done)
    }

    override fun skip(count: Long): Boolean {
        var remaining = count
        while (remaining > 0) {
            val skipped = input.skip(remaining)
            if (skipped > 0) {
                remaining -= skipped
                continue
            }
            // skip() may lawfully return 0 on a stream that can still read; fall back.
            if (input.read() < 0) return false
            remaining -= 1
        }
        return true
    }
}

/** Adapts a positional [FileChannel] read over a `ParcelFileDescriptor` to [RandomAccessSource]. */
internal class FileChannelSource(private val channel: FileChannel) : RandomAccessSource {
    override val length: Long = channel.size()

    override fun read(offset: Long, count: Int): ByteArray? {
        if (offset < 0 || count < 0 || offset + count > length) return null
        if (count == 0) return ByteArray(0)
        val buffer = ByteBuffer.allocate(count)
        var position = offset
        while (buffer.hasRemaining()) {
            val read = channel.read(buffer, position)
            if (read < 0) return null
            position += read
        }
        return buffer.array()
    }
}
