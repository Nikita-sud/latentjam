/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.library.IosTagFiles
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import kotlinx.cinterop.ExperimentalForeignApi
import kotlinx.cinterop.addressOf
import kotlinx.cinterop.alloc
import kotlinx.cinterop.memScoped
import kotlinx.cinterop.ptr
import kotlinx.cinterop.usePinned
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.IO
import kotlinx.coroutines.withContext
import platform.AVFoundation.AVAssetReader
import platform.AVFoundation.AVAssetReaderTrackOutput
import platform.AVFoundation.AVAssetTrack
import platform.AVFoundation.AVMediaTypeAudio
import platform.AVFoundation.AVURLAsset
import platform.AVFoundation.tracksWithMediaType
import platform.CoreFoundation.CFRelease
import platform.Foundation.NSURL
import platform.posix.ENOENT
import platform.posix.O_RDONLY
import platform.posix.errno
import platform.posix.fstat
import platform.posix.pread
import platform.posix.stat
import platform.posix.close as posixClose
import platform.posix.open as posixOpen

internal actual suspend fun keptCopyIsSafe(kept: TrackDescriptor, going: List<TrackDescriptor>): Boolean =
    withContext(Dispatchers.IO) {
        val url = kept.audioUri?.takeIf(String::isNotBlank)?.let(NSURL::URLWithString)
        if (IosTagFiles.isMusicLibraryTrack(kept.id.value)) {
            // Apple's copy has no file the app could open, so its sound is read instead. It is never one of the
            // copies that go: those are the app's own files.
            url != null && hasReadableSound(url) && going.none { IosTagFiles.isMusicLibraryTrack(it.id.value) }
        } else {
            isSafeToKeepOnly(kept = copyFileAt(url), going = going.map { copyFileAt(it.audioUri?.let(NSURL::URLWithString)) })
        }
    }

@OptIn(ExperimentalForeignApi::class)
internal fun copyFileAt(url: NSURL?): CopyFile {
    val path = url?.takeIf { it.isFileURL() }?.path ?: return CopyFile.Unknown
    // Follows links, so two names of one file show the same inode.
    val file = posixOpen(path, O_RDONLY)
    if (file < 0) return if (errno == ENOENT) CopyFile.Gone else CopyFile.Unknown
    try {
        return memScoped {
            val info = alloc<stat>()
            if (fstat(file, info.ptr) != 0) return@memScoped CopyFile.Unknown
            CopyFile.Opened(
                stamp = FileStamp(
                    inode = info.st_ino.toLong(),
                    sizeBytes = info.st_size,
                    modifiedAt = info.st_mtimespec.let { it.tv_sec * NANOS + it.tv_nsec },
                    changedAt = info.st_ctimespec.let { it.tv_sec * NANOS + it.tv_nsec },
                    path = url.URLByResolvingSymlinksInPath?.path ?: path,
                ),
                readable = canBeRead(file, info.st_size),
            )
        }
    } finally {
        posixClose(file)
    }
}

/** Its first and its last bytes. */
@OptIn(ExperimentalForeignApi::class)
private fun canBeRead(file: Int, size: Long): Boolean {
    if (size <= 0) return false
    val bytes = ByteArray(minOf(size, READ_BYTES).toInt())
    return bytes.usePinned { pinned ->
        listOf(0L, size - bytes.size).all { at ->
            pread(file, pinned.addressOf(0), bytes.size.toULong(), at) == bytes.size.toLong()
        }
    }
}

/** Whether the first piece of the audio track at [url] can be read. */
@OptIn(ExperimentalForeignApi::class)
internal fun hasReadableSound(url: NSURL): Boolean {
    val asset = AVURLAsset(url, null)
    val track = asset.tracksWithMediaType(AVMediaTypeAudio).firstOrNull() as? AVAssetTrack ?: return false
    val reader = AVAssetReader.assetReaderWithAsset(asset, null) ?: return false
    val output = AVAssetReaderTrackOutput(track = track, outputSettings = null)
    if (!reader.canAddOutput(output)) return false
    reader.addOutput(output)
    if (!reader.startReading()) return false
    val piece = output.copyNextSampleBuffer()
    reader.cancelReading()
    if (piece == null) return false
    CFRelease(piece)
    return true
}

private const val READ_BYTES = 16L
private const val NANOS = 1_000_000_000L
