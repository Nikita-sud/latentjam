/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.library

import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlinx.cinterop.ExperimentalForeignApi
import kotlinx.coroutines.test.runTest
import platform.Foundation.NSFileManager
import platform.Foundation.NSTemporaryDirectory
import platform.Foundation.NSUUID
import platform.Foundation.writeToFile
import kotlin.test.AfterTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue

/** What the iOS library says of songs it does not list, over folders of its own and a stand-in for Music.app. */
@OptIn(ExperimentalForeignApi::class)
class IosHiddenAndShadowedTest {
    private val manager = NSFileManager.defaultManager
    private val root = NSTemporaryDirectory().trimEnd('/') + "/lj-not-listed-" + NSUUID().UUIDString
    private val documents = "$root/Documents"
    private var music = emptyList<TrackDescriptor>()
    private val library: IosMusicLibrary

    init {
        for (folder in listOf(documents, "$root/Caches", "$root/Support")) {
            assertTrue(manager.createDirectoryAtPath(folder, true, null, null))
        }
        library = IosMusicLibrary(
            caches = { "$root/Caches" },
            build = "7",
            documents = { documents },
            appSupport = { "$root/Support" },
            deviceSongs = { music },
        )
    }

    @AfterTest
    fun cleanUp() {
        manager.removeItemAtPath(root, null)
    }

    /** A silent 8 kHz mono WAV of 31 seconds: long enough to count as music. */
    private fun import(name: String) {
        val rate = 8000
        val bytes = ByteArray(44 + rate * 2 * 31)
        fun word(offset: Int, value: Int, count: Int = 4) {
            repeat(count) { bytes[offset + it] = (value ushr (8 * it)).toByte() }
        }
        fun text(offset: Int, value: String) { value.encodeToByteArray().copyInto(bytes, offset) }
        text(0, "RIFF"); word(4, bytes.size - 8); text(8, "WAVE")
        text(12, "fmt "); word(16, 16); word(20, 1, 2); word(22, 1, 2)
        word(24, rate); word(28, rate * 2); word(32, 2, 2); word(34, 16, 2)
        text(36, "data"); word(40, bytes.size - 44)
        assertTrue(bytes.toNSData().writeToFile("$documents/$name", true))
    }

    private fun delete(name: String) = assertTrue(manager.removeItemAtPath("$documents/$name", null))

    @Test
    fun aHiddenImportWhoseFileWasDeletedLeavesNoHiddenTracks() = runTest {
        import("Hidden.wav")
        import("Other.wav")
        val hidden = library.tracks().single { it.title == "Hidden" }.id
        library.hide(hidden)
        assertTrue(library.hasHiddenTracks())

        delete("Hidden.wav")
        assertEquals(emptyList(), library.hiddenTracks())
        assertFalse(library.hasHiddenTracks())
        // The id stays on record: the file may be put back.
        assertEquals(setOf(hidden), library.hiddenTrackIds())
    }

    @Test
    fun aHiddenMusicSongIsStillHiddenWhileMusicDoesNotAnswer() = runTest {
        import("Other.wav")
        music = listOf(TrackDescriptor(id = TrackId("ios-media:1"), title = "Song", artist = "Artist", durationMs = 200_000))
        library.hide(TrackId("ios-media:1"))
        music = emptyList()
        assertTrue(library.hasHiddenTracks())
    }
}
