/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.history

import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

/** Lines of the favourite-times file, beside the favourites. */
public interface FavoriteTimeStore {
    public suspend fun read(): List<String>
    public suspend fun write(lines: List<String>)
}

/**
 * When each current favourite was hearted, for the FULL ranker's `favourited_days_ago` (behind "Learn from my
 * habits"). One line per favourite; a heart removed drops its line. Favourites from before this file existed have no
 * time (unknown), as have hearts given while the listening history is off or before it was last cleared; a restore
 * from a backup dates its hearts to the restore. A line this version cannot read is no time here, but every write
 * puts it back.
 */
public class FavoriteTimes(private val store: FavoriteTimeStore) {
    private val mutex = Mutex()
    private var times: MutableMap<TrackId, Long>? = null
    private val movedTimeless = HashSet<TrackId>()

    /** The file's lines that are no heart time to this version (a later one's, a damaged one), kept until [clear]. */
    private var unread: List<String> = emptyList()

    /** The heart time of every favourite that has one. */
    public suspend fun all(): Map<TrackId, Long> = mutex.withLock { HashMap(loaded().orEmpty()) }

    /** [added] were hearted at [atMs], [removed] lost their heart. */
    public suspend fun update(added: Collection<TrackId>, removed: Collection<TrackId>, atMs: Long): Unit = mutex.withLock {
        if (added.isEmpty() && removed.isEmpty()) return
        // Unreadable now: skip this change rather than write a file holding only it over every other time.
        val map = loaded() ?: return@withLock
        for (id in removed) {
            map.remove(id)
            movedTimeless.remove(id)
        }
        for (id in added) {
            if (movedTimeless.remove(id)) continue
            if (id !in map) map[id] = atMs
        }
        writeBestEffort(map)
    }

    /**
     * The hearts [given] were given at these moments, elsewhere or earlier. For before they are put into [Favorites]:
     * [update] leaves a heart that has a time as it is.
     */
    public suspend fun put(given: Map<TrackId, Long>): Unit = mutex.withLock {
        if (given.isEmpty()) return
        val map = loaded() ?: return@withLock
        movedTimeless -= given.keys
        map += given
        writeBestEffort(map)
    }

    /**
     * Transfers the heart time(s) of [heartedSources] to [survivor] before a file move or duplicate merge rewrites
     * [Favorites]: [survivor] keeps the earliest recorded timestamp instead of being stamped as newly hearted when
     * the favourites observer sees the id replacement, and a legacy favourite that had no timestamp stays timeless.
     */
    public suspend fun move(heartedSources: Collection<TrackId>, survivor: TrackId): Unit = mutex.withLock {
        val leaving = heartedSources.filter { it != survivor }
        if (leaving.isEmpty()) return
        val map = loaded() ?: return@withLock
        val candidates = ArrayList<Long>()
        map[survivor]?.let(candidates::add)
        for (id in leaving) map.remove(id)?.let(candidates::add)
        leaving.forEach(movedTimeless::remove)
        val earliest = candidates.minOrNull()
        if (earliest != null) {
            movedTimeless.remove(survivor)
            map[survivor] = earliest
            writeBestEffort(map)
        } else if (survivor !in map) {
            movedTimeless.add(survivor)
        }
    }

    /**
     * Forgets every heart time, here and in the file; the hearts themselves are not touched. Part of clearing the
     * listening history. Like every write here it is best effort: a write that fails leaves the file for the next one.
     */
    public suspend fun clear(): Unit = mutex.withLock {
        times = LinkedHashMap()
        unread = emptyList()
        movedTimeless.clear()
        runCatching { store.write(emptyList()) }
    }

    private suspend fun writeBestEffort(map: Map<TrackId, Long>) {
        runCatching { store.write(map.entries.map { (id, at) -> "$FORMAT|${id.value.encodeHex()}|$at" } + unread) }
    }

    /** The times, read once; null (and not remembered) when the read failed or was cancelled. */
    private suspend fun loaded(): MutableMap<TrackId, Long>? {
        times?.let { return it }
        val lines = try {
            store.read()
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Throwable) {
            // Out of memory too (an Error, not an Exception): a transient failure is never a near-empty map.
            return null
        }
        val map = LinkedHashMap<TrackId, Long>()
        val others = ArrayList<String>()
        for (line in lines) {
            val p = line.split('|')
            val id = if (p.size == 3 && p[0] == FORMAT) p[1].decodeHex() else null
            val at = if (id == null) null else p[2].toLongOrNull()
            if (id != null && at != null) map[TrackId(id)] = at else if (line.isNotBlank()) others += line
        }
        times = map
        unread = others
        return map
    }

    private companion object {
        const val FORMAT = "ft1"

        fun String.encodeHex(): String = encodeToByteArray().joinToString("") { (it.toInt() and 0xff).toString(16).padStart(2, '0') }

        fun String.decodeHex(): String? {
            if (length % 2 != 0) return null
            return runCatching {
                ByteArray(length / 2) { substring(it * 2, it * 2 + 2).toInt(16).toByte() }.decodeToString(throwOnInvalidSequence = true)
            }.getOrNull()
        }
    }
}
