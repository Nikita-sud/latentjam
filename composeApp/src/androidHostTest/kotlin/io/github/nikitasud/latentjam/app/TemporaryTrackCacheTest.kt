/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.playback.isTemporary
import java.io.ByteArrayInputStream
import java.io.File
import java.io.InputStream
import java.nio.file.Files
import kotlin.test.AfterTest
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertNotEquals
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

internal class TemporaryTrackCacheTest {

    private val root: File = Files.createTempDirectory("temporary-track").toFile()
    private val cache = TemporaryTrackCache(File(root, "external-track"))
    private val info = TemporaryTrackInfo(
        title = "Song", artist = "Artist", album = "Album", durationMs = 180_000,
        displayName = "song.flac", mimeType = "audio/flac",
    )

    @AfterTest
    fun cleanUp() {
        root.deleteRecursively()
    }

    private fun stage(bytes: ByteArray, declared: Long? = bytes.size.toLong(), free: Long = Long.MAX_VALUE) =
        cache.stage(ByteArrayInputStream(bytes), declared, freeBytes = { free }, checkActive = {})

    @Test
    fun `a kept copy rebuilds the same track after a restart`() {
        val bytes = ByteArray(10_000) { it.toByte() }
        val kept = cache.keep(stage(bytes), info, cover = byteArrayOf(1, 2, 3))

        val restored = assertNotNull(TemporaryTrackCache(File(root, "external-track")).entry(kept.id))
        val track = restored.descriptor()

        assertTrue(track.id.isTemporary)
        assertEquals(kept.id, track.id.value)
        assertEquals("Song", track.title)
        assertEquals("Artist", track.artist)
        assertEquals(180_000L, track.durationMs)
        assertEquals("song.flac", track.fileName)
        assertEquals(10_000L, track.sizeBytes)
        assertEquals("file://${restored.audio.absolutePath}", track.audioUri)
        assertNotNull(track.artworkUri)
        assertContentEquals(bytes, restored.audio.readBytes())
        assertEquals("audio/flac", restored.info.mimeType)
    }

    @Test
    fun `the same file keeps its id and another file gets another`() {
        val first = cache.keep(stage(byteArrayOf(1, 2, 3)), info, null)
        val again = cache.keep(stage(byteArrayOf(1, 2, 3)), info, null)
        val other = cache.keep(stage(byteArrayOf(4, 5, 6)), info, null)

        assertEquals(first.id, again.id)
        assertNotEquals(first.id, other.id)
    }

    @Test
    fun `only the last opened file is kept`() {
        val first = cache.keep(stage(byteArrayOf(1, 2, 3)), info, null)
        val second = cache.keep(stage(byteArrayOf(4, 5, 6)), info, null)

        assertNull(cache.entry(first.id))
        assertNotNull(cache.entry(second.id))
        assertEquals(1, File(root, "external-track").listFiles()!!.size)
    }

    @Test
    fun `a copy the system cleared restores nothing`() {
        val kept = cache.keep(stage(byteArrayOf(1, 2, 3)), info, null)
        File(root, "external-track").deleteRecursively()

        assertNull(cache.entry(kept.id))
    }

    @Test
    fun `ids that are not a kept copy reach nothing`() {
        assertNull(cache.entry("12345"))
        assertNull(cache.entry("ext:../../etc"))
        assertNull(cache.entry("ext:0123"))
    }

    @Test
    fun `a dropped copy leaves nothing behind and the kept one stays`() {
        val kept = cache.keep(stage(byteArrayOf(1, 2, 3)), info, null)
        val staged = stage(byteArrayOf(7, 8, 9))
        cache.drop(staged)

        assertNotNull(cache.entry(kept.id))
        assertEquals(listOf(kept.id.removePrefix("ext:")), File(root, "external-track").list()!!.toList())
    }

    @Test
    fun `a file larger than a track can be is refused before copying`() {
        assertFailsWith<TemporaryCopyRefused> { stage(ByteArray(4), declared = TemporaryTrackCache.MAX_BYTES + 1) }
        assertTrue(File(root, "external-track").listFiles().orEmpty().isEmpty())
    }

    @Test
    fun `a file that would fill the storage is refused`() {
        assertFailsWith<TemporaryCopyRefused> { stage(ByteArray(1_000), free = TemporaryTrackCache.HEADROOM_BYTES) }
    }

    @Test
    fun `an empty file is refused`() {
        assertFailsWith<TemporaryCopyRefused> { stage(ByteArray(0), declared = null) }
        assertTrue(File(root, "external-track").listFiles().orEmpty().isEmpty())
    }

    @Test
    fun `a cancelled copy leaves no staging file`() {
        val endless = object : InputStream() {
            override fun read(): Int = 0
            override fun read(b: ByteArray, off: Int, len: Int): Int = len
        }
        var chunks = 0
        assertFailsWith<IllegalStateException> {
            cache.stage(endless, null, freeBytes = { Long.MAX_VALUE }, checkActive = { check(++chunks < 5) { "cancelled" } })
        }
        assertTrue(File(root, "external-track").listFiles().orEmpty().isEmpty())
    }

    @Test
    fun `the title is the tag or else the file name without its extension`() {
        assertEquals("Tagged", temporaryTrackTitle(" Tagged ", "file.mp3"))
        assertEquals("My Song", temporaryTrackTitle(null, "My Song.mp3"))
        assertEquals("My Song", temporaryTrackTitle("  ", "My Song.opus"))
        assertEquals("noextension", temporaryTrackTitle(null, "noextension"))
        assertEquals(".hidden", temporaryTrackTitle(null, ".hidden"))
        assertNull(temporaryTrackTitle(null, null))
    }

    @Test
    fun `the library type is the probed audio type first`() {
        assertEquals("audio/flac", temporaryTrackMimeType("audio/flac", "application/octet-stream", "audio/mpeg"))
        assertEquals("audio/ogg", temporaryTrackMimeType(null, "application/ogg", null))
        assertEquals("audio/flac", temporaryTrackMimeType(null, "application/x-flac", null))
        assertEquals("audio/mpeg", temporaryTrackMimeType(null, "audio/*", "audio/mpeg"))
        assertNull(temporaryTrackMimeType(null, "application/octet-stream", null))
    }

    @Test
    fun `the library file keeps the given name and gains an extension only where it has none`() {
        assertEquals("song.flac", libraryFileName("song.flac", "Song", "flac"))
        assertEquals("song.opus", libraryFileName("song.opus", "Song", "ogg"))
        assertEquals("track 7.mp3", libraryFileName("track 7", null, "mp3"))
        assertEquals("AC_DC.mp3", libraryFileName(null, "AC/DC", "mp3"))
        assertEquals("Track", libraryFileName(null, null, null))
    }
}
