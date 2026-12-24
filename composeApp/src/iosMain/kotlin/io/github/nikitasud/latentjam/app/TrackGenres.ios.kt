/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.library.tags.EmbeddedTagFacts
import io.github.nikitasud.latentjam.library.tags.RandomAccessSource
import io.github.nikitasud.latentjam.library.tags.TagFacts
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import kotlinx.cinterop.ExperimentalForeignApi
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import platform.Foundation.NSFileHandle
import platform.Foundation.NSURL
import platform.Foundation.closeFile
import platform.Foundation.fileHandleForReadingAtPath
import platform.Foundation.readDataOfLength
import platform.Foundation.seekToEndOfFile
import platform.Foundation.seekToFileOffset

internal actual suspend fun readEmbeddedFacts(track: TrackDescriptor): EmbeddedTagFacts? =
    withContext(Dispatchers.Default) {
        try {
            readGenresFromFile(track)
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Throwable) {
            null
        }
    }

/** Every iOS cover is the file's own; no locator here falls back to an album's. */
internal actual fun ownCoverOnly(artworkUri: String, revision: String?): String = artworkUri

internal actual fun preferOwnCover(artworkUri: String, revision: String?): String = artworkUri

/** An album here is always the one the file or the Music library names. */
internal actual val scannerNamesAlbumsAfterFolders: Boolean = false

@OptIn(ExperimentalForeignApi::class)
private fun readGenresFromFile(track: TrackDescriptor): EmbeddedTagFacts? {
    val url = track.audioUri?.takeIf(String::isNotBlank)?.let(NSURL::URLWithString) ?: return null
    if (!url.isFileURL()) return null
    val path = url.path ?: return null
    val handle = NSFileHandle.fileHandleForReadingAtPath(path) ?: return null
    return try {
        TagFacts.embedded(FileHandleSource(handle))
    } finally {
        handle.closeFile()
    }
}

/** Adapts [NSFileHandle]'s seek-then-read pair to [RandomAccessSource]. */
@OptIn(ExperimentalForeignApi::class)
internal class FileHandleSource(
    private val handle: NSFileHandle,
) : RandomAccessSource {
    override val length: Long = handle.seekToEndOfFile().toLong()

    override fun read(offset: Long, count: Int): ByteArray? {
        if (offset < 0 || count < 0 || offset + count > length) return null
        if (count == 0) return ByteArray(0)
        handle.seekToFileOffset(offset.toULong())
        val bytes = handle.readDataOfLength(count.toULong()).toByteArray()
        return bytes.takeIf { it.size == count }
    }
}
