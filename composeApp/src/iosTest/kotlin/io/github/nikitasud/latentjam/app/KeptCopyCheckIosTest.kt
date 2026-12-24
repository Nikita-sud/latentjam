/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlinx.cinterop.ExperimentalForeignApi
import kotlinx.cinterop.addressOf
import kotlinx.cinterop.usePinned
import kotlinx.coroutines.test.runTest
import platform.Foundation.NSData
import platform.Foundation.NSFileManager
import platform.Foundation.NSTemporaryDirectory
import platform.Foundation.NSURL
import platform.Foundation.NSUUID
import platform.Foundation.dataWithBytes
import platform.Foundation.writeToFile
import kotlin.test.AfterTest
import kotlin.test.Test
import kotlin.test.assertFalse
import kotlin.test.assertTrue

@OptIn(ExperimentalForeignApi::class)
class KeptCopyCheckIosTest {
    private val manager = NSFileManager.defaultManager
    private val root = NSTemporaryDirectory().trimEnd('/') + "/kept-copy-" + NSUUID().UUIDString

    init {
        assertTrue(manager.createDirectoryAtPath(root, true, null, null))
    }

    @AfterTest
    fun cleanUp() {
        manager.removeItemAtPath(root, null)
    }

    private fun write(name: String, bytes: ByteArray): TrackDescriptor {
        val data = if (bytes.isEmpty()) NSData() else bytes.usePinned { NSData.dataWithBytes(it.addressOf(0), bytes.size.toULong()) }
        assertTrue(data.writeToFile("$root/$name", true))
        return at(name)
    }

    private fun at(name: String) =
        TrackDescriptor(id = TrackId(name), audioUri = NSURL.fileURLWithPath("$root/$name").absoluteString)

    /** One second of silence. */
    private fun wave(): ByteArray {
        val bytes = ByteArray(44 + 16_000)
        fun word(offset: Int, value: Int, count: Int = 4) {
            repeat(count) { bytes[offset + it] = (value ushr (8 * it)).toByte() }
        }
        fun text(offset: Int, value: String) { value.encodeToByteArray().copyInto(bytes, offset) }
        text(0, "RIFF"); word(4, bytes.size - 8); text(8, "WAVE")
        text(12, "fmt "); word(16, 16); word(20, 1, 2); word(22, 1, 2)
        word(24, 8_000); word(28, 16_000); word(32, 2, 2); word(34, 16, 2)
        text(36, "data"); word(40, bytes.size - 44)
        return bytes
    }

    @Test
    fun onlyARealSecondFileLetsACopyGo() = runTest {
        val kept = write("kept song.wav", wave())
        val copy = write("copy.wav", wave())
        assertTrue(keptCopyIsSafe(kept, listOf(copy)))
        assertTrue(keptCopyIsSafe(kept, listOf(copy, at("gone.wav"))))

        assertFalse(keptCopyIsSafe(at("gone.wav"), listOf(copy)))
        assertFalse(keptCopyIsSafe(write("empty.wav", ByteArray(0)), listOf(copy)))
        assertFalse(keptCopyIsSafe(TrackDescriptor(id = TrackId("none")), listOf(copy)))

        assertTrue(manager.createSymbolicLinkAtPath("$root/link.wav", "$root/copy.wav", null))
        assertFalse(keptCopyIsSafe(at("link.wav"), listOf(copy)))
        assertFalse(keptCopyIsSafe(copy, listOf(at("link.wav"))))
    }

    @Test
    fun aSongOfTheMusicLibraryIsKeptOnTheWordOfItsSound() = runTest {
        // The simulator has no Music library; its songs are read through the same asset reader as this file.
        val sound = write("sound.wav", wave())
        val copy = write("copy.wav", wave())
        assertTrue(keptCopyIsSafe(TrackDescriptor(id = TrackId("ios-media:1"), audioUri = sound.audioUri), listOf(copy)))
        assertFalse(keptCopyIsSafe(TrackDescriptor(id = TrackId("ios-media:2"), audioUri = at("gone.wav").audioUri), listOf(copy)))
        assertFalse(keptCopyIsSafe(TrackDescriptor(id = TrackId("ios-media:3")), listOf(copy)))
        val text = write("text.wav", "not a sound at all".encodeToByteArray())
        assertFalse(keptCopyIsSafe(TrackDescriptor(id = TrackId("ios-media:4"), audioUri = text.audioUri), listOf(copy)))
    }
}
