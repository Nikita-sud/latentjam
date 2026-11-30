/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import platform.Foundation.NSCachesDirectory
import platform.Foundation.NSData
import platform.Foundation.timeIntervalSince1970
import platform.Foundation.NSFileManager
import platform.Foundation.NSSearchPathForDirectoriesInDomains
import platform.Foundation.NSTemporaryDirectory
import platform.Foundation.NSURL
import platform.Foundation.NSUUID
import platform.Foundation.NSUserDomainMask
import kotlin.test.Test
import kotlin.test.assertFalse
import kotlin.test.assertTrue

@OptIn(kotlinx.cinterop.ExperimentalForeignApi::class)
class PickedDocumentCopyTest {
    private val manager = NSFileManager.defaultManager

    @Test
    fun thePickersCopyInTheTemporaryDirectoryIsRemovedAfterItIsRead() {
        val folder = NSTemporaryDirectory() + "latentjam-picked-${NSUUID().UUIDString}"
        assertTrue(manager.createDirectoryAtPath(folder, true, null, null))
        val path = "$folder/backup.latentjam"
        try {
            assertTrue(manager.createFileAtPath(path, NSData(), null))

            discardPickersCopy(NSURL.fileURLWithPath(path))

            assertFalse(manager.fileExistsAtPath(path))
        } finally {
            manager.removeItemAtPath(folder, null)
        }
    }

    @Test
    fun aFileThatIsNotThePickersCopyStays() {
        val caches = NSSearchPathForDirectoriesInDomains(NSCachesDirectory, NSUserDomainMask, true).first() as String
        val path = "$caches/latentjam-picked-${NSUUID().UUIDString}.m3u"
        try {
            assertTrue(manager.createFileAtPath(path, NSData(), null))

            discardPickersCopy(NSURL.fileURLWithPath(path))

            assertTrue(manager.fileExistsAtPath(path))
        } finally {
            manager.removeItemAtPath(path, null)
        }
    }

    @Test
    fun aStagedBackupLeftByAnAppThatWasKilledIsSweptAndAFreshOneStays() {
        val folder = NSTemporaryDirectory() + "latentjam-sweep-${NSUUID().UUIDString}"
        assertTrue(manager.createDirectoryAtPath(folder, true, null, null))
        try {
            val staged = "$folder/latentjam-backup-1700000000000.ljbackup"
            val other = "$folder/Road trip.m3u8"
            assertTrue(manager.createFileAtPath(staged, NSData(), null))
            assertTrue(manager.createFileAtPath(other, NSData(), null))
            val now = platform.Foundation.NSDate().timeIntervalSince1970

            // Written a moment ago: a sheet may still be open on it.
            sweepStaleBackupScratch(folder, nowSeconds = now)
            assertTrue(manager.fileExistsAtPath(staged))

            // Two hours on, nothing can be waiting for it; a file of another name is not this sweep's.
            sweepStaleBackupScratch(folder, nowSeconds = now + 7200.0)
            assertFalse(manager.fileExistsAtPath(staged))
            assertTrue(manager.fileExistsAtPath(other))
        } finally {
            manager.removeItemAtPath(folder, null)
        }
    }

    @Test
    fun anInterruptedImportPartialLeftByAnAppThatWasKilledIsSweptAndAFreshOneStays() {
        val folder = NSTemporaryDirectory() + "latentjam-import-sweep-${NSUUID().UUIDString}"
        assertTrue(manager.createDirectoryAtPath(folder, true, null, null))
        try {
            val partial = "$folder/.${NSUUID().UUIDString}.partial"
            val song = "$folder/Song.m4a"
            val nonHiddenPartial = "$folder/Song.partial"
            assertTrue(manager.createFileAtPath(partial, NSData(), null))
            assertTrue(manager.createFileAtPath(song, NSData(), null))
            assertTrue(manager.createFileAtPath(nonHiddenPartial, NSData(), null))
            val now = platform.Foundation.NSDate().timeIntervalSince1970

            // Fresh staging file from an in-flight import stays untouched.
            sweepStaleImportPartials(folder, nowSeconds = now)
            assertTrue(manager.fileExistsAtPath(partial))

            // Stale staging file (> 1 hour old) is removed; imported tracks and other files stay.
            sweepStaleImportPartials(folder, nowSeconds = now + 7200.0)
            assertFalse(manager.fileExistsAtPath(partial))
            assertTrue(manager.fileExistsAtPath(song))
            assertTrue(manager.fileExistsAtPath(nonHiddenPartial))
        } finally {
            manager.removeItemAtPath(folder, null)
        }
    }
}
