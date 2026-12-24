/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.library

import io.github.nikitasud.latentjam.library.tags.Id3TestTags
import io.github.nikitasud.latentjam.library.tags.TestFrame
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

    /** What the playlist or Favorites [ids] shows after [scan]: the listed tracks and the shadowed ones, by id. */
    private fun rowsOf(scan: LibraryScan, vararg ids: String): List<String> {
        val byId = (scan.tracks + scan.shadowed).associateBy { it.id.value }
        return ids.mapNotNull { byId[it]?.id?.value }
    }

    @Test
    fun aMusicSongAnImportStandsInForIsListedOnceAndStaysInThePlaylistThatNamesIt() = runTest {
        importTagged("Copy.mp3")
        val copy = library.scan().tracks.single()
        val song = copy.copy(id = TrackId("ios-media:1"), album = "Another album", durationMs = copy.durationMs!! + 500)
        val other = song.copy(id = TrackId("ios-media:2"), title = "Another song")
        music = listOf(song, other)

        val scan = library.scan()
        assertEquals(setOf(copy.id, other.id), scan.tracks.mapTo(HashSet()) { it.id })
        assertEquals(listOf("ios-media:2", "ios-media:1"), rowsOf(scan, "ios-media:2", "ios-media:1", "gone"))
        assertEquals(listOf(song), scan.shadowed)
        assertTrue(song.id in scan.notShown)
        assertEquals(mapOf(song.id to copy.id), scan.listedCopies)
        // The backup describes the id by it; who looks for a song by its tags still finds one copy.
        assertEquals(listOf(song), library.shadowedTracks())
        assertFalse(library.allKnownTracks().any { it.id == song.id })
        assertEquals(emptySet(), library.missingTrackIds(listOf(song.id)))

        delete("Copy.mp3")
        val after = library.scan()
        assertEquals(listOf("ios-media:1"), rowsOf(after, "ios-media:1"))
        assertEquals(setOf(song.id, other.id), after.tracks.mapTo(HashSet()) { it.id })
        assertEquals(emptyList(), after.shadowed)
    }

    @Test
    fun aShadowedSongTheListenerHidOrWhoseSourceIsOffIsShownNowhere() = runTest {
        importTagged("Copy.mp3")
        val copy = library.scan().tracks.single()
        val song = copy.copy(id = TrackId("ios-media:1"))
        music = listOf(song)

        library.hide(song.id)
        assertEquals(emptyList(), library.scan().shadowed)
        // The page of hidden tracks offers it back, as the line in Settings says.
        assertEquals(listOf(song), library.hiddenTracks())
        assertTrue(library.hasHiddenTracks())
        library.unhide(song.id)

        library.setSourceEnabled("ios:music", enabled = false)
        assertEquals(emptyList(), library.scan().shadowed)
        assertEquals(listOf(song), library.shadowedTracks())
    }

    /** An MP3 tagged "Song" by "Artist", 31 seconds and more of silent frames. */
    private fun importTagged(name: String) {
        val tag = Id3TestTags.build(
            3,
            listOf(
                TestFrame("TIT2", Id3TestTags.latin1Body("Song")),
                TestFrame("TPE1", Id3TestTags.latin1Body("Artist")),
            ),
        )
        val frame = byteArrayOf(0xFF.toByte(), 0xFB.toByte(), 0x90.toByte(), 0x00) + ByteArray(413)
        val audio = ByteArray(frame.size * 1300)
        repeat(1300) { frame.copyInto(audio, it * frame.size) }
        assertTrue((tag + audio).toNSData().writeToFile("$documents/$name", true))
    }
}
