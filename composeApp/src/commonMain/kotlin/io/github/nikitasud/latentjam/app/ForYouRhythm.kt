/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.smart.associateById
import io.github.nikitasud.latentjam.history.ListenEvent
import io.github.nikitasud.latentjam.history.TrackStats
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import io.github.nikitasud.latentjam.smart.cluster.LibraryWorld

/**
 * The four listening phases of a day.
 *
 * Fixed wall-clock boundaries, taken from the cross-cultural five-phase structure found in a
 * two-billion-event diurnal study (morning / afternoon / evening / night, with late-night folded
 * into night — a personal music log rarely has enough 3 a.m. plays to treat it separately).
 * Learned per-listener boundaries are a later refinement; the fixed prior is what makes the
 * feature exist on week one.
 */
enum class ForYouDaypart {
    MORNING,
    DAY,
    EVENING,
    NIGHT,
}

/**
 * Rhythm: what the listening log says about WHEN this listener plays WHAT.
 *
 * Everything here is a pure fold over the event log the page already receives — no new models,
 * no new storage. The point is timing: the research round behind this file converged on the
 * finding that the same card lands as clairvoyant or as noise depending on when it appears, and
 * that ~93% of listeners concentrate specific artists around specific hours. This listener's own
 * exported log agrees: the morning and evening top-20 track sets overlap in ZERO items.
 */
internal object ForYouRhythm {

    /** Boundaries of [ForYouDaypart]; 6/12/18 match the published cross-cultural phase edges. */
    fun daypartOf(hour: Int): ForYouDaypart = when (hour) {
        in 6..11 -> ForYouDaypart.MORNING
        in 12..17 -> ForYouDaypart.DAY
        in 18..23 -> ForYouDaypart.EVENING
        else -> ForYouDaypart.NIGHT
    }

    /**
     * Below this many logged events in a daypart the pattern is noise, not a habit, and the
     * section stays silent rather than guessing — a wrong "your mornings" claim reads as broken,
     * which costs more than absence (a weak reason hurts more than no reason).
     */
    const val DAYPART_MIN_EVENTS = 25

    /** Row length: the page's standard row, doubled — this row is a mix offer, not a shelf. */
    const val DAYPART_ROW_TRACKS = 12

    /**
     * Slots reserved for unheard tracks pulled from the worlds this daypart's listening lives
     * in. One-third: every research lens that touched blending landed near 70% proven / 30%
     * new, with the unknown inheriting credibility from familiar neighbours.
     */
    const val DAYPART_FRESH_SLOTS = 4

    /**
     * Days an unheard offer rests after being shown and ignored. Three: long enough that the
     * slot visibly moves on, short enough that a genuinely central track returns while the
     * context that suggested it still holds.
     */
    const val FRESH_COOLDOWN_DAYS = 3L

    /** One track's standing inside one daypart: ranking weight plus the honest play count. */
    data class DaypartAffinity(val weight: Int, val plays: Int)

    /**
     * Per-track affinity inside one daypart: completions count double, skips count nothing.
     * A completed play is the only unambiguous positive the log has; a skip in this daypart is
     * direct evidence AGAINST offering the track in this daypart again. The raw play count
     * rides along because it is what a caption may honestly claim.
     */
    fun daypartAffinity(
        events: List<ListenEvent>,
        daypart: ForYouDaypart,
        hourOf: (Long) -> Int,
    ): Map<TrackId, DaypartAffinity> {
        val affinity = HashMap<TrackId, DaypartAffinity>()
        for (event in events) {
            if (daypartOf(hourOf(event.startedAtMs)) != daypart) continue
            if (event.skipped) continue
            val prior = affinity[event.trackId]
            affinity[event.trackId] = DaypartAffinity(
                weight = (prior?.weight ?: 0) + if (event.completed) 2 else 1,
                plays = (prior?.plays ?: 0) + 1,
            )
        }
        return affinity
    }

    /** Total daypart events (skips included — a skip still proves the listener was listening). */
    fun daypartEventCount(
        events: List<ListenEvent>,
        daypart: ForYouDaypart,
        hourOf: (Long) -> Int,
    ): Int = events.count { daypartOf(hourOf(it.startedAtMs)) == daypart }

    /**
     * The daypart row: the tracks this listener provably plays in this phase of the day, plus
     * [DAYPART_FRESH_SLOTS] unheard tracks drawn from the same worlds that listening lives in —
     * discovery routed through the door the listener already opens at this hour. Output is
     * [familiaritySandwich]-ordered so no two unknowns sit together.
     *
     * @param dayIndex rotates the proven picks so the row is not the same list every single day;
     *   the pool is the daypart repertoire, the visible dozen walks through it.
     */
    fun daypartRow(
        affinity: Map<TrackId, DaypartAffinity>,
        byId: Map<TrackId, TrackDescriptor>,
        worlds: List<LibraryWorld>,
        stats: Map<TrackId, TrackStats>,
        used: Set<TrackId>,
        dayIndex: Int,
        cooled: Set<TrackId> = emptySet(),
        /**
         * Tracks played in the last 24 hours. They stay out of the proven slots: yesterday's
         * morning is memory, and a row that leads with it is "recently played" by another name.
         */
        recentlyPlayed: Set<TrackId> = emptySet(),
        /**
         * Proven tracks shown and not played since, with the day they were shown — they step
         * behind the rest (see [demoteIgnored]).
         */
        ignored: Map<TrackId, Long> = emptyMap(),
        /**
         * One unheard track from a loved region gone quiet (see [wildcard]); it takes the LAST
         * discovery slot, so the first, visible one keeps its time-of-day pick.
         */
        farPick: TrackDescriptor? = null,
    ): List<TrackDescriptor> {
        val proven = demoteIgnored(
            affinity.entries
                .asSequence()
                .filter { it.key !in used && it.key !in recentlyPlayed && byId.containsKey(it.key) }
                .sortedWith(
                    compareByDescending<Map.Entry<TrackId, DaypartAffinity>> { it.value.weight }
                        .thenBy { it.key.value },
                )
                .map { it.key }
                .toList(),
            ignored,
        )
        if (proven.isEmpty()) return emptyList()

        // The row keeps a stable identity head — the phase's strongest tracks, which are the
        // claim "this is your morning" — and rotates only the remaining slots through the rest
        // of the pool. Uniform rotation over everything was measured at 0% session-hit on the
        // exported log: a window that walks the whole pool almost never contains the tracks the
        // phase is actually made of. A row that never changes is furniture; a row that never
        // repeats is noise; the head-plus-tail split is both claims kept honest.
        val provenTarget = DAYPART_ROW_TRACKS - DAYPART_FRESH_SLOTS
        val headSize = provenTarget / 2
        val window = if (proven.size <= provenTarget) {
            proven
        } else {
            val head = proven.take(headSize)
            val tailPool = proven.drop(headSize)
            head + List(provenTarget - headSize) {
                tailPool[(it + dayIndex * (provenTarget - headSize)).mod(tailPool.size)]
            }
        }

        // The daypart's worlds, weighted by where its (weighted) plays actually live.
        val worldAffinity = worlds.map { world ->
            world to world.tracks.sumOf { affinity[it.id]?.weight ?: 0 }
        }.filter { it.second > 0 }.sortedByDescending { it.second }

        val far = farPick?.takeIf { it.id !in used && byId.containsKey(it.id) }
        val freshSlots = if (far == null) DAYPART_FRESH_SLOTS else DAYPART_FRESH_SLOTS - 1
        val fresh = ArrayList<TrackDescriptor>(DAYPART_FRESH_SLOTS)
        val freshSeen = HashSet<TrackId>()
        far?.let { freshSeen.add(it.id) }
        val queues = worldAffinity.mapNotNull { (world, _) ->
            // Rotate inside each world too, so the fresh slots explore every matching region over
            // days instead of draining every slot from the #1 cluster before touching #2.
            val unheard = world.tracks
                .filter {
                    it.id !in used && it.id !in freshSeen &&
                        (stats[it.id]?.plays ?: 0) == 0 && byId.containsKey(it.id)
                }
            if (unheard.isEmpty()) null else freshRotationOrder(unheard, cooled, dayIndex).iterator()
        }
        while (fresh.size < freshSlots) {
            var addedThisRound = false
            for (queue in queues) {
                if (fresh.size >= freshSlots) break
                while (queue.hasNext()) {
                    val candidate = queue.next()
                    if (freshSeen.add(candidate.id)) {
                        fresh.add(candidate)
                        addedThisRound = true
                        break
                    }
                }
            }
            if (!addedThisRound) break
        }
        // Only behind at least one time-of-day pick: the first discovery slot — the visible one —
        // is this phase's, never the far region's. With no such pick the far pick sits out today,
        // as it does whenever the daypart row itself does not show.
        if (far != null && fresh.isNotEmpty()) fresh.add(far)

        val provenTracks = window.mapNotNull(byId::get)
        // The sandwich leads with its anchors in the row's own order, so a demoted track also
        // steps back from the first visible positions, not only out of the head.
        val rank = window.withIndex().associate { (index, id) -> id to index }
        return familiaritySandwich(provenTracks + fresh, stats, anchorRank = { rank[it.id] ?: Int.MAX_VALUE })
    }

    /** How long a shown-and-ignored offer steps behind the others before it competes again. */
    const val DEMOTION_DAYS = 7L

    /**
     * Keeps [ordered] in its ranking but moves the [ignored] offers behind everything else, the
     * one shown longest ago first (ties keep their ranking). Demotes, never removes: a pool can never
     * empty this way, and when every candidate has been shown recently they take turns — the one
     * that has waited longest leads — instead of the top one returning every day.
     *
     * @param ignored each demoted offer with the local day it was last shown.
     */
    fun <T> demoteIgnored(ordered: List<T>, ignored: Map<T, Long>): List<T> {
        if (ignored.isEmpty()) return ordered
        val (kept, demoted) = ordered.partition { it !in ignored }
        return kept + demoted.sortedBy { ignored.getValue(it) }
    }

    /** Distinct days an unheard track must be offered and ignored before it retires. */
    const val RETIRE_AFTER_SHOWN_DAYS = 3

    /** How long a retired unheard track stays out of "never played". */
    const val RETIREMENT_DAYS = 60L

    /**
     * The local day until which an unheard track is retired from "never played", or null.
     *
     * Every [RETIRE_AFTER_SHOWN_DAYS] distinct days it was shown there (and stayed unplayed —
     * the caller passes only unheard tracks) retire it for [RETIREMENT_DAYS] from the last of
     * them; the count restarts after a retirement ends, so a track the listener keeps passing
     * over returns rarely instead of daily, and a track they never saw is never retired.
     */
    fun retiredUntil(shownDays: List<Long>): Long? {
        var count = 0
        var until: Long? = null
        for (day in shownDays.distinct().sorted()) {
            if (until != null && day < until) continue
            count++
            if (count == RETIRE_AFTER_SHOWN_DAYS) {
                until = day + RETIREMENT_DAYS
                count = 0
            }
        }
        return until
    }

    /**
     * Orders one day's pool of unheard tracks: strangers first, rotated among themselves by
     * [dayIndex], with the cooled repeats after them.
     *
     * Sorting the cooled tracks to the back is not enough on its own. The walk starts at an
     * arbitrary offset and wraps, so it could open INSIDE that tail and spend every fresh slot on
     * yesterday's repeats while tracks that had never been offered waited a full lap — with a long
     * tail, some of them never got a turn at all. The rotation exists to vary the order of the
     * newcomers, so it turns within them and reaches the tail only once they run out: a repeat
     * still beats an empty slot, but never a stranger.
     */
    internal fun freshRotationOrder(
        pool: List<TrackDescriptor>,
        cooled: Set<TrackId>,
        dayIndex: Int,
    ): List<TrackDescriptor> {
        val newcomers = pool.filterNot { it.id in cooled }
        if (newcomers.isEmpty()) return pool
        val start = dayIndex.mod(newcomers.size)
        return List(newcomers.size) { newcomers[(start + it).mod(newcomers.size)] } +
            pool.filter { it.id in cooled }
    }

    // ------------------------------------------------------------------ binge

    /** A phase the listener is visibly in RIGHT NOW: one artist suddenly dominating the week. */
    data class Binge(
        val artistKey: String,
        val artistName: String,
        val recentPlays: Int,
    )

    /** The week is the unit a phase is felt in; shorter windows flag every single session. */
    const val BINGE_WINDOW_MS = 7L * 24 * 60 * 60 * 1000

    /**
     * Floor of in-window plays before an artist can be a phase. Below this the "phase" is one
     * album spin. On the exported log the real JoJo phase shows 20 plays/week; a quiet week's
     * top artist shows 5-7.
     */
    const val BINGE_MIN_PLAYS = 10

    /** The phase must also be a real share of the week, not just absolute volume. */
    const val BINGE_MIN_SHARE = 0.12

    /**
     * How many times the artist's share of listening must exceed their long-term baseline share.
     * An artist with no baseline at all (first week ever) passes automatically — a NEW obsession
     * is the strongest phase signal there is.
     */
    const val BINGE_MIN_LIFT = 3.0

    /**
     * History a listener needs before the window for a "phase" to mean anything. Without it every
     * artist's lift is infinite, and the first week called the listener's plain favourite a phase.
     */
    const val BINGE_MIN_BASELINE_MS = 14L * 24 * 60 * 60 * 1000

    fun currentBinge(
        events: List<ListenEvent>,
        nowMs: Long,
        artistOf: (TrackId) -> String?,
        artistKeyOf: (String) -> String,
        /**
         * When listening began, if the caller knows better than [events]: those are the newest few
         * thousand, which a heavy listener fills in under three weeks.
         */
        logStartMs: Long? = null,
    ): Binge? {
        val cutoff = nowMs - BINGE_WINDOW_MS
        val oldest = listOfNotNull(events.minOfOrNull { it.startedAtMs }, logStartMs).minOrNull()
            ?: return null
        if (cutoff - oldest < BINGE_MIN_BASELINE_MS) return null
        val recent = HashMap<String, Pair<String, Int>>() // key -> (display name, plays)
        var recentTotal = 0
        val baseline = HashMap<String, Int>()
        var baselineTotal = 0
        for (event in events) {
            if (event.skipped) continue
            val artist = artistOf(event.trackId)?.takeIf { it.isNotBlank() } ?: continue
            val key = artistKeyOf(artist)
            if (event.startedAtMs > cutoff) {
                val prior = recent[key]
                // The key groups "A" with "A feat. B": the row is named after A, not after whichever credit
                // the week's oldest listen happened to carry.
                val name = phaseArtistName(artist, key)
                recent[key] = (prior?.first?.takeIf { it.length <= name.length } ?: name) to ((prior?.second ?: 0) + 1)
                recentTotal++
            } else {
                baseline[key] = (baseline[key] ?: 0) + 1
                baselineTotal++
            }
        }
        if (recentTotal == 0) return null
        // The phase artist is the one with the best PHASE evidence, not the week's raw volume
        // leader: a steady lifetime favourite out-volumes a fresh obsession most weeks, and a
        // steady favourite is taste, not a phase. Candidates pass the volume and share floors,
        // then the largest lift over their own baseline wins — an artist with no baseline at
        // all is the strongest signal there is.
        val best = recent.entries
            .asSequence()
            .filter { it.value.second >= BINGE_MIN_PLAYS }
            .filter { it.value.second.toDouble() / recentTotal >= BINGE_MIN_SHARE }
            .map { entry ->
                val share = entry.value.second.toDouble() / recentTotal
                val baseShare = if (baselineTotal == 0) {
                    0.0
                } else {
                    (baseline[entry.key] ?: 0).toDouble() / baselineTotal
                }
                val lift = if (baseShare == 0.0) Double.POSITIVE_INFINITY else share / baseShare
                Triple(entry, lift, entry.value.second)
            }
            .filter { (_, lift, _) -> lift >= BINGE_MIN_LIFT }
            .sortedWith(
                compareByDescending<Triple<Map.Entry<String, Pair<String, Int>>, Double, Int>> { it.second }
                    .thenByDescending { it.third }
                    .thenBy { it.first.key },
            )
            .firstOrNull() ?: return null
        val (name, plays) = best.first.value
        return Binge(artistKey = best.first.key, artistName = name, recentPlays = plays)
    }

    /**
     * The part of the display [credit] its artist [key] stands for when a featured guest follows it ("Eminem" of
     * "Eminem feat. Dido"); otherwise the whole credit, so a band whose name the key cuts ("Sleeping with Sirens")
     * keeps its name.
     */
    private fun phaseArtistName(credit: String, key: String): String {
        val trimmed = credit.trim()
        val lower = trimmed.lowercase()
        if (key.isEmpty() || lower.length != trimmed.length || !lower.startsWith(key)) return trimmed
        val rest = lower.substring(key.length).trimStart()
        val featured = rest.startsWith("feat") || rest.startsWith("ft.") || rest.startsWith("ft ")
        return if (featured) trimmed.take(key.length).trim() else trimmed
    }

    /**
     * The binged artist's unheard tracks, most-likely-to-fit first: tracks sharing a world with
     * what the phase actually played come before the rest of the catalogue — the clustering
     * already knows which side of a composer's output this phase is about.
     *
     * Every cut here is unheard by construction, and each one is a card whose show is written to
     * the impression journal like any other offer, so this row answers the same cooling rule as
     * the daypart and wildcard slots: [cooled] — this artist's tracks offered on a recent day and
     * still unplayed — step behind the ones the listener has never been shown, and keep their fit
     * order only inside their own group. A repeat returns once the strangers run out, because an
     * empty slot helps nobody. The row is a ranked shortlist rather than a window that rotates, so
     * it needs no daily walk of its own: cooling alone keeps the phase introducing the catalogue
     * instead of re-offering the same handful of deep cuts.
     *
     * @param cooled ids of this artist's unheard tracks already offered on a recent prior day.
     */
    fun bingeDeepCuts(
        binge: Binge,
        library: List<TrackDescriptor>,
        events: List<ListenEvent>,
        stats: Map<TrackId, TrackStats>,
        worlds: List<LibraryWorld>,
        nowMs: Long,
        used: Set<TrackId>,
        cooled: Set<TrackId> = emptySet(),
        artistKeyOf: (String) -> String,
    ): List<TrackDescriptor> {
        val cutoff = nowMs - BINGE_WINDOW_MS
        val playedInPhase = events.asSequence()
            .filter { it.startedAtMs > cutoff && !it.skipped }
            .map { it.trackId }
            .toHashSet()
        val phaseWorlds = worlds.filter { world -> world.tracks.any { it.id in playedInPhase } }
            .flatMapTo(HashSet()) { world -> world.tracks.map { it.id } }
        return library.asSequence()
            .filter { track ->
                track.id !in used &&
                    (stats[track.id]?.plays ?: 0) == 0 &&
                    !track.artist.isNullOrBlank() &&
                    artistKeyOf(track.artist!!) == binge.artistKey
            }
            .sortedWith(
                compareBy<TrackDescriptor> { it.id in cooled }
                    .thenByDescending { it.id in phaseWorlds }
                    .thenBy { it.rankingAlbum ?: "" }
                    .thenBy { it.id.value },
            )
            .toList()
    }

    // --------------------------------------------------------------- wildcard

    /**
     * How long a world must have been untouched for a pick from it to feel like a left turn
     * rather than more of the same. 30 days matches the "recent rotation" window the serendipity
     * literature contrasts against lifetime taste — but it is a CEILING: on a 26-day-old install
     * a fixed month made the slot structurally impossible (measured: zero qualifying worlds all
     * week), so the working value adapts to half the history span, floored at five days.
     */
    const val WILDCARD_DORMANT_MS = 30L * 24 * 60 * 60 * 1000

    /** Below this a "dormant" world was simply last weekend, and the left turn is a lane change. */
    const val WILDCARD_MIN_DORMANT_MS = 5L * 24 * 60 * 60 * 1000

    /** Lifetime completions a world must hold before it counts as loved rather than visited. */
    const val WILDCARD_MIN_COMPLETIONS = 5

    /** The wildcard and the loved track that vouches for it. */
    data class Wildcard(
        val pick: TrackDescriptor,
        val anchor: TrackDescriptor,
    )

    /**
     * One serendipity slot: an unheard track from a world with proven lifetime love and zero
     * recent plays — close in taste-space, far from the current rotation. That pair (relevant ×
     * unexpected) is the literature's definition of serendipity, and the dose is exactly one:
     * the measured per-item enjoyment cost of surprise makes a page of wildcards worse than none.
     * Rotates daily through the qualifying worlds and their candidates.
     */
    fun wildcard(
        worlds: List<LibraryWorld>,
        stats: Map<TrackId, TrackStats>,
        nowMs: Long,
        used: Set<TrackId>,
        dayIndex: Int,
        cooled: Set<TrackId> = emptySet(),
    ): Wildcard? {
        // Adaptive dormancy, exactly like the page's quiet window: half the observed history
        // span, clamped between the floor and the mature ceiling.
        val oldest = stats.values.minOfOrNull { it.lastPlayedAtMs } ?: return null
        val dormantMs = ((nowMs - oldest) / 2)
            .coerceIn(WILDCARD_MIN_DORMANT_MS, WILDCARD_DORMANT_MS)
        data class Candidate(
            val anchor: TrackDescriptor,
            val unheard: List<TrackDescriptor>,
            val lastPlayed: Long,
        )

        val loved = worlds.mapNotNull { world ->
            var completions = 0
            var lastPlayed = 0L
            var bestAnchor: TrackDescriptor? = null
            var bestAnchorCompletions = 0
            for (track in world.tracks) {
                val s = stats[track.id] ?: continue
                completions += s.completions
                if (s.lastPlayedAtMs > lastPlayed) lastPlayed = s.lastPlayedAtMs
                if (s.completions > bestAnchorCompletions) {
                    bestAnchorCompletions = s.completions
                    bestAnchor = track
                }
            }
            val anchor = bestAnchor ?: return@mapNotNull null
            if (completions < WILDCARD_MIN_COMPLETIONS) return@mapNotNull null
            // Below the floor the world was simply this week's rotation; never a left turn.
            if (lastPlayed > nowMs - WILDCARD_MIN_DORMANT_MS) return@mapNotNull null
            val unheard = world.tracks
                .filter { it.id !in used && (stats[it.id]?.plays ?: 0) == 0 }
            if (unheard.isEmpty()) return@mapNotNull null
            Candidate(anchor, unheard, lastPlayed)
        }
        if (loved.isEmpty()) return null
        // Prefer worlds past the adaptive threshold; a week of everything-at-once listening can
        // leave none (measured live: 14 of 17 worlds touched in the final six days), and then
        // the honest best available left turn is the QUIETEST loved world past the floor —
        // still a region untouched for days, vouched for by proven love.
        val dormantCutoff = nowMs - dormantMs
        val dormant = loved.filter { it.lastPlayed <= dormantCutoff }
        val pool = dormant.ifEmpty {
            listOf(loved.minBy { it.lastPlayed })
        }
        val candidate = pool[dayIndex.mod(pool.size)]
        return Wildcard(
            // Strangers lead the slot for the same reason they lead the daypart fresh slots: a
            // repeat may fill it, but only when this world has nobody new to offer.
            pick = freshRotationOrder(candidate.unheard, cooled, dayIndex).first(),
            anchor = candidate.anchor,
        )
    }

    // --------------------------------------------------------------- ordering

    /**
     * Familiarity score for ordering: recency-blind but completion-aware. Plays prove exposure,
     * completions prove the exposure was welcome.
     */
    private fun familiarity(stats: Map<TrackId, TrackStats>, id: TrackId): Int {
        val s = stats[id] ?: return 0
        return s.plays + s.completions
    }

    /**
     * Orders a mixed list so it OPENS with the most familiar track and no two unheard tracks sit
     * next to each other while anchors remain — every discovery is wrapped in proof the list
     * knows the listener. This is the one assembly rule every research lens converged on: the
     * unknown inherits credibility from its neighbours, and the first track decides whether the
     * mix gets a second one.
     */
    fun familiaritySandwich(
        tracks: List<TrackDescriptor>,
        stats: Map<TrackId, TrackStats>,
        /** Anchor order when the caller has its own ranking; familiarity otherwise. */
        anchorRank: ((TrackDescriptor) -> Int)? = null,
    ): List<TrackDescriptor> {
        val byAnchorOrder: (List<TrackDescriptor>) -> List<TrackDescriptor> = { list ->
            anchorRank?.let { rank -> list.sortedBy(rank) }
                ?: list.sortedByDescending { familiarity(stats, it.id) }
        }
        if (tracks.size <= 2) return byAnchorOrder(tracks)
        val (known, unknown) = tracks.partition { (stats[it.id]?.plays ?: 0) > 0 }
        if (unknown.isEmpty() || known.isEmpty()) return byAnchorOrder(tracks)
        val anchors = ArrayDeque(byAnchorOrder(known))
        val discoveries = ArrayDeque(unknown)
        val out = ArrayList<TrackDescriptor>(tracks.size)
        // Open on the strongest anchor, then alternate while both sides last; when anchors run
        // out the leftover discoveries follow at the tail — the deep end of the mix, where a
        // listener who is still listening has already accepted the premise.
        var takeAnchor = true
        while (anchors.isNotEmpty() || discoveries.isNotEmpty()) {
            val next = when {
                anchors.isEmpty() -> discoveries.removeFirst()
                discoveries.isEmpty() -> anchors.removeFirst()
                takeAnchor -> anchors.removeFirst()
                else -> discoveries.removeFirst()
            }
            out.add(next)
            takeAnchor = !takeAnchor
        }
        return out
    }
}
