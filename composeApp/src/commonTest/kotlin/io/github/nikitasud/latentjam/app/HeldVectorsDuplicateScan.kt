/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.math.abs
import kotlin.math.sqrt

/**
 * The duplicate scan as it was while it held every vector of the library at once, unchanged: what [scanAudioDuplicates]
 * must answer exactly.
 */
internal fun heldVectorsScan(
    vectors: Map<TrackId, FloatArray>,
    threshold: Float = DUPLICATE_SIMILARITY,
    durationsMs: Map<TrackId, Long?> = emptyMap(),
    dismissed: DuplicateExclusions = DuplicateExclusions(emptyList()),
    evidence: Map<TrackId, DuplicateEvidence> = emptyMap(),
    maxUndecided: Int = MAX_UNDECIDED_DUPLICATE_PAIRS,
    cancellationCheck: () -> Unit = {},
    onProgress: (done: Int, total: Int) -> Unit = { _, _ -> },
): DuplicateScan {
    require(threshold.isFinite()) { "Duplicate threshold must be finite" }
    cancellationCheck()
    val ids = vectors.keys.sortedBy(TrackId::value)
    // Rows are scaled to unit length ONCE, per row rather than per pair: the pair loop below
    // runs many times per row and stays a plain float subtraction. The index deliberately
    // permits zero vectors; they have no audio direction and must never become a destructive
    // recommendation just because their Euclidean distance is also zero, so they read as null.
    val rows = ids.mapIndexed { index, id ->
        if (index and 127 == 0) cancellationCheck()
        unitRowOrNull(vectors.getValue(id))
    }
    // The loosest similarity any evidence can make acceptable bounds the distance computation;
    // the rule itself then decides with the exact similarity.
    val strictSquaredDistance = 2f * (1f - threshold.coerceIn(-1f, 1f))
    val maximumSquaredDistance =
        2f * (1f - (threshold - SAME_RECORDING_SIMILARITY_SLACK).coerceIn(-1f, 1f))
    val durations = ids.map { id -> durationsMs[id]?.takeIf { it > 0 } }
    val facts = ids.map { id -> evidence[id] }
    val undecided = ArrayList<UndecidedDuplicatePair>()

    /** The pair's squared distance when it is at most [bound], else null. */
    fun squaredDistanceOrNull(aIndex: Int, bIndex: Int, bound: Float): Float? {
        if (dismissed.excludes(ids[aIndex], ids[bIndex])) return null
        val a = rows[aIndex] ?: return null
        val b = rows[bIndex] ?: return null
        if (a.size != b.size) return null
        // For unit vectors, ||a-b||² = 2 - 2*cos(a,b). Accumulated squared distance is
        // monotonic, so most unrelated tracks can be rejected after only a few dimensions. It is
        // checked every four dimensions, which only delays a rejection: the sum is the same.
        var squaredDistance = 0f
        var dimension = 0
        val blocked = a.size - a.size % 4
        while (dimension < blocked) {
            val d0 = a[dimension] - b[dimension]
            val d1 = a[dimension + 1] - b[dimension + 1]
            val d2 = a[dimension + 2] - b[dimension + 2]
            val d3 = a[dimension + 3] - b[dimension + 3]
            squaredDistance += d0 * d0
            squaredDistance += d1 * d1
            squaredDistance += d2 * d2
            squaredDistance += d3 * d3
            if (squaredDistance > bound) return null
            dimension += 4
        }
        while (dimension < a.size) {
            val difference = a[dimension] - b[dimension]
            squaredDistance += difference * difference
            dimension++
        }
        return squaredDistance.takeIf { it <= bound }
    }

    fun areDuplicates(aIndex: Int, bIndex: Int): Boolean {
        val durationA = durations[aIndex]
        val durationB = durations[bIndex]
        // Past the id rule's length tolerance only the plain similarity can still win (with sound
        // lengths, see isDuplicatePair), so the cheaper bound suffices there.
        val bound = if (durationA != null && durationB != null &&
            abs(durationA - durationB) > SAME_RECORDING_LENGTH_TOLERANCE_MS
        ) strictSquaredDistance else maximumSquaredDistance
        val squaredDistance = squaredDistanceOrNull(aIndex, bIndex, bound) ?: return false
        val audioMatches = squaredDistance <= strictSquaredDistance
        val duplicate = isDuplicatePair(
            audioMatches = audioMatches,
            audioMatchesSameRecording = true,
            durationA = durationA,
            durationB = durationB,
            evidenceA = facts[aIndex],
            evidenceB = facts[bIndex],
        )
        if (!duplicate && undecided.size < maxUndecided) {
            undecided += UndecidedDuplicatePair(ids[bIndex], ids[aIndex], audioMatches)
        }
        return duplicate
    }

    // A connected component is unsafe here: A≈B and B≈C does not imply A≈C. Build deterministic
    // complete-link groups, but only decode vector pairs whose known durations can represent the
    // same recording. Rows sorted by duration turn a normal large library from all-pairs work into
    // local windows, found by binary search with no per-row allocation; unknown durations remain
    // conservative and compare against every earlier row.
    val window = DUPLICATE_MAX_LENGTH_GAP_MS
    val byDuration = ids.indices.filter { durations[it] != null }
        .sortedWith(compareBy<Int> { durations[it]!! }.thenBy { it })
        .toIntArray()
    val sortedDurations = LongArray(byDuration.size) { durations[byDuration[it]]!! }
    val unknownDurationIndices = IntArray(ids.size)
    var unknownCount = 0
    val completeLinkGroups = mutableListOf<MutableList<Int>>()
    val groupOf = IntArray(ids.size) { -1 }
    var pairChecks = 0
    for (candidate in ids.indices) {
        if (candidate and 127 == 0) {
            cancellationCheck()
            onProgress(candidate, ids.size)
        }
        val duration = durations[candidate]
        val duplicatePrior = HashSet<Int>()
        fun consider(prior: Int) {
            if (pairChecks++ and 1023 == 0) cancellationCheck()
            if (areDuplicates(candidate, prior)) duplicatePrior += prior
        }
        if (duration == null) {
            for (prior in 0 until candidate) consider(prior)
        } else {
            for (unknown in 0 until unknownCount) consider(unknownDurationIndices[unknown])
            var position = lowerBound(sortedDurations, duration - window)
            val last = if (duration > Long.MAX_VALUE - window) Long.MAX_VALUE else duration + window
            while (position < sortedDurations.size && sortedDurations[position] <= last) {
                val prior = byDuration[position++]
                if (prior < candidate) consider(prior)
            }
        }
        val compatibleGroupIndex = duplicatePrior.asSequence()
            .map { groupOf[it] }
            .filter { it >= 0 }
            .distinct()
            .sorted()
            .firstOrNull { groupIndex ->
                completeLinkGroups[groupIndex].all { member -> member in duplicatePrior }
            }
        val groupIndex = if (compatibleGroupIndex == null) {
            completeLinkGroups += mutableListOf(candidate)
            completeLinkGroups.lastIndex
        } else {
            completeLinkGroups[compatibleGroupIndex] += candidate
            compatibleGroupIndex
        }
        groupOf[candidate] = groupIndex
        if (duration == null) unknownDurationIndices[unknownCount++] = candidate
    }
    onProgress(ids.size, ids.size)

    val groups = completeLinkGroups
        .filter { it.size > 1 }
        .map { group -> group.map { ids[it] } }
        .sortedWith(compareByDescending<List<TrackId>> { it.size }.thenBy { it.first().value })
    return DuplicateScan(groups, undecided)
}

private fun lowerBound(values: LongArray, key: Long): Int {
    var low = 0
    var high = values.size
    while (low < high) {
        val middle = (low + high) ushr 1
        if (values[middle] < key) low = middle + 1 else high = middle
    }
    return low
}

private fun unitRowOrNull(row: FloatArray): FloatArray? {
    if (row.isEmpty()) return null
    var squaredNorm = 0.0
    for (component in row) squaredNorm += component.toDouble() * component
    if (squaredNorm <= 0.0 || !squaredNorm.isFinite()) return null
    val scale = 1.0 / sqrt(squaredNorm)
    if (abs(scale - 1.0) < UNIT_ROW_TOLERANCE) return row
    return FloatArray(row.size) { (row[it] * scale).toFloat() }
}

private const val UNIT_ROW_TOLERANCE = 1e-4
