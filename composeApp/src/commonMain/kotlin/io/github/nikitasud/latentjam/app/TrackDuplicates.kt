/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.compose.ui.text.intl.Locale
import io.github.nikitasud.latentjam.history.Favorites
import io.github.nikitasud.latentjam.history.ListeningHistory
import io.github.nikitasud.latentjam.history.moveListens
import io.github.nikitasud.latentjam.history.TrackStats
import io.github.nikitasud.latentjam.library.Playlists
import io.github.nikitasud.latentjam.library.tags.TrackRecordingIds
import io.github.nikitasud.latentjam.smart.ArrayVectorRow
import io.github.nikitasud.latentjam.smart.StoredVectorRow
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import io.github.nikitasud.latentjam.playback.SoundSpan
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.isActive
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.withTimeoutOrNull
import kotlin.time.TimeSource
import kotlinx.coroutines.sync.withLock
import kotlin.math.abs
import kotlin.math.roundToInt
import kotlin.math.sqrt

/**
 * Two files closer than this in audio space sound like the same recording. The audio
 * embeddings are L2-normalized, so different encodes of one recording land at ~0.995+, while
 * covers, remixes and live versions stay clearly below. Not only encodes reach it: so do different
 * texts read by one voice, the parts of an audiobook. [ReleaseParts] tells those apart.
 */
internal const val DUPLICATE_SIMILARITY = 0.99f

/**
 * How much lower the similarity of two files may be when they carry an equal MusicBrainz recording
 * id: a low-bitrate copy of a FLAC can fall just under
 * [DUPLICATE_SIMILARITY]. The audio still has to agree — tags can be wrong.
 */
internal const val SAME_RECORDING_SIMILARITY_SLACK = 0.01f

/** Two copies of one recording differ in length by at most this much. */
internal const val DUPLICATE_LENGTH_TOLERANCE_MS = 2_000L

/**
 * The length gap tags naming one recording can explain: one master fades out a few seconds later,
 * a digital release adds a pause. MusicBrainz gives a different edit its own recording.
 */
internal const val SAME_RECORDING_LENGTH_TOLERANCE_MS = 10_000L

/**
 * The widest gap between two files' declared lengths the finder ever looks across. Past it no
 * silence at the edges or shared tag makes two files one copy: the scan's duration windows stay
 * this narrow, so a large library is never compared all against all.
 */
internal const val DUPLICATE_MAX_LENGTH_GAP_MS = 15_000L

/**
 * What the finder knows of one file beyond its audio vector. Every field is optional: unknown
 * evidence never makes a pair a duplicate, and never stops one the audio and lengths alone accept.
 */
internal data class DuplicateEvidence(
    /** Length from the first to the last sound, without the silence at either edge; null when unmeasured. */
    val soundMs: Long? = null,
    /** Tag identity; null when not read (or unreadable). */
    val ids: TrackRecordingIds? = null,
)

/**
 * Whether two files' tags name one recording. An equal MusicBrainz recording id says so. A shared
 * ISRC says so too, unless the two recording ids are both present and differ: a compilation can
 * reuse an ISRC, while MusicBrainz recording ids are curated. Different recording ids do not veto
 * the audio itself — MusicBrainz still holds unmerged duplicate recordings, and labels reissue the
 * same audio under new ISRCs — they only withhold this extra trust.
 */
internal fun namesSameRecording(a: TrackRecordingIds?, b: TrackRecordingIds?): Boolean {
    if (a == null || b == null) return false
    val left = a.recording
    val right = b.recording
    if (left != null && right != null) return left == right
    return a.isrcs.any { it in b.isrcs }
}

/**
 * The finder's rule for one pair of files, given their audio [similarity] (cosine), declared
 * durations and [DuplicateEvidence]:
 * - [threshold] similarity and declared lengths within [DUPLICATE_LENGTH_TOLERANCE_MS] (or a
 *   length unknown): the rule as it always was;
 * - [threshold] similarity and sound lengths within the same tolerance: copies that differ only in
 *   the silence before the first sound or after the last one, such as a digital release with two
 *   more seconds of silence at its end;
 * - tags naming one recording ([namesSameRecording]): declared lengths, both known, within
 *   [SAME_RECORDING_LENGTH_TOLERANCE_MS]; an equal recording id ([sameRecordingId]) also lowers the similarity to
 *   [threshold] minus [SAME_RECORDING_SIMILARITY_SLACK], a shared ISRC alone does not. Sound lengths do not
 *   widen this: a gap the shared tag cannot explain needs the plain similarity.
 *
 * Declared lengths further apart than [DUPLICATE_MAX_LENGTH_GAP_MS] are never one copy, and neither are
 * [separateParts], two files whose tags or names say they are different parts of one work
 * ([ReleaseParts.areDifferent]), unless both carry the same recording id.
 */
internal fun isDuplicatePair(
    similarity: Float,
    threshold: Float,
    durationA: Long?,
    durationB: Long?,
    evidenceA: DuplicateEvidence?,
    evidenceB: DuplicateEvidence?,
    separateParts: Boolean = false,
): Boolean = similarity.isFinite() && isDuplicatePair(
    audioMatches = similarity >= threshold,
    audioMatchesSameRecording = similarity >= threshold - SAME_RECORDING_SIMILARITY_SLACK,
    durationA = durationA,
    durationB = durationB,
    evidenceA = evidenceA,
    evidenceB = evidenceB,
    separateParts = separateParts,
)

/**
 * [isDuplicatePair] with the similarity already compared: [audioMatches] against the threshold,
 * [audioMatchesSameRecording] against the threshold less [SAME_RECORDING_SIMILARITY_SLACK]. The
 * scan compares squared distances, exactly as it always did, and hands over only the verdicts.
 */
internal fun isDuplicatePair(
    audioMatches: Boolean,
    audioMatchesSameRecording: Boolean,
    durationA: Long?,
    durationB: Long?,
    evidenceA: DuplicateEvidence?,
    evidenceB: DuplicateEvidence?,
    separateParts: Boolean = false,
): Boolean {
    if (!audioMatchesSameRecording) return false
    if (separateParts && !sameRecordingId(evidenceA?.ids, evidenceB?.ids)) return false
    val declaredGap = if (durationA != null && durationB != null) abs(durationA - durationB) else null
    if (declaredGap != null && declaredGap > DUPLICATE_MAX_LENGTH_GAP_MS) return false
    val soundA = evidenceA?.soundMs
    val soundB = evidenceB?.soundMs
    val soundGap = if (soundA != null && soundB != null) abs(soundA - soundB) else null
    fun lengthsWithin(tolerance: Long): Boolean =
        declaredGap == null || declaredGap <= tolerance || (soundGap != null && soundGap <= tolerance)
    if (audioMatches && lengthsWithin(DUPLICATE_LENGTH_TOLERANCE_MS)) return true
    // The tags' wider length gap needs both lengths: an unknown one would leave no length check at all.
    if (declaredGap == null || declaredGap > SAME_RECORDING_LENGTH_TOLERANCE_MS) return false
    if (!namesSameRecording(evidenceA?.ids, evidenceB?.ids)) return false
    // Only an equal recording id lowers the similarity: one ISRC is often copied onto every track of a badly tagged
    // album, so a shared ISRC alone widens the length gap but keeps the plain similarity.
    return audioMatches || sameRecordingId(evidenceA?.ids, evidenceB?.ids)
}

/** Whether both files carry the same MusicBrainz recording id. */
internal fun sameRecordingId(a: TrackRecordingIds?, b: TrackRecordingIds?): Boolean =
    a?.recording != null && a.recording == b?.recording

/**
 * Two files the audio nearly matches but that the rule could not accept with what it knew.
 * [audioMatches]: the similarity meets the plain threshold, as the scan compared it.
 * [separateParts]: as [isDuplicatePair] takes it.
 */
internal data class UndecidedDuplicatePair(
    val a: TrackId,
    val b: TrackId,
    val audioMatches: Boolean,
    val separateParts: Boolean = false,
)

/**
 * A scan's complete-link groups, and the pairs more evidence might still turn into duplicates. [separateParts] are
 * the pairs kept apart as parts of one work, which only an equal recording id can join: in a list of their own, as
 * one audiobook has enough of them to leave no room for any other pair.
 */
internal class DuplicateScan(
    val groups: List<List<TrackId>>,
    val undecided: List<UndecidedDuplicatePair>,
    val separateParts: List<UndecidedDuplicatePair> = emptyList(),
)

/**
 * Groups tracks whose stored audio embeddings are near-identical — the duplicate finder, which asks
 * the tags only to keep [parts] of one work apart; [isDuplicatePair] is the rule, with [threshold]
 * its similarity. Every pair in a group meets the rule, so whichever row the listener keeps is a near-duplicate of every row that will
 * be hidden. Biggest group first; singletons are dropped.
 *
 * Pair checks short-circuit as soon as their squared distance exceeds the normalized-vector
 * threshold. This preserves exact cosine semantics while avoiding a full high-dimensional dot
 * product for the overwhelmingly common non-duplicate pair.
 *
 * [dismissed] pairs are never duplicates, whatever the vectors say: a group that would have
 * contained both splits so that neither side can hide the other. [onProgress] reports rows
 * processed against the total, from whichever thread the scan runs on.
 */
internal fun audioDuplicateGroups(
    vectors: Map<TrackId, FloatArray>,
    threshold: Float = DUPLICATE_SIMILARITY,
    durationsMs: Map<TrackId, Long?> = emptyMap(),
    dismissed: DuplicateExclusions = DuplicateExclusions(emptyList()),
    evidence: Map<TrackId, DuplicateEvidence> = emptyMap(),
    parts: ReleaseParts? = null,
    cancellationCheck: () -> Unit = {},
    onProgress: (done: Int, total: Int) -> Unit = { _, _ -> },
): List<List<TrackId>> = scanAudioDuplicates(
    vectors = vectors.mapValues { ArrayVectorRow(it.value) },
    threshold = threshold,
    durationsMs = durationsMs,
    dismissed = dismissed,
    evidence = evidence,
    parts = parts,
    cancellationCheck = cancellationCheck,
    onProgress = onProgress,
).groups

/** The most undecided pairs one scan keeps; past it the rest stay as the plain rule left them. */
internal const val MAX_UNDECIDED_DUPLICATE_PAIRS = 2_000

/**
 * [audioDuplicateGroups], also returning the undecided pairs (at most [maxUndecided] of either kind). The vectors
 * are read where the index keeps them, [DUPLICATE_BLOCK_ROWS] and one at a time: a large library's do not fit on a phone's heap.
 */
internal fun scanAudioDuplicates(
    vectors: Map<TrackId, StoredVectorRow>,
    threshold: Float = DUPLICATE_SIMILARITY,
    durationsMs: Map<TrackId, Long?> = emptyMap(),
    dismissed: DuplicateExclusions = DuplicateExclusions(emptyList()),
    evidence: Map<TrackId, DuplicateEvidence> = emptyMap(),
    parts: ReleaseParts? = null,
    maxUndecided: Int = MAX_UNDECIDED_DUPLICATE_PAIRS,
    cancellationCheck: () -> Unit = {},
    onProgress: (done: Int, total: Int) -> Unit = { _, _ -> },
): DuplicateScan {
    require(threshold.isFinite()) { "Duplicate threshold must be finite" }
    cancellationCheck()
    val ids = vectors.keys.sortedBy(TrackId::value)
    // The loosest similarity any evidence can make acceptable bounds the distance computation;
    // the rule itself then decides with the exact similarity.
    val strictSquaredDistance = 2f * (1f - threshold.coerceIn(-1f, 1f))
    val maximumSquaredDistance =
        2f * (1f - (threshold - SAME_RECORDING_SIMILARITY_SLACK).coerceIn(-1f, 1f))
    val durations = ids.map { id -> durationsMs[id]?.takeIf { it > 0 } }
    // Rows sorted by duration turn a normal large library from all-pairs work into local windows.
    val byDuration = ids.indices.filter { durations[it] != null }
        .sortedWith(compareBy<Int> { durations[it]!! }.thenBy { it })
        .toIntArray()
    val near = NearRows(
        rows = ids.map(vectors::getValue),
        durations = LongArray(ids.size) { durations[it] ?: UNKNOWN_DURATION },
        byDuration = byDuration,
        strictSquaredDistance = strictSquaredDistance,
        maximumSquaredDistance = maximumSquaredDistance,
        cancellationCheck = cancellationCheck,
    )
    val facts = ids.map { id -> evidence[id] }
    val undecided = ArrayList<UndecidedDuplicatePair>()
    val partPairs = ArrayList<UndecidedDuplicatePair>()

    fun areDuplicates(aIndex: Int, bIndex: Int): Boolean {
        if (!near.isNear(aIndex, bIndex) || dismissed.excludes(ids[aIndex], ids[bIndex])) return false
        val audioMatches = near.isStrictlyNear(aIndex, bIndex)
        val separateParts = parts != null && parts.areDifferent(ids[aIndex], ids[bIndex])
        val duplicate = isDuplicatePair(
            audioMatches = audioMatches,
            audioMatchesSameRecording = true,
            durationA = durations[aIndex],
            durationB = durations[bIndex],
            evidenceA = facts[aIndex],
            evidenceB = facts[bIndex],
            separateParts = separateParts,
        )
        val open = if (separateParts) partPairs else undecided
        if (!duplicate && open.size < maxUndecided) {
            open += UndecidedDuplicatePair(ids[bIndex], ids[aIndex], audioMatches, separateParts)
        }
        return duplicate
    }

    // A connected component is unsafe here: A≈B and B≈C does not imply A≈C. Build deterministic
    // complete-link groups, but only decode vector pairs whose known durations can represent the
    // same recording: a window of the rows by duration, found by binary search with no per-row
    // allocation; unknown durations remain conservative and compare against every earlier row.
    val window = DUPLICATE_MAX_LENGTH_GAP_MS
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
        near.readFor(candidate)
        val duration = durations[candidate]
        val duplicatePrior = HashSet<Int>()
        fun consider(prior: Int) {
            if (pairChecks++ and 1023 == 0) cancellationCheck()
            if (areDuplicates(candidate, prior)) duplicatePrior += prior
        }
        if (!near.hasNear(candidate)) {
            // Nothing to consider: a group of its own.
        } else if (duration == null) {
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
    return DuplicateScan(groups, undecided, partPairs)
}

/** How many rows [NearRows] holds at once (2 MB of 960 floats); each block of them reads the rows before it once. */
internal const val DUPLICATE_BLOCK_ROWS = 512

/** A row whose length is not known, among [NearRows]' durations. */
private const val UNKNOWN_DURATION = 0L

/**
 * Which of [rows] are near which earlier ones, found a block of rows at a time: [readFor] holds one block, reads every
 * earlier row its lengths can match once, into one buffer, and keeps a bit per near pair until the next block.
 *
 * Rows are compared at unit length. The index deliberately permits zero vectors; they have no audio direction and must
 * never become a destructive recommendation just because their Euclidean distance is also zero, so they are near nothing.
 */
private class NearRows(
    private val rows: List<StoredVectorRow>,
    /** The rows' lengths, [UNKNOWN_DURATION] where there is none. */
    private val durations: LongArray,
    /** The rows of known length, shortest first. */
    private val byDuration: IntArray,
    private val strictSquaredDistance: Float,
    private val maximumSquaredDistance: Float,
    private val cancellationCheck: () -> Unit,
) {
    private var start = 0
    private var end = 0
    private val block = arrayOfNulls<FloatArray>(minOf(DUPLICATE_BLOCK_ROWS, rows.size))
    private var spare: FloatArray? = null
    private val near = arrayOfNulls<LongArray>(block.size)
    private val strictlyNear = arrayOfNulls<LongArray>(block.size)

    /** What brings each row to unit length: 1 for one the index already stores so, 0 for one that has no direction. */
    private val scales = DoubleArray(rows.size).also { scales ->
        for (index in rows.indices) {
            if (index and 127 == 0) cancellationCheck()
            scales[index] = unitScale(copied(index, spare).also { spare = it })
        }
    }

    /** Whether [row], of the block last read, is near an earlier row at all. */
    fun hasNear(row: Int): Boolean = near[row - start] != null

    /** Whether [row], of the block last read, is within the loosest distance that can matter of the earlier [prior]. */
    fun isNear(row: Int, prior: Int): Boolean = near[row - start].has(prior)

    /** Whether they are within the plain threshold's distance too. */
    fun isStrictlyNear(row: Int, prior: Int): Boolean = strictlyNear[row - start].has(prior)

    private fun LongArray?.has(prior: Int): Boolean = this != null && this[prior shr 6] ushr (prior and 63) and 1L != 0L

    /** Reads the block that starts at [row], unless [row] is in the one last read. */
    fun readFor(row: Int) {
        if (row < end) return
        start = row
        end = minOf(row + block.size, rows.size)
        near.fill(null)
        strictlyNear.fill(null)
        for (index in start until end) block[index - start] = unit(index, block[index - start])
        val unknown = (start until end).filter { durations[it] == UNKNOWN_DURATION }.toIntArray()
        val known = (start until end).filter { durations[it] != UNKNOWN_DURATION }.sortedBy { durations[it] }.toIntArray()
        var read = 0
        var low = 0
        for (prior in byDuration) {
            if (prior >= end) continue
            if (read++ and 31 == 0) cancellationCheck()
            // Those of the block at most the window shorter or longer; the block's rows go by length as the priors do.
            val duration = durations[prior]
            while (low < known.size && duration - durations[known[low]] > DUPLICATE_MAX_LENGTH_GAP_MS) low++
            var high = low
            while (high < known.size && durations[known[high]] - duration <= DUPLICATE_MAX_LENGTH_GAP_MS) high++
            compare(prior, known, low, high, unknown)
        }
        for (prior in 0 until end) {
            if (durations[prior] != UNKNOWN_DURATION) continue
            if (read++ and 31 == 0) cancellationCheck()
            compare(prior, known, 0, known.size, unknown)
        }
    }

    /** [prior] against the later rows among [known] from [low] to [high], and among [unknown]. */
    private fun compare(prior: Int, known: IntArray, low: Int, high: Int, unknown: IntArray) {
        if (scales[prior] == 0.0 || (low == high && unknown.isEmpty())) return
        val values = if (prior >= start) block[prior - start]!! else unit(prior, spare).also { spare = it }
        for (at in low until high) if (known[at] > prior) compare(known[at], prior, values)
        for (row in unknown) if (row > prior) compare(row, prior, values)
    }

    private fun compare(row: Int, prior: Int, priorValues: FloatArray) {
        if (scales[row] == 0.0) return
        val values = block[row - start]!!
        if (values.size != priorValues.size) return
        // Past the id rule's length tolerance only the plain similarity can still win (with sound
        // lengths, see isDuplicatePair), so the cheaper bound suffices there.
        val lengthsKnown = durations[row] != UNKNOWN_DURATION && durations[prior] != UNKNOWN_DURATION
        val bound = if (lengthsKnown && abs(durations[row] - durations[prior]) > SAME_RECORDING_LENGTH_TOLERANCE_MS) {
            strictSquaredDistance
        } else {
            maximumSquaredDistance
        }
        val squaredDistance = squaredDistanceWithin(values, priorValues, bound)
        if (squaredDistance.isNaN()) return
        mark(near, row, prior)
        if (squaredDistance <= strictSquaredDistance) mark(strictlyNear, row, prior)
    }

    private fun mark(bits: Array<LongArray?>, row: Int, prior: Int) {
        val ofRow = bits[row - start] ?: LongArray((rows.size + 63) / 64).also { bits[row - start] = it }
        ofRow[prior shr 6] = ofRow[prior shr 6] or (1L shl (prior and 63))
    }

    /** Row [index] as it is stored, in [into] where that has its size. */
    private fun copied(index: Int, into: FloatArray?): FloatArray {
        val row = rows[index]
        val values = into?.takeIf { it.size == row.size } ?: FloatArray(row.size)
        row.copyInto(values)
        return values
    }

    /** Row [index] at unit length, in [into] where that has its size. */
    private fun unit(index: Int, into: FloatArray?): FloatArray {
        val values = copied(index, into)
        val scale = scales[index]
        if (scale != 1.0) for (d in values.indices) values[d] = (values[d] * scale).toFloat()
        return values
    }
}

/** The squared distance of two rows of one size when it is at most [bound], else NaN. */
private fun squaredDistanceWithin(a: FloatArray, b: FloatArray, bound: Float): Float {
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
        if (squaredDistance > bound) return Float.NaN
        dimension += 4
    }
    while (dimension < a.size) {
        val difference = a[dimension] - b[dimension]
        squaredDistance += difference * difference
        dimension++
    }
    return if (squaredDistance <= bound) squaredDistance else Float.NaN
}

/** The first position in ascending [values] holding at least [key]. */
private fun lowerBound(values: LongArray, key: Long): Int {
    var low = 0
    var high = values.size
    while (low < high) {
        val middle = (low + high) ushr 1
        if (values[middle] < key) low = middle + 1 else high = middle
    }
    return low
}

/** Per-scan bounds on the evidence the finder gathers for undecided pairs. */
internal object DuplicateEvidenceLimits {
    /** Files whose tags are read (each read is bounded to the metadata, at most 8 MiB). */
    const val MAX_TAG_READS = 256

    /** Those of them spent on parts of one work, after all other pairs: few carry the one id that could join them. */
    const val MAX_PART_TAG_READS = 64

    /** One file's tag read; a slower one (a provider that fetches the file) stays unknown. */
    const val TAG_READ_TIMEOUT_MS = 5_000L

    /** All tag reads of one scan together. */
    const val TAG_READ_BUDGET_MS = 20_000L

    /** Files decoded to find where their sound begins and ends. */
    const val MAX_SOUND_MEASUREMENTS = 24

    /** One file's decode; a slower one stays unmeasured. */
    const val SOUND_MEASUREMENT_TIMEOUT_MS = 30_000L

    /** All decodes of one scan together. */
    const val SOUND_BUDGET_MS = 90_000L
}

/** A measured end may run this far past the file's declared duration (container rounding). */
private const val SOUND_SPAN_SLACK_MS = 2_000L

/**
 * The length of [span]'s sound — from its first sound to its last, the silence at both edges left
 * out — or null when there is no span or it does not fit a file of [durationMs].
 */
internal fun soundLengthMs(span: SoundSpan?, durationMs: Long?): Long? {
    if (span == null || !span.isValid()) return null
    if (durationMs != null && durationMs > 0 && span.endMs > durationMs + SOUND_SPAN_SLACK_MS) return null
    return span.endMs - span.startMs
}

/**
 * The duplicate finder's whole scan: [scanAudioDuplicates] on the audio and declared lengths, then,
 * only for the pairs the audio nearly matches but that rule could not accept, evidence gathered on
 * demand — the files' recording ids and ISRCs ([readIds]), then, where the declared lengths still
 * disagree, the length of their sound without edge silence ([knownSoundMs] first, which costs
 * nothing, else [measureSoundMs], a decode) — and one more scan with it.
 *
 * Gathering is bounded by [DuplicateEvidenceLimits] and cancellable; a read or decode that fails,
 * times out or is over budget leaves its file unknown, which only means the plain rule decides.
 * [parts] keeps the different parts of one work apart in both scans; their tags are read for an equal
 * recording id, and no sound is measured for them.
 * [onProgress] runs from 0 to 1 over the whole scan.
 */
internal suspend fun findAudioDuplicates(
    vectors: Map<TrackId, StoredVectorRow>,
    durationsMs: Map<TrackId, Long?>,
    dismissed: DuplicateExclusions,
    readIds: suspend (TrackId) -> TrackRecordingIds?,
    measureSoundMs: suspend (TrackId) -> Long?,
    knownSoundMs: (TrackId) -> Long? = { null },
    parts: ReleaseParts? = null,
    threshold: Float = DUPLICATE_SIMILARITY,
    timeSource: TimeSource = TimeSource.Monotonic,
    onProgress: (Float) -> Unit = {},
): List<List<TrackId>> {
    val context = currentCoroutineContext()
    val cancellationCheck = { context.ensureActive() }
    val first = scanAudioDuplicates(
        vectors = vectors,
        threshold = threshold,
        durationsMs = durationsMs,
        dismissed = dismissed,
        parts = parts,
        cancellationCheck = cancellationCheck,
        onProgress = { done, total -> if (total > 0) onProgress(FIRST_SCAN_SHARE * done / total) },
    )
    if (first.undecided.isEmpty() && first.separateParts.isEmpty()) {
        onProgress(1f)
        return first.groups
    }

    val ids = HashMap<TrackId, TrackRecordingIds>()
    fun filesOf(pairs: List<UndecidedDuplicatePair>, most: Int): List<TrackId> =
        pairs.asSequence().flatMap { sequenceOf(it.a, it.b) }.distinct().take(most).toList()
    val toRead = (
        filesOf(first.undecided, DuplicateEvidenceLimits.MAX_TAG_READS) +
            filesOf(first.separateParts, DuplicateEvidenceLimits.MAX_PART_TAG_READS)
        ).distinct().take(DuplicateEvidenceLimits.MAX_TAG_READS)
    val readsStarted = timeSource.markNow()
    for ((index, id) in toRead.withIndex()) {
        context.ensureActive()
        val left = DuplicateEvidenceLimits.TAG_READ_BUDGET_MS - readsStarted.elapsedNow().inWholeMilliseconds
        if (left <= 0L) break
        withTimeoutOrNull(minOf(left, DuplicateEvidenceLimits.TAG_READ_TIMEOUT_MS)) { gathered { readIds(id) } }
            ?.takeUnless { it.isEmpty() }
            ?.let { ids[id] = it }
        onProgress(FIRST_SCAN_SHARE + TAG_SHARE * (index + 1) / toRead.size)
    }

    fun duration(id: TrackId): Long? = durationsMs[id]?.takeIf { it > 0 }
    fun evidenceOf(id: TrackId, sound: Map<TrackId, Long>) = DuplicateEvidence(soundMs = sound[id], ids = ids[id])
    fun decides(pair: UndecidedDuplicatePair, sound: Map<TrackId, Long>): Boolean = isDuplicatePair(
        audioMatches = pair.audioMatches,
        audioMatchesSameRecording = true,
        durationA = duration(pair.a),
        durationB = duration(pair.b),
        evidenceA = evidenceOf(pair.a, sound),
        evidenceB = evidenceOf(pair.b, sound),
        separateParts = pair.separateParts,
    )
    // Sound lengths can only win a pair whose audio meets the plain threshold and whose declared
    // lengths are both known (and, being undecided, more than the tolerance apart).
    val wantsSound = first.undecided.filter { pair ->
        pair.audioMatches && duration(pair.a) != null && duration(pair.b) != null && !decides(pair, emptyMap())
    }
    val sound = HashMap<TrackId, Long>()
    val unmeasurable = HashSet<TrackId>()
    val soundStarted = timeSource.markNow()
    var measured = 0
    suspend fun soundOf(id: TrackId): Long? {
        sound[id]?.let { return it }
        if (id in unmeasurable) return null
        gathered { knownSoundMs(id) }?.takeIf { it > 0 }?.let { sound[id] = it; return it }
        // Decodes are reserved a pair at a time below; this one is within the cap.
        val left = DuplicateEvidenceLimits.SOUND_BUDGET_MS - soundStarted.elapsedNow().inWholeMilliseconds
        if (left <= 0L) {
            unmeasurable += id
            return null
        }
        measured++
        val length = withTimeoutOrNull(minOf(left, DuplicateEvidenceLimits.SOUND_MEASUREMENT_TIMEOUT_MS)) {
            gathered { measureSoundMs(id) }
        }?.takeIf { it > 0 }
        if (length == null) unmeasurable += id else sound[id] = length
        return length
    }
    for ((index, pair) in wantsSound.withIndex()) {
        context.ensureActive()
        // A decode is spent only when the pair's other side can be had too: half a pair decides nothing.
        val cached = listOf(pair.a, pair.b).count { it in sound || gathered { knownSoundMs(it) }?.takeIf { l -> l > 0 } != null }
        if (measured + (2 - cached) > DuplicateEvidenceLimits.MAX_SOUND_MEASUREMENTS) continue
        if (soundOf(pair.a) != null) soundOf(pair.b)
        onProgress(FIRST_SCAN_SHARE + TAG_SHARE + SOUND_SHARE * (index + 1) / wantsSound.size)
    }

    // A second full scan only when the evidence turns at least one undecided pair into a duplicate.
    if (first.undecided.none { decides(it, sound) } && first.separateParts.none { decides(it, sound) }) {
        onProgress(1f)
        return first.groups
    }
    val evidence = HashMap<TrackId, DuplicateEvidence>()
    (ids.keys + sound.keys).forEach { id -> evidence[id] = evidenceOf(id, sound) }
    val secondStart = FIRST_SCAN_SHARE + TAG_SHARE + SOUND_SHARE
    return scanAudioDuplicates(
        vectors = vectors,
        threshold = threshold,
        durationsMs = durationsMs,
        dismissed = dismissed,
        evidence = evidence,
        parts = parts,
        maxUndecided = 0,
        cancellationCheck = cancellationCheck,
        onProgress = { done, total ->
            if (total > 0) onProgress(secondStart + (1f - secondStart) * done / total)
        },
    ).groups
}

private const val FIRST_SCAN_SHARE = 0.75f
private const val TAG_SHARE = 0.05f
private const val SOUND_SHARE = 0.1f

/**
 * [block]'s result, or null where it failed: evidence that cannot be gathered is unknown. A
 * cancellation from inside [block] (a reader's own timeout) is a failure too while the scan itself
 * is still active; the scan's own cancellation always propagates.
 */
private suspend fun <T> gathered(block: suspend () -> T?): T? = try {
    block()
} catch (cancelled: CancellationException) {
    if (currentCoroutineContext().isActive) null else throw cancelled
} catch (_: Throwable) {
    null
}

/**
 * What brings [row] to unit length: 1 where the index already stores it so, which is then compared as it is, and 0 for
 * an empty, zero or non-finite row.
 */
private fun unitScale(row: FloatArray): Double {
    var squaredNorm = 0.0
    for (component in row) squaredNorm += component.toDouble() * component
    if (squaredNorm <= 0.0 || !squaredNorm.isFinite()) return 0.0
    val scale = 1.0 / sqrt(squaredNorm)
    return if (abs(scale - 1.0) < UNIT_ROW_TOLERANCE) 1.0 else scale
}

private const val UNIT_ROW_TOLERANCE = 1e-4

/** One copy of a recording, with the facts that decide which copy deserves to stay. */
internal data class DuplicateCopy(
    val track: TrackDescriptor,
    /** Upper-case container/codec label from the file name ("FLAC", "MP3"); null when unknown. */
    val format: String?,
    val lossless: Boolean,
    /** Whole-file bitrate estimated from size and duration; the honest quality signal for lossy files. */
    val bitrateKbps: Int?,
    /**
     * The play count the listener sees everywhere else ([TrackStats.listens]): starts that were not skipped. Counting
     * every start put a number beside each copy that its own page contradicts (issue #40).
     */
    val plays: Int,
    val favorite: Boolean,
    val playlists: Int,
)

/** A duplicate group with the copy the finder would keep, and what keeping it frees. */
internal data class DuplicateGroup(
    val copies: List<DuplicateCopy>,
    val recommended: DuplicateCopy,
) {
    // Length-prefix opaque ids: imported file names may themselves contain newlines.
    val key: String = copies.map { it.track.id.value }.sorted().joinToString("") {
        "${it.length}:$it"
    }

    val reclaimableBytes: Long get() = reclaimableBytes(recommended.track.id)

    fun reclaimableBytes(survivor: TrackId): Long =
        copies.filter { it.track.id != survivor }.sumOf { it.track.sizeBytes ?: 0L }

    fun copy(id: TrackId): DuplicateCopy? = copies.firstOrNull { it.track.id == id }
}

private val LOSSLESS_FORMATS =
    setOf("FLAC", "ALAC", "WAV", "AIFF", "AIF", "APE", "WV", "TTA", "DSF", "DFF")

/** The format label comes from the file name, or from a file URI when the source has no name. */
internal fun copyFormat(track: TrackDescriptor): String? {
    val name = track.fileName
        ?: track.audioUri?.takeIf { it.startsWith("file:") }?.substringAfterLast('/')
        ?: return null
    val extension = name.substringAfterLast('.', "")
    if (extension.isBlank() || extension.length > 5 || extension.any { !it.isLetterOrDigit() }) {
        return null
    }
    return extension.uppercase()
}

/** Bits per millisecond equals kilobits per second, so the estimate needs no unit juggling. */
internal fun estimatedBitrateKbps(track: TrackDescriptor): Int? {
    val size = track.sizeBytes?.takeIf { it > 0 } ?: return null
    val duration = track.durationMs?.takeIf { it > 0 } ?: return null
    return (size * 8.0 / duration).roundToInt().takeIf { it > 0 }
}

/**
 * A lossy codec's bitrate only means something next to its codec: Opus at 128 kbps sounds like
 * MP3 at roughly 190. These factors put every lossy copy on the MP3 scale before comparing.
 */
private val CODEC_EFFICIENCY = mapOf(
    "OPUS" to 1.5,
    "AAC" to 1.3,
    "M4A" to 1.3,
    "MP4" to 1.3,
    "OGG" to 1.25,
    "OGA" to 1.25,
    "WMA" to 0.9,
)

internal fun effectiveBitrateKbps(copy: DuplicateCopy): Int? {
    val bitrate = copy.bitrateKbps ?: return null
    return (bitrate * (CODEC_EFFICIENCY[copy.format] ?: 1.0)).roundToInt()
}

/**
 * Numeric ids (MediaStore rows) order as numbers, so the copy scanned first — usually the
 * original the others were made from — wins a tie; path ids order as text.
 */
private val ID_ORDER = Comparator<TrackId> { a, b ->
    val x = a.value.toLongOrNull()
    val y = b.value.toLongOrNull()
    when {
        x != null && y != null -> x.compareTo(y).takeIf { it != 0 }
            ?: a.value.compareTo(b.value)
        x != null -> -1
        y != null -> 1
        else -> a.value.compareTo(b.value)
    }
}

/**
 * The copy to keep: lossless before lossy, then the higher codec-adjusted bitrate, then the
 * bigger file; among equals, the one the listener already loves (favourite, plays, playlists),
 * then the older file, which is usually the original the others were copied from. Playlists and
 * favourites follow the survivor, so a well-loved lossy copy does not outrank a pristine one.
 */
internal fun recommendedCopy(copies: List<DuplicateCopy>): DuplicateCopy = copies.sortedWith(
    compareByDescending<DuplicateCopy> { it.lossless }
        .thenByDescending { effectiveBitrateKbps(it) ?: -1 }
        .thenByDescending { it.track.sizeBytes ?: -1L }
        .thenByDescending { it.favorite }
        .thenByDescending { it.plays }
        .thenByDescending { it.playlists }
        .thenBy { it.track.addedAtMs ?: Long.MAX_VALUE }
        .thenBy(ID_ORDER) { it.track.id },
).first()

/**
 * The copy of [group] to keep: the one the listener picked ([picks] holds the copies they picked, by id), else the
 * recommended one. Picks are kept by copy and not by group, so one stays with its copy when the group is read again
 * after a rescan or loses another copy to "Hide this copy"; and only what was picked is kept, so a group nobody
 * touched follows its recommendation when that changes.
 */
internal fun chosenSurvivor(group: DuplicateGroup, picks: Set<TrackId>): DuplicateCopy =
    group.copies.singleOrNull { it.track.id in picks } ?: group.recommended

/**
 * How much of the library a finished duplicate scan could compare: a track sits it out until it is analysed, so while
 * [analysed] is short of [tracks] nobody can say that every track sounds unique.
 */
internal data class DuplicateScanCoverage(val tracks: Int = 0, val analysed: Int = 0) {
    val partial: Boolean get() = analysed < tracks

    /**
     * Whether to scan again: this scan was [partial], an analysis has run since it began and has ended, and the
     * listener has nothing open to decide ([deciding]). A track the analysis fails on for good stays uncounted; no
     * analysis runs after it, so it asks for no further scan.
     */
    fun scanAgain(analysisRanSince: Boolean, analysisRunning: Boolean, deciding: Boolean): Boolean =
        partial && analysisRanSince && !analysisRunning && !deciding
}

/** What the duplicates page says above its groups. */
internal enum class DuplicatesView {
    SCANNING,

    /** The library could not be read, or the scan failed. */
    FAILED,

    /** The library shows no song: none on the device, or no access to them. */
    NO_SONGS,

    /** Every track was compared and no two sound alike. */
    NONE,

    /** No two alike among the tracks that could be compared, and some could not be. */
    NONE_SO_FAR,
    GROUPS,
}

/** Until the library is read nothing was compared, and the page calls no track unique. */
internal fun duplicatesView(
    library: LibraryReading,
    scanning: Boolean,
    scanFailed: Boolean,
    songs: Int,
    groups: Int,
    coverage: DuplicateScanCoverage,
): DuplicatesView = when {
    library == LibraryReading.FAILED -> DuplicatesView.FAILED
    library == LibraryReading.UNDER_WAY || scanning -> DuplicatesView.SCANNING
    scanFailed -> DuplicatesView.FAILED
    songs == 0 -> DuplicatesView.NO_SONGS
    groups > 0 -> DuplicatesView.GROUPS
    coverage.partial -> DuplicatesView.NONE_SO_FAR
    else -> DuplicatesView.NONE
}

/**
 * What "Keep recommended copies" acts on: the groups of [groups] whose survivor is the recommended copy, each with
 * it. A group where the listener picked another copy is left to its own "Keep selected copy": acting on it here
 * would remove either the pick or the copy the button promises to keep.
 */
internal fun recommendedMerges(
    groups: List<DuplicateGroup>,
    picks: Set<TrackId>,
): List<Pair<DuplicateGroup, DuplicateCopy>> = groups
    .filter { chosenSurvivor(it, picks).track.id == it.recommended.track.id }
    .map { it to it.recommended }

/** [picks] after the listener chose [chosen] in [group]: that copy, and no other of the group. */
internal fun picksAfterChoosing(picks: Set<TrackId>, group: DuplicateGroup, chosen: TrackId): Set<TrackId> =
    picks - group.copies.mapTo(HashSet()) { it.track.id } + chosen

/** [picks] after the page read its [groups] again: those whose copy is still listed. */
internal fun picksAfterScan(picks: Set<TrackId>, groups: List<DuplicateGroup>): Set<TrackId> {
    val listed = groups.flatMapTo(HashSet()) { group -> group.copies.map { it.track.id } }
    return picks.filterTo(LinkedHashSet()) { it in listed }
}

internal fun describeDuplicateGroup(
    group: List<TrackDescriptor>,
    stats: Map<TrackId, TrackStats>,
    favorites: Set<TrackId>,
    playlistCounts: Map<TrackId, Int>,
): DuplicateGroup {
    val copies = group.map { track ->
        val format = copyFormat(track)
        DuplicateCopy(
            track = track,
            format = format,
            lossless = format != null && format in LOSSLESS_FORMATS,
            bitrateKbps = estimatedBitrateKbps(track),
            plays = stats[track.id]?.listens ?: 0,
            favorite = track.id in favorites,
            playlists = playlistCounts[track.id] ?: 0,
        )
    }
    return DuplicateGroup(copies = copies, recommended = recommendedCopy(copies))
}

/** What the listener has of every track: its listens, hearts and playlists, as they are now. */
internal class CopyFacts(
    private val stats: Map<TrackId, TrackStats>,
    private val favorites: Set<TrackId>,
    private val playlistCounts: Map<TrackId, Int>,
) {
    fun describe(group: List<TrackDescriptor>): DuplicateGroup =
        describeDuplicateGroup(group, stats, favorites, playlistCounts)
}

internal suspend fun readCopyFacts(history: ListeningHistory, favorites: Favorites, playlists: Playlists): CopyFacts {
    val stats = history.stats()
    val favoriteIds = favorites.all().toSet()
    val playlistCounts = HashMap<TrackId, Int>()
    for (playlist in playlists.all()) {
        for (member in playlist.trackIds.toSet()) {
            val id = TrackId(member)
            playlistCounts[id] = (playlistCounts[id] ?: 0) + 1
        }
    }
    return CopyFacts(stats, favoriteIds, playlistCounts)
}

/** The list with the groups of [merged] described anew by [facts]: what their copies had was moved. */
internal fun List<DuplicateGroup>.describedAnew(merged: Set<String>, facts: CopyFacts): List<DuplicateGroup> =
    map { group -> if (group.key in merged) facts.describe(group.copies.map { it.track }) else group }

/**
 * Each verdict is a clique of ids the listener says must stay separate. Membership lookup keeps
 * a large dismissed group linear in storage, instead of expanding it to every possible pair.
 */
internal class DuplicateExclusions internal constructor(records: List<List<TrackId>>) {
    private val membership = buildMap<TrackId, MutableSet<Int>> {
        records.forEachIndexed { index, ids ->
            ids.forEach { id -> getOrPut(id, ::HashSet).add(index) }
        }
    }

    fun isEmpty(): Boolean = membership.isEmpty()

    fun excludes(a: TrackId, b: TrackId): Boolean {
        if (a == b) return false
        val left = membership[a] ?: return false
        val right = membership[b] ?: return false
        return if (left.size <= right.size) left.any { it in right } else right.any { it in left }
    }

    /** Whether every pair of [ids] is already kept apart: a verdict on them would add nothing. */
    fun excludesAll(ids: List<TrackId>): Boolean =
        ids.indices.all { first -> (first + 1 until ids.size).all { excludes(ids[first], ids[it]) } }
}

/**
 * Bounded, hex-encoded "not duplicates" verdicts. v1 lines are legacy pairs; v2 lines keep a
 * whole dismissed group in one record. Eviction drops an entire old verdict, never part of the
 * group the listener just dismissed. Both decoding and encoding enforce the storage limits.
 */
internal object DuplicateDismissals {
    private const val LEGACY_PREFIX = "v1|"
    private const val PREFIX = "v2|"

    /** The most verdicts kept; past it the oldest leave first. A local backup carries no more. */
    const val MAX_VERDICTS = 2_000
    private const val MAX_PAYLOAD_CHARS = 262_144

    /**
     * Every verdict is written by reading the whole payload, changing it and writing it back: the
     * finder's "Not duplicates" and a backup restore both do. A restore outlives its screen, so the
     * two can overlap, and two interleaved passes would each drop the other's verdicts.
     */
    private val updateLock = Mutex()

    fun decode(payload: String?): DuplicateExclusions = DuplicateExclusions(readRecords(payload))

    /** The stored verdicts, oldest first, each its tracks once and in id order. */
    fun verdicts(payload: String?): List<List<TrackId>> = readRecords(payload)

    /** Stores the finder's verdict on [group]; see [remember]. */
    suspend fun rememberIn(settings: AppSettings, group: List<TrackId>): Unit = updateLock.withLock {
        settings.writeDuplicateDismissalsPayload(remember(settings.readDuplicateDismissalsPayload(), group))
    }

    /**
     * Songs whose files were replaced by copies ([moved]: the track that went, and its copy) keep their verdicts under
     * the new ids. One that names only a song and its own copy says nothing any more and goes.
     */
    suspend fun moveIn(settings: AppSettings, moved: List<Pair<TrackId, TrackId>>): Unit = updateLock.withLock {
        val payload = settings.readDuplicateDismissalsPayload()
        val next = withSuccessors(payload, moved.toMap())
        if (next != payload) settings.writeDuplicateDismissalsPayload(next.orEmpty())
    }

    /** [payload] with every track of [successors] standing as its successor; [payload] itself when it names none. */
    fun withSuccessors(payload: String?, successors: Map<TrackId, TrackId>): String? {
        val records = readRecords(payload)
        if (records.none { verdict -> verdict.any(successors::containsKey) }) return payload
        val rewritten = records
            .map { verdict -> verdict.map { successors[it] ?: it }.distinct().sortedBy(TrackId::value) }
            .filter { it.size >= 2 }
        // Two that became one count as the newer.
        return encodeRecords(rewritten.asReversed().distinct().asReversed())
    }

    /**
     * Writes the verdicts a backup restore resolved on this device: they become the stored ones
     * when [replace], and are merged into them otherwise ([merged] says how).
     *
     * @return how many of [imported] the store keeps after the write, written or already said by a
     *   stored verdict. The others did not fit: a verdict whose record outgrows the store's bound
     *   under this device's ids (on iOS an imported file's id is its path, far longer than Android's
     *   numeric ids, so a verdict that fitted where the backup was made may not fit here), or one a
     *   merge left out of a full store.
     */
    suspend fun restore(
        settings: AppSettings,
        imported: List<List<TrackId>>,
        replace: Boolean,
    ): Int = updateLock.withLock {
        val stored = if (replace) emptyList() else readRecords(settings.readDuplicateDismissalsPayload())
        val restored = restored(stored, imported)
        settings.writeDuplicateDismissalsPayload(restored.payload)
        restored.kept
    }

    /**
     * [payload] with restored verdicts merged in, without duplicates and without overwriting
     * anything. Every verdict says the same kind of thing — these tracks are different recordings
     * — and the finder stores nothing else (a merge of copies travels as the playlists, favourites
     * and hidden tracks it rewrote), so two verdicts never contradict each other: the union is
     * the merge.
     *
     * - A restored verdict that is already said is not added again: one equal to a stored verdict,
     *   one repeated in the file, or one whose every pair the stored verdicts already keep apart.
     * - The store keeps the newest [MAX_VERDICTS] within its size bound, so the restored verdicts
     *   are placed before the stored ones, as older: a large backup can never push out a verdict
     *   this device made. If the bound is reached, it is the restored ones that are left out.
     */
    fun merged(payload: String?, imported: List<List<TrackId>>): String =
        restored(readRecords(payload), imported).payload

    /** A restore's payload, and how many of the verdicts it was given that payload keeps. */
    private class Restored(val payload: String, val kept: Int)

    /** [imported] merged into [stored] as [merged] describes; an empty [stored] is a replace. */
    private fun restored(stored: List<List<TrackId>>, imported: List<List<TrackId>>): Restored {
        val known = DuplicateExclusions(stored)
        val verdicts = imported.map(::storableVerdict)
        val alreadySaid = HashSet<List<TrackId>>()
        val added = LinkedHashSet<List<TrackId>>()
        for (verdict in verdicts) {
            if (verdict == null || verdict in alreadySaid || verdict in added) continue
            if (known.excludesAll(verdict)) alreadySaid += verdict else added += verdict
        }
        val payload = encodeRecords(added.toList() + stored)
        // Counted from what the payload decodes to, so every bound the encoder applies is included.
        val written = readRecords(payload).toHashSet()
        val kept = verdicts.count { verdict -> verdict != null && (verdict in alreadySaid || verdict in written) }
        return Restored(payload, kept)
    }

    /** [verdict] as the store keeps it, or null where it cannot be one. */
    private fun storableVerdict(verdict: List<TrackId>): List<TrackId>? =
        verdict.distinct().sortedBy(TrackId::value).takeIf { normalized ->
            normalized.size >= 2 && normalized.none { it.value.isEmpty() } &&
                recordLine(normalized).length <= MAX_PAYLOAD_CHARS
        }

    /** Add one verdict without materializing n*(n-1)/2 pairs on the UI thread. */
    fun remember(payload: String?, group: List<TrackId>): String {
        val verdict = group.distinct().sortedBy(TrackId::value)
        if (verdict.size < 2) return encodeRecords(readRecords(payload))
        require(verdict.none { it.value.isEmpty() }) { "A duplicate verdict needs nonempty track ids" }
        require(recordLine(verdict).length <= MAX_PAYLOAD_CHARS) { "Duplicate verdict is too large" }
        val previous = readRecords(payload).filterNot { it == verdict }
        return encodeRecords(previous + listOf(verdict))
    }

    private fun readRecords(payload: String?): List<List<TrackId>> {
        if (payload.isNullOrEmpty()) return emptyList()
        val records = ArrayDeque<List<TrackId>>()
        // Imported or corrupt preferences cannot force an unbounded decode. A clipped first
        // line lacks its version prefix and is ignored; complete recent records are retained.
        for (line in payload.takeLast(MAX_PAYLOAD_CHARS).lineSequence()) {
            val legacy = line.startsWith(LEGACY_PREFIX)
            if (!legacy && !line.startsWith(PREFIX)) continue
            val fields = line.substring(PREFIX.length).split('|')
            if (fields.size < 2 || (legacy && fields.size != 2)) continue
            val ids = fields.map { it.hexToId() }
            if (ids.any { it == null }) continue
            val verdict = ids.filterNotNull().distinct().sortedBy(TrackId::value)
            if (verdict.size < 2) continue
            records.addLast(verdict)
            if (records.size > MAX_VERDICTS) records.removeFirst()
        }
        return records.toList()
    }

    private fun encodeRecords(records: List<List<TrackId>>): String {
        val kept = ArrayDeque<String>()
        var characters = 0
        for (record in records.asReversed()) {
            if (kept.size >= MAX_VERDICTS) break
            val line = recordLine(record)
            val needed = line.length + if (kept.isEmpty()) 0 else 1
            if (needed > MAX_PAYLOAD_CHARS - characters) break
            kept.addFirst(line)
            characters += needed
        }
        return kept.joinToString("\n")
    }

    private fun recordLine(ids: List<TrackId>): String =
        PREFIX + ids.joinToString("|") { it.value.toHex() }

    private fun String.toHex(): String = encodeToByteArray().joinToString("") { byte ->
        (byte.toInt() and 0xff).toString(16).padStart(2, '0')
    }

    private fun String.hexToId(): TrackId? {
        if (length % 2 != 0 || isEmpty()) return null
        val bytes = ByteArray(length / 2)
        for (index in bytes.indices) {
            val high = this[index * 2].digitToIntOrNull(16) ?: return null
            val low = this[index * 2 + 1].digitToIntOrNull(16) ?: return null
            bytes[index] = ((high shl 4) or low).toByte()
        }
        return runCatching { TrackId(bytes.decodeToString(throwOnInvalidSequence = true)) }.getOrNull()
    }
}

/**
 * One membership list (playlist rows, favorites) after merging a duplicate group into
 * [survivor]: every duplicate occurrence becomes the survivor, later repeats collapse, order
 * is otherwise preserved. Null means the list never referenced the group and needs no write.
 */
internal fun mergedMembership(
    current: List<TrackId>,
    duplicates: Set<TrackId>,
    survivor: TrackId,
): List<TrackId>? {
    if (current.none { it in duplicates }) return null
    val rewritten = current.map { if (it in duplicates) survivor else it }.distinct()
    return rewritten.takeIf { it != current }
}

/**
 * Rewrites all durable references before retiring any duplicate. A concurrent playlist or
 * favorites edit aborts the merge; previously rewritten playlists remain valid because all
 * copies are still visible and no references have been discarded. [onHideTrack] receives each
 * loser once the references are safe; a caller that deletes files instead simply collects them.
 *
 * The listens of the copies that go become the survivor's ([moveListens], issue #40): the copy
 * recommended for keeping is the better file, which is often not the one that was played, and
 * its counts would otherwise start from nothing while the old ones stayed with a track that is
 * gone. They move last, once playlists and favourites are safe, so a merge that is refused
 * leaves every copy with its own listens. Returns how many listens moved.
 */
internal suspend fun mergeDuplicateGroup(
    group: List<TrackDescriptor>,
    survivor: TrackDescriptor,
    playlists: Playlists,
    favorites: Favorites,
    history: ListeningHistory,
    favoriteTimes: io.github.nikitasud.latentjam.history.FavoriteTimes? = null,
    onHideTrack: suspend (TrackDescriptor) -> Unit,
): Int {
    val losers = group.filter { it.id != survivor.id }
    val duplicateIds = losers.mapTo(mutableSetOf(), TrackDescriptor::id)
    for (playlist in playlists.all()) {
        val current = playlist.trackIds.map(::TrackId)
        val replacement = mergedMembership(current, duplicateIds, survivor.id) ?: continue
        val added = playlist.addedTrackIds.map(::TrackId)
        val replacementAdded = mergedMembership(added, duplicateIds, survivor.id) ?: added
        check(playlists.replaceTracksIfUnchanged(playlist.id, current, replacement, added, replacementAdded)) {
            "Playlist changed during duplicate merge"
        }
    }

    val currentFavorites = favorites.all()
    mergedMembership(currentFavorites, duplicateIds, survivor.id)?.let { replacement ->
        val heartedDuplicates = currentFavorites.filter { it in duplicateIds }
        if (heartedDuplicates.isNotEmpty()) {
            favoriteTimes?.move(heartedDuplicates, survivor.id)
        }
        check(favorites.replaceIfUnchanged(currentFavorites, replacement)) {
            "Favorites changed during duplicate merge"
        }
    }
    val moved = history.moveListens(from = duplicateIds, to = survivor.id)
    losers.forEach { onHideTrack(it) }
    return moved
}

/**
 * "34.2" for 34_200_000 bytes; whole numbers from 100 MB up, where a decimal is noise. The
 * separator is [currentDecimalSeparator]: the label is dropped into a translated sentence
 * ("34,2 МБ"), so a hard-coded full stop reads wrong in most of the languages this app ships in.
 * It stays a parameter so a caller that knows its own separator — a test, a report — can pin it.
 */
internal fun megabytesLabel(
    bytes: Long,
    separator: Char = currentDecimalSeparator(),
): String {
    val megabytes = bytes / 1_000_000.0
    val tenths = (megabytes * 10).roundToInt()
    // By the rounded figure: 99.96 MB is "100", not "100.0".
    if (tenths >= 1_000) return megabytes.roundToInt().toString()
    return "${tenths / 10}$separator${tenths % 10}"
}

/**
 * The decimal separator CLDR gives an ISO 639 language code: a comma in the European languages, in
 * Indonesian and in Turkish, the Arabic decimal separator U+066B in Arabic (what CLDR puts into a
 * number even when it is written with Western digits), a full stop everywhere else. `in` is the
 * code Android reports for Indonesian up to API 34 and `id` from API 35; both folders ship, so both
 * codes are listed.
 */
internal fun decimalSeparatorFor(language: String): Char = when (language.lowercase()) {
    "ar" -> '\u066B' // ARABIC DECIMAL SEPARATOR
    "de", "es", "fr", "id", "in", "it", "pl", "pt", "ro", "ru", "tr", "uk" -> ','
    else -> '.'
}

/**
 * The decimal separator for the language the UI is being written in right now — the one rule behind
 * every size label the app prints, so the duplicate finder's "34,2" and the track details'
 * "34,2 MB" can never disagree. [Locale.current] answers with the per-app language on Android 13+
 * and with the system language everywhere else.
 */
internal fun currentDecimalSeparator(): Char = decimalSeparatorFor(appLanguage())

/**
 * The language Compose lays the UI out in: the per-app language where the system has one, the
 * system language otherwise. A lookup that cannot answer — host tests run against a stubbed
 * android.jar — falls back to English, which is also the resources' own fallback.
 */
private fun appLanguage(): String = runCatching { Locale.current.language }.getOrDefault("en")
