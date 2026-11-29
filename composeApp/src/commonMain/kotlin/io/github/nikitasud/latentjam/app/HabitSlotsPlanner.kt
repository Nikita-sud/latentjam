/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.history.ListenEvent
import io.github.nikitasud.latentjam.history.ListenStart
import io.github.nikitasud.latentjam.smart.HabitFlow
import io.github.nikitasud.latentjam.smart.HabitListen
import io.github.nikitasud.latentjam.smart.HabitSlots
import io.github.nikitasud.latentjam.smart.TrackId

/** A habit row needs at least this many transitions from the seed track... */
internal const val HABIT_MIN_TRACK_TRANSITIONS: Int = 2

/** ...or at least this many from any track of the seed's artist. */
internal const val HABIT_MIN_ARTIST_TRANSITIONS: Int = 3

/** The first slot goes to a habit row only with this many transitions from the seed track itself. */
internal const val HABIT_SLOT1_TRACK_TRANSITIONS: Int = 3

/**
 * The listener's plays before [seedMs] of tracks in the library ([libraryIds]), oldest first.
 *
 * Skips are not listens (the reference's ListenBrainz listens have none), and only a pick — the
 * listener started this track (ListenStart.USER_PICK) — counts as what followed the previous
 * listen: a playlist's or album's own order, shuffle draws, skips into the queue, SMART's own
 * plays and listens logged before origins were (legacy lines) teach no habit. This is the
 * Statistics page's play-counting rule.
 */
internal fun habitListens(
    oldestFirst: List<ListenEvent>,
    libraryIds: Set<TrackId>,
    seedMs: Long,
    /** PLAN_LISTENW: each listen's credit as what followed (null = 1, every model without listenWeight). */
    credit: ((ListenEvent) -> Double)? = null,
): List<HabitListen> {
    // The log is in recording order; a merged or restored one may not be.
    val out = ArrayList<HabitListen>()
    var skippedSince = false
    for (event in oldestFirst.sortedBy(ListenEvent::startedAtMs)) {
        if (event.startedAtMs >= seedMs) break
        if (event.skipped) {
            skippedSince = true
            continue
        }
        if (event.trackId !in libraryIds) continue
        out += HabitListen(
            trackId = event.trackId,
            startedAtMs = event.startedAtMs,
            countsAsNext = event.origin?.start == ListenStart.USER_PICK,
            credit = credit?.invoke(event) ?: 1.0,
            afterSkip = skippedSince,
        )
        skippedSince = false
    }
    return out
}

/**
 * PLAN_NOVELTY (3): the tracks played right after [seed] — the next listen in the log (a skip heard under 30 s in between
 * is ignored, anything else breaks the pair), started within 5 min of the seed's end, any origin — and heard fully
 * (completed or past the ListenBrainz threshold, whatever the skip flag; an import counts). The seed is never its own.
 */
internal fun fullFollowers(oldestFirst: List<ListenEvent>, libraryIds: Set<TrackId>, seed: TrackId, seedMs: Long): Set<TrackId> {
    val events = oldestFirst.filter { it.startedAtMs < seedMs && it.trackId in libraryIds }.sortedBy { it.startedAtMs }
    val out = HashSet<TrackId>()
    for ((i, a) in events.withIndex()) {
        if (a.trackId != seed) continue
        var j = i + 1
        while (j < events.size && events[j].skipped && events[j].effectiveListenedMs < SHORT_SKIP_MS) j++
        val b = events.getOrNull(j) ?: continue
        if (b.trackId == seed) continue
        if (b.startedAtMs - (a.startedAtMs + a.effectiveListenedMs) > FOLLOW_GAP_MS) continue
        if (listenCredit(b, 0L) >= 1.0) out += b.trackId
    }
    return out
}

/** PLAN_NOVELTY (3): the next listen starts within this of the seed's end. */
private const val FOLLOW_GAP_MS: Long = 5L * 60L * 1_000L

/** PLAN_NOVELTY (3): a skip heard under this between the seed and the next listen does not break the pair. */
private const val SHORT_SKIP_MS: Long = 30_000L

/** The ListenBrainz listen threshold's cap (min(D/2, 4 min)). */
private const val LB_LISTEN_CAP_MS: Long = 240_000L

/** PLAN_LISTENW: the ListenBrainz threshold min(D/2, 240 s) of [event] (240 s when the duration is unknown). */
private fun listenThresholdMs(event: ListenEvent): Long =
    event.trackDurationMs?.takeIf { it > 0 }?.let { minOf(it / 2, LB_LISTEN_CAP_MS) } ?: LB_LISTEN_CAP_MS

/**
 * PLAN_LISTENW: how much a play credits the transition into it — 0 up to [zeroMs] heard, 1 for a completed play or from
 * the ListenBrainz threshold, linear in between. An import or a legacy line (no listen time) is neutral: 1.
 */
internal fun listenCredit(event: ListenEvent, zeroMs: Long): Double {
    val heard = event.listenedMs ?: return 1.0
    if (event.completed) return 1.0
    val threshold = listenThresholdMs(event)
    if (heard >= threshold) return 1.0
    if (heard <= zeroMs) return 0.0
    return (heard - zeroMs).toDouble() / (threshold - zeroMs)
}

/**
 * vc21 (the owner's deliberate A → B tests, read from the phone's log): extra transitions [habitListens] misses, for B a
 * pick (ListenStart.USER_PICK):
 * - A → B when A is B's immediate predecessor, A was skipped and B started at most [HabitSlots.PAIR_GAP_MS] after A;
 * - A → B when A is the last real play before B (at least [BRIDGE_PLAY_MS] heard and not skipped), every play between
 *   them was skipped or shorter than that (quick skips, brief auto-advances), and B started at most [BRIDGE_GAP_MS]
 *   after A ended.
 * A pair [habitListens] already counts (B's previous real listen, both not skipped) is left out.
 * [unskippedOnly] (PLAN_NB narrow arm): only pairs into a B that was not itself skipped.
 */
internal fun habitSkipTransitions(
    oldestFirst: List<ListenEvent>,
    libraryIds: Set<TrackId>,
    seedMs: Long,
    unskippedOnly: Boolean = false,
): List<Pair<TrackId, TrackId>> = habitSkipTransitionEvents(oldestFirst, libraryIds, seedMs, unskippedOnly).map { it.first to it.second }

/** [habitSkipTransitions] with B's play (PLAN_LISTENW credits the pair with it). */
internal fun habitSkipTransitionEvents(
    oldestFirst: List<ListenEvent>,
    libraryIds: Set<TrackId>,
    seedMs: Long,
    unskippedOnly: Boolean = false,
): List<Triple<TrackId, TrackId, ListenEvent>> {
    val events = oldestFirst.filter { it.startedAtMs < seedMs && it.trackId in libraryIds }.sortedBy(ListenEvent::startedAtMs)
    val out = ArrayList<Triple<TrackId, TrackId, ListenEvent>>()
    for (j in 1 until events.size) {
        val b = events[j]
        if (b.origin?.start != ListenStart.USER_PICK || (unskippedOnly && b.skipped)) continue
        // What habitListens already pairs: B's previous non-skipped listen, when B itself is not skipped.
        val normal = if (b.skipped) null else (j - 1 downTo 0).firstOrNull { !events[it].skipped }?.let { events[it] }
            ?.takeIf { b.startedAtMs - it.startedAtMs <= HabitSlots.PAIR_GAP_MS }?.trackId
        val found = LinkedHashSet<TrackId>()
        val p = events[j - 1]
        if (p.skipped && b.startedAtMs - p.startedAtMs <= HabitSlots.PAIR_GAP_MS) found += p.trackId
        var i = j - 1
        while (i >= 0 && (events[i].skipped || events[i].effectiveListenedMs < BRIDGE_PLAY_MS)) i--
        if (i >= 0) {
            val a = events[i]
            val end = a.startedAtMs + a.effectiveListenedMs
            if (b.startedAtMs - end <= BRIDGE_GAP_MS) found += a.trackId
        }
        for (x in found) if (x != b.trackId && x != normal) out += Triple(x, b.trackId, b)
    }
    return out
}

/** vc21: a play shorter than this (or skipped) bridges A → B; B within [BRIDGE_GAP_MS] of A's end. */
internal const val BRIDGE_PLAY_MS: Long = 45_000L
internal const val BRIDGE_GAP_MS: Long = 3L * 60L * 1_000L

/**
 * The transition list's rows among [candidates] that really followed the seed or its artist (a count
 * above zero), in the list's order. Rows the reference ranks only by ACT-R or its random key are left
 * to SMART: overall favourites unrelated to the seed made the queue swing between genres on the
 * owner's phone (FIT: genre breaks 28 % vs 16.5 %).
 */
internal fun habitRows(
    listens: List<HabitListen>,
    seed: TrackId,
    seedMs: Long,
    candidates: List<TrackId>,
    artistKey: (TrackId) -> String,
    salt: Long,
): List<TrackId> {
    if (listens.isEmpty()) return emptyList()
    val (byTrack, byArtist) = HabitSlots.transitionCounts(listens, seed, artistKey)
    return HabitSlots.transitionList(
        candidates = candidates.filter { it in byTrack || it in byArtist },
        seed = seed,
        seedMs = seedMs,
        listens = listens,
        artistKey = artistKey,
        tieKey = { saltedTieKey(it, salt) },
    )
}

/** c = track count + [HabitFlow.ARTIST_WEIGHT] · artist count (a direct transition counts in both). */
internal fun habitCount(track: TrackId, byTrack: Map<TrackId, Int>, byArtist: Map<TrackId, Int>): Double =
    (byTrack[track] ?: 0) + HabitFlow.ARTIST_WEIGHT * (byArtist[track] ?: 0)

/** A uniform `[0, 1)` key per track, fixed for one plan ([salt]) and different between plans. */
internal fun saltedTieKey(track: TrackId, salt: Long): Double {
    var z = salt xor (track.value.hashCode().toLong() * -0x61c8864680b583ebL)
    z = (z xor (z ushr 30)) * -0x40a7b892e31b1a47L
    z = (z xor (z ushr 27)) * -0x6b2fb644ecceee15L
    z = z xor (z ushr 31)
    return (z ushr 11).toDouble() / (1L shl 53).toDouble()
}
