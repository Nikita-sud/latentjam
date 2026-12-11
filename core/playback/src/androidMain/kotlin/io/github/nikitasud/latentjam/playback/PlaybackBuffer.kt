/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import androidx.media3.exoplayer.DefaultLoadControl
import androidx.media3.exoplayer.LoadControl

/**
 * How much audio the main player reads ahead, in bytes.
 *
 * Media3 reads 50 seconds ahead or 13 MB, whichever comes first, and keeps it on the Java heap.
 * For MP3 that is a megabyte or two. For tracks that reach the player already decoded (ALAC, AAC)
 * and for high-rate FLAC it is most of the 13 MB, which a phone that gives an app 48 MB cannot
 * spare (measured: out of memory with a 10,000-song library). The files are local, so a shorter
 * read-ahead costs nothing that can be heard; phones with room keep Media3's own figure.
 */
internal object PlaybackBuffer {
    /** Media3's allocation unit: the buffer grows in pieces of this size. */
    const val SEGMENT_BYTES = 64 * 1024

    /** Media3's own target for audio. */
    const val FULL_BYTES = 200 * SEGMENT_BYTES

    /** Eleven seconds of CD-rate PCM: never less than this, however small the heap. */
    const val LEAST_BYTES = 2 * 1024 * 1024

    /** The share of the heap the read-ahead may take: 3 MB of 48, 6 of 96, all 13 from 210 up. */
    const val HEAP_SHARE = 16

    fun targetBytes(maxHeapBytes: Long): Int {
        val share = (maxHeapBytes / HEAP_SHARE).coerceIn(LEAST_BYTES.toLong(), FULL_BYTES.toLong())
        return (share / SEGMENT_BYTES * SEGMENT_BYTES).toInt()
    }

    fun loadControl(maxHeapBytes: Long = Runtime.getRuntime().maxMemory()): LoadControl =
        DefaultLoadControl.Builder()
            .setTargetBufferBytes(targetBytes(maxHeapBytes))
            .setPrioritizeTimeOverSizeThresholds(false)
            .build()
}
