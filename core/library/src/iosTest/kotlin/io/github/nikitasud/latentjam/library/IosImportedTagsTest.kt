/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.library

import io.github.nikitasud.latentjam.library.tags.Base64Codec
import io.github.nikitasud.latentjam.library.tags.ByteArraySink
import io.github.nikitasud.latentjam.library.tags.FlacPicture
import io.github.nikitasud.latentjam.library.tags.Mp4Fixtures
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
import kotlin.test.assertNull
import kotlin.test.assertTrue

/** What a scan reads out of one imported file, format by format. Every file here is silent and made in the test. */
@OptIn(ExperimentalForeignApi::class)
class IosImportedTagsTest {
    private val manager = NSFileManager.defaultManager

    /** The song a scan finds in a folder that holds [bytes] as [name] and nothing else; no cache is kept. */
    private fun scanned(name: String, bytes: ByteArray, systemReadsOggTags: Boolean = true): TrackDescriptor {
        val root = NSTemporaryDirectory() + "latentjam-tags-test-${NSUUID().UUIDString}"
        assertTrue(manager.createDirectoryAtPath(root, true, null, null))
        try {
            assertTrue(manager.createFileAtPath("$root/$name", bytes.toNSData(), null))
            return IosMusicLibrary(caches = { null }, systemReadsOggTags = systemReadsOggTags).scan(root).single()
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
    fun aShortSongWhoseAlbumIsClearedStaysInTheLibrary() {
        val root = NSTemporaryDirectory() + "latentjam-tags-test-${NSUUID().UUIDString}"
        for (folder in listOf("Documents", "Support")) {
            assertTrue(manager.createDirectoryAtPath("$root/$folder", true, null, null))
        }
        fun write(name: String, vararg comments: Pair<String, String>) =
            assertTrue(manager.createFileAtPath("$root/Documents/$name", silentOpus(2, comments.toList()).toNSData(), null))
        fun library() = IosMusicLibrary(caches = { null }, appSupport = { "$root/Support" })
        fun names(library: IosMusicLibrary) = library.scan("$root/Documents").map { it.id.value }
        try {
            write("skit.opus", "ALBUM" to "Album", "TITLE" to "Skit")
            write("alert.opus", "TITLE" to "Alert")
            val open = library()
            assertEquals(listOf("skit.opus"), names(open))
            write("skit.opus", "TITLE" to "Skit")
            assertEquals(listOf("skit.opus"), names(open))
            // Nor does it go at the next launch, or after an update, which reads every file anew.
            assertEquals(listOf("skit.opus"), names(library()))
            // Deleted, it is forgotten: another file of its name is judged by itself.
            assertTrue(manager.removeItemAtPath("$root/Documents/skit.opus", null))
            assertEquals(emptyList(), names(open))
            write("skit.opus", "TITLE" to "Alert")
            assertEquals(emptyList(), names(library()))
        } finally {
            manager.removeItemAtPath(root, null)
        }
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
    fun anOpusFileHasTheSameTagsWhereTheSystemReadsNone() {
        val comments = listOf(
            "ALBUM" to "Album", "ALBUMARTIST" to "Band", "ARTIST" to "First", "ARTIST" to "Second", "TITLE" to "Song",
            "GENRE" to "Rock", "DATE" to "May 1994", "YEAR" to "1994", "TRACKNUMBER" to "3/12", "DISCNUMBER" to "2",
        )
        for (order in listOf(comments, comments.sortedBy { it.first })) {
            val track = scanned("file.opus", silentOpus(2, order), systemReadsOggTags = false)
            assertEquals("Song", track.title)
            assertEquals("First", track.artist)
            assertEquals("Album", track.album)
            assertEquals("Band", track.albumArtist)
            assertEquals("Rock", track.genre)
            assertEquals(1994, track.year)
            assertEquals(3, track.trackNumber)
            assertEquals(2, track.discNumber)
        }
        val standIn = silentOpus(2, listOf("ALBUM" to "Album", "ALBUMARTIST" to "Band"))
        val track = scanned("file.opus", standIn, systemReadsOggTags = false)
        assertEquals("Band", track.artist)
        assertEquals("file", track.title)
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
    fun aCoverIsFoundWhetherItIsTypedAsTheFrontOneOrAsAnother() {
        // A PNG of one black dot.
        val image = Base64Codec.decode(
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAAAAAA6fptVAAAACklEQVR42mNgAAAAAgABSK+kcQAAAABJRU5ErkJggg==",
        )!!
        val root = NSTemporaryDirectory() + "latentjam-cover-test-${NSUUID().UUIDString}"
        assertTrue(manager.createDirectoryAtPath("$root/caches", true, null, null))
        assertTrue(manager.createDirectoryAtPath("$root/music", true, null, null))
        try {
            for (type in listOf(FlacPicture.FRONT_COVER, FlacPicture.OTHER)) {
                val picture = FlacPicture(type, "image/png", "", 1, 1, 8, 0, image)
                val song = silentOpus(2, listOf("ALBUM" to "Album", "METADATA_BLOCK_PICTURE" to Base64Codec.encode(picture.encode())))
                assertTrue(manager.createFileAtPath("$root/music/$type.opus", song.toNSData(), null))
            }
            assertTrue(manager.createFileAtPath("$root/music/none.opus", silentOpus(2, listOf("ALBUM" to "Album")).toNSData(), null))
            val covers = IosMusicLibrary(caches = { "$root/caches" }).scan("$root/music").associate { it.fileName to it.artworkUri }
            assertNotNull(covers.getValue("3.opus"))
            assertEquals(covers.getValue("3.opus"), covers.getValue("0.opus"))
            assertNull(covers.getValue("none.opus"))
        } finally {
            manager.removeItemAtPath(root, null)
        }
    }

    /** A silent MP3 of 2.6 s behind an ID3v2.[version] tag with an album and [pictures], each a type and its bytes. */
    private fun mp3WithPictures(version: Int, pictures: List<Pair<Int, ByteArray>>): ByteArray {
        // Every body is shorter than 128 bytes, so its size reads the same in ID3v2.3 and in ID3v2.4.
        fun frame(id: String, body: ByteArray) = id.encodeToByteArray() + byteArrayOf(0, 0, 0, body.size.toByte(), 0, 0) + body
        val tag = ByteArraySink()
        tag.write(frame("TALB", byteArrayOf(0) + "Album".encodeToByteArray()))
        for ((type, data) in pictures) {
            tag.write(frame("APIC", byteArrayOf(0) + "image/png".encodeToByteArray() + byteArrayOf(0, type.toByte(), 0) + data))
        }
        val out = ByteArraySink()
        out.write("ID3".encodeToByteArray() + byteArrayOf(version.toByte(), 0, 0))
        out.write(byteArrayOf(0, 0, (tag.size ushr 7).toByte(), (tag.size and 0x7F).toByte()))
        out.write(tag.toByteArray())
        repeat(100) { out.write(SILENT_MP3_FRAME) }
        return out.toByteArray()
    }

    @Test
    fun theCoverOfAnMp3IsTheOneTheTagEditorShowsWhateverOrderItsPicturesAreIn() {
        val image = Base64Codec.decode(
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAAAAAA6fptVAAAACklEQVR42mNgAAAAAgABSK+kcQAAAABJRU5ErkJggg==",
        )!!
        // The same dot three times, told apart by the bytes behind it: a cover's file is named by its bytes.
        val front = FlacPicture.FRONT_COVER to image + byteArrayOf(1)
        val back = 4 to image + byteArrayOf(2)
        val other = FlacPicture.OTHER to image + byteArrayOf(3)
        for (version in listOf(3, 4)) {
            val root = NSTemporaryDirectory() + "latentjam-cover-test-${NSUUID().UUIDString}"
            assertTrue(manager.createDirectoryAtPath("$root/caches", true, null, null))
            assertTrue(manager.createDirectoryAtPath("$root/music", true, null, null))
            try {
                val songs = mapOf(
                    "front" to listOf(front), "back" to listOf(back), "other" to listOf(other),
                    "back-front" to listOf(back, front), "front-back" to listOf(front, back),
                    "other-front" to listOf(other, front), "back-other" to listOf(back, other),
                )
                for ((name, pictures) in songs) {
                    val song = mp3WithPictures(version, pictures)
                    assertTrue(manager.createFileAtPath("$root/music/$name.mp3", song.toNSData(), null))
                }
                val covers = IosMusicLibrary(caches = { "$root/caches" }).scan("$root/music")
                    .associate { it.fileName!!.removeSuffix(".mp3") to it.artworkUri }
                // A picture that is alone is shown whatever its type is.
                val frontCover = assertNotNull(covers["front"])
                val otherCover = assertNotNull(covers["other"])
                assertEquals(3, setOf(frontCover, otherCover, assertNotNull(covers["back"])).size)
                for (name in listOf("back-front", "front-back", "other-front")) {
                    assertEquals(frontCover, covers[name], "$name, ID3v2.$version")
                }
                assertEquals(otherCover, covers["back-other"], "ID3v2.$version")
            } finally {
                manager.removeItemAtPath(root, null)
            }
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

    /** A silent MP3 of 2.6 s behind an ID3v2.2 tag with [frames], all Latin-1. */
    private fun mp3WithOldTag(vararg frames: Pair<String, String>): ByteArray {
        val tag = ByteArraySink()
        for ((id, text) in frames) {
            val body = byteArrayOf(0) + text.encodeToByteArray()
            tag.write(id.encodeToByteArray() + byteArrayOf(0, 0, body.size.toByte()) + body)
        }
        val out = ByteArraySink()
        out.write("ID3".encodeToByteArray() + byteArrayOf(2, 0, 0))
        out.write(byteArrayOf(0, 0, (tag.size ushr 7).toByte(), (tag.size and 0x7F).toByte()))
        out.write(tag.toByteArray())
        repeat(100) { out.write(SILENT_MP3_FRAME) }
        return out.toByteArray()
    }

    @Test
    fun anId3v22TagGivesTrackDiscAlbumArtistYearAndGenre() {
        val track = scanned(
            "song.mp3",
            mp3WithOldTag(
                "TT2" to "Song", "TP1" to "Singer", "TAL" to "Album", "TP2" to "Various Artists",
                "TRK" to "3/12", "TPA" to "2/2", "TYE" to "1987", "TCO" to "(17)",
            ),
        )
        assertEquals("Singer", track.artist)
        assertEquals("Album", track.album)
        assertEquals("Various Artists", track.albumArtist)
        assertEquals(3, track.trackNumber)
        assertEquals(2, track.discNumber)
        assertEquals(1987, track.year)
        assertEquals("Rock", track.genre)
    }

    @Test
    fun anId3v22GenreIsNamedInEveryFormItTakes() {
        for ((written, shown) in listOf("Trip Hop" to "Trip Hop", "17" to "Rock", "(17)" to "Rock", "250" to null)) {
            assertEquals(shown, scanned("song.mp3", mp3WithOldTag("TAL" to "Album", "TCO" to written)).genre, written)
        }
    }

    /** An M4A file without sound whose album is "Album", with [genres] as its other items. */
    private fun m4aWith(vararg genres: ByteArray): ByteArray {
        val header = ByteArray(12) + Mp4Fixtures.be32(1_000) + Mp4Fixtures.be32(1_000) +
            Mp4Fixtures.be32(0x10000) + byteArrayOf(1, 0) + ByteArray(10) +
            listOf(0x10000, 0, 0, 0, 0x10000, 0, 0, 0, 0x40000000).fold(ByteArray(0)) { all, one -> all + Mp4Fixtures.be32(one) } +
            ByteArray(24) + Mp4Fixtures.be32(2)
        val items = listOf(Mp4Fixtures.text("\u00A9alb", "Album"), *genres)
        return Mp4Fixtures.ftyp() +
            Mp4Fixtures.box("moov", Mp4Fixtures.leaf("mvhd", header), Mp4Fixtures.box("udta", Mp4Fixtures.meta(items))) +
            Mp4Fixtures.leaf("mdat", ByteArray(16))
    }

    private fun numericGenre(vararg value: Byte): ByteArray = Mp4Fixtures.box("gnre", Mp4Fixtures.data(0, value))

    @Test
    fun aNumericGenreOfAnM4aFileIsNamed() {
        assertEquals("Rock", scanned("song.m4a", m4aWith(numericGenre(0, 18))).genre)
        assertEquals("Blues", scanned("song.m4a", m4aWith(numericGenre(0, 1))).genre)
    }

    @Test
    fun aNumericGenreThatNamesNothingIsNoGenre() {
        for (value in listOf(numericGenre(0, 0), numericGenre(0, 193.toByte()), numericGenre(1, 44), numericGenre(18))) {
            assertNull(scanned("song.m4a", m4aWith(value)).genre)
        }
    }

    @Test
    fun aWrittenGenreGoesBeforeTheNumericOne() {
        val file = m4aWith(numericGenre(0, 18), Mp4Fixtures.text("\u00A9gen", "Shoegaze"))
        assertEquals("Shoegaze", scanned("song.m4a", file).genre)
    }

    private companion object {
        const val PACKETS_A_SECOND = 50

        /** MPEG-1 Layer III, 128 kbps, 44.1 kHz, 417 bytes a frame; a frame of zeros is silence. */
        val SILENT_MP3_FRAME = byteArrayOf(0xFF.toByte(), 0xFB.toByte(), 0x90.toByte(), 0xC4.toByte()) + ByteArray(413)
    }
}
