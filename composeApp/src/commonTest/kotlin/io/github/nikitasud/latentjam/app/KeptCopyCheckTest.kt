/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import kotlin.test.Test
import kotlin.test.assertFalse
import kotlin.test.assertTrue

/** When the other copies of a song may be deleted because one stays. */
class KeptCopyCheckTest {
    private fun stamp(
        inode: Long,
        path: String?,
        size: Long = 5_000,
        modifiedAt: Long = 100,
        changedAt: Long = inode,
    ) = FileStamp(inode, size, modifiedAt, changedAt, path)

    private fun opened(stamp: FileStamp, readable: Boolean = true) = CopyFile.Opened(stamp, readable)

    private val kept = stamp(1, "/storage/emulated/0/Music/Song.mp3")

    @Test
    fun aKeptFileThatWasReadLetsOtherFilesGo() {
        // An exact copy too: same length, same date, another file.
        val copy = opened(stamp(2, "/storage/emulated/0/Download/Song.mp3"))
        assertTrue(isSafeToKeepOnly(opened(kept), listOf(copy, CopyFile.Gone)))
        // What goes need not be readable: a damaged copy is a good one to delete.
        assertTrue(isSafeToKeepOnly(opened(kept), listOf(copy.copy(readable = false))))
    }

    @Test
    fun copiesOfOneNameAndDateOnACardAreTwoFiles() {
        // exFAT and FAT keep no change time of their own: it is the modification time again, the same for both copies.
        fun onCard(inode: Long, path: String?) = opened(stamp(inode, path, modifiedAt = 100, changedAt = 100))
        val song = onCard(1, "/storage/1234-ABCD/Music/Album/Song.mp3")
        assertTrue(isSafeToKeepOnly(song, listOf(onCard(2, "/storage/1234-ABCD/Music/Best of/Song.mp3"))))
        // Seen through another mount, or at a place nobody told, it may still be the one file.
        assertFalse(isSafeToKeepOnly(song, listOf(onCard(2, "/mnt/media_rw/1234-ABCD/Music/Album/Song.mp3"))))
        assertFalse(isSafeToKeepOnly(song, listOf(onCard(2, null))))
    }

    @Test
    fun aKeptFileThatIsGoneOrCannotBeReadKeepsEveryCopy() {
        val copy = opened(stamp(2, "/storage/emulated/0/Download/Song.mp3"))
        assertFalse(isSafeToKeepOnly(CopyFile.Gone, listOf(copy)))
        assertFalse(isSafeToKeepOnly(CopyFile.Unknown, listOf(copy)))
        assertFalse(isSafeToKeepOnly(opened(kept, readable = false), listOf(copy)))
    }

    @Test
    fun oneFileUnderTwoRowsIsNotTwoCopies() {
        val others = listOf(
            // A link, or a second mount that keeps the numbers.
            stamp(1, "/storage/emulated/0/Links/Other.mp3"),
            // Storage that ignores case, numbered per spelling (Android 7).
            stamp(7, "/storage/emulated/0/music/SONG.mp3"),
            // A second mount that numbers files itself.
            stamp(7, "/storage/1234-ABCD/Music/Song.mp3", changedAt = kept.changedAt),
            stamp(1, null),
        )
        val another = opened(stamp(2, "/storage/emulated/0/Download/Song.mp3"))
        others.forEach { same ->
            assertFalse(isSafeToKeepOnly(opened(kept), listOf(another, opened(same))), same.toString())
        }
    }

    @Test
    fun aCopyNobodyCouldLookAtMayBeTheKeptFile() {
        assertFalse(isSafeToKeepOnly(opened(kept), listOf(CopyFile.Unknown)))
    }
}
