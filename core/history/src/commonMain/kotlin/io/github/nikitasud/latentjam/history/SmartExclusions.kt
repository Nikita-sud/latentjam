/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.history

import io.github.nikitasud.latentjam.smart.TrackId
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.text.isSameName
import io.github.nikitasud.latentjam.smart.text.nameKey
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext

/** Tracks and artists the listener keeps in the library but does not want SMART to suggest. */
public data class SmartExclusionState(
    public val trackIds: Set<TrackId> = emptySet(),
    public val artists: Set<String> = emptySet(),
)

/** True when [track] must stay out of every SMART-generated recommendation surface (artists by display credit only). */
public fun SmartExclusionState.excludes(track: TrackDescriptor): Boolean =
    track.id in trackIds || excludesArtist(track.artist)

/**
 * The test for every SMART surface: excluded tracks, and excluded artists as [artistExclusion] matches them
 * (SimilarityEngine.artistExclusion: artist keys and whole credit segments). Build once per state, test each track.
 */
public fun SmartExclusionState.matcher(
    artistExclusion: (Collection<String>) -> (TrackDescriptor) -> Boolean,
): (TrackDescriptor) -> Boolean {
    if (artists.isEmpty()) return { it.id in trackIds }
    val byArtist = artistExclusion(artists)
    return { it.id in trackIds || byArtist(it) }
}

/** Artist exclusions match metadata robustly without changing the artist shown to the listener. */
public fun SmartExclusionState.excludesArtist(artist: String?): Boolean {
    val normalized = artist?.trim()?.takeIf(String::isNotEmpty) ?: return false
    return artists.any { isSameName(it, normalized) }
}

public interface SmartExclusionStore {
    public suspend fun read(): List<String>
    public suspend fun write(lines: List<String>)
}

public class SmartExclusions(
    private val store: SmartExclusionStore,
) {
    private val mutex = Mutex()
    private var loaded = false

    /**
     * The store's lines that name no exclusion to this version (a later one's, a damaged one). Every write puts
     * them back after the exclusions; only [clear] removes them.
     */
    private var unread: List<String> = emptyList()
    private val mutableState = MutableStateFlow(SmartExclusionState())

    public val state: StateFlow<SmartExclusionState> = mutableState

    public suspend fun load(): SmartExclusionState = mutex.withLock {
        ensureLoaded()
        mutableState.value
    }

    public suspend fun excludeTrack(id: TrackId) {
        update { it.copy(trackIds = it.trackIds + id) }
    }

    public suspend fun includeTrack(id: TrackId) {
        update { it.copy(trackIds = it.trackIds - id) }
    }

    public suspend fun excludeArtist(artist: String) {
        val normalized = artist.trim().takeIf(String::isNotEmpty) ?: return
        update { state ->
            if (state.artists.any { isSameName(it, normalized) }) {
                state
            } else {
                state.copy(artists = state.artists + normalized)
            }
        }
    }

    public suspend fun includeArtist(artist: String) {
        val normalized = artist.trim().takeIf(String::isNotEmpty) ?: return
        update { state ->
            state.copy(
                artists = state.artists
                    .filterNot { isSameName(it, normalized) }
                    .toSet(),
            )
        }
    }

    /** Empties the list, the lines this version cannot read included. */
    public suspend fun clear(): Unit = mutex.withLock {
        ensureLoaded()
        val empty = SmartExclusionState()
        if (mutableState.value == empty && unread.isEmpty()) return@withLock
        // One step, as in [update].
        withContext(NonCancellable) {
            store.write(emptyList())
            mutableState.value = empty
            unread = emptyList()
        }
    }

    /** Replaces both exclusion sets in one durable write, for local backup restore. Lines not read here stay. */
    public suspend fun replace(state: SmartExclusionState) {
        update { state.normalized() }
    }

    /**
     * Adds [imported] to both sets in one locked step, for a restore that merges: an exclusion made while the
     * restore ran is part of what it adds to, not written over.
     */
    public suspend fun merge(imported: SmartExclusionState) {
        update { SmartExclusionState(it.trackIds + imported.trackIds, it.artists + imported.artists).normalized() }
    }

    private suspend fun update(transform: (SmartExclusionState) -> SmartExclusionState) = mutex.withLock {
        ensureLoaded()
        val previous = mutableState.value
        val next = transform(previous)
        if (next == previous) return@withLock
        try {
            // The durable write and the state that mirrors it must not be split by a cancellation.
            // A suspension point can deliver one after the record has already reached the store, and
            // rolling back then would leave the exclusions in memory disagreeing with the ones on
            // disk until some later write happens to overwrite them. Finishing the write is what
            // [NonCancellable] buys; the cancellation still reaches the caller at its next suspension
            // point. A genuine failure of the store is unchanged: it rolls back and rethrows.
            withContext(NonCancellable) { store.write(serialize(next) + unread) }
            mutableState.value = next
        } catch (failure: Throwable) {
            mutableState.value = previous
            throw failure
        }
    }

    private suspend fun ensureLoaded() {
        if (loaded) return
        val (state, others) = parse(store.read())
        mutableState.value = state
        unread = others
        loaded = true
    }

    private fun serialize(state: SmartExclusionState): List<String> = buildList {
        state.trackIds.sortedBy { it.value }.forEach { add("T:${it.value.encodeHex()}") }
        state.artists.sortedBy { it.lowercase() }.forEach { add("A:${it.encodeHex()}") }
    }

    /** The exclusions [lines] name, and the lines that name none (blank ones aside). */
    private fun parse(lines: List<String>): Pair<SmartExclusionState, List<String>> {
        val tracks = LinkedHashSet<TrackId>()
        val artists = LinkedHashSet<String>()
        val others = ArrayList<String>()
        lines.forEach { line ->
            // As [normalized] keeps them: a line with no id ("T" or "T:") names no track.
            val value = line.substringAfter(':', "").decodeHex()?.takeIf(String::isNotBlank)
            val tag = line.substringBefore(':')
            when {
                value != null && tag == "T" -> tracks += TrackId(value)
                value != null && tag == "A" -> artists += value
                line.isNotBlank() -> others += line
            }
        }
        // An earlier version kept a row for each Unicode form of one name.
        return SmartExclusionState(tracks, artists.distinctBy { nameKey(it) ?: it }.toCollection(LinkedHashSet())) to others
    }

    private fun SmartExclusionState.normalized(): SmartExclusionState = copy(
        trackIds = trackIds.filterTo(LinkedHashSet()) { it.value.isNotBlank() },
        // One row an artist, as excludeArtist keeps it: the first spelling stays, a second of the same name adds nothing.
        artists = artists.mapNotNull { it.trim().takeIf(String::isNotEmpty) }
            .distinctBy { nameKey(it) ?: it }
            .toCollection(LinkedHashSet()),
    )
}

private fun String.encodeHex(): String = encodeToByteArray().joinToString("") { byte ->
    (byte.toInt() and 0xff).toString(16).padStart(2, '0')
}

private fun String.decodeHex(): String? {
    if (length % 2 != 0) return null
    return runCatching {
        ByteArray(length / 2) { index ->
            substring(index * 2, index * 2 + 2).toInt(16).toByte()
        }.decodeToString()
    }.getOrNull()
}
