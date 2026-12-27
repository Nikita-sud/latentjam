/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app.sync

import io.github.nikitasud.latentjam.app.ListenBrainzImporter
import io.github.nikitasud.latentjam.history.ListenEvent
import io.github.nikitasud.latentjam.history.isImported
import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.math.abs

/**
 * One number for one listen, the same on every device it gets to. Its track is not in it: ids differ between devices,
 * and one may count it for another copy of the song. Nor is what an older backup does not carry (where the track was
 * picked). A listen imported from ListenBrainz or Last.fm on two devices is one too, though each gave it the length of
 * its own file: it is told by its second and by the song's title and artist.
 */
internal fun listenKey(event: ListenEvent, facts: SongFacts?): Long {
    var key = mixed(0, event.startedAtMs)
    if (event.isImported) {
        key = mixed(key, songName(facts?.title).orEmpty())
        return mixed(key, songName(facts?.artist).orEmpty())
    }
    key = mixed(key, event.playedMs)
    key = mixed(key, event.listenedMs ?: -1)
    key = mixed(key, event.trackDurationMs ?: -1)
    return mixed(key, (if (event.completed) 2L else 0L) + (if (event.skipped) 1L else 0L))
}

/** Adds [value] to the running [key] so that every bit of either changes about half of the result's (SplitMix64). */
private fun mixed(key: Long, value: Long): Long {
    var z = key * 31 + value - 0x61c8864680b583ebL
    z = (z xor (z ushr 30)) * -0x40a7b892e31b1a47L
    z = (z xor (z ushr 27)) * -0x6b2fb644ecceee15L
    return z xor (z ushr 31)
}

private fun mixed(key: Long, text: String): Long = text.fold(mixed(key, text.length.toLong())) { sum, char -> mixed(sum, char.code.toLong()) }

/** The month [atMs] is in by universal time, as `2026-12`: the same on every device wherever it is. */
internal fun syncMonth(atMs: Long): String {
    // Days to a civil date, counted from 1 March so that the leap day is the year's last (H. Hinnant's method).
    val days = atMs.floorDiv(86_400_000L) + 719_468
    val era = days.floorDiv(146_097L)
    val dayOfEra = days - era * 146_097
    val yearOfEra = (dayOfEra - dayOfEra / 1_460 + dayOfEra / 36_524 - dayOfEra / 146_096) / 365
    val dayOfYear = dayOfEra - (365 * yearOfEra + yearOfEra / 4 - yearOfEra / 100)
    val shifted = (5 * dayOfYear + 2) / 153
    val month = if (shifted < 10) shifted + 3 else shifted - 9
    val year = yearOfEra + era * 400 + if (month <= 2) 1 else 0
    return year.toString().padStart(4, '0') + "-" + month.toString().padStart(2, '0')
}

/** Changes when a month's listens change; cheap enough for the whole log. Not the hash other devices compare. */
internal fun monthMarks(events: List<ListenEvent>, factsOf: (String) -> SongFacts?): Map<String, Long> {
    val marks = HashMap<String, Long>()
    val songs = HashMap<String, Long>()
    var month = ""
    var from = 0L
    var until = 0L
    for (event in events) {
        // Most listens are of the month of the one before: the calendar is asked once a day at most.
        if (event.startedAtMs !in from until until) {
            month = syncMonth(event.startedAtMs)
            from = event.startedAtMs.floorDiv(86_400_000L) * 86_400_000L
            until = from + 86_400_000L
        }
        val id = event.trackId.value
        val song = songs.getOrPut(id) {
            factsOf(id)?.takeIf { it.named }?.let { mixed(mixed(mixed(it.durationMs ?: -1, it.title.orEmpty()), it.artist.orEmpty()), it.album.orEmpty()) } ?: 0L
        }
        if (song == 0L) continue
        marks[month] = (marks[month] ?: 0L) + mixed(listenKey(event, null), song)
    }
    return marks
}

/** The lines of one month's file: its songs, then its listens in the log's order. Those of unnamed songs are left out. */
internal fun monthLines(month: List<ListenEvent>, factsOf: (String) -> SongFacts?): Sequence<String> {
    val references = LinkedHashMap<String, String>()
    for (event in month) {
        val id = event.trackId.value
        if (id !in references && factsOf(id)?.named == true) references[id] = "r${references.size}"
    }
    return sequence {
        references.keys.forEachIndexed { index, id -> yield(SyncFormat.song(index, factsOf(id)!!)) }
        for (event in month) references[event.trackId.value]?.let { yield(SyncFormat.listen(it, event)) }
    }
}

/**
 * [arriving], in order of their starts, put into the log [existing]. The log is in the order listens ended and stays
 * so: each new one goes before the first that started later.
 */
internal fun withListens(existing: List<ListenEvent>, arriving: List<ListenEvent>): List<ListenEvent> {
    if (arriving.isEmpty()) return existing
    val sorted = arriving.sortedBy { it.startedAtMs }
    val result = ArrayList<ListenEvent>(existing.size + sorted.size)
    var next = 0
    for (event in existing) {
        while (next < sorted.size && sorted[next].startedAtMs < event.startedAtMs) result += sorted[next++]
        result += event
    }
    while (next < sorted.size) result += sorted[next++]
    return result
}

/**
 * Finds listens that two devices hold in two forms: heard in LatentJam on one and imported on the other, which got it
 * from a scrobbler, or imported from ListenBrainz here and from Last.fm, cut to the minute, there. The rule is the
 * importer's ([ListenBrainzImporter]), which sees to it within one device: of an imported listen and one heard in the
 * app within two minutes the latter stays, and of two imported ones that are too close to be two plays the more exact,
 * then the earlier. Every device comes to the same choice.
 *
 * Listens that stand side by side on one device are not compared: what it holds, it holds for a reason (a repeat of a
 * short song, cut to the minute).
 *
 * [existing] is the log, which this does not change: [takeDropped] says what is to go from it.
 */
internal class ListenTwins(
    existing: List<ListenEvent>,
    private val factsOf: (String) -> SongFacts?,
    private val durationOf: (TrackId) -> Long?,
) {
    /** What this device holds, each list in the order of starts: the log, then what each file brought. */
    private val held by lazy { arrayListOf(existing.sortedBy { it.startedAtMs }) }
    private val gone = HashSet<ListenEvent>()

    /** The song of a track: copies of one name are one, as for the importer. */
    private val songs = HashMap<TrackId, String>()
    private fun songOf(track: TrackId): String = songs.getOrPut(track) {
        val facts = factsOf(track.value)
        val title = songName(facts?.title) ?: return@getOrPut "\u0000" + track.value
        title + "\u0000" + songName(facts?.artist).orEmpty()
    }

    private var untold = HashSet<ListenEvent>()

    private class Candidate(val event: ListenEvent, val held: Boolean) {
        val twins = ArrayList<Candidate>(1)
        var stays = false
    }

    /**
     * Those of a file's new listens [arriving] that are no other form of one held here. [shared] are the keys of the
     * file's listens that are here already.
     */
    fun among(arriving: List<ListenEvent>, shared: Set<Long>): List<ListenEvent> {
        if (arriving.isEmpty()) return arriving
        val mine = HashMap<ListenEvent, Candidate>()
        val theirs = arrayOfNulls<Candidate>(arriving.size)
        arriving.forEachIndexed { index, event ->
            for (list in held) forEachNear(list, event) { other ->
                if (other in gone || listenKey(other, factsOf(other.trackId.value)) in shared) return@forEachNear
                val here = mine.getOrPut(other) { Candidate(other, held = true) }
                val there = theirs[index] ?: Candidate(event, held = false).also { theirs[index] = it }
                here.twins += there
                there.twins += here
            }
        }
        // The one that stays comes before those that go for it; of two equal ones this device's.
        (theirs.filterNotNull() + mine.values)
            .sortedWith(compareBy({ rank(it.event) }, { it.event.startedAtMs }, { !it.held }))
            .forEach { candidate -> candidate.stays = candidate.twins.none { it.stays } }
        mine.values.forEach { if (!it.stays && gone.add(it.event)) untold += it.event }
        return arriving.filterIndexed { index, _ -> theirs[index]?.stays != false }
            .also { alone -> if (alone.isNotEmpty()) held += alone.sortedBy { it.startedAtMs } }
    }

    /** The listens of the log, with what [among] let in, that are to be taken out since this was asked last. */
    fun takeDropped(): Set<ListenEvent> = untold.also { if (it.isNotEmpty()) untold = HashSet() }

    private fun rank(event: ListenEvent): Int = if (!event.isImported) 0 else if (event.startedAtMs % 60_000 != 0L) 1 else 2

    private inline fun forEachNear(list: List<ListenEvent>, event: ListenEvent, action: (ListenEvent) -> Unit) {
        val from = event.startedAtMs - ListenBrainzImporter.IN_APP_WINDOW_MS
        val until = event.startedAtMs + ListenBrainzImporter.IN_APP_WINDOW_MS
        if (list.isEmpty() || list.last().startedAtMs < from || list.first().startedAtMs > until) return
        var low = 0
        var high = list.size
        while (low < high) {
            val middle = (low + high) ushr 1
            if (list[middle].startedAtMs < from) low = middle + 1 else high = middle
        }
        while (low < list.size && list[low].startedAtMs <= until) {
            val other = list[low++]
            if (areOne(other, event) && (other.trackId == event.trackId || songOf(other.trackId) == songOf(event.trackId))) action(other)
        }
    }

    private fun areOne(one: ListenEvent, other: ListenEvent): Boolean = when {
        one.isImported && other.isImported ->
            abs(one.startedAtMs - other.startedAtMs) <= ListenBrainzImporter.doubleScrobbleWindow(durationOf(one.trackId))
        else -> one.isImported || other.isImported
    }
}
