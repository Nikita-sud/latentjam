/* Copyright (c) 2026 LatentJam Project. SPDX-License-Identifier: Apache-2.0 */
package io.github.nikitasud.latentjam.playback

import androidx.media3.common.C

/**
 * One track's AAC decoder: LatentJam's own (core/audio-dsp, aac/), not the platform's. The system AAC decoder of
 * older Android versions gives up on frames of ordinary AAC-LC files and plays silence in their place, several times
 * a second (issue #47); a decoder that ships with the app behaves the same on every device.
 *
 * It takes mono and stereo AAC-LC, with or without SBR (HE-AAC) and parametric stereo (HE-AAC v2). [open] returns
 * null for anything else (surround, the other object types), which stays with the platform's decoder. The output is
 * 16-bit PCM, as the platform's decoder gives. A damaged packet becomes a frame of silence, marked as such, so that a
 * track keeps its length and what follows stays in time.
 */
internal class AacPacketDecoder private constructor(private var handle: Long) : PacketPcmDecoder {
    override var channels: Int = 0
        private set
    override var sampleRate: Int = 0
        private set
    override var formatKnown: Boolean = false
        private set

    /** Samples a packet decodes to: 1024, or 2048 with SBR. */
    private var frameSamples: Int = CORE_FRAME_SAMPLES

    // The SBR filterbanks (analysis and synthesis) delay the sound by 481 samples of the core, twice that at the
    // output rate: measured on Apple's HE-AAC, whose output lines up with the encoder's input only with this cut too.
    override val ownDelay: Int get() = if (frameSamples > CORE_FRAME_SAMPLES) SBR_DELAY_SAMPLES else 0

    // Counted in packets of the core, so the same whether or not the first packet has shown SBR yet.
    override val seekWarmUpUs: Long
        get() = minOf(
            SEEK_WARM_UP_PACKETS * frameSamples * C.MICROS_PER_SECOND / maxOf(sampleRate, 1),
            SEEK_WARM_UP_LIMIT_US,
        )
    override val pcmEncoding: Int = C.ENCODING_PCM_16BIT
    override val maxOutputBytes: Int = MAX_FRAME_SAMPLES * MAX_CHANNELS * 2
    override val maxPacketBytes: Int = MAX_PACKET_BYTES
    private val output = ByteArray(maxOutputBytes)
    private var input = ByteArray(0)

    init {
        readFormat()
    }

    private fun readFormat() {
        val format = checkNotNull(NativeAacJni.format(handle))
        sampleRate = format[0]
        channels = format[1]
        frameSamples = format[2]
        formatKnown = format[3] != 0
    }

    override fun decode(source: ByteArray, offset: Int, length: Int): PacketPcmDecoder.Pcm? {
        check(handle != 0L) { "AAC decoder closed" }
        if (length < 1 || length > MAX_PACKET_BYTES) return null
        if (input.size < length) input = ByteArray(length)
        System.arraycopy(source, offset, input, 0, length)
        val written = NativeAacJni.decode(handle, input, length, output)
        if (written < 0) return null
        if (!formatKnown) readFormat()
        return PacketPcmDecoder.Pcm(output, written, damaged = NativeAacJni.damaged(handle))
    }

    override fun reset() {
        if (handle != 0L) NativeAacJni.reset(handle)
    }

    override fun close() {
        if (handle != 0L) NativeAacJni.destroy(handle)
        handle = 0
    }

    companion object {
        /** No access unit is larger: 6,144 bits a channel by the standard, 8,191 bytes by the ADTS length field. */
        const val MAX_PACKET_BYTES = 16384
        private const val MAX_FRAME_SAMPLES = 2048
        private const val CORE_FRAME_SAMPLES = 1024
        private const val SBR_DELAY_SAMPLES = 962

        /**
         * AAC-LC is settled after one packet. The high band of HE-AAC waits for the stream's next SBR header: Apple's
         * encoder sends one every 1 to about 40 packets, and the envelope smoothing wants a few more.
         */
        private const val SEEK_WARM_UP_PACKETS = 48L
        private const val SEEK_WARM_UP_LIMIT_US = 2_500_000L
        private const val MAX_CHANNELS = 2

        /** A decoder for an AudioSpecificConfig, or null when this decoder does not take the stream. */
        fun open(audioSpecificConfig: ByteArray): AacPacketDecoder? {
            val handle = NativeAacJni.create(audioSpecificConfig)
            return if (handle == 0L) null else AacPacketDecoder(handle)
        }

        /**
         * [open], for a stream whose first packet is at hand: null also when this decoder cannot read that packet.
         * A configuration can be one it takes and the stream still not: its elements do not match the channels it
         * names, it carries a program configuration or coupling channels, or its packets are not bare access units.
         */
        fun openFor(audioSpecificConfig: ByteArray, firstPacket: ByteArray, length: Int): AacPacketDecoder? {
            val decoder = open(audioSpecificConfig) ?: return null
            val pcm = if (length in 1..MAX_PACKET_BYTES) decoder.decode(firstPacket, 0, length) else null
            if (pcm == null || pcm.damaged) {
                decoder.close()
                return null
            }
            // A fresh one, not this one reset: a reset makes SBR wait for the stream's next header, as after a seek.
            decoder.close()
            return open(audioSpecificConfig)
        }
    }
}

internal object NativeAacJni {
    init {
        val host = System.getProperty("latentjam.eq.hostLibrary")
        if (host != null) System.load(host) else System.loadLibrary("lj_equalizer")
    }
    external fun create(config: ByteArray): Long
    external fun format(handle: Long): IntArray?
    external fun decode(handle: Long, input: ByteArray, length: Int, output: ByteArray): Int
    external fun damaged(handle: Long): Boolean
    external fun reset(handle: Long)
    external fun destroy(handle: Long)
}
