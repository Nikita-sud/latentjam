/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import platform.Foundation.NSCachesDirectory
import platform.Foundation.NSData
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
}
