/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart

/**
 * A verified tag-only write of a track's file. Its audio is proven unchanged, so the audio vector
 * made from [oldRevision] still describes it once the file shows up with a new revision and
 * exactly [newLength] bytes. [earlier]: the revisions before that one, of saves this one went on from;
 * the vector may still be under any of them.
 */
public data class AudioCarryOver(
    val trackId: TrackId,
    val oldRevision: String?,
    val newLength: Long,
    val earlier: List<String?> = emptyList(),
) {
    /** Every revision the vector may be under, the latest first. */
    val revisions: List<String?> get() = listOf(oldRevision) + earlier
}

/** [applied]: vectors re-keyed. [settled]: carry-overs done with, applied or found not to match. */
public data class AudioCarryOverResult(val applied: Set<TrackId>, val settled: Set<TrackId>)
