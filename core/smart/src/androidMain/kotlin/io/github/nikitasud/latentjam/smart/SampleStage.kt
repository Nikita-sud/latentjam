/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart

import android.media.MediaExtractor
import android.media.MediaFormat
import android.os.Build
import java.nio.ByteBuffer

/**
 * The app's own buffer between a [MediaExtractor] and a codec's input buffer.
 *
 * A codec's input buffer is memory of the codec: once the codec is stopped or released (by the system too, which
 * takes a codec back from an app that has held one of its buffers for half a second), the buffer points at memory
 * that is no longer mapped. `MediaExtractor.readSampleData` writes into it from native code with no check that it is
 * still there, so a file read that is in progress at that moment ends the process with a segmentation fault. Reading
 * a file can take long; copying a packet cannot. So the sample is read here first, and the codec's buffer is asked
 * for only afterwards and filled by [copyInto], which holds it for the time of one copy.
 *
 * Not safe for use from more than one thread.
 */
public class SampleStage(
    initialBytes: Int = INITIAL_BYTES,
    private val limitBytes: Int = LIMIT_BYTES,
) {
    /** After [read]: the sample, from position 0 to the limit. */
    public var buffer: ByteBuffer = ByteBuffer.allocateDirect(initialBytes)
        private set

    /** Reads the extractor's current sample; its size, or a negative number at the end of the stream. */
    public fun read(extractor: MediaExtractor): Int = read(
        knownSize = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) extractor.sampleSize else -1L,
    ) { extractor.readSampleData(it, 0) }

    /**
     * [read] puts the current sample at the start of the buffer it is given and returns its size, or refuses a buffer
     * smaller than the sample with [IllegalArgumentException] (as the platform does). [knownSize] is the sample's
     * size where the platform tells it beforehand (Android 9), else negative: then the buffer grows after each
     * refusal. No more than [limitBytes] is ever allocated for what a file claims.
     */
    public fun read(knownSize: Long, read: (ByteBuffer) -> Int): Int {
        if (knownSize > limitBytes) throw SampleTooLargeException(knownSize, limitBytes)
        if (knownSize > buffer.capacity()) grow(knownSize.toInt())
        while (true) {
            buffer.clear()
            val size = try {
                read(buffer)
            } catch (refused: IllegalArgumentException) {
                // The same exception stands for a failed read. Where the size was known, the buffer had room for it.
                if (knownSize >= 0 || buffer.capacity() >= limitBytes) throw refused
                grow(buffer.capacity() + 1)
                continue
            }
            if (size >= 0) {
                buffer.limit(size)
                buffer.position(0)
            }
            return size
        }
    }

    /** Copies the [size] bytes last read to the start of [codecInput], a buffer the codec has just handed out. */
    public fun copyInto(codecInput: ByteBuffer, size: Int) {
        if (size > codecInput.capacity()) throw SampleTooLargeException(size.toLong(), codecInput.capacity())
        codecInput.clear()
        codecInput.put(buffer.duplicate().apply { position(0); limit(size) })
    }

    private fun grow(atLeast: Int) {
        val doubled = (buffer.capacity().toLong() * 2).coerceAtMost(limitBytes.toLong()).toInt()
        buffer = ByteBuffer.allocateDirect(maxOf(atLeast, doubled).coerceAtMost(limitBytes))
    }

    public companion object {
        public const val INITIAL_BYTES: Int = 64 * 1024

        /** Far above any audio packet; below what a 48 MB heap cannot spare for a file's false claim. */
        public const val LIMIT_BYTES: Int = 4 * 1024 * 1024

        /**
         * The room asked of a codec for one input packet. Codecs size their input for common packets (Opus: 5,760
         * bytes), and a valid file can hold longer ones (Opus with 120 ms packets at a high bitrate: 7,650). The
         * longest Opus packet is 61,295 bytes.
         */
        public const val MIN_CODEC_INPUT_BYTES: Int = 64 * 1024
    }
}

/** A sample of [size] bytes where there is room for [room]. */
public class SampleTooLargeException(public val size: Long, public val room: Int) :
    Exception("A sample of $size bytes exceeds the $room bytes there is room for")

/** The input room to ask a codec for, given what the container [declared] (null: nothing). */
internal fun codecInputRoom(declared: Int?): Int = maxOf(declared ?: 0, SampleStage.MIN_CODEC_INPUT_BYTES)

/** Asks the codec configured from this format for input buffers that hold a long packet. */
public fun MediaFormat.askForLongPacketRoom() {
    val declared = if (containsKey(MediaFormat.KEY_MAX_INPUT_SIZE)) getInteger(MediaFormat.KEY_MAX_INPUT_SIZE) else null
    setInteger(MediaFormat.KEY_MAX_INPUT_SIZE, codecInputRoom(declared))
}
