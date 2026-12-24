/* Copyright (c) 2026 LatentJam Project. SPDX-License-Identifier: Apache-2.0 */
package io.github.nikitasud.latentjam.playback

import androidx.media3.common.C
import androidx.media3.common.DataReader
import androidx.media3.common.Format
import androidx.media3.common.MimeTypes
import androidx.media3.common.util.ParsableByteArray
import androidx.media3.extractor.DefaultExtractorInput
import androidx.media3.extractor.Extractor
import androidx.media3.extractor.ExtractorOutput
import androidx.media3.extractor.PositionHolder
import androidx.media3.extractor.SeekMap
import androidx.media3.extractor.TrackOutput
import androidx.media3.extractor.mp4.Mp4Extractor
import java.io.ByteArrayOutputStream
import kotlin.random.Random
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

/**
 * Apple Lossless through the extractor wrapper and Apple's decoder (issue #34). The expected PCM is
 * ffmpeg's own decode of the same files: two independent decoders must agree bit for bit.
 */
class AlacPcmTest {
    @Test
    fun sixteenBitAlacDecodesToTheSamePcmAsAnIndependentDecoder() {
        val result = extract("alac16.m4a")
        assertEquals(MimeTypes.AUDIO_RAW, result.audioFormat.sampleMimeType)
        assertEquals(C.ENCODING_PCM_16BIT, result.audioFormat.pcmEncoding)
        assertEquals(2, result.audioFormat.channelCount)
        assertEquals(44100, result.audioFormat.sampleRate)
        assertContentEquals(resource("alac16.pcm"), result.pcm)
    }

    @Test
    fun twentyFourBitAlacDecodesToPacked24BitPcm() {
        val result = extract("alac24.m4a")
        assertEquals(C.ENCODING_PCM_24BIT, result.audioFormat.pcmEncoding)
        assertContentEquals(resource("alac24.pcm"), result.pcm)
    }

    @Test
    fun aCoverStoredAsAVideoTrackLeavesTheAudioIntact() {
        // The file in issue #34 carried its cover as a second, video track and its index at the end.
        val result = extract("alac16_cover.m4a")
        assertContentEquals(resource("alac16.pcm"), result.pcm)
    }

    @Test
    fun damagedPacketsFailCleanlyInsteadOfCrashing() {
        val result = extract("alac16.m4a")
        val decoder = assertNotNull(AlacPacketDecoder.open(result.cookie))
        val random = Random(34)
        decoder.use {
            repeat(2_000) {
                val packet = result.packets[random.nextInt(result.packets.size)].copyOf()
                when (random.nextInt(3)) {
                    0 -> repeat(1 + random.nextInt(8)) { packet[random.nextInt(packet.size)] = random.nextInt(256).toByte() }
                    1 -> random.nextBytes(packet)
                    else -> packet.fill(0xFF.toByte())
                }
                val length = 1 + random.nextInt(packet.size)
                val pcm = decoder.decode(packet, 0, length)
                if (pcm != null) assertTrue(pcm.length in 0..decoder.maxOutputBytes)
            }
        }
    }

    @Test
    fun aDamagedPacketAfterAGoodOneIsSilenceAndTheTrackGoesOn() {
        val file = resource("alac16.m4a")
        val packets = extract("alac16.m4a").packets
        val frame = 4096 * 4
        for (broken in listOf(1, packets.lastIndex)) {
            // Its element type is one ALAC does not have.
            val damaged = file.copyOf()
            damaged.fill(0xA0.toByte(), indexOf(file, packets[broken]), indexOf(file, packets[broken]) + packets[broken].size)
            val wrapped = Capture().also { runExtractor(DecodedPcmExtractor(Mp4Extractor()), damaged, it) }
            val expected = resource("alac16.pcm")
            // The last packet is a short one: the length the container states ends its silence.
            expected.fill(0, broken * frame, minOf(expected.size, (broken + 1) * frame))
            assertContentEquals(expected, wrapped.tracks.values.single().data.toByteArray(), "packet $broken")
        }
    }

    @Test
    fun aDamagedShortPacketIsSilenceOfTheLengthItsHeaderNames() {
        val result = extract("alac16.m4a")
        val short = result.packets.last()
        assertNotNull(AlacPacketDecoder.open(result.cookie)).use { decoder ->
            val length = assertNotNull(decoder.decode(short, 0, short.size)).length
            assertTrue(length in 1 until decoder.maxOutputBytes)
            // Cut off after its header.
            val silence = assertNotNull(decoder.decode(short, 0, 40))
            assertTrue(silence.damaged)
            assertEquals(length, silence.length)
            assertTrue(silence.bytes.take(length).all { it == 0.toByte() })
        }
    }

    @Test
    fun aStreamThatIsDamagedThroughoutStillFails() {
        val result = extract("alac16.m4a")
        // An element type ALAC does not have, an end without any sound before it, noise.
        val noise = Random(7).nextBytes(500).also { it[0] = 0 }
        for (packet in listOf(ByteArray(500) { 0xA0.toByte() }, ByteArray(500) { 0xFF.toByte() }, noise)) {
            assertNotNull(AlacPacketDecoder.open(result.cookie)).use { decoder ->
                repeat(5) { assertNull(decoder.decode(packet, 0, packet.size)) }
            }
            val output = DecodedPcmTrackOutput(Track())
            output.format(Format.Builder().setSampleMimeType(MimeTypes.AUDIO_ALAC).setChannelCount(2).setSampleRate(44100)
                .setInitializationData(listOf(result.cookie)).build())
            output.sampleData(ParsableByteArray(packet), packet.size, TrackOutput.SAMPLE_DATA_PART_MAIN)
            val failure = runCatching { output.sampleMetadata(0, C.BUFFER_FLAG_KEY_FRAME, packet.size, 0, null) }
            assertTrue(failure.exceptionOrNull() is androidx.media3.common.ParserException, "${failure.exceptionOrNull()}")
        }
    }

    @Test
    fun aPacketWhereFfmpegLeavesTheFormatPlays() {
        // 80 frames written by ffmpeg 8.0: both channels at -16384, from frame 24 on at 16384, the right one from
        // frame 48 on at -16384 again. The jump of half the range right after zeros is where its encoder and the
        // format part.
        val packet = (
            "200010000000a000020f080113fffe0001ffea110801e3fffe0001fff9ff3fff80" +
                "00000000000000000000000000000000000000000000000000000ffc0003fe11ffff837ffe02ff812000000000" +
                "00000000000000000000000000000000000000000000000000000000000000000000000000001c7ff7fffffc1e" +
                "01ff07807e83ff0200000000000000000000000000000000000000000000000000000007"
            ).chunked(2).map { it.toInt(16).toByte() }.toByteArray()
        val want = ShortArray(160) { i -> if (i / 2 >= 24 && (i % 2 == 0 || i / 2 < 48)) 16384 else -16384 }
        assertNotNull(AlacPacketDecoder.open(extract("alac16.m4a").cookie)).use { decoder ->
            val pcm = assertNotNull(decoder.decode(packet, 0, packet.size))
            val got = ShortArray(pcm.length / 2) { ((pcm.bytes[2 * it].toInt() and 255) or (pcm.bytes[2 * it + 1].toInt() shl 8)).toShort() }
            assertContentEquals(want, got)
            assertEquals(false, pcm.damaged)
        }
    }

    @Test
    fun sumsPastThirtyTwoBitsWrapAround() {
        // A 32-bit packet whose prediction runs past the range on purpose; the format takes the low 32 bits. An
        // optimising compiler that may assume such sums never happen decodes it wrong.
        val packet = resource("wrap32.packet")
        assertNotNull(AlacPacketDecoder.open(resource("wrap32.cookie"))).use { decoder ->
            val pcm = assertNotNull(decoder.decode(packet, 0, packet.size))
            assertContentEquals(resource("wrap32.pcm"), pcm.bytes.copyOf(pcm.length))
        }
    }

    /** Where [part] starts in [whole]. */
    private fun indexOf(whole: ByteArray, part: ByteArray): Int =
        (0..whole.size - part.size).first { at -> part.indices.all { whole[at + it] == part[it] } }

    @Test
    fun anUnreadableConfigurationOpensNoDecoder() {
        assertNull(AlacPacketDecoder.open(ByteArray(10)))
        assertNull(AlacPacketDecoder.open(ByteArray(24))) // frame length 0, bit depth 0
        val badDepth = ByteArray(24).also { it[3] = 16; it[5] = 7; it[9] = 2; it[23] = 0x44 }
        assertNull(AlacPacketDecoder.open(badDepth))
    }

    @Test
    fun aFrameLengthShorterThanThePredictorsWarmUpOpensNoDecoder() {
        // The decoder's predictor writes its warm-up samples (up to 31 of them, a count the packet gives) whatever the
        // frame length, into buffers of one frame: a shorter frame is a write past them.
        val real = extract("alac16.m4a").cookie
        fun withFrameLength(frames: Int) = real.copyOf().also { it[0] = 0; it[1] = 0; it[2] = 0; it[3] = frames.toByte() }
        for (frames in listOf(1, 4, 31)) assertNull(AlacPacketDecoder.open(withFrameLength(frames)), "frame length $frames")
        assertNotNull(AlacPacketDecoder.open(withFrameLength(32))).close()
    }

    @Test
    fun surroundAlacIsLeftToThePlatform() {
        // Apple orders 5.1 as C L R Ls Rs LFE, Android as FL FR FC LFE BL BR: decoded here it would play on the wrong
        // speakers, so more than two channels pass through untouched.
        val result = extract("alac16.m4a")
        val surround = result.cookie.copyOf().also { it[9] = 6 }
        val alac = Format.Builder().setSampleMimeType(MimeTypes.AUDIO_ALAC).setChannelCount(6).setSampleRate(44100)
            .setInitializationData(listOf(surround)).build()
        val inner = Track()
        DecodedPcmTrackOutput(inner).format(alac)
        assertEquals(MimeTypes.AUDIO_ALAC, inner.format?.sampleMimeType)
        val stereo = Track()
        DecodedPcmTrackOutput(stereo).format(alac.buildUpon().setChannelCount(2).setInitializationData(listOf(result.cookie)).build())
        assertEquals(MimeTypes.AUDIO_RAW, stereo.format?.sampleMimeType)
    }

    @Test
    fun aSampleSizeNoAlacFrameCanHaveIsRefusedBeforeItIsAllocated() {
        val result = extract("alac16.m4a")
        val output = DecodedPcmTrackOutput(Track())
        output.format(Format.Builder().setSampleMimeType(MimeTypes.AUDIO_ALAC).setChannelCount(2).setSampleRate(44100)
            .setInitializationData(listOf(result.cookie)).build())
        val claimed = 512 * 1024 * 1024
        val failure = runCatching { output.sampleData(ParsableByteArray(ByteArray(16)), claimed, TrackOutput.SAMPLE_DATA_PART_MAIN) }
        assertTrue(failure.exceptionOrNull() is androidx.media3.common.ParserException, "${failure.exceptionOrNull()}")
    }

    private class Extracted(
        val audioFormat: Format,
        val pcm: ByteArray,
        val cookie: ByteArray,
        val packets: List<ByteArray>,
    )

    /** Runs [name] through Mp4Extractor twice: wrapped (the PCM) and bare (the ALAC packets). */
    private fun extract(name: String): Extracted {
        val bytes = resource(name)
        val wrapped = Capture().also { runExtractor(DecodedPcmExtractor(Mp4Extractor()), bytes, it) }
        val bare = Capture().also { runExtractor(Mp4Extractor(), bytes, it) }
        val audio = wrapped.tracks.values.single { it.format?.let { f -> MimeTypes.isAudio(f.sampleMimeType) } == true }
        val bareAudio = bare.tracks.values.single { it.format?.sampleMimeType == MimeTypes.AUDIO_ALAC }
        return Extracted(
            audioFormat = checkNotNull(audio.format),
            pcm = audio.data.toByteArray(),
            cookie = checkNotNull(bareAudio.format).initializationData.first(),
            packets = bareAudio.samples(),
        )
    }

    private fun resource(name: String): ByteArray =
        checkNotNull(javaClass.classLoader.getResourceAsStream("alac/$name")) { "missing alac/$name" }.use { it.readBytes() }
}
