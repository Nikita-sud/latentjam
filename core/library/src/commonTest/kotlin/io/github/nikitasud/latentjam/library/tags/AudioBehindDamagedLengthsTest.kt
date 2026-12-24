/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.library.tags

import io.github.nikitasud.latentjam.library.tags.write.DurableWriter
import io.github.nikitasud.latentjam.library.tags.write.FaultFiles
import io.github.nikitasud.latentjam.library.tags.write.WriteResult
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertIs
import kotlin.test.assertNull

/** A damaged length field can put the audio inside something an edit fills again: such a file is refused, not written. */
internal class AudioBehindDamagedLengthsTest {

    /** 44.1 kHz, stereo, 16 bits: what [frame]'s headers say too. */
    private val streamInfo = ByteArray(34).also {
        it[0] = 0x10; it[2] = 0x10
        it[10] = 0x0A; it[11] = 0xC4.toByte(); it[12] = 0x42; it[13] = 0xF0.toByte()
    }

    private fun crc8(bytes: ByteArray): Byte {
        var crc = 0
        for (byte in bytes) {
            crc = crc xor (byte.toInt() and 0xFF)
            repeat(8) { crc = if (crc and 0x80 != 0) ((crc shl 1) xor 0x07) and 0xFF else (crc shl 1) and 0xFF }
        }
        return crc.toByte()
    }

    /** A frame of 4096 samples numbered [number], its body recognisable and free of frame headers. */
    private fun frame(number: Int, body: Int = 700): ByteArray {
        val header = byteArrayOf(0xFF.toByte(), 0xF8.toByte(), 0xC9.toByte(), 0x18, number.toByte())
        return header + crc8(header) + ByteArray(body) { (it * 7 % 251 + 1).toByte() }
    }

    private val audio = (0 until 60).fold(ByteArray(0)) { all, i -> all + frame(i) }

    private fun flac(vararg blocks: Pair<Int, ByteArray>): ByteArray {
        val whole = FlacFixtures.file(*blocks, first = FlacFixtures.STREAMINFO to streamInfo)
        return whole.copyOf(whole.size - FlacFixtures.audio.size) + audio
    }

    private val comments = FlacFixtures.VORBIS_COMMENT to FlacFixtures.comments("TITLE" to "Title")

    /** [file] with the length of its last metadata block, now [length] bytes, set to [damaged]. */
    private fun withLastLength(file: ByteArray, length: Int, damaged: Int): ByteArray {
        val header = FlacFixtures.audioStart(file) - length - 4
        return file.copyOf().also {
            it[header + 1] = (damaged ushr 16).toByte()
            it[header + 2] = (damaged ushr 8).toByte()
            it[header + 3] = damaged.toByte()
        }
    }

    private fun assertRefused(file: ByteArray, reason: TagRefusal, edits: TagEdits = TagEdits(title = "New")) {
        val files = FaultFiles().apply { put("track", file) }
        val result = DurableWriter(files.directory, { "w1" }).write("track", files.track("track"), edits, null)
        assertEquals(WriteResult.Refused(reason), result)
        assertContentEquals(file, files.trackBytes("track"))
    }

    @Test
    fun aFlacPaddingBlockThatReachesIntoTheAudioIsNotFilledAgain() {
        val file = flac(comments, FlacFixtures.PADDING to ByteArray(8192))
        // One flipped bit: 8,192 becomes 40,960.
        val damaged = withLastLength(file, 8192, 40_960)
        assertRefused(damaged, TagRefusal.FLAC_MALFORMED_METADATA)
        assertNull(FlacTagCodec.audioDigest(ByteArraySource(damaged)), "audio that cannot be placed never verifies")
        // The tags are still read: only the write is unsafe.
        assertNull(FlacTagCodec.read(ByteArraySource(damaged)).refusal)
    }

    @Test
    fun aFlacPaddingBlockThatEndsExactlyAtALaterFrameIsNotFilledAgain() {
        val file = flac(comments, FlacFixtures.PADDING to ByteArray(500))
        assertRefused(withLastLength(file, 500, 500 + 3 * frame(0).size), TagRefusal.FLAC_MALFORMED_METADATA)
    }

    @Test
    fun aFlacPaddingBlockThatTakesOnlyTheFirstBytesOfTheAudioIsNotFilledAgain() {
        val file = flac(comments, FlacFixtures.PADDING to ByteArray(512))
        for (taken in listOf(1, 2, 4, 8)) {
            assertRefused(withLastLength(file, 512, 512 + taken), TagRefusal.FLAC_MALFORMED_METADATA)
        }
    }

    @Test
    fun aFlacCoverThatReachesIntoTheAudioIsNotReplacedOrMoved() {
        val picture = FlacFixtures.picture(3, ByteArray(1000) { 3 })
        val file = flac(comments, FlacFixtures.PADDING to ByteArray(500), FlacFixtures.PICTURE to picture)
        for (taken in listOf(4, 1024)) {
            assertRefused(withLastLength(file, picture.size, picture.size + taken), TagRefusal.FLAC_MALFORMED_METADATA)
        }
    }

    @Test
    fun oddFlacFilesWhoseAudioIsSafeAreStillEdited() {
        val junk = ByteArray(2000) { (it * 31 + 7).toByte() }
        val zeroPadded = flac(comments, FlacFixtures.PADDING to ByteArray(2000))
        val start = FlacFixtures.audioStart(zeroPadded)
        val cases = mapOf(
            "padding that is not zero" to flac(comments, FlacFixtures.PADDING to junk),
            "padding of one repeated byte" to flac(comments, FlacFixtures.PADDING to ByteArray(2000) { 0xFF.toByte() }),
            "a first frame that is damaged" to zeroPadded.copyOf().also { it[start] = 0 },
            "a padding length that is too short" to withLastLength(zeroPadded, 2000, 1000),
            "no audio at all" to zeroPadded.copyOf(start),
            "other blocks" to flac(comments, FlacFixtures.APPLICATION to junk, FlacFixtures.PADDING to ByteArray(2000)),
        )
        for ((name, file) in cases) {
            for (edits in listOf(TagEdits(title = "A longer title"), TagEdits(lyrics = "la ".repeat(3000)))) {
                val out = CodecAssertions.assertWriteMatchesExpectation(FlacTagCodec, file, edits)
                val kept = file.copyOfRange(FlacFixtures.audioStart(file), file.size)
                assertContentEquals(kept, out.copyOfRange(out.size - kept.size, out.size), name)
            }
        }
    }

    /** moov of a fragmented file: no chunk offsets, and `mvex` says the samples are in fragments. */
    private fun fragmented(free: ByteArray): ByteArray {
        val moov = Mp4Fixtures.box(
            "moov",
            Mp4Fixtures.leaf("mvhd", ByteArray(100)),
            Mp4Fixtures.trak(emptyList()),
            Mp4Fixtures.box("mvex", Mp4Fixtures.leaf("trex", ByteArray(24))),
            Mp4Fixtures.box("udta", Mp4Fixtures.meta(listOf(Mp4Fixtures.text("©nam", "Song")))),
        )
        return Mp4Fixtures.ftyp() + moov + free +
            Mp4Fixtures.box("moof", Mp4Fixtures.leaf("mfhd", ByteArray(8))) + Mp4Fixtures.leaf("mdat", Mp4Fixtures.samples)
    }

    @Test
    fun mp4FreeSpaceThatSwallowedTheFragmentsIsNotFilledAgain() {
        val sound = fragmented(Mp4Fixtures.free(8))
        assertRefused(sound, TagRefusal.MP4_FRAGMENTED)
        // One flipped bit in the size of an empty free box: 8 becomes 0, which means up to the end of the file.
        val damaged = fragmented(ByteArray(4) + "free".encodeToByteArray())
        assertEquals(listOf("ftyp", "moov", "free"), Mp4Boxes.topLevel(ByteArraySource(damaged))!!.map { it.type })
        assertRefused(damaged, TagRefusal.MP4_FRAGMENTED, TagEdits(lyrics = "la ".repeat(300)))
    }

    @Test
    fun mp4FreeSpaceThatSwallowedTheChunksIsNotFilledAgain() {
        val file = Mp4Fixtures.file(listOf(Mp4Fixtures.text("©nam", "Song")), freeAfterMoov = 64)
        val free = Mp4Boxes.topLevel(ByteArraySource(file))!!.first { it.type == "free" }.offset.toInt()
        val damaged = file.copyOf().also { for (i in 0 until 4) it[free + i] = 0 }
        assertRefused(damaged, TagRefusal.MP4_OFFSET_INSIDE_REWRITE)
    }

    @Test
    fun anId3TagWhoseSizeReachesIntoTheAudioIsRefused() {
        val file = Id3TestTags.build(3, listOf(TestFrame("TIT2", Id3TestTags.latin1Body("Old"))), padding = 512) +
            Id3TestTags.mp3Payload(8192)
        for (bit in 0 until 28) {
            val at = 9 - bit / 7
            val damaged = file.copyOf().also { it[at] = (it[at].toInt() xor (1 shl (bit % 7))).toByte() }
            val source = ByteArraySource(damaged)
            val plan = TagCodecs.plan(source, TagEdits(title = "New"))
            val out = WritePlans.applyInMemory(damaged, plan) ?: continue
            assertContentEquals(file.copyOfRange(file.size - 8192, file.size), out.copyOfRange(out.size - 8192, out.size), "bit $bit")
        }
    }

    @Test
    fun aPatchThatTouchesTheAudioIsNeverAPlan() {
        val file = flac(comments, FlacFixtures.PADDING to ByteArray(500))
        val start = FlacFixtures.audioStart(file).toLong()
        fun planOf(plan: WritePlan.InPlacePatch) = TagCodecs.planSafely(
            object : TagCodec by FlacTagCodec {
                override fun plan(source: RandomAccessSource, edits: TagEdits): WritePlan = plan
            },
            ByteArraySource(file),
            TagEdits(title = "x"),
        )
        val length = file.size.toLong()
        assertIs<WritePlan.InPlacePatch>(planOf(WritePlan.InPlacePatch(listOf(ByteWrite(start - 2, ByteArray(2))), length)))
        assertIs<WritePlan.Refused>(planOf(WritePlan.InPlacePatch(listOf(ByteWrite(start - 2, ByteArray(3))), length)))
        assertIs<WritePlan.Refused>(planOf(WritePlan.InPlacePatch(emptyList(), length - 1)))
    }
}
