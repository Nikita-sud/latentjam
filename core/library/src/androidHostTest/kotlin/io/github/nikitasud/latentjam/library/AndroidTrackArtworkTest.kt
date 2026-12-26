/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.library

import io.github.nikitasud.latentjam.library.tags.ByteArraySource
import io.github.nikitasud.latentjam.library.tags.RandomAccessSource
import io.github.nikitasud.latentjam.smart.MediaStoreArtwork
import java.io.ByteArrayInputStream
import java.io.FileNotFoundException
import java.io.IOException
import java.io.InputStream
import java.io.InterruptedIOException
import kotlinx.coroutines.CancellationException
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertTrue

internal class AndroidTrackArtworkTest {
    private val song = "content://media/external/audio/media/42/albumart?album=7&v=abc"
    private val audio = "content://media/external/audio/media/42"
    private val album = "content://media/external/audio/albumart/7?v=abc"

    @Test
    fun aDecodableProviderCoverDoesNotReadTheAudioFile() {
        assertEquals("own", loadArtworkWithFallback(song, { "own" }, { error("unnecessary audio read") }))
    }

    @Test
    fun aSongWithSeveralPicturesShowsTheOneTheEditorNames() {
        fun cover(embedded: String?) = loadArtworkWithFallback(
            song, provider = { "back" }, embedded = { embedded }, holdsSeveralPictures = { it == audio },
        )
        assertEquals("front", cover("front"))
        assertEquals("back", cover(null), "nothing readable in the file: the provider's picture is better than none")
    }

    @Test
    fun aSongWhosePicturesDoNotFitInMemoryStillShowsTheSystemsOne() {
        assertEquals("back", loadArtworkWithFallback(
            song, provider = { "back" }, embedded = { throw OutOfMemoryError() }, holdsSeveralPictures = { true },
        ))
    }

    @Test
    fun onlyTheCoverIsReadAmongSeveralPictures() {
        class Counted(bytes: ByteArray) : RandomAccessSource {
            private val all = ByteArraySource(bytes)
            var total = 0
            override val length get() = all.length
            override fun read(offset: Long, count: Int): ByteArray? = all.read(offset, count).also { total += count }
        }
        fun be32(value: Int) = byteArrayOf((value shr 24).toByte(), (value shr 16).toByte(), (value shr 8).toByte(), value.toByte())
        fun syncsafe(value: Int) = ByteArray(4) { (value shr (21 - 7 * it) and 0x7F).toByte() }
        fun data(mark: Int, size: Int) = ByteArray(size) { mark.toByte() }
        val mime = "image/png".encodeToByteArray()
        for (major in 3..4) {
            fun picture(type: Int, data: ByteArray): ByteArray {
                val body = byteArrayOf(0) + mime + byteArrayOf(0, type.toByte(), 0) + data
                return "APIC".encodeToByteArray() + (if (major == 4) syncsafe(body.size) else be32(body.size)) + ByteArray(2) + body
            }
            fun tagged(vararg frames: ByteArray): ByteArray {
                val body = frames.fold(ByteArray(0)) { all, next -> all + next } + ByteArray(64)
                return "ID3".encodeToByteArray() + byteArrayOf(major.toByte(), 0, 0) + syncsafe(body.size) + body +
                    byteArrayOf(0xFF.toByte(), 0xFB.toByte(), 0x90.toByte(), 0x64) + ByteArray(500)
            }
            val song = Counted(tagged(picture(4, data(4, 90_000)), picture(3, data(3, 5_000)), picture(5, data(5, 90_000))))
            assertContentEquals(data(3, 5_000), embeddedCoverBytes(song))
            assertTrue(song.total < 20_000, "ID3v2.$major: ${song.total} bytes were read")
            // Neither is a cover: as the editor says.
            assertNull(embeddedCoverBytes(ByteArraySource(tagged(picture(4, data(4, 900)), picture(5, data(5, 900))))))
        }
        fun block(type: Int, body: ByteArray, last: Boolean = false) =
            byteArrayOf((type or if (last) 128 else 0).toByte()) + be32(body.size).copyOfRange(1, 4) + body
        fun picture(type: Int, data: ByteArray) =
            block(6, be32(type) + be32(mime.size) + mime + ByteArray(20) + be32(data.size) + data)
        val flac = Counted(
            "fLaC".encodeToByteArray() + block(0, ByteArray(34)) + picture(3, data(3, 5_000)) + picture(4, data(4, 90_000)) +
                block(1, ByteArray(10), last = true) + ByteArray(90),
        )
        assertContentEquals(data(3, 5_000), embeddedCoverBytes(flac))
        assertTrue(flac.total < 20_000, "FLAC: ${flac.total} bytes were read")
    }

    @Test
    fun severalPicturesAreCountedWithoutReadingOne() {
        fun frame(id: String, size: Int) =
            id.encodeToByteArray() + byteArrayOf(0, 0, (size shr 8).toByte(), size.toByte(), 0, 0) + ByteArray(size) { 1 }
        fun tagged(vararg frames: ByteArray): ByteArray {
            val body = frames.fold(ByteArray(0)) { all, next -> all + next } + ByteArray(64)
            val size = byteArrayOf(0, (body.size shr 14).toByte(), (body.size shr 7 and 0x7F).toByte(), (body.size and 0x7F).toByte())
            return "ID3".encodeToByteArray() + byteArrayOf(3, 0, 0) + size + body + ByteArray(500)
        }
        class Counted(bytes: ByteArray) : RandomAccessSource {
            private val all = ByteArraySource(bytes)
            var largest = 0
            override val length get() = all.length
            override fun read(offset: Long, count: Int): ByteArray? = all.read(offset, count).also { largest = maxOf(largest, count) }
        }
        val two = Counted(tagged(frame("TIT2", 9), frame("APIC", 5000), frame("APIC", 6000)))
        assertTrue(tagHoldsSeveralPictures(two))
        assertTrue(two.largest <= 64, "a picture was read: ${two.largest}")
        assertFalse(tagHoldsSeveralPictures(ByteArraySource(tagged(frame("TIT2", 9), frame("APIC", 5000)))))
        assertFalse(tagHoldsSeveralPictures(ByteArraySource(ByteArray(300))))
        fun block(type: Int, size: Int, last: Boolean = false) =
            byteArrayOf((type or if (last) 128 else 0).toByte(), 0, (size shr 8).toByte(), size.toByte()) + ByteArray(size)
        fun flac(vararg blocks: ByteArray) = blocks.fold("fLaC".encodeToByteArray() + block(0, 34)) { all, next -> all + next } + ByteArray(90)
        val flacWithTwo = Counted(flac(block(6, 5000), block(4, 40), block(6, 6000), block(1, 100, last = true)))
        assertTrue(tagHoldsSeveralPictures(flacWithTwo))
        assertTrue(flacWithTwo.largest <= 64, "a picture was read: ${flacWithTwo.largest}")
        assertFalse(tagHoldsSeveralPictures(ByteArraySource(flac(block(6, 5000), block(1, 100, last = true)))))
    }

    @Test
    fun aMissingProviderCoverUsesEmbeddedBeforeTheAlbumsPicture() {
        val reads = mutableListOf<String>()
        assertEquals("embedded", loadArtworkWithFallback(song, {
            reads += it
            throw FileNotFoundException()
        }, {
            reads += it
            "embedded"
        }))
        assertEquals(listOf(song, audio), reads)
    }

    @Test
    fun anEmptyOrUndecodableProviderImageUsesTheEmbeddedPicture() {
        assertEquals("embedded", loadArtworkWithFallback(song, { null }, { "embedded" }))
    }

    @Test
    fun noEmbeddedPictureUsesTheAlbumAtTheSameRevision() {
        val reads = mutableListOf<String>()
        assertEquals("album", loadArtworkWithFallback(song, {
            reads += it
            if (it == album) "album" else null
        }, {
            reads += it
            null
        }))
        assertEquals(listOf(song, audio, album), reads)
    }

    @Test
    fun missingEmbeddedAudioStillAllowsAnAlbumCover() {
        assertEquals("album", loadArtworkWithFallback(song, { if (it == album) "album" else null }, {
            throw FileNotFoundException()
        }))
    }

    @Test
    fun noAlbumIdStillAllowsTheEmbeddedPicture() {
        assertEquals("embedded", loadArtworkWithFallback(song.substringBefore('?'), { null }, { "embedded" }))
    }

    @Test
    fun aSongThatBorrowsNoAlbumCoverShowsItsOwnPictureOrNone() {
        // Issue #39: the provider answers a file without a picture with an image from its folder.
        val ownOnly = MediaStoreArtwork.ownCoverOnly(song, "revision")
        val reads = mutableListOf<String>()
        assertEquals("embedded", loadArtworkWithFallback(ownOnly, { error("the folder's image") }, {
            reads += it
            "embedded"
        }, { error("a picture was found") }))
        assertEquals(listOf(audio), reads)
        // Tags read whole, no picture in them: no cover, and the provider is not asked.
        assertNull(loadArtworkWithFallback<String>(ownOnly, { error("the folder's image") }, { null }, { true }))
        // Tags no codec reads: the provider's answer is all there is.
        assertEquals("provider", loadArtworkWithFallback(ownOnly, { if (it == ownOnly) "provider" else null }, { null }, { false }))
        // A file that is gone is a missing cover, as on every other path.
        assertNull(loadArtworkWithFallback<String>(ownOnly, { throw FileNotFoundException() }, {
            throw FileNotFoundException()
        }, { throw FileNotFoundException() }))
    }

    @Test
    fun aSongInAMarkedFolderPrefersItsOwnEmbeddedPictureBeforeTheFoldersCover() {
        val markedSong = MediaStoreArtwork.preferOwnCover(song, "rev-42")
        assertTrue(MediaStoreArtwork.prefersOwnCover(markedSong))
        assertEquals("content://media/external/audio/albumart/7?v=abc.5c93b99659b007ab", MediaStoreArtwork.albumFallback(markedSong))

        // Has its own embedded cover: shows its own cover without asking MediaProvider (which may return a neighbour's).
        val embeddedReads = mutableListOf<String>()
        assertEquals("own-embedded", loadArtworkWithFallback(markedSong, {
            error("neighbour cover from provider must not win over own embedded cover")
        }, {
            embeddedReads += it
            "own-embedded"
        }))
        assertEquals(listOf(audio), embeddedReads)

        // Has no embedded cover of its own: falls back to the folder's image or the album's cover.
        assertEquals("folder-image", loadArtworkWithFallback(markedSong, { if (it == markedSong) "folder-image" else null }, { null }))
        assertEquals("album-cover", loadArtworkWithFallback(markedSong, { if (it.startsWith("content://media/external/audio/albumart/7")) "album-cover" else null }, { null }))
    }

    @Test
    fun onlyTagsReadWholeWithoutAPictureSayThereIsNone() {
        val untagged = byteArrayOf(0xFF.toByte(), 0xFB.toByte(), 0x90.toByte(), 0x64) + ByteArray(2048)
        assertTrue(tagsHoldNoPicture(ByteArraySource(untagged)))
        val wave = "RIFF".encodeToByteArray() + ByteArray(4) + "WAVEfmt ".encodeToByteArray() + ByteArray(64)
        assertFalse(tagsHoldNoPicture(ByteArraySource(wave)))
        // An ID3v2.3 tag the codec refuses (the unsynchronisation flag): nothing is known.
        val refused = "ID3".encodeToByteArray() + byteArrayOf(3, 0, 0x80.toByte(), 0, 0, 0, 20) + ByteArray(20) + untagged
        assertFalse(tagsHoldNoPicture(ByteArraySource(refused)))
    }

    @Test
    fun savedOverridesAndOtherUrisNeverReadEmbeddedArt() {
        for (uri in listOf("file:///app/files/track-covers/abcd.jpg", album, "content://other/image/42")) {
            assertNull(loadArtworkWithFallback<String>(uri, { null }, { error("override must not fall back") }))
        }
    }

    @Test
    fun permissionAndIoFailuresAreNotTreatedAsMissingCovers() {
        assertFailsWith<SecurityException> {
            loadArtworkWithFallback<String>(song, { throw SecurityException("revoked") }, { error("no fallback") })
        }
        assertFailsWith<IOException> {
            loadArtworkWithFallback<String>(song, { null }, { throw IOException("volume disappeared") })
        }
        assertFailsWith<CancellationException> {
            loadArtworkWithFallback<String>(song, { throw CancellationException() }, { error("no fallback") })
        }
    }

    @Test
    fun compressedPicturesHaveAnInclusiveByteLimitAndCannotBeEmpty() {
        assertNull(readArtworkBytes(ByteArrayInputStream(byteArrayOf()), maxBytes = 3))
        assertContentEquals(byteArrayOf(1, 2, 3), readArtworkBytes(ByteArrayInputStream(byteArrayOf(1, 2, 3)), maxBytes = 3))
        assertNull(readArtworkBytes(ByteArrayInputStream(byteArrayOf(1, 2, 3, 4)), maxBytes = 3))
    }

    @Test
    fun aLargerProviderStreamStopsAtTheLimitPlusOneByte() {
        var read = 0
        val input = object : InputStream() {
            override fun read(): Int { read++; return 1 }
        }
        assertNull(readArtworkBytes(input, maxBytes = 20))
        assertEquals(21, read)
    }

    @Test
    fun metadataReadLimitsApplyBeforeTheSourceAllocates() {
        var reads = 0
        val source = object : RandomAccessSource {
            override val length = Long.MAX_VALUE
            override fun read(offset: Long, count: Int): ByteArray { reads++; return ByteArray(count) }
        }
        val bounded = BoundedArtworkSource(source, maxReadBytes = 8, maxTotalBytes = 12)
        assertNull(bounded.read(0, Int.MAX_VALUE))
        assertEquals(0, reads)
        assertEquals(8, bounded.read(0, 8)?.size)
        assertNull(bounded.read(0, 5))
        assertEquals(4, bounded.read(100, 4)?.size)
        assertNull(bounded.read(0, 1))
        assertEquals(2, reads)
    }

    @Test
    fun invalidRangesCannotOverflowOrReachTheUnderlyingSource() {
        val bounded = BoundedArtworkSource(ByteArraySource(ByteArray(8)))
        assertNull(bounded.read(Long.MAX_VALUE, 2))
        assertNull(bounded.read(-1, 2))
        assertNull(bounded.read(0, -1))
        assertNull(bounded.read(7, 2))
    }

    @Test
    fun interruptionStopsReadsWithoutBeingConvertedToMissingArt() {
        Thread.currentThread().interrupt()
        try {
            assertFailsWith<InterruptedIOException> { readArtworkBytes(ByteArrayInputStream(byteArrayOf(1))) }
            assertFailsWith<InterruptedIOException> {
                loadArtworkWithFallback(song, { "image" }, { "embedded" })
            }
        } finally {
            Thread.interrupted()
        }
    }

    @Test
    fun corruptDimensionsAreRefusedAndSamplingKeepsBothSidesBounded() {
        assertNull(artworkSampleSize(0, 1, 64))
        assertNull(artworkSampleSize(1, -1, 64))
        assertNull(artworkSampleSize(Int.MAX_VALUE, 1, 64))
        assertNull(artworkSampleSize(1, 1, 0))
        for (side in listOf(1, 64, 129, 3000, 100_000)) {
            val sample = artworkSampleSize(side, 1, 64)!!
            assertTrue((side.toLong() + sample - 1) / sample <= 64)
            assertTrue(sample > 0 && sample and (sample - 1) == 0)
        }
    }
    @Test
    fun exifTransformsPreserveRotationAndReflectionIncludingTransposedPictures() {
        assertEquals(ArtworkTransform(), artworkTransform(0))
        assertEquals(ArtworkTransform(), artworkTransform(1))
        assertEquals(ArtworkTransform(flipped = true), artworkTransform(2))
        assertEquals(ArtworkTransform(rotation = 180), artworkTransform(3))
        assertEquals(ArtworkTransform(rotation = 180, flipped = true), artworkTransform(4))
        assertEquals(ArtworkTransform(rotation = 270, flipped = true), artworkTransform(5))
        assertEquals(ArtworkTransform(rotation = 90), artworkTransform(6))
        assertEquals(ArtworkTransform(rotation = 90, flipped = true), artworkTransform(7))
        assertEquals(ArtworkTransform(rotation = 270), artworkTransform(8))
        assertEquals(ArtworkTransform(), artworkTransform(999))
    }

    @Test
    fun displayScaleDoesNotRetainAnOversizedPowerOfTwoThumbnail() {
        assertEquals(
            ArtworkDecodeScale(sampleSize = 8, density = 256, targetDensity = 152),
            artworkDisplayScale(2048, 2048, ArtworkDisplaySize(152, 152, crop = true)),
        )
        // The legacy bounded loader is still available to the media session and widgets.
        assertEquals(8, artworkSampleSize(2048, 2048, 304))
    }

    @Test
    fun displayScalePreservesCropAndFitWithoutEnlargingSmallSources() {
        assertEquals(
            ArtworkDecodeScale(4, 512, 304),
            artworkDisplayScale(2048, 1024, ArtworkDisplaySize(152, 152, crop = true)),
        )
        assertEquals(
            ArtworkDecodeScale(8, 256, 152),
            artworkDisplayScale(2048, 1024, ArtworkDisplaySize(152, 152, crop = false)),
        )
        assertEquals(
            ArtworkDecodeScale(1, 80, 80),
            artworkDisplayScale(80, 40, ArtworkDisplaySize(152, 152, crop = true)),
        )
    }

    @Test
    fun displayScaleBoundsExtremeAspectRatiosAndRejectsCorruptDimensions() {
        assertEquals(
            ArtworkDecodeScale(64, 1563, 1563),
            artworkDisplayScale(100_000, 1, ArtworkDisplaySize(152, 152, crop = true)),
        )
        assertNull(artworkDisplayScale(Int.MAX_VALUE, 1, ArtworkDisplaySize(152, 152, true)))
        assertNull(artworkDisplayScale(100, 100, ArtworkDisplaySize(0, 100, true)))
        assertNull(artworkDisplayScale(100, 100, ArtworkDisplaySize(100, -1, true)))
        for (width in listOf(1, 63, 152, 2049, 99_999)) {
            for (height in listOf(1, 77, 152, 4097, 100_000)) {
                val scale = artworkDisplayScale(width, height, ArtworkDisplaySize(152, 152, true))!!
                assertTrue((maxOf(width, height) + scale.sampleSize - 1) / scale.sampleSize <= 2048)
                assertTrue(scale.targetDensity in 1..2048)
                assertTrue(scale.targetDensity <= scale.density)
                assertTrue(scale.sampleSize > 0 && scale.sampleSize and (scale.sampleSize - 1) == 0)
            }
        }
    }

    @Test
    fun displayScalingBoundsTheNativeIntermediateBeforeDensityResizing() {
        val scale = artworkDisplayScale(100_000, 100_000, ArtworkDisplaySize(2048, 2048, true))!!
        assertEquals(ArtworkDecodeScale(64, 1563, 1563), scale)
        assertTrue((100_000L + scale.sampleSize - 1) / scale.sampleSize <= 2048)
    }

}
