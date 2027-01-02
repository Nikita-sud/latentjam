/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart.chain

import io.github.nikitasud.latentjam.smart.SmartHistoryEvent

/**
 * Extra evidence on a fresh SMART start with personalisation enabled. The selector still owns
 * eligibility and exclusions. Nothing is persisted, and all state is private to one plan.
 */
internal class ListeningContext private constructor(
    private val snapshot: SmartSnapshot,
    private val seed: Int,
    private val varyArtists: Boolean,
    private val artistAlreadyPlaying: Boolean,
    private val recent: IntArray,
    private val neighbours: Set<Int>,
    private val rejected: Map<Int, Int>,
    private val trusted: Set<Int> = emptySet(),
) {
    // A change of direction should leave the old session behind. Distant tracks get no vote.
    private val weights = FloatArray(recent.size) { i ->
        (snapshot.centeredCosine(seed, recent[i]) * (1f / AGREEMENT)).coerceIn(0f, 1f)
    }
    private val support = weights.sum().coerceAtMost(1f)
    private val keys = IntArray(256) { -1 }
    private val scores = FloatArray(keys.size)

    /** The first pick follows the seed more closely. Later picks share a cached session score. */
    fun adjustment(row: Int, first: Boolean = true): Float {
        if (first) return score(row, OPENING)
        val slot = row % keys.size
        if (keys[slot] != row) {
            scores[slot] = score(row, FOLLOWING)
            keys[slot] = row
        }
        return scores[slot]
    }

    private fun score(row: Int, mix: Mix): Float {
        val audio = snapshot.centeredCosine(seed, row)
        if (!audio.isFinite() || audio < Rerank.SOUND_FLOOR) return 0f
        val text = snapshot.textCosine(seed, row) ?: return 0f
        if (!text.isFinite()) return 0f
        // Rejections override even a strong sound match. One completion clears the
        // penalty. Repeated plays of the same pair never accumulate positive points.
        val skips = rejected[row] ?: 0
        if (skips != 0) return -ChainConfig.CHAIN_SEED_GRAVITY * (if (skips == 1) 0.5f else 2f)
        // Two completions separated by over half an hour may help a close match.
        // Never stack with pair evidence or reward a track currently in the session.
        val pair = when {
            row in neighbours -> mix.pair
            (mix === OPENING) && row in trusted && audio >= AGREEMENT && row !in recent -> 0.5f * ChainConfig.CHAIN_SEED_GRAVITY
            else -> 0f
        }
        if (support == 0f) return pair

        val sameArtist = varyArtists && snapshot.tracks[seed].meta.sharesArtistWith(snapshot.tracks[row].meta)
        val artist = when {
            !sameArtist -> 0f
            artistAlreadyPlaying -> 4f
            else -> -mix.repeatCost
        }
        val reference = mix.sound * (audio - AGREEMENT) + mix.credits * text + artist -
            mix.hub * snapshot.hubPenalty[row]
        var session = 0f
        for (i in recent.indices) {
            if (weights[i] <= 0f) continue
            val sound = snapshot.centeredCosine(recent[i], row)
            val credits = snapshot.textCosine(recent[i], row) ?: 0f
            session += weights[i] * (mix.sessionSound * sound + mix.sessionCredits * credits)
        }
        val result = support * reference + session / recent.size + pair
        return if (result.isFinite()) result else 0f
    }

    private class Mix(
        val sound: Float, val credits: Float, val sessionSound: Float, val sessionCredits: Float,
        val repeatCost: Float, val hub: Float, val pair: Float,
    )

    companion object {
        private const val MAX_RECENT = 5
        private const val SESSION_MS = 30L * 60_000
        private const val WEEK_MS = 7L * 24 * 60 * 60_000
        private const val AGREEMENT = 0.4f
        // Artist spacing, the artist cap and marked playlist priorities remain in the selector.
        private val OPENING = Mix(15f, 12f, 8f, 6f, 4f, 6f, 4f)
        private val FOLLOWING = Mix(12f, 8f, 16f, 12f, 3f, 4f, 6f)

        // Freeze a prefix only on a fresh plan. A five-track prefix already has
        // protected transitions at positions 6-10 from the normal first pass.
        fun protectedCount(events: List<SmartHistoryEvent>): Int {
            if (events.size < 2) return 1
            val now = events.last().startedAtMs
            val prev = events[events.lastIndex - 1]
            if (now - prev.startedAtMs !in 1L..SESSION_MS) return 1
            if (!prev.skipped) return 2
            val earlier = events.getOrNull(events.lastIndex - 2)
            val sustained = earlier != null && earlier.skipped && earlier.startedAtMs <= prev.startedAtMs &&
                now - earlier.startedAtMs in 1L..SESSION_MS
            return if (sustained) 2 else 5
        }

        fun build(
            snapshot: SmartSnapshot,
            seed: Int,
            events: List<SmartHistoryEvent>,
            varyArtists: Boolean,
        ): ListeningContext? {
            val id = snapshot.tracks[seed].id
            if (events.size < 2 || events.last().trackId != id) return null
            val now = events.last().startedAtMs
            // Keep the last four weeks of explicit skips, with a ceiling of two per
            // track. The last element is the synthetic seed and is never a vote.
            val rejected = HashMap<Int, Int>()
            val priorSkip = HashSet<Int>()
            val firstPlay = HashMap<Int, Long>()
            val trusted = HashSet<Int>()
            for (i in 0 until events.lastIndex) {
                val event = events[i]
                if (event.startedAtMs > events[i + 1].startedAtMs || event.startedAtMs >= now) return null
                if (now - event.startedAtMs !in 1L..(4 * WEEK_MS) || event.trackId == id) continue
                val row = snapshot.rowOf(event.trackId)
                if (row < 0) continue
                // A single skip expires after a week. Extend only if the song was
                // skipped again without a completed play during these four weeks.
                if (event.skipped) {
                    firstPlay.remove(row)
                    trusted.remove(row)
                    if (!priorSkip.add(row)) rejected[row] = 2
                    else if (now - event.startedAtMs <= WEEK_MS) rejected[row] = 1
                } else if (event.completed) {
                    rejected.remove(row)
                    priorSkip.remove(row)
                    val first = firstPlay.getOrPut(row) { event.startedAtMs }
                    if (event.startedAtMs - first > SESSION_MS) trusted.add(row)
                }
            }
            val last = events[events.lastIndex - 1]
            val reset = last.skipped && now - last.startedAtMs in 1L..SESSION_MS
            if (reset) {
                if (rejected.isEmpty()) return null
                return ListeningContext(snapshot, seed, varyArtists, false, IntArray(0), emptySet(), rejected, trusted)
            }
            val neighbours = HashSet<Int>()
            val recent = ArrayList<Int>(MAX_RECENT)
            var sameArtist = false
            // Keep the synthetic seed and foreign rows out of pair counts. Never form a new
            // adjacency by dropping a missing or skipped track from the middle of the log.
            for (i in 1 until events.lastIndex) {
                val a = events[i - 1]
                val b = events[i]
                if (b.startedAtMs >= now || b.startedAtMs - a.startedAtMs !in 1L..SESSION_MS) continue
                val other = when (id) {
                    a.trackId -> b
                    b.trackId -> a
                    else -> continue
                }
                val row = snapshot.rowOf(other.trackId)
                if (row < 0 || row == seed) continue
                if (other.skipped || row in rejected) {
                    neighbours.remove(row)
                } else if (!a.skipped && !b.skipped) {
                    neighbours.add(row)
                }
            }
            for (i in events.lastIndex - 1 downTo 0) {
                val event = events[i]
                val age = now - event.startedAtMs
                if (age !in 1L..WEEK_MS || event.trackId == id) continue
                val row = snapshot.rowOf(event.trackId)
                if (row < 0) continue
                if (row in rejected) continue
                if (!event.skipped && age <= SESSION_MS) {
                    if (!sameArtist) sameArtist = snapshot.tracks[row].meta.sharesArtistWith(snapshot.tracks[seed].meta)
                    if (recent.size < MAX_RECENT && row !in recent) recent.add(row)
                }
            }
            if (recent.isEmpty() && neighbours.isEmpty() && rejected.isEmpty()) return null
            return ListeningContext(snapshot, seed, varyArtists, sameArtist, recent.toIntArray(), neighbours, rejected, trusted)
        }
    }
}
