/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app.sync

import io.github.nikitasud.latentjam.history.ListenEvent
import io.github.nikitasud.latentjam.history.isImported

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
