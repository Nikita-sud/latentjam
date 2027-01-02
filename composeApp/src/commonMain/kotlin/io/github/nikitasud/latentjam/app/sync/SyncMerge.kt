/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app.sync

import io.github.nikitasud.latentjam.library.Playlist

/**
 * Takes over what [other], another device's published state, knows better, and returns how many of its songs that are
 * hearted or in a playlist are not on this device. What was decided about those is kept as well ([absentId]).
 */
internal fun SyncState.takeOver(other: SyncState, matcher: SongMatcher): Int {
    clock = maxOf(clock, other.clock)
    val absent = HashSet<String>()

    val hearts = HashMap<String, HeartMark>()
    for ((reference, mark) in other.hearts) {
        val fitting = fitting(other.songs[reference] ?: continue, matcher) { it in this.hearts }
        if (mark.on && !fitting.here) absent += reference
        for (song in fitting.meant(mark.on, { this.hearts[it]?.on == true }, { it in this.hearts })) {
            hearts[song] = hearts[song]?.let { presentHeart(it, mark) } ?: mark
        }
    }
    for ((song, mark) in hearts) this.hearts[song] = this.hearts[song]?.with(mark) ?: mark

    other.aliases.forEach { (one, two) -> join(one, two) }
    val met = joinTwins(other)
    // In a fixed order: two of the other's lists may be one here.
    for (uid in other.lists.keys.sorted()) {
        val theirs = other.lists.getValue(uid)
        val shared = shared(uid)
        val ours = lists[shared]
        val rows = HashMap<RowKey, RowMark>()
        for ((key, mark) in theirs.rows) {
            fun ours(song: String): RowMark? = ours?.rows?.get(RowKey(song, key.occurrence))
            val fitting = fitting(other.songs[key.song] ?: continue, matcher) { ours(it) != null }
            if (mark.present && !fitting.here) absent += key.song
            for (song in fitting.meant(mark.present, { ours(it)?.present == true }, { ours(it) != null })) {
                val here = RowKey(song, key.occurrence)
                rows[here] = rows[here]?.let { presentRow(it, mark) } ?: mark
            }
        }
        if (uid in met && ours != null) {
            // Until now these were two playlists: a song taken out of one of them was not taken out of the other.
            for ((key, mark) in rows.toList()) {
                val own = ours.rows[key] ?: continue
                if (own.present != mark.present) rows[key] = mark.copy(present = true, stamp = tick(0))
            }
        }
        val arriving = ListMark(
            theirs.createdAtMs, theirs.name, theirs.nameStamp, theirs.smart, theirs.smartStamp, theirs.deleted,
            theirs.deletedStamp, rows = rows,
        )
        val placeOf: (String) -> String = if (shared == uid) { place -> place } else SyncPlaces::joined
        if (ours != null) {
            ours.take(arriving, placeOf)
        } else {
            // Rows are put in through take, so a joined list's places are changed here too.
            val bare = ListMark(theirs.createdAtMs, theirs.name, theirs.nameStamp, theirs.smart, theirs.smartStamp, theirs.deleted, theirs.deletedStamp)
            bare.take(arriving, placeOf)
            lists[shared] = bare
        }
    }
    return absent.size
}

/**
 * A heart or a row taken away from a song that is shown is taken from its copies that are not shown as well: the listener
 * cannot do that, and the other devices, which may have one such song, would go on taking it for one. Only what was
 * decided later than [after] counts, while the copies were out of sight: one that is put out of sight, or whose card is
 * taken out, after another was removed keeps its own. True if anything changed.
 */
internal fun SyncState.settleAside(aside: Set<String>, after: Long): Boolean {
    var changed = false
    val matcher = SongMatcher(SongIndex(songs.asSequence().map { it.key to it.value }))
    val present = HashMap<String, LinkedHashMap<ListMark, MutableList<RowKey>>>()
    for (list in lists.values) for ((key, mark) in list.rows) {
        if (mark.present && key.song in aside) present.getOrPut(key.song, ::LinkedHashMap).getOrPut(list, ::ArrayList) += key
    }
    for (song in aside) {
        val inLists = present[song].orEmpty()
        val heart = hearts[song]?.takeIf { it.on }
        if (heart == null && inLists.isEmpty()) continue
        val shown = matcher.every(songs[song] ?: continue).filterNot(aside::contains)
        if (heart != null) {
            val marks = shown.mapNotNull(hearts::get)
            val off = marks.filter { !it.on }.maxOfOrNull { it.stamp }
            if (off != null && off > maxOf(after, heart.stamp) && marks.none { it.on }) {
                hearts[song] = HeartMark(false, off)
                changed = true
            }
        }
        for ((list, keys) in inLists) {
            for (key in keys) {
                val mark = list.rows.getValue(key)
                val marks = shown.mapNotNull { list.rows[RowKey(it, key.occurrence)] }
                val off = marks.filter { !it.present }.maxOfOrNull { it.stamp }
                if (off != null && off > maxOf(after, mark.stamp) && marks.none { it.present }) {
                    list.rows[key] = mark.copy(present = false, stamp = off)
                    changed = true
                }
            }
        }
    }
    return changed
}

/** The songs of this state one description fits, best first; [every] has those that are not shown too. */
private class Fitting(val songs: List<String>, val here: Boolean, private val every: List<String> = songs) {
    /**
     * Which of them a decision is about. "It is one" makes one of two copies one, the copy that is one already if there
     * is such. "It is none" is said of the song, and so of every copy about which something was decided.
     */
    fun meant(yes: Boolean, isOne: (String) -> Boolean, isKnown: (String) -> Boolean): List<String> {
        val first = songs.firstOrNull() ?: return emptyList()
        return if (yes) listOf(songs.firstOrNull(isOne) ?: first) else (songs + every).distinct().filter(isKnown).ifEmpty { listOf(first) }
    }
}

/**
 * A song that is not here is its old id only where [marked] says that something is decided under that already: a row the
 * listener cleaned out with its missing file does not come back to a playlist as a missing one.
 */
private fun SyncState.fitting(facts: SongFacts, matcher: SongMatcher, marked: (String) -> Boolean): Fitting {
    val here = matcher.matches(facts)
    if (here.isNotEmpty() || !facts.named) return Fitting(here, here = true, matcher.every(facts))
    val away = matcher.away(facts)
    val known = away.filter(marked).ifEmpty { away.filter(::isAbsentId).take(1) }
    if (known.isNotEmpty()) return Fitting(known, here = false)
    val id = absentId(facts)
    songs[id] = facts
    matcher.addAway(id, facts)
    return Fitting(listOf(id), here = false)
}

/**
 * Two devices that each had a "Gym" before they met have one afterwards. Only where neither knows the other's: two
 * playlists of one name that one device holds are two on purpose. And only ones never deleted, or an old deletion would
 * take the newcomer's playlist with it, also one that is outlived by a song its deleter had not seen. Returns those of [other]'s that were joined just now.
 */
private fun SyncState.joinTwins(other: SyncState): Set<String> {
    val theirs = other.lists.keys.mapTo(HashSet()) { shared(it) }
    val joined = HashSet<String>()
    val met = HashSet<String>()
    for (uid in other.lists.keys.sorted()) {
        val list = other.lists.getValue(uid)
        if (shared(uid) != uid || uid in lists || list.deleted) continue
        val name = songName(list.name) ?: continue
        val twin = lists.entries
            .filter { it.key !in theirs && it.key !in joined && !it.value.deleted && songName(it.value.name) == name }
            .minByOrNull { it.key }?.key ?: continue
        join(uid, twin)
        joined += shared(uid)
        met += uid
    }
    return met
}

/**
 * The favourites with every decision of this state, [current] being the store's, newest first. Those that are there
 * keep their order; one from another device goes where its moment puts it. The songs [moved] go by another id now.
 */
internal fun SyncState.heartsFor(current: List<String>, moved: Set<String> = emptySet()): List<String> {
    val here = current.toHashSet()
    val staying = current.filter { it !in moved && hearts[it]?.on != false }
    val arriving = hearts.entries.filter { it.value.on && it.key !in here && !isAbsentId(it.key) }
        .sortedWith(compareByDescending<Map.Entry<String, HeartMark>> { it.value.stamp }.thenBy { it.key })
    if (arriving.isEmpty()) return if (staying.size == current.size) current else staying
    val result = ArrayList<String>(staying.size + arriving.size)
    var next = 0
    for (song in staying) {
        val stamp = hearts[song]?.stamp ?: 0
        while (next < arriving.size && arriving[next].value.stamp > stamp) result += arriving[next++].key
        result += song
    }
    while (next < arriving.size) result += arriving[next++].key
    return result
}

/**
 * The playlists with every decision of this state, [current] being the store's. Covers and the order of playlists are
 * this device's own; playlists from other devices come first, as new ones do. A playlist this state does not know is
 * left alone, unless it is one of two that were joined.
 */
internal fun SyncState.playlistsFor(current: List<Playlist>): List<Playlist> {
    val ids = current.mapTo(HashSet()) { it.id }
    val byLocalId = HashMap<String, ListMark>()
    val arriving = ArrayList<Playlist>()
    for (uid in lists.keys.sorted()) {
        val list = lists.getValue(uid)
        if (list.aliveHere && (list.localId == null || list.localId !in ids)) {
            var id = list.localId ?: uid
            while (id in ids) id += "-s"
            ids += id
            list.localId = id
            arriving += filled(Playlist(id = id, name = list.name, createdAtMs = list.createdAtMs), list)
        }
        list.localId?.let { byLocalId[it] = list }
    }
    val result = arriving.sortedWith(compareByDescending<Playlist> { it.createdAtMs }.thenBy { it.id }) + current.mapNotNull { playlist ->
        val list = byLocalId[playlist.id]
        when {
            list == null -> playlist.takeIf { it.id !in retired }
            !list.aliveHere -> null
            else -> filled(playlist, list)
        }
    }
    return if (result == current) current else result
}

private fun SyncState.filled(playlist: Playlist, list: ListMark): Playlist {
    val rows = rowsOf(list).filterNot { isAbsentId(it.song) }
    val added = rows.sortedWith(compareBy<RowKey> { list.rows.getValue(it).stamp }.thenBy { list.rows.getValue(it).place })
    return playlist.copy(
        name = list.name,
        includeInSmart = list.smart,
        trackIds = rows.map { it.song },
        addedTrackIds = added.map { it.song },
    )
}
