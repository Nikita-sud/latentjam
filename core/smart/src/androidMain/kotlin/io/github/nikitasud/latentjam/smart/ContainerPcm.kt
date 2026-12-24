/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart

import android.media.MediaFormat

/**
 * What the uncompressed samples of a container hold, where the platform passes them on without saying so.
 *
 * Android's Matroska reader hands out PCM as it is stored and names its bit depth and byte order, but no PCM encoding;
 * the platform's raw "decoder" then passes the bytes through and calls them 16-bit. At 24 bits that is noise, one and a
 * half times as long as the song.
 */
public enum class ContainerPcm {
    /** Nothing to correct: compressed audio, 16-bit PCM, or PCM whose encoding the platform names or converts. */
    AS_THE_PLATFORM_SAYS,

    /** Packed little-endian signed 24-bit samples. */
    PACKED_24,

    /** Little-endian signed 32-bit samples. */
    INT_32,

    /** Certainly not 16-bit samples, and not a layout the app reads: no audio is better than noise. */
    UNREADABLE,
}

/** [ContainerPcm] of the stream [this] describes, as the platform's extractor returned it. */
public fun MediaFormat.containerPcm(): ContainerPcm {
    fun int(key: String): Int? = if (containsKey(key)) getInteger(key) else null
    return containerPcm(
        mime = getString(MediaFormat.KEY_MIME),
        encodingNamed = containsKey(MediaFormat.KEY_PCM_ENCODING),
        bitsPerSample = int("bits-per-sample"),
        bigEndian = int("pcm-big-endian"),
    )
}

/**
 * [bigEndian] is the reader's byte order flag, 0 or 1, null when it gave none. Only a stream with the flag and with no
 * encoding is judged: WAV and FLAC name an encoding (their readers convert the samples, whatever the file's bit depth),
 * and a reader that gives a depth alone may have converted them too.
 */
internal fun containerPcm(mime: String?, encodingNamed: Boolean, bitsPerSample: Int?, bigEndian: Int?): ContainerPcm = when {
    !mime.equals("audio/raw", ignoreCase = true) || encodingNamed || bigEndian == null -> ContainerPcm.AS_THE_PLATFORM_SAYS
    // 0: the file does not name its depth.
    bitsPerSample == null || bitsPerSample <= 0 || bitsPerSample == 16 -> ContainerPcm.AS_THE_PLATFORM_SAYS
    // The platform swaps the bytes of 16-bit samples only.
    bigEndian != 0 -> ContainerPcm.UNREADABLE
    bitsPerSample == 24 -> ContainerPcm.PACKED_24
    bitsPerSample == 32 -> ContainerPcm.INT_32
    else -> ContainerPcm.UNREADABLE
}

/** The container's own samples as PCM: its packets are the sound already, so no codec has a say in what they are. */
internal class StoredPcmDecoder(
    override val channels: Int,
    override val sampleRate: Int,
    override val bytesPerSample: Int,
) : AppPcmDecoder {
    /** Almost a second of 24-bit stereo at 96 kHz; muxers write blocks of some tens of milliseconds. */
    override val maxPacketBytes: Int get() = 512 * 1024

    override fun decode(packet: ByteArray, length: Int): AppPcm = AppPcm(packet, length)

    override fun close() {}
}
