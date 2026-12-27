/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.history

import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.coroutines.coroutineContext
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import org.koin.core.module.Module

/**
 * The device's listening record: fuel for the For You page and the future
 * personalized predictor. It leaves the device only in what the listener asks for: a backup file, or the
 * folder they chose for sync between their devices.
 */
public interface ListeningHistory {

    /** Appends one finished listening session. */
    public suspend fun record(event: ListenEvent)

    /** Per-track aggregates over the whole log. */
    public suspend fun stats(): Map<TrackId, TrackStats>

    /** The most recent [limit] events, newest first. */
    public suspend fun recentEvents(limit: Int): List<ListenEvent>

    /**
     * Complete local log, oldest first.
     *
     * Statistics needs an honest all-time view and streaks must not silently lose the oldest
     * portion of a long-lived log. The default keeps third-party/test implementations compatible;
     * [DefaultListeningHistory] overrides it to copy its already-loaded list directly rather than
     * requesting an artificial, unbounded "recent" count.
     */
    public suspend fun allEvents(): List<ListenEvent> =
        recentEvents(Int.MAX_VALUE).asReversed()

    /**
     * When listening began: the earliest start at or after
     * [ListeningNormalization.PLAUSIBLE_START_MS] (for an imported listen,
     * [ListeningNormalization.PLAUSIBLE_IMPORT_START_MS]), or null when no listen has one. [recentEvents]
     * cannot say, since a heavy listener fills any fixed count within weeks.
     */
    public suspend fun firstListenAtMs(): Long? =
        allEvents().firstPlausibleStartMs()

    /**
     * Replaces the complete local log with [events], ordered oldest first.
     *
     * This is intentionally a bulk operation for local backup restore: implementations can write
     * one coherent snapshot instead of exposing a half-restored history after a failed append.
     */
    public suspend fun replace(events: List<ListenEvent>)

    /**
     * Folds [imported] into the log and persists the result as one indivisible update.
     *
     * A merge is a read-modify-write, and a pair of [recentEvents]/[allEvents] followed by a later
     * [replace] cannot make it safe: a listen recorded between that read and that write is
     * overwritten by the replacement built from the older read. Local backup restore runs while
     * playback keeps recording behind the settings screen, so the window is real. Here [combine] is
     * handed the log as it is at that moment, and the list it returns is written back before any
     * other [record] can run.
     *
     * [combine] receives the current log and [imported], both ordered oldest first, and returns the
     * replacement log in that same order. Implementations call it while holding their own lock, so
     * it has to be a pure, quick transformation: it must not suspend, and it must not call back into
     * this history (a mutex-backed implementation would deadlock).
     *
     * When [combine] returns the very list it was handed, nothing changed and the store is not
     * rewritten.
     *
     * The replacement must not exceed [maxEvents]. An implementation rejects a larger result with
     * [IllegalArgumentException] before touching the store, so the log keeps its previous content
     * rather than silently losing its oldest part.
     *
     * Cancellation is never turned into a merge result. A merge that is already cancelled when it
     * starts changes nothing, and an implementation that owns its store finishes persisting and
     * republishing as one step, so a cancellation arriving during the write still raises
     * `CancellationException` to its caller — once the store and the in-memory log hold the same,
     * fully merged list again.
     *
     * The default implementation delegates to [allEvents] and [replace] and therefore cannot make
     * the read and the write indivisible; it exists so third-party and test implementations stay
     * source-compatible, while [DefaultListeningHistory] overrides it with a single locked update.
     *
     * @return the number of events the log holds after the merge.
     */
    public suspend fun merge(
        imported: List<ListenEvent>,
        maxEvents: Int,
        combine: (existing: List<ListenEvent>, imported: List<ListenEvent>) -> List<ListenEvent>,
    ): Int {
        val merged = combine(allEvents(), imported).toList()
        require(merged.size <= maxEvents) {
            "Merged listening history holds ${merged.size} events, more than the $maxEvents allowed"
        }
        replace(merged)
        return merged.size
    }

    /** Removes the complete local listening history. */
    public suspend fun clear()
}

/**
 * Gives every listen of the tracks [from] to the track [to], and says how many it moved: what merging duplicate
 * copies of one recording does with the listens of the copies that go (issue #40). Each listen keeps its place in
 * the log, its time and its length; only its track changes, so the kept copy's counts become the sum of the
 * copies' and a backup made afterwards holds the listens under the kept copy.
 *
 * One indivisible update ([ListeningHistory.merge]): a listen recorded meanwhile is neither lost nor moved twice.
 * Repeating it moves nothing, so a merge taken up again after an interruption is safe, and a log with no such
 * listen is not written at all. No listen is added, so the log's length is never a reason to refuse.
 */
public suspend fun ListeningHistory.moveListens(from: Set<TrackId>, to: TrackId): Int {
    val leaving = from - to
    if (leaving.isEmpty()) return 0
    var moved = 0
    merge(imported = emptyList(), maxEvents = Int.MAX_VALUE) { existing, _ ->
        // Counted afresh on every call: an implementation may run this more than once.
        moved = existing.count { it.trackId in leaving }
        if (moved == 0) existing else existing.map { if (it.trackId in leaving) it.copy(trackId = to) else it }
    }
    return moved
}

/**
 * The most recent [limit] log lines as listens, newest first: [ListeningHistory.recentEvents] with a
 * playback that was paused and resumed across a trip to the background read as the one listen it was
 * ([ListeningNormalization.joinResumed]). What SMART and For You read; a backup takes the lines as written.
 */
public suspend fun ListeningHistory.recentListens(limit: Int): List<ListenEvent> =
    ListeningNormalization.joinResumed(recentEvents(limit).asReversed()).asReversed()

/**
 * Append-only line store behind [ListeningHistory] — file-backed on Android,
 * private persistent storage on iOS. Called only under the history's own mutex.
 */
public interface HistoryStore {
    public suspend fun append(line: String)
    public suspend fun readAll(): List<String>

    /** Hands every line to [consume] in order; a file store reads them one at a time, not all first. */
    public suspend fun readEach(consume: (String) -> Unit) {
        readAll().forEach(consume)
    }
    public suspend fun replaceAll(lines: List<String>) {
        clear()
        lines.forEach { append(it) }
    }
    public suspend fun clear()
}

/**
 * Default [ListeningHistory]: loads the log once, keeps events in memory,
 * appends write-through. Corrupt lines are skipped on load, never fatal.
 *
 * A rewrite of the log ([replace], [merge]) loses nothing this build merely does not understand. A line it cannot
 * read is written back as it was, before every listen: the log is read oldest first, so there it cannot pass for the
 * latest listen to a build that does read it. A listen read from a later format's line is written back as that line,
 * its unknown fields included, for as long as the listen itself stays. Only [clear] removes such lines.
 *
 * A few thousand events a year at ~60 bytes each keeps this trivially small;
 * a queryable store can replace [HistoryStore] behind the same port later.
 */
public class DefaultListeningHistory(
    private val store: HistoryStore,
) : ListeningHistory {

    private val mutex = Mutex()
    private var loaded = false
    private var events = ArrayList<ListenEvent>()
    /**
     * Updated with [events] under the same mutex so repeated For You/Search/playlist reads do not
     * replay the complete append-only log on their caller's dispatcher. A returned [stats] map is
     * still copied, so callers never observe later records mutating an older snapshot.
     */
    private var aggregates = ListenCounts()

    /** The lines that are no listen to this build, in log order; none in the usual log. */
    private var unread: List<String> = emptyList()

    /** The listens read from a later format's line, with that line; none in the usual log. */
    private var later: List<LaterLine> = emptyList()

    override suspend fun record(event: ListenEvent): Unit = mutex.withLock {
        ensureLoaded()
        // Publish only after the append succeeds. Otherwise stats in this process include a
        // session that silently disappears at the next launch.
        store.append(event.serialize())
        events += event
        aggregates.add(event)
    }

    override suspend fun stats(): Map<TrackId, TrackStats> = mutex.withLock {
        ensureLoaded()
        aggregates.stats.toMap()
    }

    override suspend fun recentEvents(limit: Int): List<ListenEvent> = mutex.withLock {
        ensureLoaded()
        events.takeLast(limit.coerceAtLeast(0)).reversed()
    }

    override suspend fun allEvents(): List<ListenEvent> = mutex.withLock {
        ensureLoaded()
        events.toList()
    }

    override suspend fun firstListenAtMs(): Long? = mutex.withLock {
        ensureLoaded()
        // A scan rather than first(): restores and merges may leave the log out of start order.
        events.firstPlausibleStartMs()
    }

    override suspend fun replace(events: List<ListenEvent>): Unit = mutex.withLock {
        ensureLoaded()
        writeAll(events.toList())
    }

    override suspend fun merge(
        imported: List<ListenEvent>,
        maxEvents: Int,
        combine: (existing: List<ListenEvent>, imported: List<ListenEvent>) -> List<ListenEvent>,
    ): Int {
        // Read here rather than inside the locked section: cancellation has to be observable there
        // without a suspension point, because an already loaded log has none before the write.
        val caller = coroutineContext
        return mutex.withLock {
            // A cancelled caller must not commit anything.
            caller.ensureActive()
            ensureLoaded()
            // combine runs here, while the lock is held, so the log it reads is the log writeAll
            // persists: a record() issued meanwhile waits for the lock instead of being overwritten
            // by a replacement computed from a log that no longer exists.
            val current = events.toList()
            val combined = combine(current, imported)
            // Handing back the very list it was given means nothing changed: rewriting the whole log
            // would cost a full write, and a log already past maxEvents (later plays are never
            // refused) would turn a no-op into a failure.
            if (combined === current) return@withLock current.size
            val merged = combined.toList()
            require(merged.size <= maxEvents) {
                "Merged listening history holds ${merged.size} events, more than the $maxEvents allowed"
            }
            // Persisting and republishing are one step. A cancellation arriving in the middle must
            // not leave the store merged while this process keeps serving the previous log — the
            // next merge would fold from that stale list and drop what the store already holds. The
            // write is therefore not abandoned half-way; ensureActive below still reports the
            // cancellation once the log is coherent again.
            withContext(NonCancellable) { writeAll(merged) }
            caller.ensureActive()
            merged.size
        }
    }

    override suspend fun clear(): Unit = mutex.withLock {
        ensureLoaded()
        // Deleting and forgetting are one step. The store deletes on another dispatcher, and a cancellation
        // delivered on the way back (the listener left the screen) would otherwise leave the deleted log in
        // memory: statistics and SMART would go on reading the history that was just cleared.
        withContext(NonCancellable) {
            store.clear()
            events.clear()
            aggregates = ListenCounts()
            unread = emptyList()
            later = emptyList()
        }
    }

    /**
     * Publishes [replacement] to the store and then to memory. Called with [mutex] held, and it
     * touches memory only after the store accepted the whole replacement: a failed write leaves the
     * previous log readable rather than a half-restored one.
     */
    private suspend fun writeAll(replacement: List<ListenEvent>) {
        // Everything memory will hold is built before the write and only swapped in after it: once
        // the store holds the replacement, an allocation failing half-way must not leave this
        // process serving an empty log beside a merged file (the next merge would fold from it).
        val nextEvents = ArrayList(replacement)
        val nextAggregates = ListenCounts()
        nextEvents.forEach(nextAggregates::add)
        // Lines are serialized as the store asks for them. An imported log runs to hundreds of
        // thousands of events, and a list of every line beside the events was the largest
        // allocation of the write on small heaps.
        val keptLines = laterLinesOf(nextEvents)
        val nextLater = keptLines.map { (index, line) -> LaterLine(nextEvents[index], line) }
        store.replaceAll(SerializedLines(unread, nextEvents, keptLines))
        events = nextEvents
        aggregates = nextAggregates
        later = nextLater
    }

    /**
     * Which listens of [replacement], by index, are written as the [later] line they were read from: a listen equal
     * to it first, then one that differs in the track alone (a merge of duplicates), whose line gets the new track.
     * A line stands for one listen at most.
     */
    private fun laterLinesOf(replacement: List<ListenEvent>): Map<Int, String> {
        if (later.isEmpty()) return emptyMap()
        val waiting = HashMap<ListenEvent, ArrayDeque<LaterLine>>()
        later.forEach { waiting.getOrPut(it.event) { ArrayDeque() }.addLast(it) }
        val kept = LinkedHashMap<Int, String>()
        replacement.forEachIndexed { index, event ->
            waiting[event]?.removeFirstOrNull()?.let { kept[index] = it.line }
        }
        val anyTrack = TrackId("")
        val moved = HashMap<ListenEvent, ArrayDeque<LaterLine>>()
        waiting.values.forEach { left ->
            left.forEach { moved.getOrPut(it.event.copy(trackId = anyTrack)) { ArrayDeque() }.addLast(it) }
        }
        if (moved.isEmpty()) return kept
        replacement.forEachIndexed { index, event ->
            if (index in kept) return@forEachIndexed
            moved[event.copy(trackId = anyTrack)]?.removeFirstOrNull()?.let {
                kept[index] = ListenEvent.lineWithTrack(it.line, event.trackId)
            }
        }
        return kept
    }

    private suspend fun ensureLoaded() {
        if (loaded) return
        // Off the caller: the first stats()/For You request commonly comes from a Main
        // LaunchedEffect, and parsing plus folding a long-lived history there is avoidable launch
        // jank. Lines are parsed as they are read rather than all held first, and each song's id
        // is kept once: after a ListenBrainz import the log runs to hundreds of thousands of
        // listens, and a list of every line beside one id string per event did not fit a small
        // heap at the next launch.
        val restored = withContext(Dispatchers.Default) {
            val parsed = ArrayList<ListenEvent>()
            val folded = ListenCounts()
            val ids = HashMap<String, TrackId>()
            val others = ArrayList<String>()
            val laterLines = ArrayList<LaterLine>()
            store.readEach { line ->
                val event = ListenEvent.parse(line)
                if (event == null) {
                    if (line.isNotBlank()) others += line
                    return@readEach
                }
                val shared = ids.getOrPut(event.trackId.value) { event.trackId }
                val kept = if (shared.value === event.trackId.value) event else event.copy(trackId = shared)
                parsed += kept
                folded.add(kept)
                if (ListenEvent.isLaterFormat(line)) laterLines += LaterLine(kept, line)
            }
            RestoredHistory(parsed, folded, others, laterLines)
        }
        // Adopted, not copied in: nothing may allocate between publishing the events and marking the
        // log loaded, or a failure there would leave them published and the next call add them again.
        events = restored.events
        aggregates = restored.aggregates
        unread = restored.unread
        later = restored.later
        loaded = true
    }

    private class RestoredHistory(
        val events: ArrayList<ListenEvent>,
        val aggregates: ListenCounts,
        val unread: List<String>,
        val later: List<LaterLine>,
    )
}

/** A listen read from a [line] of a format later than this build's, and that line, unknown fields and all. */
private class LaterLine(val event: ListenEvent, val line: String)

/**
 * Per-track counters over the log, fed one line at a time in log order.
 *
 * A playback paused while the app went to the background is two lines (see
 * [ListeningNormalization.joinResumed]). Counted line by line it was two plays, and a skip besides
 * when the pause came within 30 seconds, so the resumed line is folded into the listen it continues:
 * it adds its listening time, and the listen is a skip or a completion as the two halves together are.
 * The log itself keeps both lines.
 */
private class ListenCounts {
    val stats = mutableMapOf<TrackId, TrackStats>()

    /** The listen the last line belongs to (both halves joined), and where it ended. */
    private var last: ListenEvent? = null
    private var lastEnd = Long.MIN_VALUE

    fun add(event: ListenEvent) {
        val previous = last
        val counted = previous?.let { stats[it.trackId] }
        if (previous != null && counted != null && ListeningNormalization.resumes(previous, lastEnd, event)) {
            val whole = ListeningNormalization.join(previous, event)
            // A skip can only stop being one: the halves together heard more, and may have reached the end.
            val noLongerSkipped = previous.skipped && !whole.skipped
            stats[previous.trackId] = counted.copy(
                completions = counted.completions + if (whole.completed && !previous.completed) 1 else 0,
                skips = counted.skips - if (noLongerSkipped) 1 else 0,
                totalPlayedMs = saturatingDurationAdd(counted.totalPlayedMs, (event.listenedMs ?: 0).coerceAtLeast(0)),
                listens = counted.listens + if (noLongerSkipped) 1 else 0,
                // Last played when it was last heard: at the resumed half, not hours earlier at the pause.
                lastPlayedAtMs = maxOf(counted.lastPlayedAtMs, event.startedAtMs),
                lastListenedAtMs = if (whole.skipped) {
                    counted.lastListenedAtMs
                } else {
                    maxOf(counted.lastListenedAtMs, event.startedAtMs)
                },
            )
            last = whole
            lastEnd = ListeningNormalization.resumedEnd(event)
            return
        }
        stats.aggregate(event)
        last = event
        lastEnd = ListeningNormalization.listenEnd(event)
    }
}

/**
 * The store lines of [events], serialized on access rather than all at once: [first] before them all, and for an
 * event whose index is in [kept] the line given there.
 */
private class SerializedLines(
    private val first: List<String>,
    private val events: List<ListenEvent>,
    private val kept: Map<Int, String>,
) : AbstractList<String>() {
    override val size: Int get() = first.size + events.size
    override fun get(index: Int): String {
        if (index < first.size) return first[index]
        val event = index - first.size
        return (if (kept.isEmpty()) null else kept[event]) ?: events[event].serialize()
    }
}

private fun MutableMap<TrackId, TrackStats>.aggregate(event: ListenEvent) {
    val previous = this[event.trackId]
    this[event.trackId] = TrackStats(
        plays = (previous?.plays ?: 0) + 1,
        completions = (previous?.completions ?: 0) + if (event.completed) 1 else 0,
        skips = (previous?.skips ?: 0) + if (event.skipped) 1 else 0,
        totalPlayedMs = saturatingDurationAdd(
            previous?.totalPlayedMs ?: 0,
            event.effectiveListenedMs.coerceAtLeast(0),
        ),
        lastPlayedAtMs = maxOf(previous?.lastPlayedAtMs ?: 0, event.startedAtMs),
        listens = (previous?.listens ?: 0) + if (event.skipped) 0 else 1,
        lastListenedAtMs = if (event.skipped) {
            previous?.lastListenedAtMs ?: 0
        } else {
            maxOf(previous?.lastListenedAtMs ?: 0, event.startedAtMs)
        },
    )
}

/** Koin bindings for [ListeningHistory] on this platform. */
public expect fun listeningHistoryModule(): Module

/** Wall-clock epoch milliseconds (no kotlinx-datetime dependency needed yet). */
public expect fun epochMillis(): Long

private fun List<ListenEvent>.firstPlausibleStartMs(): Long? {
    var first = Long.MAX_VALUE
    for (event in this) {
        val start = event.startedAtMs
        if (start < first && ListeningNormalization.marksLogStart(event)) first = start
    }
    return first.takeIf { it != Long.MAX_VALUE }
}
