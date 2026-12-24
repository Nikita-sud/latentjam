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

internal class Mp4AlbumProbeTest {

    private fun box(type: String, vararg children: ByteArray): ByteArray {
        val body = children.fold(ByteArray(0)) { all, child -> all + child }
        val size = 8 + body.size
        val header = byteArrayOf((size ushr 24).toByte(), (size ushr 16).toByte(), (size ushr 8).toByte(), size.toByte()) +
            ByteArray(4) { (type[it].code and 0xFF).toByte() }
        return header + body
    }

    private fun data(text: String, type: Int = 1) =
        box("data", byteArrayOf(0, 0, 0, type.toByte(), 0, 0, 0, 0), text.encodeToByteArray())

    private val ftyp = box("ftyp", "M4A ".encodeToByteArray(), ByteArray(4))
    private val hdlr = box("hdlr", ByteArray(8), "mdirappl".encodeToByteArray(), ByteArray(9))

    private fun file(vararg items: ByteArray, isoMeta: Boolean = true, before: ByteArray = ByteArray(0)): ByteArray {
        val metaBody = (if (isoMeta) ByteArray(4) else ByteArray(0)) + hdlr + box("ilst", *items)
        return ftyp + before + box("moov", box("mvhd", ByteArray(100)), box("udta", box("meta", metaBody)))
    }

    /** Counts the bytes a probe pulls, so a skipped cover is seen to stay unread. */
    private class Counting(bytes: ByteArray) : RandomAccessSource {
        private val inner = ByteArraySource(bytes)
        var read = 0L
        override val length: Long get() = inner.length
        override fun read(offset: Long, count: Int): ByteArray? = inner.read(offset, count)?.also { read += count }
    }

    private fun be32(value: Long) = byteArrayOf((value ushr 24).toByte(), (value ushr 16).toByte(), (value ushr 8).toByte(), value.toByte())

    private fun timed(mvhd: ByteArray) = ftyp + box("moov", box("mvhd", mvhd), box("udta"))

    @Test
    fun theFilesOwnLengthIsReadFromItsMovieHeader() {
        // Version 0: times, timescale and duration of four bytes each. 44,100 units a second, 9,481,500 units.
        val v0 = ByteArray(4) + ByteArray(8) + be32(44_100) + be32(9_481_500) + ByteArray(80)
        assertEquals(215_000L, Mp4AlbumProbe.read(ByteArraySource(timed(v0)))?.durationMs)
        // Version 1: times and duration of eight bytes; five hours at a fine timescale must not overflow.
        val v1 = byteArrayOf(1, 0, 0, 0) + ByteArray(16) + be32(96_000) + be32(0) + be32(5L * 3600 * 96_000) + ByteArray(80)
        assertEquals(5L * 3600 * 1000, Mp4AlbumProbe.read(ByteArraySource(timed(v1)))?.durationMs)
    }

    @Test
    fun aHeaderThatGivesNoLengthLeavesItUnknown() {
        val zeroTimescale = ByteArray(100)
        val unknown = ByteArray(4) + ByteArray(8) + be32(1000) + be32(0xFFFFFFFFL) + ByteArray(80)
        val absurd = ByteArray(4) + ByteArray(8) + be32(1) + be32(40L * 24 * 3600) + ByteArray(80)
        for (mvhd in listOf(zeroTimescale, unknown, absurd)) {
            val facts = Mp4AlbumProbe.read(ByteArraySource(timed(mvhd)))
            assertNull(facts?.durationMs)
            assertEquals(EmbeddedTagFacts(), facts, "the album answer is unaffected")
        }
        // No movie header at all.
        assertNull(Mp4AlbumProbe.read(ByteArraySource(ftyp + box("moov", box("udta"))))?.durationMs)
    }

    @Test
    fun aMovieHeaderThatCannotBeFollowedCostsOnlyTheLength() {
        // A header cut short: the album the file names is still answered, as before lengths were read.
        val cut = ftyp + box("moov", box("mvhd", ByteArray(6)), box("udta", box("meta", ByteArray(4) + hdlr + box("ilst", box("©alb", data("Blue"))))))
        assertEquals(EmbeddedTagFacts(album = "Blue"), Mp4AlbumProbe.read(ByteArraySource(cut)))
    }

    @Test
    fun anAlbumTheFileNamesIsRead() {
        val facts = assertNotNull(Mp4AlbumProbe.read(ByteArraySource(file(box("©nam", data("Song")), box("©alb", data(" Abbey Road "))))))
        assertEquals("Abbey Road", facts.album)
    }

    @Test
    fun aWellFormedFileWithoutAnAlbumNamesNone() {
        val facts = assertNotNull(Mp4AlbumProbe.read(ByteArraySource(file(box("©nam", data("Song"))))))
        assertNull(facts.album)
        assertNull(assertNotNull(Mp4AlbumProbe.read(ByteArraySource(file(box("©alb", data("  ")))))).album)
    }

    @Test
    fun aListTheSystemScannerWouldCutIsReadWhole() {
        val lists = file(
            box("©gen", data("Rock"), data("Jazz"), data("Blues")), box("©ART", data("A"), data("B")),
            box("aART", data("C"), data("D")), box("©alb", data("Help!")),
        )
        assertEquals(
            EmbeddedTagFacts(genres = listOf("Rock", "Jazz", "Blues"), artists = listOf("A", "B"), albumArtist = "C", album = "Help!"),
            Mp4AlbumProbe.read(ByteArraySource(lists)),
        )
        // One value is what the scanner reads by itself, and the file adds nothing to it.
        val single = file(box("©gen", data("Rock; Jazz")), box("©ART", data("A; B")), box("aART", data("C")))
        assertEquals(EmbeddedTagFacts(), Mp4AlbumProbe.read(ByteArraySource(single)))
    }

    @Test
    fun aCoverIsSkippedUnread() {
        val source = Counting(file(box("covr", box("data", ByteArray(1 shl 20))), box("©alb", data("Help!"))))
        assertEquals("Help!", Mp4AlbumProbe.read(source)?.album)
        assertTrue(source.read < 1024, "read ${source.read} bytes")
    }

    @Test
    fun quickTimeMetaAndAMoovAfterTheMediaAreFollowed() {
        assertEquals("Let It Be", Mp4AlbumProbe.read(ByteArraySource(file(box("©alb", data("Let It Be")), isoMeta = false)))?.album)
        val afterMedia = file(box("©alb", data("Revolver")), before = box("mdat", ByteArray(4096)))
        assertEquals("Revolver", Mp4AlbumProbe.read(ByteArraySource(afterMedia))?.album)
    }

    @Test
    fun utf16AlbumsAreRead() {
        val utf16 = box("data", byteArrayOf(0, 0, 0, 2, 0, 0, 0, 0), byteArrayOf(0, 'O'.code.toByte(), 0, 'K'.code.toByte()))
        assertEquals("OK", Mp4AlbumProbe.read(ByteArraySource(file(box("©alb", utf16))))?.album)
    }

    @Test
    fun whatCannotBeFollowedIsUnknownNotAlbumless() {
        val whole = file(box("©alb", data("Abbey Road")))
        // Truncated inside moov: its declared size runs past the file.
        assertNull(Mp4AlbumProbe.read(ByteArraySource(whole.copyOf(whole.size - 10))))
        // Not MP4 at all.
        assertNull(Mp4AlbumProbe.read(ByteArraySource("ID3\u0004\u0000\u0000\u0000\u0000\u0000\u0000".encodeToByteArray())))
        // No moov: nothing to say about the file.
        assertNull(Mp4AlbumProbe.read(ByteArraySource(ftyp + box("mdat", ByteArray(16)))))
    }

    private fun largeBox(type: String, body: ByteArray): ByteArray {
        val size = 16L + body.size
        return byteArrayOf(0, 0, 0, 1) + ByteArray(4) { (type[it].code and 0xFF).toByte() } +
            ByteArray(8) { (size ushr (56 - 8 * it)).toByte() } + body
    }

    @Test
    fun largeSizesZeroSizesAndTheUdtaTerminatorAreFollowed() {
        val ilst = box("ilst", box("\u00A9alb", data("Abbey Road")))
        val meta = box("meta", ByteArray(4), hdlr, ilst)
        // A 64-bit size, a terminator after meta, and a last box sized 0 ("to its parent's end").
        val udta = box("udta", meta, ByteArray(4))
        val moov = box("moov", largeBox("mvhd", ByteArray(100)), udta, byteArrayOf(0, 0, 0, 0) + "free".encodeToByteArray())
        assertEquals("Abbey Road", Mp4AlbumProbe.read(ByteArraySource(ftyp + moov))?.album)
    }

    @Test
    fun aFileTheEditorRefusesStillGivesItsLyricsAndIds() {
        // QuickTime ends `udta` with four zero bytes, and writes sizes of 64 bits and of 0. Such a tree does not
        // write back byte for byte, so it is not edited; but the check that protects a write also kept every
        // reader out: no lyrics, no cover, no MusicBrainz ids from a file whose album was read all the same.
        val freeform = box(
            "----",
            box("mean", ByteArray(4), "com.apple.iTunes".encodeToByteArray()),
            box("name", ByteArray(4), "MusicBrainz Track Id".encodeToByteArray()),
            data("402be970-8836-49cf-8ae6-94855c9cc646"),
        )
        val ilst = box("ilst", box("\u00A9lyr", data("First line\nSecond line")), freeform)
        val meta = box("meta", ByteArray(4), hdlr, ilst)
        val shapes = mapOf(
            "the udta terminator" to box("moov", box("mvhd", ByteArray(100)), box("udta", meta, ByteArray(4))),
            "a 64-bit size" to box("moov", largeBox("mvhd", ByteArray(100)), box("udta", meta)),
            "a last box sized 0" to box("moov", box("mvhd", ByteArray(100)), box("udta", meta), byteArrayOf(0, 0, 0, 0) + "free".encodeToByteArray()),
        )
        for ((shape, moov) in shapes) {
            val file = ftyp + moov
            assertEquals("First line\nSecond line", EmbeddedLyrics.read(ByteArraySource(file))?.text, shape)
            assertEquals(
                listOf("MusicBrainz Track Id" to "402be970-8836-49cf-8ae6-94855c9cc646"),
                Mp4TagCodec.identityComments(ByteArraySource(file)),
                shape,
            )
            // The editor still stays away from it.
            assertEquals(TagRefusal.MP4_MALFORMED_ATOMS, Mp4TagCodec.read(ByteArraySource(file)).refusal, shape)
        }
        // Bytes after the last box that are not that terminator are a broken file, for readers too.
        val broken = ftyp + box("moov", box("mvhd", ByteArray(100)), box("udta", meta, byteArrayOf(0, 0, 1, 0)))
        assertEquals(null, EmbeddedLyrics.read(ByteArraySource(broken)))
    }

    @Test
    fun theFirstNonBlankDataAndEveryMetaAreConsulted() {
        val twoData = file(box("\u00A9alb", data("First"), data("Second")))
        assertEquals("First", Mp4AlbumProbe.read(ByteArraySource(twoData))?.album)
        val blankFirst = file(box("\u00A9alb", data(" "), data("Second")))
        assertEquals("Second", Mp4AlbumProbe.read(ByteArraySource(blankFirst))?.album)
        // udta/meta's ilst names no album, moov/meta's does: the album is found.
        val udtaMeta = box("udta", box("meta", ByteArray(4), hdlr, box("ilst", box("\u00A9nam", data("Song")))))
        val moovMeta = box("meta", ByteArray(4), hdlr, box("ilst", box("\u00A9alb", data("Help!"))))
        assertEquals("Help!", Mp4AlbumProbe.read(ByteArraySource(ftyp + box("moov", udtaMeta, moovMeta)))?.album)
    }

    @Test
    fun a3gppAlbumBoxNamesTheAlbum() {
        val albm = box("albm", ByteArray(4), byteArrayOf(0x15, 0xC7.toByte()), "Revolver".encodeToByteArray(), byteArrayOf(0))
        assertEquals("Revolver", Mp4AlbumProbe.read(ByteArraySource(ftyp + box("moov", box("udta", albm))))?.album)
    }

    @Test
    fun theFactsReaderAnswersForMp4() {
        assertEquals("Abbey Road", TagFacts.embedded(ByteArraySource(file(box("©alb", data("Abbey Road")))))?.album)
    }
}
