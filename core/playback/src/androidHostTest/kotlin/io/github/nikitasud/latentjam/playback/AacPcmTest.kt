/* Copyright (c) 2026 LatentJam Project. SPDX-License-Identifier: Apache-2.0 */
package io.github.nikitasud.latentjam.playback

import androidx.media3.common.C
import androidx.media3.common.Format
import androidx.media3.common.MimeTypes
import androidx.media3.common.util.ParsableByteArray
import androidx.media3.extractor.TrackOutput
import androidx.media3.extractor.mp4.Mp4Extractor
import kotlin.math.abs
import kotlin.random.Random
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

/**
 * AAC through the extractor wrapper and LatentJam's own decoder (issue #47). The expected PCM is ffmpeg's decode of
 * the same packets: two independent decoders must agree to the last bit of 16, give or take its rounding.
 */
class AacPcmTest {
    @Test
    fun aacLcDecodesToTheSamePcmAsAnIndependentDecoder() {
        val result = extract("lc.m4a")
        assertEquals(MimeTypes.AUDIO_RAW, result.audioFormat.sampleMimeType)
        assertEquals(C.ENCODING_PCM_16BIT, result.audioFormat.pcmEncoding)
        assertEquals(2, result.audioFormat.channelCount)
        assertEquals(44100, result.audioFormat.sampleRate)
        assertClose(resource("lc.pcm"), result.pcm, tolerance = 1)
    }

    @Test
    fun thePrimingTheEncoderWroteStaysNamedForThePlayerToCut() {
        // The player cuts the encoder's priming off the decoded sound by these two numbers, as it does for the
        // platform's decoder: they must survive the change to PCM.
        val result = extract("lc_apple.m4a")
        assertEquals(2112, result.audioFormat.encoderDelay)
        assertEquals(result.bareFormat.encoderPadding, result.audioFormat.encoderPadding)
        assertTrue(result.audioFormat.encoderPadding > 0)
        assertClose(resource("lc_apple.pcm"), result.pcm, tolerance = 1)
    }

    @Test
    fun heAacPlaysAtItsFullRate() {
        // The core is 22.05 kHz; SBR doubles it.
        val result = extract("he.m4a")
        assertEquals(44100, result.audioFormat.sampleRate)
        assertEquals(2, result.audioFormat.channelCount)
        assertClose(resource("he.pcm"), result.pcm, tolerance = 1)
    }

    @Test
    fun heAacV2PlaysInStereo() {
        // A mono core with parametric stereo.
        val result = extract("hev2.m4a")
        assertEquals(44100, result.audioFormat.sampleRate)
        assertEquals(2, result.audioFormat.channelCount)
        assertClose(resource("hev2.pcm"), result.pcm, tolerance = 1)
    }

    @Test
    fun aStreamThatDoesNotNameItsHighBandIsRecognisedByItsFirstPacket() {
        // The same packets under a configuration that says only "AAC-LC, 22.05 kHz, mono", as an ADTS file has it:
        // the format waits for the first packet, a damaged one is passed over, and the priming is counted anew.
        val result = extract("hev2.m4a")
        val plain = Format.Builder().setSampleMimeType(MimeTypes.AUDIO_AAC).setChannelCount(1).setSampleRate(22050)
            .setEncoderDelay(1000).setEncoderPadding(10).setInitializationData(listOf(byteArrayOf(0x13, 0x88.toByte()))).build()
        val inner = Track()
        val output = DecodedPcmTrackOutput(inner)
        output.format(plain)
        assertNull(inner.format, "nothing is known before the first packet")
        fun feed(packet: ByteArray) {
            output.sampleData(ParsableByteArray(packet), packet.size, TrackOutput.SAMPLE_DATA_PART_MAIN)
            output.sampleMetadata(0, C.BUFFER_FLAG_KEY_FRAME, packet.size, 0, null)
        }
        feed(ByteArray(40) { 0xFF.toByte() })
        assertNull(inner.format, "a damaged packet settles nothing")
        assertEquals(0, inner.data.size())
        result.packets.forEach(::feed)
        val format = assertNotNull(inner.format)
        assertEquals(MimeTypes.AUDIO_RAW, format.sampleMimeType)
        assertEquals(44100, format.sampleRate)
        assertEquals(2, format.channelCount)
        assertEquals(2000, format.encoderDelay)
        assertEquals(20, format.encoderPadding)
        assertClose(resource("hev2.pcm"), inner.data.toByteArray(), tolerance = 1)
        // The analysis asks for the rate before it reads, so such a stream stays with the platform there.
        assertNull(AppAnalysisDecoders.open("audio/mp4a-latm", byteArrayOf(0x13, 0x88.toByte())))
    }

    @Test
    fun aDamagedPacketIsAFrameOfSilenceAndTheNextOnesPlay() {
        val result = extract("lc.m4a")
        val decoder = assertNotNull(AacPacketDecoder.open(result.configuration))
        decoder.use {
            val frameBytes = 1024 * 2 * 2
            val good = assertNotNull(decoder.decode(result.packets[0], 0, result.packets[0].size))
            assertEquals(frameBytes, good.length)
            val broken = ByteArray(result.packets[1].size) { 0xFF.toByte() }
            val silence = assertNotNull(decoder.decode(broken, 0, broken.size))
            assertEquals(frameBytes, silence.length)
            assertTrue(silence.bytes.take(silence.length).all { it == 0.toByte() })
            var loud = false
            for (packet in result.packets.drop(2)) {
                val pcm = assertNotNull(decoder.decode(packet, 0, packet.size))
                assertEquals(frameBytes, pcm.length)
                if (pcm.bytes.take(pcm.length).any { it != 0.toByte() }) loud = true
            }
            assertTrue(loud)
        }
    }

    @Test
    fun aStreamTheDecoderCannotReadGoesToThePlatformWithItsFirstPackets() {
        // Stereo packets under a configuration that says mono: every packet is refused. After a few of them the
        // track is the platform's again, as it came from the file, and no packet is lost.
        val result = extract("lc.m4a")
        val mislabelled = result.bareFormat.buildUpon().setChannelCount(1).setInitializationData(listOf(byteArrayOf(0x12, 0x08))).build()
        val inner = Track()
        val output = DecodedPcmTrackOutput(inner)
        output.format(mislabelled)
        assertEquals(MimeTypes.AUDIO_RAW, inner.format?.sampleMimeType)
        val packets = result.packets.take(10)
        for (packet in packets) {
            output.sampleData(ParsableByteArray(packet), packet.size, TrackOutput.SAMPLE_DATA_PART_MAIN)
            output.sampleMetadata(0, C.BUFFER_FLAG_KEY_FRAME, packet.size, 0, null)
        }
        assertEquals(MimeTypes.AUDIO_AAC, inner.format?.sampleMimeType)
        assertEquals(packets.map { it.toList() }, inner.samples().map { it.toList() })
        assertNull(AacPacketDecoder.openFor(byteArrayOf(0x12, 0x08), packets[0], packets[0].size))
        assertNotNull(AacPacketDecoder.openFor(result.configuration, packets[0], packets[0].size)).close()
    }

    @Test
    fun anEmptySampleIsPassedOver() {
        val result = extract("lc.m4a")
        val inner = Track()
        val output = DecodedPcmTrackOutput(inner)
        output.format(result.bareFormat)
        output.sampleMetadata(0, C.BUFFER_FLAG_KEY_FRAME, 0, 0, null)
        val packet = result.packets[0]
        output.sampleData(ParsableByteArray(packet), packet.size, TrackOutput.SAMPLE_DATA_PART_MAIN)
        output.sampleMetadata(0, C.BUFFER_FLAG_KEY_FRAME, packet.size, 0, null)
        assertEquals(1024 * 2 * 2, inner.data.size())
    }

    @Test
    fun aSeekDropsWhatWasHeldAndTheDecoderGoesOn() {
        val result = extract("he.m4a")
        val inner = Track()
        val output = DecodedPcmTrackOutput(inner)
        output.format(result.bareFormat)
        fun feed(packet: ByteArray) {
            output.sampleData(ParsableByteArray(packet), packet.size, TrackOutput.SAMPLE_DATA_PART_MAIN)
            output.sampleMetadata(0, C.BUFFER_FLAG_KEY_FRAME, packet.size, 0, null)
        }
        result.packets.take(5).forEach(::feed)
        output.sampleData(ParsableByteArray(ByteArray(7)), 7, TrackOutput.SAMPLE_DATA_PART_MAIN) // cut off by the seek
        output.discardPending()
        result.packets.drop(12).forEach(::feed)
        assertEquals((5 + result.packets.size - 12) * 2048 * 2 * 2, inner.data.size())
        // Some frames after the seek the sound is that of a straight decode again, to within its noise.
        val straight = resource("he.pcm")
        val tail = 6 * 2048 * 2 * 2
        val got = inner.data.toByteArray()
        fun energy(bytes: ByteArray, from: Int): Double {
            var sum = 0.0
            for (at in from until from + tail step 2) {
                val v = ((bytes[at].toInt() and 255) or (bytes[at + 1].toInt() shl 8)).toDouble()
                sum += v * v
            }
            return sum
        }
        val ratio = energy(got, got.size - tail) / energy(straight, straight.size - tail)
        assertTrue(ratio in 0.8..1.25, "energy after the seek is $ratio of a straight decode")
    }

    @Test
    fun randomDamageNeverCrashesTheDecoder() {
        val result = extract("lc.m4a")
        val decoder = assertNotNull(AacPacketDecoder.open(result.configuration))
        val random = Random(47)
        decoder.use {
            repeat(4_000) {
                val packet = result.packets[random.nextInt(result.packets.size)].copyOf()
                when (random.nextInt(4)) {
                    0 -> repeat(1 + random.nextInt(8)) { packet[random.nextInt(packet.size)] = random.nextInt(256).toByte() }
                    1 -> random.nextBytes(packet)
                    2 -> packet[random.nextInt(packet.size)] = (packet[0].toInt() xor (1 shl random.nextInt(8))).toByte()
                    else -> packet.fill(0xFF.toByte())
                }
                val length = 1 + random.nextInt(packet.size)
                val pcm = assertNotNull(decoder.decode(packet, 0, length))
                assertEquals(1024 * 2 * 2, pcm.length)
                if (random.nextInt(50) == 0) decoder.reset()
            }
        }
    }

    @Test
    fun streamsThisDecoderDoesNotTakeAreLeftToThePlatform() {
        val stereo = extract("lc.m4a").configuration
        assertNotNull(AacPacketDecoder.open(stereo)).close()
        // AAC-LC, 44.1 kHz, channel configuration 6 (5.1).
        val surround = byteArrayOf(0x12, 0x30)
        // AAC Main (object type 1) and AAC-LC with 960-sample frames.
        val main = byteArrayOf(0x0A, 0x10)
        val short960 = byteArrayOf(0x12, 0x14)
        for (refused in listOf(surround, main, short960, ByteArray(0), ByteArray(1), ByteArray(2))) {
            assertNull(AacPacketDecoder.open(refused), refused.joinToString(" ") { "%02x".format(it) })
        }
        val inner = Track()
        DecodedPcmTrackOutput(inner).format(
            Format.Builder().setSampleMimeType(MimeTypes.AUDIO_AAC).setChannelCount(6).setSampleRate(44100)
                .setInitializationData(listOf(surround)).build(),
        )
        assertEquals(MimeTypes.AUDIO_AAC, inner.format?.sampleMimeType)
    }

    @Test
    fun aSampleSizeNoAacFrameCanHaveIsRefusedBeforeItIsAllocated() {
        val result = extract("lc.m4a")
        val output = DecodedPcmTrackOutput(Track())
        output.format(result.bareFormat)
        val claimed = 512 * 1024 * 1024
        val failure = runCatching { output.sampleData(ParsableByteArray(ByteArray(16)), claimed, TrackOutput.SAMPLE_DATA_PART_MAIN) }
        assertTrue(failure.exceptionOrNull() is androidx.media3.common.ParserException, "${failure.exceptionOrNull()}")
    }

    @Test
    fun theAnalysisPrefersTheAppsDecoderForAacOnly() {
        assertTrue(AppAnalysisDecoders.preferred("audio/mp4a-latm"))
        assertTrue(!AppAnalysisDecoders.preferred("audio/alac"))
        assertTrue(!AppAnalysisDecoders.preferred("audio/mpeg"))
        val result = extract("lc.m4a")
        val decoder = assertNotNull(AppAnalysisDecoders.open("audio/mp4a-latm", result.configuration))
        decoder.use {
            assertEquals(2, it.channels)
            assertEquals(44100, it.sampleRate)
            assertEquals(2, it.bytesPerSample)
            assertEquals(1024 * 2 * 2, assertNotNull(it.decode(result.packets[0], result.packets[0].size)).length)
        }
    }

    private fun assertClose(expected: ByteArray, actual: ByteArray, tolerance: Int) {
        assertEquals(expected.size, actual.size, "PCM length")
        fun sample(bytes: ByteArray, at: Int) = (bytes[at].toInt() and 255) or (bytes[at + 1].toInt() shl 8)
        var worst = 0
        var energy = 0L
        for (at in expected.indices step 2) {
            worst = maxOf(worst, abs(sample(expected, at) - sample(actual, at)))
            energy += abs(sample(expected, at))
        }
        assertTrue(energy > expected.size, "the reference is not silence")
        assertTrue(worst <= tolerance, "largest difference $worst of 65536")
    }

    private class Extracted(
        val audioFormat: Format,
        val bareFormat: Format,
        val pcm: ByteArray,
        val configuration: ByteArray,
        val packets: List<ByteArray>,
    )

    /** Runs [name] through Mp4Extractor twice: wrapped (the PCM) and bare (the AAC packets). */
    private fun extract(name: String): Extracted {
        val bytes = resource(name)
        val wrapped = Capture().also { runExtractor(DecodedPcmExtractor(Mp4Extractor()), bytes, it) }
        val bare = Capture().also { runExtractor(Mp4Extractor(), bytes, it) }
        val audio = wrapped.tracks.values.single { it.format?.let { f -> MimeTypes.isAudio(f.sampleMimeType) } == true }
        val bareAudio = bare.tracks.values.single { it.format?.sampleMimeType == MimeTypes.AUDIO_AAC }
        val bareFormat = checkNotNull(bareAudio.format)
        return Extracted(
            audioFormat = checkNotNull(audio.format),
            bareFormat = bareFormat,
            pcm = audio.data.toByteArray(),
            configuration = bareFormat.initializationData.first(),
            packets = bareAudio.samples(),
        )
    }

    private fun resource(name: String): ByteArray =
        checkNotNull(javaClass.classLoader.getResourceAsStream("aac/$name")) { "missing aac/$name" }.use { it.readBytes() }
}
