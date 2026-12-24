/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

/*
 * What it means when the iOS file player's node says a scheduled segment is finished. The node says so when the
 * segment has played out, and also when it is emptied without having played: stopped here (told apart by a token), or
 * by the system stopping the engine. And the end of a track can come while nothing can move on: paused, or with the
 * output stopped. Pure, so the host tests hold every row; the engine and the controller only gather the facts.
 */

/** A run of a file's frames, scheduled on a node in one go. */
internal data class FileSegment(val startFrame: Long, val frameCount: Long)

/**
 * What to queue on a node, in order, to play a file of [length] frames from [startFrame] to its end; empty when no
 * frame is left. The framework counts the frames of one segment in 32 bits, which ends a file played on for more than
 * about 27 hours at 44.1 kHz (24.9 at 48) before its time. Such a file goes in several: a node plays segments queued
 * behind each other sample after sample, on one clock, so only the end of the last one is the end of the file.
 *
 * Every other file is one segment. At most [MAX_SEGMENTS], more than a FLAC can state: a damaged header can name any
 * length at all.
 */
internal fun segmentsToEnd(startFrame: Long, length: Long): List<FileSegment> {
    val left = length - startFrame
    if (left <= 0L) return emptyList()
    if (left <= UInt.MAX_VALUE.toLong()) return listOf(FileSegment(startFrame, left))
    val segments = ArrayList<FileSegment>()
    var frame = startFrame
    while (frame < length && segments.size < MAX_SEGMENTS) {
        val count = minOf(length - frame, SPLIT_SEGMENT_FRAMES)
        segments += FileSegment(frame, count)
        frame += count
    }
    return segments
}

private const val SPLIT_SEGMENT_FRAMES: Long = 1L shl 31
internal const val MAX_SEGMENTS: Int = 64

/** What the node's notice says about the segment itself. */
internal enum class SegmentEnd {
    /** A segment that was replaced here (a seek, a load): nothing. */
    STALE,

    /** The segment played to its end. */
    PLAYED_OUT,

    /** The system emptied the node mid-track: nothing is scheduled any more, and the track has not ended. */
    FLUSHED,
}

/**
 * [tokenCurrent]: the notice is for the segment now cued. A running engine only reports segments it played, also for a
 * file whose audio stops short of its stated length. On a stopped engine the notice is a real end only when the last
 * frame known to have sounded ([renderedFrame]) is within [toleranceFrames] of the segment's end ([segmentEndFrame]):
 * the stop then came with the end, and at most that much of the tail is lost.
 */
internal fun segmentEnd(
    tokenCurrent: Boolean,
    engineRunning: Boolean,
    renderedFrame: Long,
    segmentEndFrame: Long,
    toleranceFrames: Long,
): SegmentEnd = when {
    !tokenCurrent -> SegmentEnd.STALE
    engineRunning -> SegmentEnd.PLAYED_OUT
    renderedFrame >= segmentEndFrame - toleranceFrames -> SegmentEnd.PLAYED_OUT
    else -> SegmentEnd.FLUSHED
}

/** What the controller does with a row that played out. */
internal enum class ItemEnd {
    /** Not the row at the playhead any more: nothing. */
    IGNORE,

    /** Move on now: the next track, a repeat, or the overlap's track taking over. */
    ADVANCE,

    /** Nothing can move on now; the row is remembered as ended, and the next Play moves on instead of replaying it. */
    REMEMBER,
}

/**
 * [playing] is what the app means; [pauseFading]: a pause is still fading out, with the graph rendering;
 * [outputRunning]: the engine renders (always true for the Music-library player); [overlapSounding]: the next track
 * is already sounding under this one's end, and takes over even inside a pause's fade. [holdAtEnd]: playback is held
 * to this track (the sleep timer's end of track): it stops at the row's end, as Android's player does, instead of
 * starting the next track for the timer to pause a moment in.
 */
internal fun itemEnd(
    currentItem: Boolean,
    playing: Boolean,
    pauseFading: Boolean,
    outputRunning: Boolean,
    overlapSounding: Boolean,
    holdAtEnd: Boolean = false,
): ItemEnd = when {
    !currentItem -> ItemEnd.IGNORE
    playing && outputRunning && holdAtEnd && !overlapSounding -> ItemEnd.REMEMBER
    playing && outputRunning -> ItemEnd.ADVANCE
    pauseFading && outputRunning && overlapSounding -> ItemEnd.ADVANCE
    else -> ItemEnd.REMEMBER
}

/**
 * Whether moving on with no row ahead stops playback. It does when the track ended; a Next pressed on the last row
 * changes nothing, as on Android, where it used to stop the song where it was.
 */
internal fun stopsWithNothingAhead(cause: StartCause): Boolean = cause != StartCause.SKIP_NEXT

/**
 * Where the row that was playing is cued again when no row after it could be opened. A track that ended goes back to
 * its start, so that Play plays it: left at its end, Play sounded its last frame, met the same unreadable rows and
 * stopped again, every time. A Next that found nothing leaves the track where it was.
 */
internal fun parkedPositionMs(cause: StartCause, positionMs: Long): Long =
    if (cause == StartCause.AUTO_ADVANCE) 0L else positionMs

/** The whole table: what a node's notice comes to. */
internal enum class CompletionMeaning { IGNORE, CUE_AGAIN, ADVANCE, REMEMBER_ENDED }

internal fun completionMeaning(
    tokenCurrent: Boolean,
    engineRunning: Boolean,
    renderedFrame: Long,
    segmentEndFrame: Long,
    toleranceFrames: Long,
    currentItem: Boolean,
    playing: Boolean,
    pauseFading: Boolean,
    overlapSounding: Boolean,
): CompletionMeaning = when (segmentEnd(tokenCurrent, engineRunning, renderedFrame, segmentEndFrame, toleranceFrames)) {
    SegmentEnd.STALE -> CompletionMeaning.IGNORE
    SegmentEnd.FLUSHED -> CompletionMeaning.CUE_AGAIN
    SegmentEnd.PLAYED_OUT -> when (itemEnd(currentItem, playing, pauseFading, engineRunning, overlapSounding)) {
        ItemEnd.IGNORE -> CompletionMeaning.IGNORE
        ItemEnd.ADVANCE -> CompletionMeaning.ADVANCE
        ItemEnd.REMEMBER -> CompletionMeaning.REMEMBER_ENDED
    }
}

/**
 * Whether a Play on a row remembered as ended ([endRemembered]) plays out its last frame, so that its end is reported
 * again and playback moves on, instead of the finished track starting over. Only when there is something to move on
 * to: at the end of the queue a Play starts the last track again, as it always did.
 */
internal fun playsOutRememberedEnd(endRemembered: Boolean, repeatOne: Boolean, smart: Boolean, rowsAhead: Int): Boolean =
    endRemembered && (repeatOne || smart || rowsAhead > 0)
