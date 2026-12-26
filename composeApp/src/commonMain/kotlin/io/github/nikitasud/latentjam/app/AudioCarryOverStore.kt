/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.smart.AudioCarryOver
import io.github.nikitasud.latentjam.smart.AudioCarryOverResult
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

/** A finished tag save of one file; [startLength]: how long the file was as the library knew it when the save was asked for. */
internal data class SavedAudio(val carry: AudioCarryOver, val startLength: Long? = null)

/**
 * Carry-overs waiting for the index sync that applies them (spec §6.5), kept across restarts: the
 * sync may come at the next launch. One per track; a newer save of the track replaces the older, or goes on from
 * it where it began with the file the older one wrote.
 * A carry-over whose rescan has not landed after [MAX_WAITS] syncs that listed the song is dropped. The worst case is
 * one re-analysis, never a vector kept for audio that changed.
 */
internal class AudioCarryOverStore(
    private val read: () -> String?,
    private val write: (String) -> Unit,
) {
    /** [last]: the save it was made of, which may be named again; not kept across restarts. */
    private class Entry(val carry: AudioCarryOver, val waits: Int, val last: SavedAudio? = null)

    private val mutex = Mutex()
    private var entries: LinkedHashMap<TrackId, Entry>? = null

    /** What the saves of this run did to each song, also once the index sync is done with them: see [saveOf]. */
    private val thisRun = HashMap<TrackId, AudioCarryOver>()

    suspend fun add(saves: List<SavedAudio>) {
        if (saves.isEmpty()) return
        mutex.withLock {
            val map = loaded()
            for (saved in saves) {
                val id = saved.carry.trackId
                thisRun[id] = goingOn(saved, thisRun[id] ?: map[id]?.carry)
                val waiting = map[id]
                if (waiting != null && waiting.last == saved) continue
                map[id] = Entry(goingOn(saved, waiting?.carry), 0, saved)
            }
            save(map)
        }
    }

    /**
     * [saved] after [older], a save of the same song. It went on from it if it began with the file that one wrote, or
     * before the library had read that file: what was kept is then under the revision before both, or under one
     * between them if it was made or carried over since.
     */
    private fun goingOn(saved: SavedAudio, older: AudioCarryOver?): AudioCarryOver {
        if (older == null || (saved.startLength != older.newLength && saved.carry.oldRevision !in older.revisions)) return saved.carry
        val revisions = (saved.carry.revisions + older.revisions).distinct().take(MAX_REVISIONS)
        return saved.carry.copy(oldRevision = revisions.first(), earlier = revisions.drop(1))
    }

    /** The tag saves of [id] known in this run, for what else is kept by the file's revision and only its sound decides. */
    suspend fun saveOf(id: TrackId): AudioCarryOver? = mutex.withLock { thisRun[id] ?: loaded()[id]?.carry }

    suspend fun pending(): List<AudioCarryOver> = mutex.withLock { loaded().values.map { it.carry } }

    /**
     * Records what a sync did with [offered]; a carry-over replaced by a newer save meanwhile is left alone. A song
     * the sync's library did not list ([listed]: hidden, its source off) keeps its analysis as it is, and so its
     * carry-over too, with no wait counted; until it is [gone] from the device.
     */
    suspend fun settle(
        offered: List<AudioCarryOver>,
        result: AudioCarryOverResult,
        listed: Set<TrackId>,
        gone: (TrackId) -> Boolean,
    ) = mutex.withLock {
        val map = loaded()
        for (carry in offered) {
            val entry = map[carry.trackId]?.takeIf { it.carry == carry } ?: continue
            if (carry.trackId !in listed) {
                if (gone(carry.trackId)) map.remove(carry.trackId)
                continue
            }
            if (carry.trackId in result.settled || entry.waits + 1 >= MAX_WAITS) {
                map.remove(carry.trackId)
            } else {
                map[carry.trackId] = Entry(carry, entry.waits + 1, entry.last)
            }
        }
        save(map)
    }

    private fun loaded(): LinkedHashMap<TrackId, Entry> {
        entries?.let { return it }
        val map = LinkedHashMap<TrackId, Entry>()
        read()?.lineSequence()?.forEach { line ->
            val parts = line.split('|')
            if (parts.size !in 5..6 || parts[0] != FORMAT) return@forEach
            val id = parts[1].unhex() ?: return@forEach
            // A sixth part only where saves went on from one another; a build before it reads that line as none.
            val revisions = (listOf(parts[2]) + parts.getOrNull(5)?.split(',').orEmpty()).map { saved ->
                when {
                    saved == NULL -> null
                    saved.startsWith(VALUE) -> saved.removePrefix(VALUE).unhex() ?: return@forEach
                    else -> return@forEach
                }
            }
            val length = parts[3].toLongOrNull() ?: return@forEach
            val waits = parts[4].toIntOrNull() ?: return@forEach
            map[TrackId(id)] = Entry(AudioCarryOver(TrackId(id), revisions.first(), length, revisions.drop(1)), waits)
        }
        entries = map
        return map
    }

    /** A carry-over that fails to persist is only a re-analysis later; it never fails the save. */
    private fun save(map: Map<TrackId, Entry>) {
        try {
            write(
                map.values.joinToString("\n") { entry ->
                    val revisions = entry.carry.revisions.map { revision -> revision?.let { VALUE + it.hex() } ?: NULL }
                    val line = listOf(FORMAT, entry.carry.trackId.value.hex(), revisions.first(), entry.carry.newLength, entry.waits)
                    (if (revisions.size > 1) line + revisions.drop(1).joinToString(",") else line).joinToString("|")
                },
            )
        } catch (_: Exception) {
            // Kept in memory for this run.
        }
    }

    private companion object {
        const val FORMAT = "v1"
        const val NULL = "n"
        const val VALUE = "s"
        const val MAX_WAITS = 3
        const val MAX_REVISIONS = 16
    }
}
