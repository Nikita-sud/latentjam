/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.history

import io.github.nikitasud.latentjam.smart.TrackId
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext

/**
 * Tracks the listener marked as favourites, newest first.
 *
 * Deliberately track-id based and device-local, like the rest of this module: hearts are strong
 * personal signal and leave the phone only in a backup file or the sync folder the listener chose themselves.
 */
public interface Favorites {

    /** Advances only after a durable mutation, so every surface observes the same hearts. */
    public val revision: StateFlow<Long>

    /** Every favourite, newest first. */
    public suspend fun all(): List<TrackId>

    public suspend fun contains(id: TrackId): Boolean

    /** Flips [id]'s state. @return true when the track is now a favourite. */
    public suspend fun toggle(id: TrackId): Boolean

    /**
     * Hearts every one of [ids] in one durable write. The ones not yet favourites become the newest,
     * in the order given, so a selection or an imported playlist reads at the top of Favorites the
     * way it read where it came from; a track already hearted keeps its place, and a repeat counts
     * once. Nothing is written when every one already is a favourite.
     */
    public suspend fun addAll(ids: List<TrackId>): FavoritesChange

    /** Takes every one of [ids] out of the favourites in one durable write; none, none written. */
    public suspend fun removeAll(ids: Collection<TrackId>): FavoritesChange

    /** Replaces the whole list (the restore path), keeping order, dropping duplicates. */
    public suspend fun replace(ids: List<TrackId>)

    /** Exact ordered compare-and-set, used by duplicate merge without clobbering a newer heart. */
    public suspend fun replaceIfUnchanged(
        expected: List<TrackId>,
        replacement: List<TrackId>,
    ): Boolean
}

/**
 * A bulk edit as it landed: the exact list before and after it. Undo hands both to
 * [Favorites.replaceIfUnchanged], so it restores [before] only while nothing newer has changed the
 * list since.
 */
public data class FavoritesChange(
    val before: List<TrackId>,
    val after: List<TrackId>,
) {
    /** Whether the edit changed anything; an unchanged list has nothing to undo. */
    public val changed: Boolean get() = before != after

    /** How many tracks the edit hearted. */
    public val addedCount: Int get() = (after.size - before.size).coerceAtLeast(0)

    /** How many tracks the edit took out. */
    public val removedCount: Int get() = (before.size - after.size).coerceAtLeast(0)
}

/** Whole-list storage — small enough that rewriting beats appending. */
public interface FavoritesStore {
    public suspend fun read(): List<String>
    public suspend fun write(ids: List<String>)
}

/** Default [Favorites]: serialized on its own mutex, persisted through every mutation. */
public class DefaultFavorites(
    private val store: FavoritesStore,
) : Favorites {

    private val mutableRevision = MutableStateFlow(0L)
    override val revision: StateFlow<Long> = mutableRevision.asStateFlow()
    private val mutex = Mutex()
    private var loaded = false
    private val ids = mutableListOf<TrackId>()

    override suspend fun all(): List<TrackId> = mutex.withLock {
        ensureLoaded()
        ids.toList()
    }

    override suspend fun contains(id: TrackId): Boolean = mutex.withLock {
        ensureLoaded()
        id in ids
    }

    override suspend fun toggle(id: TrackId): Boolean = mutex.withLock {
        ensureLoaded()
        val replacement = if (id in ids) {
            ids.filterNot { it == id }
        } else {
            listOf(id) + ids
        }
        publish(replacement)
        id in ids
    }

    override suspend fun addAll(ids: List<TrackId>): FavoritesChange = mutex.withLock {
        ensureLoaded()
        val before = this.ids.toList()
        val present = before.toHashSet()
        val fresh = LinkedHashSet<TrackId>()
        for (id in ids) {
            if (id !in present) fresh += id
        }
        if (fresh.isEmpty()) return@withLock FavoritesChange(before, before)
        val after = fresh.toList() + before
        publish(after)
        FavoritesChange(before, after)
    }

    override suspend fun removeAll(ids: Collection<TrackId>): FavoritesChange = mutex.withLock {
        ensureLoaded()
        val before = this.ids.toList()
        val removed = ids.toHashSet()
        val after = before.filterNot { it in removed }
        if (after.size == before.size) return@withLock FavoritesChange(before, before)
        publish(after)
        FavoritesChange(before, after)
    }

    /**
     * Called with the mutex held: commits [replacement] to the store and to memory as one step.
     *
     * A caller already cancelled writes nothing. Once the write has started, a cancellation can no
     * longer split it from the list in memory: the platform stores write on another dispatcher, and
     * the hop back would otherwise deliver the cancellation after the list had reached the disk but
     * before memory learned of it, so the next edit, built from the stale list, would overwrite it.
     * The cancellation still reaches the caller at its next suspension point. A failed write leaves
     * memory exactly as it was.
     */
    private suspend fun publish(replacement: List<TrackId>) {
        currentCoroutineContext().ensureActive()
        withContext(NonCancellable) {
            store.write(replacement.map { it.value })
            ids.clear()
            ids += replacement
            mutableRevision.value += 1L
        }
    }

    override suspend fun replace(ids: List<TrackId>): Unit = mutex.withLock {
        ensureLoaded()
        publish(ids.distinct())
    }

    override suspend fun replaceIfUnchanged(
        expected: List<TrackId>,
        replacement: List<TrackId>,
    ): Boolean = mutex.withLock {
        ensureLoaded()
        if (ids != expected) return@withLock false
        val normalized = replacement.distinct()
        if (normalized != ids) publish(normalized)
        true
    }

    private suspend fun ensureLoaded() {
        if (loaded) return
        // Every write keeps one heart a track; a file that holds one twice (an edit by hand) is read the same way.
        store.read().filter { it.isNotBlank() }.distinct().mapTo(ids, ::TrackId)
        loaded = true
    }
}
