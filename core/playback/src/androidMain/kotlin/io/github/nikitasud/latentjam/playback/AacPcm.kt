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
 * 16-bit PCM, as the platform's decoder gives. A damaged packet becomes a frame of silence, so that a track keeps its
 * length and what follows stays in time.
 */
internal class AacPacketDecoder private constructor(private var handle: Long) : PacketPcmDecoder {
    override var channels: Int = 0
        private set
    override var sampleRate: Int = 0
        private set
    override var formatKnown: Boolean = false
        private set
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
        return PacketPcmDecoder.Pcm(output, written)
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
        private const val MAX_CHANNELS = 2

        /** A decoder for an AudioSpecificConfig, or null when this decoder does not take the stream. */
        fun open(audioSpecificConfig: ByteArray): AacPacketDecoder? {
            val handle = NativeAacJni.create(audioSpecificConfig)
            return if (handle == 0L) null else AacPacketDecoder(handle)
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
    external fun reset(handle: Long)
    external fun destroy(handle: Long)
}
