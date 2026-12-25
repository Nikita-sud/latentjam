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
    fun `a genre number of an opened file is shown as its name`() {
        assertEquals("Rock", genreNames("(17)"))
        assertEquals("Rock", genreNames("17"))
        assertEquals("Heavy Metal", genreNames("(137)"))
        assertEquals("Trip Hop; Jazz", genreNames(" Trip Hop / Jazz "))
        assertNull(genreNames(null))
        assertNull(genreNames("  "))
    }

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
    fun `the copy before stays until the new track has started`() {
        val first = cache.keep(stage(byteArrayOf(1, 2, 3)), info, null)
        val second = cache.keep(stage(byteArrayOf(4, 5, 6)), info, null)

        // The first may still be playing, and the second may never start.
        assertNotNull(cache.entry(first.id))
        assertNotNull(cache.entry(second.id))

        cache.retainOnly(second.id)

        assertNull(cache.entry(first.id))
        assertNotNull(cache.entry(second.id))
        assertEquals(1, File(root, "external-track").listFiles()!!.size)
    }

    @Test
    fun `letting go of the older copies leaves a copy under way and ignores an unknown id`() {
        val kept = cache.keep(stage(byteArrayOf(1, 2, 3)), info, null)
        val underWay = stage(byteArrayOf(7, 8, 9))

        cache.retainOnly("ext:" + "0".repeat(32))
        cache.retainOnly("12345")
        assertNotNull(cache.entry(kept.id))

        cache.retainOnly(kept.id)
        assertTrue(underWay.file.isFile)
        assertNotNull(cache.entry(kept.id))
    }

    @Test
    fun `the added mark outlives the process and a second opening of the same file`() {
        val kept = cache.keep(stage(byteArrayOf(1, 2, 3)), info, cover = byteArrayOf(9))
        assertTrue(!kept.info.addedToLibrary)

        assertTrue(cache.markAdded(kept.id))
        assertTrue(cache.markAdded(kept.id))

        val afterRestart = TemporaryTrackCache(File(root, "external-track"))
        val restored = assertNotNull(afterRestart.entry(kept.id))
        assertTrue(restored.info.addedToLibrary)
        assertEquals("Song", restored.info.title)
        assertNotNull(restored.cover)
        assertEquals(listOf("audio", "cover", "info.properties"), restored.audio.parentFile!!.list()!!.sorted())

        val again = afterRestart.keep(stage(byteArrayOf(1, 2, 3)), info, null)
        assertTrue(again.info.addedToLibrary)
        assertTrue(assertNotNull(afterRestart.entry(kept.id)).info.addedToLibrary)

        val other = afterRestart.keep(stage(byteArrayOf(4, 5, 6)), info, null)
        assertTrue(!other.info.addedToLibrary)
    }

    @Test
    fun `the same file opened again leaves the audio that may be playing where it is`() {
        val first = cache.keep(stage(byteArrayOf(1, 2, 3)), info, cover = byteArrayOf(9))
        val playing = first.audio.inputStream()
        val keptAt = first.audio.lastModified()

        val again = cache.keep(stage(byteArrayOf(1, 2, 3)), info.copy(title = "Retagged"), cover = null)

        assertEquals(first.audio, again.audio)
        assertEquals(keptAt, again.audio.lastModified())
        assertContentEquals(byteArrayOf(1, 2, 3), playing.use { it.readBytes() })
        val restored = assertNotNull(cache.entry(first.id))
        assertEquals("Retagged", restored.info.title)
        assertNull(restored.cover)
        assertEquals(listOf("audio", "info.properties"), first.audio.parentFile!!.list()!!.sorted())
        assertEquals(1, File(root, "external-track").listFiles()!!.size)
    }

    @Test
    fun `copies no queue names are released and one kept a moment ago stays`() {
        val old = cache.keep(stage(byteArrayOf(1, 2, 3)), info, null)
        val fresh = cache.keep(stage(byteArrayOf(4, 5, 6)), info, null)
        val underWay = stage(byteArrayOf(7, 8, 9))
        val now = System.currentTimeMillis()
        old.audio.parentFile!!.listFiles()!!.forEach { it.setLastModified(now - 120_000) }

        cache.releaseUnused(keptBefore = now - 60_000)

        assertNull(cache.entry(old.id))
        assertNotNull(cache.entry(fresh.id))
        assertTrue(underWay.file.isFile)

        cache.releaseUnused(keptBefore = now + 60_000)
        assertNull(cache.entry(fresh.id))
        assertTrue(underWay.file.isFile)
    }

    @Test
    fun `a launch lets go of what the saved session does not name and of copies cut short long ago`() {
        val wanted = cache.keep(stage(byteArrayOf(1, 2, 3)), info, null)
        val orphan = cache.keep(stage(byteArrayOf(4, 5, 6)), info, null)
        val fresh = cache.keep(stage(byteArrayOf(7, 8, 9)), info, null)
        val cutShort = stage(byteArrayOf(1, 1, 1))
        val underWay = stage(byteArrayOf(2, 2, 2))
        val now = System.currentTimeMillis()
        listOf(wanted, orphan).forEach { kept -> kept.audio.parentFile!!.listFiles()!!.forEach { it.setLastModified(now - 600_000) } }
        cutShort.file.setLastModified(now - 600_000)

        cache.releaseUnused(keptBefore = now - 60_000, keep = setOf(wanted.id, "ext:../outside", "12345"), stagedBefore = now - 120_000)

        assertNotNull(cache.entry(wanted.id))
        assertNull(cache.entry(orphan.id))
        assertNotNull(cache.entry(fresh.id))
        assertTrue(!cutShort.file.exists())
        assertTrue(underWay.file.isFile)
    }

    @Test
    fun `when a copy was kept is the time of its last keeping`() {
        val kept = cache.keep(stage(byteArrayOf(1, 2, 3)), info, null)
        val folder = kept.audio.parentFile!!
        File(folder, "info.properties").setLastModified(1_000_000)
        assertEquals(1_000_000, cache.keptAt(kept.id))

        cache.keep(stage(byteArrayOf(1, 2, 3)), info, null)
        assertTrue(assertNotNull(cache.keptAt(kept.id)) > 1_000_000)
        assertNull(cache.keptAt("ext:" + "0".repeat(32)))
    }

    @Test
    fun `a copy that will not be played is removed alone`() {
        val playing = cache.keep(stage(byteArrayOf(1, 2, 3)), info, null)
        val dropped = cache.keep(stage(byteArrayOf(4, 5, 6)), info, null)

        cache.remove(dropped.id)
        cache.remove("ext:../outside")
        cache.remove("12345")

        assertNull(cache.entry(dropped.id))
        assertNotNull(cache.entry(playing.id))
    }

    @Test
    fun `a new copy leaves the staging file of a copy still under way and takes one cut short long ago`() {
        val underWay = stage(byteArrayOf(1, 2, 3))
        val cutShort = stage(byteArrayOf(4, 5, 6))
        cutShort.file.setLastModified(System.currentTimeMillis() - 600_000)

        val next = stage(byteArrayOf(7, 8, 9))

        assertTrue(underWay.file.isFile)
        assertTrue(!cutShort.file.exists())
        assertTrue(next.file.isFile)
    }

    @Test
    fun `a copy cancelled before it began touches nothing`() {
        val underWay = stage(byteArrayOf(1, 2, 3))
        underWay.file.setLastModified(System.currentTimeMillis() - 600_000)
        assertFailsWith<IllegalStateException> {
            cache.stage(ByteArrayInputStream(byteArrayOf(9)), 1, freeBytes = { Long.MAX_VALUE }, checkActive = { error("cancelled") })
        }
        assertTrue(underWay.file.isFile)
    }

    @Test
    fun `a mark for a copy that is gone is refused`() {
        assertTrue(!cache.markAdded("ext:" + "0".repeat(32)))
        assertTrue(!cache.markAdded("12345"))
    }

    @Test
    fun `a tag or cover too large for memory reads as nothing`() {
        assertNull(readOrNull<String> { throw OutOfMemoryError("a 900 MB cover") })
        assertNull(readOrNull<String> { throw IllegalStateException("a broken tag") })
        assertEquals("tag", readOrNull { "tag" })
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
        assertNull(cache.entry("ext:0123"))

        // A complete copy outside the cache folder, so only the check of the id's shape keeps it out of reach.
        val kept = cache.keep(stage(byteArrayOf(1, 2, 3)), info, null)
        val outside = File(root, "outside").apply { mkdirs() }
        File(root, "external-track/${kept.id.removePrefix("ext:")}").copyRecursively(outside)
        assertTrue(File(root, "external-track/../outside/audio").isFile)
        assertNull(cache.entry("ext:../outside"))
        assertNull(cache.entry("ext:" + kept.id.removePrefix("ext:").uppercase()))
        cache.retainOnly("ext:../outside")
        assertNotNull(cache.entry(kept.id))
        assertTrue(!cache.markAdded("ext:../outside"))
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
