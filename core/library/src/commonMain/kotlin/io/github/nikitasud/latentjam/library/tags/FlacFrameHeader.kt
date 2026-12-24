/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.library.tags

/** Recognises the header every FLAC audio frame starts with (RFC 9639 §9.1), its checksum included. */
internal object FlacFrameHeader {
    /** The longest header: 4 fixed bytes, a 7-byte number, 2 of block size, 2 of sample rate, the checksum. */
    const val MAX_SIZE: Int = 16

    /** True when a whole valid header starts at [at]. */
    fun startsAt(bytes: ByteArray, at: Int): Boolean {
        fun byte(offset: Int): Int = if (at + offset < bytes.size) bytes[at + offset].toInt() and 0xFF else -1
        if (byte(0) != 0xFF || byte(1) and 0xFE != 0xF8) return false
        val blockSize = byte(2) shr 4
        val rate = byte(2) and 0x0F
        val sampleSize = byte(3) shr 1 and 7
        if (byte(3) < 0 || blockSize == 0 || rate == 15 || byte(3) shr 4 > 10 || sampleSize == 3 || byte(3) and 1 != 0) return false
        // The frame or sample number, coded as UTF-8 codes a character: its first byte says how many follow.
        val lead = byte(4)
        val following = when {
            lead < 0 -> return false
            lead < 0x80 -> 0
            lead < 0xC0 || lead == 0xFF -> return false
            else -> (1..6).first { lead and (0x40 shr it) == 0 }
        }
        for (i in 1..following) if (byte(4 + i) and 0xC0 != 0x80) return false
        val size = 5 + following +
            (if (blockSize == 6) 1 else if (blockSize == 7) 2 else 0) +
            (if (rate == 12) 1 else if (rate == 13 || rate == 14) 2 else 0)
        if (at + size >= bytes.size) return false
        return crc8(bytes, at, at + size) == byte(size)
    }

    /**
     * Whether a frame of the stream [streamInfo] describes starts in `bytes[from, until)`; its header may run on
     * past [until]. Asked of bytes that are not audio, so a header must also agree with the stream wherever it
     * names a sample rate, channels or a sample size: one of chance that does is found in no real file.
     */
    fun startsWithin(bytes: ByteArray, from: Int, until: Int, streamInfo: ByteArray): Boolean =
        (from until until).any { at ->
            bytes[at] == 0xFF.toByte() && startsAt(bytes, at) && agrees(bytes[at + 2].toInt(), bytes[at + 3].toInt(), streamInfo)
        }

    private fun agrees(second: Int, third: Int, streamInfo: ByteArray): Boolean {
        fun info(at: Int): Int = streamInfo[at].toInt() and 0xFF
        val rate = SAMPLE_RATES.getOrElse(second and 0x0F) { 0 }
        val channels = (third shr 4 and 0x0F).let { if (it < 8) it + 1 else 2 }
        val bits = SAMPLE_SIZES[third shr 1 and 7]
        return (rate == 0 || rate == (info(10) shl 12 or (info(11) shl 4) or (info(12) shr 4))) &&
            channels == (info(12) shr 1 and 7) + 1 &&
            (bits == 0 || bits == ((info(12) and 1) shl 4 or (info(13) shr 4)) + 1)
    }

    private fun crc8(bytes: ByteArray, from: Int, until: Int): Int {
        var crc = 0
        for (i in from until until) {
            crc = crc xor (bytes[i].toInt() and 0xFF)
            repeat(8) { crc = (if (crc and 0x80 != 0) (crc shl 1) xor 0x07 else crc shl 1) and 0xFF }
        }
        return crc
    }

    /** By code; 0 where the header points at STREAMINFO or carries the rate itself. */
    private val SAMPLE_RATES =
        intArrayOf(0, 88_200, 176_400, 192_000, 8_000, 16_000, 22_050, 24_000, 32_000, 44_100, 48_000, 96_000)
    private val SAMPLE_SIZES = intArrayOf(0, 8, 12, 0, 16, 20, 24, 32)
}
