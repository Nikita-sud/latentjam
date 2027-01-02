/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app.sync

import io.github.nikitasud.latentjam.library.Playlist

/**
 * Reads the listener's edits out of the stores: what [store] holds that this state does not know becomes a decision
 * made at [nowMs]. The stores themselves record no times, so this runs soon after every change of one.
 *
 * [missing] says which songs are certainly gone from this device. A heart or a row that went with its file is not one
 * the listener removed: it stays decided as it was, for the other devices and for the file's return ([absentId]).
 *
 * With [countRemovals] false nothing counts as removed: after a restore that replaced everything, a song the backup
 * did not have was not taken out by the listener. It is then put into the stores again. The same holds with
 * [emptyIsLoss], for the first look after a start, where both stores are empty of a sudden.
 *
 * [certain] says that nothing sync itself wrote can be among the differences, as it can be in the first look after a start.
 * Then an edit is the listener's, and new, even where a decision not yet written into the stores says the same already.
 *
 * The first time, everything here is new to the state unless the folder knew it, and as old as can be, since nobody knows
 * when it was decided: other devices' files may arrive later, and what they say was removed stays removed. A heart is as
 * old as [heartTimes] says.
 */
internal suspend fun SyncState.takeEdits(
    store: StoreView,
    nowMs: Long,
    heartTimes: Map<String, Long> = emptyMap(),
    countRemovals: Boolean = true,
    emptyIsLoss: Boolean = false,
    certain: Boolean = false,
    missing: suspend (Set<String>) -> Set<String> = { emptySet() },
) {
    val wasFirst = first
    val base = if (wasFirst) store else before ?: storeView()
    val removed = HashSet<String>()
    val here = store.hearts.toHashSet()
    base.hearts.filterTo(removed) { it !in here }
    base.playlists.forEach { was ->
        val now = store.playlistById[was.id] ?: return@forEach
        if (now.trackIds != was.trackIds) removed += was.trackIds.toHashSet() - now.trackIds.toHashSet()
    }
    val gone = if (removed.isEmpty()) emptySet() else missing(removed)
    val emptied = emptyIsLoss && store.hearts.isEmpty() && store.playlists.isEmpty() && base.hearts.size + base.playlists.size > 1
    val counted = countRemovals && !emptied
    val edits = Edits(this, nowMs, gone, counted, wasFirst, certain && before != null)
    if (wasFirst) edits.firstHearts(store.hearts, heartTimes) else edits.hearts(base.hearts, store.hearts)
    edits.playlists(base, store)
    first = false
    // Decisions of other devices may still wait to be written into the stores: the next edits are counted from here.
    // So they are where the store still has a playlist that is not to be shown here any more: taken out of the view and
    // found in the store, it would look like the undo of its deletion.
    val leaving = lists.values.any { !it.aliveHere && it.localId in store.playlistById }
    if (before != null || wasFirst || !counted || leaving) before = store
    comparedAtMs = maxOf(comparedAtMs, nowMs)
}

/** This view of the stores without what [base] does not have: only what was taken out since then differs from it. */
internal fun StoreView.withoutAdditionsTo(base: StoreView): StoreView {
    val here = hearts.toHashSet()
    return StoreView(
        hearts = base.hearts.filter(here::contains),
        playlists = base.playlists.mapNotNull { was ->
            val left = (playlistById[was.id] ?: return@mapNotNull null).trackIds.groupingBy { it }.eachCount().toMutableMap()
            val rows = was.trackIds.filter { song -> (left[song] ?: 0).let { count -> (count > 0).also { if (it) left[song] = count - 1 } } }
            was.copy(trackIds = rows, addedTrackIds = emptyList())
        },
    )
}

/** The stores as this state wants them, as far as edits are concerned. */
internal fun SyncState.storeView(): StoreView = StoreView(
    hearts = hearts.filter { it.value.on && !isAbsentId(it.key) }.keys.toList(),
    playlists = lists.values.mapNotNull { list ->
        val id = list.localId ?: return@mapNotNull null
        if (!list.aliveHere) return@mapNotNull null
        Playlist(id = id, name = list.name, trackIds = rowsOf(list).map { it.song }.filterNot(::isAbsentId), includeInSmart = list.smart)
    },
)

private class Edits(
    private val state: SyncState,
    private val nowMs: Long,
    private val gone: Set<String>,
    private val countRemovals: Boolean,
    private val first: Boolean,
    private val certain: Boolean,
) {
    private val ending = SyncPlaces.ending(state.deviceId)

    /** The moments of the first look: before all others, and still in order. */
    private var past = 0L

    private fun tick(): Long = if (!first) state.tick(nowMs) else (++past).also { state.clock = maxOf(state.clock, it) }

    /** [hearts] is newest first. A heart without a time is only known to be older than the ones above it. */
    fun firstHearts(hearts: List<String>, times: Map<String, Long>) {
        var last = 0L
        for (song in hearts.asReversed()) {
            val time = times[song]?.coerceIn(0, maxOf(nowMs, 0))
            val known = state.hearts[song]
            if (known == null) {
                last = maxOf(last + 1, time ?: 0)
                state.hearts[song] = HeartMark(true, last)
            } else if (!known.on && time != null && time > known.stamp) {
                state.hearts[song] = HeartMark(true, time)
            }
        }
        state.clock = maxOf(state.clock, last)
    }

    fun hearts(base: List<String>, now: List<String>) {
        val was = base.toHashSet()
        val here = now.toHashSet()
        for (song in now.asReversed()) {
            val known = state.hearts[song]
            if (song !in was && (certain || known?.on != true)) state.hearts[song] = HeartMark(true, tick())
        }
        for (song in base) {
            val on = state.hearts[song]?.on ?: continue
            if (song in here || !countRemovals || !on && (!certain || song in gone)) continue
            if (song !in gone) {
                state.hearts[song] = HeartMark(false, tick())
            } else {
                val mark = state.hearts.remove(song) ?: continue
                state.absentIdOf(song)?.let { state.hearts[it] = state.hearts[it]?.with(mark) ?: mark }
            }
        }
    }

    fun playlists(base: StoreView, store: StoreView) {
        val byLocalId = HashMap<String, ListMark>()
        state.lists.values.forEach { list -> list.localId?.let { byLocalId[it] = list } }
        // Every id before any name: a name must not take a playlist that another one is by its id.
        val unknown = store.playlists.filter { it.id !in byLocalId }
        val byName = HashSet<String>()
        for (playlist in unknown) {
            // One that goes by another id here which is not in the store any more, and by this one in a restored backup of
            // the device it came from, is the same playlist.
            val list = state.lists[state.shared(playlist.id)]
                ?.takeIf { it.localId == null || (it.localId !in store.playlistById && playlist.id !in base.playlistById) }
                ?: continue
            list.localId = playlist.id
            byLocalId[playlist.id] = list
        }
        for (playlist in unknown) {
            if (playlist.id in byLocalId) continue
            // Two playlists already joined into one, whose second copy is not taken out of the store yet.
            if (playlist.id in state.retired && base.playlistById[playlist.id]?.sameAs(playlist) == true) continue
            state.retired -= playlist.id
            val twin = if (!first) null else state.lists.entries
                .filter { it.value.localId == null && !it.value.deleted && songName(it.value.name) == songName(playlist.name) }
                .minByOrNull { it.key }?.value
            val list = twin ?: ListMark(playlist.createdAtMs, playlist.name, tick(), playlist.includeInSmart, tick()).also {
                var uid = playlist.id
                while (uid in state.aliases || uid in state.lists) uid += "-" + ending
                state.lists[uid] = it
            }
            if (twin != null) byName += playlist.id
            list.localId = playlist.id
            byLocalId[playlist.id] = list
        }
        for (playlist in store.playlists) {
            val list = byLocalId[playlist.id] ?: continue
            val was = base.playlistById[playlist.id]
            var restored: Set<RowKey> = emptySet()
            // Unless sync itself has just put it there, in a pass that did not come to its end.
            if (was == null && list.deleted && (certain || !isAsWritten(playlist, list))) {
                // Undo of a deletion.
                // The songs that went with it, at the same moment, come back with it to their places, also those that
                // are not on this device.
                val counts = playlist.trackIds.groupingBy { it }.eachCount()
                val lost = list.rows.filter { (key, mark) ->
                    !mark.present && mark.stamp == list.deletedStamp && (isAbsentId(key.song) || key.occurrence <= (counts[key.song] ?: 0))
                }
                list.deleted = false
                list.deletedStamp = tick()
                // In the order of addition where it is known, which the stamps are to say again.
                val seen = HashMap<String, Int>()
                val added = playlist.addedTrackIds.map { song -> RowKey(song, seen.getOrElse(song) { 0 } + 1).also { seen[song] = it.occurrence } }
                val order = added.withIndex().associate { it.value to it.index }
                for ((key, mark) in lost.entries.sortedWith(compareBy({ order[it.key] ?: -1 }, { it.value.place }))) {
                    list.rows[key] = mark.copy(present = true, stamp = tick())
                }
                restored = lost.keys
            }
            if (playlist.name != (was?.name ?: list.name) && playlist.name != list.name) {
                list.name = playlist.name
                list.nameStamp = tick()
            }
            if (playlist.includeInSmart != (was?.includeInSmart ?: list.smart) && playlist.includeInSmart != list.smart) {
                list.smart = playlist.includeInSmart
                list.smartStamp = tick()
            }
            if (was != null && list.deleted && list.aliveHere && rowsEdited(was.trackIds, playlist.trackIds) &&
                playlist.trackIds != state.rowsOf(list).map { it.song }.filterNot(::isAbsentId)
            ) {
                // The listener goes on with a playlist that outlived its deletion: it is no deleted one from here on, and
                // without its last song it is an empty one.
                list.deleted = false
                list.deletedStamp = tick()
            }
            rows(list, was?.trackIds.orEmpty(), playlist, ownRowsStay = playlist.id in byName, restored)
        }
        for (was in base.playlists) {
            if (was.id in store.playlistById) continue
            val entry = state.lists.entries.firstOrNull { it.value.localId == was.id } ?: continue
            val list = entry.value
            // One that is not shown here any more was taken out of the store by sync, unless it cannot have been yet.
            if (!list.aliveHere && !(certain && list.alive)) continue
            if (!countRemovals) continue
            // With its songs that are not on this device: the listener deleted the playlist, not the part of it seen here.
            val had = was.trackIds.toHashSet()
            val stamp = tick()
            for (key in list.rows.keys.filter { it.song in had || isAbsentId(it.song) }) {
                val mark = list.rows.getValue(key)
                if (mark.present) list.rows[key] = mark.copy(present = false, stamp = stamp)
            }
            list.deleted = true
            list.deletedStamp = stamp
        }
    }

    /** Whether the listener put a song in or took one out; one that went with its file was not taken out. */
    private fun rowsEdited(was: List<String>, now: List<String>): Boolean {
        if (was == now) return false
        val before = was.groupingBy { it }.eachCount()
        val here = now.groupingBy { it }.eachCount()
        return here.any { (song, count) -> count > (before[song] ?: 0) } ||
            countRemovals && before.any { (song, count) -> song !in gone && count > (here[song] ?: 0) }
    }

    private fun isAsWritten(playlist: Playlist, list: ListMark): Boolean =
        list.aliveHere && playlist.name == list.name && playlist.includeInSmart == list.smart &&
            playlist.trackIds == state.rowsOf(list).map { it.song }.filterNot(::isAbsentId)

    private fun Playlist.sameAs(other: Playlist): Boolean =
        name == other.name && includeInSmart == other.includeInSmart && trackIds == other.trackIds

    /**
     * [ownRowsStay]: the playlist was found by its name, so what the shared one lost was never taken out of this one.
     * [restored]: rows an undo has just put back, which are no additions.
     */
    private fun rows(list: ListMark, base: List<String>, playlist: Playlist, ownRowsStay: Boolean, restored: Set<RowKey>) {
        val now = playlist.trackIds
        if (!first && base == now) return
        val was = (base + restored.map { it.song }.filterNot(::isAbsentId)).groupingBy { it }.eachCount()
        val here = now.groupingBy { it }.eachCount()
        val known = HashMap<String, MutableList<RowKey>>()
        list.rows.keys.forEach { known.getOrPut(it.song) { ArrayList(1) } += it }
        known.values.forEach { keys -> keys.sortBy { it.occurrence } }

        val wanted = HashMap<String, Int>()
        for ((song, count) in here) {
            val keys = known[song].orEmpty()
            val present = keys.count { list.rows.getValue(it).present }
            if (present >= count) {
                val added = if (certain) count - (was[song] ?: 0) else 0
                if (added > 0) keys.filter { list.rows.getValue(it).present }.takeLast(added).forEach { list.rows[it] = list.rows.getValue(it).copy(stamp = tick()) }
                continue
            }
            if (count > (was[song] ?: 0) || (first && keys.isEmpty()) || ownRowsStay) wanted[song] = count - present
        }
        for ((song, count) in was) {
            val left = here[song] ?: 0
            if (left >= count || !countRemovals) continue
            val present = known[song].orEmpty().filter { list.rows.getValue(it).present }
            if (certain && song !in gone) {
                known[song].orEmpty().filter { !list.rows.getValue(it).present }.take(count - maxOf(left, present.size))
                    .forEach { list.rows[it] = list.rows.getValue(it).copy(stamp = tick()) }
            }
            for (key in present.drop(left)) {
                if (song in gone) {
                    val mark = list.rows.remove(key) ?: continue
                    val absent = RowKey(state.absentIdOf(song) ?: continue, key.occurrence)
                    list.rows[absent] = list.rows[absent]?.with(mark) ?: mark
                } else {
                    list.rows[key] = list.rows.getValue(key).copy(present = false, stamp = tick())
                }
            }
        }

        // The newest additions are the last of their song in the order of addition.
        val fresh = ArrayList<String>()
        for (song in playlist.addedTrackIds.asReversed()) {
            val left = wanted[song] ?: continue
            fresh += song
            if (left == 1) wanted.remove(song) else wanted[song] = left - 1
        }
        for (song in fresh.asReversed()) {
            var occurrence = 1
            while (list.rows[RowKey(song, occurrence)]?.present == true) occurrence++
            // One that was taken out of the shared playlist and stands in this device's own of that name is put back.
            val stamp = if (RowKey(song, occurrence) in list.rows) state.tick(nowMs) else tick()
            list.rows[RowKey(song, occurrence)] = RowMark(present = true, stamp = stamp, place = "", placeStamp = stamp)
        }
        if (base != now || fresh.isNotEmpty()) places(list, now)
    }

    /** Gives a place to every row of [now] that has none or stands elsewhere than its place says. */
    private fun places(list: ListMark, now: List<String>) {
        val present = HashMap<String, ArrayDeque<RowKey>>()
        list.rows.entries.filter { it.value.present }
            .sortedWith(compareBy<Map.Entry<RowKey, RowMark>> { it.value.place.isEmpty() }.thenBy { it.value.place }.thenBy { it.key.occurrence })
            .forEach { present.getOrPut(it.key.song) { ArrayDeque() }.addLast(it.key) }
        val shown = now.mapNotNull { present[it]?.removeFirstOrNull() }
        val old = shown.map { key -> list.rows.getValue(key).place.takeIf { it.isNotEmpty() } }
        // A device that joins puts its own rows between the shared ones and leaves those where they are.
        val staying = if (first) old.indices.filterTo(HashSet()) { old[it] != null } else longestRising(old)
        if (staying.size == shown.size) return
        val moving = shown.filterIndexedTo(HashSet()) { index, _ -> index !in staying }
        val taken = list.rows.entries.filter { it.value.present && it.key !in moving }.map { it.value.place }.sorted()
        var crowded = false
        var index = 0
        while (index < shown.size) {
            if (index in staying) {
                index++
                continue
            }
            var end = index
            while (end < shown.size && end !in staying) end++
            val after = if (index == 0) null else old[index - 1]
            val next = if (after == null) taken.firstOrNull() else taken.firstAfter(after)
            SyncPlaces.between(after, next, end - index, ending).forEachIndexed { offset, place ->
                put(list, shown[index + offset], place)
                if (place.length > SyncPlaces.CROWDED_CHARS) crowded = true
            }
            index = end
        }
        if (crowded) {
            val all = state.rowsOf(list)
            SyncPlaces.between(null, null, all.size, ending).forEachIndexed { at, place -> put(list, all[at], place) }
        }
    }

    private fun put(list: ListMark, key: RowKey, place: String) {
        list.rows[key] = list.rows.getValue(key).copy(place = place, placeStamp = tick())
    }

    private fun List<String>.firstAfter(place: String): String? {
        var low = 0
        var high = size
        while (low < high) {
            val middle = (low + high) ushr 1
            if (this[middle] <= place) low = middle + 1 else high = middle
        }
        return getOrNull(low)
    }
}
