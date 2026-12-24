/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import android.net.Uri
import android.os.Build
import android.os.ParcelFileDescriptor
import android.provider.MediaStore
import android.system.ErrnoException
import android.system.Os
import android.system.OsConstants
import android.system.StructStat
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import java.io.File
import java.io.FileNotFoundException

internal actual suspend fun keptCopyIsSafe(kept: TrackDescriptor, going: List<TrackDescriptor>): Boolean =
    withContext(Dispatchers.IO) {
        // The kept file stays open while the others are looked at: on storage without inode numbers of its own
        // (a FAT card) a file keeps the number it was given only as long as it is in use.
        val keptFile = openCopy(kept)
        try {
            isSafeToKeepOnly(
                kept = keptFile.found,
                going = if (keptFile.descriptor == null) emptyList() else going.map { track ->
                    val copy = openCopy(track)
                    copy.found.also { copy.close() }
                },
            )
        } finally {
            keptFile.close()
        }
    }

private class OpenedCopy(val found: CopyFile, val descriptor: ParcelFileDescriptor? = null) {
    fun close() {
        try {
            descriptor?.close()
        } catch (_: Exception) {
            // Only read from; nothing is lost with it.
        }
    }
}

private fun openCopy(track: TrackDescriptor): OpenedCopy {
    val uri = track.audioUri?.takeIf(String::isNotBlank)?.let(Uri::parse) ?: return OpenedCopy(CopyFile.Unknown)
    val path = pathOf(uri)
    val descriptor = try {
        AndroidAppContext.value.contentResolver.openFileDescriptor(uri, "r")
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (_: FileNotFoundException) {
        // Also what a file the app may not open answers with, so the path has to say that nothing is there.
        return OpenedCopy(if (path != null && nothingAt(path)) CopyFile.Gone else CopyFile.Unknown)
    } catch (_: Exception) {
        null
    } ?: return OpenedCopy(CopyFile.Unknown)
    val found = try {
        val stat = Os.fstat(descriptor.fileDescriptor)
        CopyFile.Opened(
            stamp = stampOf(stat, path?.let(::resolved)),
            readable = canBeRead(descriptor, stat.st_size),
        )
    } catch (_: Exception) {
        CopyFile.Unknown
    }
    return OpenedCopy(found, descriptor)
}

private fun stampOf(stat: StructStat, path: String?): FileStamp {
    val exact = Build.VERSION.SDK_INT >= Build.VERSION_CODES.O_MR1
    return FileStamp(
        inode = stat.st_ino,
        sizeBytes = stat.st_size,
        modifiedAt = if (exact) stat.st_mtim.let { it.tv_sec * NANOS + it.tv_nsec } else stat.st_mtime * NANOS,
        changedAt = if (exact) stat.st_ctim.let { it.tv_sec * NANOS + it.tv_nsec } else stat.st_ctime * NANOS,
        path = path,
    )
}

/** Its first and its last bytes: a file on a failing card, or one whose copying was cut off, may still open. */
private fun canBeRead(descriptor: ParcelFileDescriptor, size: Long): Boolean {
    if (size <= 0) return false
    val bytes = ByteArray(minOf(size, READ_BYTES).toInt())
    return try {
        Os.pread(descriptor.fileDescriptor, bytes, 0, bytes.size, 0L) == bytes.size &&
            Os.pread(descriptor.fileDescriptor, bytes, 0, bytes.size, size - bytes.size) == bytes.size
    } catch (_: Exception) {
        false
    }
}

private fun pathOf(uri: Uri): String? = try {
    if (uri.scheme == "file") {
        uri.path
    } else {
        @Suppress("DEPRECATION") val data = MediaStore.MediaColumns.DATA
        AndroidAppContext.value.contentResolver.query(uri, arrayOf(data), null, null, null)?.use { cursor ->
            if (cursor.moveToFirst()) cursor.getString(0)?.takeIf(String::isNotBlank) else null
        }
    }
} catch (cancelled: CancellationException) {
    throw cancelled
} catch (_: Exception) {
    null
}

private fun resolved(path: String): String = try {
    File(path).canonicalPath
} catch (_: Exception) {
    path
}

private fun nothingAt(path: String): Boolean = try {
    Os.stat(path)
    false
} catch (failure: ErrnoException) {
    failure.errno == OsConstants.ENOENT
}

private const val READ_BYTES = 16L
private const val NANOS = 1_000_000_000L
