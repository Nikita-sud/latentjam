/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app.sync

import io.github.nikitasud.latentjam.library.Playlist

/** Whether a song is a favourite, and when that was last decided. */
internal data class HeartMark(val on: Boolean, val stamp: Long) {
    /** The later decision; of two at one moment, the heart. */
    fun with(other: HeartMark): HeartMark =
        if (other.stamp > stamp || (other.stamp == stamp && other.on)) other else this
}

/** The [occurrence]-th row (from 1) of one song in a playlist; a playlist may hold a song twice. */
internal data class RowKey(val song: String, val occurrence: Int)

/**
 * A playlist row: whether it is there and where. The two are decided apart: a row that one device moves and another
 * removes is removed. [stamp] also gives the order in which rows were added.
 */
internal data class RowMark(val present: Boolean, val stamp: Long, val place: String, val placeStamp: Long) {
    fun with(other: RowMark): RowMark {
        val here = if (other.stamp > stamp || (other.stamp == stamp && other.present)) other else this
        val there = if (other.placeStamp > placeStamp || (other.placeStamp == placeStamp && other.place > place)) other else this
        return RowMark(here.present, here.stamp, there.place, there.placeStamp)
    }
}

/** A playlist as all devices share it. [localId] is its id in this device's store, once it is there. */
internal class ListMark(
    var createdAtMs: Long,
    var name: String,
    var nameStamp: Long,
    var smart: Boolean = false,
    var smartStamp: Long = 0,
    var deleted: Boolean = false,
    var deletedStamp: Long = 0,
    var localId: String? = null,
    val rows: HashMap<RowKey, RowMark> = HashMap(),
) {
    /** A deleted playlist with a row its deleter had not seen is still there, with those rows. */
    val alive: Boolean get() = !deleted || rows.values.any { it.present }

    /** [alive], and not deleted with only songs left that this device does not have: here it would stand empty. */
    val aliveHere: Boolean get() = !deleted || rows.any { (key, mark) -> mark.present && !isAbsentId(key.song) }

    fun take(other: ListMark, placeOf: (String) -> String = { it }) {
        createdAtMs = minOf(createdAtMs, other.createdAtMs)
        if (other.nameStamp > nameStamp || (other.nameStamp == nameStamp && other.name > name)) {
            name = other.name
            nameStamp = other.nameStamp
        }
        if (other.smartStamp > smartStamp || (other.smartStamp == smartStamp && other.smart)) {
            smart = other.smart
            smartStamp = other.smartStamp
        }
        if (other.deletedStamp > deletedStamp || (other.deletedStamp == deletedStamp && !other.deleted)) {
            deleted = other.deleted
            deletedStamp = other.deletedStamp
        }
        other.rows.forEach { (key, mark) -> takeRow(key, mark.copy(place = placeOf(mark.place))) }
    }

    fun takeRow(key: RowKey, mark: RowMark) {
        rows[key] = rows[key]?.with(mark) ?: mark
    }
}

/** What the app's stores held at one moment; of a playlist only its id, name, SMART flag and rows count. */
internal class StoreView(val hearts: List<String>, val playlists: List<Playlist>) {
    val playlistById: Map<String, Playlist> by lazy { playlists.associateBy { it.id } }
}

/**
 * The favourites and playlists of one listener with the moment of every decision, so that two of these can be merged
 * in any order, any number of times, with one result. A device's own is kept in its private files with songs named by
 * this device's ids; the one it publishes, and those it reads, name them by references of that file.
 *
 * Decisions are never dropped: a removed heart stays as "removed at", or a device that was away would bring it back.
 */
internal class SyncState(var deviceId: String) {
    /** The latest moment seen on any device. A new decision is always later, also where a clock is behind. */
    var clock: Long = 0

    /** Nothing was compared with the stores yet. */
    var first: Boolean = true

    /** When the stores were last compared, by this device's clock. */
    var comparedAtMs: Long = 0

    val songs: HashMap<String, SongFacts> = HashMap()
    val hearts: HashMap<String, HeartMark> = HashMap()
    val lists: HashMap<String, ListMark> = HashMap()

    /** A joined playlist's shared id to the id it goes by now, always the smaller one. */
    val aliases: HashMap<String, String> = HashMap()

    /** Store ids of playlists whose rows went to another one when the two were joined; they are to leave the store. */
    val retired: HashSet<String> = HashSet()

    /**
     * What the stores held when this state, which has more in it, was saved to be written into them; null once that is
     * done. The listener's edits are then what differs from this: a process that dies between the two writes would
     * otherwise read another device's decisions as the listener's own, new ones.
     */
    var before: StoreView? = null

    fun tick(nowMs: Long): Long {
        clock = maxOf(clock + 1, nowMs)
        return clock
    }

    /** Whether a heart or a row was taken away later than [stamp]. */
    fun removedSince(stamp: Long): Boolean =
        hearts.values.any { !it.on && it.stamp > stamp } || lists.values.any { list -> list.rows.values.any { !it.present && it.stamp > stamp } }

    fun shared(uid: String): String {
        var at = uid
        while (true) at = aliases[at] ?: return at
    }

    /** Makes two playlists one, under the smaller id; the rows of the other follow. */
    fun join(one: String, two: String) {
        val a = shared(one)
        val b = shared(two)
        if (a == b) return
        val kept = minOf(a, b)
        val gone = maxOf(a, b)
        aliases[gone] = kept
        val leaving = lists.remove(gone) ?: return
        val staying = lists[kept]
        if (staying == null) {
            val moved = leaving.rows.mapValues { (_, mark) -> mark.copy(place = SyncPlaces.joined(mark.place)) }
            leaving.rows.clear()
            leaving.rows.putAll(moved)
            lists[kept] = leaving
        } else {
            staying.take(leaving, SyncPlaces::joined)
            val local = leaving.localId
            if (staying.localId == null) staying.localId = local else if (local != null) retired += local
        }
    }

    /** The rows of [list] that are there, in the order every device shows them. */
    fun rowsOf(list: ListMark): List<RowKey> = list.rows.entries
        .filter { it.value.present }
        .sortedWith(
            compareBy<Map.Entry<RowKey, RowMark>> { it.value.place }
                .thenBy { songs[it.key.song]?.sortText.orEmpty() }
                .thenBy { it.key.occurrence }
                .thenBy { it.key.song },
        )
        .map { it.key }

    /**
     * The first song of each pair is the second now: a copy merged into another, or a file the system numbered anew.
     * Its heart and rows go with it and stay as old as they were; where both had one, present wins.
     */
    fun rename(pairs: List<Pair<String, String>>) {
        val moving = pairs.mapTo(HashSet()) { it.first }
        // Which rows a moving song has, kept up as they move: a later pair may take a song on that an earlier one brought.
        val rows = lists.values.map { list ->
            list to list.rows.keys.filter { it.song in moving }.groupByTo(HashMap()) { it.song }
        }.filter { (_, songs) -> songs.isNotEmpty() }
        for ((from, to) in pairs) rename(from, to, rows)
    }

    private fun rename(from: String, to: String, rows: List<Pair<ListMark, HashMap<String, MutableList<RowKey>>>>) {
        // Two files of this device were two decisions; what was only heard of a song is one more word about it.
        val absent = isAbsentId(from)
        if (from == to) return
        // [from] keeps its description while listens may still bear it: should their move fail, it is found again by it.
        songs[from]?.let { if (to !in songs) songs[to] = it }
        hearts.remove(from)?.let { mark -> hearts[to] = hearts[to]?.let { if (absent) it.with(mark) else presentHeart(it, mark) } ?: mark }
        for ((list, songs) in rows) {
            for (key in songs.remove(from).orEmpty()) {
                val mark = list.rows.remove(key) ?: continue
                val target = RowKey(to, key.occurrence)
                songs.getOrPut(to, ::ArrayList).let { if (target !in it) it += target }
                list.rows[target] = list.rows[target]?.let { if (absent) it.with(mark) else presentRow(it, mark) } ?: mark
            }
        }
    }

    /** The name [song] goes by once it is not on this device; null for one nobody could recognise. */
    fun absentIdOf(song: String): String? {
        val facts = songs[song]?.takeIf { it.named } ?: return null
        return absentId(facts).also { songs[it] = facts }
    }

    /** Forgets the descriptions that no heart and no row needs. */
    fun forgetUnusedSongs() {
        val used = HashSet(hearts.keys)
        lists.values.forEach { list -> list.rows.keys.forEach { used += it.song } }
        songs.keys.retainAll(used)
    }
}

/** Of two marks for one song on ONE device (it has two copies of it): the one that is there. */
internal fun presentHeart(a: HeartMark, b: HeartMark): HeartMark = if (a.on == b.on) a.with(b) else if (a.on) a else b

/** [presentHeart] for a row. */
internal fun presentRow(a: RowMark, b: RowMark): RowMark = if (a.present == b.present) a.with(b) else if (a.present) a else b
