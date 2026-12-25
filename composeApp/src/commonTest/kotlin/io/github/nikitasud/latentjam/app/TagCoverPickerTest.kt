/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertTrue

internal class TagCoverPickerTest {

    /** A PNG signature and IHDR chunk stating [width]×[height]. */
    private fun pngHead(width: Int, height: Int): ByteArray {
        val head = ByteArray(PNG_HEAD_BYTES)
        byteArrayOf(0x89.toByte(), 'P'.code.toByte(), 'N'.code.toByte(), 'G'.code.toByte(), 0x0D, 0x0A, 0x1A, 0x0A)
            .copyInto(head)
        byteArrayOf(0, 0, 0, 13).copyInto(head, 8)
        "IHDR".encodeToByteArray().copyInto(head, 12)
        for (i in 0 until 4) {
            head[16 + i] = (width ushr (24 - 8 * i)).toByte()
            head[20 + i] = (height ushr (24 - 8 * i)).toByte()
        }
        return head
    }

    @Test
    fun aPngStatesItsSizeInItsHeader() {
        assertEquals(1000 to 640, pngSize(pngHead(1000, 640)))
        assertNull(pngSize(pngHead(1000, 640).copyOf(20)))
        assertNull(pngSize(ByteArray(PNG_HEAD_BYTES)))
    }

    @Test
    fun onlyASmallPngWithinTheEdgeIsKeptAsItIs() {
        assertTrue(keepsPickedPng(1000, 1000, TAG_COVER_PNG_KEEP_BYTES - 1))
        assertFalse(keepsPickedPng(1001, 1000, 1000))
        assertFalse(keepsPickedPng(1000, 1001, 1000))
        assertFalse(keepsPickedPng(800, 800, TAG_COVER_PNG_KEEP_BYTES))
        assertFalse(keepsPickedPng(0, 800, 1000))
    }

    @Test
    fun aPngIsKeptOnlyWhenItsBytesAreTheLengthPromisedAndUnderTheCap() {
        val png = pngHead(800, 800).copyOf(4096)
        assertTrue(keepsPickedPngBytes(png, 4096))
        assertFalse(keepsPickedPngBytes(png, 4095))
        assertFalse(keepsPickedPngBytes(png, 4097))
        // A read capped at the limit from a longer file than the provider promised.
        val capped = pngHead(800, 800).copyOf(TAG_COVER_PNG_KEEP_BYTES.toInt())
        assertFalse(keepsPickedPngBytes(capped, TAG_COVER_PNG_KEEP_BYTES))
        assertFalse(keepsPickedPngBytes(ByteArray(4096), 4096))
        assertFalse(keepsPickedPngBytes(pngHead(1001, 800).copyOf(4096), 4096))
    }

    @Test
    fun tagCoverReferencesCannotEscapeTheirDirectory() {
        val jpeg = "f08f8630-6120-4aa9-9580-973044632c42.jpg"
        val png = "f08f8630-6120-4aa9-9580-973044632c42.png"
        assertTrue(isTagCoverReference(jpeg))
        assertTrue(isTagCoverReference(png))
        assertEquals("image/png", tagCoverMime(png))
        assertEquals("image/jpeg", tagCoverMime(jpeg))
        listOf(null, "", "../$jpeg", "/tmp/$jpeg", jpeg.uppercase(), "f08f8630-6120-4aa9-9580-973044632c42.gif")
            .forEach { assertFalse(isTagCoverReference(it)) }
    }

    @Test
    fun tagCoversDecodeAtMostTwiceTheirEdge() {
        assertEquals(1, coverDecodeSample(1000, 800, TAG_COVER_MAX_EDGE))
        assertEquals(4, coverDecodeSample(4032, 3024, TAG_COVER_MAX_EDGE))
        assertEquals(playlistCoverDecodeSample(4032, 3024), coverDecodeSample(4032, 3024, PLAYLIST_COVER_MAX_EDGE))
    }

    private val signature = byteArrayOf(0x89.toByte(), 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A)

    private fun chunk(type: String, data: ByteArray): ByteArray {
        val length = byteArrayOf((data.size ushr 24).toByte(), (data.size ushr 16).toByte(), (data.size ushr 8).toByte(), data.size.toByte())
        // The check value is not read here; four bytes stand in its place.
        return length + type.encodeToByteArray() + data + byteArrayOf(1, 2, 3, 4)
    }

    @Test
    fun aKeptPngLosesWhatItSaysAboutThePhotoAndKeepsItsPicture() {
        val header = chunk("IHDR", ByteArray(13) { it.toByte() })
        val palette = chunk("PLTE", byteArrayOf(1, 2, 3))
        val colour = chunk("sRGB", byteArrayOf(0))
        val pixels = chunk("IDAT", ByteArray(40) { (it * 7).toByte() })
        val morePixels = chunk("IDAT", ByteArray(9) { 5 })
        val end = chunk("IEND", ByteArray(0))
        val picked = signature + header +
            chunk("tEXt", "Author\u0000Someone".encodeToByteArray()) +
            palette + colour +
            chunk("iTXt", "XML:com.adobe.xmp".encodeToByteArray()) +
            chunk("tIME", ByteArray(7)) +
            chunk("zzZz", byteArrayOf(9)) +
            pixels + morePixels + end

        assertContentEquals(signature + header + palette + colour + pixels + morePixels + end, pngWithoutItsNotes(picked))
        // Nothing to drop: the same bytes.
        val plain = signature + header + pixels + end
        assertContentEquals(plain, pngWithoutItsNotes(plain))
        // Unparseable or rotated EXIF is not kept as-is: the bitmap path decodes and applies orientation first.
        assertNull(pngWithoutItsNotes(signature + header + chunk("eXIf", "GPS 47.0,28.8".encodeToByteArray()) + pixels + end))
        assertNull(pngWithoutItsNotes(signature + header + chunk("eXIf", tiffExifOrientation(6)) + pixels + end))
        // Upright EXIF (Orientation = 1, e.g. editor DPI/colour metadata) strips `eXIf` and preserves the lossless PNG.
        val uprightExifPng = signature + header + chunk("eXIf", tiffExifOrientation(1)) + pixels + end
        assertContentEquals(signature + header + pixels + end, pngWithoutItsNotes(uprightExifPng))
    }

    /** Minimal little-endian TIFF + 1-entry IFD0 setting Orientation (`0x0112`, SHORT, count 1) to [orientation]. */
    private fun tiffExifOrientation(orientation: Int): ByteArray = byteArrayOf(
        'I'.code.toByte(), 'I'.code.toByte(), 0x2A, 0x00,
        0x08, 0x00, 0x00, 0x00, // IFD0 offset = 8
        0x01, 0x00, // 1 entry
        0x12, 0x01, // tag 0x0112 (Orientation)
        0x03, 0x00, // type 3 (SHORT)
        0x01, 0x00, 0x00, 0x00, // count = 1
        (orientation and 0xFF).toByte(), ((orientation ushr 8) and 0xFF).toByte(), 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, // next IFD = 0
    )

    @Test
    fun aPngThatCannotBeWalkedIsNotKeptAsItIs() {
        val header = chunk("IHDR", ByteArray(13))
        val pixels = chunk("IDAT", ByteArray(8))
        val end = chunk("IEND", ByteArray(0))
        // No end chunk, a chunk running past the file, bytes after the end, no picture, not a PNG.
        assertNull(pngWithoutItsNotes(signature + header + pixels))
        assertNull(pngWithoutItsNotes((signature + header + pixels + end).copyOf(signature.size + header.size + 10)))
        assertNull(pngWithoutItsNotes(signature + header + pixels + end + byteArrayOf(0)))
        assertNull(pngWithoutItsNotes(signature + header + end))
        assertNull(pngWithoutItsNotes(ByteArray(64)))
    }

    @Test
    fun aPickBelongsToTheEditThatAskedForIt() {
        val pick = EditCoverPick()
        pick.begin()
        assertTrue(pick.picking)
        assertTrue(pick.awaited, "the edit's save waits for the image it asked for")
        assertTrue(pick.reported())
        assertFalse(pick.picking)
        assertFalse(pick.awaited)
    }

    @Test
    fun aPickOfACancelledEditIsNotTheNextEdits() {
        val pick = EditCoverPick()
        pick.begin()
        pick.editLeft()
        assertTrue(pick.picking, "the picker is still at work and refuses another pick")
        assertFalse(pick.awaited, "the next edit's save does not wait for an image it did not ask for")
        assertFalse(pick.reported())
        assertFalse(pick.picking)

        // The next edit's own pick is its own, also after a Cancel with no pick at work.
        pick.editLeft()
        pick.begin()
        assertTrue(pick.awaited)
        assertTrue(pick.reported())
    }
}
