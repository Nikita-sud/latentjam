/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import android.net.Uri
import androidx.annotation.OptIn
import androidx.media3.common.C
import androidx.media3.common.DataReader
import androidx.media3.common.util.UnstableApi
import androidx.media3.exoplayer.analytics.PlayerId
import androidx.media3.exoplayer.source.BundledExtractorsAdapter
import androidx.media3.exoplayer.source.ProgressiveMediaExtractor
import androidx.media3.extractor.ExtractorOutput
import androidx.media3.extractor.PositionHolder

/**
 * Reads a file as Media3's own adapter does, with ALAC and AAC decoded as they are read
 * ([DecodedPcmExtractorsFactory]), and has the player asked whether to read on by what was decoded as well
 * as by what was read.
 *
 * Media3 asks its load control each time the position in the file has moved on by a set number of bytes,
 * and until it asks, everything read is queued. For a track decoded here the file's bytes say little of what
 * is queued: ten minutes of silence are 230 KB as ALAC and 105 MB as PCM, and were queued whole (out of
 * memory on a 48 MB heap, Android 7 emulator). The loader has one way to be told to ask, the position this
 * reports after a read, so once enough PCM has been queued that position is reported past the next mark.
 * The loader keeps it only as the mark to count on from. The position a later load resumes from is asked for
 * separately, with no read before it, and is always the true one.
 */
@OptIn(UnstableApi::class)
internal class DecodedPcmMediaExtractor(checkIntervalBytes: Int, pcmCheckBytes: Int) : ProgressiveMediaExtractor {
    private val meter = PcmMeter()
    private val inner = BundledExtractorsAdapter(DecodedPcmExtractorsFactory(meter = meter))
    private val checks = LoadCheckPositions(checkIntervalBytes, pcmCheckBytes)

    override fun init(
        dataReader: DataReader,
        uri: Uri,
        responseHeaders: Map<String, List<String>>,
        position: Long,
        length: Long,
        output: ExtractorOutput,
    ) {
        checks.opened(position)
        inner.init(dataReader, uri, responseHeaders, position, length, output)
    }

    override fun read(positionHolder: PositionHolder): Int = inner.read(positionHolder).also { checks.read() }

    override fun getCurrentInputPosition(): Long = checks.reported(inner.currentInputPosition, meter.bytes)

    override fun seek(position: Long, seekTimeUs: Long) = inner.seek(position, seekTimeUs)

    override fun disableSeekingOnMp3Streams() = inner.disableSeekingOnMp3Streams()

    override fun release() = inner.release()

    override fun getUnderlyingImplementationName(): String? = inner.underlyingImplementationName

    /** One per file the player opens. */
    class Factory(
        private val checkIntervalBytes: Int = PlaybackBuffer.CHECK_INTERVAL_BYTES,
        private val pcmCheckBytes: Int = PlaybackBuffer.PCM_CHECK_BYTES,
    ) : ProgressiveMediaExtractor.Factory {
        override fun createProgressiveMediaExtractor(playerId: PlayerId): ProgressiveMediaExtractor =
            DecodedPcmMediaExtractor(checkIntervalBytes, pcmCheckBytes)
    }
}

/**
 * The position to report to Media3's loader, which asks the load control when the position it is given after
 * a read is more than [intervalBytes] past the last one it asked at.
 *
 * [reported] gives the true position, except for the first call after a read when [pcmBytes] or more of PCM
 * have been queued since the last ask: then it gives one just past the loader's mark.
 */
internal class LoadCheckPositions(private val intervalBytes: Int, private val pcmBytes: Int) {
    /** The position the loader last asked at: it keeps the one it was given. */
    private var mark = 0L
    private var pcmAtMark = 0L
    private var afterRead = false

    /** The file was opened, or opened again, at [position]. */
    fun opened(position: Long) {
        mark = position
        afterRead = false
    }

    fun read() {
        afterRead = true
    }

    fun reported(truePosition: Long, pcmQueued: Long): Long {
        if (!afterRead) return truePosition
        afterRead = false
        if (truePosition == C.INDEX_UNSET.toLong()) return truePosition
        val due = pcmQueued - pcmAtMark >= pcmBytes
        val shown = if (due) maxOf(truePosition, mark + intervalBytes + 1) else truePosition
        if (shown > mark + intervalBytes) {
            mark = shown
            pcmAtMark = pcmQueued
        }
        return shown
    }
}
