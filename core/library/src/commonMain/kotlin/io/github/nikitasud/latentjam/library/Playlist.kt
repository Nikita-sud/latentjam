/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.library

import io.github.nikitasud.latentjam.smart.TrackId
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext

/** A user-made playlist with independent manual/addition orders and an optional private cover. */
public data class Playlist(
    public val id: String,
    public val name: String,
    public val trackIds: List<String> = emptyList(),
    public val createdAtMs: Long = 0,
    /** The listener asked SMART to keep this playlist's tracks together (an explicit opt-in). */
    public val includeInSmart: Boolean = false,
    /** App-owned cover token, resolved by the platform; null uses artwork from the tracks. */
    public val customArtworkRef: String? = null,
    /** Oldest addition first, independent of the editable [trackIds]; includes every occurrence. */
    public val addedTrackIds: List<String> = trackIds,
)

/** Exact ordered membership around one durable playlist edit. */
public data class PlaylistTrackChange(
    public val before: List<TrackId>,
    public val after: List<TrackId>,
    public val addedBefore: List<TrackId> = before,
    public val addedAfter: List<TrackId> = after,
) {
    public fun appliedTo(playlist: Playlist): Playlist = playlist.copy(
        trackIds = after.map(TrackId::value), addedTrackIds = addedAfter.map(TrackId::value),
    )

    public fun revertedIn(playlist: Playlist): Playlist = playlist.copy(
        trackIds = before.map(TrackId::value), addedTrackIds = addedBefore.map(TrackId::value),
    )
}

/**
 * The device's playlists. Ids rather than descriptors are stored, so a
 * playlist survives a rescan and never holds stale metadata.
 */
public interface Playlists {
    public suspend fun all(): List<Playlist>
    /** Creates a playlist and its initial membership in one durable transaction. */
    public suspend fun create(
        name: String,
        trackIds: List<TrackId> = emptyList(),
    ): Playlist
    public suspend fun rename(id: String, name: String)
    /**
     * Stores a durable, platform-owned cover reference. Null or blank restores automatic artwork.
     * Returns false if the playlist was deleted while a picker was open. The caller owns image
     * files and may discard an unused new image after false or a failed write.
     */
    public suspend fun setArtwork(id: String, artworkRef: String?): Boolean
    public suspend fun delete(id: String)
    public suspend fun addTracks(id: String, trackIds: List<TrackId>)
    public suspend fun removeTracks(
        id: String,
        trackIds: Collection<TrackId>,
    ): PlaylistTrackChange?

    public suspend fun removeTrack(id: String, trackId: TrackId): PlaylistTrackChange? =
        removeTracks(id, listOf(trackId))

    /** Atomic edit of manual order. Optional addition-order snapshots also support Undo and identity replacement. */
    public suspend fun replaceTracksIfUnchanged(
        id: String,
        expected: List<TrackId>,
        replacement: List<TrackId>,
        expectedAddedOrder: List<TrackId>? = null,
        replacementAddedOrder: List<TrackId>? = null,
    ): Boolean

    /** Undo restores both sequences and rejects concurrent changes to either of them. */
    public suspend fun restoreTracksIfUnchanged(id: String, change: PlaylistTrackChange): Boolean =
        replaceTracksIfUnchanged(id, change.after, change.before, change.addedAfter, change.addedBefore)

    /** Moves playlist [id] to [toIndex] in the user's ordering; out-of-range indices clamp. */
    public suspend fun move(id: String, toIndex: Int)

    /** Flips whether SMART keeps this playlist's tracks together. @return the new state. */
    public suspend fun toggleIncludeInSmart(id: String): Boolean

    /** Replaces all user playlists in one durable write, primarily for local backup restore. */
    public suspend fun replaceAll(playlists: List<Playlist>)

    /**
     * Replaces the playlists with what [transform] makes of them, as one step: nothing else changes them between
     * the reading and the writing. A restore that merges a backup read them, merged, and wrote the result with
     * [replaceAll]; a track added to a playlist in between (the restore outlives its page) was written over. The
     * default, for implementations with no lock of their own, is that reading and writing. [transform] runs under
     * the store's lock and must not call back into the store.
     */
    public suspend fun update(transform: (List<Playlist>) -> List<Playlist>) {
        replaceAll(transform(all()))
    }

    /**
     * Exact compare-and-set of the whole list, for a change that was put together outside the store's lock.
     *
     * @return false, with nothing written, when the playlists are no longer [expected].
     */
    public suspend fun replaceIfUnchanged(expected: List<Playlist>, replacement: List<Playlist>): Boolean {
        if (all() != expected) return false
        replaceAll(replacement)
        return true
    }

    /** Advances after every change that was stored; for whoever has to notice an edit made anywhere in the app. */
    public val revision: StateFlow<Long> get() = NO_REVISIONS

    /**
     * Whether the store holds playlists this version cannot read (see [DefaultPlaylists]): [all] does not list
     * them, so whoever cleans up what "no playlist uses" must not conclude that from [all] alone.
     */
    public suspend fun holdsUnreadPlaylists(): Boolean = false

    /**
     * Puts a deleted [playlist] back as it was, at [index] in the user's ordering (clamped): the undo
     * of [delete]. Nothing changes when a playlist with its id is there already.
     *
     * @return whether the playlist is in the list now.
     */
    public suspend fun restore(playlist: Playlist, index: Int): Boolean {
        val current = all()
        if (current.any { it.id == playlist.id }) return true
        replaceAll(current.toMutableList().apply { add(index.coerceIn(0, size), playlist) })
        return true
    }
}

private val NO_REVISIONS: StateFlow<Long> = MutableStateFlow(0L)

/** Whole-list storage; playlists are few and small. */
public interface PlaylistStore {
    public suspend fun read(): List<String>
    public suspend fun write(lines: List<String>)
}

/** Wall-clock milliseconds, for playlist ids and creation stamps. */
public expect fun nowMillis(): Long

/**
 * Default [Playlists]: an in-memory list written through to [PlaylistStore]
 * on every change. Duplicate tracks are ignored on add, so dragging the same
 * song in twice is a no-op rather than a surprise.
 */
public class DefaultPlaylists(
    private val store: PlaylistStore,
) : Playlists {

    private val mutableRevision = MutableStateFlow(0L)
    override val revision: StateFlow<Long> = mutableRevision.asStateFlow()
    private val mutex = Mutex()
    private var loaded = false
    private val playlists = mutableListOf<Playlist>()

    override suspend fun all(): List<Playlist> = mutex.withLock {
        ensureLoaded()
        playlists.toList()
    }

    override suspend fun create(
        name: String,
        trackIds: List<TrackId>,
    ): Playlist = mutex.withLock {
        ensureLoaded()
        val created = Playlist(
            id = "pl-${nowMillis()}-${playlists.size}",
            name = name.trim().ifEmpty { "Untitled playlist" },
            trackIds = trackIds.map(TrackId::value).filter(String::isNotBlank).distinct(),
            createdAtMs = nowMillis(),
        )
        persist(listOf(created) + playlists)
        created
    }

    override suspend fun rename(id: String, name: String): Unit = mutex.withLock {
        ensureLoaded()
        val index = playlists.indexOfFirst { it.id == id }
        if (index >= 0) {
            val changed = playlists[index].copy(name = name.trim().ifEmpty { "Untitled playlist" })
            persist(playlists.toMutableList().also { it[index] = changed })
        }
    }

    override suspend fun delete(id: String): Unit = mutex.withLock {
        ensureLoaded()
        val replacement = playlists.filterNot { it.id == id }
        if (replacement.size != playlists.size) {
            persist(replacement)
        }
    }

    override suspend fun setArtwork(id: String, artworkRef: String?): Boolean = mutex.withLock {
        ensureLoaded()
        val index = playlists.indexOfFirst { it.id == id }
        if (index < 0) return@withLock false
        val normalized = artworkRef?.trim()?.takeIf(String::isNotEmpty)
        if (playlists[index].customArtworkRef == normalized) return@withLock true
        val changed = playlists[index].copy(customArtworkRef = normalized)
        persist(playlists.toMutableList().also { it[index] = changed })
        true
    }

    override suspend fun move(id: String, toIndex: Int): Unit = mutex.withLock {
        ensureLoaded()
        val from = playlists.indexOfFirst { it.id == id }
        if (from < 0 || playlists.isEmpty()) return@withLock
        val target = toIndex.coerceIn(0, playlists.lastIndex)
        if (from == target) return@withLock
        val reordered = playlists.toMutableList().apply { add(target, removeAt(from)) }
        persist(reordered)
    }

    override suspend fun toggleIncludeInSmart(id: String): Boolean = mutex.withLock {
        ensureLoaded()
        val index = playlists.indexOfFirst { it.id == id }
        if (index < 0) return@withLock false
        val changed = playlists[index].copy(includeInSmart = !playlists[index].includeInSmart)
        persist(playlists.toMutableList().also { it[index] = changed })
        changed.includeInSmart
    }

    override suspend fun addTracks(id: String, trackIds: List<TrackId>): Unit = mutex.withLock {
        ensureLoaded()
        val index = playlists.indexOfFirst { it.id == id }
        if (index < 0) return@withLock
        val existing = playlists[index].trackIds
        // One call can contain the same selected track more than once. Seed the
        // set with the playlist's current contents, then let `add` both test and
        // reserve each id so duplicates in this batch are ignored as well.
        val seen = existing.toHashSet()
        val additions = trackIds.map { it.value }.filter(String::isNotBlank).filter(seen::add)
        if (additions.isNotEmpty()) {
            val changed = playlists[index].copy(
                trackIds = existing + additions,
                addedTrackIds = playlists[index].addedTrackIds + additions,
            )
            persist(playlists.toMutableList().also { it[index] = changed })
        }
    }

    override suspend fun removeTracks(
        id: String,
        trackIds: Collection<TrackId>,
    ): PlaylistTrackChange? = mutex.withLock {
        ensureLoaded()
        val index = playlists.indexOfFirst { it.id == id }
        if (index < 0) return@withLock null
        val before = playlists[index].trackIds
        val addedBefore = playlists[index].addedTrackIds
        val removedIds = trackIds.mapTo(HashSet(trackIds.size), TrackId::value)
        val remaining = before.filterNot(removedIds::contains)
        val addedAfter = addedBefore.filterNot(removedIds::contains)
        if (remaining.size != before.size) {
            val changed = playlists[index].copy(trackIds = remaining, addedTrackIds = addedAfter)
            persist(playlists.toMutableList().also { it[index] = changed })
        }
        PlaylistTrackChange(before.map(::TrackId), remaining.map(::TrackId), addedBefore.map(::TrackId), addedAfter.map(::TrackId))
    }

    override suspend fun replaceTracksIfUnchanged(
        id: String,
        expected: List<TrackId>,
        replacement: List<TrackId>,
        expectedAddedOrder: List<TrackId>?,
        replacementAddedOrder: List<TrackId>?,
    ): Boolean = mutex.withLock {
        require((expectedAddedOrder == null) == (replacementAddedOrder == null))
        ensureLoaded()
        val index = playlists.indexOfFirst { it.id == id }
        if (index < 0) return@withLock false
        val expectedValues = expected.map(TrackId::value)
        if (playlists[index].trackIds != expectedValues) return@withLock false
        if (expectedAddedOrder != null && playlists[index].addedTrackIds != expectedAddedOrder.map(TrackId::value)) {
            return@withLock false
        }
        val replacementValues = replacement
            .map(TrackId::value)
            .filter(String::isNotBlank)
        val added = replacementAddedOrder?.map(TrackId::value)?.also {
            require(it.groupingBy { value -> value }.eachCount() == replacementValues.groupingBy { value -> value }.eachCount())
        } ?: reconcilePlaylistAddedOrder(playlists[index].addedTrackIds, replacementValues)
        if (replacementValues != expectedValues || added != playlists[index].addedTrackIds) {
            val changed = playlists[index].copy(trackIds = replacementValues, addedTrackIds = added)
            persist(playlists.toMutableList().also { it[index] = changed })
        }
        true
    }

    override suspend fun restore(playlist: Playlist, index: Int): Boolean = mutex.withLock {
        ensureLoaded()
        if (playlists.none { it.id == playlist.id }) {
            val restored = playlist.normalizedForRestore()
            persist(playlists.toMutableList().apply { add(index.coerceIn(0, size), restored) })
        }
        true
    }

    override suspend fun replaceAll(playlists: List<Playlist>): Unit = mutex.withLock {
        ensureLoaded()
        replaceLocked(playlists)
    }

    override suspend fun update(transform: (List<Playlist>) -> List<Playlist>): Unit = mutex.withLock {
        ensureLoaded()
        replaceLocked(transform(playlists.toList()))
    }

    override suspend fun replaceIfUnchanged(expected: List<Playlist>, replacement: List<Playlist>): Boolean = mutex.withLock {
        ensureLoaded()
        if (playlists != expected) return@withLock false
        if (replacement != expected) replaceLocked(replacement)
        true
    }

    private suspend fun replaceLocked(playlists: List<Playlist>) {
        val replacement = playlists.map { it.normalizedForRestore() }
        require(replacement.map(Playlist::id).toSet().size == replacement.size) {
            "Playlist ids must be unique"
        }
        persist(replacement)
    }

    /**
     * The lines of the store that this version cannot read: a playlist a later version wrote (the app was put
     * back to an older one), or a damaged line. They are no playlists here, and they are written back with every
     * save exactly as they were read. Left out, the next edit of any other playlist erased them, and a day later
     * the cover of a playlist that was only unreadable was swept away as nobody's ([holdsUnreadPlaylists] is what
     * keeps the sweep away).
     *
     * What follows from "no playlist here": nothing lists them, a backup does not hold them, a restore that
     * replaces every playlist leaves them where they are, and they are written after the playlists this version
     * reads, so a later version finds them at the end of the list.
     */
    private val unread = mutableListOf<String>()

    override suspend fun holdsUnreadPlaylists(): Boolean = mutex.withLock {
        ensureLoaded()
        unread.isNotEmpty()
    }

    private suspend fun ensureLoaded() {
        if (loaded) return
        val seenIds = mutableSetOf<String>()
        val lines = store.read()
        // Parsed off the caller's thread, which is the main one at launch: every id of every playlist is decoded
        // from hex, and a listener with tens of thousands of playlist entries waited on it.
        val parsed = withContext(Dispatchers.Default) { lines.map { line -> line to PlaylistSerializer.parse(line) } }
        val restored = parsed
            .mapNotNull { (line, playlist) -> playlist.also { if (it == null && line.isNotBlank()) unread += line } }
            .filter { it.id.isNotBlank() }
            .map { playlist -> playlist.normalizedForRestore() }
            // A legacy/corrupt store can contain the same playlist more than
            // once. Keep the first valid occurrence in storage order so ids
            // remain unique for UI keys and mutations always target one item.
            .filter { playlist -> seenIds.add(playlist.id) }
        playlists += restored
        loaded = true
    }

    /**
     * Called with the mutex held: commit durable state and its cache together. A cancelled caller
     * may have already written to disk before returning from the store's dispatcher; publishing
     * the same state here prevents a later edit from silently overwriting that successful save.
     * A failed write still leaves the cache untouched.
     */
    private suspend fun persist(replacement: List<Playlist>): Unit = withContext(NonCancellable) {
        // Every playlist is written anew at every edit of any one of them, each id twice and in hex. Callers are
        // screens, on the main thread: with tens of thousands of entries a dragged row or an added track held it
        // for a fifth of a second and more.
        val lines = withContext(Dispatchers.Default) { replacement.map(PlaylistSerializer::serialize) }
        store.write(lines + unread)
        playlists.clear()
        playlists += replacement
        mutableRevision.value += 1L
    }

    private fun Playlist.normalizedForRestore(): Playlist {
        require(id.isNotBlank()) { "Playlist id cannot be blank" }
        return copy(
            name = name.trim().ifEmpty { "Untitled playlist" },
            trackIds = trackIds.filter(String::isNotBlank),
            addedTrackIds = reconcilePlaylistAddedOrder(addedTrackIds, trackIds.filter(String::isNotBlank)),
            customArtworkRef = customArtworkRef?.trim()?.takeIf(String::isNotEmpty),
        )
    }
}

/** Retains addition chronology for live occurrences and appends genuinely new membership. */
public fun reconcilePlaylistAddedOrder(added: List<String>, membership: List<String>): List<String> {
    val remaining = membership.groupingBy { it }.eachCount().toMutableMap()
    val retained = added.filter { id ->
        val count = remaining[id] ?: 0
        if (count > 0) { remaining[id] = count - 1; true } else false
    }
    val missing = membership.filter { id ->
        val count = remaining[id] ?: 0
        if (count > 0) { remaining[id] = count - 1; true } else false
    }
    return retained + missing
}

/**
 * One playlist per line. Fields are separated by a unit separator rather than
 * a printable character, so a playlist called "Rock | Metal" survives.
 */
internal object PlaylistSerializer {

    private const val FIELD = ''
    private const val TRACK = ','
    private const val FORMAT_V2 = "v2"
    private const val FORMAT_V3 = "v3"
    private const val FORMAT_V4 = "v4"
    private const val FORMAT_V5 = "v5"

    fun serialize(playlist: Playlist): String = listOf(
        FORMAT_V5,
        playlist.id.encodeHex(),
        playlist.name.encodeHex(),
        playlist.createdAtMs.toString(),
        playlist.trackIds.joinToString(TRACK.toString()) { it.encodeHex() },
        if (playlist.includeInSmart) "1" else "0",
        playlist.customArtworkRef.orEmpty().encodeHex(),
        playlist.addedTrackIds.joinToString(TRACK.toString()) { it.encodeHex() },
    ).joinToString(FIELD.toString())

    fun parse(line: String): Playlist? {
        val parts = line.split(FIELD)
        return when (parts.firstOrNull()) {
            FORMAT_V5 -> parseV5(parts)
            FORMAT_V4 -> parseV4(parts)
            FORMAT_V3 -> parseV3(parts)
            FORMAT_V2 -> parseV2(parts)
            else -> parseV1(parts)
        }
    }

    /** Legacy rows initialize chronology from their existing order; later drags leave it intact. */
    private fun parseV5(parts: List<String>): Playlist? {
        if (parts.size !in 7..8) return null
        val playlist = parseV4(parts.subList(0, 7)) ?: return null
        val added = parts.getOrNull(7)?.split(TRACK)?.filter(String::isNotEmpty)?.map { encoded ->
            encoded.decodeHex() ?: return playlist
        } ?: playlist.trackIds
        return playlist.copy(addedTrackIds = reconcilePlaylistAddedOrder(added, playlist.trackIds))
    }

    /** Missing or damaged optional artwork falls back to automatic without losing the playlist. */
    private fun parseV4(parts: List<String>): Playlist? {
        if (parts.size !in 6..7) return null
        return parseV3(parts.subList(0, 6))?.copy(
            customArtworkRef = parts.getOrNull(6)?.decodeHex()?.takeIf(String::isNotBlank),
        )
    }

    /** v3 = v2 plus the SMART opt-in flag; a v2 line simply reads as "not opted in". */
    private fun parseV3(parts: List<String>): Playlist? {
        if (parts.size != 6) return null
        if (parts[5] != "0" && parts[5] != "1") return null
        return parseV2(parts.subList(0, 5))?.copy(includeInSmart = parts[5] == "1")
    }

    private fun parseV2(parts: List<String>): Playlist? {
        if (parts.size != 5) return null
        return Playlist(
            id = parts[1].decodeHex()?.ifEmpty { return null } ?: return null,
            name = parts[2].decodeHex() ?: return null,
            createdAtMs = parts[3].toLongOrNull() ?: return null,
            trackIds = parts[4].split(TRACK).filter(String::isNotEmpty).map { encoded ->
                encoded.decodeHex() ?: return null
            },
        )
    }

    /** Reader for the delimiter-based format written by older app versions. */
    private fun parseV1(parts: List<String>): Playlist? {
        if (parts.size != 4) return null
        return Playlist(
            id = parts[0].ifEmpty { return null },
            name = parts[1],
            createdAtMs = parts[2].toLongOrNull() ?: return null,
            trackIds = parts[3].split(TRACK).filter { it.isNotEmpty() },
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
            }.decodeToString(throwOnInvalidSequence = true)
        }.getOrNull()
    }
}
