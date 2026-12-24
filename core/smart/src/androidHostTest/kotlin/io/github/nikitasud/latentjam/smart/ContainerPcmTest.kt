/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart

import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.sin
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue

/** What a stream's format says of its samples: formats as Android's own readers return them. */
internal class ContainerPcmTest {

    private fun matroska(bits: Int?, bigEndian: Int = 0) =
        containerPcm("audio/raw", encodingNamed = false, bitsPerSample = bits, bigEndian = bigEndian)

    @Test
    fun matroskaSamplesOfMoreThan16BitsAreReadAtTheirDepth() {
        assertEquals(ContainerPcm.PACKED_24, matroska(24))
        assertEquals(ContainerPcm.INT_32, matroska(32))
    }

    @Test
    fun aLayoutTheAppDoesNotReadIsRefusedRatherThanReadAsNoise() {
        assertEquals(ContainerPcm.UNREADABLE, matroska(8))
        assertEquals(ContainerPcm.UNREADABLE, matroska(20))
        assertEquals(ContainerPcm.UNREADABLE, matroska(24, bigEndian = 1))
        assertEquals(ContainerPcm.UNREADABLE, matroska(32, bigEndian = 1))
    }

    @Test
    fun whatIsReadRightTodayIsLeftToThePlatform() {
        val asToday = ContainerPcm.AS_THE_PLATFORM_SAYS
        // 16-bit Matroska, whose big-endian samples the platform swaps, and one that does not name its depth.
        assertEquals(asToday, matroska(16))
        assertEquals(asToday, matroska(16, bigEndian = 1))
        assertEquals(asToday, matroska(null))
        assertEquals(asToday, matroska(0))
        // WAV and FLAC: the file's depth beside the encoding of the samples the reader converted.
        assertEquals(asToday, containerPcm("audio/raw", encodingNamed = true, bitsPerSample = 24, bigEndian = null))
        // A reader that gives a depth alone may have converted the samples.
        assertEquals(asToday, containerPcm("audio/raw", encodingNamed = false, bitsPerSample = 24, bigEndian = null))
        // Compressed audio in Matroska names a depth too.
        assertEquals(asToday, containerPcm("audio/flac", encodingNamed = false, bitsPerSample = 24, bigEndian = null))
        assertEquals(asToday, containerPcm(null, encodingNamed = false, bitsPerSample = 24, bigEndian = 0))
    }

    @Test
    fun packed24BitPacketsComeOutAsTheSoundTheyHold() {
        val sound = FloatArray(480) { sin(2 * PI * 440 * it / 48_000).toFloat() * 0.5f }
        val packet = ByteArray(sound.size * 2 * 3)
        for ((frame, value) in sound.withIndex()) for (channel in 0 until 2) {
            val sample = (value * 8_388_607).toInt()
            for (byte in 0 until 3) packet[(frame * 2 + channel) * 3 + byte] = (sample shr (8 * byte)).toByte()
        }
        val decoder = StoredPcmDecoder(channels = 2, sampleRate = 48_000, bytesPerSample = 3)
        val pcm = decoder.decode(packet, packet.size)
        val mono = monoFromPcmBytes(pcm.bytes, pcm.length, decoder.channels, decoder.bytesPerSample, AudioDownmixMode.AVERAGE)
        assertEquals(sound.size, mono.size)
        assertTrue(sound.indices.all { abs(sound[it] - mono[it]) < 1e-6f })
    }
}
