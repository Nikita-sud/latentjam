/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.history.ListenEvent
import io.github.nikitasud.latentjam.history.ListeningHistory
import io.github.nikitasud.latentjam.history.epochMillis
import io.github.nikitasud.latentjam.history.recentListens
import io.github.nikitasud.latentjam.playback.NextTrackChooser
import io.github.nikitasud.latentjam.playback.SmartChoice
import io.github.nikitasud.latentjam.smart.SaltedKey
import io.github.nikitasud.latentjam.smart.SimilarityEngine
import io.github.nikitasud.latentjam.smart.SmartHistoryEvent
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import io.github.nikitasud.latentjam.smart.continuesSmartPlan
import io.github.nikitasud.latentjam.smart.personal.PersonalInputs
import io.github.nikitasud.latentjam.smart.personal.PersonalModel
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlin.time.TimeSource

/**
 * Adapts the similarity engine into the playback layer's [NextTrackChooser] port — the ONLY place
 * the two meet, which is what keeps :core:smart and :core:playback mutually ignorant of each other.
 *
 * SMART is a *walk*, not a series of independent picks: the engine plans a chain of
 * [CHAIN_LENGTH] tracks from a seed, and that plan is what keeps a queue coherent — it tracks how
 * far it has drifted from the seed, which artists and titles it has spent, and how much the energy
 * jumped last hop. Asking for one nearest neighbour at a time throws all of that away.
 *
 * So the chain is planned once and then served in order. It is replanned when it runs out, or when
 * playback lands somewhere the plan did not predict (the user skipped, or picked a track by hand) —
 * that track becomes the seed of the next chain, which is what the user just asked for.
 *
 * Abstains when neither the audio nor trusted-metadata path can plan. It never disguises a random
 * pick as SMART — but abstention must not end the session either, so [continuation] supplies a
 * clearly labelled unheard track and the walk resumes as soon as the engine can answer.
 */
class EngineNextTrackChooser(
    private val engine: SimilarityEngine,
    private val history: ListeningHistory,
    /** Live view of the playlists the listener marked "keep together in SMART". */
    private val companionGroups: () -> List<Set<TrackId>> = { emptyList() },
    /** The "Learn from my habits" setting: the chain's personal term uses habits and priors, not only recency. */
    private val learnFromHabits: () -> Boolean = { false },
    /** SMART's library, whose listens the personal evidence reads (not only what may still be queued). */
    private val library: () -> List<TrackDescriptor> = { emptyList() },
    /** The listener's personal evidence over a library (PersonalModelCache); null plans the old chain without it. */
    private val personalModel: (suspend (List<TrackDescriptor>) -> PersonalModel?)? = null,
    /** Research: the personal term's artist level (the stand's lover gate turns it off); the app leaves it on. */
    private val personalArtistTerm: Boolean = true,
    /** The on-device impression log (local only; nothing in ranking reads it). */
    private val smartLog: SmartPlanLog? = null,
    /** The listener's favourites with their heart times (null = unknown). */
    private val favourites: suspend () -> Map<TrackId, Long?> = { emptyMap() },
    /** Whether favourites feed the personal model while "Learn from my habits" is on. */
    private val useFavourites: () -> Boolean = { true },
    /** The unmarked playlists for the chain's personal term: a marked playlist acts only through keep together. */
    private val personalPlaylists: () -> List<List<TrackId>> = { emptyList() },
    /** Wall time; the offline product-check stand plans at a fixed simulated time. */
    private val clock: () -> Long = ::epochMillis,
) : NextTrackChooser {

    private val mutex = Mutex()
    /** The rows of the latest chain plan the personal term changed (reported by the engine while it plans). */
    private var personalChanged: Set<TrackId> = emptySet()
    /** The impression log's name for the SMART queue being served, and how many plans it has had. */
    private var queueId = ""
    private var plansInQueue = 0
    /** The unserved rest of the current plan, each id with its index in that plan. */
    private var planned = ArrayDeque<IndexedValue<TrackId>>()
    /** The slot served by the last [choose]. The log hears of it with the next one, once it was not [declined]. */
    private var lastServed: IndexedValue<TrackId>? = null
    private var expectedNext: TrackId? = null
    /** The queue's last track when [expectedNext] was served: where the queue ends if that row goes. */
    private var servedAfter: TrackId? = null
    /** The queued prefix distinguishes a continuation from a new start at the same track. */
    private var expectedPrecedingIds: List<TrackId> = emptyList()
    private var plannedWithGroups: List<Set<TrackId>> = emptyList()
    private var plannedWithHabits = false
    private var plannedWithFavourites = false

    /** Artists of the last few continuations, so a run of them cannot become an album dump. */
    private val recentContinuationArtists = ArrayDeque<String>()

    override suspend fun choose(
        current: TrackDescriptor,
        recentIds: List<TrackId>,
        candidates: List<TrackDescriptor>,
    ): SmartChoice? = mutex.withLock {
        lastServed?.let { smartLog?.served(it.value) }
        lastServed = null
        val sameQueue = continuesSmartPlan(expectedPrecedingIds, recentIds)
        // Removing the row served last, or moving it up, ends the queue where that row was served
        // from. The rest of the plan still follows there, and a removed row is not served again.
        val onPlan = current.id == expectedNext || current.id == servedAfter
        if (expectedNext != null && (!onPlan || !sameQueue)) {
            // A new queue can start at the expected track too; its preceding tracks identify it,
            // and they survive the listener's edits to the upcoming tracks (continuesSmartPlan).
            planned.clear()
        }
        // Check the policy before serving even one cached slot. Use the same snapshot when
        // building the plan, since reading the history and model can suspend.
        val groups = companionGroups()
        val habits = learnFromHabits()
        val hearts = habits && useFavourites()
        if (groups != plannedWithGroups || habits != plannedWithHabits || hearts != plannedWithFavourites) {
            plannedWithGroups = groups
            plannedWithHabits = habits
            plannedWithFavourites = hearts
            planned.clear()
        }
        suspend fun nextPlanned(): SmartChoice? {
            while (planned.isNotEmpty()) {
                val slot = planned.removeFirst()
                val (index, id) = slot
                val chosen = candidates.firstOrNull { it.id == id } ?: continue
                lastServed = slot
                expectedNext = chosen.id
                servedAfter = current.id
                expectedPrecedingIds = (recentIds + current.id).takeLast(CHAIN_LENGTH)
                // A slot skipped as ineligible still counts: the position says how far from its
                // seed the plan put this track, which is what drift along a plan is measured by.
                return SmartChoice(chosen, planPosition = index + 1)
            }
            return null
        }
        // Eligibility can change without the playhead moving. Exhaust an obsolete cached plan
        // before deciding whether to replan, so available tracks are considered in this call.
        nextPlanned()?.let { return@withLock it }
        if (candidates.isNotEmpty()) {
            val started = TimeSource.Monotonic.markNow()
            val events = smartHistoryFor(history, current, clock)
            // A top-up can extend this chooser's plan or one the UI requested directly, even
            // after replacing the previous queue. The engine checks the preceding queued tracks
            // before carrying a walk; an unrelated seed starts fresh there.
            // "Learn from my habits" off: no personal inputs, so the chain is the shipped one (CORE).
            val personal = personalModel?.takeIf { habits }?.let { build ->
                build(library().ifEmpty { candidates + current })
            }?.let { model ->
                PersonalInputs(
                    model = model,
                    hearts = if (hearts) favourites().keys else emptySet(),
                    playlists = personalPlaylists().map { it.toSet() },
                    onPersonalChanged = { personalChanged = it },
                    artistTerm = personalArtistTerm,
                )
            }
            personalChanged = emptySet()
            val plan = engine.continueSmartQueue(
                current, candidates, CHAIN_LENGTH, events, groups, precedingTrackIds = recentIds, personal = personal,
            ).also { PersonalSignals.planned(it, personalChanged) }
            planned = ArrayDeque(plan.withIndex().toList())
            smartLog?.let { log ->
                if (recentIds.isEmpty() || queueId.isEmpty()) {
                    val seedHash = SaltedKey.contentHash(SaltedKey.contentKey(current)).take(12)
                    queueId = "$seedHash.c.${clock()}"
                    plansInQueue = 0
                } else {
                    plansInQueue++
                }
                val wanted = plan.toHashSet()
                val keys = HashMap<TrackId, String>(plan.size * 2)
                for (t in candidates) if (t.id in wanted) keys[t.id] = SaltedKey.contentHash(SaltedKey.contentKey(t))
                val rows = plan.map { id ->
                    SmartPlanRow(
                        trackId = id,
                        trackKey = keys[id] ?: "",
                        score = Double.NaN,
                        probability = 1.0,
                        tie = false,
                        source = "chain",
                    )
                }
                log.planned(queueId, plansInQueue, rankOffset = recentIds.size, model = "chain", rows = rows)
            }
            // Diagnostics stay aggregate on purpose: no title, artist or track id goes to the
            // system log. On Android that log is plain logcat, which other apps could read on
            // older releases, and the app promises that nothing about what is played leaves it.
            println(
                "SMART: planned ${planned.size} slots ($CHAIN_LENGTH-track chain) from " +
                    "${candidates.size} candidates in " +
                    "${started.elapsedNow().inWholeMilliseconds} ms",
            )
        }

        // At most one new plan per call, including when the engine itself returns no usable ids.
        nextPlanned()?.let { return@withLock it }
        expectedNext = null
        servedAfter = null
        expectedPrecedingIds = emptyList()
        println("SMART: no eligible local plan candidates=${candidates.size}")
        null
    }

    /** The slot goes back to the head of the plan: the queue still ends where it was served from ([servedAfter]). */
    override suspend fun declined(id: TrackId): Unit = mutex.withLock {
        val slot = lastServed?.takeIf { it.value == id } ?: return@withLock
        lastServed = null
        planned.addFirst(slot)
    }

    /**
     * Not a recommendation, and never dressed as one: the longest-unheard track still available.
     *
     * The controller asks for this only after [choose] abstained, labels the row, and comes back
     * to [choose] at the very next transition — so this keeps a session alive while the index
     * warms up or a plan momentarily fails, instead of leaving the listener in silence.
     */
    override suspend fun continuation(
        current: TrackDescriptor,
        recentIds: List<TrackId>,
        candidates: List<TrackDescriptor>,
    ): TrackDescriptor? = mutex.withLock {
        val lastPlayedAtMs = runCatching { history.stats() }
            .getOrNull()
            ?.mapValues { (_, stats) -> stats.lastPlayedAtMs }
            .orEmpty()
        val chosen = smartContinuationTrack(
            candidates = candidates,
            lastPlayedAtMs = lastPlayedAtMs,
            avoidArtists = recentContinuationArtists.toSet(),
        ) ?: return@withLock null
        continuationArtistKey(chosen)?.let { artist ->
            recentContinuationArtists.addLast(artist)
            while (recentContinuationArtists.size > CONTINUATION_ARTIST_SPACING) {
                recentContinuationArtists.removeFirst()
            }
        }
        chosen
    }

    private companion object {
        /**
         * Tracks planned per chain. Matches the length the chain's weighting was tuned at: long
         * enough for seed gravity and the artist-spacing rules to matter, short enough that the plan
         * still reflects what the listener picked rather than where it drifted.
         */
        const val CHAIN_LENGTH = 12

        /** How many continuations must pass before the same artist may continue the queue again. */
        const val CONTINUATION_ARTIST_SPACING = 3
    }
}

/**
 * Picks the track that keeps SMART playing when the recommender cannot: the one the listener has
 * not heard, or heard longest ago, skipping [avoidArtists] so consecutive continuations do not
 * walk an album end to end.
 *
 * Deliberately deterministic — never random. Randomness here would be indistinguishable from the
 * shuffle SMART exists to replace, and a listener who reports "it played something odd" deserves
 * an answer that can be reproduced. Library order breaks ties, and the artist filter yields rather
 * than returning nothing when every remaining candidate shares one artist: silence is the worse
 * outcome. `null` means the pool really is empty, which ends the queue honestly.
 */
internal fun smartContinuationTrack(
    candidates: List<TrackDescriptor>,
    lastPlayedAtMs: Map<TrackId, Long>,
    avoidArtists: Set<String>,
): TrackDescriptor? {
    if (candidates.isEmpty()) return null
    // Stable sort: equally unheard candidates keep the order the library handed over.
    val ordered = candidates.sortedBy { track -> lastPlayedAtMs[track.id] ?: Long.MIN_VALUE }
    return ordered.firstOrNull { track ->
        continuationArtistKey(track)?.let { it !in avoidArtists } ?: true
    } ?: ordered.first()
}

/** Null for an unknown artist: those tracks share no artist and must not be spaced as if they did. */
private fun continuationArtistKey(track: TrackDescriptor): String? =
    track.artist?.trim()?.takeIf(String::isNotEmpty)?.lowercase()

/**
 * Plan positions for a SMART plan the app plays as an ordinary queue — a For You or Map journey —
 * numbered as [EngineNextTrackChooser] numbers its own: the first slot after the seed is 1, and a
 * slot the caller could not resolve to a track still takes its place in the count.
 */
internal fun smartPlanPositions(plan: List<TrackId>): Map<TrackId, Int> =
    plan.withIndex().associate { (index, id) -> id to index + 1 }

/** Projects the private append-only history log into SMART's model-only value type. */
internal suspend fun smartHistoryFor(
    history: ListeningHistory,
    current: TrackDescriptor,
    clock: () -> Long = ::epochMillis,
): List<SmartHistoryEvent> = withContext(Dispatchers.Default) {
    // This can project up to 10k persisted events. Queue top-up is launched by the playback
    // controller's main-thread scope, so doing the copy/map before the engine's own dispatcher is
    // entered made a track transition capable of consuming a UI frame on a large history log.
    val wall = clock()
    val observed = inTimeOrder(history.recentListens(SMART_HISTORY_LIMIT).asReversed(), wall).map { event ->
        val fraction = event.trackDurationMs
            ?.takeIf { it > 0 }
            ?.let { (event.playedMs.toDouble() / it).toFloat().coerceIn(0f, 1f) }
            ?: when {
                event.completed -> 1f
                event.skipped -> 0f
                else -> 0.5f
            }
        SmartHistoryEvent(
            trackId = event.trackId,
            startedAtMs = event.startedAtMs,
            playedFraction = fraction,
            completed = event.completed,
            skipped = event.skipped,
        )
    }
    // The history recorder emits only when playback leaves a track. Queue planning happens while
    // [current] is still playing, so add it as the latest positive intent explicitly.
    val now = maxOf(wall, (observed.lastOrNull()?.startedAtMs ?: Long.MIN_VALUE) + 1)
    observed + SmartHistoryEvent(
        trackId = current.id,
        startedAtMs = now,
        playedFraction = 1f,
        completed = true,
        skipped = false,
    )
}

/**
 * The log is in the order listens were written, which a phone clock that was wrong for a while, or a listen recovered
 * after a crash, leaves out of start order. The session evidence reads nothing from such a history, so one old entry
 * would switch it off for thousands of listens. A few listens dated after now are left out: sorted last, they would
 * pass for the present. When most of the log lies after now, it is the clock now that is wrong, and nothing is dropped.
 */
internal fun inTimeOrder(log: List<ListenEvent>, now: Long): List<ListenEvent> {
    if (log.size < 2 || (1 until log.size).all { log[it - 1].startedAtMs <= log[it].startedAtMs }) return log
    val past = log.filter { it.startedAtMs <= now }
    return (if (past.size * 2 > log.size) past else log).sortedBy { it.startedAtMs }
}

private const val SMART_HISTORY_LIMIT = 10_000
