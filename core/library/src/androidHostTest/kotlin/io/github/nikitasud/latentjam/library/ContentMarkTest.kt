/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.library

import io.github.nikitasud.latentjam.library.tags.ByteArraySource
import io.github.nikitasud.latentjam.library.tags.RandomAccessSource
import io.github.nikitasud.latentjam.library.tags.TrackIdentityTags
import java.io.IOException
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertNotEquals
import kotlin.test.assertNull
import kotlin.test.assertTrue

internal class ContentMarkTest {
    private val slice = ContentMark.SLICE
    private val slices = ContentMark.SLICES

    /** Where the mark of a file of [size] bytes, longer than the slices together, reads its slices. */
    private fun places(size: Int): List<Int> = (0 until slices).map { ((size - slice).toLong() * it / (slices - 1)).toInt() }

    /** [bytes] behind the first bytes of an MPEG audio frame: a stream of compressed audio, and no container. */
    private fun mp3Like(bytes: ByteArray): ByteArray = bytes.also {
        it[0] = 0xFF.toByte(); it[1] = 0xFB.toByte(); it[2] = 0x90.toByte(); it[3] = 0x64
    }

    private fun ascii(text: String) = text.encodeToByteArray()
    private fun le32(value: Int) = byteArrayOf(value.toByte(), (value shr 8).toByte(), (value shr 16).toByte(), (value shr 24).toByte())
    private fun le16(value: Int) = byteArrayOf(value.toByte(), (value shr 8).toByte())
    private fun be32(value: Int) = le32(value).reversedArray()

    /** A WAV file as a recorder or an export writes it: 16-bit stereo PCM at 44.1 kHz, [samples] after the header. */
    private fun wav(samples: ByteArray, riff: String = "RIFF"): ByteArray =
        ascii(riff) + le32(36 + samples.size) + ascii("WAVE") +
            ascii("fmt ") + le32(16) + le16(1) + le16(2) + le32(44_100) + le32(176_400) + le16(4) + le16(16) +
            ascii("data") + le32(samples.size) + samples

    /** A click every [period] bytes over silence: a metronome track. */
    private fun clicks(size: Int, period: Int) = ByteArray(size) { if (it % period < 64) 0x40 else 0 }

    /** [size] bytes that differ from place to place, so that no two slices of them are alike. */
    private fun file(size: Int, seed: Int = 7): ByteArray {
        var state = seed
        return ByteArray(size) {
            state = state * 1_103_515_245 + 12_345
            (state ushr 16).toByte()
        }
    }

    /** An ID3v2.4 tag of [length] bytes of padding: ten of header, the length in four times seven bits. */
    private fun id3(length: Int, footer: Boolean = false): ByteArray =
        ascii("ID3") + byteArrayOf(4, 0, if (footer) 0x10 else 0) +
            byteArrayOf((length shr 21 and 0x7F).toByte(), (length shr 14 and 0x7F).toByte(), (length shr 7 and 0x7F).toByte(), (length and 0x7F).toByte()) +
            ByteArray(length + if (footer) 10 else 0)

    private fun markOf(bytes: ByteArray) = contentMarkOf(ByteArraySource(bytes))

    /** Every read the mark of [bytes] asks for, as offset to count. */
    private fun readsOf(bytes: ByteArray): List<Pair<Long, Int>> {
        val reads = ArrayList<Pair<Long, Int>>()
        val inner = ByteArraySource(bytes)
        contentMarkOf(object : RandomAccessSource {
            override val length: Long get() = inner.length
            override fun read(offset: Long, count: Int): ByteArray? {
                reads += offset to count
                return inner.read(offset, count)
            }
        })
        return reads
    }

    @Test fun theMarkIsTheSizeAndSixteenBytesOfADigest() {
        val bytes = file(5_000)
        val mark = markOf(bytes)
        assertEquals(5_000L, mark.size)
        assertEquals(mark, markOf(bytes.copyOf()))
        assertTrue(mark.high != 0L || mark.low != 0L)
    }

    @Test fun aFileNoLongerThanTheSlicesTogetherIsMarkedByAllOfIt() {
        val bytes = mp3Like(file(slices * slice))
        assertEquals(listOf(0L to slices * slice), readsOf(bytes))
        for (place in listOf(4, slice + 17, 5 * slice + 3, slices * slice - 1)) {
            val changed = bytes.copyOf().also { it[place] = (it[place] + 1).toByte() }
            assertNotEquals(markOf(bytes), markOf(changed), "byte $place")
        }
    }

    @Test fun aLongerFileIsMarkedByEightSlicesSpreadFromItsStartToItsEnd() {
        val size = 40 * slice + 123
        val bytes = mp3Like(file(size))
        val places = places(size)
        assertEquals(0, places.first())
        assertEquals(size - slice, places.last())
        assertEquals(places.map { it.toLong() to slice }, readsOf(bytes))
        for (start in places) for (place in listOf(start + 5, start + slice - 1)) {
            val changed = bytes.copyOf().also { it[place] = (it[place] + 1).toByte() }
            assertNotEquals(markOf(bytes), markOf(changed), "byte $place")
        }
    }

    @Test fun twoStreamsThatDifferWhereTheThreeSliceMarkDidNotLookHaveOtherMarks() {
        // The first scheme read 64 KiB at the start, the middle and the end. These two differ in one byte that lies
        // between those and inside the third of the eight slices.
        val size = 40 * slice + 123
        val one = mp3Like(file(size))
        val place = places(size)[2] + 100
        val oldSlice = 64 * 1024
        val oldPlaces = listOf(0, (size - oldSlice) / 2, size - oldSlice)
        assertTrue(oldPlaces.none { place in it until it + oldSlice })
        val other = one.copyOf().also { it[place] = (it[place] + 1).toByte() }
        assertEquals(markOf(one).size, markOf(other).size)
        assertNotEquals(markOf(one), markOf(other))
        // The same bytes are the same mark.
        assertEquals(markOf(one), markOf(one.copyOf()))
    }

    @Test fun equalMarksAreNeverProofOfEqualFiles() {
        // What the mark does not read it does not know: two streams of one size that differ only between the
        // sampled places have one mark. That is why a mark only counts under the registry's vetoes, and why
        // uncompressed audio, where this is an everyday case, has none.
        val size = 40 * slice + 123
        val one = mp3Like(file(size))
        val place = places(size)[2] + slice + 7
        assertTrue(places(size).none { place in it until it + slice })
        val other = one.copyOf().also { it[place] = (it[place] + 1).toByte() }
        assertEquals(markOf(one), markOf(other))
    }

    @Test fun uncompressedAudioHasNoMark() {
        // Two bounces of one mix, a clean and an explicit edit, click tracks at two tempos: as large to the byte,
        // with a header that says nothing of the sound, and alike wherever a few slices happen to look.
        val size = 40 * slice
        val sixty = wav(clicks(size, period = 176_400))
        val hundredAndTwenty = wav(clicks(size, period = 88_200))
        assertEquals(sixty.size, hundredAndTwenty.size)
        assertFalse(sixty.contentEquals(hundredAndTwenty))
        assertEquals(ContentMark.NONE, markOf(sixty))
        assertEquals(ContentMark.NONE, markOf(hundredAndTwenty))
        // Two that differ in one sample between the sampled places.
        val take = wav(file(size))
        val place = places(take.size)[3] + slice + 11
        assertTrue(places(take.size).none { place in it until it + slice })
        val edit = take.copyOf().also { it[place] = (it[place] + 1).toByte() }
        assertEquals(ContentMark.NONE, markOf(take))
        assertEquals(ContentMark.NONE, markOf(edit))
        // Only the start of such a file is read.
        assertEquals(listOf(0L to slice), readsOf(take))
        // Short ones too, which would be hashed whole.
        assertEquals(ContentMark.NONE, markOf(wav(file(1_000))))
    }

    @Test fun theContainerIsToldByItsFirstBytesWhateverTheFileIsCalled() {
        val body = file(3 * slice)
        val containers = mapOf(
            "RIFF WAVE" to wav(body),
            "RIFX WAVE" to wav(body, riff = "RIFX"),
            "RF64" to wav(body, riff = "RF64"),
            "BW64" to wav(body, riff = "BW64"),
            "AIFF" to ascii("FORM") + be32(body.size + 4) + ascii("AIFF") + body,
            "AIFF-C" to ascii("FORM") + be32(body.size + 4) + ascii("AIFC") + body,
            "Sun .au" to ascii(".snd") + be32(24) + body,
            "DSF" to ascii("DSD ") + le32(28) + le32(0) + body,
            "DFF" to ascii("FRM8") + be32(0) + be32(body.size + 4) + ascii("DSD ") + body,
            // A CAF file names its format in its first chunk: file header, chunk header, sample rate, format.
            "CAF of PCM" to ascii("caff") + be32(0x0001_0000) + ascii("desc") + be32(0) + be32(32) + ByteArray(8) + ascii("lpcm") + body,
            "CAF of mu-law" to ascii("caff") + be32(0x0001_0000) + ascii("desc") + be32(0) + be32(32) + ByteArray(8) + ascii("ulaw") + body,
            "CAF that does not begin with its description" to ascii("caff") + be32(0x0001_0000) + ascii("free") + be32(0) + be32(32) + body,
            "CAF cut short" to ascii("caff") + be32(0x0001_0000),
            "Sun .au of the other byte order" to ascii("dns.") + le32(24) + body,
            "Sony Wave64" to ascii("riff") + byteArrayOf(0x2E, 0x91.toByte(), 0xCF.toByte(), 0x11, 0xA5.toByte(), 0xD6.toByte(), 0x28, 0xDB.toByte(), 0x04, 0xC1.toByte(), 0, 0) + body,
            // A tagger that puts an ID3 tag in front of the container: the container begins behind it.
            "WAVE behind an ID3 tag" to id3(10) + wav(body),
            "AIFF behind an ID3 tag with a footer" to id3(40, footer = true) + ascii("FORM") + be32(body.size + 4) + ascii("AIFF") + body,
            "WAVE behind an ID3 tag longer than a slice" to id3(2 * slice + 5) + wav(body),
        )
        for ((name, bytes) in containers) assertEquals(ContentMark.NONE, markOf(bytes), name)
        // Compressed audio, and files that only look a little like the above, are marked.
        val marked = mapOf(
            "MPEG audio" to mp3Like(body.copyOf()),
            "FLAC" to ascii("fLaC") + body,
            "Ogg" to ascii("OggS") + body,
            "MP4" to be32(32) + ascii("ftypM4A ") + body,
            "ID3 before MPEG audio" to ascii("ID3") + byteArrayOf(4, 0, 0, 0, 0, 0, 10) + body,
            "a long ID3 tag before MPEG audio" to id3(2 * slice + 5) + mp3Like(body.copyOf()),
            "an ID3 tag that says it is longer than the file" to id3(10).also { it[8] = 0x7F } + mp3Like(body.copyOf()),
            "riff in small letters that is not Wave64" to ascii("riffraff") + body,
            "CAF of Apple Lossless" to ascii("caff") + be32(0x0001_0000) + ascii("desc") + be32(0) + be32(32) + ByteArray(8) + ascii("alac") + body,
            "CAF of AAC" to ascii("caff") + be32(0x0001_0000) + ascii("desc") + be32(0) + be32(32) + ByteArray(8) + ascii("aac ") + body,
            "RIFF that is not WAVE" to ascii("RIFF") + le32(body.size + 4) + ascii("AVI ") + body,
            "FORM that is not AIFF" to ascii("FORM") + be32(body.size + 4) + ascii("8SVX") + body,
            "three bytes" to ascii("RIF"),
        )
        for ((name, bytes) in marked) {
            val mark = markOf(bytes)
            assertEquals(bytes.size.toLong(), mark.size, name)
            assertTrue(mark.high != 0L || mark.low != 0L, name)
        }
    }

    @Test fun theSizeIsPartOfTheDigest() {
        // Every slice of the one is every slice of the other, and only the size tells them apart.
        val shorter = markOf(ByteArray(40 * slice))
        val longer = markOf(ByteArray(40 * slice + 1))
        assertNotEquals(shorter.size, longer.size)
        assertTrue(shorter.high != longer.high || shorter.low != longer.low)
    }

    @Test fun filesOfOneSizeWithOtherBytesHaveOtherMarks() {
        val one = markOf(file(40 * slice, seed = 1))
        val other = markOf(file(40 * slice, seed = 2))
        assertEquals(one.size, other.size)
        assertNotEquals(one, other)
    }

    @Test fun anEmptyFileIsEvidenceOfNothing() {
        assertEquals(ContentMark.NONE, markOf(ByteArray(0)))
    }

    @Test fun aSliceThatCannotBeReadIsAnErrorAndNeverAGuess() {
        val cut = object : RandomAccessSource {
            override val length: Long = 40L * slice
            override fun read(offset: Long, count: Int): ByteArray? = if (offset == 0L) ByteArray(count) else null
        }
        assertFailsWith<IOException> { contentMarkOf(cut) }
        // A source that hands back fewer bytes than it was asked for is no better.
        val short = object : RandomAccessSource {
            override val length: Long = 40L * slice
            override fun read(offset: Long, count: Int): ByteArray = ByteArray(count - 1)
        }
        assertFailsWith<IOException> { contentMarkOf(short) }
    }

    @Test fun theMarkAndTheTagsOfOneFileFailApart() {
        val tags = TrackIdentityTags("7058f71b-a82e-32b4-99fd-15a408ecb732")
        val mark = ContentMark(10, 1, 2)
        val both = fileEvidence(mark = { mark }, tags = { tags })
        assertEquals(mark, both.mark)
        assertEquals(tags, both.tags)
        val unreadTags = fileEvidence(mark = { mark }, tags = { throw IOException("fragmented") })
        assertEquals(mark, unreadTags.mark)
        assertNull(unreadTags.tags)
        assertTrue(unreadTags.tagsFailure is IOException)
        val tooLarge = fileEvidence(mark = { mark }, tags = { throw OutOfMemoryError("a cover larger than the heap") })
        assertTrue(tooLarge.tagsFailure is OutOfMemoryError)
        val unreadMark = fileEvidence(mark = { throw IOException("cut") }, tags = { tags })
        assertNull(unreadMark.mark)
        assertEquals(tags, unreadMark.tags)
        val notAsked = fileEvidence(mark = { mark }, tags = null)
        assertNull(notAsked.tags)
        assertNull(notAsked.tagsFailure)
    }
}
