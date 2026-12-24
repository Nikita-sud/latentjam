/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.library

import io.github.nikitasud.latentjam.library.tags.ByteArraySink
import io.github.nikitasud.latentjam.library.tags.OggFixtures
import io.github.nikitasud.latentjam.library.tags.OggPages
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import kotlinx.cinterop.ExperimentalForeignApi
import platform.Foundation.NSFileManager
import platform.Foundation.NSTemporaryDirectory
import platform.Foundation.NSUUID
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertTrue

/** What a scan reads out of one imported file, format by format. Every file here is silent and made in the test. */
@OptIn(ExperimentalForeignApi::class)
class IosImportedTagsTest {
    private val manager = NSFileManager.defaultManager

    /** The song a scan finds in a folder that holds [bytes] as [name] and nothing else; no cache is kept. */
    private fun scanned(name: String, bytes: ByteArray): TrackDescriptor {
        val root = NSTemporaryDirectory() + "latentjam-tags-test-${NSUUID().UUIDString}"
        assertTrue(manager.createDirectoryAtPath(root, true, null, null))
        try {
            assertTrue(manager.createFileAtPath("$root/$name", bytes.toNSData(), null))
            return IosMusicLibrary(caches = { null }).scan(root).single()
        } finally {
            manager.removeItemAtPath(root, null)
        }
    }

    /** One 20 ms Opus packet of silence, padded to about [size] bytes when that is more than the three it needs. */
    private fun silentPacket(size: Int): ByteArray {
        if (size <= 3) return byteArrayOf(0xF8.toByte(), 0xFF.toByte(), 0xFE.toByte())
        val padding = size - 4
        val packet = ByteArraySink()
        packet.write(byteArrayOf(0xFB.toByte(), 0x41))
        // The padding's length: a 255 stands for 254 bytes and one more length byte.
        var left = padding
        while (left >= 255) {
            packet.write(byteArrayOf(0xFF.toByte()))
            left -= 254
        }
        packet.write(byteArrayOf(left.toByte(), 0xFF.toByte(), 0xFE.toByte()))
        packet.write(ByteArray(padding))
        return packet.toByteArray()
    }

    /** A silent Opus file of [seconds] with [comments] in this order; [packetSize] by the second sets its bitrate. */
    private fun silentOpus(
        seconds: Int,
        comments: List<Pair<String, String>>,
        packetSize: (Int) -> Int = { 3 },
    ): ByteArray {
        val out = ByteArraySink()
        val head = OggFixtures.opusHead()
        out.write(OggPages.serialize(0x02, 0L, OggFixtures.SERIAL, 0, OggPages.lacingOf(head.size), head))
        val tags = OggFixtures.opusTags(*comments.toTypedArray())
        out.write(OggPages.serialize(0, 0L, OggFixtures.SERIAL, 1, OggPages.lacingOf(tags.size), tags))
        for (second in 0 until seconds) {
            val packet = silentPacket(packetSize(second))
            val one = OggPages.lacingOf(packet.size)
            val lacing = IntArray(one.size * PACKETS_A_SECOND) { one[it % one.size] }
            val payload = ByteArraySink()
            repeat(PACKETS_A_SECOND) { payload.write(packet) }
            val last = if (second == seconds - 1) 0x04 else 0
            val granule = (second + 1) * 48_000L
            out.write(OggPages.serialize(last, granule, OggFixtures.SERIAL, second + 2, lacing, payload.toByteArray()))
        }
        return out.toByteArray()
    }

    @Test
    fun theArtistIsReadWhereverTheAlbumArtistStands() {
        val albumArtistFirst = listOf(
            "ALBUM" to "Compilation", "ALBUMARTIST" to "Various Artists", "ARTIST" to "Singer", "TITLE" to "Song",
        )
        for (comments in listOf(albumArtistFirst, albumArtistFirst.reversed())) {
            val track = scanned("song.opus", silentOpus(2, comments))
            assertEquals("Singer", track.artist)
            assertEquals("Various Artists", track.albumArtist)
        }
    }

    @Test
    fun theAlbumArtistStandsInForAMissingArtist() {
        val track = scanned("song.opus", silentOpus(2, listOf("ALBUM" to "Album", "ALBUMARTIST" to "Band")))
        assertEquals("Band", track.artist)
    }

    @Test
    fun theFirstOfSeveralCommentsOfOneNameIsTheArtist() {
        val comments = listOf("ALBUM" to "Album", "ARTIST" to "First", "ARTIST" to "Second")
        assertEquals("First", scanned("song.opus", silentOpus(2, comments)).artist)
    }

    @Test
    fun aDateThatNamesNoYearLeavesTheYearToTheYearComment() {
        val comments = listOf("ALBUM" to "Album", "YEAR" to "1994", "DATE" to "May 1994")
        assertEquals(1994, scanned("song.opus", silentOpus(2, comments)).year)
    }

    @Test
    fun anOpusFileOfUnevenBitrateHasItsTrueLength() {
        // Quiet, then loud: by the bitrate of the start alone this lasts several minutes, the other way round half of it.
        for (packetSize in listOf<(Int) -> Int>({ if (it < 20) 3 else 600 }, { if (it < 20) 600 else 3 })) {
            val track = scanned("song.opus", silentOpus(40, listOf("ALBUM" to "Album"), packetSize))
            val length = assertNotNull(track.durationMs)
            assertTrue(length in 39_900L..40_100L, "$length ms")
        }
    }

    @Test
    fun onlyAFileWithNothingButZerosAtItsEndEndsBlank() {
        val path = NSTemporaryDirectory() + "latentjam-blank-test-${NSUUID().UUIDString}.opus"
        fun blank(bytes: ByteArray): Boolean {
            assertTrue(manager.createFileAtPath(path, bytes.toNSData(), null))
            return endsBlank(path)
        }
        val song = silentOpus(2, listOf("ALBUM" to "Album"))
        try {
            assertFalse(blank(song))
            assertFalse(blank(song + ByteArray(1_000)))
            assertTrue(blank(song + ByteArray(70_000)))
            assertFalse(blank(ByteArray(0)))
        } finally {
            manager.removeItemAtPath(path, null)
        }
        assertFalse(endsBlank(path))
    }

    @Test
    fun aDownloadThatStoppedShortIsStillListed() {
        val song = silentOpus(2, listOf("ALBUM" to "Album", "TITLE" to "Song"))
        assertEquals("Song", scanned("song.opus", song + ByteArray(300_000)).title)
    }

    private companion object {
        const val PACKETS_A_SECOND = 50
    }
}
