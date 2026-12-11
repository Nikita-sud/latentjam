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

    /**
     * How much of the file is read between two questions to the load control. Media3 asks once a megabyte of
     * the file as it is stored, and a megabyte of AAC is one to two minutes of music: 12 to 23 MB once decoded,
     * all of it queued before the target above was looked at (measured: 14.7 MB of read-ahead on a 48 MB heap,
     * and out of memory when the player was opened). One segment of the file is at most a few seconds.
     */
    const val CHECK_INTERVAL_BYTES = SEGMENT_BYTES

    /** Media3's own times for local files: start after a second, read up to fifty ahead. */
    private const val MIN_MS = DefaultLoadControl.DEFAULT_MIN_BUFFER_FOR_LOCAL_PLAYBACK_MS
    private const val MAX_MS = DefaultLoadControl.DEFAULT_MAX_BUFFER_FOR_LOCAL_PLAYBACK_MS
    private const val START_MS = DefaultLoadControl.DEFAULT_BUFFER_FOR_PLAYBACK_FOR_LOCAL_PLAYBACK_MS
    private const val RESTART_MS = DefaultLoadControl.DEFAULT_BUFFER_FOR_PLAYBACK_AFTER_REBUFFER_FOR_LOCAL_PLAYBACK_MS

    /**
     * Media3's load control for local files with a smaller byte target and nothing else changed. Under a second
     * of audio it reads on whatever the bytes say, as Media3 does: with the bytes put first, a file whose
     * other track (a cover video, chapter pictures) filled the target left the audio with nothing and no way to
     * read more. The times are given both ways because one general setter makes the builder copy every general
     * default over the local ones, and the general minimum is fifty seconds.
     */
    fun loadControl(maxHeapBytes: Long = Runtime.getRuntime().maxMemory()): LoadControl =
        DefaultLoadControl.Builder()
            .setBufferDurationsMs(MIN_MS, MAX_MS, START_MS, RESTART_MS)
            .setBufferDurationsMsForLocalPlayback(MIN_MS, MAX_MS, START_MS, RESTART_MS)
            .setPrioritizeTimeOverSizeThresholds(true)
            .setPrioritizeTimeOverSizeThresholdsForLocalPlayback(true)
            .setTargetBufferBytes(targetBytes(maxHeapBytes))
            .build()
}
