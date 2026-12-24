/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.smart.TrackDescriptor

/** What a look at the file behind a track found, right before other copies are deleted because this one stays. */
internal sealed interface CopyFile {
    /** The file opened. [readable]: bytes of it could be read, not only its entry found. */
    data class Opened(val stamp: FileStamp, val readable: Boolean) : CopyFile

    /** Nothing is there any more: a library row can outlive its file. */
    data object Gone : CopyFile

    /** It may be there, but nothing about it could be learnt. */
    data object Unknown : CopyFile
}

/**
 * What tells one file from another. [inode] alone is not enough: Android 7 numbers "a.mp3" and "A.mp3", one file on
 * its storage, apart, and one file seen through two mounts may get two numbers. [path] is where the file is with links
 * resolved, null where the platform does not say. Times are in nanoseconds, as exact as the platform has them.
 */
internal data class FileStamp(
    val inode: Long,
    val sizeBytes: Long,
    val modifiedAt: Long,
    val changedAt: Long,
    val path: String?,
) {
    /** Whether both may be one file. In doubt yes: then nothing is deleted. */
    fun mayBeSameFileAs(other: FileStamp): Boolean {
        if (path != null && path.equals(other.path, ignoreCase = true)) return true
        if (sizeBytes != other.sizeBytes) return false
        if (inode == other.inode) return true
        // On a card (exFAT, FAT) the change time is the modification time again and tells nothing; two places on one
        // volume do. Through two mounts one file has two places, so there only the times are left to go by.
        if (modifiedAt == changedAt && other.modifiedAt == other.changedAt && isOnVolumeOf(other)) return false
        val name = path?.substringAfterLast('/')
        return modifiedAt == other.modifiedAt && changedAt == other.changedAt &&
            (name == null || other.path == null || name.equals(other.path.substringAfterLast('/'), ignoreCase = true))
    }

    /** Whether both paths are known and start at one storage volume, "/storage/1234-ABCD". */
    private fun isOnVolumeOf(other: FileStamp): Boolean {
        val volume = path?.split('/', limit = 4)?.takeIf { it.size == 4 && it[1] == "storage" }?.get(2) ?: return false
        return other.path?.startsWith("/storage/$volume/", ignoreCase = true) == true
    }
}

/**
 * Whether the copies [going] may be deleted because [kept] stays: [kept] was opened and read, and is none of them
 * under another name or another library row. A copy already gone does not matter; one that cannot be told from
 * [kept] does.
 */
internal fun isSafeToKeepOnly(kept: CopyFile, going: List<CopyFile>): Boolean =
    kept is CopyFile.Opened && kept.readable && going.all { copy ->
        when (copy) {
            is CopyFile.Opened -> !kept.stamp.mayBeSameFileAs(copy.stamp)
            CopyFile.Gone -> true
            CopyFile.Unknown -> false
        }
    }

/** Looks at the files themselves and answers [isSafeToKeepOnly] for them; false also when it could not look. */
internal expect suspend fun keptCopyIsSafe(kept: TrackDescriptor, going: List<TrackDescriptor>): Boolean
