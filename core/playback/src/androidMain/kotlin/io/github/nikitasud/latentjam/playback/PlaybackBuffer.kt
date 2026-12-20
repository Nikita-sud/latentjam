/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import androidx.media3.exoplayer.DefaultLoadControl
import androidx.media3.common.Timeline
import androidx.media3.exoplayer.LoadControl
import androidx.media3.exoplayer.analytics.PlayerId
import androidx.media3.exoplayer.source.MediaSource
import androidx.media3.exoplayer.source.TrackGroupArray
import androidx.media3.exoplayer.trackselection.ExoTrackSelection
import androidx.media3.exoplayer.upstream.Allocator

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
     * the file as it is stored, and a megabyte of AAC is one to two minutes of music or more: 12 to 23 MB once decoded,
     * all of it queued before the target above was looked at (measured: 14.7 MB of read-ahead on a 48 MB heap,
     * and out of memory when the player was opened). One segment of the file is at most a few seconds.
     */
    const val CHECK_INTERVAL_BYTES = SEGMENT_BYTES

    /**
     * How much decoded audio is queued between two such questions, for the tracks decoded as they are read:
     * a second and a half of CD sound. The file's bytes do not bound it (see [DecodedPcmMediaExtractor]).
     */
    const val PCM_CHECK_BYTES = 4 * SEGMENT_BYTES

    /** With less than this queued, reading goes on whatever the bytes say. */
    const val STARVED_US = 1_000_000L

    /**
     * Reads ahead steadily up to the byte target (or Media3's fifty seconds), and under a second of audio
     * reads on whatever the bytes say.
     *
     * Media3's two own rules each fail here. Bytes first: a file whose other track (a cover video, chapter
     * pictures) filled the target left the audio with nothing and no way to read more. Time first, as it ships
     * for local files: nothing is read until under a second is left, and a track decoded as it is read then has
     * that one second to refill in, on a thread of ordinary priority. The next track is not opened before then
     * either, which leaves a crossfade nothing to join.
     */
    fun loadControl(maxHeapBytes: Long = Runtime.getRuntime().maxMemory()): LoadControl =
        SteadyLoadControl(
            DefaultLoadControl.Builder()
                .setTargetBufferBytes(targetBytes(maxHeapBytes))
                .setPrioritizeTimeOverSizeThresholds(false)
                .build(),
        )

    /** Whether to read on: the byte-first control says so, or the audio is about to run out. */
    fun readsOn(withinTarget: Boolean, bufferedUs: Long, speed: Float): Boolean =
        withinTarget || bufferedUs < (STARVED_US * speed.coerceAtLeast(1f)).toLong()
}

/** [inner] with one more reason to read on; every call the player makes goes to it. */
private class SteadyLoadControl(private val inner: LoadControl) : LoadControl {
    override fun onPrepared(playerId: PlayerId) = inner.onPrepared(playerId)

    override fun onTracksSelected(
        parameters: LoadControl.Parameters,
        trackGroups: TrackGroupArray,
        trackSelections: Array<out ExoTrackSelection?>,
    ) = inner.onTracksSelected(parameters, trackGroups, trackSelections)

    override fun onStopped(playerId: PlayerId) = inner.onStopped(playerId)

    override fun onReleased(playerId: PlayerId) = inner.onReleased(playerId)

    override fun getAllocator(playerId: PlayerId): Allocator = inner.getAllocator(playerId)

    override fun getBackBufferDurationUs(playerId: PlayerId): Long = inner.getBackBufferDurationUs(playerId)

    override fun retainBackBufferFromKeyframe(playerId: PlayerId): Boolean = inner.retainBackBufferFromKeyframe(playerId)

    // The inner control is always asked: it keeps its own state from call to call.
    override fun shouldContinueLoading(parameters: LoadControl.Parameters): Boolean =
        PlaybackBuffer.readsOn(inner.shouldContinueLoading(parameters), parameters.bufferedDurationUs, parameters.playbackSpeed)

    override fun shouldContinuePreloading(
        playerId: PlayerId,
        timeline: Timeline,
        mediaPeriodId: MediaSource.MediaPeriodId,
        bufferedDurationUs: Long,
    ): Boolean = inner.shouldContinuePreloading(playerId, timeline, mediaPeriodId, bufferedDurationUs)

    override fun shouldStartPlayback(parameters: LoadControl.Parameters): Boolean = inner.shouldStartPlayback(parameters)
}
