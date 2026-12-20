/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import io.github.nikitasud.latentjam.smart.AppPcm
import io.github.nikitasud.latentjam.smart.AppPcmDecoder
import io.github.nikitasud.latentjam.smart.AppPcmDecoderFactory

/**
 * The decoders playback has, for the library analysis, which otherwise knows only the platform's codecs.
 *
 * Apple Lossless (issue #34): without it an ALAC file plays but is never analysed, so SMART never picks it and the
 * Map does not show it. Any channel count is fine here: the analysis mixes down to mono, so the channel order that
 * keeps playback to stereo does not matter.
 *
 * AAC (issue #47): the platform has a decoder, but on older Android versions it puts silence in place of frames. The
 * app's own is [preferred], so that the analysis hears what playback plays.
 */
public object AppAnalysisDecoders : AppPcmDecoderFactory {
    private const val ALAC = "audio/alac"
    private const val AAC = "audio/mp4a-latm"

    override fun preferred(mime: String): Boolean = mime == AAC

    override fun open(mime: String, configuration: ByteArray): AppPcmDecoder? {
        val decoder: PacketPcmDecoder = when (mime) {
            ALAC -> AlacPacketDecoder.open(configuration)
            // A stream that names its sample rate only with its first frame stays with the platform: the analysis
            // asks for the rate before it reads.
            AAC -> AacPacketDecoder.open(configuration)?.let { if (it.formatKnown) it else it.close().let { null } }
            else -> null
        } ?: return null
        val sampleBytes = if (decoder is AlacPacketDecoder) decoder.maxOutputBytes / (decoder.frameLength * decoder.channels) else 2
        return object : AppPcmDecoder {
            override val channels: Int = decoder.channels
            override val sampleRate: Int = decoder.sampleRate
            override val bytesPerSample: Int = sampleBytes
            override val maxPacketBytes: Int = decoder.maxPacketBytes
            private var proven = false

            // A packet that cannot be read before any that could is no audio of this decoder's: null, and the
            // analysis goes to the platform's decoder. After a good one it is a damaged frame, and silence.
            override fun decode(packet: ByteArray, length: Int): AppPcm? {
                val pcm = decoder.decode(packet, 0, length) ?: return null
                if (pcm.damaged && !proven) return null
                proven = true
                return AppPcm(pcm.bytes, pcm.length)
            }
            override fun close() = decoder.close()
        }
    }
}
