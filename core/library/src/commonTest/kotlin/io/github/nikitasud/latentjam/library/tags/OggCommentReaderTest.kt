/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.library.tags

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

class OggCommentReaderTest {

    /** A file read front to back that remembers how much was loaded, in all and at once. */
    private class Counting(private val bytes: ByteArray) : GenreTags.ByteSource {
        private var position = 4
        var total = 0L
        var largest = 0
        override fun read(count: Int): ByteArray? =
            if (count > bytes.size - position) null else readUpTo(count)
        override fun readUpTo(count: Int): ByteArray {
            total += count
            largest = maxOf(largest, count)
            val end = position + minOf(count, bytes.size - position)
            return bytes.copyOfRange(position, end).also { position = end }
        }
        override fun skip(count: Long): Boolean {
            if (count > bytes.size - position) return false
            position += count.toInt()
            return true
        }
    }

    private fun read(file: ByteArray, maxEntry: Int = 1 shl 16, maxTotal: Int = 1 shl 18, wanted: (String) -> Boolean = { true }) =
        OggCommentReader.read(Counting(file), maxEntry, maxTotal, wanted)

    private val incomplete = GenreTags.INCOMPLETE to ""

    private fun picture(chars: Int) = "METADATA_BLOCK_PICTURE" to "A".repeat(chars)

    @Test
    fun aCoverOfManyPagesIsPassedOverUnread() {
        val file = OggFixtures.paged(OggFixtures.opusTags("TITLE" to "Song", picture(8_000_000), "LYRICS" to "la la", "GENRE" to "Rock"))
        val source = Counting(file)
        assertEquals(
            listOf("TITLE" to "Song", "LYRICS" to "la la", "GENRE" to "Rock"),
            OggCommentReader.read(source, 1 shl 16, 1 shl 18),
        )
        assertTrue(source.largest <= 255 * 255, "one page at a time, not ${source.largest} bytes")
        assertTrue(source.total < 200_000, "read ${source.total} of ${file.size} bytes")
    }

    @Test
    fun everyPageSizeAndAlignmentReadsTheSame() {
        for (segments in listOf(1, 2, 16, 254, 255)) for (length in listOf(0, 244, 250, 255, 256, 5_000, 70_000)) {
            val file = OggFixtures.paged(OggFixtures.opusTags(picture(length), "A" to "x".repeat(length % 60_000), "B" to "end"), segments)
            assertEquals(listOf("A" to "x".repeat(length % 60_000), "B" to "end"), read(file), "$segments segments, $length bytes")
        }
    }

    @Test
    fun vorbisIsReadToo() {
        assertEquals(listOf("TITLE" to "Song", "GENRE" to "Rock"), read(OggFixtures.vorbis("TITLE" to "Song", picture(200_000), "GENRE" to "Rock")))
    }

    @Test
    fun pagesOfAnotherStreamInBetweenArePassedOver() {
        val other = OggPages.serialize(0, 0, 77, 5, OggPages.lacingOf(3_000), ByteArray(3_000) { 'x'.code.toByte() })
        val packet = OggFixtures.opusTags("TITLE" to "Song", picture(100_000), "GENRE" to "Rock")
        assertEquals(listOf("TITLE" to "Song", "GENRE" to "Rock"), read(OggFixtures.paged(packet, 16, between = other)))
    }

    @Test
    fun ofAChainedFileTheFirstLinkIsRead() {
        val first = OggFixtures.opus("TITLE" to "One")
        assertEquals(listOf("TITLE" to "One"), read(first + OggFixtures.opus("TITLE" to "Two")))
        // The first link breaks off inside its comments: the next link's pages are not the rest of them.
        val packet = OggFixtures.opusTags("TITLE" to "One", "NOTE" to "x".repeat(9_000), "GENRE" to "Rock")
        val pages = OggFixtures.paged(packet, segmentsPerPage = 10)
        val cut = pages.copyOf(pages.size / 2).let { half -> half.copyOf(lastPageStart(half)) }
        assertEquals(listOf("TITLE" to "One", incomplete), read(cut + OggFixtures.opus("TITLE" to "Two")))
    }

    private fun lastPageStart(bytes: ByteArray): Int =
        (bytes.size - 4 downTo 0).first { bytes.decodeToString(it, it + 4) == "OggS" }

    @Test
    fun aHeaderCutShortGivesWhatCameBefore() {
        val file = OggFixtures.paged(OggFixtures.opusTags("TITLE" to "Song", picture(100_000), "GENRE" to "Rock"))
        assertEquals(listOf("TITLE" to "Song", incomplete), read(file.copyOf(50_000)))
        assertEquals(listOf("TITLE" to "Song", incomplete), read(file.copyOf(file.size - 2)))
        // Wherever it is cut, it is read without failing.
        val small = OggFixtures.paged(OggFixtures.opusTags("TITLE" to "Song", "GENRE" to "Rock"), segmentsPerPage = 1)
        for (size in 4..small.size) read(small.copyOf(size))
    }

    private fun le32(value: Long) = ByteArray(4) { (value ushr (8 * it)).toByte() }

    @Test
    fun aLengthTheHeaderCannotHoldAsksForNoMemory() {
        val head = "OpusTags".encodeToByteArray() + le32(1) + "v".encodeToByteArray() + le32(3)
        val title = "TITLE=Song".encodeToByteArray()
        for (length in listOf(0x7FFFFFFFL, 0xFFFFFFFFL, 1_000_000L, 60_000L)) {
            val source = Counting(OggFixtures.paged(head + le32(title.size.toLong()) + title + le32(length) + "LYRICS=x".encodeToByteArray()))
            assertEquals(listOf("TITLE" to "Song", incomplete), OggCommentReader.read(source, 1 shl 16, 1 shl 18), "$length")
            assertTrue(source.largest < 1_000)
        }
        // A vendor, or a number of comments, that cannot be.
        assertNull(read(OggFixtures.paged("OpusTags".encodeToByteArray() + le32(0xFFFFFFFFL) + ByteArray(50))))
        assertNull(read(OggFixtures.paged("OpusTags".encodeToByteArray() + le32(0) + le32(0xFFFFFFFFL) + ByteArray(50))))
    }

    @Test
    fun whatIsHeldInAllIsBounded() {
        val entries = List(20) { "K$it" to "x".repeat(20_000) }
        val file = OggFixtures.paged(OggFixtures.opusTags(*entries.toTypedArray(), "GENRE" to "Rock"))
        val read = assertNotNull(read(file, maxTotal = 100_000))
        // What fits is kept, the last short one included, and the list says that it is not whole.
        assertEquals(listOf("K0", "K1", "K2", "K3", "GENRE", GenreTags.INCOMPLETE), read.map { it.first })
        // An entry over the limit for one is passed over like a picture: the rest is known.
        val long = OggFixtures.paged(OggFixtures.opusTags("LYRICS" to "x".repeat(70_000), "GENRE" to "Rock"))
        assertEquals(listOf("GENRE" to "Rock"), read(long))
        assertEquals(listOf("GENRE" to "Rock"), read(file, wanted = { it == "GENRE" }))
    }

    @Test
    fun pagesThatHoldNothingHaveAnEnd() {
        val empty = OggPages.serialize(1, -1, OggFixtures.SERIAL, 0, IntArray(0), ByteArray(0))
        val opened = OggFixtures.paged(OggFixtures.opusTags("TITLE" to "Song", "NOTE" to "x".repeat(300)), segmentsPerPage = 1)
        val sink = ByteArraySink()
        sink.write(opened.copyOf(lastPageStart(opened)))
        repeat(200_000) { sink.write(empty) }
        val source = Counting(sink.toByteArray())
        assertEquals(listOf("TITLE" to "Song", incomplete), OggCommentReader.read(source, 1 shl 16, 1 shl 18))
        assertTrue(source.total < 70_000L * 27, "stopped after ${source.total} bytes")
    }

    @Test
    fun aFileWithoutACommentHeaderHasNone() {
        val head = ByteArray(40) { 1 }
        val audio = List(300) { ByteArray(4_000) { i -> i.toByte() } }
        assertNull(read(OggFixtures.stream(head, audio)))
        assertNull(read("OggS".encodeToByteArray()))
        assertNull(read("OggS".encodeToByteArray() + ByteArray(100)))
    }
}
